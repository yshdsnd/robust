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
    pub has_tty: bool,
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
            has_tty: kp.ki_tdev != !0 && kp.ki_tdev != 0,
            comm,
            args,
        });
    }

    Ok(out)
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct MachTimebaseInfo {
    numer: u32,
    denom: u32,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn proc_listallpids(buffer: *mut libc::c_void, buffersize: libc::c_int) -> libc::c_int;
    fn proc_pidinfo(
        pid: libc::c_int,
        flavor: libc::c_int,
        arg: u64,
        buffer: *mut libc::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> libc::c_int;
}

#[cfg(target_os = "macos")]
pub fn list_processes(_include_args: bool) -> io::Result<Vec<ProcInfo>> {
    let nbytes = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
    if nbytes <= 0 {
        return Err(io::Error::last_os_error());
    }
    let count = (nbytes as usize) / std::mem::size_of::<libc::pid_t>() + 64;
    let mut pids: Vec<libc::pid_t> = vec![0; count];
    let ret = unsafe {
        proc_listallpids(
            pids.as_mut_ptr() as *mut libc::c_void,
            (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int,
        )
    };
    if ret <= 0 {
        return Err(io::Error::last_os_error());
    }
    let npids = (ret as usize) / std::mem::size_of::<libc::pid_t>();
    let page_size = (unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).max(4096) as u64;
    let mut tb = MachTimebaseInfo { numer: 1, denom: 1 };
    unsafe {
        mach_timebase_info(&mut tb);
    }
    let numer = (tb.numer as u128).max(1);
    let denom = (tb.denom as u128).max(1);

    let mut out = Vec::with_capacity(npids);

    for &pid in &pids[..npids] {
        if pid <= 0 {
            continue;
        }
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let info_size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let got = unsafe {
            proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut info as *mut libc::proc_bsdinfo as *mut libc::c_void,
                info_size,
            )
        };
        if got < info_size {
            continue;
        }
        let mut task: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let task_size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let got_task = unsafe {
            proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                &mut task as *mut libc::proc_taskinfo as *mut libc::c_void,
                task_size,
            )
        };

        let (runtime_usec, vsize, rss_pages, num_running) = if got_task >= task_size {
            let ticks = (task.pti_total_user as u128).saturating_add(task.pti_total_system as u128);
            let ns = ticks.saturating_mul(numer) / denom;
            (
                (ns / 1000) as u64,
                task.pti_virtual_size,
                (task.pti_resident_size / page_size) as i64,
                task.pti_numrunning,
            )
        } else {
            (0, 0, 0, 0)
        };

        let comm_ptr = if info.pbi_name[0] != 0 {
            info.pbi_name.as_ptr()
        } else {
            info.pbi_comm.as_ptr()
        };
        let comm = unsafe { CStr::from_ptr(comm_ptr) }
            .to_string_lossy()
            .into_owned();
        let stat_char = match info.pbi_status {
            1 => 'I',
            2 => {
                if num_running > 0 {
                    'R'
                } else {
                    'S'
                }
            }
            3 => 'S',
            4 => 'T',
            5 => 'Z',
            _ => '?',
        };
        let has_tty = info.e_tdev != u32::MAX && info.e_tdev != 0;
        out.push(ProcInfo {
            pid: info.pbi_pid as i32,
            ppid: info.pbi_ppid as i32,
            pgid: info.pbi_pgid as i32,
            sid: 0,
            uid: info.pbi_uid as u32,
            ruid: info.pbi_ruid as u32,
            gid: info.pbi_gid as u32,
            jid: 0,
            start_sec: info.pbi_start_tvsec as i64,
            start_usec: info.pbi_start_tvusec as i64,
            runtime_usec,
            vsize,
            rss_pages,
            stat_char,
            has_tty,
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
        let tty_nr = fields[4].parse::<i32>().unwrap_or(0);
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
            has_tty: tty_nr != 0,
            comm,
            args,
        });
    }
    Ok(out)
}

pub use crate::signal::{SIGNAL_NAMES, parse_signal};
