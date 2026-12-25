//! Pure-Rust Markdown renderer for `less --md` / `less --markdown`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

/// Remove ANSI CSI escape sequences (e.g. `\x1b[1;36m`).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for nc in chars.by_ref() {
                if ('@'..='~').contains(&nc) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Terminal display width of a single Unicode scalar value (East Asian Width = W/F -> 2).
fn char_width(c: char) -> usize {
    let u = c as u32;
    if c.is_control()
        || (0x0300..=0x036F).contains(&u) // Combining Diacritical Marks
        || (0xFE00..=0xFE0F).contains(&u) // Variation Selectors
        || u == 0x200D // Zero Width Joiner
    {
        return 0;
    }
    if (0x1100..=0x115F).contains(&u)
        || (0x231A..=0x231B).contains(&u) // ⌚⌛
        || (0x2329..=0x232A).contains(&u)
        || (0x23E9..=0x23EC).contains(&u) // ⏩-⏬
        || u == 0x23F0
        || u == 0x23F3
        || (0x25FD..=0x25FE).contains(&u) // ◽◾
        || (0x2614..=0x2615).contains(&u) // ☔☕
        || (0x2648..=0x2653).contains(&u) // ♈-♓
        || matches!(
            u,
            0x267F | 0x2693 | 0x26A1 | 0x26AA | 0x26AB | 0x26BD | 0x26BE | 0x26C4 | 0x26C5
                | 0x26CE | 0x26D4 | 0x26EA | 0x26F2 | 0x26F3 | 0x26F5 | 0x26FA | 0x26FD
                | 0x2705 | 0x270A | 0x270B | 0x2728 | 0x274C | 0x274E | 0x2753 | 0x2754
                | 0x2755 | 0x2757 | 0x2795 | 0x2796 | 0x2797 | 0x27B0 | 0x27BF
                | 0x2B1B | 0x2B1C | 0x2B50 | 0x2B55
        )
        || (0x2E80..=0x303E).contains(&u)
        || (0x3040..=0xA4CF).contains(&u)
        || (0xAC00..=0xD7A3).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFE10..=0xFE19).contains(&u)
        || (0xFE30..=0xFE6F).contains(&u)
        || (0xFF00..=0xFF60).contains(&u)
        || (0xFFE0..=0xFFE6).contains(&u)
        || (0x1F300..=0x1FAFF).contains(&u)
        || (0x20000..=0x2FFFD).contains(&u)
        || (0x30000..=0x3FFFD).contains(&u)
    {
        2
    } else {
        1
    }
}

/// Visible terminal display width (ignoring ANSI CSI escapes).
pub fn visible_width(s: &str) -> usize {
    strip_ansi(s).chars().map(char_width).sum()
}

fn is_hr(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let stripped: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    if stripped.len() < 3 {
        return false;
    }
    let first = stripped.chars().next().unwrap();
    matches!(first, '-' | '*' | '_') && stripped.chars().all(|c| c == first)
}

fn split_table_row(line: &str) -> Option<Vec<String>> {
    let t = line.trim();
    if !t.contains('|') {
        return None;
    }
    let inner = t.strip_prefix('|').unwrap_or(t);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            cur.push('|');
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    if cells.len() >= 2 { Some(cells) } else { None }
}

fn parse_table_sep(line: &str) -> Option<Vec<Align>> {
    let cells = split_table_row(line)?;
    let mut aligns = Vec::with_capacity(cells.len());
    for c in cells {
        let s = c.trim();
        if s.is_empty() {
            return None;
        }
        let left_colon = s.starts_with(':');
        let right_colon = s.ends_with(':');
        let core = s.trim_start_matches(':').trim_end_matches(':');
        if core.is_empty() || !core.chars().all(|ch| ch == '-') {
            return None;
        }
        let align = match (left_colon, right_colon) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        };
        aligns.push(align);
    }
    Some(aligns)
}

fn pad_cell(rendered: &str, col_w: usize, align: Align) -> String {
    let vw = visible_width(rendered);
    let diff = col_w.saturating_sub(vw);
    match align {
        Align::Left => format!("{rendered}{}", " ".repeat(diff)),
        Align::Right => format!("{}{rendered}", " ".repeat(diff)),
        Align::Center => {
            let left = diff / 2;
            let right = diff - left;
            format!("{}{rendered}{}", " ".repeat(left), " ".repeat(right))
        }
    }
}

