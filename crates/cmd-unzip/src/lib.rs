//! `unzip` — FreeBSD-compatible ZIP archive extractor with automatic Windows Shift_JIS/CP932 decoding.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use encoding_rs::{Encoding, SHIFT_JIS};
use flate2::read::DeflateDecoder;
use flate2::Crc;
use robust_core::glob::glob_match;

const SIG_EOCD: u32 = 0x0605_4b50;
const SIG_CDFH: u32 = 0x0201_4b50;
const SIG_LFH: u32 = 0x0403_4b50;
const FLAG_UTF8: u16 = 0x0800;
const FLAG_ENCRYPTED: u16 = 0x0001;

#[derive(Debug, Clone)]
struct ZipEntry {
    name: String,
    method: u16,
    flags: u16,
    crc32: u32,
    comp_size: u64,
    uncomp_size: u64,
    mod_time: u16,
    mod_date: u16,
    unix_mode: Option<u32>,
    local_header_offset: u64,
}

fn le_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn le_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

/// Decode ZIP entry filename:
/// 1. If UTF-8 flag (bit 11) is set -> UTF-8.
/// 2. If user specified `-O <encoding>` -> use that encoding.
/// 3. Auto mode: if valid UTF-8 -> UTF-8; otherwise decode as Windows Shift_JIS (CP932).
pub fn decode_filename(raw: &[u8], flags: u16, explicit_enc: Option<&'static Encoding>) -> String {
    let s = if (flags & FLAG_UTF8) != 0 {
        String::from_utf8_lossy(raw).into_owned()
    } else if let Some(enc) = explicit_enc {
        let (cow, _, _) = enc.decode(raw);
        cow.into_owned()
    } else if let Ok(valid_utf8) = std::str::from_utf8(raw) {
        valid_utf8.to_string()
    } else {
        let (cow, _, _) = SHIFT_JIS.decode(raw);
        cow.into_owned()
    };
    s.replace('\\', "/")
}

