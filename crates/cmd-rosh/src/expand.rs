//! POSIX shell word expansion, arithmetic evaluation, and glob matching.

use std::fs;
use std::path::Path;

use crate::eval::Shell;

/// Match a POSIX shell glob pattern (`*`, `?`, `[...]`) against `text`.
pub fn glob_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_slice(&p, &t)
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
    // p[0] == '['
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
        // POSIX character class [:class:]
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

/// Expand a single word to a single string (no field splitting / globbing — used for assignments, redirs, case).
pub fn expand_word_nosplit(word: &str, sh: &mut Shell) -> Result<String, String> {
    if let Some(eq) = expand_equals(word, sh)? {
        return Ok(eq);
    }
    let word = expand_tilde(word, sh);
    let pieces = expand_word_pieces(&word, sh)?;
    Ok(pieces.into_iter().map(|(s, _, _)| s).collect())
}

/// Expand a list of raw words into final argument strings (with IFS splitting and pathname globbing).
pub fn expand_words(words: &[String], sh: &mut Shell) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for w in words {
        // Special handling for "$@" when quoted
        if w == "\"$@\"" {
            out.extend(sh.positional.iter().cloned());
            continue;
        }
        if let Some(eq) = expand_equals(w, sh)? {
            out.push(eq);
            continue;
        }
        let tilde_w = expand_tilde(w, sh);
        let pieces = expand_word_pieces(&tilde_w, sh)?;
        if pieces.is_empty() {
            continue;
        }
        let split = split_by_ifs(&pieces, sh);
        for (field, had_unquoted_glob) in split {
            if !sh.opts.noglob && had_unquoted_glob {
                let mut matches = expand_glob_path(&field);
                if matches.is_empty() {
                    out.push(field);
                } else {
                    matches.sort();
                    out.extend(matches);
                }
            } else {
                out.push(field);
            }
        }
    }
    Ok(out)
}

