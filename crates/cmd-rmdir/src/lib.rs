use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use robust_core::CmdResult;
use robust_core::opt::{Opt, OptParser};

fn parse_args(args: &[OsString]) -> Result<(bool, bool, Vec<OsString>), ()> {
    let mut pflag = false;
    let mut vflag = false;
    let mut parser = OptParser::new(args);

    loop {
        match parser.next_opt("pv") {
            Ok(Some(Opt::Short('p', _))) => pflag = true,
            Ok(Some(Opt::Short('v', _))) => vflag = true,
            Ok(None) => break,
            Ok(_) => return Err(()),
            Err(e) => {
                e.print_err("rmdir");
                return Err(());
            }
        }
    }

    let rest = parser.rest();
    if rest.is_empty() {
        return Err(());
    }

    Ok((pflag, vflag, rest.to_vec()))
}

pub fn run(args: &[OsString]) -> CmdResult {
    let (pflag, vflag, dirs) = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(()) => {
            eprintln!("usage: rmdir [-pv] directory ...");
            return ExitCode::from(2);
        }
    };

    let mut exit_code = ExitCode::SUCCESS;
    for arg in &dirs {
        let path = Path::new(arg);
        if let Err(e) = fs::remove_dir(path) {
            eprintln!("rmdir: {}: {e}", path.display());
            exit_code = ExitCode::FAILURE;
            continue;
        }
        if vflag {
            println!("{}", path.display());
        }
        if pflag {
            let mut cur = PathBuf::from(path);
            while let Some(parent) = cur.parent() {
                if parent.as_os_str().is_empty() || parent == Path::new("/") {
                    break;
                }
                let pbuf = parent.to_path_buf();
                if let Err(e) = fs::remove_dir(&pbuf) {
                    eprintln!("rmdir: {}: {e}", pbuf.display());
                    exit_code = ExitCode::FAILURE;
                    break;
                }
                if vflag {
                    println!("{}", pbuf.display());
                }
                cur = pbuf;
            }
        }
    }

    exit_code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pv_flags() {
        let (p, v, dirs) = parse_args(&[OsString::from("-pv"), OsString::from("a/b")]).unwrap();
        assert!(p && v);
        assert_eq!(dirs, vec![OsString::from("a/b")]);
        assert!(parse_args(&[]).is_err());
    }
}
