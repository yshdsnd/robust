//! Common `--color[=auto|always|never]` handling shared across ROBUST applets.

use crate::stdout_is_tty;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorMode {
    #[default]
    Never,
    Auto,
    Always,
}

impl ColorMode {
    /// Parse a `--color=<when>` value (`always`/`yes`/`force`, `auto`/`tty`/`if-tty`, `never`/`no`/`none`).
    pub fn parse(when: &str) -> Option<Self> {
        match when {
            "always" | "yes" | "force" => Some(Self::Always),
            "auto" | "tty" | "if-tty" => Some(Self::Auto),
            "never" | "no" | "none" => Some(Self::Never),
            _ => None,
        }
    }

    /// Return whether ANSI color sequences should be emitted on stdout.
    pub fn is_enabled(self) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => stdout_is_tty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_color_modes() {
        assert_eq!(ColorMode::parse("always"), Some(ColorMode::Always));
        assert_eq!(ColorMode::parse("auto"), Some(ColorMode::Auto));
        assert_eq!(ColorMode::parse("never"), Some(ColorMode::Never));
        assert_eq!(ColorMode::parse("bogus"), None);
        assert!(ColorMode::Always.is_enabled());
        assert!(!ColorMode::Never.is_enabled());
    }
}
