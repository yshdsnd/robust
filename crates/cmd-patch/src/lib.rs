use std::ffi::OsString;
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

struct Options {
    strip: Option<usize>,     // -p
    patch_file: Option<PathBuf>, // -i
    out_file: Option<PathBuf>,   // -o
    chdir: Option<PathBuf>,      // -d
    reverse: bool,               // -R
    forward: bool,               // -N
    dry_run: bool,               // -C / --check
    backup: bool,                // -b
    backup_suffix: String,       // -z
    remove_empty: bool,          // -E
    silent: bool,                // -s
    max_fuzz: usize,             // -F
}

#[derive(Debug, Clone)]
struct UnifiedHunk {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    lines: Vec<(char, String)>,
}

#[derive(Debug, Clone)]
struct FilePatch {
    old_name: String,
    new_name: String,
    hunks: Vec<UnifiedHunk>,
}

fn usage() -> ExitCode {
    eprintln!("usage: patch [-bCEfNRst] [-d directory] [-F fuzz] [-i patchfile] [-o outfile] [-p strip] [-z suffix] [origfile [patchfile]]");
    ExitCode::from(2)
}

fn strip_path(raw: &str, strip: Option<usize>) -> PathBuf {
    // Strip optional timestamp after tab
    let name = raw.split('\t').next().unwrap_or(raw).trim();
    match strip {
        None => Path::new(name)
            .file_name()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(name)),
        Some(0) => PathBuf::from(name),
        Some(n) => {
            let mut comps = name.split('/');
            for _ in 0..n {
                comps.next();
            }
            let rest: Vec<&str> = comps.collect();
            PathBuf::from(rest.join("/"))
        }
    }
}

fn parse_range(s: &str) -> Option<(usize, usize)> {
    if let Some((a, b)) = s.split_once(',') {
        Some((a.parse().ok()?, b.parse().ok()?))
    } else {
        Some((s.parse().ok()?, 1))
    }
}

fn parse_unified_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let inner = line.strip_prefix("@@ ")?;
    let end = inner.find(" @@")?;
    let body = &inner[..end];
    let mut parts = body.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let (os, oc) = parse_range(old_part)?;
    let (ns, nc) = parse_range(new_part)?;
    Some((os, oc, ns, nc))
}

fn parse_normal_hunk_header(line: &str) -> Option<(usize, usize, char, usize, usize)> {
    for op in ['c', 'a', 'd'] {
        if let Some((lhs, rhs)) = line.split_once(op) {
            if !lhs.is_empty()
                && !rhs.is_empty()
                && lhs.bytes().all(|b| b.is_ascii_digit() || b == b',')
                && rhs.bytes().all(|b| b.is_ascii_digit() || b == b',')
            {
                let (s1, e1) = if let Some((a, b)) = lhs.split_once(',') {
                    (a.parse().ok()?, b.parse().ok()?)
                } else {
                    let n = lhs.parse().ok()?;
                    (n, n)
                };
                let (s2, e2) = if let Some((a, b)) = rhs.split_once(',') {
                    (a.parse().ok()?, b.parse().ok()?)
                } else {
                    let n = rhs.parse().ok()?;
                    (n, n)
                };
                return Some((s1, e1, op, s2, e2));
            }
        }
    }
    None
}

