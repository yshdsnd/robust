use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::{CmdResult, os_str_bytes};

#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    append: bool,
    ignore_sigint: bool,
    files: Vec<OsString>,
}

fn parse_args(args: &[OsString]) -> Result<Options, ()> {
    let mut opts = Options::default();
    let mut i = 0;

    while i < args.len() {
        let bytes = os_str_bytes(&args[i]);
        if bytes.as_ref() == b"--" {
            i += 1;
            break;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            for &ch in &bytes[1..] {
                match ch {
                    b'a' => opts.append = true,
                    b'i' => opts.ignore_sigint = true,
                    other => {
                        eprintln!("tee: illegal option -- {}", other as char);
                        return Err(())
                    }
                }
            }
            i += 1;
        } else {
            break;
        }
    }

    opts.files = args[i..].to_vec();
    Ok(opts)
}

enum OutputSink {
    File(File),
    #[cfg(unix)]
    UnixSocket(std::os::unix::net::UnixStream),
}

impl Write for OutputSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            OutputSink::File(f) => f.write(buf),
            #[cfg(unix)]
            OutputSink::UnixSocket(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            OutputSink::File(f) => f.flush(),
            #[cfg(unix)]
            OutputSink::UnixSocket(s) => s.flush(),
        }
    }
}

fn open_output(path: &Path, append: bool) -> io::Result<OutputSink> {
    let mut oo = OpenOptions::new();
    oo.write(true).create(true);
    if append {
        oo.append(true);
    } else {
        oo.truncate(true);
    }
    match oo.open(path) {
        Ok(f) => Ok(OutputSink::File(f)),
        Err(e) => {
            #[cfg(unix)]
            {
                let code = e.raw_os_error();
                if code == Some(libc::EOPNOTSUPP) || code == Some(libc::ENXIO) {
                    if let Ok(stream) = std::os::unix::net::UnixStream::connect(path) {
                        return Ok(OutputSink::UnixSocket(stream));
                    }
                }
            }
            Err(e)
        }
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(()) => {
            eprintln!("usage: tee [-ai] [file ...]");
            return ExitCode::FAILURE;
        }
    };

    if opts.ignore_sigint {
        #[cfg(unix)]
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
        }
    }

    let mut exit_code = ExitCode::SUCCESS;
    let mut sinks: Vec<(String, OutputSink)> = Vec::with_capacity(opts.files.len());

    for arg in &opts.files {
        let path = Path::new(arg);
        match open_output(path, opts.append) {
            Ok(sink) => sinks.push((path.display().to_string(), sink)),
            Err(e) => {
                eprintln!("tee: {}: {e}", path.display());
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    // All output files are open; enter Capsicum capability mode on FreeBSD.
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("tee: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut inp = stdin.lock();
    let mut out = stdout.lock();
    let mut buf = [0u8; 8192];

    loop {
        let n = match inp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                eprintln!("tee: read: {e}");
                return ExitCode::FAILURE;
            }
        };
        let chunk = &buf[..n];

        if let Err(e) = out.write_all(chunk) {
            eprintln!("tee: stdout: {e}");
            exit_code = ExitCode::FAILURE;
        }
        for (name, sink) in &mut sinks {
            if let Err(e) = sink.write_all(chunk) {
                eprintln!("tee: {name}: {e}");
                exit_code = ExitCode::FAILURE;
            }
        }
    }

    if let Err(e) = out.flush() {
        eprintln!("tee: stdout: {e}");
        exit_code = ExitCode::FAILURE;
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ai_flags() {
        let args: Vec<OsString> = ["-ai", "a", "b"].iter().map(OsString::from).collect();
        let o = parse_args(&args).unwrap();
        assert!(o.append && o.ignore_sigint);
        assert_eq!(o.files, vec![OsString::from("a"), OsString::from("b")]);
        assert!(parse_args(&[OsString::from("-z")]).is_err());
    }
}
