#[cfg(target_os = "freebsd")]
#[test]
fn capsicum_sandbox_blocks_ambient_filesystem_access() {
    use std::fs::File;
    use std::io::{self, Write};

    assert!(!robust_core::in_sandbox());
    // Before entering Capsicum, opening /dev/null succeeds.
    assert!(File::open("/dev/null").is_ok());

    robust_core::enter_sandbox().expect("enter_sandbox should succeed on FreeBSD");
    assert!(robust_core::in_sandbox());

    // After entering Capsicum, opening files by global path must fail with ECAPMODE (94).
    let err = File::open("/dev/null").expect_err("ambient open must fail in capability mode");
    assert_eq!(err.raw_os_error(), Some(94)); // ECAPMODE

    // Stdout remains usable after limit_stdio + cap_enter.
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "capsicum ok").expect("stdout should remain writable");
    stdout.flush().expect("stdout flush should succeed");
}

#[cfg(not(target_os = "freebsd"))]
#[test]
fn non_freebsd_sandbox_is_noop() {
    assert!(!robust_core::in_sandbox());
    robust_core::enter_sandbox().expect("enter_sandbox should be a no-op");
    assert!(!robust_core::in_sandbox());
}
