# FreeBSD Compatibility List

**English** | [日本語](compatibility.ja.md)

This document summarizes ROBUST's compatibility status against FreeBSD base utilities (FreeBSD 15.x), including **known differences, intentional omissions, and architectural tradeoffs**.

---

## 1. FreeBSD Official Kyua Test Suite Summary

Verified against FreeBSD 15.x official ATF/Kyua test suites (`/usr/tests`):

| Test Suite | Covered Commands | Result | Notes |
| :--- | :---: | :---: | :--- |
| `/usr/tests/bin` (excl. `sh`) | 20 | **235 / 236 PASS** | 37 skipped (root / `gdate` / sparse FS). The single failure is `chmod:v_flag`, where FreeBSD's test expects a historical FreeBSD bug that ROBUST does not reproduce. |
| `/usr/tests/usr.bin` | 51 (incl. `unzip`) | **50 / 51 full PASS** | `tar` passes 38/76 (all core tar features pass; remaining failures are libarchive-specific non-tar formats & external codecs). `awk` (52/52), `diff` (32/32), `grep` (59/59), `ncal` (89/89), `sed` (18/18), `sort` (46/46), `unzip` (31/31), etc. are 100% PASS. |
| `/usr/tests/sbin/md5` | 1 | **219 / 282 PASS** | BSD mode passes; some GNU `*sum` (`-b`/`-c`) edge cases and `-x` self-test are not yet implemented. |
| `/usr/tests/usr.sbin/chown` | 1 | 7 skipped | All tests require root privileges. |
| FreeBSD 15.2 Full Jail Boot | All | **PASS** | Automated CI verifies `/etc/rc`, `service`, `sysrc`, `dbus`, `avahi-daemon`, and SSH login inside a fully ROBUST-replaced Jail. |

---

## 2. Structural & Architectural Differences

### 2.1 Multicall Binary Behavior
When deployed as a single multicall binary (`robust` + symlinks), a few differences exist compared to separate binaries (none occur when building standalone crates via `cargo build -p cmd-<name>`):

- **Process `comm` name**: `ps -o comm` may display `robust` instead of the symlinked applet name (affects `/usr/tests/usr.bin/yes` `argv` test).
- **Comparing command binaries**: Comparing two command binaries such as ``diff `which diff` `which ls` `` reports them as identical because both symlinks point to the same `robust` binary (affects `/usr/tests/usr.bin/diff` `label` test; passes 1/1 with standalone `diff`).

### 2.2 Non-FreeBSD Platforms (Linux / macOS)
- **Capsicum Sandboxing**: `cap_enter(2)` is enabled only on FreeBSD (`#[cfg(target_os = "freebsd")]`); on Linux/macOS it is a no-op.
- **FreeBSD-specific syscalls/fields**: `chflags`, `ls -lo` file flags, and `ps -J` Jail IDs are FreeBSD-specific and follow host OS capabilities elsewhere.

---

## 3. Per-Command Known Differences & Omissions

### `tar` (`/usr/tests/usr.bin/tar`: 38/76 PASS)
Standard tar archive creation, extraction, listing, append/update (`-c/-x/-t/-r/-u`), compression (`gzip`, `bzip2`, `xz`, `zstd`, `compress` `.Z`), and core options (`-C`, `-T`, `-X`, `--exclude`, `--exclude-vcs`, `--strip-components`, `-H/-L/-h`, `-P`, `-O`, `-k`, `-U`, `-n`, `-q`, `-i`, `-b`, `--newer-than`, `--older-than`, `--safe-writes`, etc.) are compatible. The following libarchive-specific / non-tar features are out of scope:

| Category | Unimplemented / Different | Practical Impact & Policy |
| :--- | :--- | :--- |
| Non-tar archive formats | `mtree`, `cpio` (`newc`), `zip` / encrypted `zip` (`--passphrase`) | Low (use ROBUST's dedicated `unzip` applet for ZIP extraction) |
| External / exotic codecs | `grzip`, `lrzip`, `lzip`, `lz4`, `lzma`, `lzop`, `uuencode`/`b64encode` filters | Low (standard `gz`/`bz2`/`xz`/`zst`/`Z` are supported) |
| BSD extended metadata | POSIX ACLs (`--acls`), extended attributes (`--xattrs`), file flags (`--fflags`, `--nodump`) | Medium (not needed for typical tarballs; use native `bsdtar` if required) |
| Advanced features | `@archive` archive-to-archive copy syntax, `-s` regex transforms on hardlink targets, natural-language `--mtime` dates | Low (epoch `--mtime` is supported) |
| Branding strings | `--help` / `--version` identify as `tar (ROBUST)` rather than `bsdtar` | None (intentional) |

### `rosh` / `sh` (POSIX Shell)
FreeBSD `/etc/rc`, `service`, `sysrc`, and standard POSIX shell scripts run reliably.
- Obscure `ash`-specific corner cases in `/usr/tests/bin/sh` (certain `alias` expansion edge cases, rare `set -o` flags, non-interactive job-control quirks) are intentionally not pursued for 100% bug-for-bug parity.

### `md5` / `sha1` / `sha256` / `sha512` (`/usr/tests/sbin/md5`: 219/282 PASS)
- BSD-style digest output and verification work as expected.
- GNU `*sum` (`-b` / `-c`) edge cases and `-x` built-in self-tests are not yet implemented (candidate for future improvement).

### `ps`
- FreeBSD process listing, `TT`, `STAT`, `-o` format specs, and `-J` Jail filtering are supported.
- `--libxo` (use ROBUST's `--json` instead) and `-M core` / `-N system` (kernel crash dump inspection) are out of scope.

### `sort`
- Passes **46/46** FreeBSD Kyua tests (including locale `-M`, arbitrary-precision `-n`, raw-byte `-d/-f/-i`, obsolete `+POS1 [-POS2]`).
- Sorting is performed in memory; `-T dir` and `-S size` are accepted for compatibility, but external disk merge-sorting for inputs exceeding RAM is not implemented.

### `diff`
- Passes **32/32** FreeBSD Kyua tests (Unified, Context, Normal, Ed, RCS, Ifdef, Side-by-Side, Group-Format, `-p` function headings, nanosecond timestamps, directory loop detection).
- `-l` (`pr` pagination) and `-A algo` are accepted for compatibility; Myers O(ND) is always used directly.

### `grep` / `egrep` / `fgrep` / `rgrep`
- Passes **59/59** FreeBSD Kyua tests.
- Uses Rust's linear-time `regex` engine (with BRE→ERE translation); complex regex backreferences (`\1`, etc.) may differ from POSIX backtracking regex engines.

### `rustee` / `rowatch` / `unzip` (ROBUST Extensions & Replacements)
- **`rustee`**: Minimal console editor with Markdown preview replacing `ee`; keybindings are intentionally modernized rather than keystroke-identical to `ee`.
- **`rowatch`**: Periodic command runner inspired by Linux `procps` `watch`; named `rowatch` to avoid conflicting with FreeBSD's native `watch(8)` TTY snooping utility.
- **`unzip`**: Passes **31/31** FreeBSD Kyua `unzip` tests and adds automatic Shift_JIS (CP932) → UTF-8 decoding for Windows-created ZIP archives.

---

## 4. Assessment Summary

| Priority | Items | Policy |
| :--- | :--- | :--- |
| **Keep as-is (Intentional / Out of Scope)** | Multicall `comm` / binary-diff behavior, `tar` non-tar formats & exotic codecs & `bsdtar` branding, `ps --libxo` / `-M/-N`, `chmod:v_flag` (FreeBSD bug expectation) | Documented here; no change planned |
| **Low Priority (Negligible Practical Impact)** | `sort` external disk merge, `diff -l` pagination, obscure `ash` corner cases in `rosh`, `tar` ACL/xattr/fflags | Revisit only if real-world workflows need them |
| **Future Improvement Candidates** | `md5`/`sha*sum` GNU `-c`/`-b` parity & `-x` self-test, `tar` `-s` hardlink transform & `@archive` | Good candidates for future PRs |
