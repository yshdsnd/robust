use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

/// Optimum write buffer size, matching FreeBSD `/usr/src/usr.bin/yes/yes.c`
/// (just under `kern.ipc.pipe_mindirect`).
const OPTBUF: usize = 8190;

#[cfg(unix)]
fn os_str_bytes(s: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    std::borrow::Cow::Borrowed(s.as_bytes())
}

#[cfg(not(unix))]
fn os_str_bytes(s: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    std::borrow::Cow::Owned(s.to_string_lossy().into_owned().into_bytes())
}

/// Build the single repeated line (`"y\n"` when no args, else space-joined args + `'\n'`).
pub fn build_line(args: &[OsString]) -> Vec<u8> {
    if args.is_empty() {
        return b"y\n".to_vec();
    }
    let mut line = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            line.push(b' ');
        }
        line.extend_from_slice(&os_str_bytes(arg));
    }
    line.push(b'\n');
    line
}

/// Fill an output chunk of at least `OPTBUF` bytes (exact multiple of `line.len()`,
/// or `line` itself if `line.len() >= OPTBUF`).
pub fn build_chunk(line: &[u8]) -> Vec<u8> {
    if line.len() >= OPTBUF {
        return line.to_vec();
    }
    let reps = (OPTBUF / line.len()).max(1);
    let mut chunk = Vec::with_capacity(reps * line.len());
    for _ in 0..reps {
        chunk.extend_from_slice(line);
    }
    chunk
}

pub fn run_to<W: Write>(args: &[OsString], out: &mut W) -> io::Result<()> {
    let line = build_line(args);
    let chunk = build_chunk(&line);
    loop {
        out.write_all(&chunk)?;
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("yes: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = stdout.lock();
    if let Err(e) = run_to(args, &mut out) {
        if e.kind() != io::ErrorKind::BrokenPipe {
            eprintln!("yes: stdout: {e}");
        }
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    struct LimitedWriter {
        limit: usize,
        buf: Vec<u8>,
    }

    impl Write for LimitedWriter {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            let rem = self.limit.saturating_sub(self.buf.len());
            if rem == 0 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "limit reached"));
            }
            let n = rem.min(data.len());
            self.buf.extend_from_slice(&data[..n]);
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn default_expletive() {
        assert_eq!(build_line(&[]), b"y\n");
    }

    #[test]
    fn single_and_multi_args() {
        assert_eq!(
            build_line(&[OsString::from("Hello, world!")]),
            b"Hello, world!\n"
        );
        let multi: Vec<OsString> = ["The", "Magic", "Words"]
            .iter()
            .map(OsString::from)
            .collect();
        assert_eq!(build_line(&multi), b"The Magic Words\n");
    }

    #[test]
    fn does_not_parse_options() {
        assert_eq!(build_line(&[OsString::from("--help")]), b"--help\n");
        assert_eq!(build_line(&[OsString::from("-n")]), b"-n\n");
    }

    #[test]
    fn repeats_until_broken_pipe() {
        let mut w = LimitedWriter {
            limit: 10,
            buf: Vec::new(),
        };
        let err = run_to(&[], &mut w).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(w.buf, b"y\ny\ny\ny\ny\n");
    }
}
