use std::ffi::OsString;
use std::process::ExitCode;

use robust_core::CmdResult;

pub fn run(_args: &[OsString]) -> CmdResult {
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_fails() {
        assert_eq!(run(&[]), ExitCode::FAILURE);
        assert_eq!(
            run(&[OsString::from("--help"), OsString::from("ignored")]),
            ExitCode::FAILURE
        );
    }
}
