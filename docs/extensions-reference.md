# ROBUST Extension, `rosh`, `rustee` & `bsddialog` Reference

**English** | [日本語](extensions-reference.ja.md)

By default, every ROBUST applet aims for full compatibility with FreeBSD's base utilities. Modern enhancements are provided as **opt-in long options** (so existing POSIX/BSD scripts are never affected). Any extended applet supports `--help` to display its standard `usage:` followed by a `ROBUST extensions:` section.

---

## 1. `robust` Multicall Driver Options

When invoked directly as `robust`, the driver provides built-in management and inspection subcommands:

| Option | Description |
| :--- | :--- |
| `robust -h`, `--help` | Show driver usage and options |
| `robust -v`, `--version` | Print ROBUST version |
| `robust --info [--json]` | Display build target, Capsicum status, and applet counts (human-readable or JSON) |
| `robust --list [-l\|--long] [-v\|--version] [--json] [--extensions]` | List compiled applets. `-l`/`--long` adds version, category, Capsicum status, and extensions; `-v`/`--version` shows per-crate versions; `--extensions` filters to applets with ROBUST extensions; `--json` outputs structured JSON |
| `robust --install [--copy] [--force] [--prefix <pfx>] [--only <list>] <dir> [applet[=alias] ...]` | Install applets into `<dir>`. `--copy` copies the `robust` binary first; `--force` overwrites existing entries; `--prefix <pfx>` prepends a prefix (e.g. `--prefix ro` for `roless`, `rosort`); `--only` and `applet=alias` install selected applets with custom names (`ro<name>` uses zero-overhead native symlinks, other aliases auto-generate minimal `exec` wrappers) |
| `robust --uninstall [--prefix <pfx>] <dir> [name ...]` | Safely remove ROBUST-managed symlinks and exec wrappers from `<dir>` |
| `robust <applet> [args...]` | Run `<applet>` directly without a symlink |

---

## 2. Structured JSON Output (`--json`)

Available on **34 applets** for machine-readable output without external dependencies:

| Commands | Description & Example |
| :--- | :--- |
| `ls`, `stat`, `du`, `df`, `find` | File listings, metadata, disk usage, filesystem mounts, and search results (`ls -la --json`, `df -h --json`, `find /etc -name '*.conf' --json`) |
| `ps`, `pgrep`, `printenv` | Process tables, matching PIDs, and environment variables (`ps aux --json`, `pgrep -l sshd --json`, `printenv --json`) |
| `uname`, `uptime`, `hostname`, `nproc`, `id`, `date` | Kernel/uptime/loadavg/host/CPU/identity/timestamp metadata (`uname -a --json`, `uptime --json`, `id --json`, `date --json`) |
| `wc`, `uniq`, `grep`, `egrep`, `fgrep`, `diff`, `tsort` | Line/word/byte counts, frequency counts, match objects, diff hunks, and topological sort + cycle reports (`wc --json *.rs`, `grep --json TODO src/`, `diff -u --json a b`) |
| `md5`, `md5sum`, `sha1`, `sha1sum`, `sha224`, `sha224sum`, `sha256`, `sha256sum`, `sha384`, `sha384sum`, `sha512`, `sha512sum` | Digest results as JSON array (`sha256 --json file.tar.gz`) |
| `which` | Command resolution results (`which --json ls sed`) |

---

## 3. Text & Unicode Extensions

| Command | Options | Description |
| :--- | :--- | :--- |
| `less`, `more` | `--md`, `--markdown[=always\|auto\|never]` | **Pure-Rust Markdown renderer** inside the pager. Renders headings, fenced code blocks, quotes, task lists, inline emphasis/code, and East Asian Width-aware Unicode box-drawing tables with terminal-width wrapping. With `--markdown=auto`, activates automatically for `.md`/`.markdown` files. |
| `cat` | `--color[=auto\|always\|never]` | Colorizes non-printing characters (`-v`), line endings (`-E`), and tabs (`-T`/`-A`). |
| `head`, `tail` | `--color[=auto\|always\|never]` | Colorizes `==> filename <==` headers when displaying multiple files. |
| `fold` | `--unicode` | Wraps lines using East Asian Width (full-width characters count as width 2). |
| `colrm` | `--unicode` | Removes column ranges using East Asian Width (width 2 for full-width characters). |
| `expand`, `unexpand` | `--unicode` | Expands/unexpands tabs using East Asian Width column positions. |
| `rev` | `--grapheme` | Reverses lines by UTF-8 grapheme clusters so emoji ZWJ sequences and combining marks stay intact. |
| `cut` | `--complement`, `--output-delimiter=<str>` | Selects the complement of specified fields/bytes/chars, or overrides the output field delimiter. |
| `tsort` | `--unicode`, `--json`, `--dot`, `--mermaid` | Supports Unicode whitespace delimiters (e.g. `U+3000`), JSON output with cycle diagnostics, Graphviz DOT (`--dot`), and Mermaid `flowchart TD` (`--mermaid`) output. |

