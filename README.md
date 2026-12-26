# ROBUST

**English** | [日本語](README.ja.md)

**ROBUST** (*Rust-Only BSD USerland Toolkit* / *Rust One-binary BSD USerland Toolkit*)

A Pure-Rust, FreeBSD-compatible userland toolkit packaged as a single multicall binary (or individual standalone binaries), built for minimal FreeBSD Jails, rescue environments, and lightweight containers.

> **163 applets** implemented in Pure Rust (zero C/FFI build dependencies) — including **`rosh`** (a POSIX-compatible shell with zero-config completion), **47 commands with opt-in ROBUST extensions**, and **77 Capsicum-sandboxed commands** on FreeBSD. Tested with full FreeBSD 15.2 Jail boot (`/etc/rc`, `service`, `dbus`, `avahi-daemon`, SSH login).

## Highlights

- **Single Binary for Minimal Jails & Containers**
  Deploy a single binary plus symlinks (`robust --install --copy /path/to/jail/bin`) instead of a full base userland, minimizing footprint and attack surface.
- **Multicall & Standalone Builds**
  Build everything into one BusyBox-style `robust` binary, pick specific applets via Cargo feature flags, or compile individual crates (`cmd-cat`, `cmd-ls`, `cmd-rosh`, etc.).
- **FreeBSD-First Compatibility**
  Default behavior matches FreeBSD's base utilities (BSD flags such as `sed -i ''`, `date -v`, `stat -f`, `env -L`, `chflags`, FreeBSD `/etc/rc` & `sysrc` compatibility in `rosh`).
- **Opt-In Modern Extensions**
  Structured `--json` output, East Asian Width `--unicode` handling, `ps --tree`, `less --md` Pure-Rust Markdown viewer, and `rosh` interactive enhancements — all opt-in via long options so POSIX/BSD scripts are never broken.
- **FreeBSD Capsicum Sandboxing**
  On FreeBSD (`#[cfg(target_os = "freebsd")]`), 77 eligible applets automatically enter capability mode (`cap_enter(2)`).
- **Pure Rust & Easy Cross-Compilation**
  Zero C compiler dependencies make cross-compiling (e.g., `x86_64-unknown-freebsd` → `aarch64-unknown-freebsd` for Raspberry Pi) straightforward.

## Quick Start

### Build

```sh
# 1. Full multicall binary (all 163 applets)
cargo build --release -p robust-cli

# 2. Minimal custom multicall binary (e.g. only cat and ls)
cargo build --release -p robust-cli --no-default-features --features "cat,ls"

# 3. Single standalone binary (e.g. only cat)
cargo build --release -p cmd-cat

# 4. Cross-compile for FreeBSD/arm64 (from FreeBSD/amd64)
cargo build --release -p robust-cli --target aarch64-unknown-freebsd
```

### Install

```sh
# Install the binary under a prefix (e.g. ~/.local/bin)
cargo install --path crates/robust-cli --root ~/.local

# Generate relative symlinks for all enabled applets
~/.local/bin/robust --install ~/.local/bin

# Copy the binary and create symlinks into a Jail or rootfs
./target/release/robust --install --copy /path/to/jail/bin

# Overwrite existing symlinks
~/.local/bin/robust --install --force ~/.local/bin

# Safely remove symlinks pointing to robust
~/.local/bin/robust --uninstall ~/.local/bin
```

### Usage

```sh
# Inspect build info and available applets
robust --info
robust --list
robust --list --long --extensions
robust --list --json

# Run via subcommand dispatch
robust ls -l --json
robust less --md README.md

# Run via symlink (argv[0] dispatch)
ls -l
ps --tree
```

## Included Applets (163 Total)

