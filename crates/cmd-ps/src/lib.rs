use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, OsString};
use std::io::{self, BufWriter, Write};
use std::process::ExitCode;

use robust_core::json_quote;
use robust_core::proc::{ProcInfo, list_processes};
use robust_core::user::{gid_name_cached as gid_name, resolve_uid_list, uid_name_cached as uid_name};

#[derive(Debug, Clone)]
struct ColumnSpec {
    key: String,
    header: String,
    right_align: bool,
}

fn usage() -> ExitCode {
    eprintln!("usage: ps [-aCcdeHhjlmrSTuvwXxZ] [-O fmt | -o fmt]");
    eprintln!("          [-G gid[,gid...]] [-J jid[,jid...]] [-p pid[,pid...]]");
    eprintln!("          [-t tty[,tty...]] [-U user[,user...]] [-D up | down | both]");
    eprintln!("       ps -L");
    ExitCode::FAILURE
}

fn print_help() {
    println!("usage: ps [-aCcdeHhjlmrSTuvwXxZ] [-O fmt | -o fmt]");
    println!("          [-G gid[,gid...]] [-J jid[,jid...]] [-p pid[,pid...]]");
    println!("          [-t tty[,tty...]] [-U user[,user...]] [-D up | down | both]");
    println!("       ps -L");
    println!();
    println!("ROBUST extensions:");
    println!("  --json    Output process list as JSON");
    println!("  --tree    Display process hierarchy as a tree");
    println!("  --help    Display this help message");
}

const ALL_KEYWORDS: &[&str] = &[
    "%cpu", "%mem", "args", "cmd", "comm", "command", "cputime", "egid", "euid", "gid", "group",
    "jid", "ni", "nice", "pcpu", "pgid", "pid", "pmem", "ppid", "rss", "ruid", "ruser", "sid", "start",
    "started", "stat", "state", "stime", "time", "tpgid", "tsid", "tt", "tty", "ucomm", "uid",
    "user", "vsz",
];

fn print_keywords() -> ExitCode {
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut line = String::new();
    for kw in ALL_KEYWORDS {
        if !line.is_empty() && line.len() + 1 + kw.len() > 78 {
            let _ = write_line_or_broken_pipe(&mut out, &line);
            line.clear();
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(kw);
    }
    if !line.is_empty() {
        let _ = write_line_or_broken_pipe(&mut out, &line);
    }
    let _ = out.flush();
    ExitCode::SUCCESS
}

fn resolve_gid_list(spec: &str) -> Result<HashSet<u32>, String> {
    let mut set = HashSet::new();
    for tok in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        if let Ok(gid) = tok.parse::<u32>() {
            set.insert(gid);
        } else {
            let c = CString::new(tok).map_err(|_| format!("invalid group: {tok}"))?;
            let grp = unsafe { libc::getgrnam(c.as_ptr()) };
            if grp.is_null() {
                return Err(format!("unknown group: {tok}"));
            }
            set.insert(unsafe { (*grp).gr_gid } as u32);
        }
    }
    if set.is_empty() {
        return Err("empty group list".to_string());
    }
    Ok(set)
}

fn stdin_tty_name() -> Option<String> {
    let ptr = unsafe { libc::ttyname(libc::STDIN_FILENO) };
    if ptr.is_null() {
        return None;
    }
    let raw = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
    Some(normalize_tty_token(&raw))
}

fn normalize_tty_token(raw: &str) -> String {
    let s = raw.strip_prefix("/dev/").unwrap_or(raw);
    match s {
        "?" | "??" | "-" => String::new(),
        "co" => "console".to_string(),
        other => other.to_string(),
    }
}

fn parse_tty_list(spec: &str) -> Vec<String> {
    spec.split([',', ' '])
        .filter(|s| !s.is_empty())
        .map(normalize_tty_token)
        .collect()
}

