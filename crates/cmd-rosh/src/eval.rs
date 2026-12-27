//! POSIX shell execution engine and built-in commands for `rosh`.

use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::{CString, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::io::{AsRawFd, IntoRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::ast::*;
use crate::complete::AppletMeta;
use crate::expand::{expand_heredoc, expand_word_nosplit, expand_words, glob_match};
use crate::parser::{Parser, is_valid_name, split_assignment};

/// Optional callback injected by `robust-cli` (Phase B) to dispatch built-in ROBUST applets.
pub type AppletRunner = fn(&str, &[OsString]) -> Option<ExitCode>;

use std::sync::atomic::{AtomicU64, Ordering};

static PENDING_SIGNALS: AtomicU64 = AtomicU64::new(0);

extern "C" fn rosh_trap_handler(sig: libc::c_int) {
    if (1..64).contains(&sig) {
        PENDING_SIGNALS.fetch_or(1u64 << (sig as u32), Ordering::SeqCst);
    }
}

fn parse_trap_signal(spec: &str) -> Option<(i32, &'static str)> {
    let upper = spec.to_ascii_uppercase();
    let trimmed = upper.strip_prefix("SIG").unwrap_or(&upper);
    if trimmed == "0" || trimmed == "EXIT" {
        return Some((0, "EXIT"));
    }
    let num = robust_core::signal::parse_signal(spec)?;
    if num <= 0 || num >= 64 {
        return None;
    }
    let canon = robust_core::signal::SIGNAL_NAMES
        .iter()
        .copied()
        .find(|&name| robust_core::signal::parse_signal(name) == Some(num))?;
    Some((num, canon))
}

fn install_trap_signal(sig: i32, action: Option<&str>) {
    if sig <= 0 || sig >= 64 {
        return;
    }
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        libc::sigemptyset(&mut sa.sa_mask);
        sa.sa_flags = 0;
        sa.sa_sigaction = match action {
            None => libc::SIG_DFL,
            Some("") => libc::SIG_IGN,
            Some(_) => rosh_trap_handler as *const () as usize,
        };
        libc::sigaction(sig as libc::c_int, &sa, std::ptr::null_mut());
    }
}

fn is_shell_keyword(s: &str) -> bool {
    matches!(
        s,
        "!" | "{"
            | "}"
            | "case"
            | "do"
            | "done"
            | "elif"
            | "else"
            | "esac"
            | "fi"
            | "for"
            | "if"
            | "in"
            | "then"
            | "until"
            | "while"
    )
}

fn is_special_builtin(s: &str) -> bool {
    matches!(
        s,
        ":" | "."
            | "break"
            | "continue"
            | "eval"
            | "exec"
            | "exit"
            | "export"
            | "readonly"
            | "return"
            | "set"
            | "shift"
            | "times"
            | "trap"
            | "unset"
    )
}

fn normalize_logical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::RootDir => out.push("/"),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
                if out.as_os_str().is_empty() {
                    out.push("/");
                }
            }
            std::path::Component::Normal(p) => out.push(p),
            std::path::Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push("/");
    }
    out
}

/// Split a `read` line according to POSIX IFS rules, honoring backslash-escaped characters.
fn split_read_fields(chars: &[(char, bool)], ifs: &str, nvars: usize) -> Vec<String> {
    let is_ifs = |c: char| ifs.contains(c);
    let is_ifs_ws = |c: char| matches!(c, ' ' | '\t' | '\n') && is_ifs(c);
    let is_ifs_nonws = |c: char| !matches!(c, ' ' | '\t' | '\n') && is_ifs(c);

    let len = chars.len();
    let mut pos = 0usize;

    // Skip leading unescaped IFS whitespace
    while pos < len && !chars[pos].1 && is_ifs_ws(chars[pos].0) {
        pos += 1;
    }

    let mut fields = Vec::with_capacity(nvars);
    for idx in 0..nvars {
        if idx + 1 == nvars {
            let mut end = len;
            while end > pos && !chars[end - 1].1 && is_ifs_ws(chars[end - 1].0) {
                end -= 1;
            }
            if end > pos && !chars[end - 1].1 && is_ifs_nonws(chars[end - 1].0) {
                let mut probe = end - 1;
                while probe > pos && !chars[probe - 1].1 && is_ifs_ws(chars[probe - 1].0) {
                    probe -= 1;
                }
                let prev_is_nonws =
                    probe > pos && !chars[probe - 1].1 && is_ifs_nonws(chars[probe - 1].0);
                let has_internal_sep = chars[pos..probe]
                    .iter()
                    .any(|&(c, esc)| !esc && is_ifs(c));
                if !prev_is_nonws && !has_internal_sep {
                    end = probe;
                }
            }
            let val: String = chars[pos..end].iter().map(|&(c, _)| c).collect();
            fields.push(val);
            break;
        }

        if pos >= len {
            fields.push(String::new());
            continue;
        }

        let start = pos;
        while pos < len && (chars[pos].1 || !is_ifs(chars[pos].0)) {
            pos += 1;
        }
        let val: String = chars[start..pos].iter().map(|&(c, _)| c).collect();
        fields.push(val);

        while pos < len && !chars[pos].1 && is_ifs_ws(chars[pos].0) {
            pos += 1;
        }
        if pos < len && !chars[pos].1 && is_ifs_nonws(chars[pos].0) {
            pos += 1;
            while pos < len && !chars[pos].1 && is_ifs_ws(chars[pos].0) {
                pos += 1;
            }
        }
    }
    fields
}

#[derive(Debug, Default, Clone)]
pub struct ShellOpts {
    pub errexit: bool,   // -e
    pub nounset: bool,   // -u
    pub xtrace: bool,    // -x
    pub noglob: bool,    // -f
    pub noexec: bool,    // -n
    pub verbose: bool,   // -v
    pub allexport: bool, // -a
    pub noclobber: bool, // -C
    pub pipefail: bool,  // -o pipefail
}

impl ShellOpts {
    pub fn flag_string(&self) -> String {
        let mut s = String::new();
        if self.allexport {
            s.push('a');
        }
        if self.noclobber {
            s.push('C');
        }
        if self.errexit {
            s.push('e');
        }
        if self.noglob {
            s.push('f');
        }
        if self.noexec {
            s.push('n');
        }
        if self.nounset {
            s.push('u');
        }
        if self.verbose {
            s.push('v');
        }
        if self.xtrace {
            s.push('x');
        }
        s
    }
}

pub enum Flow {
    None,
    Break(usize),
    Continue(usize),
    Return(i32),
    Exit(i32),
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: usize,
    pub pid: i32,
    pub cmd: String,
    pub stopped: bool,
}

pub struct Shell {
    pub vars: HashMap<String, String>,
    pub exported: HashSet<String>,
    pub readonly: HashSet<String>,
    pub local_scopes: Vec<HashMap<String, Option<String>>>,
    pub local_opts_scopes: Vec<Option<ShellOpts>>,
    pub positional: Vec<String>,
    pub arg0: String,
    pub funcs: HashMap<String, Command>,
    pub aliases: HashMap<String, String>,
    pub expanding_aliases: HashSet<String>,
    pub traps: HashMap<String, String>,
    pub opts: ShellOpts,
    pub last_status: i32,
    pub last_bg_pid: Option<i32>,
    pub bg_pids: Vec<i32>,
    pub jobs: Vec<Job>,
    pub next_job_id: usize,
    pub interactive: bool,
    pub loop_depth: usize,
    pub func_depth: usize,
    pub applet_runner: Option<AppletRunner>,
    pub applet_meta: &'static [AppletMeta],
    pub prefer_builtin: bool,
    pub posix_sh_mode: bool,
    pub history: Vec<String>,
    pub getopts_char_pos: usize,
    pub root_pid: u32,
}