/// Expand a heredoc body (only `$` parameter/arith/cmd-subst and `\`, no quotes removed).
pub fn expand_heredoc(body: &str, sh: &mut Shell) -> Result<String, String> {
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    let mut out = String::with_capacity(body.len());
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() && matches!(chars[i + 1], '$' | '`' | '\\' | '\n') => {
                if chars[i + 1] != '\n' {
                    out.push(chars[i + 1]);
                }
                i += 2;
            }
            '$' => {
                let s = expand_dollar(&chars, &mut i, sh, true)?;
                out.push_str(&s);
            }
            '`' => {
                let s = expand_backtick(&chars, &mut i, sh)?;
                out.push_str(&s);
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(out)
}

fn expand_equals(word: &str, sh: &Shell) -> Result<Option<String>, String> {
    if sh.posix_sh_mode && !sh.interactive {
        return Ok(None);
    }
    let Some(cmd) = word.strip_prefix('=') else {
        return Ok(None);
    };
    if cmd.is_empty() {
        return Ok(None);
    }
    let mut chars = cmd.chars();
    let first_ok = chars
        .next()
        .map(|c| c.is_ascii_alphanumeric() || c == '_')
        .unwrap_or(false);
    if !first_ok
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'))
    {
        return Ok(None);
    }
    if let Some(path) = sh.find_in_path(cmd) {
        Ok(Some(path.to_string_lossy().into_owned()))
    } else {
        Err(format!("{cmd} not found"))
    }
}

fn expand_tilde(word: &str, sh: &Shell) -> String {
    if !word.starts_with('~') {
        return word.to_string();
    }
    let slash_pos = word.find('/').unwrap_or(word.len());
    let prefix = &word[1..slash_pos];
    if prefix.is_empty() {
        if let Some(home) = sh.get_var("HOME") {
            return format!("{home}{}", &word[slash_pos..]);
        }
    }
    word.to_string()
}

/// Decode ANSI-C `$'...'` escape sequences (POSIX.1-2024).
fn decode_ansi_c_quote(chars: &[char], i: &mut usize) -> String {
    let n = chars.len();
    // chars[*i] == '$' and chars[*i + 1] == '\''
    *i += 2;
    let mut out = String::new();
    while *i < n && chars[*i] != '\'' {
        if chars[*i] == '\\' && *i + 1 < n {
            *i += 1;
            match chars[*i] {
                'a' => { out.push('\x07'); *i += 1; }
                'b' => { out.push('\x08'); *i += 1; }
                'e' | 'E' => { out.push('\x1b'); *i += 1; }
                'f' => { out.push('\x0c'); *i += 1; }
                'n' => { out.push('\n'); *i += 1; }
                'r' => { out.push('\r'); *i += 1; }
                't' => { out.push('\t'); *i += 1; }
                'v' => { out.push('\x0b'); *i += 1; }
                '\\' => { out.push('\\'); *i += 1; }
                '\'' => { out.push('\''); *i += 1; }
                '"' => { out.push('"'); *i += 1; }
                'x' => {
                    *i += 1;
                    let mut hex = String::new();
                    while *i < n && hex.len() < 2 && chars[*i].is_ascii_hexdigit() {
                        hex.push(chars[*i]);
                        *i += 1;
                    }
                    if let Ok(v) = u8::from_str_radix(&hex, 16) {
                        out.push(v as char);
                    }
                }
                c if ('0'..='7').contains(&c) => {
                    let mut oct = String::new();
                    while *i < n && oct.len() < 3 && ('0'..='7').contains(&chars[*i]) {
                        oct.push(chars[*i]);
                        *i += 1;
                    }
                    if let Ok(v) = u8::from_str_radix(&oct, 8) {
                        out.push(v as char);
                    }
                }
                other => {
                    out.push('\\');
                    out.push(other);
                    *i += 1;
                }
            }
        } else {
            out.push(chars[*i]);
            *i += 1;
        }
    }
    if *i < n && chars[*i] == '\'' {
        *i += 1;
    }
    out
}

/// Returns `(text, splittable_by_ifs, globbable)` pieces.
/// Per POSIX, IFS field splitting ONLY applies to unquoted results of expansions
/// (`$var`, `$(...)`, `$((...))`, `` `...` ``), NEVER to literal characters!
fn expand_word_pieces(word: &str, sh: &mut Shell) -> Result<Vec<(String, bool, bool)>, String> {
    let chars: Vec<char> = word.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut pieces: Vec<(String, bool, bool)> = Vec::new();
    let mut cur = String::new();
    let mut cur_quoted = false;

    let flush = |pieces: &mut Vec<(String, bool, bool)>, cur: &mut String, q: bool| {
        if !cur.is_empty() {
            // Literal characters: never IFS-split; globbable only if unquoted
            pieces.push((std::mem::take(cur), false, !q));
        }
    };

    while i < n {
        match chars[i] {
            '\\' if i + 1 < n => {
                if !cur_quoted {
                    flush(&mut pieces, &mut cur, false);
                    cur_quoted = true;
                }
                cur.push(chars[i + 1]);
                i += 2;
            }
            '\'' => {
                flush(&mut pieces, &mut cur, cur_quoted);
                i += 1;
                let mut lit = String::new();
                while i < n && chars[i] != '\'' {
                    lit.push(chars[i]);
                    i += 1;
                }
                if i < n {
                    i += 1;
                }
                pieces.push((lit, false, false));
                cur_quoted = false;
            }
            '"' => {
                flush(&mut pieces, &mut cur, cur_quoted);
                i += 1;
                let mut dq = String::new();
                while i < n && chars[i] != '"' {
                    match chars[i] {
                        '\\' if i + 1 < n
                            && matches!(chars[i + 1], '$' | '`' | '"' | '\\' | '\n') =>
                        {
                            if chars[i + 1] != '\n' {
                                dq.push(chars[i + 1]);
                            }
                            i += 2;
                        }
                        '$' => {
                            let s = expand_dollar(&chars, &mut i, sh, true)?;
                            dq.push_str(&s);
                        }
                        '`' => {
                            let s = expand_backtick(&chars, &mut i, sh)?;
                            dq.push_str(&s);
                        }
                        c => {
                            dq.push(c);
                            i += 1;
                        }
                    }
                }
                if i < n {
                    i += 1;
                }
                pieces.push((dq, false, false));
                cur_quoted = false;
            }
            '$' if i + 1 < n && chars[i + 1] == '\'' => {
                flush(&mut pieces, &mut cur, cur_quoted);
                cur_quoted = false;
                let lit = decode_ansi_c_quote(&chars, &mut i);
                pieces.push((lit, false, false));
            }
            '$' => {
                flush(&mut pieces, &mut cur, cur_quoted);
                cur_quoted = false;
                let s = expand_dollar(&chars, &mut i, sh, false)?;
                if !s.is_empty() {
                    pieces.push((s, true, true));
                }
            }
            '`' => {
                flush(&mut pieces, &mut cur, cur_quoted);
                cur_quoted = false;
                let s = expand_backtick(&chars, &mut i, sh)?;
                if !s.is_empty() {
                    pieces.push((s, true, true));
                }
            }
            c => {
                if cur_quoted {
                    flush(&mut pieces, &mut cur, true);
                    cur_quoted = false;
                }
                cur.push(c);
                i += 1;
            }
        }
    }
    flush(&mut pieces, &mut cur, cur_quoted);
    Ok(pieces)
}

fn expand_backtick(chars: &[char], i: &mut usize, sh: &mut Shell) -> Result<String, String> {
    let n = chars.len();
    *i += 1; // skip opening `
    let mut cmd = String::new();
    while *i < n && chars[*i] != '`' {
        if chars[*i] == '\\' && *i + 1 < n && matches!(chars[*i + 1], '$' | '`' | '\\') {
            cmd.push(chars[*i + 1]);
            *i += 2;
        } else {
            cmd.push(chars[*i]);
            *i += 1;
        }
    }
    if *i < n {
        *i += 1;
    }
    sh.capture_command(&cmd)
}

fn expand_dollar(
    chars: &[char],
    i: &mut usize,
    sh: &mut Shell,
    _in_dquote: bool,
) -> Result<String, String> {
    let n = chars.len();
    *i += 1; // skip '$'
    if *i >= n {
        return Ok("$".to_string());
    }
    match chars[*i] {
        '(' => {
            if *i + 1 < n && chars[*i + 1] == '(' {
                // Arithmetic $(( ... ))
                *i += 2;
                let start = *i;
                let mut depth = 0usize;
                while *i < n {
                    if chars[*i] == ')' && *i + 1 < n && chars[*i + 1] == ')' && depth == 0 {
                        break;
                    }
                    if chars[*i] == '(' {
                        depth += 1;
                    } else if chars[*i] == ')' && depth > 0 {
                        depth -= 1;
                    }
                    *i += 1;
                }
                let raw: String = chars[start..*i].iter().collect();
                if *i + 1 < n {
                    *i += 2;
                }
                let expanded = expand_heredoc(&raw, sh)?;
                let val = eval_arith(&expanded, sh)?;
                return Ok(val.to_string());
            }
            // Command substitution $( ... )
            *i += 1;
            let cmd = crate::ast::scan_cmd_subst_body(chars, i)?;
            sh.capture_command(&cmd)
        }
        '{' => {
            *i += 1;
            let start = *i;
            let mut depth = 1usize;
            while *i < n && depth > 0 {
                match chars[*i] {
                    '\\' if *i + 1 < n => *i += 2,
                    '{' => {
                        depth += 1;
                        *i += 1;
                    }
                    '}' => {
                        depth -= 1;
                        if depth > 0 {
                            *i += 1;
                        }
                    }
                    _ => *i += 1,
                }
            }
            let inner: String = chars[start..*i].iter().collect();
            if *i < n && chars[*i] == '}' {
                *i += 1;
            }
            expand_braced_param(&inner, sh)
        }
        '?' => {
            *i += 1;
            Ok(sh.last_status.to_string())
        }
        '$' => {
            *i += 1;
            Ok(std::process::id().to_string())
        }
        '!' => {
            *i += 1;
            Ok(sh.last_bg_pid.map(|p| p.to_string()).unwrap_or_default())
        }
        '#' => {
            *i += 1;
            Ok(sh.positional.len().to_string())
        }
        '@' | '*' => {
            *i += 1;
            let sep = sh
                .get_var("IFS")
                .and_then(|s| s.chars().next())
                .map(|c| c.to_string())
                .unwrap_or_else(|| " ".to_string());
            Ok(sh.positional.join(&sep))
        }
        '-' => {
            *i += 1;
            Ok(sh.opts.flag_string())
        }
        c if c.is_ascii_digit() => {
            *i += 1;
            let idx = (c as u8 - b'0') as usize;
            Ok(sh.get_positional(idx).unwrap_or_default())
        }
        c if c.is_ascii_alphabetic() || c == '_' => {
            let start = *i;
            while *i < n && (chars[*i].is_ascii_alphanumeric() || chars[*i] == '_') {
                *i += 1;
            }
            let name: String = chars[start..*i].iter().collect();
            match sh.get_var(&name) {
                Some(v) => Ok(v),
                None if sh.opts.nounset => Err(format!("{name}: parameter not set")),
                None => Ok(String::new()),
            }
        }
        _ => Ok("$".to_string()),
    }
}

fn expand_braced_param(inner: &str, sh: &mut Shell) -> Result<String, String> {
    if let Some(name) = inner.strip_prefix('#') {
        if !name.is_empty()
            && !name.contains(':')
            && !name.contains('-')
            && !name.contains('=')
            && !name.contains('?')
            && !name.contains('+')
        {
            let val = get_special_or_var(name, sh).unwrap_or_default();
            return Ok(val.chars().count().to_string());
        }
    }

    // Parse variable name prefix
    let bytes = inner.as_bytes();
    let mut end = 0;
    if !bytes.is_empty() && matches!(bytes[0], b'?' | b'$' | b'!' | b'#' | b'@' | b'*' | b'-') {
        end = 1;
    } else if !bytes.is_empty() && bytes[0].is_ascii_digit() {
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
    } else {
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
            end += 1;
        }
    }

    let name = &inner[..end];
    let rest = &inner[end..];
    if rest.is_empty() {
        return match get_special_or_var(name, sh) {
            Some(v) => Ok(v),
            None if sh.opts.nounset => Err(format!("{name}: parameter not set")),
            None => Ok(String::new()),
        };
    }

    let val = get_special_or_var(name, sh);

    // Prefix / suffix pattern removal: ##, #, %%, %
    if let Some(pat_raw) = rest.strip_prefix("##") {
        let pat = expand_word_nosplit(pat_raw, sh)?;
        let s = val.unwrap_or_default();
        return Ok(remove_prefix(&s, &pat, true));
    }
    if let Some(pat_raw) = rest.strip_prefix('#') {
        let pat = expand_word_nosplit(pat_raw, sh)?;
        let s = val.unwrap_or_default();
        return Ok(remove_prefix(&s, &pat, false));
    }
    if let Some(pat_raw) = rest.strip_prefix("%%") {
        let pat = expand_word_nosplit(pat_raw, sh)?;
        let s = val.unwrap_or_default();
        return Ok(remove_suffix(&s, &pat, true));
    }
    if let Some(pat_raw) = rest.strip_prefix('%') {
        let pat = expand_word_nosplit(pat_raw, sh)?;
        let s = val.unwrap_or_default();
        return Ok(remove_suffix(&s, &pat, false));
    }

    // Default / assign / error / alt: :-, -, :=, =, :?, ?, :+, +
    let (check_empty, op_rest) = if let Some(r) = rest.strip_prefix(':') {
        (true, r)
    } else {
        (false, rest)
    };
    let is_unset_or_empty = match &val {
        None => true,
        Some(v) => check_empty && v.is_empty(),
    };

    if let Some(word_raw) = op_rest.strip_prefix('-') {
        if is_unset_or_empty {
            expand_word_nosplit(word_raw, sh)
        } else {
            Ok(val.unwrap_or_default())
        }
    } else if let Some(word_raw) = op_rest.strip_prefix('=') {
        if is_unset_or_empty {
            let v = expand_word_nosplit(word_raw, sh)?;
            sh.set_var(name, &v)?;
            Ok(v)
        } else {
            Ok(val.unwrap_or_default())
        }
    } else if let Some(word_raw) = op_rest.strip_prefix('?') {
        if is_unset_or_empty {
            let msg = if word_raw.is_empty() {
                "parameter null or not set".to_string()
            } else {
                expand_word_nosplit(word_raw, sh)?
            };
            Err(format!("{name}: {msg}"))
        } else {
            Ok(val.unwrap_or_default())
        }
    } else if let Some(word_raw) = op_rest.strip_prefix('+') {
        if is_unset_or_empty {
            Ok(String::new())
        } else {
            expand_word_nosplit(word_raw, sh)
        }
    } else {
        Err(format!("bad substitution: ${{{inner}}}"))
    }
}

