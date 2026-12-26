# ROBUST 実装予定コマンドリスト（難易度別フェーズ）

[command-scope.md](command-scope.md) の `/usr/src` 実査に基づき、グループ 1（完全ポータブル）・グループ 2（実用十分）の実装予定コマンドを **難易度別の 5 フェーズ** に整理した進捗管理リストです。

## ステータス凡例

* ✅ 完了（FreeBSD 本家互換・テスト検証済み）
* 🚧 作業中 / 最小実装（一部オプション未対応など）
* ⬜ 未着手

## 全体進捗サマリー

| フェーズ | 難易度目安 | 完了 | 作業中 | 対象数 |
| :--- | :--- | ---: | ---: | ---: |
| **Phase 1: 入門・超軽量** | ★☆☆☆☆（〜200 LOC・単機能） | 23 | 0 | 23 |
| **Phase 2: 基礎ストリーム・最小ファイル操作** | ★★☆☆☆（200〜600 LOC） | 39 | 0 | 39 |
| **Phase 3: 実用コア・BSD 方言・メタデータ** | ★★★☆☆（600〜1,500 LOC） | 31 | 0 | 31 |
| **Phase 4: 中規模ツール・正規表現・アーカイブ** | ★★★★☆（1,500〜4,500 LOC） | 20 | 0 | 20 |
| **Phase 5: 大規模・高難度** | ★★★★★（4,500 LOC〜・言語処理系等） | 8 | 0 | 8 |
| **合計** | | **121** | **0** | **121** |

---

## Phase 1: 入門・超軽量（★☆☆☆☆）

単機能・〜200 LOC 規模。Capsicum 適用やテスト基盤の確認にも最適なグループ。

| 状態 | コマンド | 分類 | 本家ソース | ATF | 備考 |
| :---: | :--- | :---: | :--- | :---: | :--- |
| ✅ | `echo` | G1 | `/usr/src/bin/echo` | ○ | `-n`, 末尾 `\c`, 非 UTF-8 対応済み |
| ✅ | `true` | G1 | `/usr/src/usr.bin/true` | - | 常に成功終了（引数無視） |
| ✅ | `false` | G1 | `/usr/src/usr.bin/false` | - | 常に失敗終了（引数無視） |
| ✅ | `pwd` | G1 | `/usr/src/bin/pwd` | ○ | `-L` / `-P`（`$PWD` の dev/ino 検証・`.`/`..` 除外対応） |
| ✅ | `realpath` | G1 | `/usr/src/bin/realpath` | - | `-q`・複数パス・デフォルト `.` 対応 |
| ✅ | `basename` | G1 | `/usr/src/usr.bin/basename` | ○ | `-a`, `-s`, UTF-8 境界 suffix 除去・空文字挙動互換 |
| ✅ | `dirname` | G1 | `/usr/src/usr.bin/dirname` | ○ | 複数引数・POSIX バイト列処理 |
| ✅ | `yes` | G1 | `/usr/src/usr.bin/yes` | ○ | 複数引数結合・8190B バッファ最適化・BrokenPipe 対応 |
| ✅ | `sleep` | G1 | `/usr/src/bin/sleep` | ○ | 小数秒・`s`/`m`/`h`/`d` 単位・複数引数合算対応 |
| ✅ | `rev` | G1 | `/usr/src/usr.bin/rev` | - | UTF-8 文字単位反転・複数ファイル/stdin 対応 |
| ✅ | `printenv` | G1 | `/usr/src/usr.bin/printenv` | ○ | 全出力・指定変数検索（未定義時は終了コード 1） |
| ✅ | `which` | G1 | `/usr/src/usr.bin/which` | - | `-a`, `-s`, `PATH` 探索・実行権限チェック対応 |
| ✅ | `getopt` | G1 | `/usr/src/usr.bin/getopt` | - | POSIX `getopt` パーサ（連結オプション・`:` サイレント対応） |
| ✅ | `colrm` | G1 | `/usr/src/usr.bin/colrm` | - | 範囲指定カラム削除・タブ/バックスペース対応 |
| ✅ | `sync` | G2 | `/usr/src/bin/sync` | - | `sync(2)` |
| ✅ | `hostname` | G2 | `/usr/src/bin/hostname` | ○ | `-f`, `-s`, `-d`, `sethostname` 対応 |
| ✅ | `domainname` | G2 | `/usr/src/bin/domainname` | - | `getdomainname` / `setdomainname` 対応 |
| ✅ | `nproc` | G2 | `/usr/src/bin/nproc` | - | `--all`, `--ignore`, `--help`, `--version` 対応 |
| ✅ | `logname` | G2 | `/usr/src/usr.bin/logname` | - | `getlogin(2)` 対応 |
| ✅ | `tty` | G2 | `/usr/src/usr.bin/tty` | - | `-s`, `ttyname(3)`, 終了コード 0/1/2 対応 |
| ✅ | `fsync` | G2 | `/usr/src/usr.bin/fsync` | - | `O_NONBLOCK` + `fsync(2)`, `sysexits(3)` 対応 |
| ✅ | `nologin` | G2 | `/usr/src/usr.sbin/nologin` | - | `syslog(LOG_AUTH)` + 終了コード 1 |
| ✅ | `uuidgen` | G1 | `/usr/src/bin/uuidgen` | - | UUID v1/v4 生成（`-1`, `-c`, `-r`, `-n`, `-o`） |

