# ROBUST コマンド移植スコープと初期実装リスト

`/usr/src`（FreeBSD 本家ソース）の実コード・`Makefile`・`tests/` の有無を確認した上で、移植スコープの 3 分類と初期実装ロードマップを整理したドキュメント。

## 1. `/usr/src` 実コード調査で判明した主なポイント

1. **実体コマンドの統合（マルチコール / 共有ソース）**
   * `base64` / `uuencode` / `uudecode` → `/usr/src/usr.bin/bintrans` に統合（1,144 LOC, ATF テストあり）
   * `md5` / `sha256` / `sha512` 等 → `/usr/src/sbin/md5` に統合（1,073 LOC, Capsicum + Casper, ATF テストあり）
   * `chown` / `chgrp` → `/usr/src/usr.sbin/chown` に統合（314 LOC, ATF テストあり）
   * `ln` / `link` → `/usr/src/bin/ln`、`rm` / `unlink` → `/usr/src/bin/rm` に統合
   * `install` のソースディレクトリは `/usr/src/usr.bin/xinstall`、`bc` は `/usr/src/usr.bin/gh-bc`
2. **FreeBSD 固有 API の実使用箇所**
   * **Capsicum (`caph_enter` / `cap_enter`)**: `echo`, `cat`, `sleep`, `basename`, `dirname`, `yes`, `head`, `tail`, `wc`, `tee`, `tr`, `uniq`, `nl`, `cmp`, `diff`, `hexdump`, `jot`, `printenv`, `getopt`, `logname`, `md5` など多数が既に導入済み。`robust-core::enter_sandbox()` 導入時の参考になる。
   * **ACL / `chflags` / `extattr`**: `cp`, `mv`, `rm`, `ls`, `stat`, `du`, `find`, `xinstall`, `gzip`, `compress` で使用。グループ 2 の `#[cfg(target_os = "freebsd")]` 分岐対象が明確。
   * **`statfs` / `sysctl`**: `df`, `tail`（`-f` 時の NFS 判定）, `sort`（メモリ容量取得）, `uname`（`-K`/`-U` 等）, `time` で使用。
   * **`libxo`**: `wc`, `du`, `df`, `ps` が既に `--libxo json` 等に対応。将来の `--json` 拡張時に仕様参照可能。
   * **`contrib/` ラッパー**: `awk`, `bzip2`, `xz`, `zstd`, `tar`, `nc`, `gh-bc`, `strings`, `rs`, `vis` / `unvis` は本体が `/usr/src/contrib/` 配下。
3. **極端に大規模なコマンド**
   * `/usr/src/bin/pax` は **14,402 LOC**（26 ファイル）、`/usr/src/bin/sh` は **17,534 LOC**（48 ファイル）、`/usr/src/usr.bin/sort` は **6,962 LOC**（14 ファイル）、`/usr/src/usr.bin/find` は **4,733 LOC**（11 ファイル）。初期フェーズからは明確に分離する。

---

## 2. コマンド移植の 3 分類（`/usr/src` 実査ベース）

### グループ 1: 完全ポータブル層（OS 非依存）

`std::io` / `std::fs` と純粋な計算・文字列処理で完結。FreeBSD 上では Capsicum サンドボックスを適用し、Linux (`musl`) でもそのまま BSD 互換として動作する。

