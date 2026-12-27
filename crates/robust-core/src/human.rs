//! Common human-readable byte size formatting (`-h` / `-H`).

const UNITS: &[&str] = &["B", "K", "M", "G", "T", "P", "E"];

/// Format an unsigned byte count in human-readable form (e.g. `512B`, `1.5K`, `12M`).
/// `base` is typically `1024` (`-h`) or `1000` (`-H` / `--si`).
pub fn format_human(bytes: u64, base: u64) -> String {
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= base as f64 && idx + 1 < UNITS.len() {
        val /= base as f64;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes}B")
    } else if val < 10.0 {
        format!("{:.1}{}", val, UNITS[idx])
    } else {
        format!("{:.0}{}", val, UNITS[idx])
    }
}

/// Format a signed byte count in human-readable form (used by `df` for negative available space).
pub fn format_human_signed(bytes: i64, base: u64) -> String {
    if bytes < 0 {
        format!("-{}", format_human(bytes.unsigned_abs(), base))
    } else {
        format_human(bytes as u64, base)
    }
}

/// Parse a FreeBSD `BLOCKSIZE` / `getbsize(3)` string (e.g. `"K"`, `"1K"`, `"2k"`, `"M"`, `"G"`, `"512"`, `"1024"`).
/// Returns byte count clamped to at least 512, or `None` if invalid.
pub fn parse_blocksize(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let last = s.as_bytes()[s.len() - 1];
    let (num_part, mult): (&str, u64) = match last {
        b'k' | b'K' => (&s[..s.len() - 1], 1024),
        b'm' | b'M' => (&s[..s.len() - 1], 1024 * 1024),
        b'g' | b'G' => (&s[..s.len() - 1], 1024 * 1024 * 1024),
        b'b' | b'B' => (&s[..s.len() - 1], 512),
        _ => (s, 1),
    };
    let n: u64 = if num_part.is_empty() {
        1
    } else {
        num_part.parse().ok()?
    };
    let bytes = n.checked_mul(mult)?;
    if bytes == 0 {
        None
    } else {
        Some(bytes.max(512))
    }
}

/// Read the `BLOCKSIZE` environment variable using FreeBSD `getbsize(3)` rules (defaults to 512).
pub fn env_blocksize() -> u64 {
    std::env::var("BLOCKSIZE")
        .ok()
        .and_then(|v| parse_blocksize(&v))
        .unwrap_or(512)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_human_sizes() {
        assert_eq!(format_human(512, 1024), "512B");
        assert_eq!(format_human(1536, 1024), "1.5K");
        assert_eq!(format_human(12 * 1024 * 1024, 1024), "12M");
        assert_eq!(format_human_signed(-2048, 1024), "-2.0K");
    }

    #[test]
    fn parses_bsd_blocksize() {
        assert_eq!(parse_blocksize("K"), Some(1024));
        assert_eq!(parse_blocksize("1k"), Some(1024));
        assert_eq!(parse_blocksize("4K"), Some(4096));
        assert_eq!(parse_blocksize("M"), Some(1024 * 1024));
        assert_eq!(parse_blocksize("G"), Some(1024 * 1024 * 1024));
        assert_eq!(parse_blocksize("512"), Some(512));
        assert_eq!(parse_blocksize("1024"), Some(1024));
        assert_eq!(parse_blocksize("100"), Some(512));
        assert_eq!(parse_blocksize("0"), None);
        assert_eq!(parse_blocksize("abc"), None);
    }
}