---

## Phase 2: 基礎ストリーム・最小ファイル操作（★★☆☆☆）

200〜600 LOC 規模。極小 Jail の実用最低限をカバーするストリーム処理と基本ファイル操作。

### ストリーム・テキスト基礎（G1）

| 状態 | コマンド | 分類 | 本家ソース | ATF | 備考 |
| :---: | :--- | :---: | :--- | :---: | :--- |
| ✅ | `cat` | G1 | `/usr/src/bin/cat` | ○ | `-belnstuvAET`・`-l` ロック・UNIX ソケット対応済み |
| ✅ | `head` | G1 | `/usr/src/usr.bin/head` | ○ | `-n`/`-c`/`-q`/`-v`・`-<num>`・`expand_number`・Capsicum |
| ✅ | `wc` | G1 | `/usr/src/usr.bin/wc` | ○ | `-l`/`-w`/`-c`/`-m`/`-L`・`-c` stat 高速化・Capsicum |
| ✅ | `tee` | G1 | `/usr/src/usr.bin/tee` | ○ | `-a`/`-i`・UNIX ソケット対応・Capsicum |
| ✅ | `fold` | G1 | `/usr/src/usr.bin/fold` | ○ | `-b`/`-s`/`-w`・`-<num>`・タブ/BS/CR・Capsicum |
| ✅ | `expand` | G1 | `/usr/src/usr.bin/expand` | - | `-t tablist`・旧形式 `-<num>`・BS 対応・Capsicum |
| ✅ | `unexpand` | G1 | `/usr/src/usr.bin/unexpand` | - | `-a`, `-t tablist`・複数タブストップ・Capsicum |
| ✅ | `paste` | G1 | `/usr/src/usr.bin/paste` | - | `-s`, `-d`（`\n`/`\t`/`\0`/`\\`）・`-` 多重指定対応 |
| ✅ | `comm` | G1 | `/usr/src/usr.bin/comm` | ○ | `-1`, `-2`, `-3`, `-i`・動的タブオフセット |
| ✅ | `uniq` | G1 | `/usr/src/usr.bin/uniq` | ○ | `-c`/`-d`/`-u`/`-i`/`-f`/`-s`/`-D`・旧形式 `-N`/`+N`・Capsicum |
| ✅ | `nl` | G1 | `/usr/src/usr.bin/nl` | - | `-b`/`-f`/`-h`（BRE 正規表現含む）・`-n`/`-w`/`-s`/`-v`/`-i`/`-l`/`-d`/`-p`・Capsicum |
| ✅ | `cut` | G1 | `/usr/src/usr.bin/cut` | ○ | `-b`/`-c`/`-f`/`-d`/`-s`/`-n`/`-w`（FreeBSD 空白圧縮）・Capsicum |
| ✅ | `split` | G1 | `/usr/src/usr.bin/split` | ○ | `-l`/`-b`/`-n`/`-p`（ERE）・`-a`/`-d`/`-c`・自動サフィックス拡張 |
| ✅ | `csplit` | G1 | `/usr/src/usr.bin/csplit` | ○ | `/BRE/`・`%BRE%`・オフセット・行番号・`{rep}`・`-k`/`-s`/`-f`/`-n` |
| ✅ | `look` | G1 | `/usr/src/usr.bin/look` | - | `-d`/`-f`/`-t`・二分探索・デフォルト辞書対応 |
| ✅ | `tsort` | G1 | `/usr/src/usr.bin/tsort` | ○ | `-d`/`-l`/`-q`・サイクル検出・stdin 時 Capsicum |
| ✅ | `col` | G1 | `/usr/src/usr.bin/col` | ○ | `-b`/`-f`/`-h`/`-l`/`-p`/`-x`・逆改行/半改行・Capsicum |
| ✅ | `factor` | G1 | `/usr/src/usr.bin/factor` | ○ | `-h`（16進）・`u128` Miller-Rabin＋Pollard's rho・Capsicum |
| ✅ | `jot` | G1 | `/usr/src/usr.bin/jot` | ○ | `-b`/`-c`/`-n`/`-p`/`-r`/`-s`/`-w`・4 引数推論・Capsicum |
| ✅ | `seq` | G1 | `/usr/src/usr.bin/seq` | ○ | `-f`/`-s`/`-t`/`-w`/`-ww`・負数引数・丸め補正・Capsicum |
| ✅ | `pathchk` | G1 | `/usr/src/usr.bin/pathchk` | - | `-p`/`-P`・POSIX ポータブル文字/長検査 |

