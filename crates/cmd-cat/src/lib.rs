use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, stdout_is_tty};

const SUPPORTED_FLAGS: &str = "belnstuvAET";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    Never,
    Auto,
    Always,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CatOptions {
    pub bflag: bool,
    pub eflag: bool,
    pub lflag: bool,
    pub nflag: bool,
    pub sflag: bool,
    pub tflag: bool,
    pub uflag: bool,
    pub vflag: bool,
    pub color: ColorMode,
    pub help: bool,
}

fn print_help() {
    println!("usage: cat [-{SUPPORTED_FLAGS}] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --color[=WHEN]   Colorize invisible markers (-v/-E/-T/-A): auto, always, never");
    println!("  --help           Display this help message");
}

impl CatOptions {
    pub fn is_cooked(&self) -> bool {
        self.bflag || self.eflag || self.nflag || self.sflag || self.tflag || self.vflag
    }
}

#[cfg(unix)]
fn os_str_bytes(s: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    std::borrow::Cow::Borrowed(s.as_bytes())
}

#[cfg(not(unix))]
fn os_str_bytes(s: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    std::borrow::Cow::Owned(s.to_string_lossy().into_owned().into_bytes())
}

pub fn parse_args(args: &[OsString]) -> Result<(CatOptions, Vec<OsString>), u8> {
    let mut opts = CatOptions::default();
    let mut files = Vec::new();
    let mut parsing_opts = true;

    for arg in args {
        if parsing_opts {
            let bytes = os_str_bytes(arg);
            if bytes.as_ref() == b"--" {
                parsing_opts = false;
                continue;
            }
            if bytes.starts_with(b"--") {
                match bytes.as_ref() {
                    b"--help" => {
                        opts.help = true;
                        return Ok((opts, Vec::new()));
                    }
                    b"--color" | b"--color=auto" => opts.color = ColorMode::Auto,
                    b"--color=always" => opts.color = ColorMode::Always,
                    b"--color=never" => opts.color = ColorMode::Never,
                    _ => return Err(b'-'),
                }
                continue;
            }
            if bytes.len() > 1 && bytes[0] == b'-' {
                for &ch in &bytes[1..] {
                    match ch {
                        b'b' => {
                            opts.bflag = true;
                            opts.nflag = true;
                        }
                        b'A' => {
                            opts.eflag = true;
                            opts.tflag = true;
                            opts.vflag = true;
                        }
                        b'e' => {
                            opts.eflag = true;
                            opts.vflag = true;
                        }
                        b'E' => opts.eflag = true,
                        b'l' => opts.lflag = true,
                        b'n' => opts.nflag = true,
                        b's' => opts.sflag = true,
                        b't' => {
                            opts.tflag = true;
                            opts.vflag = true;
                        }
                        b'T' => opts.tflag = true,
                        b'u' => opts.uflag = true,
                        b'v' => opts.vflag = true,
                        bad => return Err(bad),
                    }
                }
                continue;
            }
            // First non-option argument (including "-") ends option parsing.
            parsing_opts = false;
        }
        files.push(arg.clone());
    }

    Ok((opts, files))
}

#[cfg(unix)]
fn lock_stdout() -> io::Result<()> {
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_start = 0;
    lock.l_len = 0;
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    let ret = unsafe { libc::fcntl(libc::STDOUT_FILENO, libc::F_SETLKW, &lock) };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn lock_stdout() -> io::Result<()> {
    Ok(())
}

enum InputSource {
    File(File),
    #[cfg(unix)]
    UnixSocket(std::os::unix::net::UnixStream),
}

impl Read for InputSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            InputSource::File(f) => f.read(buf),
            #[cfg(unix)]
            InputSource::UnixSocket(s) => s.read(buf),
        }
    }
}

fn open_input(path: &Path) -> io::Result<InputSource> {
    match File::open(path) {
        Ok(f) => Ok(InputSource::File(f)),
        Err(e) => {
            #[cfg(unix)]
            {
                let code = e.raw_os_error();
                if code == Some(libc::EOPNOTSUPP) || code == Some(libc::ENXIO) {
                    if let Ok(stream) = std::os::unix::net::UnixStream::connect(path) {
                        let _ = stream.shutdown(std::net::Shutdown::Write);
                        return Ok(InputSource::UnixSocket(stream));
                    }
                }
            }
            Err(e)
        }
    }
}