| 元パス | コマンド | 本家 LOC | ATF テスト | 備考・本家依存 |
| :--- | :--- | ---: | :---: | :--- |
| `/usr/src/bin` | `echo` | 111 | ○ | Capsicum |
| `/usr/src/bin` | `realpath` | 81 | - | 純粋パス解決 |
| `/usr/src/bin` | `pwd` | 125 | ○ | `-L` / `-P` |
| `/usr/src/bin` | `sleep` | 132 | ○ | Capsicum |
| `/usr/src/bin` | `uuidgen` | 117 | - | UUID 生成（スクリプト定番） |
| `/usr/src/bin` | `cat` | 535 | ○ | Capsicum + Casper（本家は UNIX ソケット対応あり） |
| `/usr/src/bin` | `test` (`[`) | 624 | ○ | POSIX + BSD 拡張 |
| `/usr/src/bin` | `expr` | (yacc) | ○ | `expr.y` ベース |
| `/usr/src/usr.bin` | `true`, `false` | 各 36 | - | 最小コマンド |
| `/usr/src/usr.bin` | `getopt` | 41 | - | Capsicum |
| `/usr/src/usr.bin` | `dirname`, `basename` | 77 / 134 | ○ | Capsicum |
| `/usr/src/usr.bin` | `printenv` | 99 | ○ | Capsicum |
| `/usr/src/usr.bin` | `rev` | 101 | - | 行反転 |
| `/usr/src/usr.bin` | `yes` | 110 | ○ | Capsicum |
| `/usr/src/usr.bin` | `colrm` | 134 | - | Capsicum |
| `/usr/src/usr.bin` | `which` | 144 | - | `PATH` 探索 |
| `/usr/src/usr.bin` | `expand`, `unexpand` | 184 / 215 | - | タブ変換 |
| `/usr/src/usr.bin` | `tee` | 193 | ○ | Capsicum |
| `/usr/src/usr.bin` | `pathchk` | 201 | - | パス検証 |
| `/usr/src/usr.bin` | `head` | 215 | ○ | Capsicum + Casper |
| `/usr/src/usr.bin` | `fold` | 222 | ○ | 行折り返し |
| `/usr/src/usr.bin` | `comm` | 239 | ○ | ソート済み比較 |
| `/usr/src/usr.bin` | `paste` | 259 | - | 列結合 |
| `/usr/src/usr.bin` | `wc` | 358 | ○ | Capsicum + `libxo`（並列化候補） |
| `/usr/src/usr.bin` | `uniq` | 373 | ○ | Capsicum |
| `/usr/src/usr.bin` | `look` | 381 | - | 二分探索 |
| `/usr/src/usr.bin` | `factor` | 399 | ○ | 素因数分解 |
| `/usr/src/usr.bin` | `nl` | 410 | - | Capsicum |
| `/usr/src/usr.bin` | `tsort` | 419 | ○ | トポロジカルソート |
| `/usr/src/usr.bin` | `split`, `csplit` | 451 / 468 | ○ | ファイル分割 |
| `/usr/src/usr.bin` | `cut` | 481 | ○ | フィールド抽出 |
| `/usr/src/usr.bin` | `jot`, `seq` | 503 / 508 | ○ | 数列生成（`jot` は BSD 固有の定番） |
| `/usr/src/usr.bin` | `col` | 592 | ○ | Capsicum |
| `/usr/src/usr.bin` | `cksum` | 618 | - | CRC / チェックサム |
| `/usr/src/usr.bin` | `join` | 661 | ○ | リレーショナル結合 |
| `/usr/src/usr.bin` | `printf` | 672 | ○ | 書式出力 |
| `/usr/src/usr.bin` | `env` | 734 | ○ | FreeBSD `-S` 分割オプションが重要 |
| `/usr/src/usr.bin` | `fmt` | 784 | - | テキスト整形 |
| `/usr/src/usr.bin` | `cmp` | 799 | ○ | Capsicum |
| `/usr/src/usr.bin` | `xargs` | 947 | ○ | プロセス起動 |
| `/usr/src/usr.bin` | `bintrans` (`base64`, `uu*`) | 1,144 | ○ | 複数エンコード統合 |
| `/usr/src/sbin` | `md5` (`sha256` 等) | 1,073 | ○ | Capsicum + Casper |
| `/usr/src/usr.bin` | `tr` | 1,496 | ○ | Capsicum |
| `/usr/src/usr.bin` | `hexdump` (`hd`, `od`) | 1,896 | ○ | Capsicum |
| `/usr/src/usr.bin` | `grep` (`egrep`, `fgrep`) | 2,178 | ○ | 並列化・SIMD 高速化候補 |
| `/usr/src/usr.bin` | `sed` | 2,672 | ○ | BSD `-i ""` 方言対応 |
| `/usr/src/usr.bin` | `diff` | 3,602 | ○ | Capsicum |
| `/usr/src/usr.bin` | `pr` | 1,700 | ○ | POSIX テキストページ整形・多段組 |
| `/usr/src/usr.bin` | `sort` | 6,962 | ○ | 並列化候補（本家はメモリ取得に `sysctl`） |
| `/usr/src/usr.bin` | `awk`, `dc`, `gh-bc`, `rs`, `strings`, `vis`/`unvis`, `ts`, `ncal` | (中〜大) | ○/一部 | contrib 由来含む（中長期対象） |

### グループ 2: 実用十分層（一部 OS 固有機能のみ `#[cfg]` 分岐）