### 最小ファイル・プロセス操作（G2）

| 状態 | コマンド | 分類 | 本家ソース | ATF | 備考 |
| :---: | :--- | :---: | :--- | :---: | :--- |
| ✅ | `mkdir` | G2 | `/usr/src/bin/mkdir` | ○ | `-p`, `-m`（8 進/シンボルモード）, `-v`・`EX_USAGE` 対応 |
| ✅ | `rmdir` | G2 | `/usr/src/bin/rmdir` | ○ | `-p`, `-v`・usage 終了コード 2 対応 |
| ✅ | `ln` (`link`) | G2 | `/usr/src/bin/ln` | ○ | `-s`, `-f`, `-F`, `-h`/`-n`, `-i`, `-L`, `-P`, `-v`, `-w`・`link` 統合 |
| ✅ | `rm` (`unlink`) | G2 | `/usr/src/bin/rm` | ○ | `-d`, `-f`, `-i`, `-I`, `-P`, `-r`/`-R`, `-v`, `-W`, `-x`・`.`/`..`/`/` 保護・`unlink` 統合 |
| ✅ | `chmod` | G2 | `/usr/src/bin/chmod` | ○ | 8 進・シンボルモード（`X`/`u`/`g`/`o`/`s`/`t`・`-x` 先頭形式）, `-R`, `-H`/`-L`/`-P`, `-h`, `-f`, `-v`/`-vv` |
| ✅ | `chown` (`chgrp`) | G2 | `/usr/src/usr.sbin/chown` | ○ | `owner[:group]`・`:group`・数値 UID/GID, `-R`, `-H`/`-L`/`-P`, `-h`, `-f`, `-v`/`-vv`, `-x`・`chgrp` 統合 |
| ✅ | `touch` | G2 | `/usr/src/usr.bin/touch` | ○ | `-a`, `-c`, `-d`（ISO8601）, `-f`, `-h`, `-m`, `-r`, `-t`・`utimensat(2)` 対応 |
| ✅ | `mktemp` | G2 | `/usr/src/usr.bin/mktemp` | ○ | `-d`, `-p`, `-q`, `-t`, `-u`・ロングオプション対応 |
| ✅ | `truncate` | G2 | `/usr/src/usr.bin/truncate` | ○ | `-c`, `-r`, `-s`（`+`/`-`/`%`/`/`・単位サフィックス）対応 |
| ✅ | `mkfifo` | G2 | `/usr/src/usr.bin/mkfifo` | - | `-m`（8 進・シンボルモード）対応 |
| ✅ | `kill` | G2 | `/usr/src/bin/kill` | - | `-l [exit_status]`, `-s`, `-signal_name`/`-signal_number`・終了コード 0/1/2 |
| ✅ | `nice` | G2 | `/usr/src/usr.bin/nice` | - | `-n`, 旧形式 `-N`/`--N`・`getpriority`/`setpriority`・終了コード 126/127 |
| ✅ | `nohup` | G2 | `/usr/src/usr.bin/nohup` | - | `SIGHUP` 無視 + `nohup.out`（`$HOME` フォールバック）・終了コード 126/127 |
| ✅ | `timeout` | G2 | `/usr/src/bin/timeout` | ○ | `-f`/`--foreground`, `-k`/`--kill-after`, `-p`/`--preserve-status`, `-s`/`--signal`, `-v`/`--verbose` |
| ✅ | `renice` | G2 | `/usr/src/usr.bin/renice` | - | **POSIX** — 実行中プロセスの優先度変更（`-n`, `-g`/`-p`/`-u`） |
| ✅ | `lockf` | G2 | `/usr/src/usr.bin/lockf` | ○ | ファイルロック付き実行（`-k`, `-n`, `-p`, `-s`, `-T`, `-t`, `-w`・FD ロック対応） |
| ✅ | `pwait` | G2 | `/usr/src/bin/pwait` | ○ | 指定 PID の終了待ち（`-o`, `-t`, `-v`・FreeBSD `kqueue` / ポーリング分岐） |
| ✅ | `tabs` | G2 | `/usr/src/usr.bin/tabs` | - | **POSIX** — 端末タブストップ設定（`-n`・プリセット・相対指定対応） |

