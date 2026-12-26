use std::ffi::OsString;
use std::fs;
use std::io::{self, BufReader, Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use bzip2::Compression as BzCompression;
use bzip2::read::MultiBzDecoder;
use bzip2::write::BzEncoder;
use flate2::Compression as GzCompression;
use flate2::read::MultiGzDecoder;
use flate2::write::GzEncoder;
use ruzstd::decoding::StreamingDecoder as ZstdDecoder;
use ruzstd::encoding::{CompressionLevel as ZstdLevel, compress as zstd_compress};
use tar::{Archive, Builder};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    None,
    Create,  // -c
    Extract, // -x
    List,    // -t
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compression {
    Auto,
    None,
    Gzip,  // -z
    Bzip2, // -j
    Xz,    // -J
    Zstd,  // --zstd
}

fn print_help() {
    println!("tar (ROBUST): manipulate archive files");
    println!("First option must be a mode specifier:");
    println!("  -c, --create   Create   -t, --list   List   -x, --extract   Extract");
    println!("Common Options:");
    println!("  -f, --file <filename>      Location of archive (use - for stdin/stdout)");
    println!("  -C, --directory <dir>      Change to <dir> before processing files");
    println!("  -v, --verbose              Verbose");
    println!("  -a, --auto-compress        Select compression from archive extension");
    println!("  -z, --gzip                 Compress/decompress with gzip");
    println!("  -j, --bzip2                Compress/decompress with bzip2");
    println!("  -J, --xz                   Compress/decompress with xz");
    println!("      --zstd                 Compress/decompress with zstd");
    println!("Extract Options:");
    println!("  -k, --keep-old-files       Keep (don't overwrite) existing files");
    println!("  -m                         Don't restore modification times");
    println!("  -O, --to-stdout            Write entries to stdout");
    println!("  -p, --preserve-permissions Restore permissions");
    println!("      --strip-components=N   Strip N leading path components");
    println!("  --help                     Display this help and exit");
    println!("  --version                  Display version information and exit");
}

fn usage() -> ExitCode {
    eprintln!("usage: tar [-c | -t | -x] [-ajJkmpvz] [-C dir] [-f archive] [--zstd] [--strip-components=N] [file ...]");
    ExitCode::FAILURE
}

fn detect_compression_from_ext(path: &Path) -> Compression {
    let s = path.to_string_lossy();
    if s.ends_with(".tar.gz") || s.ends_with(".tgz") || s.ends_with(".gz") {
        Compression::Gzip
    } else if s.ends_with(".tar.bz2") || s.ends_with(".tbz2") || s.ends_with(".tbz") || s.ends_with(".bz2") {
        Compression::Bzip2
    } else if s.ends_with(".tar.xz") || s.ends_with(".txz") || s.ends_with(".xz") {
        Compression::Xz
    } else if s.ends_with(".tar.zst") || s.ends_with(".tzst") || s.ends_with(".zst") {
        Compression::Zstd
    } else {
        Compression::None
    }
}

fn detect_compression_from_magic(bytes: &[u8]) -> Compression {
    if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        Compression::Gzip
    } else if bytes.len() >= 3 && &bytes[0..3] == b"BZh" {
        Compression::Bzip2
    } else if bytes.len() >= 6 && bytes[0..6] == [0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00] {
        Compression::Xz
    } else if bytes.len() >= 4 && bytes[0..4] == [0x28, 0xb5, 0x2f, 0xfd] {
        Compression::Zstd
    } else {
        Compression::None
    }
}