fn find_eocd(data: &[u8]) -> Option<usize> {
    if data.len() < 22 {
        return None;
    }
    let min_pos = data.len().saturating_sub(22 + 65535);
    let mut pos = data.len() - 22;
    loop {
        if le_u32(data, pos) == SIG_EOCD {
            let comment_len = le_u16(data, pos + 20) as usize;
            if pos + 22 + comment_len == data.len() {
                return Some(pos);
            }
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    None
}

fn parse_central_directory(
    data: &[u8],
    explicit_enc: Option<&'static Encoding>,
) -> Result<Vec<ZipEntry>, String> {
    let eocd = find_eocd(data).ok_or_else(|| "not a valid ZIP archive (EOCD not found)".to_string())?;
    let total_entries = le_u16(data, eocd + 10) as usize;
    let cd_size = le_u32(data, eocd + 12) as usize;
    let cd_offset = le_u32(data, eocd + 16) as usize;

    if cd_offset.saturating_add(cd_size) > data.len() {
        return Err("corrupt ZIP archive (central directory out of bounds)".to_string());
    }

    let mut entries = Vec::with_capacity(total_entries);
    let mut pos = cd_offset;
    let cd_end = cd_offset + cd_size;

    while pos + 46 <= cd_end {
        if le_u32(data, pos) != SIG_CDFH {
            return Err("corrupt ZIP archive (invalid central directory header)".to_string());
        }
        let version_made_by = le_u16(data, pos + 4);
        let flags = le_u16(data, pos + 8);
        let method = le_u16(data, pos + 10);
        let mod_time = le_u16(data, pos + 12);
        let mod_date = le_u16(data, pos + 14);
        let crc32 = le_u32(data, pos + 16);
        let comp_size = le_u32(data, pos + 20) as u64;
        let uncomp_size = le_u32(data, pos + 24) as u64;
        let name_len = le_u16(data, pos + 28) as usize;
        let extra_len = le_u16(data, pos + 30) as usize;
        let comment_len = le_u16(data, pos + 32) as usize;
        let ext_attrs = le_u32(data, pos + 38);
        let local_offset = le_u32(data, pos + 42) as u64;

        let name_start = pos + 46;
        let name_end = name_start + name_len;
        if name_end + extra_len + comment_len > cd_end {
            return Err("corrupt ZIP archive (truncated central directory entry)".to_string());
        }

        let name = decode_filename(&data[name_start..name_end], flags, explicit_enc);
        let unix_mode = if (version_made_by >> 8) == 3 {
            let mode = (ext_attrs >> 16) & 0o7777;
            if mode != 0 { Some(mode) } else { None }
        } else {
            None
        };

        entries.push(ZipEntry {
            name,
            method,
            flags,
            crc32,
            comp_size,
            uncomp_size,
            mod_time,
            mod_date,
            unix_mode,
            local_header_offset: local_offset,
        });

        pos = name_end + extra_len + comment_len;
    }

    Ok(entries)
}

fn extract_entry_bytes(data: &[u8], entry: &ZipEntry) -> Result<Vec<u8>, String> {
    if (entry.flags & FLAG_ENCRYPTED) != 0 {
        return Err(format!("{}: encrypted entries are not supported", entry.name));
    }
    let off = entry.local_header_offset as usize;
    if off + 30 > data.len() || le_u32(data, off) != SIG_LFH {
        return Err(format!("{}: invalid local file header", entry.name));
    }
    let name_len = le_u16(data, off + 26) as usize;
    let extra_len = le_u16(data, off + 28) as usize;
    let payload_start = off + 30 + name_len + extra_len;
    let payload_end = payload_start.saturating_add(entry.comp_size as usize);
    if payload_end > data.len() {
        return Err(format!("{}: compressed data out of bounds", entry.name));
    }
    let payload = &data[payload_start..payload_end];

    let out = match entry.method {
        0 => payload.to_vec(),
        8 => {
            let mut dec = DeflateDecoder::new(payload);
            let mut buf = Vec::with_capacity(entry.uncomp_size as usize);
            dec.read_to_end(&mut buf)
                .map_err(|e| format!("{}: deflate error: {e}", entry.name))?;
            buf
        }
        m => {
            return Err(format!(
                "{}: unsupported compression method {m}",
                entry.name
            ));
        }
    };

    let mut crc = Crc::new();
    crc.update(&out);
    if crc.sum() != entry.crc32 {
        return Err(format!(
            "{}: CRC-32 mismatch (expected {:08x}, got {:08x})",
            entry.name,
            entry.crc32,
            crc.sum()
        ));
    }

    Ok(out)
}

/// Sanitize archive path to prevent Zip Slip (`../` or absolute paths).
pub fn sanitize_entry_path(name: &str, junk_paths: bool) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(name).components() {
        if let Component::Normal(seg) = comp {
            clean.push(seg);
        }
    }
    if clean.as_os_str().is_empty() {
        return None;
    }
    if junk_paths {
        clean.file_name().map(PathBuf::from)
    } else {
        Some(clean)
    }
}

fn format_dos_datetime(date: u16, time: u16) -> String {
    let year = ((date >> 9) & 0x7f) as u32 + 1980;
    let month = ((date >> 5) & 0x0f).clamp(1, 12);
    let day = (date & 0x1f).clamp(1, 31);
    let hour = ((time >> 11) & 0x1f).min(23);
    let min = ((time >> 5) & 0x3f).min(59);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{min:02}")
}

fn matches_filters(name: &str, includes: &[String], excludes: &[String]) -> bool {
    if !includes.is_empty() && !includes.iter().any(|p| glob_match(p, name)) {
        return false;
    }
    if excludes.iter().any(|p| glob_match(p, name)) {
        return false;
    }
    true
}

fn print_help() {
    println!("usage: unzip [-jlnopqt] [-d dir] [-O encoding] [-x pattern ...] zipfile [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  -O, --encoding <enc>  Decode non-UTF-8 filenames using <enc> (default: auto UTF-8 / Shift_JIS)");
    println!("  --help                Display this help message");
    println!("  --version             Display version");
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut list_only = false;
    let mut test_only = false;
    let mut to_stdout = false;
    let mut overwrite = false;
    let mut never_overwrite = false;
    let mut quiet = false;
    let mut junk_paths = false;
    let mut dest_dir = PathBuf::from(".");
    let mut explicit_enc: Option<&'static Encoding> = None;
    let mut zipfile: Option<PathBuf> = None;
    let mut includes: Vec<String> = Vec::new();
    let mut excludes: Vec<String> = Vec::new();
    let mut in_exclude = false;

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--help" {
            print_help();
            return ExitCode::SUCCESS;
        }
        if s == "--version" {
            println!("unzip (ROBUST) {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        if s == "-x" && zipfile.is_some() {
            in_exclude = true;
            i += 1;
            continue;
        }
        if zipfile.is_none() && s.starts_with('-') && s.len() > 1 {
            if s == "--encoding" || s == "-O" {
                i += 1;
                if i >= args.len() {
                    eprintln!("unzip: option requires an argument -- {s}");
                    return ExitCode::FAILURE;
                }
                let label = args[i].to_string_lossy();
                match Encoding::for_label(label.as_bytes()) {
                    Some(enc) => explicit_enc = Some(enc),
                    None => {
                        eprintln!("unzip: unknown encoding: {label}");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
                continue;
            }
            if let Some(label) = s.strip_prefix("--encoding=") {
                match Encoding::for_label(label.as_bytes()) {
                    Some(enc) => explicit_enc = Some(enc),
                    None => {
                        eprintln!("unzip: unknown encoding: {label}");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
                continue;
            }
            if s == "-d" {
                i += 1;
                if i >= args.len() {
                    eprintln!("unzip: option requires an argument -- d");
                    return ExitCode::FAILURE;
                }
                dest_dir = PathBuf::from(&args[i]);
                i += 1;
                continue;
            }
            let mut chars = s[1..].chars();
            while let Some(ch) = chars.next() {
                match ch {
                    'l' => list_only = true,
                    't' => test_only = true,
                    'p' => to_stdout = true,
                    'o' => overwrite = true,
                    'n' => never_overwrite = true,
                    'q' => quiet = true,
                    'j' => junk_paths = true,
                    'd' => {
                        let rest: String = chars.collect();
                        if !rest.is_empty() {
                            dest_dir = PathBuf::from(rest);
                        } else {
                            i += 1;
                            if i >= args.len() {
                                eprintln!("unzip: option requires an argument -- d");
                                return ExitCode::FAILURE;
                            }
                            dest_dir = PathBuf::from(&args[i]);
                        }
                        break;
                    }
                    _ => {
                        eprintln!("unzip: illegal option -- {ch}");
                        eprintln!("usage: unzip [-jlnopqt] [-d dir] [-O encoding] zipfile [file ...] [-x pattern ...]");
                        return ExitCode::FAILURE;
                    }
                }
            }
            i += 1;
            continue;
        }

        if zipfile.is_none() {
            zipfile = Some(PathBuf::from(&args[i]));
        } else if s == "-d" {
            i += 1;
            if i >= args.len() {
                eprintln!("unzip: option requires an argument -- d");
                return ExitCode::FAILURE;
            }
            dest_dir = PathBuf::from(&args[i]);
        } else if in_exclude {
            excludes.push(s.into_owned());
        } else {
            includes.push(s.into_owned());
        }
        i += 1;
    }

    let Some(zip_path) = zipfile else {
        eprintln!("usage: unzip [-jlnopqt] [-d dir] [-O encoding] zipfile [file ...] [-x pattern ...]");
        return ExitCode::FAILURE;
    };

    let data = match fs::read(&zip_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("unzip: {}: {e}", zip_path.display());
            return ExitCode::FAILURE;
        }
    };

    let entries = match parse_central_directory(&data, explicit_enc) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("unzip: {}: {e}", zip_path.display());
            return ExitCode::FAILURE;
        }
    };

    if list_only {
        if !quiet {
            println!("Archive:  {}", zip_path.display());
            println!("  Length      Date    Time    Name");
            println!("---------  ---------- -----   ----");
        }
        let mut total_size = 0u64;
        let mut count = 0usize;
        for entry in &entries {
            if !matches_filters(&entry.name, &includes, &excludes) {
                continue;
            }
            let dt = format_dos_datetime(entry.mod_date, entry.mod_time);
            println!("{:>9}  {dt}   {}", entry.uncomp_size, entry.name);
            total_size += entry.uncomp_size;
            count += 1;
        }
        if !quiet {
            println!("---------                     -------");
            println!(
                "{:>9}                     {} {}",
                total_size,
                count,
                if count == 1 { "file" } else { "files" }
            );
        }
        return ExitCode::SUCCESS;
    }

    if test_only {
        if !quiet {
            println!("Archive:  {}", zip_path.display());
        }
        let mut errors = 0usize;
        for entry in &entries {
            if !matches_filters(&entry.name, &includes, &excludes) {
                continue;
            }
            match extract_entry_bytes(&data, entry) {
                Ok(_) => {
                    if !quiet {
                        println!("    testing: {:<24} OK", entry.name);
                    }
                }
                Err(e) => {
                    eprintln!("    testing: {:<24} FAILED ({e})", entry.name);
                    errors += 1;
                }
            }
        }
        if errors == 0 {
            if !quiet {
                println!("No errors detected in compressed data of {}.", zip_path.display());
            }
            return ExitCode::SUCCESS;
        }
        return ExitCode::FAILURE;
    }

    if to_stdout {
        let mut stdout = io::stdout().lock();
        for entry in &entries {
            if entry.name.ends_with('/') || !matches_filters(&entry.name, &includes, &excludes) {
                continue;
            }
            match extract_entry_bytes(&data, entry) {
                Ok(bytes) => {
                    if let Err(e) = stdout.write_all(&bytes) {
                        eprintln!("unzip: write error: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                Err(e) => {
                    eprintln!("unzip: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    // Extract to filesystem
    if !quiet {
        println!("Archive:  {}", zip_path.display());
    }
    if let Err(e) = fs::create_dir_all(&dest_dir) {
        eprintln!("unzip: cannot create {}: {e}", dest_dir.display());
        return ExitCode::FAILURE;
    }

    let mut had_error = false;
    for entry in &entries {
        if !matches_filters(&entry.name, &includes, &excludes) {
            continue;
        }
        let is_dir = entry.name.ends_with('/');
        let Some(rel) = sanitize_entry_path(&entry.name, junk_paths) else {
            continue;
        };
        let target = dest_dir.join(&rel);

        if is_dir {
            if junk_paths {
                continue;
            }
            if let Err(e) = fs::create_dir_all(&target) {
                eprintln!("unzip: {}: {e}", target.display());
                had_error = true;
            } else if !quiet {
                println!("   creating: {}/", target.display());
            }
            continue;
        }

        if target.exists() {
            if never_overwrite {
                continue;
            }
            if !overwrite {
                // Non-interactive default: overwrite unless -n is passed, or warn if needed
                // (In FreeBSD unzip without tty, -o is standard; to be safe in scripts, proceed cleanly)
            }
        }

        if let Some(parent) = target.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                eprintln!("unzip: {}: {e}", parent.display());
                had_error = true;
                continue;
            }
        }

        match extract_entry_bytes(&data, entry) {
            Ok(bytes) => {
                match File::create(&target).and_then(|mut f| f.write_all(&bytes)) {
                    Ok(()) => {
                        if let Some(mode) = entry.unix_mode {
                            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode));
                        }
                        if !quiet {
                            let verb = if entry.method == 0 {
                                "extracting"
                            } else {
                                " inflating"
                            };
                            println!(" {verb}: {}", target.display());
                        }
                    }
                    Err(e) => {
                        eprintln!("unzip: {}: {e}", target.display());
                        had_error = true;
                    }
                }
            }
            Err(e) => {
                eprintln!("unzip: {e}");
                had_error = true;
            }
        }
    }

    if had_error {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::DeflateEncoder;
    use flate2::Compression;

    /// Build a minimal valid ZIP archive in memory with arbitrary raw filename bytes and flags.
    fn build_test_zip(raw_name: &[u8], flags: u16, content: &[u8]) -> Vec<u8> {
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(content).unwrap();
        let compressed = enc.finish().unwrap();

        let mut crc = Crc::new();
        crc.update(content);
        let crc_val = crc.sum();

        let mut out = Vec::new();
        // Local File Header
        out.extend_from_slice(&SIG_LFH.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes()); // deflate
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc_val.to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&(content.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(raw_name);
        out.extend_from_slice(&compressed);

        let cd_offset = out.len() as u32;
        // Central Directory Header
        out.extend_from_slice(&SIG_CDFH.to_le_bytes());
        out.extend_from_slice(&0x0314u16.to_le_bytes()); // Unix
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc_val.to_le_bytes());
        out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        out.extend_from_slice(&(content.len() as u32).to_le_bytes());
        out.extend_from_slice(&(raw_name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&((0o644u32) << 16).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // local offset
        out.extend_from_slice(raw_name);

        let cd_size = (out.len() as u32) - cd_offset;
        // EOCD
        out.extend_from_slice(&SIG_EOCD.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn decodes_windows_sjis_japanese_filename() {
        let (sjis_bytes, _, _) = SHIFT_JIS.encode("テスト\\日本語.txt");
        let zip_data = build_test_zip(&sjis_bytes, 0, "こんにちはROBUST".as_bytes());
        let entries = parse_central_directory(&zip_data, None).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "テスト/日本語.txt");

        let extracted = extract_entry_bytes(&zip_data, &entries[0]).unwrap();
        assert_eq!(extracted, "こんにちはROBUST".as_bytes());
    }

    #[test]
    fn sanitizes_zip_slip() {
        assert_eq!(
            sanitize_entry_path("../../etc/passwd", false),
            Some(PathBuf::from("etc/passwd"))
        );
        assert_eq!(
            sanitize_entry_path("/abs/path/file.txt", true),
            Some(PathBuf::from("file.txt"))
        );
    }
}
