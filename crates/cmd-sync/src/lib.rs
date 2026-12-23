use std::ffi::OsString;
use std::process::ExitCode;

use robust_core::CmdResult;

pub fn run(_args: &[OsString]) -> CmdResult {
    #[cfg(unix)]
    unsafe {
        libc::sync();
    }
    ExitCode::SUCCESS
}
