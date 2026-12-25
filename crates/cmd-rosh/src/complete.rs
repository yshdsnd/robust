//! Zero-configuration context-aware completion engine for `rosh`.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::eval::{Shell, BUILTIN_NAMES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    AnyPath,
    Dir,
    Command,
    Value,
}

#[derive(Debug, Clone, Copy)]
pub struct OptSpec {
    pub flag: &'static str,
    pub desc: &'static str,
}

#[derive(Debug, Clone, Copy)]
pub struct AppletMeta {
    pub name: &'static str,
    pub category: &'static str,
    pub extensions: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    pub desc: String,
}

#[derive(Debug, Clone)]
pub struct CompletionResult {
    /// Byte offset in the input line where replacement starts.
    pub replace_start: usize,
    pub candidates: Vec<Candidate>,
    pub common_prefix: String,
}

/// Built-in option descriptions for commonly used commands (zero-config!).
pub fn builtin_opt_specs(cmd: &str) -> &'static [OptSpec] {
    match cmd {
        "ls" => &[
            OptSpec { flag: "-l", desc: "long listing format" },
            OptSpec { flag: "-a", desc: "include dot entries" },
            OptSpec { flag: "-A", desc: "all except . and .." },
            OptSpec { flag: "-h", desc: "human-readable sizes" },
            OptSpec { flag: "-R", desc: "list subdirectories recursively" },
            OptSpec { flag: "-t", desc: "sort by modification time" },
            OptSpec { flag: "-S", desc: "sort by file size" },
            OptSpec { flag: "-r", desc: "reverse sort order" },
            OptSpec { flag: "-1", desc: "one entry per line" },
            OptSpec { flag: "-F", desc: "append type indicator" },
            OptSpec { flag: "-d", desc: "list directories themselves" },
            OptSpec { flag: "-D", desc: "custom strftime date format" },
            OptSpec { flag: "--color=auto", desc: "colorize output on tty" },
            OptSpec { flag: "--color=always", desc: "always colorize output" },
            OptSpec { flag: "--group-directories=first", desc: "group directories first" },
            OptSpec { flag: "--json", desc: "ROBUST: JSON output" },
            OptSpec { flag: "--help", desc: "ROBUST: show help" },
        ],
        "grep" | "egrep" | "fgrep" => &[
            OptSpec { flag: "-i", desc: "ignore case" },
            OptSpec { flag: "-v", desc: "invert match" },
            OptSpec { flag: "-n", desc: "show line numbers" },
            OptSpec { flag: "-r", desc: "recursive search" },
            OptSpec { flag: "-E", desc: "extended regex" },
            OptSpec { flag: "-F", desc: "fixed strings" },
            OptSpec { flag: "-c", desc: "count matching lines" },
            OptSpec { flag: "-l", desc: "files with matches" },
            OptSpec { flag: "-o", desc: "only matching part" },
            OptSpec { flag: "-w", desc: "match whole words" },
            OptSpec { flag: "-A", desc: "lines of trailing context" },
            OptSpec { flag: "-B", desc: "lines of leading context" },
            OptSpec { flag: "-C", desc: "lines of context" },
            OptSpec { flag: "--color=auto", desc: "highlight matches" },
            OptSpec { flag: "--json", desc: "ROBUST: JSON output" },
            OptSpec { flag: "--help", desc: "ROBUST: show help" },
        ],
        "find" => &[
            OptSpec { flag: "-name", desc: "match filename glob" },
            OptSpec { flag: "-iname", desc: "case-insensitive -name" },
            OptSpec { flag: "-type", desc: "file type (f/d/l)" },
            OptSpec { flag: "-maxdepth", desc: "max recursion depth" },
            OptSpec { flag: "-mindepth", desc: "min recursion depth" },
            OptSpec { flag: "-size", desc: "match file size" },
            OptSpec { flag: "-mtime", desc: "modified N days ago" },
            OptSpec { flag: "-exec", desc: "execute command on match" },
            OptSpec { flag: "-delete", desc: "delete matched files" },
            OptSpec { flag: "-print0", desc: "NUL-delimited output" },
            OptSpec { flag: "--json", desc: "ROBUST: JSON output" },
            OptSpec { flag: "--help", desc: "ROBUST: show help" },
        ],
        "less" | "more" => &[
            OptSpec { flag: "-N", desc: "show line numbers" },
            OptSpec { flag: "-S", desc: "chop long lines" },
            OptSpec { flag: "-i", desc: "smart-case search" },
            OptSpec { flag: "-F", desc: "quit if one screen" },
            OptSpec { flag: "-R", desc: "raw ANSI color sequences" },
            OptSpec { flag: "-p", desc: "initial search pattern" },
            OptSpec { flag: "--md", desc: "ROBUST: render Markdown" },
            OptSpec { flag: "--markdown=auto", desc: "ROBUST: auto-render .md" },
            OptSpec { flag: "--help", desc: "ROBUST: show help" },
        ],
        "tar" => &[
            OptSpec { flag: "-c", desc: "create archive" },
            OptSpec { flag: "-x", desc: "extract archive" },
            OptSpec { flag: "-t", desc: "list archive contents" },
            OptSpec { flag: "-f", desc: "archive file path" },
            OptSpec { flag: "-v", desc: "verbose output" },
            OptSpec { flag: "-z", desc: "gzip compression" },
            OptSpec { flag: "-j", desc: "bzip2 compression" },
            OptSpec { flag: "-J", desc: "xz compression" },
            OptSpec { flag: "--zstd", desc: "zstd compression" },
            OptSpec { flag: "-C", desc: "change directory" },
        ],
        "ps" => &[
            OptSpec { flag: "-e", desc: "all processes" },
            OptSpec { flag: "-f", desc: "full format" },
            OptSpec { flag: "-a", desc: "all users' processes" },
            OptSpec { flag: "-u", desc: "user-oriented format" },
            OptSpec { flag: "-x", desc: "include without tty" },
            OptSpec { flag: "-o", desc: "custom output columns" },
            OptSpec { flag: "-p", desc: "filter by PID" },
            OptSpec { flag: "-J", desc: "filter by Jail ID" },
            OptSpec { flag: "--tree", desc: "ROBUST: process tree" },
            OptSpec { flag: "--json", desc: "ROBUST: JSON output" },
            OptSpec { flag: "--help", desc: "ROBUST: show help" },
        ],
        "diff" => &[
            OptSpec { flag: "-u", desc: "unified diff format" },
            OptSpec { flag: "-c", desc: "context diff format" },
            OptSpec { flag: "-r", desc: "recursive directory diff" },
            OptSpec { flag: "-N", desc: "treat absent files as empty" },
            OptSpec { flag: "-q", desc: "report only if files differ" },
            OptSpec { flag: "-i", desc: "ignore case" },
            OptSpec { flag: "-w", desc: "ignore all whitespace" },
            OptSpec { flag: "--color=auto", desc: "colorize diff" },
            OptSpec { flag: "--json", desc: "ROBUST: JSON output" },
            OptSpec { flag: "--help", desc: "ROBUST: show help" },
        ],
        "cp" | "mv" => &[
            OptSpec { flag: "-f", desc: "force overwrite" },
            OptSpec { flag: "-i", desc: "prompt before overwrite" },
            OptSpec { flag: "-n", desc: "do not overwrite existing" },
            OptSpec { flag: "-v", desc: "verbose" },
            OptSpec { flag: "-R", desc: "recursive copy (cp)" },
            OptSpec { flag: "-p", desc: "preserve metadata (cp)" },
        ],
        "rm" => &[
            OptSpec { flag: "-f", desc: "force removal" },
            OptSpec { flag: "-i", desc: "prompt before removal" },
            OptSpec { flag: "-r", desc: "remove recursively" },
            OptSpec { flag: "-v", desc: "verbose" },
        ],
        "sort" => &[
            OptSpec { flag: "-r", desc: "reverse order" },
            OptSpec { flag: "-n", desc: "numeric sort" },
            OptSpec { flag: "-h", desc: "human-numeric sort" },
            OptSpec { flag: "-u", desc: "unique lines only" },
            OptSpec { flag: "-k", desc: "sort key definition" },
            OptSpec { flag: "-t", desc: "field separator" },
            OptSpec { flag: "-f", desc: "ignore case" },
            OptSpec { flag: "-V", desc: "version sort" },
        ],
        "awk" => &[
            OptSpec { flag: "-F", desc: "field separator" },
            OptSpec { flag: "-v", desc: "assign variable" },
            OptSpec { flag: "-f", desc: "program file" },
        ],
        "sed" => &[
            OptSpec { flag: "-n", desc: "suppress auto-print" },
            OptSpec { flag: "-e", desc: "add script expression" },
            OptSpec { flag: "-f", desc: "script file" },
            OptSpec { flag: "-E", desc: "extended regex" },
            OptSpec { flag: "-i", desc: "edit files in-place" },
        ],
        "bc" => &[
            OptSpec { flag: "-l", desc: "load math library (scale=20)" },
            OptSpec { flag: "-e", desc: "evaluate expression" },
            OptSpec { flag: "-q", desc: "quiet mode" },
        ],
        "dc" => &[
            OptSpec { flag: "-e", desc: "evaluate expression" },
            OptSpec { flag: "-f", desc: "execute script file" },
        ],
        "rosh" => &[
            OptSpec { flag: "-c", desc: "execute command string" },
            OptSpec { flag: "-l", desc: "login shell" },
            OptSpec { flag: "--login", desc: "login shell" },
            OptSpec { flag: "--norc", desc: "skip rc/profile files" },
            OptSpec { flag: "--help", desc: "show help" },
            OptSpec { flag: "--version", desc: "show version" },
        ],
        _ => &[],
    }
}