fn parse_patches(text: &str) -> Vec<FilePatch> {
    let lines: Vec<&str> = text.lines().collect();
    let mut patches = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        // Unified diff header: --- old / +++ new
        if lines[i].starts_with("--- ") && i + 1 < lines.len() && lines[i + 1].starts_with("+++ ") {
            let old_name = lines[i][4..].to_string();
            let new_name = lines[i + 1][4..].to_string();
            i += 2;
            let mut hunks = Vec::new();
            while i < lines.len() {
                if lines[i].starts_with("--- ") && i + 1 < lines.len() && lines[i + 1].starts_with("+++ ") {
                    break;
                }
                if let Some((os, oc, ns, nc)) = parse_unified_header(lines[i]) {
                    i += 1;
                    let mut hlines = Vec::new();
                    let mut old_seen = 0usize;
                    let mut new_seen = 0usize;
                    while i < lines.len() && (old_seen < oc || new_seen < nc) {
                        let l = lines[i];
                        if l.starts_with("\\ No newline") {
                            i += 1;
                            continue;
                        }
                        let Some(first) = l.chars().next() else {
                            // Empty context line
                            hlines.push((' ', String::new()));
                            old_seen += 1;
                            new_seen += 1;
                            i += 1;
                            continue;
                        };
                        match first {
                            ' ' => {
                                hlines.push((' ', l[1..].to_string()));
                                old_seen += 1;
                                new_seen += 1;
                                i += 1;
                            }
                            '-' => {
                                hlines.push(('-', l[1..].to_string()));
                                old_seen += 1;
                                i += 1;
                            }
                            '+' => {
                                hlines.push(('+', l[1..].to_string()));
                                new_seen += 1;
                                i += 1;
                            }
                            _ => break,
                        }
                    }
                    hunks.push(UnifiedHunk {
                        old_start: os,
                        old_count: oc,
                        new_start: ns,
                        new_count: nc,
                        lines: hlines,
                    });
                } else {
                    i += 1;
                }
            }
            if !hunks.is_empty() {
                patches.push(FilePatch {
                    old_name,
                    new_name,
                    hunks,
                });
            }
            continue;
        }

        // Headerless unified diff hunk (e.g., when target file is given on CLI)
        if parse_unified_header(lines[i]).is_some() {
            let mut hunks = Vec::new();
            while i < lines.len() {
                if lines[i].starts_with("--- ") && i + 1 < lines.len() && lines[i + 1].starts_with("+++ ") {
                    break;
                }
                if let Some((os, oc, ns, nc)) = parse_unified_header(lines[i]) {
                    i += 1;
                    let mut hlines = Vec::new();
                    let mut old_seen = 0usize;
                    let mut new_seen = 0usize;
                    while i < lines.len() && (old_seen < oc || new_seen < nc) {
                        let l = lines[i];
                        if l.starts_with("\\ No newline") {
                            i += 1;
                            continue;
                        }
                        let Some(first) = l.chars().next() else {
                            hlines.push((' ', String::new()));
                            old_seen += 1;
                            new_seen += 1;
                            i += 1;
                            continue;
                        };
                        match first {
                            ' ' => {
                                hlines.push((' ', l[1..].to_string()));
                                old_seen += 1;
                                new_seen += 1;
                                i += 1;
                            }
                            '-' => {
                                hlines.push(('-', l[1..].to_string()));
                                old_seen += 1;
                                i += 1;
                            }
                            '+' => {
                                hlines.push(('+', l[1..].to_string()));
                                new_seen += 1;
                                i += 1;
                            }
                            _ => break,
                        }
                    }
                    hunks.push(UnifiedHunk {
                        old_start: os,
                        old_count: oc,
                        new_start: ns,
                        new_count: nc,
                        lines: hlines,
                    });
                } else {
                    break;
                }
            }
            if !hunks.is_empty() {
                patches.push(FilePatch {
                    old_name: String::new(),
                    new_name: String::new(),
                    hunks,
                });
            }
            continue;
        }

        // Normal diff hunk (when target file is given on CLI)
        if let Some((s1, e1, op, s2, e2)) = parse_normal_hunk_header(lines[i]) {
            let mut hunks = Vec::new();
            while i < lines.len() {
                let Some((os, oe, hop, ns, ne)) = parse_normal_hunk_header(lines[i]) else {
                    break;
                };
                i += 1;
                let mut hlines = Vec::new();
                while i < lines.len() && lines[i].starts_with("< ") {
                    hlines.push(('-', lines[i][2..].to_string()));
                    i += 1;
                }
                if i < lines.len() && lines[i] == "---" {
                    i += 1;
                }
                while i < lines.len() && lines[i].starts_with("> ") {
                    hlines.push(('+', lines[i][2..].to_string()));
                    i += 1;
                }
                let oc = if hop == 'a' { 0 } else { oe - os + 1 };
                let nc = if hop == 'd' { 0 } else { ne - ns + 1 };
                hunks.push(UnifiedHunk {
                    old_start: os,
                    old_count: oc,
                    new_start: ns,
                    new_count: nc,
                    lines: hlines,
                });
            }
            let _ = (s1, e1, op, s2, e2);
            if !hunks.is_empty() {
                patches.push(FilePatch {
                    old_name: String::new(),
                    new_name: String::new(),
                    hunks,
                });
            }
            continue;
        }

        i += 1;
    }

    patches
}

fn reverse_hunk(h: &UnifiedHunk) -> UnifiedHunk {
    UnifiedHunk {
        old_start: h.new_start,
        old_count: h.new_count,
        new_start: h.old_start,
        new_count: h.old_count,
        lines: h
            .lines
            .iter()
            .map(|(tag, txt)| {
                let rtag = match tag {
                    '+' => '-',
                    '-' => '+',
                    c => *c,
                };
                (rtag, txt.clone())
            })
            .collect(),
    }
}

fn match_at(file_lines: &[String], pos: usize, expected: &[&str]) -> bool {
    if pos + expected.len() > file_lines.len() {
        return false;
    }
    for (k, &exp) in expected.iter().enumerate() {
        if file_lines[pos + k] != exp {
            return false;
        }
    }
    true
}