基本機能は POSIX / Rust 標準＋`libc` で共通実装し、FreeBSD 固有のメタデータ（`chflags`, ACL, `extattr`, `sysctl`, `statfs`, `termios`）のみ `#[cfg(target_os = "freebsd")]` で分岐する。

| 元パス | コマンド | 本家 LOC | ATF テスト | OS 固有要素・備考 |
| :--- | :--- | ---: | :---: | :--- |
| `/usr/src/bin` | `sync` | 40 | - | `sync(2)` |
| `/usr/src/bin` | `domainname`, `hostname` | 77 / 102 | - / ○ | `gethostname` / `sethostname` |
| `/usr/src/bin` | `rmdir`, `mkdir` | 116 / 206 | ○ | POSIX FS 操作 |
| `/usr/src/bin` | `nproc` | 132 | - | CPU 数取得 |
| `/usr/src/bin` | `kill` | 179 | - | シグナル送信 |
| `/usr/src/bin` | `pwait` | 210 | ○ | PID 終了待ち（FreeBSD `kqueue` / Linux ポーリング） |
| `/usr/src/bin` | `pkill` (`pgrep`) | 630 | ○ | プロセス検索・シグナル送信（FreeBSD `sysctl` / Linux `/proc`） |
| `/usr/src/bin` | `ps` | 3,287 | - | POSIX プロセス一覧（`sysctl KERN_PROC` / `/proc`・`libkvm` 除外） |
| `/usr/src/bin` | `chmod` | 248 | ○ | モード変更（シンボル指定あり） |
| `/usr/src/bin` | `chflags` | 209 | ○ | FreeBSD ファイルフラグ変更（`chflags(2)`/`lchflags(2)`、他 OS ではスタブ） |
| `/usr/src/bin` | `ln` (`link`) | 378 | ○ | ハード/シンボリックリンク |
| `/usr/src/bin` | `mv` | 495 | ○ | `acl`, `chflags`, `statfs`（FS 跨ぎ時） |
| `/usr/src/bin` | `timeout` | 499 | ○ | プロセスグループ・シグナル制御 |
| `/usr/src/bin` | `rm` (`unlink`) | 537 | ○ | `chflags` |
| `/usr/src/bin` | `df` | 699 | - | `statfs`, `sysctl`, `libxo`（Jail で有用） |
| `/usr/src/bin` | `date` | 1,065 | ○ | BSD `-v` / `-j` / `-f` 方言対応 |
| `/usr/src/bin` | `cp` | 1,260 | ○ | `acl`, `chflags` |
| `/usr/src/bin` | `stty` | 1,375 | - | `termios` |
| `/usr/src/bin` | `dd` | 2,388 | ○ | Capsicum, `termios` |
| `/usr/src/bin` | `ls` | 2,505 | ○ | `acl`, `chflags`, `termios` |
| `/usr/src/usr.bin` | `logname`, `tty`, `fsync` | 61 / 67 / 77 | - | 軽量 POSIX 系 |
| `/usr/src/usr.bin` | `mkfifo`, `nice`, `nohup` | 98 / 98 / 121 | - | 軽量 POSIX 系 |
| `/usr/src/usr.bin` | `renice`, `lockf`, `tabs` | 210 / 260 / 220 | - / ○ / - | POSIX 優先度・タブ設定・FreeBSD ロック実行 |
| `/usr/src/usr.bin` | `getconf`, `getent`, `killall` | 530 / 610 / 480 | - | POSIX 定数・DB 検索・プロセス名終了 |
| `/usr/src/usr.bin` | `mktemp`, `truncate`, `touch` | 203 / 227 / 402 | ○ | Jail 実用頻度高 |
| `/usr/src/usr.bin` | `uname` | 288 | - | `uname(2)` + FreeBSD `-K`/`-U` (`sysctl`) |
| `/usr/src/usr.bin` | `time` | 305 | - | `rusage` + `sysctl` |
| `/usr/src/usr.bin` | `column` | 351 | ○ | `termios`（端末幅） |
| `/usr/src/usr.bin` | `logger` | 448 | - | `syslog` |
| `/usr/src/usr.bin` | `id` (`whoami`, `groups`) | 524 | - | `passwd` / `group` |
| `/usr/src/usr.bin` | `du` | 579 | ○ | `chflags`, `libxo` |
| `/usr/src/usr.bin` | `stat` (`readlink`) | 1,193 | ○ | `chflags`、BSD `-f` フォーマット対応 |
| `/usr/src/usr.bin` | `tail` | 1,494 | ○ | `-f` で `kqueue`/`statfs`（基本表示は G1） |
| `/usr/src/usr.bin` | `xinstall` (`install`) | 1,522 | ○ | `chflags` |
| `/usr/src/usr.bin` | `find` | 4,733 | ○ | `acl`, `chflags`, `extattr`, `statfs`（並列化候補） |
| `/usr/src/usr.bin` | `patch` | 4,365 | ○ | ファイルパッチ適用 |
| `/usr/src/usr.bin` | `gzip`/`bzip2`/`xz`/`zstd`/`tar`/`compress` | - | ○/一部 | Rust クレート活用で完全静的化可能 |
| `/usr/src/usr.bin` | `less`, `script`, `nc` | - | - | 端末・ソケット制御（優先度低） |
| `/usr/src/usr.sbin` | `nologin`, `chown` (`chgrp`) | 49 / 314 | - / ○ | 最小管理コマンド |