---

## 4. Process, Path & Utility Extensions

| Command | Options | Description |
| :--- | :--- | :--- |
| `ps` | `--tree`, `--json` | Displays process hierarchy as an ASCII/Unicode tree (`ps --tree`, `ps aux --tree`). |
| `printenv` | `--sort`, `--json` | Prints environment variables sorted alphabetically by key (`printenv --sort`). |
| `which` | `--resolve`, `--json` | Resolves symlinks and displays the canonical target path alongside the match (`which --resolve ls`). |
| `realpath` | `--relative-to=<dir>` | Computes the relative path from `<dir>` (`realpath --relative-to=/etc /var/log/messages`). |
| `sleep` | `--until <HH:MM\|ISO8601>` | Sleeps until a specific wall-clock time (e.g. `sleep --until 08:30` or `sleep --until 2026-12-26T15:00:00`). |
| `unzip` | `-O`, `--encoding <enc>` | Automatically decodes non-UTF-8 Windows Shift_JIS (CP932) filenames to UTF-8 during listing/extraction (or uses an explicitly specified charset via `-O`), with built-in Zip Slip protection. |
| `rowatch` | `-n`, `-d`, `-t`, `-e`, `-g`, `-x` | ROBUST original command inspired by Linux `procps` `watch(1)` (named `rowatch` to avoid colliding with FreeBSD's `/usr/sbin/watch` tty snoop utility). Runs a command periodically in a flicker-free alternate screen with optional diff highlighting (`-d`). |
| `envsubst` | `-v`, `--variables` | Substitutes `$VAR` / `${VAR}` from environment variables with optional variable filter list. |
| `clear` | `-x` | Clears the terminal screen (`-x` preserves scrollback buffer). |

> Note: `--color` on `ls`, `grep`/`egrep`/`fgrep`, and `diff` is part of FreeBSD's standard options and is supported natively as standard behavior.

---

## 5. `rosh` — ROBUST Shell

`rosh` is a POSIX-compatible shell built directly into `robust`. It also handles invocation via `sh`, `-sh`, and `-rosh` so it can serve as `/bin/sh` and a login shell inside minimal FreeBSD Jails.

### Key Features

- **POSIX & FreeBSD Script Compatibility**: Supports pipelines, redirections, heredocs (`<<`, `<<-`, `<<<`), `$'...'` ANSI-C quoting, arithmetic `$((...))`, parameter expansions, `case` (`;;` and `;&` fallthrough), `getopts`, `local -`, `set -o`/`+o`, `setvar`, `alias`/`unalias`, `fc -l`, and built-in POSIX/FreeBSD `test`/`[`.
- **Built-in ROBUST Applet Integration**: When running inside the `robust` multicall binary, `rosh` can invoke ROBUST applets directly without spawning an external binary lookup.
  - Controlled via `ROSH_PREFER_BUILTIN` (`1` = prefer built-in applets, `0` = prefer `$PATH`).
  - Defaults to `1` when invoked as `rosh`, and `0` when invoked in POSIX `sh` mode (`/bin/sh`).
  - Use `builtin <cmd>` to explicitly run a shell builtin or ROBUST applet, or `command <cmd>` to bypass aliases/functions.
- **Zero-Config `Tab` Completion**: Interactive mode automatically completes shell builtins, ROBUST applets, `$PATH` executables, file paths, `$VAR` names, and `--` extension flags for ROBUST applets with zero external configuration.
- **Interactive Line Editor & History**: Pure-Rust `termios` line editor with arrow keys, Emacs keybindings (`Ctrl-A`/`E`/`K`/`U`/`W`/`L`), `Ctrl-R` incremental reverse history search, and persistent history (`ROSH_HISTFILE`, default `~/.rosh_history`; `ROSH_HISTSIZE`, default `2000`).
- **zsh-style `=cmd` Equals Expansion**: Unquoted `=cmd` expands to the full path of `cmd` in `$PATH` (e.g. `ls -l =ls`, `echo =sh`, `p==cat`). Automatically disabled in non-interactive `/bin/sh` mode so POSIX system scripts are never affected.
- **`PS1` Prompt Escapes**: Supports `\u` (user), `\h` / `\H` (hostname), `\w` / `\W` (working directory with `~` abbreviation), `\$` (`#` for root, `$` otherwise), `\n`, `\r`, `\e`, `\\`, and `\[`/`\]`.
- **Startup & Logout Files**:
  - Login shell (`rosh -l` / `rosh --login` / `-rosh`): `~/.rosh_profile`, `~/.rologin`, or `~/.profile`
  - Interactive shell: `~/.roshrc` (and `$ENV` when set, e.g. FreeBSD's `~/.shrc`)
  - Login exit: `~/.rosh_logout`
- **Job Control**: Background jobs (`&`), `jobs`, `fg`, `bg`, and `wait`.

### Example Usage

```sh
# Start interactive rosh
rosh

# Run a one-liner or script
rosh -c 'echo =ls; alias ll="ls -l"; ll /etc'

# Check syntax without executing
rosh -n /etc/rc
```

---

## 6. `rustee` — ROBUST Minimal Console Editor

`rustee` is a zero-dependency Pure-Rust console text editor inspired by FreeBSD `ee`, featuring UTF-8 / East Asian Width support, LF/CRLF preservation, atomic save, multi-step Undo, and live Markdown preview (sharing `less --md`'s renderer).

### Options

`rustee [+line] [-r | --readonly] [-n | --linenum] [-t width] [--help] [--version] [file]`

### Keybindings

| Key | Action |
| :--- | :--- |
| `Esc` | Open `ee`-style modal menu (`1. Leave editor`, `2. Save`, `3. Save as...`, `4. Open file...`, `5. Markdown preview`, `6. Toggle line numbers`, `7. Help`, `8. Cancel`). `Esc` → `Enter` exits immediately. |
| `Shift+Arrows` / `Ctrl-Space` | Select text (reverse-video highlight; `Ctrl-Space` toggles mark mode on terminals without Shift+Arrows) |
| `Ctrl-C` / `Ctrl-X` / `Ctrl-V` | Copy / Cut (selection or current line) / Paste |
| `Ctrl-S` / `Ctrl-U` | Save / Undo (up to 128 levels; `Ctrl-Z` is intentionally unassigned to avoid shell suspend conflicts) |
| `Ctrl-F` (`Ctrl-N`) / `Ctrl-R` / `Ctrl-G` | Find (Find next) / Interactive Replace (`y`/`n`/`a`/`q`) / Go to line |
| `Ctrl-P` / `F5` | Toggle live Markdown preview |
| `Alt-N` / `Ctrl-L` | Toggle line-number gutter / Redraw screen |

---

## 7. `bsddialog` / `dialog` & Compile-Time Script Bundling

`bsddialog` (also dispatched as `dialog`) implements FreeBSD-compatible TUI dialogs in Pure Rust:
- **Widgets**: `--msgbox`, `--yesno`, `--infobox`, `--inputbox`, `--passwordbox` (`--insecure`), `--menu`, `--radiolist`, `--checklist`, `--gauge` (live stdin percentage + `XXX` text blocks), `--textbox`, `--pause`
- **Common flags**: `--title`, `--backtitle`, `--hline`, custom button labels, `--default-no`, `--default-item`, `--stdout` / `--stderr` / `--output-fd`, `--separate-output`, `--quoted`, `--ascii-lines`, `--theme 3d|blackwhite`, `--and-dialog` chaining, `--print-maxsize`

Combined with `rosh` and **compile-time script embedding** (`ROBUST_EMBED_SCRIPT`), you can compile any shell + `bsddialog` script into a single self-contained, auditable executable binary:

```sh
# Build a single-binary TUI app with auto-detected applets
sh scripts/robust-builder.sh bundle examples/hello-tui.sh -o dist/hello-tui --auto

# Audit the embedded script without executing it
./dist/hello-tui --robust-inspect
```

See [docs/bundling-and-profiles.md](bundling-and-profiles.md) for genre profiles, the interactive TUI builder (`scripts/robust-builder.sh`), and distribution packaging.
