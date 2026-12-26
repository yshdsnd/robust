//! Common file mode formatting (`drwxr-xr-x`) and octal/symbolic mode parsing.

/// Format a UNIX `st_mode` bitmask as a 10-character POSIX permission string (e.g. `drwxr-xr-x`).
#[cfg(unix)]
pub fn format_mode_str(mode: u32) -> String {
    let ft = match mode & (libc::S_IFMT as u32) {
        x if x == libc::S_IFDIR as u32 => 'd',
        x if x == libc::S_IFLNK as u32 => 'l',
        x if x == libc::S_IFCHR as u32 => 'c',
        x if x == libc::S_IFBLK as u32 => 'b',
        x if x == libc::S_IFIFO as u32 => 'p',
        x if x == libc::S_IFSOCK as u32 => 's',
        _ => '-',
    };
    let mut s = String::with_capacity(10);
    s.push(ft);
    s.push(if mode & 0o400 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o200 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o100 != 0, mode & 0o4000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s.push(if mode & 0o040 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o020 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o010 != 0, mode & 0o2000 != 0) {
        (true, true) => 's',
        (false, true) => 'S',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s.push(if mode & 0o004 != 0 { 'r' } else { '-' });
    s.push(if mode & 0o002 != 0 { 'w' } else { '-' });
    s.push(match (mode & 0o001 != 0, mode & 0o1000 != 0) {
        (true, true) => 't',
        (false, true) => 'T',
        (true, false) => 'x',
        (false, false) => '-',
    });
    s
}

/// Parse an octal or symbolic file mode string (e.g. `0755`, `u+rwx,go-w`) relative to `base`.
pub fn parse_mode(spec: &str, base: u32) -> Result<u32, String> {
    if spec.is_empty() {
        return Err(format!("invalid file mode: {spec}"));
    }
    if spec.bytes().all(|b| matches!(b, b'0'..=b'7')) {
        return u32::from_str_radix(spec, 8).map_err(|_| format!("invalid file mode: {spec}"));
    }
    let mut mode = base;
    for clause in spec.split(',') {
        if clause.is_empty() {
            return Err(format!("invalid file mode: {spec}"));
        }
        let bytes = clause.as_bytes();
        let mut i = 0;
        let mut who: u32 = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'u' => who |= 0o4700,
                b'g' => who |= 0o2070,
                b'o' => who |= 0o1007,
                b'a' => who |= 0o7777,
                _ => break,
            }
            i += 1;
        }
        if who == 0 {
            who = 0o7777;
        }
        if i >= bytes.len() {
            return Err(format!("invalid file mode: {spec}"));
        }
        while i < bytes.len() {
            let op = bytes[i];
            if !matches!(op, b'+' | b'-' | b'=') {
                return Err(format!("invalid file mode: {spec}"));
            }
            i += 1;
            let mut perm: u32 = 0;
            while i < bytes.len() && !matches!(bytes[i], b'+' | b'-' | b'=') {
                match bytes[i] {
                    b'r' => perm |= 0o444,
                    b'w' => perm |= 0o222,
                    b'x' | b'X' => perm |= 0o111,
                    b's' => perm |= 0o6000,
                    b't' => perm |= 0o1000,
                    _ => return Err(format!("invalid file mode: {spec}")),
                }
                i += 1;
            }
            let masked = perm & who;
            match op {
                b'+' => mode |= masked,
                b'-' => mode &= !masked,
                b'=' => mode = (mode & !who) | masked,
                _ => unreachable!(),
            }
        }
    }
    Ok(mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_and_parses_modes() {
        assert_eq!(parse_mode("0755", 0).unwrap(), 0o755);
        assert_eq!(parse_mode("u=rwx,go=rx", 0).unwrap(), 0o755);
        assert_eq!(parse_mode("g-w,o-rwx", 0o777).unwrap(), 0o750);
        assert!(parse_mode("badmode", 0).is_err());
        #[cfg(unix)]
        {
            assert_eq!(format_mode_str((libc::S_IFDIR as u32) | 0o755), "drwxr-xr-x");
            assert_eq!(format_mode_str((libc::S_IFREG as u32) | 0o4755), "-rwsr-xr-x");
        }
    }
}
