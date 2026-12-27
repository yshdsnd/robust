use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use robust_core::color::ColorMode;
use robust_core::{enter_sandbox, stdout_is_tty};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    LinesFromEnd(usize),
    LinesFromStart(usize),
    BytesFromEnd(usize),
    BytesFromStart(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FollowMode {
    None,
    Descriptor, // -f
    Name,       // -F
}

fn usage() -> ExitCode {
    eprintln!("usage: tail [-F | -f | -r] [-q] [-b # | -c # | -n #] [file ...]");
    ExitCode::FAILURE
}

fn print_help() {
    println!("usage: tail [-F | -f | -r] [-q] [-b # | -c # | -n #] [file ...]");
    println!();
    println!("ROBUST extensions:");
    println!("  --color[=auto|always|never]  Colorize file headers (==> filename <==)");
    println!("  --help                       Display this help message");
}

fn parse_count(s: &str, multiplier: usize) -> Result<(bool, usize), String> {
    if s.is_empty() {
        return Err("empty offset".to_string());
    }
    let (from_start, rest) = if let Some(r) = s.strip_prefix('+') {
        (true, r)
    } else if let Some(r) = s.strip_prefix('-') {
        (false, r)
    } else {
        (false, s)
    };
    if rest.is_empty() {
        return Err(format!("illegal offset -- {s}"));
    }
    let (num_str, unit_mult) = match rest.as_bytes().last().copied() {
        Some(b'b' | b'B') => (&rest[..rest.len() - 1], 512usize),
        Some(b'k' | b'K') => (&rest[..rest.len() - 1], 1024usize),
        Some(b'm' | b'M') => (&rest[..rest.len() - 1], 1024 * 1024),
        Some(b'g' | b'G') => (&rest[..rest.len() - 1], 1024 * 1024 * 1024),
        _ => (rest, 1usize),
    };
    let n: usize = num_str
        .parse()
        .map_err(|_| format!("illegal offset -- {s}"))?;
    let total = n
        .checked_mul(unit_mult)
        .and_then(|v| v.checked_mul(multiplier))
        .ok_or_else(|| format!("offset overflow -- {s}"))?;
    Ok((from_start, total))
}

fn print_header(out: &mut impl Write, name: &str, first: bool, color: bool) -> io::Result<()> {
    if !first {
        out.write_all(b"\n")?;
    }
    if color {
        write!(out, "\x1b[1;36m==> {name} <==\x1b[0m\n")
    } else {
        writeln!(out, "==> {name} <==")
    }
}

fn output_reader<R: Read>(
    reader: R,
    style: Style,
    reverse: bool,
    out: &mut impl Write,
) -> io::Result<()> {
    match style {
        Style::LinesFromEnd(n) => {
            if n == 0 && !reverse {
                // Drain nothing, output nothing
                return Ok(());
            }
            let mut br = BufReader::new(reader);
            let mut ring: VecDeque<Vec<u8>> = VecDeque::new();
            loop {
                let mut line = Vec::new();
                let read = br.read_until(b'\n', &mut line)?;
                if read == 0 {
                    break;
                }
                if n > 0 {
                    if ring.len() == n {
                        ring.pop_front();
                    }
                    ring.push_back(line);
                } else {
                    ring.push_back(line);
                }
            }
            if reverse {
                for line in ring.iter().rev() {
                    out.write_all(line)?;
                }
            } else {
                for line in &ring {
                    out.write_all(line)?;
                }
            }
        }
        Style::LinesFromStart(start) => {
            let mut br = BufReader::new(reader);
            let skip = start.saturating_sub(1);
            let mut kept: Vec<Vec<u8>> = Vec::new();
            let mut line_no = 0usize;
            loop {
                let mut line = Vec::new();
                let read = br.read_until(b'\n', &mut line)?;
                if read == 0 {
                    break;
                }
                if line_no >= skip {
                    if reverse {
                        kept.push(line);
                    } else {
                        out.write_all(&line)?;
                    }
                }
                line_no += 1;
            }
            if reverse {
                for line in kept.iter().rev() {
                    out.write_all(line)?;
                }
            }
        }
        Style::BytesFromEnd(n) => {
            if n == 0 {
                return Ok(());
            }
            let mut data = Vec::new();
            let mut r = reader;
            r.read_to_end(&mut data)?;
            let start = data.len().saturating_sub(n);
            let slice = &data[start..];
            if reverse {
                write_bytes_reversed_by_line(slice, out)?;
            } else {
                out.write_all(slice)?;
            }
        }
        Style::BytesFromStart(start) => {
            let skip = start.saturating_sub(1);
            let mut r = reader;
            let mut remaining = skip;
            let mut buf = [0u8; 8192];
            while remaining > 0 {
                let want = remaining.min(buf.len());
                let n = r.read(&mut buf[..want])?;
                if n == 0 {
                    return Ok(());
                }
                remaining -= n;
            }
            if reverse {
                let mut data = Vec::new();
                r.read_to_end(&mut data)?;
                write_bytes_reversed_by_line(&data, out)?;
            } else {
                io::copy(&mut r, out)?;
            }
        }
    }
    Ok(())
}

fn write_bytes_reversed_by_line(slice: &[u8], out: &mut impl Write) -> io::Result<()> {
    if slice.is_empty() {
        return Ok(());
    }
    let mut lines: Vec<&[u8]> = Vec::new();
    let mut start = 0;
    for (idx, &b) in slice.iter().enumerate() {
        if b == b'\n' {
            lines.push(&slice[start..=idx]);
            start = idx + 1;
        }
    }
    if start < slice.len() {
        lines.push(&slice[start..]);
    }
    for line in lines.iter().rev() {
        out.write_all(line)?;
    }
    Ok(())
}

struct TrackedFile {
    path: PathBuf,
    file: Option<File>,
    dev: u64,
    ino: u64,
    pos: u64,
}

fn follow_files(
    paths: &[PathBuf],
    mode: FollowMode,
    show_headers: bool,
    color: bool,
    out: &mut impl Write,
) -> io::Result<()> {
    let mut tracked: Vec<TrackedFile> = Vec::with_capacity(paths.len());
    for p in paths {
        if let Ok(mut f) = File::open(p) {
            let pos = f.seek(SeekFrom::End(0)).unwrap_or(0);
            let (dev, ino) = f
                .metadata()
                .map(|m| (m.dev(), m.ino()))
                .unwrap_or((0, 0));
            tracked.push(TrackedFile {
                path: p.clone(),
                file: Some(f),
                dev,
                ino,
                pos,
            });
        } else {
            tracked.push(TrackedFile {
                path: p.clone(),
                file: None,
                dev: 0,
                ino: 0,
                pos: 0,
            });
        }
    }

    let mut last_printed: Option<usize> = if tracked.len() == 1 { Some(0) } else { None };
    let mut buf = [0u8; 8192];

    loop {
        let mut any_read = false;

        for (idx, tf) in tracked.iter_mut().enumerate() {
            // In -F mode, check for rotation or replacement
            if mode == FollowMode::Name {
                match fs::metadata(&tf.path) {
                    Ok(m) => {
                        let replaced = tf.file.is_none() || m.dev() != tf.dev || m.ino() != tf.ino;
                        if replaced {
                            if let Ok(f) = File::open(&tf.path) {
                                tf.file = Some(f);
                                tf.dev = m.dev();
                                tf.ino = m.ino();
                                tf.pos = 0;
                            }
                        } else if m.len() < tf.pos {
                            // Truncated
                            if let Some(ref mut f) = tf.file {
                                let _ = f.seek(SeekFrom::Start(0));
                                tf.pos = 0;
                            }
                        }
                    }
                    Err(_) => {
                        tf.file = None;
                    }
                }
            }

            if let Some(ref mut f) = tf.file {
                // Check truncation in -f mode too
                if let Ok(m) = f.metadata() {
                    if m.len() < tf.pos {
                        let _ = f.seek(SeekFrom::Start(0));
                        tf.pos = 0;
                    }
                }
                loop {
                    match f.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if show_headers && last_printed != Some(idx) {
                                print_header(out, &tf.path.to_string_lossy(), false, color)?;
                                last_printed = Some(idx);
                            }
                            out.write_all(&buf[..n])?;
                            out.flush()?;
                            tf.pos += n as u64;
                            any_read = true;
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            }
        }

        if !any_read {
            thread::sleep(Duration::from_millis(100));
        }
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut style = Style::LinesFromEnd(10);
    let mut style_explicit = false;
    let mut follow = FollowMode::None;
    let mut reverse = false;
    let mut quiet = false;
    let mut verbose = false;
    let mut color_mode = ColorMode::Never;
    let mut files: Vec<PathBuf> = Vec::new();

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
            if b == b"--help" {
                print_help();
                return ExitCode::SUCCESS;
            }
            if let Some(s) = args[i].to_str() {
                if s == "--color" || s == "--color=auto" {
                    color_mode = ColorMode::Auto;
                    i += 1;
                    continue;
                }
                if s == "--color=always" {
                    color_mode = ColorMode::Always;
                    i += 1;
                    continue;
                }
                if s == "--color=never" {
                    color_mode = ColorMode::Never;
                    i += 1;
                    continue;
                }
                if s == "--follow" {
                    follow = FollowMode::Descriptor;
                    i += 1;
                    continue;
                }
                if s == "--quiet" || s == "--silent" {
                    quiet = true;
                    i += 1;
                    continue;
                }
                if s == "--verbose" {
                    verbose = true;
                    i += 1;
                    continue;
                }
                if let Some(v) = s.strip_prefix("--lines=") {
                    match parse_count(v, 1) {
                        Ok((true, n)) => style = Style::LinesFromStart(n),
                        Ok((false, n)) => style = Style::LinesFromEnd(n),
                        Err(e) => {
                            eprintln!("tail: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                    style_explicit = true;
                    i += 1;
                    continue;
                }
                if let Some(v) = s.strip_prefix("--bytes=") {
                    match parse_count(v, 1) {
                        Ok((true, n)) => style = Style::BytesFromStart(n),
                        Ok((false, n)) => style = Style::BytesFromEnd(n),
                        Err(e) => {
                            eprintln!("tail: {e}");
                            return ExitCode::FAILURE;
                        }
                    }
                    style_explicit = true;
                    i += 1;
                    continue;
                }
                // Obsolete +N / -N form (only as first option-like arg)
                if (s.starts_with('+') || (s.starts_with('-') && s.len() > 1 && s.as_bytes()[1].is_ascii_digit()))
                    && !s.starts_with("--")
                {
                    if let Ok((from_start, n)) = parse_count(s, 1) {
                        style = if from_start {
                            Style::LinesFromStart(n)
                        } else {
                            Style::LinesFromEnd(n)
                        };
                        style_explicit = true;
                        i += 1;
                        continue;
                    }
                }
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'f' => follow = FollowMode::Descriptor,
                        b'F' => follow = FollowMode::Name,
                        b'r' => reverse = true,
                        b'q' => quiet = true,
                        b'v' => verbose = true,
                        b'n' | b'c' | b'b' => {
                            let opt = b[j];
                            let val = if j + 1 < b.len() {
                                String::from_utf8_lossy(&b[j + 1..]).into_owned()
                            } else if i + 1 < args.len() {
                                i += 1;
                                args[i].to_string_lossy().into_owned()
                            } else {
                                return usage();
                            };
                            match parse_count(&val, 1) {
                                Ok((from_start, n)) => {
                                    let byte_off = if opt == b'b' {
                                        if from_start {
                                            n.saturating_sub(1)
                                                .checked_mul(512)
                                                .and_then(|v| v.checked_add(1))
                                                .ok_or_else(|| format!("offset overflow -- {val}"))
                                        } else {
                                            n.checked_mul(512)
                                                .ok_or_else(|| format!("offset overflow -- {val}"))
                                        }
                                    } else {
                                        Ok(n)
                                    };
                                    let n = match byte_off {
                                        Ok(v) => v,
                                        Err(e) => {
                                            eprintln!("tail: {e}");
                                            return ExitCode::FAILURE;
                                        }
                                    };
                                    style = match (opt, from_start) {
                                        (b'n', true) => Style::LinesFromStart(n),
                                        (b'n', false) => Style::LinesFromEnd(n),
                                        (_, true) => Style::BytesFromStart(n),
                                        (_, false) => Style::BytesFromEnd(n),
                                    };
                                    style_explicit = true;
                                }
                                Err(e) => {
                                    eprintln!("tail: {e}");
                                    return ExitCode::FAILURE;
                                }
                            }
                            break;
                        }
                        other => {
                            eprintln!("tail: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing_opts = false;
        }
        files.push(PathBuf::from(&args[i]));
        i += 1;
    }

    if reverse && !style_explicit {
        // FreeBSD `tail -r` without -n outputs all lines in reverse
        style = Style::LinesFromEnd(0);
    }

    let use_color = match color_mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => stdout_is_tty(),
    };

    // FreeBSD tail ignores SIGPIPE so write errors report "tail: stdout" and exit 1
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    if files.is_empty() {
        if follow == FollowMode::None {
            let _ = enter_sandbox();
        }
        let mut stdin_lock = io::stdin().lock();
        if let Err(e) = output_reader(&mut stdin_lock, style, reverse, &mut out) {
            if e.kind() == io::ErrorKind::BrokenPipe {
                eprintln!("tail: stdout");
            } else {
                eprintln!("tail: stdin: {e}");
            }
            return ExitCode::FAILURE;
        }
        if let Err(_) = out.flush() {
            eprintln!("tail: stdout");
            return ExitCode::FAILURE;
        }
        if follow != FollowMode::None && !reverse {
            let mut buf = [0u8; 8192];
            loop {
                match stdin_lock.read(&mut buf) {
                    Ok(0) => thread::sleep(Duration::from_millis(50)),
                    Ok(n) => {
                        if out.write_all(&buf[..n]).is_err() || out.flush().is_err() {
                            eprintln!("tail: stdout");
                            return ExitCode::FAILURE;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    let show_headers = !quiet && (verbose || files.len() > 1);
    let mut rc = ExitCode::SUCCESS;

    for (idx, path) in files.iter().enumerate() {
        if path == Path::new("-") {
            if show_headers && print_header(&mut out, "stdin", idx == 0, use_color).is_err() {
                eprintln!("tail: stdout");
                return ExitCode::FAILURE;
            }
            if let Err(e) = output_reader(io::stdin().lock(), style, reverse, &mut out) {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    eprintln!("tail: stdout");
                    return ExitCode::FAILURE;
                }
                eprintln!("tail: stdin: {e}");
                rc = ExitCode::FAILURE;
            }
            continue;
        }
        match File::open(path) {
            Ok(f) => {
                if show_headers
                    && print_header(&mut out, &path.to_string_lossy(), idx == 0, use_color).is_err()
                {
                    eprintln!("tail: stdout");
                    return ExitCode::FAILURE;
                }
                if let Err(e) = output_reader(f, style, reverse, &mut out) {
                    if e.kind() == io::ErrorKind::BrokenPipe {
                        eprintln!("tail: stdout");
                        return ExitCode::FAILURE;
                    }
                    eprintln!("tail: {}: {e}", path.display());
                    rc = ExitCode::FAILURE;
                }
            }
            Err(e) => {
                eprintln!("tail: {}: {e}", path.display());
                rc = ExitCode::FAILURE;
            }
        }
    }
    if out.flush().is_err() {
        eprintln!("tail: stdout");
        return ExitCode::FAILURE;
    }

    if follow != FollowMode::None && !reverse {
        if let Err(e) = follow_files(&files, follow, show_headers, use_color, &mut out) {
            if e.kind() == io::ErrorKind::BrokenPipe {
                eprintln!("tail: stdout");
            } else {
                eprintln!("tail: {e}");
            }
            return ExitCode::FAILURE;
        }
    }

    rc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail_lines_and_reverse() {
        let input = b"one\ntwo\nthree\nfour\n";
        let mut out = Vec::new();
        output_reader(&input[..], Style::LinesFromEnd(2), false, &mut out).unwrap();
        assert_eq!(out, b"three\nfour\n");

        let mut rev = Vec::new();
        output_reader(&input[..], Style::LinesFromEnd(0), true, &mut rev).unwrap();
        assert_eq!(rev, b"four\nthree\ntwo\none\n");
    }
}
