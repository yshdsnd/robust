//! Lightweight zero-dependency POSIX/BSD `getopt`-style option parser.

use std::ffi::OsString;

use crate::os_str_bytes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opt {
    Short(char, Option<OsString>),
    Long(String, Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptError {
    IllegalOption(char),
    MissingArgument(char),
}

impl OptError {
    /// Print a FreeBSD `getopt(3)`-compatible diagnostic to stderr.
    pub fn print_err(&self, prog: &str) {
        match self {
            Self::IllegalOption(c) => eprintln!("{prog}: illegal option -- {c}"),
            Self::MissingArgument(c) => eprintln!("{prog}: option requires an argument -- {c}"),
        }
    }
}

/// Incremental POSIX/BSD option parser supporting clustered short options (`-la`),
/// attached or separate option arguments (`-fval` / `-f val`), `--` termination,
/// and optional `--long[=val]` parsing.
pub struct OptParser<'a> {
    args: &'a [OsString],
    idx: usize,
    cluster_pos: usize,
    done: bool,
    allow_long: bool,
}

impl<'a> OptParser<'a> {
    /// Create a parser for short options only (standard BSD `getopt(3)` behavior:
    /// `--foo` yields `IllegalOption('-')`).
    pub fn new(args: &'a [OsString]) -> Self {
        Self {
            args,
            idx: 0,
            cluster_pos: 0,
            done: false,
            allow_long: false,
        }
    }

    /// Enable `--long` and `--long=value` parsing (for commands with long options or ROBUST extensions).
    pub fn with_long_opts(mut self) -> Self {
        self.allow_long = true;
        self
    }

    /// Return remaining positional operands after option parsing finishes.
    pub fn rest(&self) -> &'a [OsString] {
        if self.idx <= self.args.len() {
            &self.args[self.idx..]
        } else {
            &[]
        }
    }

    /// Parse the next option according to `optstring` (e.g. `"ab:c"` where `:` marks a required argument).
    pub fn next_opt(&mut self, optstring: &str) -> Result<Option<Opt>, OptError> {
        if self.done || self.idx >= self.args.len() {
            return Ok(None);
        }

        if self.cluster_pos == 0 {
            let b = os_str_bytes(&self.args[self.idx]);
            if b.as_ref() == b"--" {
                self.idx += 1;
                self.done = true;
                return Ok(None);
            }
            if b.len() <= 1 || b[0] != b'-' {
                self.done = true;
                return Ok(None);
            }
            if self.allow_long && b.starts_with(b"--") {
                let s = self.args[self.idx].to_string_lossy().into_owned();
                self.idx += 1;
                return if let Some((k, v)) = s.split_once('=') {
                    Ok(Some(Opt::Long(k.to_string(), Some(v.to_string()))))
                } else {
                    Ok(Some(Opt::Long(s, None)))
                };
            }
            self.cluster_pos = 1;
        }

        let arg = &self.args[self.idx];
        let b = os_str_bytes(arg);
        let ch = b[self.cluster_pos] as char;
        let opt_bytes = optstring.as_bytes();
        let Some(pos) = opt_bytes.iter().position(|&x| x == ch as u8 && x != b':') else {
            self.cluster_pos += 1;
            if self.cluster_pos >= b.len() {
                self.idx += 1;
                self.cluster_pos = 0;
            }
            return Err(OptError::IllegalOption(ch));
        };

        let takes_arg = opt_bytes.get(pos + 1) == Some(&b':');
        if takes_arg {
            let val = if self.cluster_pos + 1 < b.len() {
                let tail = String::from_utf8_lossy(&b[self.cluster_pos + 1..]).into_owned();
                self.idx += 1;
                self.cluster_pos = 0;
                OsString::from(tail)
            } else {
                self.idx += 1;
                self.cluster_pos = 0;
                if self.idx >= self.args.len() {
                    return Err(OptError::MissingArgument(ch));
                }
                let v = self.args[self.idx].clone();
                self.idx += 1;
                v
            };
            Ok(Some(Opt::Short(ch, Some(val))))
        } else {
            self.cluster_pos += 1;
            if self.cluster_pos >= b.len() {
                self.idx += 1;
                self.cluster_pos = 0;
            }
            Ok(Some(Opt::Short(ch, None)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_clustered_and_arg_options() {
        let args = os(&["-pv", "-oout.txt", "-f", "in.txt", "--", "-literal"]);
        let mut p = OptParser::new(&args);
        assert_eq!(p.next_opt("pvo:f:"), Ok(Some(Opt::Short('p', None))));
        assert_eq!(p.next_opt("pvo:f:"), Ok(Some(Opt::Short('v', None))));
        assert_eq!(
            p.next_opt("pvo:f:"),
            Ok(Some(Opt::Short('o', Some(OsString::from("out.txt")))))
        );
        assert_eq!(
            p.next_opt("pvo:f:"),
            Ok(Some(Opt::Short('f', Some(OsString::from("in.txt")))))
        );
        assert_eq!(p.next_opt("pvo:f:"), Ok(None));
        assert_eq!(p.rest(), &os(&["-literal"]));
    }

    #[test]
    fn parses_long_options_and_errors() {
        let args = os(&["--json", "--color=always", "-z"]);
        let mut p = OptParser::new(&args).with_long_opts();
        assert_eq!(
            p.next_opt("a"),
            Ok(Some(Opt::Long("--json".to_string(), None)))
        );
        assert_eq!(
            p.next_opt("a"),
            Ok(Some(Opt::Long(
                "--color".to_string(),
                Some("always".to_string())
            )))
        );
        assert_eq!(p.next_opt("a"), Err(OptError::IllegalOption('z')));
    }
}