/// Wrap an ANSI-styled string to fit within `max_w` visible terminal columns,
/// preserving active ANSI SGR styles across wrapped lines and respecting fullwidth chars.
pub fn wrap_styled(s: &str, max_w: usize) -> Vec<String> {
    let max_w = max_w.max(2);
    if visible_width(s) <= max_w {
        return vec![s.to_string()];
    }

    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut active_sgr = String::new();

    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            let mut seq = String::from("\x1b[");
            chars.next();
            for nc in chars.by_ref() {
                seq.push(nc);
                if ('@'..='~').contains(&nc) {
                    break;
                }
            }
            if seq == "\x1b[0m" || seq == "\x1b[m" {
                active_sgr.clear();
            } else if seq.ends_with('m') {
                active_sgr.push_str(&seq);
            }
            cur.push_str(&seq);
            continue;
        }

        let cw = char_width(c);
        if cur_w + cw > max_w && cur_w > 0 {
            if !active_sgr.is_empty() {
                cur.push_str("\x1b[0m");
            }
            lines.push(cur);
            cur = active_sgr.clone();
            cur_w = 0;
            // Skip leading space after a wrap break
            if c == ' ' {
                continue;
            }
        }
        cur.push(c);
        cur_w += cw;
    }

    if !cur.is_empty() || lines.is_empty() {
        if !active_sgr.is_empty() && !cur.ends_with("\x1b[0m") {
            cur.push_str("\x1b[0m");
        }
        lines.push(cur);
    }
    lines
}

fn shrink_col_widths(col_widths: &mut [usize], max_width: usize) {
    let ncols = col_widths.len();
    if ncols == 0 {
        return;
    }
    // Overhead: `│` + ncols * (` ` + cell + ` ` + `│`) = 3 * ncols + 1
    let overhead = 3 * ncols + 1;
    let avail = max_width.saturating_sub(overhead).max(ncols * 4);
    let min_col = 6usize.min(avail / ncols).max(2);

    while col_widths.iter().sum::<usize>() > avail {
        // Find the widest column that can still shrink
        let Some((idx, &max_val)) = col_widths
            .iter()
            .enumerate()
            .filter(|&(_, &w)| w > min_col)
            .max_by_key(|&(_, &w)| w)
        else {
            break;
        };
        if max_val <= min_col {
            break;
        }
        col_widths[idx] -= 1;
    }
}

fn render_table(
    header: &[String],
    aligns: &[Align],
    rows: &[Vec<String>],
    max_width: usize,
) -> Vec<String> {
    let ncols = header
        .len()
        .max(aligns.len())
        .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
    let mut col_widths = vec![1usize; ncols];

    let mut rendered_header = Vec::with_capacity(ncols);
    for c in 0..ncols {
        let raw = header.get(c).map(String::as_str).unwrap_or("");
        let r = format!("\x1b[1;36m{}\x1b[0m", render_inline(raw));
        col_widths[c] = col_widths[c].max(visible_width(&r));
        rendered_header.push(r);
    }

    let mut rendered_rows = Vec::with_capacity(rows.len());
    for row in rows {
        let mut rrow = Vec::with_capacity(ncols);
        for c in 0..ncols {
            let raw = row.get(c).map(String::as_str).unwrap_or("");
            let r = render_inline(raw);
            col_widths[c] = col_widths[c].max(visible_width(&r));
            rrow.push(r);
        }
        rendered_rows.push(rrow);
    }

    shrink_col_widths(&mut col_widths, max_width);

    let border = |l: char, m: char, r: char| -> String {
        let segs: Vec<String> = col_widths.iter().map(|&w| "─".repeat(w + 2)).collect();
        format!("\x1b[2m{l}{}{r}\x1b[0m", segs.join(&m.to_string()))
    };

    let format_wrapped_row = |cells: &[String], out: &mut Vec<String>| {
        let wrapped: Vec<Vec<String>> = (0..ncols)
            .map(|c| wrap_styled(&cells[c], col_widths[c]))
            .collect();
        let max_lines = wrapped.iter().map(|v| v.len()).max().unwrap_or(1);
        for line_idx in 0..max_lines {
            let mut s = String::from("\x1b[2m│\x1b[0m");
            for c in 0..ncols {
                let align = aligns.get(c).copied().unwrap_or(Align::Left);
                let cell_line = wrapped[c]
                    .get(line_idx)
                    .map(String::as_str)
                    .unwrap_or("");
                let padded = pad_cell(cell_line, col_widths[c], align);
                s.push(' ');
                s.push_str(&padded);
                s.push_str(" \x1b[2m│\x1b[0m");
            }
            out.push(s);
        }
    };

    let mut out = Vec::new();
    out.push(border('┌', '┬', '┐'));
    format_wrapped_row(&rendered_header, &mut out);
    out.push(border('├', '┼', '┤'));
    for rrow in &rendered_rows {
        format_wrapped_row(rrow, &mut out);
    }
    out.push(border('└', '┴', '┘'));
    out
}