fn decompress_to_vec(raw: Vec<u8>, comp: Compression) -> Result<Vec<u8>, String> {
    let actual = if comp == Compression::Auto {
        detect_compression_from_magic(&raw)
    } else {
        comp
    };
    match actual {
        Compression::None | Compression::Auto => Ok(raw),
        Compression::Gzip => {
            let mut dec = MultiGzDecoder::new(Cursor::new(raw));
            let mut out = Vec::new();
            dec.read_to_end(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        }
        Compression::Bzip2 => {
            let mut dec = MultiBzDecoder::new(Cursor::new(raw));
            let mut out = Vec::new();
            dec.read_to_end(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        }
        Compression::Xz => {
            let mut br = BufReader::new(Cursor::new(raw));
            let mut out = Vec::new();
            lzma_rs::xz_decompress(&mut br, &mut out).map_err(|e| e.to_string())?;
            Ok(out)
        }
        Compression::Zstd => {
            let mut dec = ZstdDecoder::new(Cursor::new(raw)).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            dec.read_to_end(&mut out).map_err(|e| e.to_string())?;
            Ok(out)
        }
    }
}

fn compress_from_slice(tar_bytes: &[u8], comp: Compression) -> Result<Vec<u8>, String> {
    match comp {
        Compression::None | Compression::Auto => Ok(tar_bytes.to_vec()),
        Compression::Gzip => {
            let mut enc = GzEncoder::new(Vec::new(), GzCompression::default());
            enc.write_all(tar_bytes).map_err(|e| e.to_string())?;
            enc.finish().map_err(|e| e.to_string())
        }
        Compression::Bzip2 => {
            let mut enc = BzEncoder::new(Vec::new(), BzCompression::default());
            enc.write_all(tar_bytes).map_err(|e| e.to_string())?;
            enc.finish().map_err(|e| e.to_string())
        }
        Compression::Xz => {
            let mut br = BufReader::new(Cursor::new(tar_bytes));
            let mut out = Vec::new();
            lzma_rs::xz_compress(&mut br, &mut out).map_err(|e| e.to_string())?;
            Ok(out)
        }
        Compression::Zstd => {
            let mut out = Vec::new();
            zstd_compress(Cursor::new(tar_bytes), &mut out, ZstdLevel::Fastest);
            Ok(out)
        }
    }
}

fn strip_leading_components(path: &Path, count: usize) -> Option<PathBuf> {
    let mut comps = path.components().filter(|c| !matches!(c, Component::CurDir));
    for _ in 0..count {
        comps.next()?;
    }
    let rel: PathBuf = comps.collect();
    if rel.as_os_str().is_empty() {
        None
    } else {
        Some(rel)
    }
}

fn safe_rel_path(path: &Path) -> PathBuf {
    path.components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect()
}

pub fn run(args: &[OsString]) -> ExitCode {
    if args.is_empty() {
        return usage();
    }

    let mut mode = Mode::None;
    let mut comp = Compression::Auto;
    let mut auto_ext = false;
    let mut archive_path: Option<PathBuf> = None;
    let mut chdir: Option<PathBuf> = None;
    let mut verbose = false;
    let mut keep_old = false;
    let mut preserve_perms = false;
    let mut strip_components = 0usize;
    let mut files: Vec<PathBuf> = Vec::new();

    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let s = args[i].to_string_lossy();
            if s == "--" {
                parsing = false;
                i += 1;
                continue;
            }
            if s.starts_with("--") {
                match s.as_ref() {
                    "--help" => {
                        print_help();
                        return ExitCode::SUCCESS;
                    }
                    "--version" => {
                        println!("tar (ROBUST) {}", env!("CARGO_PKG_VERSION"));
                        return ExitCode::SUCCESS;
                    }
                    "--create" => mode = Mode::Create,
                    "--extract" | "--get" => mode = Mode::Extract,
                    "--list" => mode = Mode::List,
                    "--gzip" | "--gunzip" | "--ungzip" => comp = Compression::Gzip,
                    "--bzip2" | "--bzip" => comp = Compression::Bzip2,
                    "--xz" => comp = Compression::Xz,
                    "--zstd" => comp = Compression::Zstd,
                    "--auto-compress" => auto_ext = true,
                    "--verbose" => verbose = true,
                    "--keep-old-files" => keep_old = true,
                    "--preserve-permissions" | "--same-permissions" => preserve_perms = true,
                    "--to-stdout" => {}
                    "--file" => {
                        if i + 1 < args.len() {
                            i += 1;
                            archive_path = Some(PathBuf::from(&args[i]));
                        } else {
                            return usage();
                        }
                    }
                    "--directory" => {
                        if i + 1 < args.len() {
                            i += 1;
                            chdir = Some(PathBuf::from(&args[i]));
                        } else {
                            return usage();
                        }
                    }
                    "--strip-components" => {
                        if i + 1 < args.len() {
                            i += 1;
                            match args[i].to_string_lossy().parse::<usize>() {
                                Ok(n) => strip_components = n,
                                Err(_) => return usage(),
                            }
                        } else {
                            return usage();
                        }
                    }
                    other => {
                        if let Some(v) = other.strip_prefix("--file=") {
                            archive_path = Some(PathBuf::from(v));
                        } else if let Some(v) = other.strip_prefix("--directory=") {
                            chdir = Some(PathBuf::from(v));
                        } else if let Some(v) = other.strip_prefix("--strip-components=") {
                            match v.parse::<usize>() {
                                Ok(n) => strip_components = n,
                                Err(_) => return usage(),
                            }
                        } else {
                            eprintln!("tar: unrecognized option '{other}'");
                            return usage();
                        }
                    }
                }
                i += 1;
                continue;
            }

            // BSD style first arg without leading '-' (e.g. `tar czf out.tar.gz dir`)
            let is_bsd_first = i == 0 && !s.starts_with('-') && !s.is_empty();
            if s.starts_with('-') || is_bsd_first {
                let chars: Vec<char> = if is_bsd_first {
                    s.chars().collect()
                } else {
                    s[1..].chars().collect()
                };
                let mut j = 0;
                while j < chars.len() {
                    match chars[j] {
                        'c' => mode = Mode::Create,
                        'x' => mode = Mode::Extract,
                        't' => mode = Mode::List,
                        'v' => verbose = true,
                        'h' => {
                            print_help();
                            return ExitCode::SUCCESS;
                        }
                        'k' => keep_old = true,
                        'p' => preserve_perms = true,
                        'z' => comp = Compression::Gzip,
                        'j' => comp = Compression::Bzip2,
                        'J' => comp = Compression::Xz,
                        'a' => auto_ext = true,
                        'f' => {
                            let val = if j + 1 < chars.len() && !is_bsd_first {
                                chars[j + 1..].iter().collect::<String>()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            archive_path = Some(PathBuf::from(val));
                            if !is_bsd_first {
                                break;
                            }
                        }
                        'C' => {
                            let val = if j + 1 < chars.len() && !is_bsd_first {
                                chars[j + 1..].iter().collect::<String>()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            chdir = Some(PathBuf::from(val));
                            if !is_bsd_first {
                                break;
                            }
                        }
                        'm' | 'o' | 'O' => {}
                        other => {
                            eprintln!("tar: illegal option -- {other}");
                            return usage()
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

    if mode == Mode::None {
        return usage();
    }

    if mode == Mode::Create {
        if auto_ext && comp == Compression::Auto {
            if let Some(ref p) = archive_path {
                comp = detect_compression_from_ext(p);
            }
        }
        let orig_dir = std::env::current_dir().ok();
        let abs_archive = archive_path.as_ref().map(|p| {
            if p.as_os_str() == "-" || p.is_absolute() {
                p.clone()
            } else if let Some(ref cwd) = orig_dir {
                cwd.join(p)
            } else {
                p.clone()
            }
        });

        if let Some(ref dir) = chdir {
            if let Err(e) = std::env::set_current_dir(dir) {
                eprintln!("tar: {}: {e}", dir.display());
                return ExitCode::FAILURE;
            }
        }

        let mut builder = Builder::new(Vec::new());
        for src in &files {
            let meta = match fs::symlink_metadata(src) {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("tar: {}: {e}", src.display());
                    return ExitCode::FAILURE;
                }
            };
            if verbose {
                eprintln!("a {}", src.display());
            }
            let res = if meta.is_dir() {
                builder.append_dir_all(src, src)
            } else {
                builder.append_path(src)
            };
            if let Err(e) = res {
                eprintln!("tar: {}: {e}", src.display());
                return ExitCode::FAILURE;
            }
        }

        let tar_bytes = match builder.into_inner() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("tar: {e}");
                return ExitCode::FAILURE;
            }
        };

        let out_bytes = match compress_from_slice(&tar_bytes, comp) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("tar: compression failed: {e}");
                return ExitCode::FAILURE;
            }
        };

        match abs_archive {
            Some(ref p) if p.as_os_str() != "-" => {
                if let Err(e) = fs::write(p, &out_bytes) {
                    eprintln!("tar: {}: {e}", p.display());
                    return ExitCode::FAILURE;
                }
            }
            _ => {
                if let Err(e) = io::stdout().write_all(&out_bytes) {
                    eprintln!("tar: stdout: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    // Extract or List
    let raw = match archive_path {
        Some(ref p) if p.as_os_str() != "-" => match fs::read(p) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("tar: {}: {e}", p.display());
                return ExitCode::FAILURE;
            }
        },
        _ => {
            let mut buf = Vec::new();
            if let Err(e) = io::stdin().read_to_end(&mut buf) {
                eprintln!("tar: stdin: {e}");
                return ExitCode::FAILURE;
            }
            buf
        }
    };

    let tar_bytes = match decompress_to_vec(raw, comp) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("tar: decompression failed: {e}");
            return ExitCode::FAILURE;
        }
    };

    if mode == Mode::List {
        let mut ar = Archive::new(Cursor::new(tar_bytes));
        let entries = match ar.entries() {
            Ok(e) => e,
            Err(e) => {
                eprintln!("tar: {e}");
                return ExitCode::FAILURE;
            }
        };
        for entry in entries {
            let Ok(ent) = entry else { continue };
            let Ok(path) = ent.path() else { continue };
            if verbose {
                let mode = ent.header().mode().unwrap_or(0);
                let size = ent.header().size().unwrap_or(0);
                println!("{mode:06o} {size:8} {}", path.display());
            } else {
                println!("{}", path.display());
            }
        }
        return ExitCode::SUCCESS;
    }

    // Extract
    if let Some(ref dir) = chdir {
        if let Err(e) = fs::create_dir_all(dir).and_then(|_| std::env::set_current_dir(dir)) {
            eprintln!("tar: {}: {e}", dir.display());
            return ExitCode::FAILURE;
        }
    }

    let mut ar = Archive::new(Cursor::new(tar_bytes));
    ar.set_preserve_permissions(preserve_perms);
    let entries = match ar.entries() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("tar: {e}");
            return ExitCode::FAILURE;
        }
    };

    for entry in entries {
        let mut ent = match entry {
            Ok(e) => e,
            Err(e) => {
                eprintln!("tar: {e}");
                return ExitCode::FAILURE;
            }
        };
        let orig_path = match ent.path() {
            Ok(p) => p.into_owned(),
            Err(e) => {
                eprintln!("tar: {e}");
                return ExitCode::FAILURE;
            }
        };
        let target_rel = if strip_components > 0 {
            match strip_leading_components(&orig_path, strip_components) {
                Some(p) => safe_rel_path(&p),
                None => continue,
            }
        } else {
            safe_rel_path(&orig_path)
        };
        if target_rel.as_os_str().is_empty() {
            continue;
        }
        if keep_old && target_rel.exists() {
            continue;
        }
        if let Some(parent) = target_rel.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        if verbose {
            eprintln!("x {}", target_rel.display());
        }
        if let Err(e) = ent.unpack(&target_rel) {
            eprintln!("tar: {}: {e}", target_rel.display());
            return ExitCode::FAILURE;
        }
    }

    ExitCode::SUCCESS
}
