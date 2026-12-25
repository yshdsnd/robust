use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use robust_core::CmdResult;

#[derive(Clone, Copy)]
enum OutSpec {
    JoinField,
    Field(usize, usize), // (file_no 1|2, 0-based field_idx)
}

struct Options {
    unpair1: bool,
    unpair2: bool,
    join_out: bool,
    ignore_case: bool,
    empty: String,
    joinf1: usize, // 0-based
    joinf2: usize, // 0-based
    delim: Option<char>,
    olist: Vec<OutSpec>,
    file1: OsString,
    file2: OsString,
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: join [-a fileno | -v fileno] [-e string] [-1 field] [-2 field] \
[-o list] [-t char] file1 file2"
    );
    ExitCode::FAILURE
}

fn parse_olist(spec: &str, olist: &mut Vec<OutSpec>) -> Result<(), ()> {
    for tok in spec.split([',', ' ', '\t']) {
        if tok.is_empty() {
            continue;
        }
        if tok == "0" {
            olist.push(OutSpec::JoinField);
            continue;
        }
        let Some((f, n)) = tok.split_once('.') else {
            return Err(());
        };
        let fno: usize = f.parse().map_err(|_| ())?;
        let fld: usize = n.parse().map_err(|_| ())?;
        if (fno != 1 && fno != 2) || fld == 0 {
            return Err(());
        }
        olist.push(OutSpec::Field(fno, fld - 1));
    }
    Ok(())
}

fn parse_args(args: &[OsString]) -> Result<Options, ExitCode> {
    let mut unpair1 = false;
    let mut unpair2 = false;
    let mut join_out = true;
    let mut ignore_case = false;
    let mut empty = String::new();
    let mut joinf1 = 0usize;
    let mut joinf2 = 0usize;
    let mut delim: Option<char> = None;
    let mut olist: Vec<OutSpec> = Vec::new();
    let mut i = 0;

    while i < args.len() {
        let s = args[i].to_string_lossy();
        if s == "--" {
            i += 1;
            break;
        }
        if !s.starts_with('-') || s == "-" {
            break;
        }
        let chars: Vec<char> = s[1..].chars().collect();
        let mut idx = 0;
        while idx < chars.len() {
            match chars[idx] {
                'i' => ignore_case = true,
                'a' | 'v' | 'e' | 'j' | '1' | '2' | 'o' | 't' => {
                    let flag = chars[idx];
                    let rest: String = chars[idx + 1..].iter().collect();
                    let val = if !rest.is_empty() {
                        rest
                    } else {
                        i += 1;
                        if i >= args.len() {
                            return Err(usage());
                        }
                        args[i].to_string_lossy().into_owned()
                    };
                    match flag {
                        'a' => match val.as_str() {
                            "1" => unpair1 = true,
                            "2" => unpair2 = true,
                            other => {
                                eprintln!("join: illegal option -- {other}");
                                return Err(usage())
                            }
                        },
                        'v' => {
                            join_out = false;
                            match val.as_str() {
                                "1" => unpair1 = true,
                                "2" => unpair2 = true,
                                _ => return Err(usage()),
                            }
                        }
                        'e' => empty = val,
                        'j' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            if n == 0 {
                                return Err(usage());
                            }
                            joinf1 = n - 1;
                            joinf2 = n - 1;
                        }
                        '1' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            if n == 0 {
                                return Err(usage());
                            }
                            joinf1 = n - 1;
                        }
                        '2' => {
                            let n: usize = val.parse().map_err(|_| usage())?;
                            if n == 0 {
                                return Err(usage());
                            }
                            joinf2 = n - 1;
                        }
                        'o' => {
                            parse_olist(&val, &mut olist).map_err(|_| usage())?;
                        }
                        't' => {
                            let mut c = val.chars();
                            let ch = c.next().ok_or_else(usage)?;
                            if c.next().is_some() {
                                return Err(usage());
                            }
                            delim = Some(ch);
                        }
                        _ => unreachable!(),
                    }
                    break;
                }
                other => {
                    eprintln!("join: illegal option -- {other}");
                    return Err(usage())
                }
            }
            idx += 1;
        }
        i += 1;
    }

    if args.len().saturating_sub(i) != 2 {
        return Err(usage());
    }

    Ok(Options {
        unpair1,
        unpair2,
        join_out,
        ignore_case,
        empty,
        joinf1,
        joinf2,
        delim,
        olist,
        file1: args[i].clone(),
        file2: args[i + 1].clone(),
    })
}

fn split_fields(line: &str, delim: Option<char>) -> Vec<String> {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    match delim {
        Some(d) => trimmed.split(d).map(str::to_string).collect(),
        None => trimmed.split_whitespace().map(str::to_string).collect(),
    }
}

fn read_records<R: Read>(reader: R, delim: Option<char>) -> io::Result<Vec<Vec<String>>> {
    let mut br = BufReader::new(reader);
    let mut records = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        if br.read_line(&mut line)? == 0 {
            break;
        }
        records.push(split_fields(&line, delim));
    }
    Ok(records)
}

