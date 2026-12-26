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
}