### グループ 3: スコープ外（OS 依存が極端に強い / 実装コスト過大）

* **`/usr/src/bin`**:
  * カーネル・権限・デバイス固有: `getfacl`, `setfacl`, `cpuset` (`jail`), `kenv` (`sysctl`), `chio`, `freebsd-version`, `rmail`
  * 実装コスト過大: `sh` (17,534 LOC), `csh`, `pax` (14,402 LOC), `ed` (3,048 LOC)
* **`/usr/src/sbin`**: `md5`（ハッシュ群）以外のほぼ全て（`mount`, `umount`, `fsck*`, `newfs`, `gpart`, `geom`, `ifconfig`, `route`, `pfctl`, `ipfw`, `ping`, `sysctl`, `kld*`, `init`, `reboot`, `dmesg`, `bectl`, `zfs`/`zpool` 等）
* **`/usr/src/usr.bin`**: 監視・デバッグ・認証・開発ツール（`top`, `truss`, `ktrace`, `procstat`, `vmstat`, `fstat`, `sockstat`, `netstat`, `su`, `passwd`, `login`, `chpass`, `ldd`, `clang`, `bmake`, `vi`, `mandoc` 等）
* **`/usr/src/usr.sbin`**: `chown`/`chgrp`, `nologin` 以外のほぼ全て（`bhyve`, `jail`, `jls`, `jexec`, `service`, `daemon`, `cron`, `sshd`, `pkg`, `pw`, `tcpdump`, `iostat` 等）

---

## 3. 初期実装コマンドリスト（フェーズ計画）

まずは **100〜400 LOC 規模・ATF テストあり・Jail/コンテナで即役立つコマンド** から着手し、テストハーネス（FreeBSD 本家との出力比較）と Capsicum 基盤を固める。

### Phase 0: ワークスペースひな形（完了）
* `echo`（`/usr/src/bin/echo`）
* `cat`（`/usr/src/bin/cat`）

### Phase 1: 最小実用セット（まずはここを目標に実装）
1. **超軽量ポータブル（グループ 1）— 10 コマンド**
   * `true`, `false`（終了コード基盤）
   * `pwd`, `realpath`（パス操作）
   * `basename`, `dirname`（パス文字列処理・Capsicum 練習に最適）
   * `yes`, `sleep`（Capsicum 適用）
   * `head`, `wc`, `tee`（ストリーム処理・ATF テストが豊富）
2. **極小 Jail 向けファイル操作（グループ 2）— 7 コマンド**
   * `mkdir`, `rmdir`
   * `ln`（`link` 含む）, `rm`（`unlink` 含む）
   * `chmod`, `touch`, `mktemp`

### Phase 2: BSD 方言が活きる実用コア（次段階）
* **テキスト処理**: `test` (`[`), `cut`, `paste`, `uniq`, `nl`, `fold`, `expand`, `unexpand`, `rev`, `comm`, `cmp`, `tr`, `tail`, `seq`, `jot`, `env`, `printenv`, `which`, `xargs`
* **ファイル・システム情報**: `cp`, `mv`, `ls`, `stat`（BSD `-f`）, `du`, `date`（BSD `-v`）, `truncate`, `uname`, `id`, `chown`（`chgrp`）, `timeout`
* **エンコード・ハッシュ**: `bintrans`（`base64`）, `md5`（`sha256` 等）