fn key_of(rec: &[String], idx: usize) -> &str {
    rec.get(idx).map(String::as_str).unwrap_or("")
}

fn cmp_keys(a: &str, b: &str, ignore_case: bool) -> Ordering {
    if ignore_case {
        a.to_ascii_lowercase().cmp(&b.to_ascii_lowercase())
    } else {
        a.cmp(b)
    }
}

fn emit_joined<W: Write>(
    out: &mut W,
    opts: &Options,
    r1: Option<&[String]>,
    r2: Option<&[String]>,
) -> io::Result<()> {
    let sep = opts.delim.unwrap_or(' ');
    let sep_str = sep.to_string();
    let mut fields: Vec<&str> = Vec::new();

    if !opts.olist.is_empty() {
        for spec in &opts.olist {
            let val = match *spec {
                OutSpec::JoinField => r1
                    .and_then(|r| r.get(opts.joinf1))
                    .or_else(|| r2.and_then(|r| r.get(opts.joinf2)))
                    .map(String::as_str)
                    .unwrap_or(&opts.empty),
                OutSpec::Field(1, idx) => r1
                    .and_then(|r| r.get(idx))
                    .map(String::as_str)
                    .unwrap_or(&opts.empty),
                OutSpec::Field(2, idx) => r2
                    .and_then(|r| r.get(idx))
                    .map(String::as_str)
                    .unwrap_or(&opts.empty),
                _ => &opts.empty,
            };
            fields.push(val);
        }
    } else {
        let key = r1
            .and_then(|r| r.get(opts.joinf1))
            .or_else(|| r2.and_then(|r| r.get(opts.joinf2)))
            .map(String::as_str)
            .unwrap_or("");
        fields.push(key);
        if let Some(rec) = r1 {
            for (idx, f) in rec.iter().enumerate() {
                if idx != opts.joinf1 {
                    fields.push(f.as_str());
                }
            }
        }
        if let Some(rec) = r2 {
            for (idx, f) in rec.iter().enumerate() {
                if idx != opts.joinf2 {
                    fields.push(f.as_str());
                }
            }
        }
    }

    for (idx, f) in fields.iter().enumerate() {
        if idx > 0 {
            out.write_all(sep_str.as_bytes())?;
        }
        out.write_all(f.as_bytes())?;
    }
    out.write_all(b"\n")
}

fn open_input(arg: &OsString) -> io::Result<Box<dyn Read>> {
    if arg == "-" {
        Ok(Box::new(io::stdin()))
    } else {
        Ok(Box::new(File::open(Path::new(arg))?))
    }
}

pub fn run(args: &[OsString]) -> CmdResult {
    let opts = match parse_args(args) {
        Ok(o) => o,
        Err(code) => return code,
    };

    let r1 = match open_input(&opts.file1).and_then(|r| read_records(r, opts.delim)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("join: {}: {e}", opts.file1.to_string_lossy());
            return ExitCode::FAILURE;
        }
    };
    let r2 = match open_input(&opts.file2).and_then(|r| read_records(r, opts.delim)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("join: {}: {e}", opts.file2.to_string_lossy());
            return ExitCode::FAILURE;
        }
    };

    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    let mut i = 0;
    let mut j = 0;
    while i < r1.len() && j < r2.len() {
        let k1 = key_of(&r1[i], opts.joinf1);
        let k2 = key_of(&r2[j], opts.joinf2);
        match cmp_keys(k1, k2, opts.ignore_case) {
            Ordering::Less => {
                if opts.unpair1 {
                    let _ = emit_joined(&mut out, &opts, Some(&r1[i]), None);
                }
                i += 1;
            }
            Ordering::Greater => {
                if opts.unpair2 {
                    let _ = emit_joined(&mut out, &opts, None, Some(&r2[j]));
                }
                j += 1;
            }
            Ordering::Equal => {
                let mut i_end = i + 1;
                while i_end < r1.len()
                    && cmp_keys(key_of(&r1[i_end], opts.joinf1), k1, opts.ignore_case).is_eq()
                {
                    i_end += 1;
                }
                let mut j_end = j + 1;
                while j_end < r2.len()
                    && cmp_keys(key_of(&r2[j_end], opts.joinf2), k2, opts.ignore_case).is_eq()
                {
                    j_end += 1;
                }
                if opts.join_out {
                    for a in &r1[i..i_end] {
                        for b in &r2[j..j_end] {
                            let _ = emit_joined(&mut out, &opts, Some(a), Some(b));
                        }
                    }
                }
                i = i_end;
                j = j_end;
            }
        }
    }

    while i < r1.len() {
        if opts.unpair1 {
            let _ = emit_joined(&mut out, &opts, Some(&r1[i]), None);
        }
        i += 1;
    }
    while j < r2.len() {
        if opts.unpair2 {
            let _ = emit_joined(&mut out, &opts, None, Some(&r2[j]));
        }
        j += 1;
    }

    let _ = out.flush();
    ExitCode::SUCCESS
}
