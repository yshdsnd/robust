//! Common file-or-stdin (`"-"`) input helpers with automatic Capsicum sandboxing.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;

use crate::enter_sandbox;

/// Open `path` for reading, treating `"-"` as standard input.
pub fn open_input(path: &Path) -> io::Result<Box<dyn Read>> {
    if path.as_os_str() == "-" {
        Ok(Box::new(io::stdin()))
    } else {
        Ok(Box::new(File::open(path)?))
    }
}

/// Open `path` as a buffered reader, treating `"-"` as standard input.
pub fn open_buf_input(path: &Path) -> io::Result<Box<dyn BufRead>> {
    if path.as_os_str() == "-" {
        Ok(Box::new(BufReader::new(io::stdin())))
    } else {
        Ok(Box::new(BufReader::new(File::open(path)?)))
    }
}

/// Iterate over `files` (or stdin if `files` is empty), calling `f(label, reader)`.
/// Automatically enters Capsicum sandbox when reading exclusively from stdin.
/// Returns `true` if all inputs succeeded, `false` if any failed.
pub fn for_each_buf_input<F>(prog: &str, files: &[OsString], mut f: F) -> bool
where
    F: FnMut(&str, Box<dyn BufRead>) -> io::Result<()>,
{
    if files.is_empty() {
        let _ = enter_sandbox();
        let reader: Box<dyn BufRead> = Box::new(BufReader::new(io::stdin()));
        if let Err(e) = f("-", reader) {
            eprintln!("{prog}: stdin: {e}");
            return false;
        }
        return true;
    }

    let mut all_ok = true;
    for arg in files {
        let label = arg.to_string_lossy();
        match open_buf_input(Path::new(arg)) {
            Ok(reader) => {
                if let Err(e) = f(&label, reader) {
                    eprintln!("{prog}: {label}: {e}");
                    all_ok = false;
                }
            }
            Err(e) => {
                eprintln!("{prog}: {label}: {e}");
                all_ok = false;
            }
        }
    }
    all_ok
}
