//! Text buffer, UTF-8/East-Asian-Width cursor math, editing, undo, search/replace, and safe file I/O.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use robust_core::char_display_width;

const MAX_UNDO: usize = 128;

#[derive(Clone)]
struct Snapshot {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

pub struct EditorBuffer {
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize, // char index within lines[row]
    pub crlf: bool,
    pub modified: bool,
    pub readonly: bool,
    pub path: Option<PathBuf>,
    pub tab_width: usize,
    pub cut_buf: Vec<String>,
    pub last_was_cut: bool,
    pub last_search: String,
    undo_stack: Vec<Snapshot>,
}

impl EditorBuffer {
    pub fn new(readonly: bool, tab_width: usize) -> Self {
        Self {
            lines: vec![String::new()],
            row: 0,
            col: 0,
            crlf: false,
            modified: false,
            readonly,
            path: None,
            tab_width: tab_width.clamp(1, 16),
            cut_buf: Vec::new(),
            last_was_cut: false,
            last_search: String::new(),
            undo_stack: Vec::new(),
        }
    }

    /// Load a file into the buffer. Returns `(buffer, warning_message_if_any)`.
    pub fn open(path: PathBuf, readonly: bool, tab_width: usize) -> io::Result<(Self, Option<String>)> {
        let mut buf = Self::new(readonly, tab_width);
        buf.path = Some(path.clone());
        if !path.exists() {
            return Ok((buf, Some(format!("New file: {}", path.display()))));
        }
        let raw = fs::read(&path)?;
        let lossy_warn = if std::str::from_utf8(&raw).is_err() {
            Some("Warning: non-UTF-8 bytes decoded lossily".to_string())
        } else {
            None
        };
        let text = String::from_utf8_lossy(&raw);
        let crlf_count = text.matches("\r\n").count();
        let lf_count = text.matches('\n').count();
        buf.crlf = crlf_count > 0 && crlf_count * 2 >= lf_count;

        let mut lines: Vec<String> = text
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
            .collect();
        if text.ends_with('\n') && lines.len() > 1 {
            lines.pop();
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        buf.lines = lines;
        Ok((buf, lossy_warn))
    }

    pub fn line_char_len(&self, row: usize) -> usize {
        self.lines
            .get(row)
            .map(|l| l.chars().count())
            .unwrap_or(0)
    }

    fn byte_idx_of_char(s: &str, char_idx: usize) -> usize {
        s.char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(s.len())
    }

    pub fn clamp_col(&mut self) {
        let max = self.line_char_len(self.row);
        if self.col > max {
            self.col = max;
        }
    }

    /// Calculate screen column (0-based) for `char_col` in `row`, accounting for tabs and wide chars.
    pub fn display_col(&self, row: usize, char_col: usize) -> usize {
        let Some(line) = self.lines.get(row) else {
            return 0;
        };
        let mut x = 0usize;
        for (idx, c) in line.chars().enumerate() {
            if idx >= char_col {
                break;
            }
            if c == '\t' {
                let tw = self.tab_width;
                x += tw - (x % tw);
            } else {
                x += char_display_width(c);
            }
        }
        x
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(Snapshot {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
        });
    }

    pub fn undo(&mut self) -> bool {
        if self.readonly {
            return false;
        }
        self.last_was_cut = false;
        if let Some(snap) = self.undo_stack.pop() {
            self.lines = snap.lines;
            self.row = snap.row.min(self.lines.len().saturating_sub(1));
            self.col = snap.col;
            self.clamp_col();
            self.modified = true;
            true
        } else {
            false
        }
    }

    pub fn insert_char(&mut self, c: char) -> bool {
        if self.readonly {
            return false;
        }
        self.last_was_cut = false;
        self.push_undo();
        let line = &mut self.lines[self.row];
        let b = Self::byte_idx_of_char(line, self.col);
        line.insert(b, c);
        self.col += 1;
        self.modified = true;
        true
    }

    pub fn insert_newline(&mut self) -> bool {
        if self.readonly {
            return false;
        }
        self.last_was_cut = false;
        self.push_undo();
        let b = Self::byte_idx_of_char(&self.lines[self.row], self.col);
        let tail = self.lines[self.row].split_off(b);
        self.row += 1;
        self.lines.insert(self.row, tail);
        self.col = 0;
        self.modified = true;
        true
    }

    pub fn backspace(&mut self) -> bool {
        if self.readonly {
            return false;
        }
        self.last_was_cut = false;
        if self.col > 0 {
            self.push_undo();
            let line = &mut self.lines[self.row];
            let end = Self::byte_idx_of_char(line, self.col);
            let start = Self::byte_idx_of_char(line, self.col - 1);
            line.replace_range(start..end, "");
            self.col -= 1;
            self.modified = true;
            true
        } else if self.row > 0 {
            self.push_undo();
            let cur = self.lines.remove(self.row);
            self.row -= 1;
            let prev_len = self.line_char_len(self.row);
            self.lines[self.row].push_str(&cur);
            self.col = prev_len;
            self.modified = true;
            true
        } else {
            false
        }
    }

    pub fn delete_char(&mut self) -> bool {
        if self.readonly {
            return false;
        }
        self.last_was_cut = false;
        let len = self.line_char_len(self.row);
        if self.col < len {
            self.push_undo();
            let line = &mut self.lines[self.row];
            let start = Self::byte_idx_of_char(line, self.col);
            let end = Self::byte_idx_of_char(line, self.col + 1);
            line.replace_range(start..end, "");
            self.modified = true;
            true
        } else if self.row + 1 < self.lines.len() {
            self.push_undo();
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next);
            self.modified = true;
            true
        } else {
            false
        }
    }