/// Cooked output mode mirroring FreeBSD `/usr/src/bin/cat/cat.c` (`cook_cat`).
///
/// Note: FreeBSD resets line numbering and blank-line squeezing per input file.
pub fn cook_cat<R: Read, W: Write + ?Sized>(
    reader: R,
    out: &mut W,
    opts: &CatOptions,
) -> io::Result<()> {
    let mut br = BufReader::new(reader);
    let mut buf = [0u8; 8192];
    let mut line: u64 = 0;
    let mut gobble = false;
    let mut prev: u8 = b'\n';

    loop {
        let n = br.read(&mut buf)?;
        if n == 0 {
            break;
        }
        for &ch in &buf[..n] {
            if prev == b'\n' {
                if opts.sflag {
                    if ch == b'\n' {
                        if gobble {
                            continue;
                        }
                        gobble = true;
                    } else {
                        gobble = false;
                    }
                }
                if opts.nflag {
                    if !opts.bflag || ch != b'\n' {
                        line += 1;
                        write!(out, "{line:6}\t")?;
                    } else if opts.eflag {
                        out.write_all(b"      \t")?;
                    }
                }
            }

            let use_color = match opts.color {
                ColorMode::Always => true,
                ColorMode::Auto => stdout_is_tty(),
                ColorMode::Never => false,
            };

            if ch == b'\n' {
                if opts.eflag {
                    if use_color {
                        out.write_all(b"\x1b[36m$\x1b[0m")?;
                    } else {
                        out.write_all(b"$")?;
                    }
                }
                out.write_all(b"\n")?;
            } else if ch == b'\t' {
                if opts.tflag {
                    if use_color {
                        out.write_all(b"\x1b[33m^I\x1b[0m")?;
                    } else {
                        out.write_all(b"^I")?;
                    }
                } else {
                    out.write_all(b"\t")?;
                }
            } else if opts.vflag {
                let mut b = ch;
                let high = b >= 0x80;
                if high {
                    if use_color {
                        out.write_all(b"\x1b[31mM-")?;
                    } else {
                        out.write_all(b"M-")?;
                    }
                    b &= 0x7f;
                }
                if b < 0x20 {
                    if use_color && !high {
                        out.write_all(&[0x1b, b'[', b'3', b'5', b'm', b'^', b | 0x40, 0x1b, b'[', b'0', b'm'])?;
                    } else {
                        out.write_all(&[b'^', b | 0x40])?;
                    }
                } else if b == 0x7f {
                    if use_color && !high {
                        out.write_all(b"\x1b[35m^?\x1b[0m")?;
                    } else {
                        out.write_all(b"^?")?;
                    }
                } else {
                    out.write_all(&[b])?;
                }
                if high && use_color {
                    out.write_all(b"\x1b[0m")?;
                }
            } else {
                out.write_all(&[ch])?;
            }

            if opts.uflag {
                out.flush()?;
            }
            prev = ch;
        }
    }

    out.flush()
}

pub fn raw_cat<R: Read, W: Write + ?Sized>(
    reader: &mut R,
    out: &mut W,
    unbuffered: bool,
) -> io::Result<()> {
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        if unbuffered {
            out.flush()?;
        }
    }
    out.flush()
}

