#[cfg(any(target_os = "freebsd", target_os = "macos"))]
use std::collections::HashMap;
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
    pub tpgid: i32,
    pub tsid: i32,
    pub uid: u32,
    pub ruid: u32,
    pub gid: u32,
    pub jid: i32,
    pub nice: i32,
    pub start_sec: i64,
    pub start_usec: i64,
    pub runtime_usec: u64,
    pub vsize: u64,
    pub rss_pages: i64,
    pub stat_char: char,
    pub stat: String,
    pub has_tty: bool,
    pub tdev: u64,
    pub tty: String,
    pub comm: String,
    pub args: String,
}

#[cfg(any(target_os = "freebsd", target_os = "macos"))]
unsafe extern "C" {
    fn devname_r(
        dev: libc::dev_t,
        r#type: libc::mode_t,
        buf: *mut libc::c_char,
        len: libc::c_int,
    ) -> *mut libc::c_char;
}

#[cfg(any(target_os = "freebsd", target_os = "macos"))]
fn resolve_bsd_tty(dev: libc::dev_t, cache: &mut HashMap<libc::dev_t, String>) -> String {
    if let Some(cached) = cache.get(&dev) {
        return cached.clone();
    }
    let mut buf = [0 as libc::c_char; 64];
    let ptr = unsafe {
        devname_r(
            dev,
            libc::S_IFCHR,
            buf.as_mut_ptr(),
            buf.len() as libc::c_int,
        )
    };
    let name = if !ptr.is_null() {
        let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
        if s == "??" {
            String::new()
        } else {
            s.into_owned()
        }
    } else {
        #[cfg(target_os = "macos")]
        {
            // Fallback when devname_r cannot scan /dev (e.g., inside a macOS sandbox):
            // Darwin major(x) = (x >> 24) & 0xff, minor(x) = x & 0xffffff.
            let raw = dev as u32;
            let major = (raw >> 24) & 0xff;
            let minor = raw & 0x00ff_ffff;
            if major == 16 {
                format!("ttys{minor:03}")
            } else if major == 0 && minor == 0 {
                "console".to_string()
            } else {
                String::new()
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            String::new()
        }
    };
    cache.insert(dev, name.clone());
    name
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
fn freebsd_stat_info(kp: &libc::kinfo_proc) -> (char, String) {
    const P_CONTROLT: libc::c_long = 0x0000_0002;
    const P_TRACED: libc::c_long = 0x0000_0800;
    const P_WEXIT: libc::c_long = 0x0000_2000;
    const P_JAILED: libc::c_long = 0x0100_0000;

    let base = match kp.ki_stat as i32 {
        1 => 'I', // SIDL
        2 => 'R', // SRUN
        3 => {
            // SSLEEP: FreeBSD ps shows 'I' (Idle) when ki_slptime > 20s
            if kp.ki_slptime > 20 { 'I' } else { 'S' }
        }
        4 => 'T', // SSTOP
        5 => 'Z', // SZOMB
        6 => 'W', // SWAIT
        7 => 'L', // SLOCK
        _ => '?',
    };
    let mut s = String::with_capacity(6);
    s.push(base);
    if kp.ki_nice < 0 {
        s.push('<');
    } else if kp.ki_nice > 0 {
        s.push('N');
    }
    if (kp.ki_flag & P_WEXIT) != 0 {
        s.push('E');
    }
    if (kp.ki_flag & P_TRACED) != 0 {
        s.push('X');
    }
    if kp.ki_sid == kp.ki_pid {
        s.push('s');
    }
    if (kp.ki_flag & P_CONTROLT) != 0 && kp.ki_pgid == kp.ki_tpgid {
        s.push('+');
    }
    if (kp.ki_flag & P_JAILED) != 0 || kp.ki_jid > 0 {
        s.push('J');
    }
    (base, s)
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
    let mut tty_cache: HashMap<libc::dev_t, String> = HashMap::new();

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
        let (stat_char, stat) = freebsd_stat_info(kp);
        let has_tty = kp.ki_tdev != !0 && kp.ki_tdev != 0;
        let tdev = if has_tty { kp.ki_tdev as u64 } else { u64::MAX };
        let tty = if has_tty {
            resolve_bsd_tty(kp.ki_tdev as libc::dev_t, &mut tty_cache)
        } else {
            String::new()
        };
        out.push(ProcInfo {
            pid,
            ppid: kp.ki_ppid as i32,
            pgid: kp.ki_pgid as i32,
            sid: kp.ki_sid as i32,
            tpgid: kp.ki_tpgid as i32,
            tsid: kp.ki_tsid as i32,
            uid: kp.ki_uid as u32,
            ruid: kp.ki_ruid as u32,
            gid: kp.ki_rgid as u32,
            jid: kp.ki_jid as i32,
            nice: kp.ki_nice as i32,
            start_sec: kp.ki_start.tv_sec as i64,
            start_usec: kp.ki_start.tv_usec as i64,
            runtime_usec: kp.ki_runtime,
            vsize: kp.ki_size as u64,
            rss_pages: kp.ki_rssize as i64,
            stat_char,
            stat,
            has_tty,
            tdev,
            tty,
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
    fn proc_pidinfo(
        pid: libc::c_int,
        flavor: libc::c_int,
        arg: u64,
        buffer: *mut libc::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> libc::c_int;
}

/// Frozen 64-bit Darwin `struct kinfo_proc` size and field offsets
/// (`<sys/sysctl.h>` on both aarch64-apple-darwin and x86_64-apple-darwin).
#[cfg(target_os = "macos")]
mod darwin_kinfo {
    pub const SIZE: usize = 648;
    pub const OFF_START_SEC: usize = 0; // i64 (kp_proc.p_un.__p_starttime.tv_sec)
    pub const OFF_START_USEC: usize = 8; // i32 (kp_proc.p_un.__p_starttime.tv_usec)
    pub const OFF_P_STAT: usize = 36; // i8  (kp_proc.p_stat)
    pub const OFF_P_PID: usize = 40; // i32 (kp_proc.p_pid)
    pub const OFF_P_COMM: usize = 243; // [u8; 17] (kp_proc.p_comm)
    pub const LEN_P_COMM: usize = 17;
    pub const OFF_P_RUID: usize = 392; // u32 (kp_eproc.e_pcred.p_ruid)
    pub const OFF_P_RGID: usize = 400; // u32 (kp_eproc.e_pcred.p_rgid)
    pub const OFF_CR_UID: usize = 420; // u32 (kp_eproc.e_ucred.cr_uid)
    pub const OFF_E_PPID: usize = 560; // i32 (kp_eproc.e_ppid)
    pub const OFF_E_PGID: usize = 564; // i32 (kp_eproc.e_pgid)
    pub const OFF_E_TDEV: usize = 572; // u32 (kp_eproc.e_tdev)

    pub fn read_i32(rec: &[u8], off: usize) -> i32 {
        i32::from_ne_bytes(rec[off..off + 4].try_into().unwrap())
    }
    pub fn read_u32(rec: &[u8], off: usize) -> u32 {
        u32::from_ne_bytes(rec[off..off + 4].try_into().unwrap())
    }
    pub fn read_i64(rec: &[u8], off: usize) -> i64 {
        i64::from_ne_bytes(rec[off..off + 8].try_into().unwrap())
    }
}

#[cfg(target_os = "macos")]
fn fetch_proc_args_macos(pid: libc::pid_t, buf: &mut [u8]) -> Option<String> {
    let mut mib: [libc::c_int; 3] = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut len: libc::size_t = buf.len();
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr() as *mut libc::c_void,
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 || len < std::mem::size_of::<libc::c_int>() {
        return None;
    }
    let data = &buf[..len];
    let argc = libc::c_int::from_ne_bytes(data[..4].try_into().ok()?);
    if argc <= 0 {
        return None;
    }
    let mut pos = 4usize;
    // Skip exec_path (NUL-terminated)
    while pos < data.len() && data[pos] != 0 {
        pos += 1;
    }
    // Skip NUL padding between exec_path and argv[0]
    while pos < data.len() && data[pos] == 0 {
        pos += 1;
    }
    let mut parts: Vec<String> = Vec::with_capacity((argc as usize).min(64));
    for _ in 0..argc {
        if pos >= data.len() {
            break;
        }
        let start = pos;
        while pos < data.len() && data[pos] != 0 {
            pos += 1;
        }
        parts.push(String::from_utf8_lossy(&data[start..pos]).into_owned());
        if pos < data.len() {
            pos += 1;
        }
    }
    if parts.is_empty() || parts.iter().all(|s| s.is_empty()) {
        None
    } else {
        Some(parts.join(" "))
    }
}

#[cfg(target_os = "macos")]
pub fn list_processes(include_args: bool) -> io::Result<Vec<ProcInfo>> {
    // Use sysctl(CTL_KERN, KERN_PROC, KERN_PROC_ALL) so all processes
    // (including root / other users' processes, matching macOS /bin/ps) are visible.
    let mut mib: [libc::c_int; 3] = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
    let mut buf: Vec<u8> = Vec::new();
    let mut actual_len: libc::size_t = 0;

    for _ in 0..4 {
        let mut len: libc::size_t = 0;
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        let alloc_len = len + darwin_kinfo::SIZE * 32;
        buf.resize(alloc_len, 0);
        actual_len = alloc_len;
        let rc = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                buf.as_mut_ptr() as *mut libc::c_void,
                &mut actual_len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            break;
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ENOMEM) {
            return Err(err);
        }
    }

    let count = actual_len / darwin_kinfo::SIZE;
    let page_size = (unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).max(4096) as u64;
    let mut tb = MachTimebaseInfo { numer: 1, denom: 1 };
    unsafe {
        mach_timebase_info(&mut tb);
    }
    let numer = (tb.numer as u128).max(1);
    let denom = (tb.denom as u128).max(1);

    let mut args_buf = if include_args {
        let mut mib_argmax = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut argmax: libc::c_int = 0;
        let mut size = std::mem::size_of::<libc::c_int>();
        let rc = unsafe {
            libc::sysctl(
                mib_argmax.as_mut_ptr(),
                2,
                &mut argmax as *mut libc::c_int as *mut libc::c_void,
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        let cap = if rc == 0 && argmax > 0 {
            argmax as usize
        } else {
            262_144
        };
        vec![0u8; cap]
    } else {
        Vec::new()
    };

    let mut out = Vec::with_capacity(count);
    let mut tty_cache: HashMap<libc::dev_t, String> = HashMap::new();

    for idx in 0..count {
        let rec = &buf[idx * darwin_kinfo::SIZE..(idx + 1) * darwin_kinfo::SIZE];
        let pid = darwin_kinfo::read_i32(rec, darwin_kinfo::OFF_P_PID);
        if pid <= 0 {
            continue;
        }
        let ppid = darwin_kinfo::read_i32(rec, darwin_kinfo::OFF_E_PPID);
        let pgid = darwin_kinfo::read_i32(rec, darwin_kinfo::OFF_E_PGID);
        let uid = darwin_kinfo::read_u32(rec, darwin_kinfo::OFF_CR_UID);
        let ruid = darwin_kinfo::read_u32(rec, darwin_kinfo::OFF_P_RUID);
        let gid = darwin_kinfo::read_u32(rec, darwin_kinfo::OFF_P_RGID);
        let start_sec = darwin_kinfo::read_i64(rec, darwin_kinfo::OFF_START_SEC);
        let start_usec = darwin_kinfo::read_i32(rec, darwin_kinfo::OFF_START_USEC) as i64;
        let p_stat = rec[darwin_kinfo::OFF_P_STAT] as i8;
        let e_tdev = darwin_kinfo::read_u32(rec, darwin_kinfo::OFF_E_TDEV);

        // Prefer longer pbi_name (up to 32 bytes) when accessible, falling back to kp_proc.p_comm
        let mut bsdinfo: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let bsd_size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let got_bsd = unsafe {
            proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut bsdinfo as *mut libc::proc_bsdinfo as *mut libc::c_void,
                bsd_size,
            )
        };
        let comm = if got_bsd >= bsd_size && bsdinfo.pbi_name[0] != 0 {
            unsafe { CStr::from_ptr(bsdinfo.pbi_name.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        } else {
            let comm_bytes = &rec[darwin_kinfo::OFF_P_COMM..darwin_kinfo::OFF_P_COMM + darwin_kinfo::LEN_P_COMM];
            let nul = comm_bytes.iter().position(|&b| b == 0).unwrap_or(comm_bytes.len());
            String::from_utf8_lossy(&comm_bytes[..nul]).into_owned()
        };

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

        let args = if include_args {
            fetch_proc_args_macos(pid, &mut args_buf).unwrap_or_else(|| comm.clone())
        } else {
            comm.clone()
        };

        let stat_char = match p_stat {
            1 => 'I', // SIDL
            2 => {
                // SRUN
                if num_running > 0 {
                    'R'
                } else {
                    'S'
                }
            }
            3 => 'S', // SSLEEP
            4 => 'T', // SSTOP
            5 => 'Z', // SZOMB
            _ => '?',
        };
        let has_tty = e_tdev != u32::MAX && e_tdev != 0;
        let tty = if has_tty {
            resolve_bsd_tty(e_tdev as libc::dev_t, &mut tty_cache)
        } else {
            String::new()
        };
        let sid_raw = unsafe { libc::getsid(pid) };
        let sid = if sid_raw >= 0 { sid_raw as i32 } else { 0 };
        let stat = stat_char.to_string();
        let tdev = if has_tty { e_tdev as u64 } else { u64::MAX };
        out.push(ProcInfo {
            pid,
            ppid,
            pgid,
            sid,
            tpgid: 0,
            tsid: 0,
            uid,
            ruid,
            gid,
            jid: 0,
            nice: 0,
            start_sec,
            start_usec,
            runtime_usec,
            vsize,
            rss_pages,
            stat_char,
            stat,
            has_tty,
            tdev,
            tty,
            args,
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
        let tpgid = fields[5].parse::<i32>().unwrap_or(0);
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
        let has_tty = tty_nr != 0;
        let tty = if has_tty {
            let major = ((tty_nr as u32) >> 8) & 0xfff;
            let minor = ((tty_nr as u32) & 0xff) | (((tty_nr as u32) >> 12) & 0xfff00);
            match major {
                136..=143 => format!("pts/{minor}"),
                4 if minor < 64 => format!("tty{minor}"),
                4 => format!("ttyS{}", minor - 64),
                5 if minor == 1 => "console".to_string(),
                _ => format!("{major}:{minor}"),
            }
        } else {
            String::new()
        };
        let stat = stat_char.to_string();
        let tdev = if has_tty { tty_nr as u64 } else { u64::MAX };
        out.push(ProcInfo {
            pid,
            ppid,
            pgid,
            sid,
            tpgid,
            tsid: 0,
            uid,
            ruid,
            gid,
            jid: 0,
            nice: 0,
            start_sec: 0,
            start_usec: 0,
            runtime_usec: 0,
            vsize,
            rss_pages,
            stat_char,
            stat,
            has_tty,
            tdev,
            tty,
            comm,
            args,
        });
    }
    Ok(out)
}

pub use crate::signal::{SIGNAL_NAMES, parse_signal};
