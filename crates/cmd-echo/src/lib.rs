use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use robust_core::CmdResult;

#[cfg(unix)]
fn os_str_bytes(s: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    std::borrow::Cow::Borrowed(s.as_bytes())
}

#[cfg(not(unix))]
fn os_str_bytes(s: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    std::borrow::Cow::Owned(s.to_string_lossy().into_owned().into_bytes())
}

/// Core FreeBSD-compatible `echo(1)` logic writing to an arbitrary `Write`.
///
/// Mirrors `/usr/src/bin/echo/echo.c`:
/// - Does NOT use `getopt(3)`. Only a literal first argument `"-n"` suppresses
///   the trailing newline.
/// - If the final argument ends with the two bytes `\c`, those two bytes are
///   stripped and the trailing newline is suppressed.
pub fn write_echo<W: Write>(args: &[OsString], out: &mut W) -> io::Result<()> {
    let (mut nflag, rest) = match args.first() {
        Some(first) if first == "-n" => (true, &args[1..]),
        _ => (false, args),
    };

    let last_idx = rest.len().saturating_sub(1);
    for (i, arg) in rest.iter().enumerate() {
        if i > 0 {
            out.write_all(b" ")?;
        }
        let raw = os_str_bytes(arg);
        let bytes = if i == last_idx && raw.ends_with(b"\\c") {
            nflag = true;
            &raw[..raw.len() - 2]
        } else {
            &raw[..]
        };
        out.write_all(bytes)?;
    }

    if !nflag {
        out.write_all(b"\n")?;
    }

    out.flush()
}

pub fn run(args: &[OsString]) -> CmdResult {
    if let Err(e) = robust_core::enter_sandbox() {
        eprintln!("echo: capsicum: {e}");
        return ExitCode::FAILURE;
    }

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if let Err(e) = write_echo(args, &mut out) {
        eprintln!("echo: write: {e}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(args: &[&str]) -> Vec<u8> {
        let os_args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut buf = Vec::new();
        write_echo(&os_args, &mut buf).unwrap();
        buf
    }

    #[test]
    fn no_args_prints_newline() {
        assert_eq!(eval(&[]), b"\n");
    }

    #[test]
    fn simple_args() {
        assert_eq!(eval(&["Hello", "world"]), b"Hello world\n");
    }

    #[test]
    fn n_flag_suppresses_newline() {
        assert_eq!(eval(&["-n", "Hello world"]), b"Hello world");
        assert_eq!(eval(&["-n"]), b"");
    }

    #[test]
    fn no_getopt_parsing() {
        assert_eq!(eval(&["--", "hello"]), b"-- hello\n");
        assert_eq!(eval(&["-n", "-n", "hello"]), b"-n hello");
        assert_eq!(eval(&["-e", "hello"]), b"-e hello\n");
    }

    #[test]
    fn trailing_backslash_c_suppresses_newline() {
        assert_eq!(eval(&["Hello world\\c"]), b"Hello world");
        assert_eq!(eval(&["\\c"]), b"");
        assert_eq!(eval(&["-n", "\\c"]), b"");
        assert_eq!(eval(&["a", "b\\c"]), b"a b");
        assert_eq!(eval(&["a", "\\c"]), b"a ");
        assert_eq!(eval(&["\\\\c"]), b"\\");
    }

    #[test]
    fn backslash_c_not_in_last_arg_is_literal() {
        assert_eq!(eval(&["a\\c", "b"]), b"a\\c b\n");
        assert_eq!(eval(&["a\\cb"]), b"a\\cb\n");
    }

    #[cfg(unix)]
    #[test]
    fn preserves_non_utf8_bytes() {
        use std::os::unix::ffi::OsStringExt;
        let args = vec![OsString::from_vec(vec![0xff, 0xfe, b'\\', b'c'])];
        let mut buf = Vec::new();
        write_echo(&args, &mut buf).unwrap();
        assert_eq!(buf, vec![0xff, 0xfe]);
    }
}
