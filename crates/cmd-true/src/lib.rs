use std::ffi::OsString;
use std::process::ExitCode;

use robust_core::CmdResult;

pub fn run(_args: &[OsString]) -> CmdResult {
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_succeeds() {
        assert_eq!(run(&[]), ExitCode::SUCCESS);
        assert_eq!(
            run(&[OsString::from("--help"), OsString::from("ignored")]),
            ExitCode::SUCCESS
        );
    }
}
