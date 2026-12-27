use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode};

use robust_core::CmdResult;

const EXIT_CANCELED: u8 = 125;
const EXIT_CANNOT_INVOKE: u8 = 126;
const EXIT_ENOENT: u8 = 127;

fn usage() -> ExitCode {
    eprintln!(
        "usage: env [-0iv] [-C workdir] [-L|-U user[/class]] [-P utilpath] [-S string] [-u name]"
    );
    eprintln!("           [name=value ...] [utility [argument ...]]");
    ExitCode::FAILURE
}

/// FreeBSD `env -S` string splitter with quotes, escapes, and `${VAR}` expansion.
pub fn split_string(input: &str) -> Result<Vec<OsString>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut in_single = false;
    let mut in_double = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            i += 1;
            continue;
        }
        if in_double {
            if ch == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if ch == '\\' && i + 1 < chars.len() {
                i += 1;
                match chars[i] {
                    'c' => break,
                    'f' => cur.push('\x0c'),
                    'n' => cur.push('\n'),
                    'r' => cur.push('\r'),
                    't' => cur.push('\t'),
                    'v' => cur.push('\x0b'),
                    '_' => cur.push(' '),
                    other => cur.push(other),
                }
                i += 1;
                continue;
            }
            if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
                if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let var: String = chars[i + 2..i + 2 + end].iter().collect();
                    if let Ok(val) = env::var(&var) {
                        cur.push_str(&val);
                    }
                    i = i + 2 + end + 1;
                    continue;
                }
            }
            cur.push(ch);
            i += 1;
            continue;
        }

        // Unquoted
        match ch {
            ' ' | '\t' => {
                if in_word {
                    out.push(OsString::from(std::mem::take(&mut cur)));
                    in_word = false;
                }
            }
            '#' if !in_word => {
                // Comment to end of string
                break;
            }
            '\'' => {
                in_single = true;
                in_word = true;
            }
            '"' => {
                in_double = true;
                in_word = true;
            }
            '\\' => {
                in_word = true;
                if i + 1 < chars.len() {
                    i += 1;
                    match chars[i] {
                        'c' => break,
                        'f' => cur.push('\x0c'),
                        'n' => cur.push('\n'),
                        'r' => cur.push('\r'),
                        't' => cur.push('\t'),
                        'v' => cur.push('\x0b'),
                        '_' => {
                            if !cur.is_empty() {
                                out.push(OsString::from(std::mem::take(&mut cur)));
                            }
                            in_word = false;
                        }
                        other => cur.push(other),
                    }
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '{' => {
                in_word = true;
                if let Some(end) = chars[i + 2..].iter().position(|&c| c == '}') {
                    let var: String = chars[i + 2..i + 2 + end].iter().collect();
                    if let Ok(val) = env::var(&var) {
                        cur.push_str(&val);
                    }
                    i = i + 2 + end + 1;
                    continue;
                } else {
                    cur.push(ch);
                }
            }
            _ => {
                in_word = true;
                cur.push(ch);
            }
        }
        i += 1;
    }

    if in_single || in_double {
        return Err("unterminated quote in -S argument".to_string());
    }
    if in_word {
        out.push(OsString::from(cur));
    }
    Ok(out)
}

