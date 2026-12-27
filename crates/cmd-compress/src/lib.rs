use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::enter_sandbox;

const MAGIC: [u8; 2] = [0x1f, 0x9d];
const BLOCK_MASK: u8 = 0x80;
const BIT_MASK: u8 = 0x1f;
const CLEAR_CODE: u32 = 256;

fn usage(is_uncompress: bool) -> ExitCode {
    if is_uncompress {
        eprintln!("usage: uncompress [-c] [-b bits] [file ...]");
    } else {
        eprintln!("usage: compress [-cfv] [-b bits] [file ...]");
    }
    ExitCode::FAILURE
}

/// Standard UNIX `compress` (LZW `.Z`) encoder (LSB-first bit packing, block mode).
pub fn lzw_compress(input: &[u8], max_bits: u8) -> Vec<u8> {
    let max_bits = max_bits.clamp(9, 16);
    let max_code = (1u32 << max_bits) - 1;
    let mut out = Vec::with_capacity(input.len() / 2 + 16);
    out.extend_from_slice(&MAGIC);
    out.push(max_bits | BLOCK_MASK);

    if input.is_empty() {
        return out;
    }

    let mut dict: HashMap<(u32, u8), u32> = HashMap::new();
    let mut next_code: u32 = CLEAR_CODE + 1;
    let mut code_bits: u8 = 9;
    let mut cur_limit: u32 = 1 << code_bits;

    let mut bit_buf: u64 = 0;
    let mut bit_count: u8 = 0;
    let emit = |code: u32, bits: u8, bit_buf: &mut u64, bit_count: &mut u8, out: &mut Vec<u8>| {
        *bit_buf |= (code as u64) << *bit_count;
        *bit_count += bits;
        while *bit_count >= 8 {
            out.push((*bit_buf & 0xff) as u8);
            *bit_buf >>= 8;
            *bit_count -= 8;
        }
    };

    let mut prefix = input[0] as u32;
    for &b in &input[1..] {
        if let Some(&code) = dict.get(&(prefix, b)) {
            prefix = code;
        } else {
            emit(prefix, code_bits, &mut bit_buf, &mut bit_count, &mut out);
            if next_code <= max_code {
                dict.insert((prefix, b), next_code);
                next_code += 1;
                if next_code > cur_limit && code_bits < max_bits {
                    code_bits += 1;
                    cur_limit = 1 << code_bits;
                }
            }
            prefix = b as u32;
        }
    }
    emit(prefix, code_bits, &mut bit_buf, &mut bit_count, &mut out);
    if bit_count > 0 {
        out.push((bit_buf & 0xff) as u8);
    }
    out
}

/// Standard UNIX `uncompress` (LZW `.Z`) decoder.
pub fn lzw_decompress(input: &[u8]) -> Result<Vec<u8>, String> {
    if input.len() < 3 || input[0] != MAGIC[0] || input[1] != MAGIC[1] {
        return Err("not in compressed format".to_string());
    }
    let flags = input[2];
    let max_bits = flags & BIT_MASK;
    let block_mode = (flags & BLOCK_MASK) != 0;
    if !(9..=16).contains(&max_bits) {
        return Err(format!("unsupported bit length: {max_bits}"));
    }
    let max_code = (1u32 << max_bits) - 1;
    let data = &input[3..];
    if data.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::with_capacity(data.len() * 2);
    let mut table: Vec<Vec<u8>> = (0u8..=255).map(|b| vec![b]).collect();
    if block_mode {
        table.push(Vec::new()); // 256 = CLEAR
    }

    let mut code_bits: u8 = 9;
    let mut byte_pos: usize = 0;
    let mut bit_buf: u64 = 0;
    let mut bit_count: u8 = 0;

    let read_code = |bits: u8,
                     byte_pos: &mut usize,
                     bit_buf: &mut u64,
                     bit_count: &mut u8|
     -> Option<u32> {
        while *bit_count < bits {
            if *byte_pos >= data.len() {
                return None;
            }
            *bit_buf |= (data[*byte_pos] as u64) << *bit_count;
            *byte_pos += 1;
            *bit_count += 8;
        }
        let mask = (1u64 << bits) - 1;
        let code = (*bit_buf & mask) as u32;
        *bit_buf >>= bits;
        *bit_count -= bits;
        Some(code)
    };

    let Some(first) = read_code(code_bits, &mut byte_pos, &mut bit_buf, &mut bit_count) else {
        return Ok(out);
    };
    if first >= 256 {
        return Err("corrupt compressed data".to_string());
    }
    let mut prev = vec![first as u8];
    out.extend_from_slice(&prev);

    while let Some(code) = read_code(code_bits, &mut byte_pos, &mut bit_buf, &mut bit_count) {
        if block_mode && code == CLEAR_CODE {
            table.truncate(257);
            code_bits = 9;
            bit_buf = 0;
            bit_count = 0;
            let Some(next_first) = read_code(code_bits, &mut byte_pos, &mut bit_buf, &mut bit_count) else {
                break;
            };
            if next_first >= 256 {
                return Err("corrupt compressed data after clear".to_string());
            }
            prev = vec![next_first as u8];
            out.extend_from_slice(&prev);
            continue;
        }

        let entry = if (code as usize) < table.len() {
            table[code as usize].clone()
        } else if (code as usize) == table.len() {
            let mut e = prev.clone();
            e.push(prev[0]);
            e
        } else {
            return Err("corrupt LZW code".to_string());
        };

        out.extend_from_slice(&entry);

        if (table.len() as u32) <= max_code {
            let mut new_entry = prev;
            new_entry.push(entry[0]);
            table.push(new_entry);
            if table.len() >= (1usize << code_bits) && code_bits < max_bits {
                code_bits += 1;
            }
        }
        prev = entry;
    }

    Ok(out)
}