    pub fn cut_line(&mut self) -> bool {
        if self.readonly {
            return false;
        }
        self.push_undo();
        if !self.last_was_cut {
            self.cut_buf.clear();
        }
        self.last_was_cut = true;
        if self.lines.len() > 1 {
            let removed = self.lines.remove(self.row);
            self.cut_buf.push(removed);
            if self.row >= self.lines.len() {
                self.row = self.lines.len() - 1;
            }
        } else {
            let removed = std::mem::take(&mut self.lines[0]);
            self.cut_buf.push(removed);
        }
        self.col = 0;
        self.modified = true;
        true
    }

    pub fn paste_lines(&mut self) -> bool {
        if self.readonly || self.cut_buf.is_empty() {
            return false;
        }
        self.last_was_cut = false;
        self.push_undo();
        let to_insert = self.cut_buf.clone();
        let n = to_insert.len();
        for (offset, l) in to_insert.into_iter().enumerate() {
            self.lines.insert(self.row + offset, l);
        }
        self.row += n;
        if self.row >= self.lines.len() {
            self.row = self.lines.len() - 1;
        }
        self.col = 0;
        self.modified = true;
        true
    }

    pub fn move_left(&mut self) {
        self.last_was_cut = false;
        if self.col > 0 {
            self.col -= 1;
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.line_char_len(self.row);
        }
    }

    pub fn move_right(&mut self) {
        self.last_was_cut = false;
        let len = self.line_char_len(self.row);
        if self.col < len {
            self.col += 1;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    pub fn move_up(&mut self) {
        self.last_was_cut = false;
        if self.row > 0 {
            self.row -= 1;
            self.clamp_col();
        }
    }

    pub fn move_down(&mut self) {
        self.last_was_cut = false;
        if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.clamp_col();
        }
    }

    pub fn move_home(&mut self) {
        self.last_was_cut = false;
        self.col = 0;
    }

    pub fn move_end(&mut self) {
        self.last_was_cut = false;
        self.col = self.line_char_len(self.row);
    }

    pub fn page_up(&mut self, page_rows: usize) {
        self.last_was_cut = false;
        self.row = self.row.saturating_sub(page_rows.max(1));
        self.clamp_col();
    }

    pub fn page_down(&mut self, page_rows: usize) {
        self.last_was_cut = false;
        self.row = (self.row + page_rows.max(1)).min(self.lines.len().saturating_sub(1));
        self.clamp_col();
    }

    pub fn goto_line(&mut self, line_1based: usize) {
        self.last_was_cut = false;
        let target = line_1based.saturating_sub(1);
        self.row = target.min(self.lines.len().saturating_sub(1));
        self.col = 0;
    }

    /// Find next occurrence of `query` starting strictly after `(self.row, self.col)`, wrapping around.
    pub fn find_next(&mut self, query: &str) -> bool {
        if query.is_empty() {
            return false;
        }
        self.last_search = query.to_string();
        let total = self.lines.len();
        for offset in 0..=total {
            let r = (self.row + offset) % total;
            let line = &self.lines[r];
            let start_byte = if offset == 0 {
                let next_char = (self.col + 1).min(self.line_char_len(r));
                Self::byte_idx_of_char(line, next_char)
            } else {
                0
            };
            if start_byte <= line.len() {
                if let Some(rel) = line[start_byte..].find(query) {
                    let abs_byte = start_byte + rel;
                    self.row = r;
                    self.col = line[..abs_byte].chars().count();
                    return true;
                }
            }
        }
        false
    }

    /// Replace occurrence at `(self.row, self.col)` if it matches `from`.
    pub fn replace_at_cursor(&mut self, from: &str, to: &str) -> bool {
        if self.readonly || from.is_empty() {
            return false;
        }
        let line = &self.lines[self.row];
        let b = Self::byte_idx_of_char(line, self.col);
        if !line[b..].starts_with(from) {
            return false;
        }
        self.push_undo();
        self.lines[self.row].replace_range(b..b + from.len(), to);
        self.col += to.chars().count();
        self.modified = true;
        true
    }

    /// Replace all occurrences of `from` with `to` across the buffer. Returns replacement count.
    pub fn replace_all(&mut self, from: &str, to: &str) -> usize {
        if self.readonly || from.is_empty() {
            return 0;
        }
        let mut count = 0usize;
        for line in &self.lines {
            count += line.matches(from).count();
        }
        if count == 0 {
            return 0;
        }
        self.push_undo();
        for line in &mut self.lines {
            if line.contains(from) {
                *line = line.replace(from, to);
            }
        }
        self.clamp_col();
        self.modified = true;
        count
    }

    /// Serialize buffer contents with preserved LF or CRLF line endings.
    pub fn serialize(&self) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut out = self.lines.join(eol);
        if !out.is_empty() {
            out.push_str(eol);
        }
        out
    }