---

## Phase 3: 実用コア・BSD 方言・メタデータ（★★★☆☆）

600〜1,500 LOC 規模。パーサ・フォーマット指定・BSD 固有オプション・ファイルメタデータ操作を含む実用の中核。

### テキスト・変換・実行制御（G1）

| 状態 | コマンド | 分類 | 本家ソース | ATF | 備考 |
| :---: | :--- | :---: | :--- | :---: | :--- |
| ✅ | `test` (`[`) | G1 | `/usr/src/bin/test` | ○ | POSIX/BSD 条件式パーサ（ファイル・文字列・数値・新旧比較・括弧・`[` 統合） |
| ✅ | `expr` | G1 | `/usr/src/bin/expr` | ○ | 算術・比較・論理・BRE 正規表現マッチ (`:`)・括弧・終了コード 0/1/2 |
| ✅ | `printf` | G1 | `/usr/src/usr.bin/printf` | ○ | C 書式変換（幅/精度/`*`/`%b`/エスケープ・フォーマット再利用） |
| ✅ | `join` | G1 | `/usr/src/usr.bin/join` | ○ | `-a`, `-e`, `-i`, `-j`, `-1`, `-2`, `-o`, `-t`, `-v` リレーショナル結合 |
| ✅ | `fmt` | G1 | `/usr/src/usr.bin/fmt` | - | `-c`, `-n`, `-s`, `-w`, `[goal [max]]` 段落整形 |
| ✅ | `cmp` | G1 | `/usr/src/usr.bin/cmp` | ○ | `-b`, `-h`, `-i`, `-l`, `-n`, `-s`, `-x`, `-z`, `skip1`/`skip2`, Capsicum |
| ✅ | `cksum` (`sum`) | G1 | `/usr/src/usr.bin/cksum` | - | POSIX CRC-32 + `-o 1`/`2`/`3`・`sum` 統合・Capsicum |
| ✅ | `env` | G1 | `/usr/src/usr.bin/env` | ○ | FreeBSD `-S` 文字列分割・`-0`/`-C`/`-i`/`-P`/`-u`/`-v`・終了コード 125/126/127 |
| ✅ | `xargs` | G1 | `/usr/src/usr.bin/xargs` | ○ | `-0`, `-E`, `-I`, `-J`, `-L`, `-n`, `-s`, `-P`（並列）, `-r`, `-t`, `-p` |
| ✅ | `bintrans` (`base64`, `uu*`) | G1 | `/usr/src/usr.bin/bintrans` | ○ | `base64`/`uuencode`/`uudecode`/`b64encode`/`b64decode` 統合（純 Rust・Capsicum） |
| ✅ | `md5` (`sha256` 等) | G1 | `/usr/src/sbin/md5` | ○ | MD5/SHA-1/224/256/384/512 + `*sum` 12 アプレット統合（純 Rust・`--json`・Capsicum） |
| ✅ | `tr` | G1 | `/usr/src/usr.bin/tr` | ○ | `-C`/`-c`/`-d`/`-s`/`-u`・文字クラス `[:...:]`・反復 `[c*n]`・Capsicum |
| ✅ | `column` | G2 | `/usr/src/usr.bin/column` | ○ | `-t`, `-s`, `-c`, `-x`・`TIOCGWINSZ` 端末幅取得 |

### ファイル・システム情報（G2）

