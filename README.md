# ROBUST

**English** | [日本語](README.ja.md)

**ROBUST** (*Rust-Only BSD USerland Toolkit* / *Rust One-binary BSD USerland Toolkit*)

A Pure-Rust, FreeBSD-compatible userland toolkit packaged as a single multicall binary (or individual standalone binaries), built for minimal FreeBSD Jails, rescue environments, and lightweight containers.

> **172 applets** implemented in Pure Rust (zero C/FFI build dependencies) — including **`rosh`** (a POSIX-compatible shell with zero-config completion), **`rustee`** (a minimal console text editor with Markdown preview), **`bsddialog`/`dialog`** (a Pure-Rust TUI dialog utility), **`unzip`** (with automatic Windows Shift_JIS filename decoding), **51 commands with opt-in ROBUST extensions**, and **79 Capsicum-sandboxed commands** on FreeBSD. Tested with full FreeBSD 15.2 Jail boot (`/etc/rc`, `service`, `dbus`, `avahi-daemon`, SSH login) and automated FreeBSD 15 VM + Jail CI.

## Highlights

- **Single Binary for Minimal Jails & Containers**
  Deploy a single binary plus symlinks (`robust --install --copy /path/to/jail/bin`) instead of a full base userland, minimizing footprint and attack surface.
- **Multicall, Genre Profiles, Standalone & Script Bundling**
  Build everything into one BusyBox-style `robust` binary, pick genre profiles (`profile-core`, `profile-text`, `profile-tui`, etc.) or individual crates via Cargo features / the interactive `bsddialog` builder (`scripts/robust-builder.sh`), or compile-time embed a shell script + `rosh` + `bsddialog` into a single auditable standalone binary (`ROBUST_EMBED_SCRIPT`).
- **FreeBSD-First Compatibility**
  Default behavior matches FreeBSD's base utilities (BSD flags such as `sed -i ''`, `date -v`, `stat -f`, `env -L`, `chflags`, FreeBSD `/etc/rc` & `sysrc` compatibility in `rosh`).
- **Opt-In Modern Extensions**
  Structured `--json` output, East Asian Width `--unicode` handling, `ps --tree`, `less --md` Pure-Rust Markdown viewer, and `rosh` interactive enhancements — all opt-in via long options so POSIX/BSD scripts are never broken.
- **FreeBSD Capsicum Sandboxing**
  On FreeBSD (`#[cfg(target_os = "freebsd")]`), 79 eligible applets automatically enter capability mode (`cap_enter(2)`).
- **Pure Rust & Easy Cross-Compilation**
  Zero C compiler dependencies make cross-compiling (e.g., `x86_64-unknown-freebsd` → `aarch64-unknown-freebsd` for Raspberry Pi) straightforward.

## Quick Start

### Build

```sh
# 1. Full multicall binary (all 172 applets)
cargo build --release -p robust-cli

# 2. Genre-based or interactive TUI custom build (uses ROBUST's own bsddialog)
sh scripts/robust-builder.sh
sh scripts/robust-builder.sh profile tui -o dist/robust-tui

# 3. Minimal custom multicall binary (e.g. only cat and ls)
cargo build --release -p robust-cli --no-default-features --features "cat,ls"

# 4. Bundle a shell script + rosh + bsddialog into a single standalone binary
sh scripts/robust-builder.sh bundle examples/hello-tui.sh -o dist/hello-tui --auto

# 5. Single standalone binary (e.g. only cat)
cargo build --release -p cmd-cat

# 6. Cross-compile for FreeBSD/arm64 (from FreeBSD/amd64)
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

# Install all applets with an `ro` prefix (roless, rosort, ...) to avoid colliding with base utilities
~/.local/bin/robust --install --prefix ro ~/.local/bin

# Install selected applets with custom aliases (`ro<name>` uses native symlinks; other names generate minimal exec wrappers)
~/.local/bin/robust --install ~/.local/bin less=roless sort=rosort less=mdview

# Safely remove symlinks and wrappers managed by robust
~/.local/bin/robust --uninstall ~/.local/bin
```

### Usage

```sh
# Inspect build info and available applets
robust --info
robust --list
robust --list --version
robust --list --long --extensions
robust --list --json

# Run via subcommand dispatch
robust ls -l --json
robust less --md README.md
robust rustee README.md
robust bsddialog --title "Hello" --msgbox "Welcome to ROBUST!" 0 0

# Run via symlink (argv[0] dispatch)
ls -l
ps --tree
```

## Included Applets (172 Total)

