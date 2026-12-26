//! POSIX shell/fnmatch glob pattern matching (`*`, `?`, `[...]`, `[[:class:]]`).

/// Match a POSIX glob pattern (`*`, `?`, `[...]`, `[[:class:]]`, `\`) against `text`.
pub fn glob_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_slice(&p, &t)
}

/// Match a POSIX glob pattern with optional ASCII case-insensitivity.
pub fn glob_match_ci(pat: &str, text: &str, ignore_case: bool) -> bool {
    if ignore_case {
        glob_match(&pat.to_ascii_lowercase(), &text.to_ascii_lowercase())
    } else {
        glob_match(pat, text)
    }
}

fn glob_match_slice(p: &[char], t: &[char]) -> bool {
    let mut pi = 0;
    let mut ti = 0;
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0;

    while ti < t.len() {
        if pi < p.len() {
            match p[pi] {
                '\\' if pi + 1 < p.len() => {
                    if p[pi + 1] == t[ti] {
                        pi += 2;
                        ti += 1;
                        continue;
                    }
                }
                '?' => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                '*' => {
                    star_pi = Some(pi);
                    star_ti = ti;
                    pi += 1;
                    continue;
                }
                '[' => {
                    if let Some((matched, next_pi)) = match_bracket(&p[pi..], t[ti]) {
                        if matched {
                            pi += next_pi;
                            ti += 1;
                            continue;
                        }
                    } else if p[pi] == t[ti] {
                        pi += 1;
                        ti += 1;
                        continue;
                    }
                }
                c if c == t[ti] => {
                    pi += 1;
                    ti += 1;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }

    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn match_bracket(p: &[char], ch: char) -> Option<(bool, usize)> {
    let mut i = 1;
    if i >= p.len() {
        return None;
    }
    let neg = if p[i] == '!' || p[i] == '^' {
        i += 1;
        true
    } else {
        false
    };
    let mut matched = false;
    let start = i;
    while i < p.len() {
        if p[i] == ']' && i > start {
            return Some((if neg { !matched } else { matched }, i + 1));
        }
        if p[i] == '[' && i + 1 < p.len() && p[i + 1] == ':' {
            if let Some(end_rel) = (i + 2..p.len().saturating_sub(1))
                .find(|&k| p[k] == ':' && p[k + 1] == ']')
            {
                let cname: String = p[i + 2..end_rel].iter().collect();
                let hit = match cname.as_str() {
                    "space" => ch.is_whitespace(),
                    "blank" => ch == ' ' || ch == '\t',
                    "digit" => ch.is_ascii_digit(),
                    "alpha" => ch.is_ascii_alphabetic(),
                    "alnum" => ch.is_ascii_alphanumeric(),
                    "upper" => ch.is_ascii_uppercase(),
                    "lower" => ch.is_ascii_lowercase(),
                    "xdigit" => ch.is_ascii_hexdigit(),
                    "punct" => ch.is_ascii_punctuation(),
                    "cntrl" => ch.is_ascii_control(),
                    "graph" => ch.is_ascii_graphic(),
                    "print" => ch.is_ascii_graphic() || ch == ' ',
                    _ => false,
                };
                if hit {
                    matched = true;
                }
                i = end_rel + 2;
                continue;
            }
        }
        if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
            if ch >= p[i] && ch <= p[i + 2] {
                matched = true;
            }
            i += 3;
        } else {
            if ch == p[i] {
                matched = true;
            }
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_globs_and_posix_classes() {
        assert!(glob_match("*.rs", "main.rs"));
        assert!(!glob_match("*.rs", "main.c"));
        assert!(glob_match("inet6[[:space:]]*", "inet6 fe80::1"));
        assert!(glob_match("[!0-9]abc", "xabc"));
        assert!(!glob_match("[!0-9]abc", "5abc"));
        assert!(glob_match_ci("*.RS", "main.rs", true));
        assert!(!glob_match_ci("*.RS", "main.rs", false));
    }
}