| Category | Examples |
| :--- | :--- |
| **Shell** | `rosh` (also dispatches `sh`, `-sh`, `-rosh` for POSIX / login shell) |
| **File & Disk** | `ls`, `cp`, `mv`, `rm`, `mkdir`, `rmdir`, `ln`, `link`, `unlink`, `chmod`, `chown`, `chgrp`, `chflags`, `touch`, `truncate`, `mktemp`, `install`, `stat`, `readlink`, `du`, `df`, `find`, `dd`, `mkfifo`, `mknod`, `pax` |
| **Text & Stream** | `cat`, `head`, `tail`, `wc`, `grep`/`egrep`/`fgrep`, `sed`, `awk`, `diff`, `patch`, `sort`, `uniq`, `cut`, `paste`, `join`, `comm`, `tr`, `expand`, `unexpand`, `fold`, `fmt`, `col`, `colrm`, `rev`, `rs`, `nl`, `split`, `strings`, `tsort`, `look`, `vis`, `unvis`, `less`/`more` |
| **Archives & Compression** | `tar`, `gzip`/`gunzip`/`zcat`, `bzip2`/`bunzip2`/`bzcat`, `xz`/`unxz`/`xzcat`, `zstd`/`unzstd`/`zstdcat`, `compress`/`uncompress` |
| **Encoding & Hashing** | `base64`, `uuencode`, `uudecode`, `b64encode`, `b64decode`, `bintrans`, `md5`/`md5sum`, `sha1`/`sha1sum`, `sha224`/`sha224sum`, `sha256`/`sha256sum`, `sha384`/`sha384sum`, `sha512`/`sha512sum`, `cksum`, `sum`, `hexdump`/`hd`, `od` |
| **Process & System** | `ps`, `pgrep`, `pkill`, `kill`, `env`, `printenv`, `nice`, `nohup`, `timeout`, `time`, `sleep`, `xargs`, `id`, `whoami`, `groups`, `logname`, `uname`, `hostname`, `domainname`, `nproc`, `date`, `stty`, `logger`, `script`, `nc`, `nologin` |
| **Path & Utilities** | `pwd`, `realpath`, `basename`, `dirname`, `which`, `test`/`[`, `expr`, `bc`, `dc`, `factor`, `seq`, `printf`, `echo`, `yes`, `true`, `false`, `tee`, `cmp`, `cal`, `ncal`, `getopt` |

Run `robust --list --long` for the complete list with categories, Capsicum status, and extensions.

## Documentation

### User Documentation
- [Extension & `rosh` Command Reference (English)](docs/extensions-reference.md) — Complete guide to `robust` CLI flags, all 47 extended commands, `less --md`, and `rosh` shell features
- [拡張コマンド & `rosh` リファレンス (日本語)](docs/extensions-reference.ja.md)
- [Versioning Policy](docs/versioning.md) — Per-crate & driver versioning rules (`robust --list --version`)

### Design & Development Notes (Japanese)
- [docs/robust.md](docs/robust.md) — Project concept, design principles, and architecture
- [docs/command-scope.md](docs/command-scope.md) — FreeBSD `/usr/src` command classification
- [docs/roadmap.md](docs/roadmap.md) — Implementation roadmap and phase checklist
- [docs/extensions.md](docs/extensions.md) — Extension design policy and roadmap notes
- [docs/rosh-spec.md](docs/rosh-spec.md) — `rosh` shell specification
- [docs/rustee-spec.md](docs/rustee-spec.md) — `rustee` minimal console editor specification (planned)

## Future Roadmap

- **`rustee`** — Minimal Pure-Rust console text editor inspired by FreeBSD `ee` (with Markdown preview)
- **Linux & macOS support** — Cross-platform builds (including static `musl` on Linux) and CI testing
- **Windows support** — Portable subset build for Windows environments
- **Deeper compatibility testing** — FreeBSD ATF/Kyua test verification and edge-case refinement
- **Modular feature bundles & new extensions** — Category-based builds (`robust-text`, `robust-archive`, etc.) and additional opt-in extensions

## License

[BSD-2-Clause](https://opensource.org/license/bsd-2-clause)