pub fn run(args: &[OsString]) -> CmdResult {
    let mut env_map: BTreeMap<OsString, OsString> = env::vars_os().collect();
    let mut workdir: Option<OsString> = None;
    let mut altpath: Option<OsString> = None;
    let mut login_spec: Option<(bool, OsString)> = None;
    let mut term = b'\n';
    let mut verbosity = 0usize;

    // Work on a mutable queue so -S can splice arguments in-place
    let mut queue: Vec<OsString> = args.to_vec();
    let mut i = 0;

    while i < queue.len() {
        let s = queue[i].to_string_lossy().into_owned();
        if s == "--" {
            i += 1;
            break;
        }
        if s == "-" {
            env_map.clear();
            i += 1;
            continue;
        }
        if !s.starts_with('-') {
            break;
        }
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'i' => {
                    if verbosity > 0 {
                        eprintln!("#env clearing environ");
                    }
                    env_map.clear();
                }
                '0' => term = b'\0',
                'v' => verbosity += 1,
                'C' | 'L' | 'P' | 'S' | 'U' | 'u' => {
                    let flag = chars[idx];
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        OsString::from(rest)
                    } else {
                        i += 1;
                        if i >= queue.len() {
                            return usage();
                        }
                        queue[i].clone()
                    };
                    match flag {
                        'C' => workdir = Some(val),
                        'L' => login_spec = Some((false, val)),
                        'U' => login_spec = Some((true, val)),
                        'P' => altpath = Some(val),
                        'u' => {
                            if verbosity > 0 {
                                eprintln!("#env unset:\t{}", val.to_string_lossy());
                            }
                            env_map.remove(&val);
                        }
                        'S' => {
                            let val_str = val.to_string_lossy();
                            match split_string(&val_str) {
                                Ok(expanded) => {
                                    queue.splice(i + 1..i + 1, expanded);
                                }
                                Err(msg) => {
                                    eprintln!("env: {msg}");
                                    return ExitCode::from(EXIT_CANCELED);
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                    break;
                }
                other => {
                    eprintln!("env: illegal option -- {other}");
                    return usage()
                }
            }
            idx += 1;
        }
        i += 1;
    }

    // Apply -L / -U login class environment (after -i/-u, before NAME=VALUE)
    if let Some((read_user_conf, ref spec)) = login_spec {
        let spec_str = spec.to_string_lossy();
        if let Err(msg) = apply_login_class(&spec_str, read_user_conf, &mut env_map, verbosity) {
            eprintln!("env: {msg}");
            return ExitCode::from(EXIT_CANCELED);
        }
    }

    // Parse NAME=VALUE assignments
    while i < queue.len() {
        let s = queue[i].to_string_lossy();
        if let Some((k, v)) = s.split_once('=') {
            if verbosity > 0 {
                eprintln!("#env setenv:\t{k}={v}");
            }
            env_map.insert(OsString::from(k), OsString::from(v));
            i += 1;
        } else {
            break;
        }
    }

    // No utility -> print environment (unless -P or -C was specified)
    if i >= queue.len() {
        if altpath.is_some() {
            eprintln!("env: must specify command with -P");
            return ExitCode::from(EXIT_CANCELED);
        }
        if workdir.is_some() {
            eprintln!("env: must specify command with -C");
            return ExitCode::from(EXIT_CANCELED);
        }
        let stdout = io::stdout();
        let mut out = BufWriter::new(stdout.lock());
        for (k, v) in &env_map {
            if let Err(e) = out
                .write_all(k.to_string_lossy().as_bytes())
                .and_then(|()| out.write_all(b"="))
                .and_then(|()| out.write_all(v.to_string_lossy().as_bytes()))
                .and_then(|()| out.write_all(&[term]))
            {
                eprintln!("env: stdout: {e}");
                return ExitCode::FAILURE;
            }
        }
        if let Err(e) = out.flush() {
            eprintln!("env: stdout: {e}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    if term == b'\0' {
        eprintln!("env: cannot specify -0 with command");
        return ExitCode::from(EXIT_CANCELED);
    }

    if let Some(ref wd) = workdir {
        if let Err(e) = env::set_current_dir(Path::new(wd)) {
            eprintln!("env: cannot change directory to '{}': {e}", wd.to_string_lossy());
            return ExitCode::from(EXIT_CANCELED);
        }
    }

    let util = &queue[i];
    let util_args = &queue[i + 1..];

    // Resolve via altpath (-P) if provided and util does not contain '/'
    let resolved_util: OsString = if let Some(ref ap) = altpath {
        let us = util.to_string_lossy();
        if us.contains('/') {
            util.clone()
        } else {
            let mut found = None;
            for dir in ap.to_string_lossy().split(':') {
                let d = if dir.is_empty() { "." } else { dir };
                let cand = Path::new(d).join(util);
                if cand.is_file() {
                    found = Some(cand.into_os_string());
                    break;
                }
            }
            found.unwrap_or_else(|| util.clone())
        }
    } else {
        util.clone()
    };

    if verbosity > 0 {
        eprintln!("#env executing:\t{}", resolved_util.to_string_lossy());
    }

    let mut cmd = Command::new(&resolved_util);
    cmd.args(util_args);
    cmd.env_clear();
    for (k, v) in &env_map {
        cmd.env(k, v);
    }

    let err = cmd.exec();
    let code = if err.kind() == io::ErrorKind::NotFound {
        EXIT_ENOENT
    } else {
        EXIT_CANNOT_INVOKE
    };
    eprintln!("env: {}: {err}", util.to_string_lossy());
    ExitCode::from(code)
}

fn parse_login_conf(content: &str) -> HashMap<String, Vec<String>> {
    // Join backslash-continued lines and skip comments/blanks
    let mut records = Vec::new();
    let mut cur = String::new();
    for raw_line in content.lines() {
        let trimmed = raw_line.trim();
        if cur.is_empty() && (trimmed.is_empty() || trimmed.starts_with('#')) {
            continue;
        }
        if let Some(stripped) = raw_line.strip_suffix('\\') {
            cur.push_str(stripped.trim());
        } else {
            cur.push_str(raw_line.trim());
            if !cur.is_empty() {
                records.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        records.push(cur);
    }

    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    for rec in records {
        let mut parts = rec.split(':');
        let Some(names_part) = parts.next() else {
            continue;
        };
        let caps: Vec<String> = parts
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        for alias in names_part.split('|') {
            let name = alias.trim();
            if !name.is_empty() {
                map.insert(name.to_string(), caps.clone());
            }
        }
    }
    map
}

fn resolve_class_caps(
    classes: &HashMap<String, Vec<String>>,
    class: &str,
    visited: &mut HashSet<String>,
) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if !visited.insert(class.to_string()) {
        return out;
    }
    let Some(caps) = classes.get(class) else {
        return out;
    };
    // Resolve parent `tc=` first so child overrides parent
    for c in caps {
        if let Some(parent) = c.strip_prefix("tc=") {
            let parent_caps = resolve_class_caps(classes, parent.trim(), visited);
            out.extend(parent_caps);
        }
    }
    for c in caps {
        if c.starts_with("tc=") {
            continue;
        }
        if let Some(removed) = c.strip_suffix('@') {
            out.remove(removed.trim());
        } else if let Some((k, v)) = c.split_once('=') {
            out.insert(k.trim().to_string(), unescape_cap_val(v));
        }
    }
    out
}

fn unescape_cap_val(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let chars: Vec<char> = v.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                'c' => out.push(':'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '\\' => out.push('\\'),
                ',' => out.push_str("\\,"),
                other => {
                    out.push('\\');
                    out.push(other);
                }
            }
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn lookup_passwd_user(user: &str) -> Option<(String, String)> {
    let content = fs::read_to_string("/etc/passwd").ok()?;
    let target_uid = user.parse::<u32>().ok();
    for line in content.lines() {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() >= 6 {
            let name = fields[0];
            let uid = fields[2].parse::<u32>().ok();
            if name == user || (target_uid.is_some() && uid == target_uid) {
                return Some((name.to_string(), fields[5].to_string()));
            }
        }
    }
    None
}

fn subst_login_val(val: &str, user_info: Option<&(String, String)>) -> String {
    let Some((uname, home)) = user_info else {
        return val.to_string();
    };
    let mut s = val.replace('$', uname);
    if s == "~" {
        s = home.clone();
    } else if let Some(rest) = s.strip_prefix("~/") {
        s = format!("{home}/{rest}");
    }
    s
}

fn apply_caps_to_env(
    caps: &HashMap<String, String>,
    user_info: Option<&(String, String)>,
    env_map: &mut BTreeMap<OsString, OsString>,
    verbosity: usize,
) {
    let set_one = |k: &str, v: String, env_map: &mut BTreeMap<OsString, OsString>| {
        if verbosity > 0 {
            eprintln!("#env login.conf setenv:\t{k}={v}");
        }
        env_map.insert(OsString::from(k), OsString::from(v));
    };

    if let Some(p) = caps.get("path") {
        let joined: Vec<String> = p
            .split_whitespace()
            .map(|seg| subst_login_val(seg, user_info))
            .collect();
        if !joined.is_empty() {
            set_one("PATH", joined.join(":"), env_map);
        }
    }
    if let Some(mp) = caps.get("manpath") {
        let joined: Vec<String> = mp
            .split_whitespace()
            .map(|seg| subst_login_val(seg, user_info))
            .collect();
        if !joined.is_empty() {
            set_one("MANPATH", joined.join(":"), env_map);
        }
    }
    if let Some(v) = caps.get("charset") {
        set_one("MM_CHARSET", subst_login_val(v, user_info), env_map);
    }
    if let Some(v) = caps.get("lang") {
        set_one("LANG", subst_login_val(v, user_info), env_map);
    }
    if let Some(v) = caps.get("timezone") {
        set_one("TZ", subst_login_val(v, user_info), env_map);
    }
    if let Some(v) = caps.get("term") {
        set_one("TERM", subst_login_val(v, user_info), env_map);
    }
    if let Some(v) = caps.get("mail") {
        set_one("MAIL", subst_login_val(v, user_info), env_map);
    }
    if let Some(setenv) = caps.get("setenv") {
        // Split on unescaped commas
        let mut items = Vec::new();
        let mut cur = String::new();
        let chars: Vec<char> = setenv.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == ',' {
                cur.push(',');
                i += 2;
            } else if chars[i] == ',' {
                items.push(std::mem::take(&mut cur));
                i += 1;
            } else {
                cur.push(chars[i]);
                i += 1;
            }
        }
        if !cur.is_empty() {
            items.push(cur);
        }
        for item in items {
            if let Some((k, v)) = item.split_once('=') {
                let key = k.trim();
                if !key.is_empty() {
                    set_one(key, subst_login_val(v, user_info), env_map);
                }
            }
        }
    }
}

fn apply_login_class(
    spec: &str,
    read_user_conf: bool,
    env_map: &mut BTreeMap<OsString, OsString>,
    verbosity: usize,
) -> Result<(), String> {
    let (user, explicit_class) = match spec.split_once('/') {
        Some((u, c)) => (u, if c.is_empty() { None } else { Some(c) }),
        None => (spec, None),
    };

    let (user_info, class_name) = if user == "-" {
        (None, explicit_class.unwrap_or("default").to_string())
    } else {
        let info = lookup_passwd_user(user).ok_or_else(|| format!("no such user: {user}"))?;
        let default_cls = if info.0 == "root" { "root" } else { "default" };
        let cls = explicit_class.unwrap_or(default_cls).to_string();
        (Some(info), cls)
    };

    if let Ok(content) = fs::read_to_string("/etc/login.conf") {
        let classes = parse_login_conf(&content);
        let mut visited = HashSet::new();
        let caps = resolve_class_caps(&classes, &class_name, &mut visited);
        apply_caps_to_env(&caps, user_info.as_ref(), env_map, verbosity);
    }

    if read_user_conf {
        if let Some((_, ref home)) = user_info {
            let user_conf = Path::new(home).join(".login_conf");
            if let Ok(content) = fs::read_to_string(user_conf) {
                let classes = parse_login_conf(&content);
                let mut visited = HashSet::new();
                let caps = resolve_class_caps(&classes, "me", &mut visited);
                apply_caps_to_env(&caps, user_info.as_ref(), env_map, verbosity);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_freebsd_dash_s_strings() {
        let res = split_string("FOO=1 'hello world' \"a\\nb\"").unwrap();
        assert_eq!(
            res,
            vec![
                OsString::from("FOO=1"),
                OsString::from("hello world"),
                OsString::from("a\nb")
            ]
        );
        let res2 = split_string("cmd arg1 # comment ignored").unwrap();
        assert_eq!(res2, vec![OsString::from("cmd"), OsString::from("arg1")]);
    }

    #[test]
    fn parses_login_conf_and_resolves_tc() {
        let sample = r#"
# comment
default:\
	:setenv=BLOCKSIZE=K,FOO=a\,b:\
	:mail=/var/mail/$:\
	:path=/sbin /bin ~/bin:\
	:charset=UTF-8:\
	:lang=C.UTF-8:

daemon:\
	:path=/sbin /bin /usr/local/sbin /usr/local/bin:\
	:mail@:\
	:tc=default:
"#;
        let classes = parse_login_conf(sample);
        let mut visited = HashSet::new();
        let caps = resolve_class_caps(&classes, "daemon", &mut visited);
        let mut env_map = BTreeMap::new();
        apply_caps_to_env(&caps, None, &mut env_map, 0);

        assert_eq!(
            env_map.get(&OsString::from("PATH")),
            Some(&OsString::from("/sbin:/bin:/usr/local/sbin:/usr/local/bin"))
        );
        assert_eq!(
            env_map.get(&OsString::from("BLOCKSIZE")),
            Some(&OsString::from("K"))
        );
        assert_eq!(
            env_map.get(&OsString::from("FOO")),
            Some(&OsString::from("a,b"))
        );
        assert_eq!(
            env_map.get(&OsString::from("MM_CHARSET")),
            Some(&OsString::from("UTF-8"))
        );
        assert_eq!(
            env_map.get(&OsString::from("LANG")),
            Some(&OsString::from("C.UTF-8"))
        );
        // mail@ in daemon cancels mail from default
        assert!(!env_map.contains_key(&OsString::from("MAIL")));
    }
}