| Category | Examples |
| :--- | :--- |
| **Shell & TUI** | `rosh` (`sh`, `-sh`, `-rosh` for POSIX / login shell), `rustee` (minimal console editor with Markdown preview), `bsddialog`/`dialog` (FreeBSD-compatible TUI dialogs), `less`/`more` (with `--md` Markdown viewer), `rowatch` (Linux `procps` `watch`-inspired periodic runner), `clear` |
| **File & Disk** | `ls`, `cp`, `mv`, `rm`, `mkdir`, `rmdir`, `ln`, `link`, `unlink`, `chmod`, `chown`, `chgrp`, `chflags`, `touch`, `truncate`, `mktemp`, `install`, `stat`, `readlink`, `du`, `df`, `find`, `dd`, `mkfifo`, `mknod`, `pax` |
| **Text & Stream** | `cat`, `head`, `tail`, `wc`, `grep`/`egrep`/`fgrep`, `sed`, `awk`, `diff`, `patch`, `sort`, `uniq`, `cut`, `paste`, `join`, `comm`, `tr`, `expand`, `unexpand`, `fold`, `fmt`, `col`, `colrm`, `rev`, `rs`, `nl`, `split`, `strings`, `tsort`, `look`, `vis`, `unvis`, `envsubst`, `less`/`more` |
| **Archives & Compression** | `tar`, `unzip` (with automatic Windows Shift_JIS/CP932 UTF-8 decoding), `gzip`/`gunzip`/`zcat`, `bzip2`/`bunzip2`/`bzcat`, `xz`/`unxz`/`xzcat`, `zstd`/`unzstd`/`zstdcat`, `compress`/`uncompress` |
| **Encoding & Hashing** | `base64`, `uuencode`, `uudecode`, `b64encode`, `b64decode`, `bintrans`, `md5`/`md5sum`, `sha1`/`sha1sum`, `sha224`/`sha224sum`, `sha256`/`sha256sum`, `sha384`/`sha384sum`, `sha512`/`sha512sum`, `cksum`, `sum`, `hexdump`/`hd`, `od` |
| **Process & System** | `ps`, `pgrep`, `pkill`, `kill`, `env`, `printenv`, `nice`, `nohup`, `timeout`, `time`, `sleep`, `rowatch`, `xargs`, `id`, `whoami`, `groups`, `logname`, `uname`, `uptime`, `hostname`, `domainname`, `nproc`, `date`, `stty`, `clear`, `logger`, `script`, `nc`, `nologin` |
| **Path & Utilities** | `pwd`, `realpath`, `basename`, `dirname`, `which`, `test`/`[`, `expr`, `bc`, `dc`, `factor`, `seq`, `printf`, `echo`, `yes`, `true`, `false`, `tee`, `cmp`, `cal`, `ncal`, `getopt` |

Run `robust --list --long` for the complete list with categories, Capsicum status, and extensions.

## Documentation

### User Documentation
- [FreeBSD Compatibility List (English)](docs/compatibility.md) / [互換性リスト (日本語)](docs/compatibility.ja.md) — Kyua test suite results, known differences from FreeBSD base utilities, and intentional omissions
- [Extension, `rosh`, `rustee` & `bsddialog` Reference (English)](docs/extensions-reference.md) — Complete guide to `robust` CLI flags, all 51 extended commands, `less --md`, `rosh`, `rustee`, and `bsddialog`
- [拡張コマンド & `rosh` / `rustee` / `bsddialog` リファレンス (日本語)](docs/extensions-reference.ja.md)
- [Genre Profiles, TUI Builder & Script Bundling Guide (日本語)](docs/bundling-and-profiles.md) — Category builds, custom checklist builds, compile-time script embedding, and distribution packaging
- [Versioning Policy](docs/versioning.md) — Per-crate & driver versioning rules (`robust --list --version`)

### Design & Development Notes (Japanese)
- [docs/robust.md](docs/robust.md) — Project concept, design principles, and architecture
- [docs/command-scope.md](docs/command-scope.md) — FreeBSD `/usr/src` command classification
- [docs/roadmap.md](docs/roadmap.md) — Implementation roadmap and phase checklist
- [docs/extensions.md](docs/extensions.md) — Extension design policy and roadmap notes
- [docs/rosh-spec.md](docs/rosh-spec.md) — `rosh` shell specification
- [docs/rustee-spec.md](docs/rustee-spec.md) — `rustee` minimal console editor specification

## Future Roadmap

- **Linux & macOS support** — Cross-platform builds (including static `musl` on Linux) and CI testing
- **Windows support** — Portable subset build for Windows environments
- **Deeper compatibility testing** — FreeBSD ATF/Kyua test verification and edge-case refinement
- **Additional opt-in extensions & utilities** — Useful extensions and lightweight utilities (e.g. `tree`, `jq`-lite, `sponge`) as needed

## License

[BSD-2-Clause](https://opensource.org/license/bsd-2-clause)
