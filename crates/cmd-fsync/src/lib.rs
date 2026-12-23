use std::ffi::OsString;
use std::fs::OpenOptions;
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

// FreeBSD sysexits(3)
const EX_OK: u8 = 0;
const EX_USAGE: u8 = 64;
const EX_NOINPUT: u8 = 66;
const EX_OSERR: u8 = 71;

fn open_readonly_nonblock(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK);
    }
    opts.open(path)
}

pub fn run(args: &[OsString]) -> CmdResult {
    if args.is_empty() {
        eprintln!("usage: fsync file ...");
        return ExitCode::from(EX_USAGE);
    }

    let mut rval = EX_OK;
    for arg in args {
        let path = Path::new(arg);
        let file = match open_readonly_nonblock(path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("fsync: open {}: {e}", path.display());
                if rval == EX_OK {
                    rval = EX_NOINPUT;
                }
                continue;
            }
        };

        if let Err(e) = file.sync_all() {
            eprintln!("fsync: fsync {}: {e}", path.display());
            if rval == EX_OK {
                rval = EX_OSERR;
            }
        }
    }

    ExitCode::from(rval)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_args_returns_ex_usage() {
        assert_eq!(run(&[]), ExitCode::from(EX_USAGE));
    }

    #[test]
    fn missing_file_returns_ex_noinput() {
        assert_eq!(
            run(&[OsString::from("/nonexistent/robust_fsync_test_file")]),
            ExitCode::from(EX_NOINPUT)
        );
    }
}
