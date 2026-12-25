use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

fn usage() -> ExitCode {
    eprintln!("usage: nc [-46klNnUuvz] [-p source_port] [-w timeout] [hostname] [port[s]]");
    ExitCode::FAILURE
}

fn resolve_addrs(host: &str, port: u16, ipv4_only: bool, ipv6_only: bool) -> io::Result<Vec<SocketAddr>> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()?
        .filter(|a| {
            if ipv4_only {
                a.is_ipv4()
            } else if ipv6_only {
                a.is_ipv6()
            } else {
                true
            }
        })
        .collect();
    if addrs.is_empty() {
        Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "no matching address found",
        ))
    } else {
        Ok(addrs)
    }
}

fn relay_tcp(stream: TcpStream, shutdown_on_eof: bool) -> io::Result<()> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;

    let t = thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let stdout = io::stdout();
        let mut out = stdout.lock();
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.write_all(&buf[..n]).is_err() || out.flush().is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut buf = [0u8; 8192];
    let stdin = io::stdin();
    let mut inp = stdin.lock();
    loop {
        match inp.read(&mut buf) {
            Ok(0) => {
                if shutdown_on_eof {
                    let _ = writer.shutdown(Shutdown::Write);
                }
                break;
            }
            Ok(n) => {
                if writer.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let _ = t.join();
    Ok(())
}

fn relay_unix(stream: UnixStream, shutdown_on_eof: bool) -> io::Result<()> {
    let mut reader = stream.try_clone()?;
    let mut writer = stream;

    let t = thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let stdout = io::stdout();
        let mut out = stdout.lock();
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if out.write_all(&buf[..n]).is_err() || out.flush().is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut buf = [0u8; 8192];
    let stdin = io::stdin();
    let mut inp = stdin.lock();
    loop {
        match inp.read(&mut buf) {
            Ok(0) => {
                if shutdown_on_eof {
                    let _ = writer.shutdown(Shutdown::Write);
                }
                break;
            }
            Ok(n) => {
                if writer.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    let _ = t.join();
    Ok(())
}

fn parse_port_range(s: &str) -> Result<Vec<u16>, String> {
    if let Some((a, b)) = s.split_once('-') {
        let p1: u16 = a.parse().map_err(|_| format!("invalid port: {s}"))?;
        let p2: u16 = b.parse().map_err(|_| format!("invalid port: {s}"))?;
        if p1 > p2 {
            return Err(format!("invalid port range: {s}"));
        }
        Ok((p1..=p2).collect())
    } else {
        let p: u16 = s.parse().map_err(|_| format!("invalid port: {s}"))?;
        Ok(vec![p])
    }
}

pub fn run(args: &[OsString]) -> ExitCode {
    let mut ipv4_only = false; // -4
    let mut ipv6_only = false; // -6
    let mut listen = false;    // -l
    let mut keep_open = false; // -k
    let mut udp = false;       // -u
    let mut unix_sock = false; // -U
    let mut zero_io = false;   // -z
    let mut verbose = false;   // -v
    let mut shutdown_eof = false; // -N
    let mut port_opt: Option<String> = None; // -p
    let mut timeout: Option<Duration> = None; // -w
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    let mut parsing = true;
    while i < args.len() {
        if parsing {
            let b = args[i].as_bytes();
            if b == b"--" {
                parsing = false;
                i += 1;
                continue;
            }
            if b.len() > 1 && b[0] == b'-' {
                let mut j = 1;
                while j < b.len() {
                    match b[j] {
                        b'4' => ipv4_only = true,
                        b'6' => ipv6_only = true,
                        b'l' => listen = true,
                        b'k' => keep_open = true,
                        b'u' => udp = true,
                        b'U' => unix_sock = true,
                        b'z' => zero_io = true,
                        b'v' => verbose = true,
                        b'N' => shutdown_eof = true,
                        b'n' => {}
                        b'p' | b'w' => {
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
                                b'p' => port_opt = Some(val),
                                b'w' => match val.parse::<u64>() {
                                    Ok(secs) => timeout = Some(Duration::from_secs(secs)),
                                    Err(_) => {
                                        eprintln!("nc: invalid timeout: {val}");
                                        return ExitCode::FAILURE;
                                    }
                                },
                                _ => unreachable!(),
                            }
                            break;
                        }
                        other => {
                            eprintln!("nc: illegal option -- {}", other as char);
                            return usage()
                        }
                    }
                    j += 1;
                }
                i += 1;
                continue;
            }
            parsing = false;
        }
        positional.push(args[i].to_string_lossy().into_owned());
        i += 1;
    }

    // UNIX domain socket mode (-U)
    if unix_sock {
        let Some(path) = positional.first() else {
            return usage();
        };
        if listen {
            let _ = std::fs::remove_file(path);
            let listener = match UnixListener::bind(path) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("nc: bind {path}: {e}");
                    return ExitCode::FAILURE;
                }
            };
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = relay_unix(stream, shutdown_eof);
                        if !keep_open {
                            break;
                        }
                    }
                    Err(e) => {
                        eprintln!("nc: accept: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            let _ = std::fs::remove_file(path);
            return ExitCode::SUCCESS;
        } else {
            match UnixStream::connect(path) {
                Ok(stream) => {
                    if verbose {
                        eprintln!("Connection to {path} succeeded!");
                    }
                    if !zero_io {
                        let _ = relay_unix(stream, shutdown_eof);
                    }
                    return ExitCode::SUCCESS;
                }
                Err(e) => {
                    eprintln!("nc: connect {path}: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
    }

    // TCP/UDP listen mode (-l)
    if listen {
        let (bind_host, port_str) = match (positional.len(), &port_opt) {
            (0, Some(p)) => (if ipv6_only { "::" } else { "0.0.0.0" }, p.as_str()),
            (1, None) => (if ipv6_only { "::" } else { "0.0.0.0" }, positional[0].as_str()),
            (1, Some(p)) => (positional[0].as_str(), p.as_str()),
            (2, None) => (positional[0].as_str(), positional[1].as_str()),
            _ => return usage(),
        };
        let Ok(port) = port_str.parse::<u16>() else {
            eprintln!("nc: invalid port: {port_str}");
            return ExitCode::FAILURE;
        };
        let addrs = match resolve_addrs(bind_host, port, ipv4_only, ipv6_only) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("nc: {e}");
                return ExitCode::FAILURE;
            }
        };
        if udp {
            let sock = match UdpSocket::bind(addrs[0]) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("nc: bind: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let _ = sock.set_read_timeout(timeout);
            let mut buf = [0u8; 65535];
            let stdout = io::stdout();
            let mut out = stdout.lock();
            loop {
                match sock.recv_from(&mut buf) {
                    Ok((n, _)) => {
                        let _ = out.write_all(&buf[..n]);
                        let _ = out.flush();
                        if !keep_open {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            return ExitCode::SUCCESS;
        }
        let listener = match TcpListener::bind(addrs[0]) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("nc: bind: {e}");
                return ExitCode::FAILURE;
            }
        };
        if verbose {
            eprintln!("Listening on {}", addrs[0]);
        }
        loop {
            match listener.accept() {
                Ok((stream, peer)) => {
                    if verbose {
                        eprintln!("Connection from {peer} received!");
                    }
                    let _ = stream.set_read_timeout(timeout);
                    let _ = relay_tcp(stream, shutdown_eof);
                    if !keep_open {
                        break;
                    }
                }
                Err(e) => {
                    eprintln!("nc: accept: {e}");
                    return ExitCode::FAILURE;
                }
            }
        }
        return ExitCode::SUCCESS;
    }

    // Client mode
    if positional.len() < 2 {
        return usage();
    }
    let host = &positional[0];
    let ports = match parse_port_range(&positional[1]) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("nc: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut any_ok = false;
    for port in ports {
        let addrs = match resolve_addrs(host, port, ipv4_only, ipv6_only) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("nc: {host}: {e}");
                return ExitCode::FAILURE;
            }
        };

        if udp {
            let bind_addr = if addrs[0].is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
            let sock = match UdpSocket::bind(bind_addr) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("nc: {e}");
                    return ExitCode::FAILURE;
                }
            };
            if let Err(e) = sock.connect(addrs[0]) {
                eprintln!("nc: connect: {e}");
                continue;
            }
            any_ok = true;
            if zero_io {
                if verbose {
                    eprintln!("Connection to {host} {port} port [udp/*] succeeded!");
                }
                continue;
            }
            let mut buf = Vec::new();
            let _ = io::stdin().read_to_end(&mut buf);
            let _ = sock.send(&buf);
            continue;
        }

        let stream = match timeout {
            Some(dur) => TcpStream::connect_timeout(&addrs[0], dur),
            None => TcpStream::connect(addrs[0]),
        };
        match stream {
            Ok(s) => {
                any_ok = true;
                if verbose {
                    eprintln!("Connection to {host} {port} port [tcp/*] succeeded!");
                }
                if !zero_io {
                    let _ = s.set_read_timeout(timeout);
                    let _ = relay_tcp(s, shutdown_eof);
                }
            }
            Err(e) => {
                if verbose || !zero_io {
                    eprintln!("nc: connect to {host} port {port} (tcp) failed: {e}");
                }
            }
        }
    }

    if any_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_range_parsing() {
        assert_eq!(parse_port_range("80").unwrap(), vec![80]);
        assert_eq!(parse_port_range("80-82").unwrap(), vec![80, 81, 82]);
    }
}