| 状態 | コマンド | 分類 | 本家ソース | ATF | 備考 |
| :---: | :--- | :---: | :--- | :---: | :--- |
| ✅ | `mv` | G2 | `/usr/src/bin/mv` | ○ | `-f`/`-i`/`-n`/`-h`/`-v`・EXDEV 時の自前再帰コピー＆`chflags` 保持＋削除 |
| ✅ | `cp` | G2 | `/usr/src/bin/cp` | ○ | `-R`/`-r`/`-H`/`-L`/`-P`/`-a`/`-f`/`-i`/`-n`/`-l`/`-s`/`-p`/`-N`/`-v`/`-x`・FreeBSD 末尾 `/`・`chflags` 保存 |
| ✅ | `stat` (`readlink`) | G2 | `/usr/src/usr.bin/stat` | ○ | BSD `-f` フォーマット・`-F`/`-L`/`-n`/`-q`/`-l`/`-r`/`-s`/`-x`/`-t`・`chflags`・`readlink` 統合・`--json` |
| ✅ | `du` | G2 | `/usr/src/usr.bin/du` | ○ | `-a`/`-s`/`-d`/`-c`/`-h`/`--si`/`-k`/`-m`/`-g`/`-B`/`-A`/`-H`/`-L`/`-P`/`-l`/`-n`/`-x`/`-I`・`--json` |
| ✅ | `df` | G2 | `/usr/src/bin/df` | - | FreeBSD `getmntinfo`/`statfs`・`-a`/`-c`/`-g`/`-h`/`-H`/`-i`/`-k`/`-l`/`-m`/`-n`/`-P`/`-T`/`-t`・`--json` |
| ✅ | `date` | G2 | `/usr/src/bin/date` | ○ | `-u`/`-R`/`-I`/`-r`（epoch/ファイル）/`-f`/`-j`/`-v`（BSD 日付演算）/`-z`/`+%N`・`--json` |
| ✅ | `id` (`whoami`, `groups`) | G2 | `/usr/src/usr.bin/id` | - | `-G`/`-g`/`-u`/`-n`/`-r`/`-a`・`whoami`/`groups` 統合・`--json` |
| ✅ | `uname` | G2 | `/usr/src/usr.bin/uname` | - | `-abimnoprsvKU`・`UNAME_*` 環境変数・`sysctlbyname`・`--json` |
| ✅ | `time` | G2 | `/usr/src/usr.bin/time` | - | `-a`/`-h`/`-l`/`-o`/`-p`・`wait4(2)` rusage 計測 |
| ✅ | `logger` | G2 | `/usr/src/usr.bin/logger` | - | `-f`/`-i`/`-p`/`-s`/`-t`・`openlog`/`syslog`/`closelog` |
| ✅ | `chflags` | G2 | `/usr/src/bin/chflags` | ○ | `-H`/`-L`/`-P`/`-R`/`-f`/`-h`/`-v`/`-vv`/`-x`・FreeBSD `chflags(2)`/`lchflags(2)` |
| ✅ | `tail` | G2 | `/usr/src/usr.bin/tail` | ○ | `-n`/`-c`/`-b`/`-f`/`-F`/`-r`/`-q`/`-v`・`+N`/`-N`・Capsicum・`--color` |
| ✅ | `xinstall` (`install`) | G2 | `/usr/src/usr.bin/xinstall` | ○ | `-d`/`-m`/`-o`/`-g`/`-C`/`-p`/`-b`/`-B`/`-D`/`-S`/`-s`/`-l`/`-f`（`chflags`）/`-U`/`-v` |
| ✅ | `stty` | G2 | `/usr/src/bin/stty` | - | `-a`/`-e`/`-g`（`gfmt1:` 保存・復元）/`-f`・`size`/`speed`/`raw`/`sane`/フラグ/制御文字 |
| ✅ | `pkill` (`pgrep`) | G2 | `/usr/src/bin/pkill` | ○ | FreeBSD `sysctl KERN_PROC`/Linux `/proc` 共通基盤・`-f`/`-i`/`-x`/`-v`/`-n`/`-o`/`-l`/`-q`/`-c`/`-d`/`-u`/`-U`/`-G`/`-P`/`-g`/`-s`/`-j`・`pgrep --json` |
| ✅ | `killall` | G2 | `/usr/src/usr.bin/killall` | - | `-d`/`-e`/`-l`/`-m`/`-s`/`-v`/`-I`/`-u`/`-j`/`-SIGNAL`（`robust-core::proc` 共有） |
| ✅ | `getconf` | G2 | `/usr/src/usr.bin/getconf` | - | **POSIX** — `-a`/`-v`・`sysconf`/`pathconf`/`confstr` 定数取得 |
| ✅ | `getent` | G2 | `/usr/src/usr.bin/getent` | - | `passwd`/`group`/`hosts`/`services`/`protocols`/`networks`/`shells` 検索・終了コード 0/1/2 |

---

## Phase 4: 中規模ツール・正規表現・アーカイブ（★★★★☆）

1,500〜4,500 LOC 規模。複雑なオプション体系・正規表現・圧縮/アーカイブ処理など。