fn get_special_or_var(name: &str, sh: &Shell) -> Option<String> {
    match name {
        "?" => Some(sh.last_status.to_string()),
        "$" => Some(std::process::id().to_string()),
        "!" => Some(sh.last_bg_pid.map(|p| p.to_string()).unwrap_or_default()),
        "#" => Some(sh.positional.len().to_string()),
        "@" | "*" => Some(sh.positional.join(" ")),
        "-" => Some(sh.opts.flag_string()),
        _ if name.chars().all(|c| c.is_ascii_digit()) => {
            let idx = name.parse::<usize>().ok()?;
            sh.get_positional(idx)
        }
        _ => sh.get_var(name),
    }
}

fn remove_prefix(s: &str, pat: &str, longest: bool) -> String {
    let indices: Vec<usize> = s.char_indices().map(|(i, _)| i).chain(std::iter::once(s.len())).collect();
    if longest {
        for &end in indices.iter().rev() {
            if glob_match(pat, &s[..end]) {
                return s[end..].to_string();
            }
        }
    } else {
        for &end in &indices {
            if glob_match(pat, &s[..end]) {
                return s[end..].to_string();
            }
        }
    }
    s.to_string()
}

fn remove_suffix(s: &str, pat: &str, longest: bool) -> String {
    let indices: Vec<usize> = s.char_indices().map(|(i, _)| i).chain(std::iter::once(s.len())).collect();
    if longest {
        for &start in &indices {
            if glob_match(pat, &s[start..]) {
                return s[..start].to_string();
            }
        }
    } else {
        for &start in indices.iter().rev() {
            if glob_match(pat, &s[start..]) {
                return s[..start].to_string();
            }
        }
    }
    s.to_string()
}