fn process_reader<R: Read, W: Write + ?Sized>(
    reader: &mut R,
    out: &mut W,
    opts: &CatOptions,
) -> io::Result<()> {
    if opts.is_cooked() {
        cook_cat(reader, out, opts)
    } else {
        raw_cat(reader, out, opts.uflag)
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (opts, files) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(bad) => {
            eprintln!("cat: illegal option -- {}", bad as char);
            eprintln!("usage: cat [-{SUPPORTED_FLAGS}] [file ...]");
            return ExitCode::FAILURE;
        }
    };

    if opts.help {
        print_help();
        return ExitCode::SUCCESS;
    }

    if opts.lflag {
        if let Err(e) = lock_stdout() {
            eprintln!("cat: stdout: {e}");
            return ExitCode::FAILURE;
        }
    }

    let stdout = io::stdout();
    let stdout_lock = stdout.lock();
    let mut buffered_out;
    let mut raw_out;
    let out: &mut dyn Write = if opts.uflag {
        raw_out = stdout_lock;
        &mut raw_out
    } else {
        buffered_out = BufWriter::new(stdout_lock);
        &mut buffered_out
    };

    if files.is_empty() {
        if let Err(e) = robust_core::enter_sandbox() {
            eprintln!("cat: capsicum: {e}");
            return ExitCode::FAILURE;
        }
        let stdin = io::stdin();
        let mut inp = stdin.lock();
        if let Err(e) = process_reader(&mut inp, out, &opts) {
            eprintln!("cat: stdin: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &files {
        if arg == "-" {
            let stdin = io::stdin();
            let mut inp = stdin.lock();
            if let Err(e) = process_reader(&mut inp, out, &opts) {
                eprintln!("cat: stdin: {e}");
                exit_code = ExitCode::FAILURE;
            }
            continue;
        }

        let path = Path::new(arg);
        match open_input(path) {
            Ok(mut src) => {
                if let Err(e) = process_reader(&mut src, out, &opts) {
                    eprintln!("cat: {}: {e}", path.display());
                    exit_code = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("cat: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if let Err(e) = out.flush() {
        eprintln!("cat: stdout: {e}");
        return ExitCode::FAILURE;
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_cook(flag_args: &[&str], input: &[u8]) -> Vec<u8> {
        let os_args: Vec<OsString> = flag_args.iter().map(OsString::from).collect();
        let (opts, _) = parse_args(&os_args).unwrap();
        let mut out = Vec::new();
        cook_cat(input, &mut out, &opts).unwrap();
        out
    }

    #[test]
    fn parse_flags_and_double_dash() {
        let args: Vec<OsString> = ["-vET", "--", "-n", "file"]
            .iter()
            .map(OsString::from)
            .collect();
        let (opts, files) = parse_args(&args).unwrap();
        assert!(opts.vflag && opts.eflag && opts.tflag);
        assert!(!opts.nflag);
        assert_eq!(files, vec![OsString::from("-n"), OsString::from("file")]);
    }

    #[test]
    fn parse_single_dash_is_file() {
        let args: Vec<OsString> = ["-n", "-", "-b"].iter().map(OsString::from).collect();
        let (opts, files) = parse_args(&args).unwrap();
        assert!(opts.nflag && !opts.bflag);
        assert_eq!(files, vec![OsString::from("-"), OsString::from("-b")]);
    }

    #[test]
    fn parse_invalid_option() {
        let args: Vec<OsString> = ["-Z"].iter().map(OsString::from).collect();
        assert_eq!(parse_args(&args), Err(b'Z'));
    }

    #[test]
    fn freebsd_atf_e_t_a_flags() {
        let input = b"a\tb\n\x01c\n\x7f\n";
        assert_eq!(run_cook(&["-E"], input), b"a\tb$\n\x01c$\n\x7f$\n");
        assert_eq!(run_cook(&["-T"], input), b"a^Ib\n\x01c\n\x7f\n");
        assert_eq!(run_cook(&["-A"], input), b"a^Ib$\n^Ac$\n^?$\n");
        assert_eq!(run_cook(&["-vET"], input), b"a^Ib$\n^Ac$\n^?$\n");
        assert_eq!(run_cook(&["-e"], input), b"a\tb$\n^Ac$\n^?$\n");
        assert_eq!(run_cook(&["-t"], input), b"a^Ib\n^Ac\n^?\n");
    }

    #[test]
    fn line_numbers_and_blank_lines() {
        let input = b"one\n\ntwo\n";
        assert_eq!(
            run_cook(&["-n"], input),
            b"     1\tone\n     2\t\n     3\ttwo\n"
        );
        assert_eq!(
            run_cook(&["-b"], input),
            b"     1\tone\n\n     2\ttwo\n"
        );
        // FreeBSD -b -E pads blank lines with 6 spaces + tab before '$'
        assert_eq!(
            run_cook(&["-b", "-E"], input),
            b"     1\tone$\n      \t$\n     2\ttwo$\n"
        );
    }

    #[test]
    fn squeeze_blank_lines() {
        let input = b"\n\n\na\n\n\nb\n";
        assert_eq!(run_cook(&["-s"], input), b"\na\n\nb\n");
    }

    #[test]
    fn non_printing_high_bytes() {
        let input = b"\x00\x1f\x7f\x80\xa0\xff\n";
        assert_eq!(run_cook(&["-v"], input), b"^@^_^?M-^@M- M-^?\n");
    }
}