| 状態 | コマンド | 分類 | 本家ソース | ATF | 備考 |
| :---: | :--- | :---: | :--- | :---: | :--- |
| ✅ | `hexdump` (`hd`, `od`) | G1 | `/usr/src/usr.bin/hexdump` | ○ | `hexdump` (`-b`/`-c`/`-C`/`-d`/`-o`/`-x`/`-v`/`-n`/`-s`), `hd`, `od` (`-A`/`-t`/`-j`/`-N`/旧ショートカット)・重複行 `*` 省略・Capsicum |
| ✅ | `ls` | G2 | `/usr/src/bin/ls` | ○ | `-a`/`-A`/`-d`/`-R`/`-l`/`-1`/`-C`/`-x`/`-m`/`-i`/`-s`/`-n`/`-h`/`-F`/`-p`/`-T`/`-o`（`chflags`）/`-c`/`-u`/`-U`/`-t`/`-S`/`-r`/`-f`/`-G`・`LC_TIME`・`--json`/`--color` |
| ✅ | `dd` | G2 | `/usr/src/bin/dd` | ○ | `if`/`of`/`bs`/`ibs`/`obs`/`count`/`skip`/`seek`/`conv=`(`lcase`/`ucase`/`swab`/`noerror`/`notrunc`/`sync`/`fsync`/`fdatasync`/`sparse`)/`status=`・Capsicum |
| ✅ | `grep` (`egrep`, `fgrep`) | G1 | `/usr/src/usr.bin/grep` | ○ | BRE/ERE/Fixed・`-i`/`-v`/`-n`/`-c`/`-l`/`-L`/`-q`/`-s`/`-w`/`-x`/`-o`/`-b`/`-H`/`-h`/`-m`/`-e`/`-f`/`-A`/`-B`/`-C`/`-r`/`-R`/`--include`/`--exclude`・Capsicum・`--color`/`--json` |
| ✅ | `sed` | G1 | `/usr/src/usr.bin/sed` | ○ | FreeBSD `-i ""` / `-i .bak` 方言・BRE/ERE・後方参照 `\1`〜`\9`/`&`・アドレス範囲・`s`/`d`/`D`/`p`/`P`/`q`/`Q`/`a`/`i`/`c`/`y`/`=`/`n`/`N`/`h`/`H`/`g`/`G`/`x`/`{}`/`:`/`b`/`t`/`T`/`r`/`w`・Capsicum |
| ✅ | `diff` | G1 | `/usr/src/usr.bin/diff` | ○ | Myers O(ND)・unified(`-u`/`-U`)/context(`-c`/`-C`)/normal/brief(`-q`)/`-s`/`-i`/`-b`/`-w`/`-B`/`-r`/`-N`/`-a`/`-L`・`--color`/`--json` |
| ✅ | `patch` | G2 | `/usr/src/usr.bin/patch` | ○ | unified/normal パッチ適用・オフセット探索＆ファジーマッチ(`-F`)・`-p`/`-i`/`-o`/`-d`/`-R`/`-N`/`-C`/`-b`/`-z`/`-E`/`-s` |
| ✅ | `compress` (`uncompress`) | G2 | `/usr/src/usr.bin/compress` | ○ | 自前 Pure Rust UNIX LZW (`.Z`)・`-b`/`-c`/`-d`/`-f`/`-v`・Capsicum |
| ✅ | `gzip` (`gunzip`, `zcat`) | G2 | `/usr/src/usr.bin/gzip` | ○ | Pure Rust `flate2` (`miniz_oxide`)・`-1`〜`-9`/`-c`/`-d`/`-f`/`-k`/`-t`/`-v`・Capsicum |
| ✅ | `bzip2` (`bunzip2`, `bzcat`) | G2 | `/usr/src/usr.bin/bzip2` | - | Pure Rust `bzip2` (`libbz2-rs-sys`)・`-1`〜`-9`/`-c`/`-d`/`-f`/`-k`/`-t`/`-v`・Capsicum |
| ✅ | `xz` (`unxz`, `xzcat`) | G2 | `/usr/src/usr.bin/xz` | - | Pure Rust `lzma-rs`・`-c`/`-d`/`-f`/`-k`/`-t`/`-v`・Capsicum |
| ✅ | `zstd` (`unzstd`, `zstdcat`) | G2 | `/usr/src/usr.bin/zstd` | - | Pure Rust `ruzstd`・`-c`/`-d`/`-f`/`-k`/`-o`/`-t`/`-v`/`--rm`・Capsicum |
| ✅ | `tar` | G2 | `/usr/src/usr.bin/tar` | ○ | Pure Rust `tar`・BSD/POSIX 引数・`-c`/`-x`/`-t`/`-f`/`-C`/`-v`/`-z`/`-j`/`-J`/`--zstd`/`-a`/`--strip-components`・展開時マジック自動判別 |
| ✅ | `ncal` (`cal`) | G1 | `/usr/src/usr.bin/ncal` | ○ | `-3`/`-C`/`-j`/`-M`/`-S`/`-y`・`cal` 横並び/`ncal` 縦並び・`LC_TIME` ロケール対応 |
| ✅ | `ts` | G1 | `/usr/src/usr.bin/ts` | - | `[format]`・`-i`/`-s`/`-m`・`%.S` マイクロ秒展開・`LC_TIME`・Capsicum |
| ✅ | `vis` / `unvis` | G1 | `/usr/src/usr.bin/vis` | - | `-c`/`-h`（HTTP URL）/`-l`/`-n`/`-o`/`-t`/`-w`・`unvis` 統合・Capsicum |
| ✅ | `strings` | G1 | `/usr/src/usr.bin/strings` | - | `-a`/`-f`/`-o`/`-n`/`-<num>`/`-t d\|o\|x`/`-e s\|S\|b\|l`（UTF-16 対応）・Capsicum |
| ✅ | `rs` | G1 | `/usr/src/usr.bin/rs` | ○ | `[rows [cols]]`・`-t`/`-T`（転置）/`-c`/`-C`/`-s`/`-S`/`-w`/`-g`/`-j`/`-k`/`-z`・Capsicum |
| ✅ | `ps` | G2 | `/usr/src/bin/ps` | - | **POSIX** — BSD(`aux`等)/POSIX(`-ef`/`-o`/`-p`/`-U`/`-J`/`-d`/`-m`/`-r`)・`robust-core::proc` 共有・`--json`/`--tree` |
| ✅ | `pr` | G1 | `/usr/src/usr.bin/pr` | ○ | **POSIX** — `-<col>` 多段組/`-a`/`-m`/`-d`/`-f`/`-h`/`-l`/`-n`/`-o`/`-s`/`-t`/`-w`/`+page`・`LC_TIME` |