impl Shell {
    pub fn new(arg0: String, positional: Vec<String>) -> Self {
        let mut vars = HashMap::new();
        let mut exported = HashSet::new();
        for (k, v) in env::vars() {
            vars.insert(k.clone(), v);
            exported.insert(k);
        }
        // POSIX/FreeBSD security: never inherit IFS from the environment on startup.
        vars.insert("IFS".to_string(), " \t\n".to_string());
        exported.remove("IFS");

        // POSIX/FreeBSD: validate inherited PWD against "."; fall back to getcwd().
        let pwd_valid = vars.get("PWD").is_some_and(|p| {
            let path = Path::new(p);
            if !path.is_absolute()
                || path.components().any(|c| {
                    matches!(
                        c,
                        std::path::Component::CurDir | std::path::Component::ParentDir
                    )
                })
            {
                return false;
            }
            match (fs::metadata(path), fs::metadata(".")) {
                (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
                _ => false,
            }
        });
        if !pwd_valid {
            if let Ok(cwd) = env::current_dir() {
                let s = cwd.to_string_lossy().into_owned();
                vars.insert("PWD".to_string(), s.clone());
                exported.insert("PWD".to_string());
                unsafe { env::set_var("PWD", &s) };
            }
        }
        vars.insert("OPTIND".to_string(), "1".to_string());
        if !vars.contains_key("PS1") {
            vars.insert("PS1".to_string(), "rosh$ ".to_string());
        }
        if !vars.contains_key("PS2") {
            vars.insert("PS2".to_string(), "> ".to_string());
        }
        let prefer_builtin = vars
            .get("ROSH_PREFER_BUILTIN")
            .map(|v| v != "0")
            .unwrap_or(true);

        Self {
            vars,
            exported,
            readonly: HashSet::new(),
            local_scopes: Vec::new(),
            local_opts_scopes: Vec::new(),
            positional,
            arg0,
            funcs: HashMap::new(),
            aliases: HashMap::new(),
            expanding_aliases: HashSet::new(),
            traps: HashMap::new(),
            opts: ShellOpts::default(),
            last_status: 0,
            last_bg_pid: None,
            bg_pids: Vec::new(),
            jobs: Vec::new(),
            next_job_id: 1,
            interactive: false,
            loop_depth: 0,
            func_depth: 0,
            applet_runner: None,
            applet_meta: &[],
            prefer_builtin,
            posix_sh_mode: false,
            history: Vec::new(),
            getopts_char_pos: 0,
            root_pid: std::process::id(),
        }
    }

    pub fn reap_jobs(&mut self) {
        let mut i = 0;
        while i < self.jobs.len() {
            let pid = self.jobs[i].pid;
            let mut status: libc::c_int = 0;
            let r = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
            if r > 0 {
                let job = self.jobs.remove(i);
                self.bg_pids.retain(|&p| p != pid);
                if self.interactive {
                    eprintln!("[{}] Done    {}", job.id, job.cmd);
                }
            } else {
                i += 1;
            }
        }
    }

    fn resolve_job_arg(&self, spec: Option<&str>) -> Option<usize> {
        if self.jobs.is_empty() {
            return None;
        }
        let Some(s) = spec else {
            return Some(self.jobs.len() - 1);
        };
        let num_str = s.strip_prefix('%').unwrap_or(s);
        if let Ok(jid) = num_str.parse::<usize>() {
            return self.jobs.iter().position(|j| j.id == jid);
        }
        Some(self.jobs.len() - 1)
    }

    pub fn has_applet(&self, name: &str) -> bool {
        self.applet_meta.iter().any(|m| m.name == name)
    }

    pub fn histfile_path(&self) -> Option<PathBuf> {
        if let Some(p) = self.get_var("ROSH_HISTFILE") {
            if !p.is_empty() {
                return Some(PathBuf::from(p));
            }
        }
        self.get_var("HOME")
            .map(|h| Path::new(&h).join(".rosh_history"))
    }

    pub fn histsize(&self) -> usize {
        self.get_var("ROSH_HISTSIZE")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(2000)
    }

    pub fn load_history(&mut self) {
        let Some(p) = self.histfile_path() else {
            return;
        };
        if let Ok(content) = fs::read_to_string(p) {
            let max = self.histsize();
            let lines: Vec<String> = content
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(String::from)
                .collect();
            let start = lines.len().saturating_sub(max);
            self.history = lines[start..].to_vec();
        }
    }

    pub fn push_history(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().map(String::as_str) == Some(trimmed) {
            return;
        }
        self.history.push(trimmed.to_string());
        let max = self.histsize();
        if self.history.len() > max {
            let drain = self.history.len() - max;
            self.history.drain(..drain);
        }
    }

    pub fn save_history(&self) {
        let Some(p) = self.histfile_path() else {
            return;
        };
        let mut out = String::new();
        for h in &self.history {
            out.push_str(h);
            out.push('\n');
        }
        let _ = fs::write(p, out);
    }

    fn source_if_exists(&mut self, path: &Path) -> bool {
        let Ok(src) = fs::read_to_string(path) else {
            return false;
        };
        if let Err(e) = self.eval_str(&src) {
            eprintln!("rosh: {}: {e}", path.display());
        }
        true
    }

    pub fn load_startup_files(&mut self, login: bool, interactive: bool, norc: bool) {
        if norc {
            return;
        }
        let home = self.get_var("HOME").map(PathBuf::from);
        if login {
            self.source_if_exists(Path::new("/etc/profile"));
            if let Some(ref h) = home {
                if self.posix_sh_mode {
                    self.source_if_exists(&h.join(".profile"));
                } else {
                    // Priority: ~/.rosh_profile -> ~/.rologin -> ~/.profile
                    let candidates = [
                        h.join(".rosh_profile"),
                        h.join(".rologin"),
                        h.join(".profile"),
                    ];
                    for c in &candidates {
                        if self.source_if_exists(c) {
                            break;
                        }
                    }
                }
            }
        }
        if interactive {
            if self.posix_sh_mode {
                if let Some(env_file) = self.get_var("ENV") {
                    if !env_file.is_empty() {
                        self.source_if_exists(Path::new(&env_file));
                    }
                }
            } else if let Some(ref h) = home {
                self.source_if_exists(&h.join(".roshrc"));
            }
        }
    }

    pub fn run_logout_files(&mut self, login: bool, norc: bool) {
        if !login || norc || self.posix_sh_mode {
            return;
        }
        if let Some(h) = self.get_var("HOME").map(PathBuf::from) {
            for name in [".rosh_logout", ".rologout"] {
                if self.source_if_exists(&h.join(name)) {
                    break;
                }
            }
        }
    }

    pub fn get_var(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }

    pub fn get_positional(&self, idx: usize) -> Option<String> {
        if idx == 0 {
            Some(self.arg0.clone())
        } else {
            self.positional.get(idx - 1).cloned()
        }
    }

    pub fn set_var(&mut self, name: &str, val: &str) -> Result<(), String> {
        if self.readonly.contains(name) {
            return Err(format!("{name}: is read only"));
        }
        self.vars.insert(name.to_string(), val.to_string());
        if self.opts.allexport || self.exported.contains(name) {
            self.exported.insert(name.to_string());
            unsafe { env::set_var(name, val) };
        }
        if name == "ROSH_PREFER_BUILTIN" {
            self.prefer_builtin = val != "0";
        }
        if name == "OPTIND" && val == "1" {
            self.getopts_char_pos = 0;
        }
        Ok(())
    }

    pub fn unset_var(&mut self, name: &str) -> Result<(), String> {
        if self.readonly.contains(name) {
            return Err(format!("{name}: is read only"));
        }
        self.vars.remove(name);
        self.exported.remove(name);
        unsafe { env::remove_var(name) };
        Ok(())
    }

    pub fn eval_str(&mut self, src: &str) -> Result<Flow, String> {
        self.eval_str_with_cond(src, false)
    }

    pub fn eval_str_with_cond(&mut self, src: &str, in_cond: bool) -> Result<Flow, String> {
        let toks = lex(src)?;
        let mut parser = Parser::new(toks);
        let list = parser.parse_program()?;
        if self.opts.noexec {
            return Ok(Flow::None);
        }
        self.exec_list(&list, in_cond)
    }

    pub fn reset_traps_for_subshell(&mut self) {
        PENDING_SIGNALS.store(0, Ordering::SeqCst);
        let keys: Vec<String> = self.traps.keys().cloned().collect();
        for k in keys {
            if k == "EXIT" {
                self.traps.remove(&k);
            } else if let Some(act) = self.traps.get(&k) {
                if !act.is_empty() {
                    if let Some((sig, _)) = parse_trap_signal(&k) {
                        install_trap_signal(sig, None);
                    }
                    self.traps.remove(&k);
                }
            }
        }
    }

    pub fn run_pending_traps(&mut self) -> Result<Flow, String> {
        let mask = PENDING_SIGNALS.swap(0, Ordering::SeqCst);
        if mask == 0 {
            return Ok(Flow::None);
        }
        for sig in 1..64i32 {
            if (mask & (1u64 << (sig as u32))) == 0 {
                continue;
            }
            let Some((_, canon)) = parse_trap_signal(&sig.to_string()) else {
                continue;
            };
            if let Some(act) = self.traps.get(canon).cloned() {
                if !act.is_empty() {
                    let saved = self.last_status;
                    let flow = self.eval_str(&act)?;
                    if let Flow::Exit(c) = flow {
                        return Ok(Flow::Exit(c));
                    }
                    self.last_status = saved;
                }
            }
        }
        Ok(Flow::None)
    }

    pub fn run_exit_trap(&mut self, exit_code: i32) -> i32 {
        let _ = self.run_pending_traps();
        if let Some(act) = self.traps.remove("EXIT") {
            if !act.is_empty() {
                self.last_status = exit_code;
                if let Ok(Flow::Exit(c)) = self.eval_str(&act) {
                    return c;
                }
            }
        }
        exit_code
    }

    /// Capture stdout of a command string for `$(...)` and `` `...` ``.
    pub fn capture_command(&mut self, cmd_src: &str) -> Result<String, String> {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(format!("pipe failed: {}", io::Error::last_os_error()));
        }
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            unsafe {
                libc::close(fds[0]);
                libc::close(fds[1]);
            }
            return Err(format!("fork failed: {}", io::Error::last_os_error()));
        }
        if pid == 0 {
            unsafe {
                libc::close(fds[0]);
                libc::dup2(fds[1], libc::STDOUT_FILENO);
                libc::close(fds[1]);
            }
            self.reset_traps_for_subshell();
            let code = match self.eval_str(cmd_src) {
                Ok(Flow::Exit(c)) | Ok(Flow::Return(c)) => c,
                Ok(_) => self.last_status,
                Err(e) => {
                    eprintln!("rosh: {e}");
                    1
                }
            };
            let code = self.run_exit_trap(code);
            let _ = io::stdout().flush();
            let _ = io::stderr().flush();
            unsafe { libc::_exit(code & 0xff) };
        }

        unsafe { libc::close(fds[1]) };
        let mut reader = unsafe {
            use std::os::unix::io::FromRawFd;
            File::from_raw_fd(fds[0])
        };
        let mut buf = Vec::new();
        let _ = reader.read_to_end(&mut buf);
        drop(reader);

        let mut status: libc::c_int = 0;
        unsafe { libc::waitpid(pid, &mut status, 0) };
        self.last_status = wait_status_to_code(status);