fn apply_hunk(
    file_lines: &mut Vec<String>,
    hunk: &UnifiedHunk,
    line_offset: &mut isize,
    max_fuzz: usize,
) -> Result<usize, String> {
    let mut expected_all: Vec<&str> = Vec::new();
    let mut replacement_all: Vec<String> = Vec::new();

    for (tag, txt) in &hunk.lines {
        match tag {
            ' ' => {
                expected_all.push(txt.as_str());
                replacement_all.push(txt.clone());
            }
            '-' => expected_all.push(txt.as_str()),
            '+' => replacement_all.push(txt.clone()),
            _ => {}
        }
    }

    let base_idx = if hunk.old_count == 0 {
        (hunk.old_start as isize + *line_offset).max(0) as usize
    } else {
        ((hunk.old_start.saturating_sub(1)) as isize + *line_offset).max(0) as usize
    };

    if expected_all.is_empty() {
        let ins_pos = base_idx.min(file_lines.len());
        file_lines.splice(ins_pos..ins_pos, replacement_all.clone());
        *line_offset += replacement_all.len() as isize;
        return Ok(ins_pos + 1);
    }

    // Try exact match, then fuzz up to max_fuzz
    let lead_ctx = hunk.lines.iter().take_while(|(t, _)| *t == ' ').count();
    let trail_ctx = hunk.lines.iter().rev().take_while(|(t, _)| *t == ' ').count();

    for fuzz in 0..=max_fuzz {
        let trim_lead = fuzz.min(lead_ctx);
        let trim_trail = fuzz.min(trail_ctx);
        if trim_lead + trim_trail >= expected_all.len() {
            break;
        }
        let exp = &expected_all[trim_lead..expected_all.len() - trim_trail];
        let rep = &replacement_all[trim_lead..replacement_all.len() - trim_trail];
        let ideal = base_idx + trim_lead;

        // Search outward from ideal position
        let max_delta = file_lines.len() + 1;
        let mut found: Option<usize> = None;
        for delta in 0..=max_delta {
            if ideal + delta <= file_lines.len() && match_at(file_lines, ideal + delta, exp) {
                found = Some(ideal + delta);
                break;
            }
            if delta > 0 && delta <= ideal && match_at(file_lines, ideal - delta, exp) {
                found = Some(ideal - delta);
                break;
            }
        }

        if let Some(pos) = found {
            file_lines.splice(pos..pos + exp.len(), rep.iter().cloned());
            *line_offset += rep.len() as isize - exp.len() as isize;
            return Ok(pos + 1);
        }
    }

    Err(format!(
        "Hunk failed at line {}",
        hunk.old_start
    ))
}