pub fn default_arg_kind(cmd: &str) -> ArgKind {
    match cmd {
        "cd" | "rmdir" | "mkdir" => ArgKind::Dir,
        "which" | "type" | "command" | "builtin" | "nohup" | "nice" | "time" | "env" => {
            ArgKind::Command
        }
        _ => ArgKind::AnyPath,
    }
}

/// Compute context-aware completion candidates for `line` at byte index `cursor`.
pub fn complete_line(line: &str, cursor: usize, sh: &Shell) -> CompletionResult {
    let before = &line[..cursor.min(line.len())];

    // Find start of current command segment (after `;`, `|`, `&`)
    let seg_start = before
        .rfind([';', '|', '&'])
        .map(|p| p + 1)
        .unwrap_or(0);
    let seg = &before[seg_start..];

    // Split segment into whitespace-delimited tokens, tracking start byte offset of last token
    let trimmed_end = seg.ends_with(char::is_whitespace);
    let tokens: Vec<&str> = seg.split_whitespace().collect();

    let (token, replace_start, is_cmd_pos, cmd_name) = if tokens.is_empty() {
        ("", cursor, true, None)
    } else if trimmed_end {
        ("", cursor, false, Some(tokens[0]))
    } else {
        let last = *tokens.last().unwrap();
        let rel_start = seg.rfind(last).unwrap_or(seg.len());
        let is_first = tokens.len() == 1;
        let cmd = if is_first { None } else { Some(tokens[0]) };
        (last, seg_start + rel_start, is_first, cmd)
    };

    let mut map: BTreeMap<String, String> = BTreeMap::new();

    // 1. Variable completion ($VAR or ${VAR)
    if let Some(var_prefix) = token.strip_prefix("${").or_else(|| token.strip_prefix('$')) {
        let braced = token.starts_with("${");
        for k in sh.vars.keys() {
            if k.starts_with(var_prefix) {
                let text = if braced {
                    format!("${{{k}}}")
                } else {
                    format!("${k}")
                };
                map.insert(text, "variable".to_string());
            }
        }
        return finish_result(replace_start, map);
    }

    // 2. Command-name completion
    if is_cmd_pos || cmd_name.map(default_arg_kind) == Some(ArgKind::Command) {
        if token.contains('/') {
            collect_paths(token, false, &mut map);
            return finish_result(replace_start, map);
        }
        for &b in BUILTIN_NAMES {
            if b.starts_with(token) {
                map.insert(b.to_string(), "builtin".to_string());
            }
        }
        for f in sh.funcs.keys() {
            if f.starts_with(token) {
                map.insert(f.clone(), "function".to_string());
            }
        }
        for m in sh.applet_meta {
            if m.name.starts_with(token) {
                map.entry(m.name.to_string())
                    .or_insert_with(|| format!("applet ({})", m.category));
            }
        }
        let path_var = sh
            .get_var("PATH")
            .unwrap_or_else(|| "/bin:/usr/bin:/usr/local/bin".to_string());
        for dir in path_var.split(':') {
            if dir.is_empty() {
                continue;
            }
            if let Ok(rd) = fs::read_dir(dir) {
                for ent in rd.flatten() {
                    let name = ent.file_name().to_string_lossy().into_owned();
                    if name.starts_with(token) {
                        if let Ok(meta) = ent.metadata() {
                            if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
                                map.entry(name).or_insert_with(|| "external".to_string());
                            }
                        }
                    }
                }
            }
        }
        return finish_result(replace_start, map);
    }

    // 3. Option completion (token starts with `-`)
    if token.starts_with('-') {
        if let Some(cmd) = cmd_name {
            for spec in builtin_opt_specs(cmd) {
                if spec.flag.starts_with(token) {
                    map.insert(spec.flag.to_string(), spec.desc.to_string());
                }
            }
            if let Some(meta) = sh.applet_meta.iter().find(|m| m.name == cmd) {
                for &ext in meta.extensions {
                    if ext.starts_with(token) {
                        map.entry(ext.to_string())
                            .or_insert_with(|| "ROBUST extension".to_string());
                    }
                }
            }
        }
        return finish_result(replace_start, map);
    }

    // 4. Path / directory argument completion
    let dirs_only = cmd_name.map(default_arg_kind) == Some(ArgKind::Dir);
    collect_paths(token, dirs_only, &mut map);
    finish_result(replace_start, map)
}