fn format_short_tt(tty: &str) -> String {
    if tty.is_empty() {
        "-".to_string()
    } else if tty == "console" {
        "con".to_string()
    } else if let Some(rest) = tty.strip_prefix("pts/") {
        rest.to_string()
    } else if let Some(rest) = tty.strip_prefix("tty") {
        rest.to_string()
    } else {
        tty.to_string()
    }
}

fn format_command_with_comm(args: &str, comm: &str) -> String {
    if args.is_empty() {
        return format!("[{comm}]");
    }
    #[cfg(target_os = "freebsd")]
    {
        if !comm.is_empty() {
            let first = args.split_whitespace().next().unwrap_or("");
            let base = first.rsplit('/').next().unwrap_or(first);
            if base != comm {
                return format!("{args} ({comm})");
            }
        }
    }
    let _ = comm;
    args.to_string()
}

fn matches_tty_filter(proc_info: &ProcInfo, filters: &[String]) -> bool {
    filters.iter().any(|want| {
        if want.is_empty() {
            !proc_info.has_tty || proc_info.tty.is_empty()
        } else if !proc_info.has_tty || proc_info.tty.is_empty() {
            false
        } else if proc_info.tty == *want {
            true
        } else if let Some(short) = proc_info.tty.strip_prefix("pts/") {
            short == want
        } else if let Some(short) = proc_info.tty.strip_prefix("tty") {
            short == want
        } else {
            false
        }
    })
}

fn write_line_or_broken_pipe<W: Write>(w: &mut W, line: &str) -> io::Result<bool> {
    match writeln!(w, "{line}") {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}

fn parse_i32_list(spec: &str) -> Result<HashSet<i32>, String> {
    let mut set = HashSet::new();
    for tok in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        let v: i32 = tok.parse().map_err(|_| format!("invalid id: {tok}"))?;
        set.insert(v);
    }
    Ok(set)
}

fn page_size_kb() -> u64 {
    let ps = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if ps > 0 {
        (ps as u64) / 1024
    } else {
        4
    }
}

fn format_runtime(usec: u64) -> String {
    let total_secs = usec / 1_000_000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    let hundredths = (usec % 1_000_000) / 10_000;
    format!("{mins}:{secs:02}.{hundredths:02}")
}

fn format_start_time(sec: i64) -> String {
    if sec <= 0 {
        return "-".to_string();
    }
    robust_core::time::format_local(sec, "%H:%M").unwrap_or_else(|| "-".to_string())
}

fn default_col_meta(key: &str) -> Option<(&'static str, bool)> {
    match key {
        "pid" => Some(("PID", true)),
        "ppid" => Some(("PPID", true)),
        "pgid" => Some(("PGID", true)),
        "sid" => Some(("SID", true)),
        "tpgid" => Some(("TPGID", true)),
        "tsid" => Some(("TSID", true)),
        "uid" | "euid" => Some(("UID", true)),
        "ruid" => Some(("RUID", true)),
        "user" => Some(("USER", false)),
        "ruser" => Some(("RUSER", false)),
        "gid" | "egid" => Some(("GID", true)),
        "group" => Some(("GROUP", false)),
        "jid" => Some(("JID", true)),
        "ni" | "nice" => Some(("NI", true)),
        "stat" | "state" => Some(("STAT", false)),
        "tty" => Some(("TTY", false)),
        "tt" => Some(("TT", true)),
        "vsz" => Some(("VSZ", true)),
        "rss" => Some(("RSS", true)),
        "pcpu" | "%cpu" => Some(("%CPU", true)),
        "pmem" | "%mem" => Some(("%MEM", true)),
        "time" | "cputime" => Some(("TIME", true)),
        "start" | "started" | "stime" => Some(("STARTED", false)),
        "comm" | "ucomm" => Some(("COMMAND", false)),
        "args" | "command" | "cmd" => Some(("COMMAND", false)),
        _ => None,
    }
}