fn run_common(args: &[OsString], default_decompress: bool) -> ExitCode {
    let prog = if default_decompress {
        "uncompress"
    } else {
        "compress"
    };
    let decompress = default_decompress;
    let mut to_stdout = false;
    let mut force = false;
    let mut verbose = false;
    let mut bits: u8 = 16;
    let mut files: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing = false;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'c' => to_stdout = true,
                        b'f' => force = true,
                        b'v' => verbose = true,
                        b'b' => {
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage(default_decompress);
                            };
                            match val.parse::<u8>() {
                                Ok(v) if (9..=16).contains(&v) => bits = v,
                                _ => {
                                    eprintln!("{prog}: invalid bits: {val}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        other => {
                            eprintln!("{prog}: illegal option -- {}", other as char);
                            return usage(default_decompress);
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if files.is_empty() {
        let _ = enter_sandbox();
        let mut buf = Vec::new();
        if let Err(e) = io::stdin().read_to_end(&mut buf) {
            eprintln!("compress: stdin: {e}");
            return ExitCode::FAILURE;
        }
        let out = if decompress {
            match lzw_decompress(&buf) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("uncompress: {e}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            lzw_compress(&buf, bits)
        };
        let _ = io::stdout().write_all(&out);
        return ExitCode::SUCCESS;
    }

    let mut had_err = false;
    for orig_path in &files {
        let resolved: PathBuf = if decompress
            && !orig_path.exists()
            && !orig_path.to_string_lossy().ends_with(".Z")
        {
            let mut p = orig_path.as_os_str().to_os_string();
            p.push(".Z");
            let pb = PathBuf::from(p);
            if pb.exists() { pb } else { orig_path.clone() }
        } else {
            orig_path.clone()
        };
        let path = resolved.as_path();
        let data = match fs::read(path) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("compress: {}: {e}", path.display());
                had_err = true;
                continue;
            }
        };
        let result = if decompress {
            match lzw_decompress(&data) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("uncompress: {}: {e}", path.display());
                    had_err = true;
                    continue;
                }
            }
        } else {
            lzw_compress(&data, bits)
        };

        if to_stdout {
            if let Err(e) = io::stdout().write_all(&result) {
                eprintln!("compress: stdout: {e}");
                return ExitCode::FAILURE;
            }
            continue;
        }

        let dst: PathBuf = if decompress {
            let s = path.to_string_lossy();
            if let Some(stripped) = s.strip_suffix(".Z") {
                PathBuf::from(stripped)
            } else {
                eprintln!("uncompress: {}: unknown suffix", path.display());
                had_err = true;
                continue;
            }
        } else {
            let mut p = path.as_os_str().to_os_string();
            p.push(".Z");
            PathBuf::from(p)
        };

        if dst.exists() && !force {
            eprintln!("compress: {}: already exists (use -f to overwrite)", dst.display());
            had_err = true;
            continue;
        }
        if let Err(e) = fs::write(&dst, &result) {
            eprintln!("compress: {}: {e}", dst.display());
            had_err = true;
            continue;
        }
        let _ = fs::remove_file(path);
        if verbose {
            eprintln!("{} -> {}", path.display(), dst.display());
        }
    }

    let _ = Path::new("");
    if had_err {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    run_common(args, false)
}

pub fn run_uncompress(args: &[OsString]) -> ExitCode {
    run_common(args, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lzw_roundtrip() {
        let sample = b"TOBEORNOTTOBEORTOBEORNOT".repeat(50);
        let compressed = lzw_compress(&sample, 16);
        assert!(compressed.len() < sample.len());
        let decompressed = lzw_decompress(&compressed).unwrap();
        assert_eq!(decompressed, sample);
    }
}