fn collect_paths(prefix: &str, dirs_only: bool, map: &mut BTreeMap<String, String>) {
    let (dir_prefix, name_prefix) = match prefix.rfind('/') {
        Some(idx) => (&prefix[..=idx], &prefix[idx + 1..]),
        None => ("", prefix),
    };
    let search_dir = if dir_prefix.is_empty() {
        Path::new(".")
    } else {
        Path::new(dir_prefix)
    };
    let Ok(entries) = fs::read_dir(search_dir) else {
        return;
    };
    for ent in entries.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !name_prefix.starts_with('.') {
            continue;
        }
        if !name.starts_with(name_prefix) {
            continue;
        }
        let is_dir = ent.metadata().map(|m| m.is_dir()).unwrap_or(false);
        if dirs_only && !is_dir {
            continue;
        }
        let full = if is_dir {
            format!("{dir_prefix}{name}/")
        } else {
            format!("{dir_prefix}{name}")
        };
        map.insert(
            full,
            if is_dir { "dir" } else { "file" }.to_string(),
        );
    }
}

fn finish_result(replace_start: usize, map: BTreeMap<String, String>) -> CompletionResult {
    let candidates: Vec<Candidate> = map
        .into_iter()
        .map(|(text, desc)| Candidate { text, desc })
        .collect();
    let common_prefix = longest_common_prefix(&candidates);
    CompletionResult {
        replace_start,
        candidates,
        common_prefix,
    }
}

fn longest_common_prefix(cands: &[Candidate]) -> String {
    let Some(first) = cands.first() else {
        return String::new();
    };
    let mut prefix = first.text.clone();
    for c in &cands[1..] {
        while !c.text.starts_with(&prefix) {
            prefix.pop();
            if prefix.is_empty() {
                return prefix;
            }
        }
    }
    prefix
}