fn split_by_ifs(pieces: &[(String, bool, bool)], sh: &Shell) -> Vec<(String, bool)> {
    let ifs = sh.get_var("IFS").unwrap_or_else(|| " \t\n".to_string());
    if ifs.is_empty() {
        let joined: String = pieces.iter().map(|(s, _, _)| s.as_str()).collect();
        let has_glob = pieces
            .iter()
            .any(|(s, _, globbable)| *globbable && s.contains(['*', '?', '[']));
        return vec![(joined, has_glob)];
    }

    let mut fields: Vec<(String, bool)> = Vec::new();
    let mut cur = String::new();
    let mut cur_has_glob = false;
    let mut cur_has_content = false;

    for (text, splittable, globbable) in pieces {
        if !*splittable {
            if *globbable && text.contains(['*', '?', '[']) {
                cur_has_glob = true;
            }
            cur.push_str(text);
            cur_has_content = true;
            continue;
        }
        for ch in text.chars() {
            if ifs.contains(ch) {
                if cur_has_content {
                    fields.push((std::mem::take(&mut cur), cur_has_glob));
                    cur_has_glob = false;
                    cur_has_content = false;
                }
            } else {
                if *globbable && matches!(ch, '*' | '?' | '[') {
                    cur_has_glob = true;
                }
                cur.push(ch);
                cur_has_content = true;
            }
        }
    }
    if cur_has_content {
        fields.push((cur, cur_has_glob));
    }
    fields
}