fn parse_o_spec(spec: &str) -> Result<Vec<ColumnSpec>, String> {
    let mut cols = Vec::new();
    for item in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        let (key_raw, custom_hdr) = match item.split_once('=') {
            Some((k, h)) => (k, Some(h.to_string())),
            None => (item, None),
        };
        let key = key_raw.to_ascii_lowercase();
        let Some((def_hdr, right_align)) = default_col_meta(&key) else {
            return Err(format!("{key_raw}: keyword not found"));
        };
        let header = custom_hdr.unwrap_or_else(|| def_hdr.to_string());
        cols.push(ColumnSpec {
            key,
            header,
            right_align,
        });
    }
    Ok(cols)
}

fn cell_value(
    p: &ProcInfo,
    key: &str,
    ps_kb: u64,
    uid_cache: &mut HashMap<u32, String>,
    gid_cache: &mut HashMap<u32, String>,
    comm_only: bool,
    tree_prefix: Option<&str>,
) -> String {
    match key {
        "pid" => p.pid.to_string(),
        "ppid" => p.ppid.to_string(),
        "pgid" => p.pgid.to_string(),
        "sid" => p.sid.to_string(),
        "tpgid" => p.tpgid.to_string(),
        "tsid" => p.tsid.to_string(),
        "uid" | "euid" => p.uid.to_string(),
        "ruid" => p.ruid.to_string(),
        "user" => uid_name(p.uid, uid_cache),
        "ruser" => uid_name(p.ruid, uid_cache),
        "gid" | "egid" => p.gid.to_string(),
        "group" => gid_name(p.gid, gid_cache),
        "jid" => p.jid.to_string(),
        "ni" | "nice" => p.nice.to_string(),
        "stat" | "state" => p.stat.clone(),
        "tt" => format_short_tt(&p.tty),
        "tty" => {
            if p.tty.is_empty() {
                "-".to_string()
            } else {
                p.tty.clone()
            }
        }
        "vsz" => (p.vsize / 1024).to_string(),
        "rss" => (p.rss_pages.max(0) as u64 * ps_kb).to_string(),
        "pcpu" | "%cpu" => "0.0".to_string(),
        "pmem" | "%mem" => "0.0".to_string(),
        "time" | "cputime" => format_runtime(p.runtime_usec),
        "start" | "started" | "stime" => format_start_time(p.start_sec),
        "comm" | "ucomm" => match tree_prefix {
            Some(pre) => format!("{pre}{}", p.comm),
            None => p.comm.clone(),
        },
        "args" | "command" | "cmd" => {
            let text = if comm_only {
                p.comm.clone()
            } else {
                format_command_with_comm(&p.args, &p.comm)
            };
            match tree_prefix {
                Some(pre) => format!("{pre}{text}"),
                None => text,
            }
        }
        _ => String::new(),
    }
}