/// Render inline Markdown syntax (`code`, **bold**, *italic*, ~~strike~~, [label](url)).
pub fn render_inline(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(s.len() + 16);
    let mut i = 0;

    while i < n {
        // Escaped punctuation
        if chars[i] == '\\' && i + 1 < n {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }

        // Inline code: `...`
        if chars[i] == '`' {
            if let Some(end) = (i + 1..n).find(|&k| chars[k] == '`') {
                let code: String = chars[i + 1..end].iter().collect();
                out.push_str("\x1b[33m");
                out.push_str(&code);
                out.push_str("\x1b[0m");
                i = end + 1;
                continue;
            }
        }

        // Link: [label](url)
        if chars[i] == '[' {
            if let Some(close_br) = (i + 1..n).find(|&k| chars[k] == ']') {
                if close_br + 1 < n && chars[close_br + 1] == '(' {
                    if let Some(close_par) = (close_br + 2..n).find(|&k| chars[k] == ')') {
                        let label: String = chars[i + 1..close_br].iter().collect();
                        let url: String = chars[close_br + 2..close_par].iter().collect();
                        out.push_str("\x1b[4;34m");
                        out.push_str(&label);
                        out.push_str("\x1b[0m");
                        if !url.is_empty() && url != label {
                            out.push_str(" \x1b[2m(");
                            out.push_str(&url);
                            out.push_str(")\x1b[0m");
                        }
                        i = close_par + 1;
                        continue;
                    }
                }
            }
        }

        // Bold: **...** or __...__
        if i + 1 < n && ((chars[i] == '*' && chars[i + 1] == '*') || (chars[i] == '_' && chars[i + 1] == '_')) {
            let marker = chars[i];
            if let Some(end) = (i + 2..n.saturating_sub(1))
                .find(|&k| chars[k] == marker && chars[k + 1] == marker)
            {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str("\x1b[1m");
                out.push_str(&render_inline(&inner));
                out.push_str("\x1b[0m");
                i = end + 2;
                continue;
            }
        }

        // Strikethrough: ~~...~~
        if i + 1 < n && chars[i] == '~' && chars[i + 1] == '~' {
            if let Some(end) = (i + 2..n.saturating_sub(1))
                .find(|&k| chars[k] == '~' && chars[k + 1] == '~')
            {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str("\x1b[9m");
                out.push_str(&inner);
                out.push_str("\x1b[0m");
                i = end + 2;
                continue;
            }
        }

        // Italic: *...*
        if chars[i] == '*' && (i + 1 < n && !chars[i + 1].is_whitespace()) {
            if let Some(end) = (i + 1..n).find(|&k| chars[k] == '*') {
                let inner: String = chars[i + 1..end].iter().collect();
                out.push_str("\x1b[3m");
                out.push_str(&inner);
                out.push_str("\x1b[0m");
                i = end + 1;
                continue;
            }
        }

        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Render full Markdown source into ANSI-styled terminal lines.
pub fn render_markdown(src: &str, width: usize) -> Vec<String> {
    let rule_w = width.clamp(20, 100);
    let raw_lines: Vec<&str> = src.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(raw_lines.len());
    let mut i = 0;

    let mut in_code = false;
    let mut fence_char = '`';
    let mut fence_len = 3usize;

    while i < raw_lines.len() {
        let line = raw_lines[i];
        let trimmed = line.trim();

        // Fenced code block start / end
        if !in_code && (trimmed.starts_with("```") || trimmed.starts_with("~~~")) {
            fence_char = trimmed.chars().next().unwrap();
            fence_len = trimmed.chars().take_while(|&c| c == fence_char).count();
            let lang = trimmed[fence_len..].trim();
            let header = if lang.is_empty() {
                format!("┌{}", "─".repeat(rule_w.saturating_sub(1)))
            } else {
                let prefix = format!("┌─ {lang} ");
                let rem = rule_w.saturating_sub(prefix.chars().count());
                format!("{prefix}{}", "─".repeat(rem))
            };
            out.push(format!("\x1b[2;36m{header}\x1b[0m"));
            in_code = true;
            i += 1;
            continue;
        }
        if in_code {
            let is_close = trimmed.chars().take_while(|&c| c == fence_char).count() >= fence_len
                && trimmed.chars().all(|c| c == fence_char || c.is_whitespace());
            if is_close {
                out.push(format!(
                    "\x1b[2;36m└{}\x1b[0m",
                    "─".repeat(rule_w.saturating_sub(1))
                ));
                in_code = false;
            } else {
                out.push(format!("\x1b[2;36m│ \x1b[0m\x1b[36m{line}\x1b[0m"));
            }
            i += 1;
            continue;
        }

        // Table detection: header row + separator row
        if i + 1 < raw_lines.len() {
            if let (Some(hdr), Some(aligns)) = (split_table_row(line), parse_table_sep(raw_lines[i + 1])) {
                let mut rows = Vec::new();
                i += 2;
                while i < raw_lines.len() {
                    if let Some(r) = split_table_row(raw_lines[i]) {
                        rows.push(r);
                        i += 1;
                    } else {
                        break;
                    }
                }
                out.extend(render_table(&hdr, &aligns, &rows, width.saturating_sub(1).max(24)));
                continue;
            }
        }

        // ATX Headings (# .. ######)
        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|&c| c == '#').count();
            if (1..=6).contains(&level)
                && trimmed
                    .chars()
                    .nth(level)
                    .map(|c| c.is_whitespace())
                    .unwrap_or(false)
            {
                let text = trimmed[level..].trim().trim_end_matches('#').trim();
                let rendered = render_inline(text);
                match level {
                    1 => {
                        let w = visible_width(&rendered).max(20).min(rule_w);
                        out.push(format!("\x1b[1;36m{rendered}\x1b[0m"));
                        out.push(format!("\x1b[36m{}\x1b[0m", "═".repeat(w)));
                    }
                    2 => {
                        let w = visible_width(&rendered).max(16).min(rule_w);
                        out.push(format!("\x1b[1;33m{rendered}\x1b[0m"));
                        out.push(format!("\x1b[33m{}\x1b[0m", "─".repeat(w)));
                    }
                    3 => {
                        out.push(format!("\x1b[1;32m▸ {rendered}\x1b[0m"));
                    }
                    _ => {
                        out.push(format!("\x1b[1;35m▪ {rendered}\x1b[0m"));
                    }
                }
                i += 1;
                continue;
            }
        }

        // Horizontal rule
        if is_hr(trimmed) {
            out.push(format!("\x1b[2m{}\x1b[0m", "─".repeat(rule_w)));
            i += 1;
            continue;
        }

        // Blockquote
        if let Some(rest) = trimmed.strip_prefix('>') {
            let body = rest.strip_prefix(' ').unwrap_or(rest);
            out.push(format!("\x1b[36m│ \x1b[0m\x1b[3m{}\x1b[0m", render_inline(body)));
            i += 1;
            continue;
        }

        // Unordered list / Task list
        let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        let indent = &line[..indent_len];
        let rest_ws = &line[indent_len..];
        if let Some(after) = rest_ws
            .strip_prefix("- ")
            .or_else(|| rest_ws.strip_prefix("* "))
            .or_else(|| rest_ws.strip_prefix("+ "))
        {
            if let Some(task) = after.strip_prefix("[x] ").or_else(|| after.strip_prefix("[X] ")) {
                out.push(format!("{indent}\x1b[32m☑\x1b[0m {}", render_inline(task)));
            } else if let Some(task) = after.strip_prefix("[ ] ") {
                out.push(format!("{indent}\x1b[33m☐\x1b[0m {}", render_inline(task)));
            } else {
                out.push(format!("{indent}\x1b[36m•\x1b[0m {}", render_inline(after)));
            }
            i += 1;
            continue;
        }

        // Ordered list (e.g. `1. item`)
        let digits: String = rest_ws.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() && rest_ws[digits.len()..].starts_with(". ") {
            let after = &rest_ws[digits.len() + 2..];
            out.push(format!(
                "{indent}\x1b[36m{digits}.\x1b[0m {}",
                render_inline(after)
            ));
            i += 1;
            continue;
        }

        // Normal paragraph line
        out.push(render_inline(line));
        i += 1;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_lists_and_table() {
        let md = "# Title\n\n- [x] Done\n- [ ] Todo\n\n| Name | Val |\n| :--- | ---: |\n| foo | 42 |\n";
        let lines = render_markdown(md, 80);
        let joined = lines.join("\n");
        assert!(joined.contains("Title"));
        assert!(joined.contains("═"));
        assert!(joined.contains("☑"));
        assert!(joined.contains("☐"));
        assert!(joined.contains("┌"));
        assert!(joined.contains("42"));
    }

    #[test]
    fn strip_ansi_works() {
        let styled = render_inline("**hello** `world`");
        assert_eq!(strip_ansi(&styled), "hello world");
        assert_eq!(visible_width("✅"), 2);
        assert_eq!(visible_width("⬜"), 2);
        assert_eq!(visible_width("🚧"), 2);
    }

    #[test]
    fn table_fits_terminal_width() {
        let md = "| Key | Description |\n| :--- | :--- |\n| Ctrl-R | Very long description that should wrap cleanly inside an 80-column terminal pane without overflowing |\n";
        let lines = render_markdown(md, 60);
        for l in &lines {
            assert!(
                visible_width(l) <= 60,
                "line exceeded 60 cols ({}): {}",
                visible_width(l),
                strip_ansi(l)
            );
        }
    }
}