    /// Safely save buffer to `target` (preserving permissions, atomic tmpfile+rename with fallback).
    pub fn save_to(&mut self, target: &Path) -> io::Result<usize> {
        if self.readonly {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "buffer is read-only",
            ));
        }
        let data = self.serialize();
        let orig_perms = fs::metadata(target).ok().map(|m| m.permissions());

        // Attempt atomic write via temporary file in the same directory
        let parent = target.parent().unwrap_or_else(|| Path::new("."));
        let fname = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("rustee");
        let tmp_path = parent.join(format!(".{fname}.rustee.tmp.{}", std::process::id()));

        let atomic_ok = (|| -> io::Result<()> {
            let mut f = fs::File::create(&tmp_path)?;
            f.write_all(data.as_bytes())?;
            f.sync_all()?;
            if let Some(ref p) = orig_perms {
                let _ = fs::set_permissions(&tmp_path, p.clone());
            }
            fs::rename(&tmp_path, target)?;
            Ok(())
        })();

        if atomic_ok.is_err() {
            let _ = fs::remove_file(&tmp_path);
            let mut f = fs::File::create(target)?;
            f.write_all(data.as_bytes())?;
            f.sync_all()?;
            if let Some(ref p) = orig_perms {
                let _ = fs::set_permissions(target, p.clone());
            }
        }

        self.path = Some(target.to_path_buf());
        self.modified = false;
        Ok(data.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_utf8_and_undo() {
        let mut b = EditorBuffer::new(false, 4);
        for c in "日本語abc".chars() {
            b.insert_char(c);
        }
        assert_eq!(b.lines[0], "日本語abc");
        // 3 full-width chars (6 cols) + 3 ASCII (3 cols) = 9
        assert_eq!(b.display_col(0, 6), 9);

        b.move_left();
        b.backspace(); // removes 'b'
        assert_eq!(b.lines[0], "日本語ac");

        assert!(b.undo());
        assert_eq!(b.lines[0], "日本語abc");
    }

    #[test]
    fn cut_paste_search_and_replace() {
        let mut b = EditorBuffer::new(false, 4);
        b.lines = vec!["alpha".into(), "beta".into(), "alpha gamma".into()];
        b.row = 0;
        b.col = 0;
        assert!(b.find_next("alpha"));
        assert_eq!((b.row, b.col), (2, 0));

        assert_eq!(b.replace_all("alpha", "ALPHA"), 2);
        assert_eq!(b.lines[0], "ALPHA");
        assert_eq!(b.lines[2], "ALPHA gamma");

        b.row = 0;
        b.cut_line();
        b.cut_line();
        assert_eq!(b.lines, vec!["ALPHA gamma"]);
        b.paste_lines();
        assert_eq!(b.lines, vec!["ALPHA", "beta", "ALPHA gamma"]);
    }

    #[test]
    fn preserves_crlf_on_save() {
        let dir = std::env::temp_dir().join(format!("rustee_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("sample.txt");
        fs::write(&file, b"line1\r\nline2\r\n").unwrap();

        let (mut b, warn) = EditorBuffer::open(file.clone(), false, 4).unwrap();
        assert!(warn.is_none());
        assert!(b.crlf);
        assert_eq!(b.lines, vec!["line1", "line2"]);

        b.goto_line(2);
        b.move_end();
        b.insert_char('!');
        b.save_to(&file).unwrap();

        let saved = fs::read(&file).unwrap();
        assert_eq!(saved, b"line1\r\nline2!\r\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