fn expand_glob_path(pattern: &str) -> Vec<String> {
    let (dir_str, file_pat) = match pattern.rfind('/') {
        Some(idx) => (&pattern[..=idx], &pattern[idx + 1..]),
        None => ("", pattern),
    };
    let dir_path = if dir_str.is_empty() {
        Path::new(".")
    } else {
        Path::new(dir_str)
    };
    let Ok(entries) = fs::read_dir(dir_path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ent in entries.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !file_pat.starts_with('.') {
            continue;
        }
        if glob_match(file_pat, &name) {
            out.push(format!("{dir_str}{name}"));
        }
    }
    out
}

// =========================================================================
// POSIX 64-bit integer arithmetic evaluator for $(( ... ))
// =========================================================================

pub fn eval_arith(expr: &str, sh: &mut Shell) -> Result<i64, String> {
    let mut p = ArithParser::new(expr, sh);
    p.skip_ws();
    if p.eof() {
        return Ok(0);
    }
    let v = p.parse_assign()?;
    p.skip_ws();
    if !p.eof() {
        return Err(format!("arithmetic syntax error near `{}`", &expr[p.pos..]));
    }
    Ok(v)
}

struct ArithParser<'a> {
    src: &'a [u8],
    pos: usize,
    sh: &'a mut Shell,
}