fn build_tree_order<'a>(procs: &[&'a ProcInfo]) -> Vec<(&'a ProcInfo, String)> {
    let pid_set: HashSet<i32> = procs.iter().map(|p| p.pid).collect();
    let mut children: HashMap<i32, Vec<&'a ProcInfo>> = HashMap::new();
    let mut roots: Vec<&'a ProcInfo> = Vec::new();

    for &p in procs {
        if p.ppid == p.pid || !pid_set.contains(&p.ppid) {
            roots.push(p);
        } else {
            children.entry(p.ppid).or_default().push(p);
        }
    }
    roots.sort_by_key(|p| p.pid);
    for list in children.values_mut() {
        list.sort_by_key(|p| p.pid);
    }

    fn dfs<'a>(
        p: &'a ProcInfo,
        prefix: &str,
        is_root: bool,
        is_last: bool,
        children: &HashMap<i32, Vec<&'a ProcInfo>>,
        out: &mut Vec<(&'a ProcInfo, String)>,
        visited: &mut HashSet<i32>,
    ) {
        if !visited.insert(p.pid) {
            return;
        }
        let own_prefix = if is_root {
            String::new()
        } else if is_last {
            format!("{prefix}└─ ")
        } else {
            format!("{prefix}├─ ")
        };
        out.push((p, own_prefix));

        let child_prefix = if is_root {
            String::new()
        } else if is_last {
            format!("{prefix}   ")
        } else {
            format!("{prefix}│  ")
        };

        if let Some(kids) = children.get(&p.pid) {
            for (idx, &kid) in kids.iter().enumerate() {
                dfs(
                    kid,
                    &child_prefix,
                    false,
                    idx + 1 == kids.len(),
                    children,
                    out,
                    visited,
                );
            }
        }
    }

    let mut out = Vec::with_capacity(procs.len());
    let mut visited = HashSet::new();
    for (idx, &r) in roots.iter().enumerate() {
        dfs(r, "", true, idx + 1 == roots.len(), &children, &mut out, &mut visited);
    }
    out
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut all_users = false;
    let mut all_no_tty = false;
    let mut comm_only = false;
    let mut fmt_user = false;
    let mut fmt_full = false;
    let mut fmt_job = false;
    let mut fmt_long = false;
    let mut fmt_vm = false;
    let mut tree = false;
    let mut sort_rss = false;
    let mut sort_cpu = false;
    let mut json = false;
    let mut custom_cols: Vec<ColumnSpec> = Vec::new();
    let mut extra_o_cols: Vec<ColumnSpec> = Vec::new();
    let mut pid_filter: Option<HashSet<i32>> = None;
    let mut uid_filter: Option<HashSet<u32>> = None;
    let mut gid_filter: Option<HashSet<u32>> = None;
    let mut jid_filter: Option<HashSet<i32>> = None;
    let mut tty_filter: Option<Vec<String>> = None;

    let mut i = 0;
    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--help" {
            print_help();
            return ExitCode::SUCCESS;
        }
        if s == "--json" {
            json = true;
            i += 1;
            continue;
        }
        if s == "--tree" {
            tree = true;
            i += 1;
            continue;
        }

        // Positional numeric PID argument (e.g., `ps 8037`, `ps -u 1 2`)
        if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) {
            match s.parse::<i32>() {
                Ok(pid) => {
                    all_users = true;
                    all_no_tty = true;
                    pid_filter.get_or_insert_with(HashSet::new).insert(pid);
                    i += 1;
                    continue;
                }
                Err(_) => {
                    eprintln!("ps: process id too large: {s}");
                    return ExitCode::FAILURE;
                }
            }
        }

        // BSD style options without leading '-' as first argument (e.g., `ps aux`, `ps ax`)
        let is_bsd_first = i == 0 && !s.starts_with('-') && !s.is_empty();
        if s.starts_with('-') || is_bsd_first {
            let chars: Vec<char> = if is_bsd_first {
                s.chars().collect()
            } else {
                s[1..].chars().collect()
            };
            let mut j = 0;
            while j < chars.len() {
                match chars[j] {
                    'a' => all_users = true,
                    'x' => all_no_tty = true,
                    'X' => all_no_tty = false,
                    'c' => comm_only = true,
                    'e' | 'A' => {
                        all_users = true;
                        all_no_tty = true;
                    }
                    'u' => fmt_user = true,
                    'f' => fmt_full = true,
                    'j' => fmt_job = true,
                    'l' => fmt_long = true,
                    'v' => fmt_vm = true,
                    'd' => tree = true,
                    'L' => return print_keywords(),
                    'm' => sort_rss = true,
                    'r' => sort_cpu = true,
                    'T' => match stdin_tty_name() {
                        Some(t) => {
                            all_users = true;
                            tty_filter.get_or_insert_with(Vec::new).push(t);
                        }
                        None => {
                            eprintln!("ps: stdin: not a terminal");
                            return ExitCode::FAILURE;
                        }
                    },
                    'C' | 'H' | 'h' | 'S' | 'w' | 'Z' => {}
                    'o' | 'O' | 'p' | 't' | 'U' | 'G' | 'J' | 'D' => {
                        let opt = chars[j];
                        let val = if j + 1 < chars.len() {
                            chars[j + 1..].iter().collect::<String>()
                        } else if i + 1 < args.len() {
                            i += 1;
                            args[i].to_string_lossy().into_owned()
                        } else {
                            return usage();
                        };
                        match opt {
                            'o' => match parse_o_spec(&val) {
                                Ok(mut cols) => custom_cols.append(&mut cols),
                                Err(e) => {
                                    eprintln!("ps: {e}");
                                    return ExitCode::FAILURE;
                                }
                            },
                            'O' => match parse_o_spec(&val) {
                                Ok(mut cols) => extra_o_cols.append(&mut cols),
                                Err(e) => {
                                    eprintln!("ps: {e}");
                                    return ExitCode::FAILURE;
                                }
                            },
                            'p' => match parse_i32_list(&val) {
                                Ok(set) => {
                                    all_users = true;
                                    all_no_tty = true;
                                    pid_filter.get_or_insert_with(HashSet::new).extend(set);
                                }
                                Err(e) => {
                                    eprintln!("ps: {e}");
                                    return ExitCode::FAILURE;
                                }
                            },
                            't' => {
                                let ttys = parse_tty_list(&val);
                                if ttys.is_empty() {
                                    return usage();
                                }
                                all_users = true;
                                if ttys.iter().any(|t| t.is_empty()) {
                                    all_no_tty = true;
                                }
                                tty_filter.get_or_insert_with(Vec::new).extend(ttys);
                            }
                            'U' => match resolve_uid_list(&val) {
                                Ok(set) => {
                                    all_users = true;
                                    all_no_tty = true;
                                    uid_filter = Some(set);
                                }
                                Err(e) => {
                                    eprintln!("ps: {e}");
                                    return ExitCode::FAILURE;
                                }
                            },
                            'G' => match resolve_gid_list(&val) {
                                Ok(set) => {
                                    all_users = true;
                                    all_no_tty = true;
                                    gid_filter = Some(set);
                                }
                                Err(e) => {
                                    eprintln!("ps: {e}");
                                    return ExitCode::FAILURE;
                                }
                            },
                            'J' => match parse_i32_list(&val) {
                                Ok(set) => {
                                    all_users = true;
                                    all_no_tty = true;
                                    jid_filter = Some(set);
                                }
                                Err(e) => {
                                    eprintln!("ps: {e}");
                                    return ExitCode::FAILURE;
                                }
                            },
                            'D' => {
                                if !matches!(val.as_str(), "up" | "down" | "both") {
                                    eprintln!("ps: invalid -D direction: {val}");
                                    return usage();
                                }
                                tree = true;
                            }
                            _ => unreachable!(),
                        }
                        break;
                    }
                    other => {
                        eprintln!("ps: illegal option -- {other}");
                        return usage()
                    }
                }
                j += 1;
            }
            i += 1;
            continue;
        }
        return usage();
    }

    let procs = match list_processes(true) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("ps: {e}");
            return ExitCode::FAILURE;
        }
    };

    let my_uid = unsafe { libc::geteuid() };
    let mut selected: Vec<&ProcInfo> = procs
        .iter()
        .filter(|p| {
            if let Some(ref pf) = pid_filter {
                if !pf.contains(&p.pid) {
                    return false;
                }
            }
            if let Some(ref uf) = uid_filter {
                if !uf.contains(&p.ruid) && !uf.contains(&p.uid) {
                    return false;
                }
            }
            if let Some(ref gf) = gid_filter {
                if !gf.contains(&p.gid) {
                    return false;
                }
            }
            if let Some(ref jf) = jid_filter {
                if !jf.contains(&p.jid) {
                    return false;
                }
            }
            if let Some(ref tf) = tty_filter {
                if !matches_tty_filter(p, tf) {
                    return false;
                }
            }
            if !all_users && p.uid != my_uid {
                return false;
            }
            if !all_no_tty && !p.has_tty {
                return false;
            }
            true
        })
        .collect();

    if sort_rss {
        selected.sort_by(|a, b| b.rss_pages.cmp(&a.rss_pages).then(a.pid.cmp(&b.pid)));
    } else if sort_cpu {
        selected.sort_by(|a, b| b.runtime_usec.cmp(&a.runtime_usec).then(a.pid.cmp(&b.pid)));
    } else {
        selected.sort_by_key(|p| (p.tdev, p.pid));
    }

    let ps_kb = page_size_kb();
    let mut uid_cache = HashMap::new();
    let mut gid_cache = HashMap::new();

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    if json {
        if !matches!(write_line_or_broken_pipe(&mut out, "["), Ok(true)) {
            return ExitCode::SUCCESS;
        }
        for (idx, p) in selected.iter().enumerate() {
            let user = uid_name(p.uid, &mut uid_cache);
            let comma = if idx + 1 < selected.len() { "," } else { "" };
            let tty_str = if p.tty.is_empty() { "??" } else { p.tty.as_str() };
            let line = format!(
                "  {{\"pid\":{},\"ppid\":{},\"pgid\":{},\"sid\":{},\"uid\":{},\"user\":{},\"gid\":{},\"jid\":{},\"tty\":{},\"stat\":{},\"vsz_kb\":{},\"rss_kb\":{},\"time\":{},\"comm\":{},\"args\":{}}}{}",
                p.pid,
                p.ppid,
                p.pgid,
                p.sid,
                p.uid,
                json_quote(&user),
                p.gid,
                p.jid,
                json_quote(tty_str),
                json_quote(&p.stat),
                p.vsize / 1024,
                p.rss_pages.max(0) as u64 * ps_kb,
                json_quote(&format_runtime(p.runtime_usec)),
                json_quote(&p.comm),
                json_quote(&p.args),
                comma
            );
            if !matches!(write_line_or_broken_pipe(&mut out, &line), Ok(true)) {
                return ExitCode::SUCCESS;
            }
        }
        let _ = write_line_or_broken_pipe(&mut out, "]");
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    let cols: Vec<ColumnSpec> = if !custom_cols.is_empty() {
        custom_cols
    } else if !extra_o_cols.is_empty() {
        let mut c = parse_o_spec("pid").unwrap();
        c.append(&mut extra_o_cols);
        c.append(&mut parse_o_spec("tt,stat,time,command").unwrap());
        c
    } else if fmt_user {
        parse_o_spec("user,pid,vsz,rss,tt,stat,start,time,command").unwrap()
    } else if fmt_job {
        parse_o_spec("user,pid,ppid,pgid,sid,stat,tt,time,command").unwrap()
    } else if fmt_full {
        parse_o_spec("user,pid,ppid,tt,stat,start,time,command").unwrap()
    } else if fmt_long {
        parse_o_spec("uid,pid,ppid,vsz,rss,stat,tt,time,command").unwrap()
    } else if fmt_vm {
        parse_o_spec("pid,stat,time,vsz,rss,command").unwrap()
    } else {
        parse_o_spec("pid,tt,stat,time,command").unwrap()
    };

    let ordered: Vec<(&ProcInfo, Option<String>)> = if tree {
        build_tree_order(&selected)
            .into_iter()
            .map(|(p, pre)| (p, Some(pre)))
            .collect()
    } else {
        selected.into_iter().map(|p| (p, None)).collect()
    };

    let mut rows: Vec<Vec<String>> = Vec::with_capacity(ordered.len());
    for (p, pre) in &ordered {
        let mut row = Vec::with_capacity(cols.len());
        for col in &cols {
            row.push(cell_value(
                p,
                &col.key,
                ps_kb,
                &mut uid_cache,
                &mut gid_cache,
                comm_only,
                pre.as_deref(),
            ));
        }
        rows.push(row);
    }

    let mut widths: Vec<usize> = cols.iter().map(|c| c.header.len()).collect();
    for row in &rows {
        for (idx, cell) in row.iter().enumerate() {
            if idx + 1 < cols.len() {
                widths[idx] = widths[idx].max(cell.len());
            }
        }
    }

    let show_header = cols.iter().any(|c| !c.header.is_empty());
    if show_header {
        let mut line = String::new();
        for (idx, col) in cols.iter().enumerate() {
            if idx > 0 {
                line.push(' ');
            }
            if idx + 1 == cols.len() {
                line.push_str(&col.header);
            } else if col.right_align {
                line.push_str(&format!("{:>w$}", col.header, w = widths[idx]));
            } else {
                line.push_str(&format!("{:<w$}", col.header, w = widths[idx]));
            }
        }
        if !matches!(write_line_or_broken_pipe(&mut out, line.trim_end()), Ok(true)) {
            return ExitCode::SUCCESS;
        }
    }

    for row in &rows {
        let mut line = String::new();
        for (idx, cell) in row.iter().enumerate() {
            if idx > 0 {
                line.push(' ');
            }
            if idx + 1 == cols.len() {
                line.push_str(cell);
            } else if cols[idx].right_align {
                line.push_str(&format!("{:>w$}", cell, w = widths[idx]));
            } else {
                line.push_str(&format!("{:<w$}", cell, w = widths[idx]));
            }
        }
        if !matches!(write_line_or_broken_pipe(&mut out, &line), Ok(true)) {
            return ExitCode::SUCCESS;
        }
    }
    let _ = out.flush();

    if rows.is_empty() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_custom_o_spec() {
        let cols = parse_o_spec("pid=PROC,tty,tt,comm=").unwrap();
        assert_eq!(cols.len(), 4);
        assert_eq!(cols[0].header, "PROC");
        assert_eq!(cols[1].header, "TTY");
        assert_eq!(cols[2].header, "TT");
        assert_eq!(cols[3].header, "");
    }

    #[test]
    fn tty_filter_matching() {
        let p_tty = ProcInfo {
            pid: 100,
            ppid: 1,
            pgid: 100,
            sid: 100,
            tpgid: 100,
            tsid: 100,
            uid: 501,
            ruid: 501,
            gid: 20,
            jid: 0,
            nice: 0,
            start_sec: 0,
            start_usec: 0,
            runtime_usec: 0,
            vsize: 0,
            rss_pages: 0,
            stat_char: 'S',
            stat: "Ss+".to_string(),
            has_tty: true,
            tdev: 1,
            tty: "ttys000".to_string(),
            comm: "zsh".to_string(),
            args: "-zsh".to_string(),
        };
        let p_notty = ProcInfo {
            has_tty: false,
            tty: String::new(),
            ..p_tty.clone()
        };
        assert!(matches_tty_filter(&p_tty, &parse_tty_list("ttys000")));
        assert!(matches_tty_filter(&p_tty, &parse_tty_list("/dev/ttys000")));
        assert!(matches_tty_filter(&p_tty, &parse_tty_list("s000")));
        assert!(!matches_tty_filter(&p_tty, &parse_tty_list("ttys001")));
        assert!(!matches_tty_filter(&p_tty, &parse_tty_list("?")));
        assert!(matches_tty_filter(&p_notty, &parse_tty_list("?")));
        assert!(matches_tty_filter(&p_notty, &parse_tty_list("??")));
        assert!(!matches_tty_filter(&p_notty, &parse_tty_list("ttys000")));
    }

    #[test]
    fn positional_pid_argument_works() {
        let my_pid = std::process::id().to_string();
        assert_eq!(run(&[OsString::from(&my_pid)]), ExitCode::SUCCESS);
        // Non-existent PID should return exit code 1 (FreeBSD ps compatibility)
        assert_eq!(run(&[OsString::from("99999999")]), ExitCode::FAILURE);
    }
}