        let mut s = String::from_utf8_lossy(&buf).into_owned();
        while s.ends_with('\n') {
            s.pop();
        }
        Ok(s)
    }

    pub fn exec_list(&mut self, list: &List, in_cond: bool) -> Result<Flow, String> {
        for item in &list.items {
            if item.background {
                let pid = unsafe { libc::fork() };
                if pid < 0 {
                    return Err(format!("fork: {}", io::Error::last_os_error()));
                }
                if pid == 0 {
                    self.reset_traps_for_subshell();
                    let code = match self.exec_and_or(&item.and_or, false) {
                        Ok(Flow::Exit(c)) => c,
                        Ok(_) => self.last_status,
                        Err(e) => {
                            eprintln!("rosh: {e}");
                            1
                        }
                    };
                    let code = self.run_exit_trap(code);
                    let _ = io::stdout().flush();
                    let _ = io::stderr().flush();
                    unsafe { libc::_exit(code & 0xff) };
                }
                self.last_bg_pid = Some(pid);
                self.bg_pids.push(pid);
                let jid = self.next_job_id;
                self.next_job_id += 1;
                self.jobs.push(Job {
                    id: jid,
                    pid,
                    cmd: "background job".to_string(),
                    stopped: false,
                });
                if self.interactive {
                    eprintln!("[{jid}] {pid}");
                }
                self.last_status = 0;
            } else {
                let flow = self.exec_and_or(&item.and_or, in_cond)?;
                if !matches!(flow, Flow::None) {
                    return Ok(flow);
                }
                let trap_flow = self.run_pending_traps()?;
                if !matches!(trap_flow, Flow::None) {
                    return Ok(trap_flow);
                }
            }
        }
        Ok(Flow::None)
    }

    fn exec_and_or(&mut self, ao: &AndOr, in_cond: bool) -> Result<Flow, String> {
        let has_rest = !ao.rest.is_empty();
        let flow = self.exec_pipeline(&ao.first, in_cond || has_rest)?;
        if !matches!(flow, Flow::None) {
            return Ok(flow);
        }
        if !has_rest {
            let is_compound = ao.first.commands.len() == 1
                && matches!(
                    ao.first.commands[0],
                    Command::BraceGroup(..)
                        | Command::If { .. }
                        | Command::For { .. }
                        | Command::While { .. }
                        | Command::Case { .. }
                );
            if self.opts.errexit
                && !in_cond
                && !ao.first.negated
                && !is_compound
                && self.last_status != 0
            {
                return Ok(Flow::Exit(self.last_status));
            }
            return Ok(Flow::None);
        }
        for (idx, (is_and, pipe)) in ao.rest.iter().enumerate() {
            let run = if *is_and {
                self.last_status == 0
            } else {
                self.last_status != 0
            };
            if run {
                let is_last = idx + 1 == ao.rest.len();
                let f = self.exec_pipeline(pipe, in_cond || !is_last)?;
                if !matches!(f, Flow::None) {
                    return Ok(f);
                }
                let is_compound = pipe.commands.len() == 1
                    && matches!(
                        pipe.commands[0],
                        Command::BraceGroup(..)
                            | Command::If { .. }
                            | Command::For { .. }
                            | Command::While { .. }
                            | Command::Case { .. }
                    );
                if is_last
                    && self.opts.errexit
                    && !in_cond
                    && !pipe.negated
                    && !is_compound
                    && self.last_status != 0
                {
                    return Ok(Flow::Exit(self.last_status));
                }
            }
        }
        Ok(Flow::None)
    }

    fn exec_pipeline(&mut self, pipe: &Pipeline, in_cond: bool) -> Result<Flow, String> {
        if pipe.commands.len() == 1 {
            let flow = self.exec_command(&pipe.commands[0], in_cond || pipe.negated)?;
            if pipe.negated {
                self.last_status = if self.last_status == 0 { 1 } else { 0 };
            }
            return Ok(flow);
        }

        let n = pipe.commands.len();
        let mut prev_read: Option<RawFd> = None;
        let mut pids = Vec::with_capacity(n);

        for (i, cmd) in pipe.commands.iter().enumerate() {
            let is_last = i + 1 == n;
            let mut fds = [0i32; 2];
            if !is_last && unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
                return Err(format!("pipe: {}", io::Error::last_os_error()));
            }
            let pid = unsafe { libc::fork() };
            if pid < 0 {
                return Err(format!("fork: {}", io::Error::last_os_error()));
            }
            if pid == 0 {
                if let Some(rfd) = prev_read {
                    unsafe {
                        libc::dup2(rfd, libc::STDIN_FILENO);
                        libc::close(rfd);
                    }
                }
                if !is_last {
                    unsafe {
                        libc::close(fds[0]);
                        libc::dup2(fds[1], libc::STDOUT_FILENO);
                        libc::close(fds[1]);
                    }
                }
                let code = match self.exec_command(cmd, false) {
                    Ok(Flow::Exit(c)) | Ok(Flow::Return(c)) => c,
                    Ok(_) => self.last_status,
                    Err(e) => {
                        eprintln!("rosh: {e}");
                        1
                    }
                };
                let _ = io::stdout().flush();
                let _ = io::stderr().flush();
                unsafe { libc::_exit(code & 0xff) };
            }

            if let Some(rfd) = prev_read {
                unsafe { libc::close(rfd) };
            }
            if !is_last {
                unsafe { libc::close(fds[1]) };
                prev_read = Some(fds[0]);
            }
            pids.push(pid);
        }

        let mut last_code = 0;
        let mut fail_code = 0;
        for pid in pids {
            let mut status: libc::c_int = 0;
            unsafe { libc::waitpid(pid, &mut status, 0) };
            let c = wait_status_to_code(status);
            if c != 0 {
                fail_code = c;
            }
            last_code = c;
        }
        let raw_code = if self.opts.pipefail && fail_code != 0 {
            fail_code
        } else {
            last_code
        };
        self.last_status = if pipe.negated {
            if raw_code == 0 { 1 } else { 0 }
        } else {
            raw_code
        };
        Ok(Flow::None)
    }

    fn exec_command(&mut self, cmd: &Command, in_cond: bool) -> Result<Flow, String> {
        match cmd {
            Command::Simple {
                assigns,
                words,
                redirs,
            } => self.exec_simple(assigns, words, redirs, in_cond),
            Command::Subshell(list, redirs) => {
                let pid = unsafe { libc::fork() };
                if pid < 0 {
                    return Err(format!("fork: {}", io::Error::last_os_error()));
                }
                if pid == 0 {
                    self.reset_traps_for_subshell();
                    if let Err(e) = self.apply_redirs(redirs) {
                        eprintln!("rosh: {e}");
                        unsafe { libc::_exit(1) };
                    }
                    let code = match self.exec_list(list, in_cond) {
                        Ok(Flow::Exit(c)) | Ok(Flow::Return(c)) => c,
                        Ok(_) => self.last_status,
                        Err(e) => {
                            eprintln!("rosh: {e}");
                            1
                        }
                    };
                    let code = self.run_exit_trap(code);
                    let _ = io::stdout().flush();
                    let _ = io::stderr().flush();
                    unsafe { libc::_exit(code & 0xff) };
                }
                let mut status: libc::c_int = 0;
                loop {
                    let r = unsafe { libc::waitpid(pid, &mut status, 0) };
                    if r < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                self.last_status = wait_status_to_code(status);
                Ok(Flow::None)
            }
            Command::BraceGroup(list, redirs) => {
                let _guard = self.apply_redirs_guarded(redirs)?;
                self.exec_list(list, in_cond)
            }
            Command::If {
                branches,
                else_body,
                redirs,
            } => {
                let _guard = self.apply_redirs_guarded(redirs)?;
                for (cond, body) in branches {
                    let f = self.exec_list(cond, true)?;
                    if !matches!(f, Flow::None) {
                        return Ok(f);
                    }
                    if self.last_status == 0 {
                        return self.exec_list(body, in_cond);
                    }
                }
                if let Some(eb) = else_body {
                    self.exec_list(eb, in_cond)
                } else {
                    self.last_status = 0;
                    Ok(Flow::None)
                }
            }
            Command::For {
                var,
                words,
                body,
                redirs,
            } => {
                let _guard = self.apply_redirs_guarded(redirs)?;
                let items = match words {
                    Some(ws) => expand_words(ws, self)?,
                    None => self.positional.clone(),
                };
                self.loop_depth += 1;
                let mut res = Flow::None;
                for item in items {
                    self.set_var(var, &item)?;
                    match self.exec_list(body, in_cond)? {
                        Flow::None => {}
                        Flow::Break(n) => {
                            if n > 1 {
                                res = Flow::Break(n - 1);
                            }
                            break;
                        }
                        Flow::Continue(n) => {
                            if n > 1 {
                                res = Flow::Continue(n - 1);
                                break;
                            }
                        }
                        f @ (Flow::Return(_) | Flow::Exit(_)) => {
                            res = f;
                            break;
                        }
                    }
                }
                self.loop_depth -= 1;
                Ok(res)
            }
            Command::While {
                cond,
                body,
                until,
                redirs,
            } => {
                let _guard = self.apply_redirs_guarded(redirs)?;
                self.loop_depth += 1;
                let mut res = Flow::None;
                let mut body_status = 0;
                loop {
                    let cf = self.exec_list(cond, true)?;
                    if !matches!(cf, Flow::None) {
                        res = cf;
                        break;
                    }
                    let keep = if *until {
                        self.last_status != 0
                    } else {
                        self.last_status == 0
                    };
                    if !keep {
                        self.last_status = body_status;
                        break;
                    }
                    match self.exec_list(body, in_cond)? {
                        Flow::None => {
                            body_status = self.last_status;
                        }
                        Flow::Break(n) => {
                            if n > 1 {
                                res = Flow::Break(n - 1);
                            }
                            self.last_status = 0;
                            break;
                        }
                        Flow::Continue(n) => {
                            if n > 1 {
                                res = Flow::Continue(n - 1);
                                self.last_status = 0;
                                break;
                            }
                            body_status = 0;
                        }
                        f @ (Flow::Return(_) | Flow::Exit(_)) => {
                            res = f;
                            break;
                        }
                    }
                }
                self.loop_depth -= 1;
                Ok(res)
            }
            Command::Case { word, arms, redirs } => {
                let _guard = self.apply_redirs_guarded(redirs)?;
                let target = expand_word_nosplit(word, self)?;
                let mut falling_through = false;
                let mut executed_any = false;
                for (pats, body, fallthrough) in arms {
                    let mut matched = falling_through;
                    if !matched {
                        for p in pats {
                            let pat = expand_word_nosplit(p, self)?;
                            if glob_match(&pat, &target) {
                                matched = true;
                                break;
                            }
                        }
                    }
                    if matched {
                        executed_any = true;
                        let flow = self.exec_list(body, in_cond)?;
                        if !matches!(flow, Flow::None) {
                            return Ok(flow);
                        }
                        if *fallthrough {
                            falling_through = true;
                        } else {
                            return Ok(Flow::None);
                        }
                    }
                }
                if !executed_any {
                    self.last_status = 0;
                }
                Ok(Flow::None)
            }
            Command::FuncDef { name, body } => {
                self.funcs.insert(name.clone(), (**body).clone());
                self.last_status = 0;
                Ok(Flow::None)
            }
        }
    }

    fn exec_expanded_alias(
        &mut self,
        assigns: &[(String, String)],
        val: &str,
        rest_words: &[String],
        redirs: &[Redir],
        in_cond: bool,
    ) -> Result<Flow, String> {
        if val.trim().is_empty() {
            return self.exec_simple(assigns, rest_words, redirs, in_cond);
        }

        // Fast path: alias value lexes cleanly into simple words (e.g. `ls -F`, `grep --color=auto`)
        if let Ok(toks) = lex(val) {
            let core = toks
                .iter()
                .take_while(|t| !matches!(t, Tok::Eof))
                .collect::<Vec<_>>();
            let all_words = !core.is_empty() && core.iter().all(|t| matches!(t, Tok::Word(_)));
            let first_is_assign = matches!(core.first(), Some(Tok::Word(w)) if split_assignment(w).is_some());
            if all_words && !first_is_assign {
                let mut new_words: Vec<String> = core
                    .into_iter()
                    .filter_map(|t| match t {
                        Tok::Word(w) => Some(w.clone()),
                        _ => None,
                    })
                    .collect();

                // POSIX: if alias value ends with blank, also check next word for alias expansion
                if (val.ends_with(' ') || val.ends_with('\t')) && !rest_words.is_empty() {
                    let next = &rest_words[0];
                    if is_plain_alias_word(next) && !self.expanding_aliases.contains(next) {
                        if let Some(next_val) = self.aliases.get(next).cloned() {
                            if let Ok(ntoks) = lex(&next_val) {
                                let ncore: Vec<&Tok> = ntoks
                                    .iter()
                                    .take_while(|t| !matches!(t, Tok::Eof))
                                    .collect();
                                if !ncore.is_empty()
                                    && ncore.iter().all(|t| matches!(t, Tok::Word(_)))
                                {
                                    for t in ncore {
                                        if let Tok::Word(w) = t {
                                            new_words.push(w.clone());
                                        }
                                    }
                                    new_words.extend_from_slice(&rest_words[1..]);
                                    return self.exec_simple(assigns, &new_words, redirs, in_cond);
                                }
                            }
                        }
                    }
                }

                new_words.extend_from_slice(rest_words);
                return self.exec_simple(assigns, &new_words, redirs, in_cond);
            }
        }

        // General path: alias contains shell syntax (pipelines, lists, assignments, etc.)
        let _guard = self.apply_redirs_guarded(redirs)?;
        let mut combined = String::new();
        for (k, v) in assigns {
            combined.push_str(k);
            combined.push('=');
            combined.push_str(v);
            combined.push(' ');
        }
        combined.push_str(val);
        for w in rest_words {
            combined.push(' ');
            combined.push_str(w);
        }
        self.eval_str_with_cond(&combined, in_cond)
    }

    fn exec_simple(
        &mut self,
        assigns: &[(String, String)],
        words: &[String],
        redirs: &[Redir],
        in_cond: bool,
    ) -> Result<Flow, String> {
        // POSIX alias expansion on unquoted first word (with recursion guard)
        if let Some(first) = words.first() {
            if is_plain_alias_word(first) && !self.expanding_aliases.contains(first) {
                if let Some(val) = self.aliases.get(first).cloned() {
                    let alias_name = first.clone();
                    self.expanding_aliases.insert(alias_name.clone());
                    let res = self.exec_expanded_alias(assigns, &val, &words[1..], redirs, in_cond);
                    self.expanding_aliases.remove(&alias_name);
                    return res;
                }
            }
        }

        let expanded = expand_words(words, self)?;
        if self.opts.xtrace && (!expanded.is_empty() || !assigns.is_empty()) {
            let mut trace = Vec::new();
            for (k, v) in assigns {
                trace.push(format!("{k}={v}"));
            }
            trace.extend(expanded.iter().cloned());
            eprintln!("+ {}", trace.join(" "));
        }

        // Assignment-only statement: POSIX sets $? = 0 unless a command substitution fails
        if expanded.is_empty() {
            let _guard = self.apply_redirs_guarded(redirs)?;
            self.last_status = 0;
            for (k, v_raw) in assigns {
                let v = expand_word_nosplit(v_raw, self)?;
                self.set_var(k, &v)?;
            }
            return Ok(Flow::None);
        }

        let cmd_name = &expanded[0];
        let cmd_args = &expanded[1..];

        // Special case: `exec` applies redirs permanently if no command
        if cmd_name == "exec" && cmd_args.is_empty() {
            self.apply_redirs(redirs)?;
            self.last_status = 0;
            return Ok(Flow::None);
        }

        // Builtin check
        if is_builtin(cmd_name) {
            let _guard = self.apply_redirs_guarded(redirs)?;
            let mut saved_env = Vec::new();
            for (k, v_raw) in assigns {
                let v = expand_word_nosplit(v_raw, self)?;
                saved_env.push((k.clone(), self.get_var(k)));
                self.set_var(k, &v)?;
            }
            let flow = self.exec_builtin(cmd_name, cmd_args, in_cond)?;
            let _ = io::stdout().flush();
            let _ = io::stderr().flush();
            // Restore temporary env assignments unless POSIX special builtin
            if !matches!(
                cmd_name.as_str(),
                ":" | "."
                    | "break"
                    | "continue"
                    | "eval"
                    | "exec"
                    | "exit"
                    | "export"
                    | "readonly"
                    | "return"
                    | "set"
                    | "shift"
                    | "trap"
                    | "unset"
            ) {
                for (k, prev) in saved_env.into_iter().rev() {
                    if let Some(v) = prev {
                        let _ = self.set_var(&k, &v);
                    } else {
                        let _ = self.unset_var(&k);
                    }
                }
            }
            return Ok(flow);
        }

        // User-defined shell function
        if let Some(fbody) = self.funcs.get(cmd_name).cloned() {
            let _guard = self.apply_redirs_guarded(redirs)?;
            let saved_pos = std::mem::replace(&mut self.positional, cmd_args.to_vec());
            self.local_scopes.push(HashMap::new());
            self.local_opts_scopes.push(None);
            self.func_depth += 1;

            let flow = match self.exec_command(&fbody, in_cond)? {
                Flow::Return(code) => {
                    self.last_status = code;
                    Flow::None
                }
                other => other,
            };

            self.func_depth -= 1;
            if let Some(Some(saved_opts)) = self.local_opts_scopes.pop() {
                self.opts = saved_opts;
            }
            if let Some(locals) = self.local_scopes.pop() {
                for (k, prev) in locals {
                    if let Some(v) = prev {
                        let _ = self.set_var(&k, &v);
                    } else {
                        let _ = self.unset_var(&k);
                    }
                }
            }
            self.positional = saved_pos;
            return Ok(flow);
        }

        // External command or ROBUST built-in applet (Phase B hook)
        self.exec_external_or_applet(cmd_name, cmd_args, assigns, redirs, false)
    }

    fn exec_external_or_applet(
        &mut self,
        cmd_name: &str,
        cmd_args: &[String],
        assigns: &[(String, String)],
        redirs: &[Redir],
        force_path: bool,
    ) -> Result<Flow, String> {
        let mut temp_assigns = Vec::with_capacity(assigns.len());
        for (k, v_raw) in assigns {
            temp_assigns.push((k.clone(), expand_word_nosplit(v_raw, self)?));
        }

        let use_applet_first =
            !force_path && !cmd_name.contains('/') && self.prefer_builtin && self.applet_runner.is_some();

        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(format!("fork: {}", io::Error::last_os_error()));
        }
        if pid == 0 {
            if let Err(e) = self.apply_redirs(redirs) {
                eprintln!("rosh: {e}");
                unsafe { libc::_exit(1) };
            }
            for (k, v) in &temp_assigns {
                unsafe { env::set_var(k, v) };
            }

            // Try ROBUST applet first if preferred
            if use_applet_first {
                if let Some(runner) = self.applet_runner {
                    let os_args: Vec<OsString> = cmd_args.iter().map(OsString::from).collect();
                    if let Some(code) = runner(cmd_name, &os_args) {
                        let _ = io::stdout().flush();
                        let _ = io::stderr().flush();
                        let exit_i32 = if code == ExitCode::SUCCESS { 0 } else { 1 };
                        unsafe { libc::_exit(exit_i32) };
                    }
                }
            }

            // Resolve external binary via PATH
            if let Some(path) = self.find_in_path(cmd_name) {
                let c_prog = CString::new(path.as_os_str().as_bytes()).unwrap();
                let mut c_args = Vec::with_capacity(cmd_args.len() + 1);
                c_args.push(CString::new(cmd_name).unwrap());
                for a in cmd_args {
                    c_args.push(CString::new(a.as_str()).unwrap_or_else(|_| CString::new("").unwrap()));
                }
                let mut ptrs: Vec<*const libc::c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
                ptrs.push(std::ptr::null());
                unsafe {
                    libc::execv(c_prog.as_ptr(), ptrs.as_ptr());
                }
                eprintln!("rosh: {cmd_name}: {}", io::Error::last_os_error());
                unsafe { libc::_exit(126) };
            }

            // Fallback to ROBUST applet if not found in PATH
            if !force_path && !cmd_name.contains('/') {
                if let Some(runner) = self.applet_runner {
                    let os_args: Vec<OsString> = cmd_args.iter().map(OsString::from).collect();
                    if let Some(code) = runner(cmd_name, &os_args) {
                        let _ = io::stdout().flush();
                        let _ = io::stderr().flush();
                        let exit_i32 = if code == ExitCode::SUCCESS { 0 } else { 1 };
                        unsafe { libc::_exit(exit_i32) };
                    }
                }
            }

            eprintln!("rosh: {cmd_name}: not found");
            unsafe { libc::_exit(127) };
        }

        let mut status: libc::c_int = 0;
        unsafe { libc::waitpid(pid, &mut status, 0) };
        self.last_status = wait_status_to_code(status);
        Ok(Flow::None)
    }

    pub fn find_in_path(&self, name: &str) -> Option<PathBuf> {
        if name.contains('/') {
            let p = PathBuf::from(name);
            return if is_executable(&p) { Some(p) } else { None };
        }
        let path_var = self
            .get_var("PATH")
            .unwrap_or_else(|| "/bin:/usr/bin:/usr/local/bin".to_string());
        for dir in path_var.split(':') {
            let candidate = if dir.is_empty() {
                PathBuf::from(name)
            } else {
                Path::new(dir).join(name)
            };
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
        None
    }

    fn apply_redirs_guarded(&mut self, redirs: &[Redir]) -> Result<RedirGuard, String> {
        let mut saved: Vec<(RawFd, Option<RawFd>)> = Vec::new();
        for r in redirs {
            let target_fd = r.fd.unwrap_or(match r.kind {
                RedirKind::In(_)
                | RedirKind::InOut(_)
                | RedirKind::DupIn(_)
                | RedirKind::Heredoc(_, _)
                | RedirKind::HereString(_) => libc::STDIN_FILENO,
                _ => libc::STDOUT_FILENO,
            });
            if !saved.iter().any(|&(fd, _)| fd == target_fd) {
                let dup = unsafe { libc::dup(target_fd) };
                if dup >= 0 {
                    unsafe { libc::fcntl(dup, libc::F_SETFD, libc::FD_CLOEXEC) };
                    saved.push((target_fd, Some(dup)));
                } else {
                    saved.push((target_fd, None));
                }
            }
        }
        if let Err(e) = self.apply_redirs(redirs) {
            drop(RedirGuard { saved });
            return Err(e);
        }
        Ok(RedirGuard { saved })
    }

    fn apply_redirs(&mut self, redirs: &[Redir]) -> Result<(), String> {
        for r in redirs {
            let target_fd = r.fd.unwrap_or(match r.kind {
                RedirKind::In(_)
                | RedirKind::InOut(_)
                | RedirKind::DupIn(_)
                | RedirKind::Heredoc(_, _)
                | RedirKind::HereString(_) => libc::STDIN_FILENO,
                _ => libc::STDOUT_FILENO,
            });

            match &r.kind {
                RedirKind::In(w) => {
                    let path = expand_word_nosplit(w, self)?;
                    let f = File::open(&path).map_err(|e| format!("cannot open {path}: {e}"))?;
                    dup_and_close(f.into_raw_fd(), target_fd)?;
                }
                RedirKind::Out(w) => {
                    let path = expand_word_nosplit(w, self)?;
                    if self.opts.noclobber && Path::new(&path).exists() {
                        return Err(format!("cannot create {path}: File exists (noclobber)"));
                    }
                    let f =
                        File::create(&path).map_err(|e| format!("cannot create {path}: {e}"))?;
                    dup_and_close(f.into_raw_fd(), target_fd)?;
                }
                RedirKind::Clobber(w) => {
                    let path = expand_word_nosplit(w, self)?;
                    let f =
                        File::create(&path).map_err(|e| format!("cannot create {path}: {e}"))?;
                    dup_and_close(f.into_raw_fd(), target_fd)?;
                }
                RedirKind::Append(w) => {
                    let path = expand_word_nosplit(w, self)?;
                    let f = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&path)
                        .map_err(|e| format!("cannot open {path}: {e}"))?;
                    dup_and_close(f.into_raw_fd(), target_fd)?;
                }
                RedirKind::InOut(w) => {
                    let path = expand_word_nosplit(w, self)?;
                    let f = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .open(&path)
                        .map_err(|e| format!("cannot open {path}: {e}"))?;
                    dup_and_close(f.into_raw_fd(), target_fd)?;
                }
                RedirKind::DupIn(w) | RedirKind::DupOut(w) => {
                    let dest = expand_word_nosplit(w, self)?;
                    if dest == "-" {
                        unsafe { libc::close(target_fd) };
                    } else if let Ok(src_fd) = dest.parse::<i32>() {
                        if unsafe { libc::dup2(src_fd, target_fd) } < 0 {
                            return Err(format!("bad file descriptor: {src_fd}"));
                        }
                    } else {
                        return Err(format!("illegal fd number: {dest}"));
                    }
                }
                RedirKind::Heredoc(body, expand) => {
                    let text = if *expand {
                        expand_heredoc(body, self)?
                    } else {
                        body.clone()
                    };
                    feed_string_to_fd(&text, target_fd)?;
                }
                RedirKind::HereString(w) => {
                    let mut text = expand_word_nosplit(w, self)?;
                    text.push('\n');
                    feed_string_to_fd(&text, target_fd)?;
                }
            }
        }
        Ok(())
    }

    fn exec_builtin(&mut self, name: &str, args: &[String], in_cond: bool) -> Result<Flow, String> {
        match name {
            ":" | "true" | "bind" => {
                self.last_status = 0;
                Ok(Flow::None)
            }
            "false" => {
                self.last_status = 1;
                Ok(Flow::None)
            }
            "echo" => {
                let mut no_nl = false;
                let mut start = 0;
                if args.first().map(String::as_str) == Some("-n") {
                    no_nl = true;
                    start = 1;
                }
                let joined = args[start..].join(" ");
                let mut out = io::stdout();
                if no_nl {
                    let _ = write!(out, "{joined}");
                } else {
                    let _ = writeln!(out, "{joined}");
                }
                let _ = out.flush();
                self.last_status = 0;
                Ok(Flow::None)
            }
            "pwd" => {
                let physical = args.first().map(String::as_str) == Some("-P");
                if !physical {
                    if let Some(pwd) = self.get_var("PWD") {
                        let _ = writeln!(io::stdout(), "{pwd}");
                        self.last_status = 0;
                        return Ok(Flow::None);
                    }
                }
                match env::current_dir() {
                    Ok(p) => {
                        let _ = writeln!(io::stdout(), "{}", p.display());
                        self.last_status = 0;
                    }
                    Err(e) => {
                        eprintln!("pwd: {e}");
                        self.last_status = 1;
                    }
                }
                Ok(Flow::None)
            }
            "cd" => {
                let mut i = 0;
                let mut physical = false;
                while i < args.len() {
                    match args[i].as_str() {
                        "-L" => {
                            physical = false;
                            i += 1;
                        }
                        "-P" => {
                            physical = true;
                            i += 1;
                        }
                        "--" => {
                            i += 1;
                            break;
                        }
                        s if s.starts_with('-') && s.len() > 1 => {
                            let mut ok = true;
                            for ch in s[1..].chars() {
                                match ch {
                                    'L' => physical = false,
                                    'P' => physical = true,
                                    _ => {
                                        eprintln!("cd: illegal option -- {ch}");
                                        self.last_status = 2;
                                        ok = false;
                                        break;
                                    }
                                }
                            }
                            if !ok {
                                return Ok(Flow::None);
                            }
                            i += 1;
                        }
                        _ => break,
                    }
                }
                let mut print_dir = false;
                let target = if i >= args.len() {
                    match self.get_var("HOME") {
                        Some(h) => h,
                        None => {
                            eprintln!("cd: HOME not set");
                            self.last_status = 1;
                            return Ok(Flow::None);
                        }
                    }
                } else if args[i] == "-" {
                    print_dir = true;
                    match self.get_var("OLDPWD") {
                        Some(old) => old,
                        None => {
                            eprintln!("cd: OLDPWD not set");
                            self.last_status = 1;
                            return Ok(Flow::None);
                        }
                    }
                } else {
                    args[i].clone()
                };

                let old_pwd = self
                    .get_var("PWD")
                    .or_else(|| env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()))
                    .unwrap_or_default();

                let logical_target = if !physical {
                    let base = if Path::new(&target).is_absolute() {
                        PathBuf::from(&target)
                    } else {
                        PathBuf::from(&old_pwd).join(&target)
                    };
                    Some(normalize_logical_path(&base))
                } else {
                    None
                };

                let chdir_path: &Path = if let Some(ref lp) = logical_target {
                    lp.as_path()
                } else {
                    Path::new(&target)
                };

                match env::set_current_dir(chdir_path) {
                    Ok(()) => {
                        let new_pwd = if physical {
                            env::current_dir()
                                .map(|p| p.to_string_lossy().into_owned())
                                .unwrap_or_else(|_| target.clone())
                        } else {
                            logical_target
                                .unwrap()
                                .to_string_lossy()
                                .into_owned()
                        };
                        let _ = self.set_var("OLDPWD", &old_pwd);
                        let _ = self.set_var("PWD", &new_pwd);
                        if print_dir {
                            let _ = writeln!(io::stdout(), "{new_pwd}");
                        }
                        self.last_status = 0;
                    }
                    Err(e) => {
                        eprintln!("cd: {target}: {e}");
                        self.last_status = 1;
                    }
                }
                Ok(Flow::None)
            }
            "export" => {
                if args.is_empty() || args == ["-p"] {
                    let mut keys: Vec<&String> = self.exported.iter().collect();
                    keys.sort();
                    for k in keys {
                        if let Some(v) = self.vars.get(k) {
                            let _ = writeln!(io::stdout(), "export {k}='{v}'");
                        }
                    }
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                for a in args {
                    if let Some((k, v)) = split_assignment(a) {
                        self.exported.insert(k.clone());
                        self.set_var(&k, &v)?;
                    } else if is_valid_name(a) {
                        self.exported.insert(a.clone());
                        if let Some(v) = self.vars.get(a).cloned() {
                            unsafe { env::set_var(a, &v) };
                        }
                    }
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "readonly" => {
                for a in args {
                    if let Some((k, v)) = split_assignment(a) {
                        self.set_var(&k, &v)?;
                        self.readonly.insert(k);
                    } else if is_valid_name(a) {
                        self.readonly.insert(a.clone());
                    }
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "local" => {
                for a in args {
                    if a == "-" {
                        if let Some(slot) = self.local_opts_scopes.last_mut() {
                            if slot.is_none() {
                                *slot = Some(self.opts.clone());
                            }
                        }
                        continue;
                    }
                    let (k, opt_v) = match split_assignment(a) {
                        Some((k, v)) => (k, Some(v)),
                        None => (a.clone(), None),
                    };
                    if let Some(scope) = self.local_scopes.last_mut() {
                        if !scope.contains_key(&k) {
                            scope.insert(k.clone(), self.vars.get(&k).cloned());
                        }
                    }
                    if let Some(v) = opt_v {
                        self.set_var(&k, &v)?;
                    }
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "unset" => {
                let mut unset_func = false;
                let mut start = 0;
                if args.first().map(String::as_str) == Some("-f") {
                    unset_func = true;
                    start = 1;
                } else if args.first().map(String::as_str) == Some("-v") {
                    start = 1;
                }
                for a in &args[start..] {
                    if unset_func {
                        self.funcs.remove(a);
                    } else {
                        self.unset_var(a)?;
                    }
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "shift" => {
                let n = args
                    .first()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1);
                if n > self.positional.len() {
                    eprintln!("shift: can't shift that many");
                    self.last_status = 1;
                } else {
                    self.positional.drain(..n);
                    self.last_status = 0;
                }
                Ok(Flow::None)
            }
            "setvar" => {
                let Some(var) = args.first() else {
                    eprintln!("setvar: variable name required");
                    self.last_status = 2;
                    return Ok(Flow::None);
                };
                if !is_valid_name(var) {
                    eprintln!("setvar: {var}: bad variable name");
                    self.last_status = 2;
                    return Ok(Flow::None);
                }
                let val = args.get(1).map(String::as_str).unwrap_or("");
                self.set_var(var, val)?;
                self.last_status = 0;
                Ok(Flow::None)
            }
            "getopts" => {
                if args.len() < 2 {
                    eprintln!("usage: getopts optstring var [arg ...]");
                    self.last_status = 2;
                    return Ok(Flow::None);
                }
                let optstring = &args[0];
                let var_name = &args[1];
                let opt_args: Vec<String> = if args.len() > 2 {
                    args[2..].to_vec()
                } else {
                    self.positional.clone()
                };
                let silent = optstring.starts_with(':');
                let spec = if silent { &optstring[1..] } else { optstring.as_str() };
                let optind: usize = self
                    .get_var("OPTIND")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1);
                let idx = optind - 1;
                if idx >= opt_args.len() {
                    self.set_var(var_name, "?")?;
                    let _ = self.unset_var("OPTARG");
                    self.last_status = 1;
                    return Ok(Flow::None);
                }
                let cur = &opt_args[idx];
                if !cur.starts_with('-') || cur == "-" {
                    self.set_var(var_name, "?")?;
                    let _ = self.unset_var("OPTARG");
                    self.last_status = 1;
                    return Ok(Flow::None);
                }
                if cur == "--" {
                    self.set_var("OPTIND", &(optind + 1).to_string())?;
                    self.getopts_char_pos = 0;
                    self.set_var(var_name, "?")?;
                    let _ = self.unset_var("OPTARG");
                    self.last_status = 1;
                    return Ok(Flow::None);
                }
                let chars: Vec<char> = cur[1..].chars().collect();
                let cpos = self.getopts_char_pos;
                if cpos >= chars.len() {
                    self.getopts_char_pos = 0;
                    self.set_var("OPTIND", &(optind + 1).to_string())?;
                    self.set_var(var_name, "?")?;
                    self.last_status = 1;
                    return Ok(Flow::None);
                }
                let ch = chars[cpos];
                let spec_chars: Vec<char> = spec.chars().collect();
                if let Some(pos) = spec_chars.iter().position(|&c| c == ch) {
                    let takes_arg = spec_chars.get(pos + 1) == Some(&':');
                    if takes_arg {
                        if cpos + 1 < chars.len() {
                            let val: String = chars[cpos + 1..].iter().collect();
                            self.set_var("OPTARG", &val)?;
                            self.set_var("OPTIND", &(optind + 1).to_string())?;
                            self.getopts_char_pos = 0;
                        } else if idx + 1 < opt_args.len() {
                            self.set_var("OPTARG", &opt_args[idx + 1])?;
                            self.set_var("OPTIND", &(optind + 2).to_string())?;
                            self.getopts_char_pos = 0;
                        } else {
                            self.set_var("OPTIND", &(optind + 1).to_string())?;
                            self.getopts_char_pos = 0;
                            if silent {
                                self.set_var(var_name, ":")?;
                                self.set_var("OPTARG", &ch.to_string())?;
                            } else {
                                eprintln!("{}: option requires an argument -- {ch}", self.arg0);
                                self.set_var(var_name, "?")?;
                                let _ = self.unset_var("OPTARG");
                            }
                            self.last_status = 0;
                            return Ok(Flow::None);
                        }
                    } else {
                        let _ = self.unset_var("OPTARG");
                        if cpos + 1 < chars.len() {
                            self.getopts_char_pos = cpos + 1;
                        } else {
                            self.getopts_char_pos = 0;
                            self.set_var("OPTIND", &(optind + 1).to_string())?;
                        }
                    }
                    self.set_var(var_name, &ch.to_string())?;
                    self.last_status = 0;
                } else {
                    if cpos + 1 < chars.len() {
                        self.getopts_char_pos = cpos + 1;
                    } else {
                        self.getopts_char_pos = 0;
                        self.set_var("OPTIND", &(optind + 1).to_string())?;
                    }
                    if silent {
                        self.set_var(var_name, "?")?;
                        self.set_var("OPTARG", &ch.to_string())?;
                    } else {
                        eprintln!("{}: illegal option -- {ch}", self.arg0);
                        self.set_var(var_name, "?")?;
                        let _ = self.unset_var("OPTARG");
                    }
                    self.last_status = 0;
                }
                Ok(Flow::None)
            }
            "set" => {
                if args.is_empty() {
                    let mut keys: Vec<&String> = self.vars.keys().collect();
                    keys.sort();
                    for k in keys {
                        let _ = writeln!(io::stdout(), "{k}='{}'", self.vars[k]);
                    }
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                let mut i = 0;
                while i < args.len() {
                    let a = &args[i];
                    if a == "--" {
                        self.positional = args[i + 1..].to_vec();
                        break;
                    }
                    if (a.starts_with('-') || a.starts_with('+')) && a.len() > 1 {
                        let enable = a.starts_with('-');
                        let chars: Vec<char> = a[1..].chars().collect();
                        let mut k = 0;
                        while k < chars.len() {
                            match chars[k] {
                                'e' => self.opts.errexit = enable,
                                'u' => self.opts.nounset = enable,
                                'x' => self.opts.xtrace = enable,
                                'f' => self.opts.noglob = enable,
                                'n' => self.opts.noexec = enable,
                                'v' => self.opts.verbose = enable,
                                'a' => self.opts.allexport = enable,
                                'C' => self.opts.noclobber = enable,
                                'o' => {
                                    let opt_name = if k + 1 < chars.len() {
                                        chars[k + 1..].iter().collect::<String>()
                                    } else if i + 1 < args.len() {
                                        i += 1;
                                        args[i].clone()
                                    } else {
                                        let mut out = io::stdout();
                                        let list = [
                                            ("errexit", self.opts.errexit),
                                            ("noglob", self.opts.noglob),
                                            ("nounset", self.opts.nounset),
                                            ("xtrace", self.opts.xtrace),
                                            ("noexec", self.opts.noexec),
                                            ("verbose", self.opts.verbose),
                                            ("allexport", self.opts.allexport),
                                            ("noclobber", self.opts.noclobber),
                                        ];
                                        for (name, on) in list {
                                            if enable {
                                                let _ = writeln!(out, "{name:<16}{}", if on { "on" } else { "off" });
                                            } else {
                                                let _ = writeln!(out, "set {}o {name}", if on { "-" } else { "+" });
                                            }
                                        }
                                        self.last_status = 0;
                                        return Ok(Flow::None);
                                    };
                                    match opt_name.as_str() {
                                        "errexit" => self.opts.errexit = enable,
                                        "nounset" => self.opts.nounset = enable,
                                        "xtrace" => self.opts.xtrace = enable,
                                        "noglob" => self.opts.noglob = enable,
                                        "noexec" => self.opts.noexec = enable,
                                        "verbose" => self.opts.verbose = enable,
                                        "allexport" => self.opts.allexport = enable,
                                        "noclobber" => self.opts.noclobber = enable,
                                        "pipefail" => self.opts.pipefail = enable,
                                        "monitor" | "vi" | "emacs" | "ignoreeof" | "nolog"
                                        | "physical" | "verify" => {}
                                        _ => {
                                            eprintln!("set: illegal option -o {opt_name}");
                                            self.last_status = 2;
                                            return Ok(Flow::None);
                                        }
                                    }
                                    break;
                                }
                                ch => {
                                    eprintln!("set: illegal option -- {ch}");
                                    self.last_status = 2;
                                    return Ok(Flow::None);
                                }
                            }
                            k += 1;
                        }
                        i += 1;
                        continue;
                    }
                    self.positional = args[i..].to_vec();
                    break;
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "exit" => {
                let code = args
                    .first()
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(self.last_status);
                Ok(Flow::Exit(code))
            }
            "return" => {
                let code = args
                    .first()
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(self.last_status);
                Ok(Flow::Return(code))
            }
            "break" => {
                if self.loop_depth == 0 {
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                let n = args
                    .first()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1);
                Ok(Flow::Break(n))
            }
            "continue" => {
                if self.loop_depth == 0 {
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                let n = args
                    .first()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1);
                Ok(Flow::Continue(n))
            }
            "eval" => {
                let src = args.join(" ");
                if src.trim().is_empty() {
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                self.eval_str_with_cond(&src, in_cond)
            }
            "." => {
                let Some(file) = args.first() else {
                    eprintln!(".: filename argument required");
                    self.last_status = 2;
                    return Ok(Flow::None);
                };
                let path = if file.contains('/') {
                    PathBuf::from(file)
                } else {
                    self.find_in_path(file).unwrap_or_else(|| PathBuf::from(file))
                };
                let src = fs::read_to_string(&path)
                    .map_err(|e| format!(".: {}: {e}", path.display()))?;
                let flow = self.eval_str(&src)?;
                match flow {
                    Flow::Return(c) => {
                        self.last_status = c;
                        Ok(Flow::None)
                    }
                    other => Ok(other),
                }
            }
            "read" => {
                let mut raw_mode = false;
                let mut i = 0;
                while i < args.len() {
                    match args[i].as_str() {
                        "-r" => {
                            raw_mode = true;
                            i += 1;
                        }
                        "-p" => {
                            if i + 1 < args.len() {
                                eprint!("{}", args[i + 1]);
                                let _ = io::stderr().flush();
                                i += 2;
                            } else {
                                i += 1;
                            }
                        }
                        "--" => {
                            i += 1;
                            break;
                        }
                        _ => break,
                    }
                }
                let var_names: Vec<&str> = if i < args.len() {
                    args[i..].iter().map(String::as_str).collect()
                } else {
                    vec!["REPLY"]
                };

                let mut raw_bytes: Vec<u8> = Vec::new();
                let mut chars: Vec<(char, bool)> = Vec::new();
                let mut eof = false;
                let mut escaping = false;
                loop {
                    let mut b = [0u8; 1];
                    let n = unsafe {
                        libc::read(libc::STDIN_FILENO, b.as_mut_ptr() as *mut libc::c_void, 1)
                    };
                    if n <= 0 {
                        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        if raw_bytes.is_empty() && chars.is_empty() {
                            eof = true;
                        }
                        break;
                    }
                    let byte = b[0];
                    if byte == b'\n' {
                        if !raw_mode && escaping {
                            escaping = false;
                            continue;
                        }
                        break;
                    }
                    if !raw_mode && escaping {
                        raw_bytes.push(byte);
                        let s = String::from_utf8_lossy(&raw_bytes);
                        for c in s.chars() {
                            chars.push((c, true));
                        }
                        raw_bytes.clear();
                        escaping = false;
                        continue;
                    }
                    if !raw_mode && byte == b'\\' {
                        if !raw_bytes.is_empty() {
                            let s = String::from_utf8_lossy(&raw_bytes);
                            for c in s.chars() {
                                chars.push((c, false));
                            }
                            raw_bytes.clear();
                        }
                        escaping = true;
                        continue;
                    }
                    raw_bytes.push(byte);
                    if let Ok(s) = std::str::from_utf8(&raw_bytes) {
                        for c in s.chars() {
                            chars.push((c, false));
                        }
                        raw_bytes.clear();
                    }
                }
                if !raw_bytes.is_empty() {
                    let s = String::from_utf8_lossy(&raw_bytes);
                    for c in s.chars() {
                        chars.push((c, false));
                    }
                }

                let ifs = self.get_var("IFS").unwrap_or_else(|| " \t\n".to_string());
                let fields = split_read_fields(&chars, &ifs, var_names.len());
                for (vn, val) in var_names.iter().zip(fields.into_iter()) {
                    self.set_var(vn, &val)?;
                }
                self.last_status = if eof { 1 } else { 0 };
                Ok(Flow::None)
            }
            "jobs" => {
                self.reap_jobs();
                let mut out = io::stdout();
                for j in &self.jobs {
                    let st = if j.stopped { "Stopped" } else { "Running" };
                    let _ = writeln!(out, "[{}] {:<8} {} ({})", j.id, st, j.cmd, j.pid);
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "fg" => {
                let target_idx = self.resolve_job_arg(args.first().map(String::as_str));
                let Some(idx) = target_idx else {
                    eprintln!("fg: no current job");
                    self.last_status = 1;
                    return Ok(Flow::None);
                };
                let job = self.jobs.remove(idx);
                unsafe { libc::kill(job.pid, libc::SIGCONT) };
                let mut status: libc::c_int = 0;
                unsafe { libc::waitpid(job.pid, &mut status, 0) };
                self.bg_pids.retain(|&p| p != job.pid);
                self.last_status = wait_status_to_code(status);
                Ok(Flow::None)
            }
            "bg" => {
                let target_idx = self.resolve_job_arg(args.first().map(String::as_str));
                let Some(idx) = target_idx else {
                    eprintln!("bg: no current job");
                    self.last_status = 1;
                    return Ok(Flow::None);
                };
                let pid = self.jobs[idx].pid;
                self.jobs[idx].stopped = false;
                unsafe { libc::kill(pid, libc::SIGCONT) };
                self.last_status = 0;
                Ok(Flow::None)
            }
            "wait" => {
                if args.is_empty() {
                    let pids = std::mem::take(&mut self.bg_pids);
                    for pid in pids {
                        let mut status: libc::c_int = 0;
                        unsafe { libc::waitpid(pid, &mut status, 0) };
                    }
                    self.last_status = 0;
                } else {
                    let mut code = 0;
                    for a in args {
                        let target_pid = if a.starts_with('%') {
                            self.resolve_job_arg(Some(a)).map(|idx| {
                                let pid = self.jobs[idx].pid;
                                self.jobs.remove(idx);
                                pid
                            })
                        } else {
                            a.parse::<i32>().ok()
                        };
                        if let Some(pid) = target_pid {
                            let mut status: libc::c_int = 0;
                            let r = unsafe { libc::waitpid(pid, &mut status, 0) };
                            code = if r > 0 { wait_status_to_code(status) } else { 127 };
                            self.bg_pids.retain(|&p| p != pid);
                        } else {
                            code = 127;
                        }
                    }
                    self.last_status = code;
                }
                Ok(Flow::None)
            }
            "test" | "[" => {
                let mut slice = args;
                if name == "[" {
                    if slice.last().map(String::as_str) != Some("]") {
                        eprintln!("[: missing ]");
                        self.last_status = 2;
                        return Ok(Flow::None);
                    }
                    slice = &slice[..slice.len() - 1];
                }
                self.last_status = eval_test_builtin(slice);
                Ok(Flow::None)
            }
            "umask" => {
                if args.is_empty() {
                    let cur = unsafe {
                        let m = libc::umask(0);
                        libc::umask(m);
                        m
                    };
                    let _ = writeln!(io::stdout(), "{:04o}", cur);
                    self.last_status = 0;
                } else if let Ok(v) = u32::from_str_radix(&args[0], 8) {
                    unsafe { libc::umask(v as libc::mode_t) };
                    self.last_status = 0;
                } else {
                    eprintln!("umask: illegal mode: {}", args[0]);
                    self.last_status = 1;
                }
                Ok(Flow::None)
            }
            "alias" => {
                if args.is_empty() {
                    let mut keys: Vec<&String> = self.aliases.keys().collect();
                    keys.sort();
                    for k in keys {
                        let _ = writeln!(io::stdout(), "{k}='{}'", self.aliases[k]);
                    }
                } else {
                    for a in args {
                        if let Some((k, v)) = split_assignment(a) {
                            self.aliases.insert(k, v);
                        } else if let Some(v) = self.aliases.get(a) {
                            let _ = writeln!(io::stdout(), "{a}='{v}'");
                        } else {
                            eprintln!("alias: {a}: not found");
                            self.last_status = 1;
                            return Ok(Flow::None);
                        }
                    }
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "unalias" => {
                if args.first().map(String::as_str) == Some("-a") {
                    self.aliases.clear();
                } else {
                    for a in args {
                        self.aliases.remove(a);
                    }
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "trap" => {
                let mut idx = 0;
                if args.get(idx).map(String::as_str) == Some("--") {
                    idx += 1;
                }
                if idx >= args.len() || (args[idx] == "-p" && idx + 1 == args.len()) {
                    let mut keys: Vec<&String> = self.traps.keys().collect();
                    keys.sort();
                    for sig in keys {
                        if let Some(act) = self.traps.get(sig) {
                            let escaped = act.replace('\'', "'\\''");
                            let _ = writeln!(io::stdout(), "trap -- '{escaped}' {sig}");
                        }
                    }
                    self.last_status = 0;
                    return Ok(Flow::None);
                }

                let rest = &args[idx..];
                let first_is_reset = rest.len() == 1
                    || rest[0].bytes().all(|b| b.is_ascii_digit());
                let (act_opt, sigs): (Option<&str>, &[String]) = if first_is_reset {
                    (None, rest)
                } else if rest[0] == "-" {
                    (None, &rest[1..])
                } else {
                    (Some(rest[0].as_str()), &rest[1..])
                };

                let mut rc = 0;
                for sig_spec in sigs {
                    let Some((sig_num, canon)) = parse_trap_signal(sig_spec) else {
                        eprintln!("trap: {sig_spec}: bad trap");
                        rc = 1;
                        continue;
                    };
                    match act_opt {
                        None => {
                            self.traps.remove(canon);
                            install_trap_signal(sig_num, None);
                        }
                        Some(act) => {
                            self.traps.insert(canon.to_string(), act.to_string());
                            install_trap_signal(sig_num, Some(act));
                        }
                    }
                }
                self.last_status = rc;
                Ok(Flow::None)
            }
            "type" => {
                let mut rc = 0;
                for a in args {
                    if let Some(val) = self.aliases.get(a) {
                        let _ = writeln!(io::stdout(), "{a} is an alias for {val}");
                    } else if is_builtin(a) {
                        let _ = writeln!(io::stdout(), "{a} is a shell builtin");
                    } else if self.funcs.contains_key(a) {
                        let _ = writeln!(io::stdout(), "{a} is a shell function");
                    } else if self.prefer_builtin && self.has_applet(a) {
                        let _ = writeln!(io::stdout(), "{a} is a ROBUST built-in applet");
                    } else if let Some(p) = self.find_in_path(a) {
                        let _ = writeln!(io::stdout(), "{a} is {}", p.display());
                    } else if self.has_applet(a) {
                        let _ = writeln!(io::stdout(), "{a} is a ROBUST built-in applet");
                    } else {
                        eprintln!("{a}: not found");
                        rc = 1;
                    }
                }
                self.last_status = rc;
                Ok(Flow::None)
            }
            "builtin" => {
                if args.is_empty() {
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                let target = &args[0];
                if is_builtin(target) {
                    return self.exec_builtin(target, &args[1..], in_cond);
                }
                if self.has_applet(target) {
                    let prev_pref = self.prefer_builtin;
                    self.prefer_builtin = true;
                    let res = self.exec_external_or_applet(target, &args[1..], &[], &[], false);
                    self.prefer_builtin = prev_pref;
                    return res;
                }
                eprintln!("builtin: {target}: not a shell builtin or ROBUST applet");
                self.last_status = 1;
                Ok(Flow::None)
            }
            "fc" => {
                // Minimal POSIX `fc -l` support (used by FreeBSD `.shrc`: alias history='fc -l')
                let mut list_mode = false;
                let mut suppress_num = false;
                let mut reverse = false;
                for a in args {
                    if let Some(flags) = a.strip_prefix('-') {
                        for ch in flags.chars() {
                            match ch {
                                'l' => list_mode = true,
                                'n' => suppress_num = true,
                                'r' => reverse = true,
                                _ => {}
                            }
                        }
                    }
                }
                if list_mode || args.is_empty() {
                    let mut out = io::stdout();
                    let entries: Vec<(usize, &String)> =
                        self.history.iter().enumerate().collect();
                    if reverse {
                        for (idx, h) in entries.into_iter().rev() {
                            if suppress_num {
                                let _ = writeln!(out, "\t{h}");
                            } else {
                                let _ = writeln!(out, "{:>5}\t{h}", idx + 1);
                            }
                        }
                    } else {
                        for (idx, h) in entries {
                            if suppress_num {
                                let _ = writeln!(out, "\t{h}");
                            } else {
                                let _ = writeln!(out, "{:>5}\t{h}", idx + 1);
                            }
                        }
                    }
                    self.last_status = 0;
                } else {
                    eprintln!("fc: only -l (list) is supported");
                    self.last_status = 1;
                }
                Ok(Flow::None)
            }
            "history" => {
                if args.first().map(String::as_str) == Some("-c") {
                    self.history.clear();
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                let mut out = io::stdout();
                for (idx, h) in self.history.iter().enumerate() {
                    let _ = writeln!(out, "{:>5}  {h}", idx + 1);
                }
                self.last_status = 0;
                Ok(Flow::None)
            }
            "command" => {
                let mut i = 0;
                let mut force_path = false;
                let mut describe_v = false;
                let mut describe_cap_v = false;
                while i < args.len() {
                    match args[i].as_str() {
                        "-p" => force_path = true,
                        "-v" => {
                            describe_v = true;
                            describe_cap_v = false;
                        }
                        "-V" => {
                            describe_cap_v = true;
                            describe_v = false;
                        }
                        "--" => {
                            i += 1;
                            break;
                        }
                        s if s.starts_with('-') && s.len() > 1 => {
                            let mut bad = false;
                            for ch in s[1..].chars() {
                                match ch {
                                    'p' => force_path = true,
                                    'v' => {
                                        describe_v = true;
                                        describe_cap_v = false;
                                    }
                                    'V' => {
                                        describe_cap_v = true;
                                        describe_v = false;
                                    }
                                    _ => {
                                        eprintln!("command: illegal option -- {ch}");
                                        self.last_status = 2;
                                        bad = true;
                                        break;
                                    }
                                }
                            }
                            if bad {
                                return Ok(Flow::None);
                            }
                        }
                        _ => break,
                    }
                    i += 1;
                }
                if i >= args.len() {
                    self.last_status = 0;
                    return Ok(Flow::None);
                }
                if describe_v || describe_cap_v {
                    let mut rc = 0;
                    let saved_path = if force_path {
                        let prev = self.get_var("PATH");
                        let _ = self.set_var("PATH", "/bin:/usr/bin");
                        Some(prev)
                    } else {
                        None
                    };
                    for target in &args[i..] {
                        if let Some(val) = self.aliases.get(target) {
                            if describe_cap_v {
                                let _ = writeln!(io::stdout(), "{target} is an alias for {val}");
                            } else {
                                let escaped = val.replace('\'', "'\\''");
                                let _ = writeln!(io::stdout(), "alias {target}='{escaped}'");
                            }
                        } else if is_shell_keyword(target) {
                            if describe_cap_v {
                                let _ = writeln!(io::stdout(), "{target} is a shell keyword");
                            } else {
                                let _ = writeln!(io::stdout(), "{target}");
                            }
                        } else if is_special_builtin(target) {
                            if describe_cap_v {
                                let _ =
                                    writeln!(io::stdout(), "{target} is a special shell builtin");
                            } else {
                                let _ = writeln!(io::stdout(), "{target}");
                            }
                        } else if self.funcs.contains_key(target) {
                            if describe_cap_v {
                                let _ = writeln!(io::stdout(), "{target} is a shell function");
                            } else {
                                let _ = writeln!(io::stdout(), "{target}");
                            }
                        } else if is_builtin(target) {
                            if describe_cap_v {
                                let _ = writeln!(io::stdout(), "{target} is a shell builtin");
                            } else {
                                let _ = writeln!(io::stdout(), "{target}");
                            }
                        } else if !force_path && self.prefer_builtin && self.has_applet(target) {
                            if describe_cap_v {
                                let _ =
                                    writeln!(io::stdout(), "{target} is a ROBUST built-in applet");
                            } else {
                                let _ = writeln!(io::stdout(), "{target}");
                            }
                        } else if let Some(p) = self.find_in_path(target) {
                            if describe_cap_v {
                                let _ = writeln!(io::stdout(), "{target} is {}", p.display());
                            } else {
                                let _ = writeln!(io::stdout(), "{}", p.display());
                            }
                        } else if !force_path && self.has_applet(target) {
                            if describe_cap_v {
                                let _ =
                                    writeln!(io::stdout(), "{target} is a ROBUST built-in applet");
                            } else {
                                let _ = writeln!(io::stdout(), "{target}");
                            }
                        } else {
                            if describe_cap_v {
                                let _ = writeln!(io::stdout(), "{target}: not found");
                            }
                            rc = 127;
                        }
                    }
                    if let Some(prev) = saved_path {
                        match prev {
                            Some(v) => {
                                let _ = self.set_var("PATH", &v);
                            }
                            None => {
                                let _ = self.unset_var("PATH");
                            }
                        }
                    }
                    self.last_status = rc;
                    return Ok(Flow::None);
                }
                let target = &args[i];
                if !force_path && is_builtin(target) {
                    return self.exec_builtin(target, &args[i + 1..], in_cond);
                }
                self.exec_external_or_applet(target, &args[i + 1..], &[], &[], force_path)
            }
            "exec" => {
                let target = &args[0];
                if let Some(p) = self.find_in_path(target) {
                    let c_prog = CString::new(p.as_os_str().as_bytes()).unwrap();
                    let mut c_args: Vec<CString> = args
                        .iter()
                        .map(|a| CString::new(a.as_str()).unwrap_or_else(|_| CString::new("").unwrap()))
                        .collect();
                    let mut ptrs: Vec<*const libc::c_char> =
                        c_args.iter_mut().map(|s| s.as_ptr()).collect();
                    ptrs.push(std::ptr::null());
                    unsafe { libc::execv(c_prog.as_ptr(), ptrs.as_ptr()) };
                    eprintln!("exec: {target}: {}", io::Error::last_os_error());
                    return Ok(Flow::Exit(126));
                }
                eprintln!("exec: {target}: not found");
                Ok(Flow::Exit(127))
            }
            _ => Ok(Flow::None),
        }
    }
}

pub const BUILTIN_NAMES: &[&str] = &[
    ":", ".", "[", "alias", "bg", "bind", "break", "builtin", "cd", "command", "continue",
    "echo", "eval", "exec", "exit", "export", "false", "fc", "fg", "getopts", "history", "jobs",
    "local", "pwd", "read", "readonly", "return", "set", "setvar", "shift", "test", "trap",
    "true", "type", "umask", "unalias", "unset", "wait",
];

fn is_plain_alias_word(w: &str) -> bool {
    !w.is_empty() && !w.chars().any(|c| matches!(c, '\'' | '"' | '\\' | '$' | '`'))
}

pub fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.contains(&name)
}

struct RedirGuard {
    saved: Vec<(RawFd, Option<RawFd>)>,
}

impl Drop for RedirGuard {
    fn drop(&mut self) {
        let _ = io::stdout().flush();
        let _ = io::stderr().flush();
        for &(orig, backup) in self.saved.iter().rev() {
            if let Some(b) = backup {
                unsafe {
                    libc::dup2(b, orig);
                    libc::close(b);
                }
            } else {
                unsafe { libc::close(orig) };
            }
        }
    }
}

fn dup_and_close(src: RawFd, dst: RawFd) -> Result<(), String> {
    if src != dst {
        if unsafe { libc::dup2(src, dst) } < 0 {
            unsafe { libc::close(src) };
            return Err(format!("dup2: {}", io::Error::last_os_error()));
        }
        unsafe { libc::close(src) };
    }
    Ok(())
}

fn feed_string_to_fd(text: &str, target_fd: RawFd) -> Result<(), String> {
    let bytes = text.as_bytes();
    // Small payloads fit safely in a kernel pipe buffer without blocking.
    if bytes.len() <= 4096 {
        let mut fds = [0i32; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(format!("pipe: {}", io::Error::last_os_error()));
        }
        let mut written = 0usize;
        while written < bytes.len() {
            let n = unsafe {
                libc::write(
                    fds[1],
                    bytes[written..].as_ptr() as *const libc::c_void,
                    bytes.len() - written,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                unsafe {
                    libc::close(fds[0]);
                    libc::close(fds[1]);
                }
                return Err(format!("write: {err}"));
            }
            written += n as usize;
        }
        unsafe { libc::close(fds[1]) };
        return dup_and_close(fds[0], target_fd);
    }

    // Large heredocs use an immediately-unlinked temporary file to avoid pipe deadlock.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let pid = std::process::id();
    let dir = env::temp_dir();
    let mut fd: RawFd = -1;
    for _ in 0..64 {
        let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = dir.join(format!("rosh-heredoc-{pid}-{seq}"));
        let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
            continue;
        };
        let opened = unsafe {
            libc::open(
                cpath.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        };
        if opened >= 0 {
            unsafe { libc::unlink(cpath.as_ptr()) };
            fd = opened;
            break;
        }
    }
    if fd < 0 {
        return Err(format!(
            "heredoc tempfile: {}",
            io::Error::last_os_error()
        ));
    }

    let mut written = 0usize;
    while written < bytes.len() {
        let n = unsafe {
            libc::write(
                fd,
                bytes[written..].as_ptr() as *const libc::c_void,
                bytes.len() - written,
            )
        };
        if n < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            unsafe { libc::close(fd) };
            return Err(format!("heredoc write: {err}"));
        }
        written += n as usize;
    }
    if unsafe { libc::lseek(fd, 0, libc::SEEK_SET) } < 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(format!("heredoc lseek: {err}"));
    }
    dup_and_close(fd, target_fd)
}

fn wait_status_to_code(status: libc::c_int) -> i32 {
    if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else if libc::WIFSIGNALED(status) {
        128 + libc::WTERMSIG(status)
    } else {
        1
    }
}

fn is_executable(p: &Path) -> bool {
    fs::metadata(p)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

/// Full POSIX + FreeBSD `test` / `[` evaluator built directly into `rosh`.
fn eval_test_builtin(args: &[String]) -> i32 {
    let res = match args {
        [] => false,
        [s] => !s.is_empty(),
        [op, _] if op == "!" => return if eval_test_builtin(&args[1..]) == 0 { 1 } else { 0 },
        [op, a] => match op.as_str() {
            "-z" => a.is_empty(),
            "-n" => !a.is_empty(),
            "-e" => Path::new(a).exists(),
            "-f" => fs::metadata(a).map(|m| m.is_file()).unwrap_or(false),
            "-d" => fs::metadata(a).map(|m| m.is_dir()).unwrap_or(false),
            "-b" => fs::metadata(a)
                .map(|m| m.file_type().is_block_device())
                .unwrap_or(false),
            "-c" => fs::metadata(a)
                .map(|m| m.file_type().is_char_device())
                .unwrap_or(false),
            "-p" => fs::metadata(a)
                .map(|m| m.file_type().is_fifo())
                .unwrap_or(false),
            "-S" => fs::metadata(a)
                .map(|m| m.file_type().is_socket())
                .unwrap_or(false),
            "-L" | "-h" => fs::symlink_metadata(a)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false),
            "-s" => fs::metadata(a).map(|m| m.len() > 0).unwrap_or(false),
            "-u" => fs::metadata(a)
                .map(|m| (m.mode() & 0o4000) != 0)
                .unwrap_or(false),
            "-g" => fs::metadata(a)
                .map(|m| (m.mode() & 0o2000) != 0)
                .unwrap_or(false),
            "-k" => fs::metadata(a)
                .map(|m| (m.mode() & 0o1000) != 0)
                .unwrap_or(false),
            "-O" => fs::metadata(a)
                .map(|m| m.uid() == unsafe { libc::geteuid() })
                .unwrap_or(false),
            "-G" => fs::metadata(a)
                .map(|m| m.gid() == unsafe { libc::getegid() })
                .unwrap_or(false),
            "-t" => a
                .parse::<libc::c_int>()
                .map(|fd| unsafe { libc::isatty(fd) != 0 })
                .unwrap_or(false),
            "-r" => unsafe {
                CString::new(a.as_str())
                    .map(|c| libc::access(c.as_ptr(), libc::R_OK) == 0)
                    .unwrap_or(false)
            },
            "-w" => unsafe {
                CString::new(a.as_str())
                    .map(|c| libc::access(c.as_ptr(), libc::W_OK) == 0)
                    .unwrap_or(false)
            },
            "-x" => unsafe {
                CString::new(a.as_str())
                    .map(|c| libc::access(c.as_ptr(), libc::X_OK) == 0)
                    .unwrap_or(false)
            },
            _ => return 2,
        },
        [a, op, b] => match op.as_str() {
            "=" | "==" => a == b,
            "!=" => a != b,
            "<" => a < b,
            ">" => a > b,
            "-eq" => a.parse::<i64>().ok() == b.parse::<i64>().ok() && a.parse::<i64>().is_ok(),
            "-ne" => a.parse::<i64>().ok() != b.parse::<i64>().ok(),
            "-lt" => a
                .parse::<i64>()
                .ok()
                .zip(b.parse::<i64>().ok())
                .map(|(x, y)| x < y)
                .unwrap_or(false),
            "-le" => a
                .parse::<i64>()
                .ok()
                .zip(b.parse::<i64>().ok())
                .map(|(x, y)| x <= y)
                .unwrap_or(false),
            "-gt" => a
                .parse::<i64>()
                .ok()
                .zip(b.parse::<i64>().ok())
                .map(|(x, y)| x > y)
                .unwrap_or(false),
            "-ge" => a
                .parse::<i64>()
                .ok()
                .zip(b.parse::<i64>().ok())
                .map(|(x, y)| x >= y)
                .unwrap_or(false),
            "-nt" => fs::metadata(a)
                .ok()
                .zip(fs::metadata(b).ok())
                .map(|(ma, mb)| (ma.mtime(), ma.mtime_nsec()) > (mb.mtime(), mb.mtime_nsec()))
                .unwrap_or(false),
            "-ot" => fs::metadata(a)
                .ok()
                .zip(fs::metadata(b).ok())
                .map(|(ma, mb)| (ma.mtime(), ma.mtime_nsec()) < (mb.mtime(), mb.mtime_nsec()))
                .unwrap_or(false),
            "-ef" => fs::metadata(a)
                .ok()
                .zip(fs::metadata(b).ok())
                .map(|(ma, mb)| ma.dev() == mb.dev() && ma.ino() == mb.ino())
                .unwrap_or(false),
            "-a" => !a.is_empty() && !b.is_empty(),
            "-o" => !a.is_empty() || !b.is_empty(),
            _ if a == "!" => return if eval_test_builtin(&args[1..]) == 0 { 1 } else { 0 },
            _ if a == "(" && b == ")" => return eval_test_builtin(&args[1..2]),
            _ => return 2,
        },
        _ => {
            // Split on top-level -o (lowest precedence), then -a
            let mut depth = 0usize;
            for (idx, s) in args.iter().enumerate() {
                if s == "(" {
                    depth += 1;
                } else if s == ")" && depth > 0 {
                    depth -= 1;
                } else if depth == 0 && s == "-o" && idx > 0 && idx + 1 < args.len() {
                    return if eval_test_builtin(&args[..idx]) == 0
                        || eval_test_builtin(&args[idx + 1..]) == 0
                    {
                        0
                    } else {
                        1
                    };
                }
            }
            depth = 0;
            for (idx, s) in args.iter().enumerate() {
                if s == "(" {
                    depth += 1;
                } else if s == ")" && depth > 0 {
                    depth -= 1;
                } else if depth == 0 && s == "-a" && idx > 0 && idx + 1 < args.len() {
                    return if eval_test_builtin(&args[..idx]) == 0
                        && eval_test_builtin(&args[idx + 1..]) == 0
                    {
                        0
                    } else {
                        1
                    };
                }
            }
            if args[0] == "!" {
                return if eval_test_builtin(&args[1..]) == 0 { 1 } else { 0 };
            }
            if args[0] == "(" && args[args.len() - 1] == ")" {
                return eval_test_builtin(&args[1..args.len() - 1]);
            }
            return 2;
        }
    };
    let _ = io::stdout().as_raw_fd();
    if res { 0 } else { 1 }
}