impl<'a> ArithParser<'a> {
    fn new(s: &'a str, sh: &'a mut Shell) -> Self {
        Self {
            src: s.as_bytes(),
            pos: 0,
            sh,
        }
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn starts_with(&self, s: &str) -> bool {
        self.src[self.pos..].starts_with(s.as_bytes())
    }

    fn parse_assign(&mut self) -> Result<i64, String> {
        self.skip_ws();
        let save = self.pos;
        if let Some(name) = self.try_read_ident() {
            self.skip_ws();
            let op = if self.starts_with("+=") {
                Some("+=")
            } else if self.starts_with("-=") {
                Some("-=")
            } else if self.starts_with("*=") {
                Some("*=")
            } else if self.starts_with("/=") {
                Some("/=")
            } else if self.starts_with("%=") {
                Some("%=")
            } else if self.starts_with("=") && !self.starts_with("==") {
                Some("=")
            } else {
                None
            };
            if let Some(op) = op {
                self.pos += op.len();
                let rhs = self.parse_assign()?;
                let cur = self.get_arith_var(&name);
                let new_v = match op {
                    "=" => rhs,
                    "+=" => cur.wrapping_add(rhs),
                    "-=" => cur.wrapping_sub(rhs),
                    "*=" => cur.wrapping_mul(rhs),
                    "/=" => {
                        if rhs == 0 {
                            return Err("division by zero".to_string());
                        }
                        cur.wrapping_div(rhs)
                    }
                    "%=" => {
                        if rhs == 0 {
                            return Err("division by zero".to_string());
                        }
                        cur.wrapping_rem(rhs)
                    }
                    _ => unreachable!(),
                };
                self.sh.set_var(&name, &new_v.to_string())?;
                return Ok(new_v);
            }
        }
        self.pos = save;
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Result<i64, String> {
        let c = self.parse_lor()?;
        self.skip_ws();
        if self.peek() == Some(b'?') {
            self.pos += 1;
            let t = self.parse_assign()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err("expected `:' in ternary expression".to_string());
            }
            self.pos += 1;
            let f = self.parse_ternary()?;
            return Ok(if c != 0 { t } else { f });
        }
        Ok(c)
    }

    fn parse_lor(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_land()?;
        loop {
            self.skip_ws();
            if self.starts_with("||") {
                self.pos += 2;
                let rhs = self.parse_land()?;
                lhs = if lhs != 0 || rhs != 0 { 1 } else { 0 };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_land(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_bitor()?;
        loop {
            self.skip_ws();
            if self.starts_with("&&") {
                self.pos += 2;
                let rhs = self.parse_bitor()?;
                lhs = if lhs != 0 && rhs != 0 { 1 } else { 0 };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_bitor(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_bitxor()?;
        loop {
            self.skip_ws();
            if self.peek() == Some(b'|') && !self.starts_with("||") {
                self.pos += 1;
                lhs |= self.parse_bitxor()?;
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_bitxor(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_bitand()?;
        loop {
            self.skip_ws();
            if self.peek() == Some(b'^') {
                self.pos += 1;
                lhs ^= self.parse_bitand()?;
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_bitand(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_eq()?;
        loop {
            self.skip_ws();
            if self.peek() == Some(b'&') && !self.starts_with("&&") {
                self.pos += 1;
                lhs &= self.parse_eq()?;
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_eq(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_rel()?;
        loop {
            self.skip_ws();
            if self.starts_with("==") {
                self.pos += 2;
                let rhs = self.parse_rel()?;
                lhs = if lhs == rhs { 1 } else { 0 };
            } else if self.starts_with("!=") {
                self.pos += 2;
                let rhs = self.parse_rel()?;
                lhs = if lhs != rhs { 1 } else { 0 };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_rel(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_shift()?;
        loop {
            self.skip_ws();
            if self.starts_with("<=") {
                self.pos += 2;
                lhs = if lhs <= self.parse_shift()? { 1 } else { 0 };
            } else if self.starts_with(">=") {
                self.pos += 2;
                lhs = if lhs >= self.parse_shift()? { 1 } else { 0 };
            } else if self.peek() == Some(b'<') && !self.starts_with("<<") {
                self.pos += 1;
                lhs = if lhs < self.parse_shift()? { 1 } else { 0 };
            } else if self.peek() == Some(b'>') && !self.starts_with(">>") {
                self.pos += 1;
                lhs = if lhs > self.parse_shift()? { 1 } else { 0 };
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_shift(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_add()?;
        loop {
            self.skip_ws();
            if self.starts_with("<<") {
                self.pos += 2;
                let rhs = self.parse_add()?;
                lhs = lhs.wrapping_shl(rhs as u32);
            } else if self.starts_with(">>") {
                self.pos += 2;
                let rhs = self.parse_add()?;
                lhs = lhs.wrapping_shr(rhs as u32);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_add(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_mul()?;
        loop {
            self.skip_ws();
            if self.peek() == Some(b'+') && !self.starts_with("++") {
                self.pos += 1;
                lhs = lhs.wrapping_add(self.parse_mul()?);
            } else if self.peek() == Some(b'-') && !self.starts_with("--") {
                self.pos += 1;
                lhs = lhs.wrapping_sub(self.parse_mul()?);
            } else {
                break;
            }
        }
        Ok(lhs)
    }

    fn parse_mul(&mut self) -> Result<i64, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    lhs = lhs.wrapping_mul(self.parse_unary()?);
                }
                Some(b'/') => {
                    self.pos += 1;
                    let r = self.parse_unary()?;
                    if r == 0 {
                        return Err("division by zero".to_string());
                    }
                    lhs = lhs.wrapping_div(r);
                }
                Some(b'%') => {
                    self.pos += 1;
                    let r = self.parse_unary()?;
                    if r == 0 {
                        return Err("division by zero".to_string());
                    }
                    lhs = lhs.wrapping_rem(r);
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<i64, String> {
        self.skip_ws();
        if self.starts_with("++") {
            self.pos += 2;
            self.skip_ws();
            let name = self
                .try_read_ident()
                .ok_or_else(|| "expected variable after ++".to_string())?;
            let v = self.get_arith_var(&name).wrapping_add(1);
            self.sh.set_var(&name, &v.to_string())?;
            return Ok(v);
        }
        if self.starts_with("--") {
            self.pos += 2;
            self.skip_ws();
            let name = self
                .try_read_ident()
                .ok_or_else(|| "expected variable after --".to_string())?;
            let v = self.get_arith_var(&name).wrapping_sub(1);
            self.sh.set_var(&name, &v.to_string())?;
            return Ok(v);
        }
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(self.parse_unary()?.wrapping_neg())
            }
            Some(b'!') => {
                self.pos += 1;
                Ok(if self.parse_unary()? == 0 { 1 } else { 0 })
            }
            Some(b'~') => {
                self.pos += 1;
                Ok(!self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<i64, String> {
        self.skip_ws();
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let v = self.parse_assign()?;
            self.skip_ws();
            if self.peek() != Some(b')') {
                return Err("expected `)' in arithmetic expression".to_string());
            }
            self.pos += 1;
            return Ok(v);
        }
        if let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                let start = self.pos;
                while self.pos < self.src.len()
                    && (self.src[self.pos].is_ascii_alphanumeric() || self.src[self.pos] == b'_')
                {
                    self.pos += 1;
                }
                let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
                let val = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    i64::from_str_radix(hex, 16)
                } else if s.starts_with('0') && s.len() > 1 {
                    i64::from_str_radix(&s[1..], 8)
                } else {
                    s.parse::<i64>()
                };
                return val.map_err(|_| format!("invalid integer `{s}'"));
            }
        }
        if let Some(name) = self.try_read_ident() {
            let v = self.get_arith_var(&name);
            self.skip_ws();
            if self.starts_with("++") {
                self.pos += 2;
                self.sh.set_var(&name, &v.wrapping_add(1).to_string())?;
            } else if self.starts_with("--") {
                self.pos += 2;
                self.sh.set_var(&name, &v.wrapping_sub(1).to_string())?;
            }
            return Ok(v);
        }
        Err("invalid arithmetic expression".to_string())
    }

    fn try_read_ident(&mut self) -> Option<String> {
        let start = self.pos;
        let first = *self.src.get(start)?;
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return None;
        }
        self.pos += 1;
        while self.pos < self.src.len()
            && (self.src[self.pos].is_ascii_alphanumeric() || self.src[self.pos] == b'_')
        {
            self.pos += 1;
        }
        Some(String::from_utf8_lossy(&self.src[start..self.pos]).into_owned())
    }

    fn get_arith_var(&self, name: &str) -> i64 {
        self.sh
            .get_var(name)
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0)
    }
}
