//! Common UNIX user/group lookup and caching utilities.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};

/// Look up a username by UID.
#[cfg(unix)]
pub fn uid_to_name(uid: u32) -> Option<String> {
    unsafe {
        let pw = libc::getpwuid(uid as libc::uid_t);
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            return Some(CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned());
        }
    }
    None
}

#[cfg(not(unix))]
pub fn uid_to_name(_uid: u32) -> Option<String> {
    None
}

/// Look up a group name by GID.
#[cfg(unix)]
pub fn gid_to_name(gid: u32) -> Option<String> {
    unsafe {
        let gr = libc::getgrgid(gid as libc::gid_t);
        if !gr.is_null() && !(*gr).gr_name.is_null() {
            return Some(CStr::from_ptr((*gr).gr_name).to_string_lossy().into_owned());
        }
    }
    None
}

#[cfg(not(unix))]
pub fn gid_to_name(_gid: u32) -> Option<String> {
    None
}

/// Return username for `uid`, falling back to decimal UID string.
pub fn uid_name(uid: u32) -> String {
    uid_to_name(uid).unwrap_or_else(|| uid.to_string())
}

/// Return group name for `gid`, falling back to decimal GID string.
pub fn gid_name(gid: u32) -> String {
    gid_to_name(gid).unwrap_or_else(|| gid.to_string())
}

/// Cached UID-to-name lookup.
pub fn uid_name_cached(uid: u32, cache: &mut HashMap<u32, String>) -> String {
    if let Some(s) = cache.get(&uid) {
        return s.clone();
    }
    let name = uid_name(uid);
    cache.insert(uid, name.clone());
    name
}

/// Cached GID-to-name lookup.
pub fn gid_name_cached(gid: u32, cache: &mut HashMap<u32, String>) -> String {
    if let Some(s) = cache.get(&gid) {
        return s.clone();
    }
    let name = gid_name(gid);
    cache.insert(gid, name.clone());
    name
}

/// Resolve a username or numeric UID string to a UID.
#[cfg(unix)]
pub fn resolve_uid(spec: &str) -> Result<u32, String> {
    if let Ok(u) = spec.parse::<u32>() {
        return Ok(u);
    }
    let c = CString::new(spec).map_err(|_| format!("invalid user: {spec}"))?;
    let pw = unsafe { libc::getpwnam(c.as_ptr()) };
    if pw.is_null() {
        Err(format!("unknown user: {spec}"))
    } else {
        Ok(unsafe { (*pw).pw_uid })
    }
}

#[cfg(not(unix))]
pub fn resolve_uid(spec: &str) -> Result<u32, String> {
    spec.parse::<u32>()
        .map_err(|_| format!("unknown user: {spec}"))
}

/// Resolve a group name or numeric GID string to a GID.
#[cfg(unix)]
pub fn resolve_gid(spec: &str) -> Result<u32, String> {
    if let Ok(g) = spec.parse::<u32>() {
        return Ok(g);
    }
    let c = CString::new(spec).map_err(|_| format!("invalid group: {spec}"))?;
    let gr = unsafe { libc::getgrnam(c.as_ptr()) };
    if gr.is_null() {
        Err(format!("unknown group: {spec}"))
    } else {
        Ok(unsafe { (*gr).gr_gid })
    }
}

#[cfg(not(unix))]
pub fn resolve_gid(spec: &str) -> Result<u32, String> {
    spec.parse::<u32>()
        .map_err(|_| format!("unknown group: {spec}"))
}

/// Resolve a comma- or whitespace-separated list of usernames/UIDs.
pub fn resolve_uid_list(spec: &str) -> Result<HashSet<u32>, String> {
    let mut set = HashSet::new();
    for tok in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        set.insert(resolve_uid(tok)?);
    }
    Ok(set)
}

/// Resolve a comma- or whitespace-separated list of group names/GIDs.
pub fn resolve_gid_list(spec: &str) -> Result<HashSet<u32>, String> {
    let mut set = HashSet::new();
    for tok in spec.split([',', ' ']).filter(|s| !s.is_empty()) {
        set.insert(resolve_gid(tok)?);
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_numeric_ids() {
        assert_eq!(resolve_uid("0"), Ok(0));
        assert_eq!(resolve_gid("0"), Ok(0));
        assert_eq!(resolve_uid_list("0,1").unwrap().len(), 2);
        assert_eq!(resolve_gid_list("0 1").unwrap().len(), 2);
    }
}