---

## Phase 5: 大規模・高難度（★★★★★）

4,500 LOC 以上、または独立した言語処理系・対話的端末制御・ネットワーク処理が必要なもの。

| 状態 | コマンド | 分類 | 本家ソース | ATF | 備考 |
| :---: | :--- | :---: | :--- | :---: | :--- |
| ✅ | `find` | G2 | `/usr/src/usr.bin/find` | ○ | 再帰下降式パーサ（`(`/`!`/`-a`/`-o`）・`-name`/`-iname`/`-path`/`-regex`/`-type`/`-size`/`-mtime`/`-mmin`/`-newer`/`-perm`/`-user`/`-group`/`-empty`/`-maxdepth`/`-mindepth`/`-prune`/`-print0`/`-ls`/`-delete`/`-exec ;/+`・`--json` |
| ✅ | `sort` | G1 | `/usr/src/usr.bin/sort` | ○ | `-b`/`-c`/`-C`/`-d`/`-f`/`-g`/`-h`/`-i`/`-M`/`-m`/`-n`/`-R`/`-r`/`-s`/`-u`/`-V`/`-z`/`-k`/`-t`/`-o`・Capsicum |
| ✅ | `awk` | G1 | `/usr/src/usr.bin/awk` | ○ | Pure-Rust 字句解析(正規表現/除算文脈判別)・再帰下降パーサ・実行 VM・`-F`/`-v`/`-f`・`BEGIN`/`END`/範囲パターン・連想配列・`function`・組込関数(`sub`/`gsub`/`split`/`match`/`substr`/`index`/`sprintf`/数学/`getline`/`system`/`close`/`fflush`)・リダイレクト(`>`/`>>`/`|`) |
| ✅ | `gh-bc` (`bc`) | G1 | `/usr/src/usr.bin/gh-bc` | ○ | Pure-Rust 任意精度 `BigDec` 共有・`-l` 数学ライブラリ(`s`/`c`/`a`/`l`/`e` 高精度テイラー展開)/`-e`/`-q`/`-s`・変数/配列/関数(`define`/`auto`/`return`)/制御構文・Capsicum |
| ✅ | `dc` | G1 | `/usr/src/usr.bin/dc` | ○ | Pure-Rust 任意精度 `BigDec`・RPN 演算(`+`/`-`/`*`/`/`/`%`/`~`/`^`/`v`/`|`)・スタック/レジスタ(`s`/`l`/`S`/`L`/配列`:`/`;`)・マクロ(`x`)/条件分岐・`-e`/`-f`・Capsicum |
| ✅ | `less` (`more`) | G2 | `/usr/src/usr.bin/less` | - | `termios`+`/dev/tty`+ANSI ページャ・`-N`/`-S`/`-i`/`-I`/`-F`/`-X`/`-E`/`-p`/`+N`・対話スクロール＆`/?` 正規表現検索＆ハイライト・`more` 統合 |
| ✅ | `script` | G2 | `/usr/src/usr.bin/script` | - | POSIX PTY (`posix_openpt`+`fork`+`poll`) 録画・`-a`/`-f`/`-k`/`-q`/`-t`・終了コード透過 |
| ✅ | `nc` | G2 | `/usr/src/usr.bin/nc` | - | TCP/UDP/UNIX ソケット・`-l`/`-k`/`-u`/`-U`/`-z`（ポートレンジ対応）/`-w`/`-4`/`-6`/`-N`/`-v` |

