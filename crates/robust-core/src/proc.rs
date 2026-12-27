#[cfg(any(target_os = "freebsd", target_os = "macos"))]
use std::ffi::CStr;
use std::io;

/// OS 非依存のプロセス情報（`pgrep`/`pkill`/`killall`/`ps` 共通基盤）
#[derive(Debug, Clone)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub sid: i32,
    pub uid: u32,
    pub ruid: u32,
    pub gid: u32,
    pub jid: i32,
    pub start_sec: i64,
    pub start_usec: i64,
    pub runtime_usec: u64,
    pub vsize: u64,
    pub rss_pages: i64,
    pub stat_char: char,
    pub comm: String,
    pub args: String,
}

#[cfg(target_os = "freebsd")]
fn fetch_proc_args(pid: i32) -> Option<String> {
    let mib: [libc::c_int; 4] = [
        libc::CTL_KERN,
        libc::KERN_PROC,
        libc::KERN_PROC_ARGS,
        pid as libc::c_int,
    ];
    let mut len: libc::size_t = 0;
    let rc = unsafe {
        libc::sysctl(
            mib.as_ptr(),
            mib.len() as libc::c_uint,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    if rc != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    let rc = unsafe {
        libc::sysctl(
            mib.as_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr() as *mut libc::c_void,
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    if rc != 0 || len == 0 {
        return None;
    }
    buf.truncate(len);
    let parts: Vec<String> = buf
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

#[cfg(target_os = "freebsd")]
fn freebsd_stat_char(stat: libc::c_char) -> char {
    match stat as i32 {
        1 => 'I', // SIDL
        2 => 'R', // SRUN
        3 => 'S', // SSLEEP
        4 => 'T', // SSTOP
        5 => 'Z', // SZOMB
        6 => 'W', // SWAIT
        7 => 'L', // SLOCK
        _ => '?',
    }
}

#[cfg(target_os = "freebsd")]
pub fn list_processes(include_args: bool) -> io::Result<Vec<ProcInfo>> {
    let mib: [libc::c_int; 3] = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PROC];
    let mut len: libc::size_t = 0;
    let rc = unsafe {
        libc::sysctl(
            mib.as_ptr(),
            mib.len() as libc::c_uint,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // Add slack in case new processes spawn between the two calls
    let alloc_len = len + std::mem::size_of::<libc::kinfo_proc>() * 16;
    let mut buf = vec![0u8; alloc_len];
    let mut actual_len = alloc_len;
    let rc = unsafe {
        libc::sysctl(
            mib.as_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr() as *mut libc::c_void,
            &mut actual_len,
            std::ptr::null(),
            0,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }

    let elem_size = std::mem::size_of::<libc::kinfo_proc>();
    let count = actual_len / elem_size;
    let mut out = Vec::with_capacity(count);

    for idx in 0..count {
        let kp = unsafe { &*(buf.as_ptr().add(idx * elem_size) as *const libc::kinfo_proc) };
        let comm = unsafe { CStr::from_ptr(kp.ki_comm.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let pid = kp.ki_pid as i32;
        let args = if include_args {
            fetch_proc_args(pid).unwrap_or_else(|| comm.clone())
        } else {
            comm.clone()
        };
        out.push(ProcInfo {
            pid,
            ppid: kp.ki_ppid as i32,
            pgid: kp.ki_pgid as i32,
            sid: kp.ki_sid as i32,
            uid: kp.ki_uid as u32,
            ruid: kp.ki_ruid as u32,
            gid: kp.ki_rgid as u32,
            jid: kp.ki_jid as i32,
            start_sec: kp.ki_start.tv_sec as i64,
            start_usec: kp.ki_start.tv_usec as i64,
            runtime_usec: kp.ki_runtime,
            vsize: kp.ki_size as u64,
            rss_pages: kp.ki_rssize as i64,
            stat_char: freebsd_stat_char(kp.ki_stat),
            comm,
            args,
        });
    }

    Ok(out)
}

#[cfg(target_os = "macos")]
pub fn list_processes(_include_args: bool) -> io::Result<Vec<ProcInfo>> {
    let mut mib: [libc::c_int; 4] = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL, 0];
    let mut len: libc::size_t = 0;
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let elem_size = std::mem::size_of::<libc::kinfo_proc>();
    let capacity = (len / elem_size) + 16;
    let mut kps: Vec<libc::kinfo_proc> = vec![unsafe { std::mem::zeroed() }; capacity];
    len = capacity * elem_size;
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            kps.as_mut_ptr() as *mut libc::c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    let count = len / elem_size;
    let mut out = Vec::with_capacity(count);
    for kp in &kps[..count] {
        let pid = kp.kp_proc.p_pid as i32;
        if pid <= 0 {
            continue;
        }
        let comm = unsafe { CStr::from_ptr(kp.kp_proc.p_comm.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let stat_char = match kp.kp_proc.p_stat {
            1 => 'I',
            2 => 'R',
            3 => 'S',
            4 => 'T',
            5 => 'Z',
            _ => '?',
        };
        out.push(ProcInfo {
            pid,
            ppid: kp.kp_eproc.e_ppid as i32,
            pgid: kp.kp_eproc.e_pgid as i32,
            sid: 0,
            uid: kp.kp_eproc.e_ucred.cr_uid as u32,
            ruid: kp.kp_eproc.e_pcred.p_ruid as u32,
            gid: kp.kp_eproc.e_ucred.cr_gid as u32,
            jid: 0,
            start_sec: kp.kp_proc.p_starttime.tv_sec as i64,
            start_usec: kp.kp_proc.p_starttime.tv_usec as i64,
            runtime_usec: 0,
            vsize: 0,
            rss_pages: 0,
            stat_char,
            args: comm.clone(),
            comm,
        });
    }
    Ok(out)
}

#[cfg(not(any(target_os = "freebsd", target_os = "macos")))]
pub fn list_processes(include_args: bool) -> io::Result<Vec<ProcInfo>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let Ok(ent) = entry else { continue };
        let name = ent.file_name();
        let Some(pid_str) = name.to_str() else { continue };
        let Ok(pid) = pid_str.parse::<i32>() else { continue };
        let stat_path = ent.path().join("stat");
        let Ok(stat_txt) = std::fs::read_to_string(&stat_path) else { continue };
        let Some(lparen) = stat_txt.find('(') else { continue };
        let Some(rparen) = stat_txt.rfind(')') else { continue };
        let comm = stat_txt[lparen + 1..rparen].to_string();
        let fields: Vec<&str> = stat_txt[rparen + 2..].split_whitespace().collect();
        if fields.len() < 22 {
            continue;
        }
        let stat_char = fields[0].chars().next().unwrap_or('?');
        let ppid = fields[1].parse::<i32>().unwrap_or(0);
        let pgid = fields[2].parse::<i32>().unwrap_or(0);
        let sid = fields[3].parse::<i32>().unwrap_or(0);
        let vsize = fields[20].parse::<u64>().unwrap_or(0);
        let rss_pages = fields[21].parse::<i64>().unwrap_or(0);
        let mut uid = 0u32;
        let mut ruid = 0u32;
        let mut gid = 0u32;
        if let Ok(status) = std::fs::read_to_string(ent.path().join("status")) {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("Uid:") {
                    let parts: Vec<u32> = rest.split_whitespace().filter_map(|s| s.parse().ok()).collect();
                    if parts.len() >= 2 {
                        ruid = parts[0];
                        uid = parts[1];
                    }
                } else if let Some(rest) = line.strip_prefix("Gid:") {
                    let parts: Vec<u32> = rest.split_whitespace().filter_map(|s| s.parse().ok()).collect();
                    if !parts.is_empty() {
                        gid = parts[0];
                    }
                }
            }
        }
        let args = if include_args {
            std::fs::read(ent.path().join("cmdline"))
                .ok()
                .map(|b| {
                    let parts: Vec<String> = b
                        .split(|&c| c == 0)
                        .filter(|s| !s.is_empty())
                        .map(|s| String::from_utf8_lossy(s).into_owned())
                        .collect();
                    if parts.is_empty() {
                        comm.clone()
                    } else {
                        parts.join(" ")
                    }
                })
                .unwrap_or_else(|| comm.clone())
        } else {
            comm.clone()
        };
        out.push(ProcInfo {
            pid,
            ppid,
            pgid,
            sid,
            uid,
            ruid,
            gid,
            jid: 0,
            start_sec: 0,
            start_usec: 0,
            runtime_usec: 0,
            vsize,
            rss_pages,
            stat_char,
            comm,
            args,
        });
    }
    Ok(out)
}

pub use crate::signal::{SIGNAL_NAMES, parse_signal};