fn choose_target(fp: &FilePatch, cli_orig: Option<&Path>, opts: &Options) -> Option<PathBuf> {
    if let Some(p) = cli_orig {
        return Some(p.to_path_buf());
    }
    let old_p = strip_path(&fp.old_name, opts.strip);
    let new_p = strip_path(&fp.new_name, opts.strip);
    let old_is_devnull = fp.old_name.starts_with("/dev/null");
    let new_is_devnull = fp.new_name.starts_with("/dev/null");

    if opts.reverse {
        if !new_is_devnull && new_p.exists() {
            return Some(new_p);
        }
        if !old_is_devnull {
            return Some(old_p);
        }
    } else {
        if !old_is_devnull && old_p.exists() {
            return Some(old_p);
        }
        if !new_is_devnull {
            return Some(new_p);
        }
    }
    None
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut opts = Options {
        strip: None,
        patch_file: None,
        out_file: None,
        chdir: None,
        reverse: false,
        forward: false,
        dry_run: false,
        backup: false,
        backup_suffix: ".orig".to_string(),
        remove_empty: false,
        silent: false,
        max_fuzz: 2,
    };

    let mut positional: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    let mut parsing_opts = true;

    while i < args.len() {
        if parsing_opts {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing_opts = false;
                i += 1;
                continue;
            }
            if b == b"--check" || b == b"--dry-run" {
                opts.dry_run = true;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'b' => opts.backup = true,
                        b'C' => opts.dry_run = true,
                        b'E' => opts.remove_empty = true,
                        b'N' => opts.forward = true,
                        b'R' => opts.reverse = true,
                        b's' => opts.silent = true,
                        b'f' | b't' | b'u' => {}
                        b'p' | b'i' | b'o' | b'd' | b'z' | b'F' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match opt {
                                b'p' => match val.parse::<usize>() {
                                    Ok(n) => opts.strip = Some(n),
                                    Err(_) => return usage(),
                                },
                                b'i' => opts.patch_file = Some(PathBuf::from(val)),
                                b'o' => opts.out_file = Some(PathBuf::from(val)),
                                b'd' => opts.chdir = Some(PathBuf::from(val)),
                                b'z' => {
                                    opts.backup = true;
                                    opts.backup_suffix = val;
                                }
                                b'F' => match val.parse::<usize>() {
                                    Ok(n) => opts.max_fuzz = n,
                                    Err(_) => return usage(),
                                },
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("patch: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
        }
        positional.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if let Some(ref dir) = opts.chdir {
        if let Err(e) = std::env::set_current_dir(dir) {
            eprintln!("patch: {}: {e}", dir.display());
            return ExitCode::from(2);
        }
    }

    let cli_orig = positional.first().cloned();
    let patch_path = opts.patch_file.clone().or_else(|| positional.get(1).cloned());

    let patch_text = match patch_path {
        Some(ref p) => match fs::read_to_string(p) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("patch: {}: {e}", p.display());
                return ExitCode::from(2);
            }
        },
        None => {
            let mut s = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut s) {
                eprintln!("patch: stdin: {e}");
                return ExitCode::from(2);
            }
            s
        }
    };

    let patches = parse_patches(&patch_text);
    if patches.is_empty() {
        if !opts.silent {
            eprintln!("patch: no patch found in input");
        }
        return ExitCode::from(2);
    }

    let mut had_fail = false;
    for fp in &patches {
        let Some(target) = choose_target(fp, cli_orig.as_deref(), &opts) else {
            eprintln!("patch: cannot determine target file");
            had_fail = true;
            continue;
        };

        let is_creation = if opts.reverse {
            fp.new_name.starts_with("/dev/null")
        } else {
            fp.old_name.starts_with("/dev/null")
        };
        let is_deletion = if opts.reverse {
            fp.old_name.starts_with("/dev/null")
        } else {
            fp.new_name.starts_with("/dev/null")
        };

        let existed = target.exists();
        if is_creation && existed && cli_orig.is_none() {
            if !opts.silent {
                eprintln!("patch: {}: file already exists", target.display());
            }
            had_fail = true;
            continue;
        }
        let orig_content = if existed {
            match fs::read_to_string(&target) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("patch: {}: {e}", target.display());
                    had_fail = true;
                    continue;
                }
            }
        } else {
            String::new()
        };

        let mut file_lines: Vec<String> = if orig_content.is_empty() {
            Vec::new()
        } else {
            orig_content.lines().map(String::from).collect()
        };

        if !opts.silent {
            println!("Patching file {}...", target.display());
        }

        let mut line_offset = 0isize;
        let mut patch_ok = true;
        for (idx, h) in fp.hunks.iter().enumerate() {
            let active = if opts.reverse { reverse_hunk(h) } else { h.clone() };
            match apply_hunk(&mut file_lines, &active, &mut line_offset, opts.max_fuzz) {
                Ok(applied_line) => {
                    if !opts.silent {
                        println!("Hunk #{} succeeded at {}.", idx + 1, applied_line);
                    }
                }
                Err(e) => {
                    if opts.forward {
                        // Check if already applied
                        let rev = reverse_hunk(&active);
                        let mut dummy_lines = file_lines.clone();
                        let mut dummy_off = line_offset;
                        if apply_hunk(&mut dummy_lines, &rev, &mut dummy_off, 0).is_ok() {
                            if !opts.silent {
                                eprintln!("patch: hunk #{} already applied; skipping (-N)", idx + 1);
                            }
                            continue;
                        }
                    }
                    eprintln!("patch: Hunk #{} FAILED ({e})", idx + 1);
                    patch_ok = false;
                    had_fail = true;
                }
            }
        }

        if !patch_ok || opts.dry_run {
            continue;
        }

        let dest = opts.out_file.as_deref().unwrap_or(&target);
        if opts.backup && existed && opts.out_file.is_none() {
            let mut bak = target.as_os_str().to_os_string();
            bak.push(&opts.backup_suffix);
            let _ = fs::copy(&target, &bak);
        }

        if file_lines.is_empty() && (opts.remove_empty || is_deletion) && existed {
            if let Err(e) = fs::remove_file(dest) {
                eprintln!("patch: remove {}: {e}", dest.display());
                had_fail = true;
            }
        } else {
            let mut out_str = file_lines.join("\n");
            if !file_lines.is_empty() {
                out_str.push('\n');
            }
            if let Some(parent) = dest.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = fs::create_dir_all(parent);
                }
            }
            if let Err(e) = fs::write(dest, out_str) {
                eprintln!("patch: {}: {e}", dest.display());
                had_fail = true;
            }
        }
    }

    if had_fail {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_path_levels() {
        assert_eq!(strip_path("a/b/c.txt", Some(0)), PathBuf::from("a/b/c.txt"));
        assert_eq!(strip_path("a/b/c.txt", Some(1)), PathBuf::from("b/c.txt"));
        assert_eq!(strip_path("a/b/c.txt", Some(2)), PathBuf::from("c.txt"));
    }
}