---

## 今後の拡張・ロードマップ（Future Ideas）

初期ロードマップ（全 121 コマンド＋`rosh`）に加え、`rustee`・`bsddialog`/`dialog`・`clear`/`uptime`/`rowatch`/`envsubst`/`unzip`（計 **171 アプレット**）・FreeBSD 15 VM + Jail CI・ジャンル別プロファイル・コンパイル時スクリプト埋め込み・TUI ビルダーまで達成しました。

| 状態 | テーマ | 概要 |
| :---: | :--- | :--- |
| ✅ | **`rustee`** | FreeBSD `ee` 風の超軽量コンソールテキストエディタ（Pure Rust・UTF-8 全角対応・`Esc` メニュー・`Shift+Arrows`/`Ctrl-Space` 選択・`^C`/`^X`/`^V`・`^U` Undo・`^P` Markdown プレビュー）。詳細は [rustee-spec.md](rustee-spec.md)。 |
| ✅ | **`bsddialog` / `dialog`** | Pure-Rust FreeBSD 互換 TUI ダイアログ（`--msgbox`, `--yesno`, `--infobox`, `--inputbox`, `--passwordbox`, `--menu`, `--radiolist`, `--checklist`, `--gauge`, `--textbox`, `--pause`, `--and-dialog`）。 |
| ✅ | **`clear` / `uptime` / `rowatch` / `envsubst` / `unzip`** | 実用ユーティリティ追加。`unzip` は Windows Shift_JIS（CP932）日本語ファイル名の自動 UTF-8 変換＆Zip Slip 防御に対応、`uptime` は `--json` 対応、`rowatch` は Linux `procps` の `watch` インスパイア（FreeBSD `watch(8)` との衝突回避）で `-d` 差分ハイライト対応。 |
| ✅ | **カテゴリ別分割ビルド & スクリプト埋め込み** | 7 種類のジャンル別 Cargo Feature プロファイル（`profile-core`/`text`/`file`/`archive`/`process`/`hash-encode`/`tui`）、対話 TUI ビルダー（`scripts/robust-builder.sh`）、コンパイル時埋め込み（`ROBUST_EMBED_SCRIPT`・`--robust-inspect`）、配布パッケージ生成（`robust-setup` TUI インストーラ）。詳細は [bundling-and-profiles.md](bundling-and-profiles.md)。 |
| ⬜ | **Linux / macOS 対応** | Linux（`musl` 静的リンク含む）および macOS 上でのビルド・テスト整備と、FreeBSD 固有 API（`kinfo_proc`, `chflags`, Capsicum 等）のクロスプラットフォーム抽象化・feature 切り替え。 |
| ⬜ | **Windows 対応** | ポータブル層（グループ 1）を中心とした Windows ネイティブ対応・UNIX 固有クレートの条件付き除外によるクロスプラットフォーム展開。 |
| ⬜ | **さらなる互換性チェック** | FreeBSD ATF / Kyua テストスイートや実機 Jail 運用を通じたエッジケース検証・エラーメッセージや終了コードのさらなる厳密化。 |
| ⬜ | **便利な独自拡張・小物ツールの追加** | `--parallel`（並列化）や日常運用で便利な小物コマンド（`tree`, 軽量 `jq`, `watch`, `sponge` 等）の随時追加。 |
