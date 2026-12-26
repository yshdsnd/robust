# ROBUST 拡張コマンド & `rosh` リファレンス

[English](extensions-reference.md) | **日本語**

ROBUST の全アプレットは、デフォルト動作では FreeBSD 本家コマンドとの完全互換を目指しています。モダンな便利機能はすべて **ロングオプションによるオプトイン** で提供されるため、既存の BSD/POSIX シェルスクリプトを壊しません。拡張を備えた各アプレットは `--help` に対応しており、標準の `usage:` に続けて `ROBUST extensions:` セクションを表示します。

---

## 1. `robust` マルチコール本体オプション

`robust` 本体を直接実行すると、管理・一覧確認用のオプションが利用できます。

| オプション | 説明 |
| :--- | :--- |
| `robust -h`, `--help` | 本体のヘルプとオプション一覧を表示 |
| `robust -v`, `--version` | ROBUST のバージョンを表示 |
| `robust --info [--json]` | ビルドターゲット・Capsicum 状態・アプレット数を表示（`--json` で JSON 出力） |
| `robust --list [-l\|--long] [--json] [--extensions]` | 収録アプレット一覧を表示。`-l`/`--long` でカテゴリ・Capsicum・拡張一覧を併記、`--extensions` で拡張ありアプレットのみ抽出、`--json` で JSON 出力 |
| `robust --install [--copy] [--force] <dir>` | `<dir>` に有効な全アプレットのシンボリックリンクを一括生成。`--copy` で `robust` 本体も `<dir>` にコピー、`--force` で既存リンクを上書き |
| `robust --uninstall <dir>` | `<dir>` 内の `robust` を指すシンボリックリンクを安全に一括削除 |
| `robust <applet> [args...]` | シンボリックリンクなしで `<applet>` を直接実行 |

---

## 2. 構造化 JSON 出力（`--json`）

外部依存ゼロの軽量シリアライザにより、**33 アプレット**が `--json` 構造化出力に対応しています。

| コマンド | 内容・使用例 |
| :--- | :--- |
| `ls`, `stat`, `du`, `df`, `find` | ディレクトリ一覧・メタデータ・ディスク使用量・マウント情報・検索結果（`ls -la --json`, `df -h --json`, `find /etc -name '*.conf' --json`） |
| `ps`, `pgrep`, `printenv` | プロセス一覧・一致 PID・環境変数（`ps aux --json`, `pgrep -l sshd --json`, `printenv --json`） |
| `uname`, `hostname`, `nproc`, `id`, `date` | カーネル・ホスト名・CPU 数・ユーザー/グループ・日時情報（`uname -a --json`, `id --json`, `date --json`） |
| `wc`, `uniq`, `grep`, `egrep`, `fgrep`, `diff`, `tsort` | 行/語/バイト数・出現回数・検索マッチ・差分ハンク・トポロジカルソート結果と循環検出（`wc --json *.rs`, `grep --json TODO src/`, `diff -u --json a b`） |
| `md5`, `md5sum`, `sha1`, `sha1sum`, `sha224`, `sha224sum`, `sha256`, `sha256sum`, `sha384`, `sha384sum`, `sha512`, `sha512sum` | ハッシュ計算結果の JSON 配列出力（`sha256 --json file.tar.gz`） |
| `which` | コマンド検索結果の JSON 出力（`which --json ls sed`） |

---

## 3. テキスト・Unicode 拡張

| コマンド | オプション | 説明 |
| :--- | :--- | :--- |
| `less`, `more` | `--md`, `--markdown[=always\|auto\|never]` | **Pure-Rust Markdown 整形表示**。見出し・コードブロック・引用・タスクリスト・インライン装飾に加え、East Asian Width（全角幅 2）と端末幅折り返しに対応した Unicode 罫線テーブルをチラつきなく描画します。`--markdown=auto` では `.md`/`.markdown` ファイルを自動判定します。 |
| `cat` | `--color[=auto\|always\|never]` | `-v` / `-E` / `-T` / `-A` での不可視文字・行末 `$`・タブ `^I` を色分け強調します。 |
| `head`, `tail` | `--color[=auto\|always\|never]` | 複数ファイル表示時の `==> filename <==` ヘッダを色付けします。 |
| `fold` | `--unicode` | East Asian Width に基づく全角幅 2 での厳密な折り返しを行います。 |
| `colrm` | `--unicode` | East Asian Width に基づく全角幅 2 でカラム範囲を削除します。 |
| `expand`, `unexpand` | `--unicode` | 全角幅 2 を考慮したタブ展開・タブ圧縮を行います。 |
| `rev` | `--grapheme` | UTF-8 書記素クラスタ単位で反転します（絵文字 ZWJ シーケンスや結合濁点を壊しません）。 |
| `cut` | `--complement`, `--output-delimiter=<str>` | 指定外のフィールド/文字/バイトを抽出（補集合）、または出力区切り文字列を任意指定します。 |
| `tsort` | `--unicode`, `--json`, `--dot`, `--mermaid` | 全角スペース等の Unicode 空白区切り、サイクル情報付き JSON 出力、Graphviz DOT（`--dot`）、Mermaid `flowchart TD`（`--mermaid`）出力に対応します。 |

---

## 4. プロセス・パス・ユーティリティ拡張

| コマンド | オプション | 説明 |
| :--- | :--- | :--- |
| `ps` | `--tree`, `--json` | プロセスの親子関係をツリー表示します（`ps --tree`, `ps aux --tree`）。 |
| `printenv` | `--sort`, `--json` | 環境変数をキー名昇順でソートして出力します（`printenv --sort`）。 |
| `which` | `--resolve`, `--json` | シンボリックリンクを解決した実体パスを併記します（`which --resolve ls`）。 |
| `realpath` | `--relative-to=<dir>` | 指定ディレクトリからの相対パスを計算して出力します（`realpath --relative-to=/etc /var/log/messages`）。 |
| `sleep` | `--until <HH:MM\|ISO8601>` | 指定時刻までスリープします（例: `sleep --until 08:30`, `sleep --until 2026-12-26T15:00:00`）。 |

> ※ `ls`、`grep`/`egrep`/`fgrep`、`diff` の `--color` は FreeBSD 本家の標準オプションとしてサポートしています。

---

## 5. `rosh` — ROBUST Shell

`rosh` は `robust` に内蔵された POSIX 互換シェルです。`sh`・`-sh`・`-rosh` としての起動にも対応しており、極小 FreeBSD Jail の `/bin/sh` およびログインシェルとして動作します。

### 主な機能

- **POSIX & FreeBSD スクリプト互換**: パイプライン、リダイレクト、ヒアドキュメント（`<<`, `<<-`, `<<<`）、ANSI-C クォート `$'...'`、算術展開 `$((...))`、パラメータ展開、`case`（`;;` および `;&` フォールスルー）、`getopts`、`local -`、`set -o`/`+o`、`setvar`、`alias`/`unalias`、`fc -l`、内蔵 POSIX/FreeBSD `test`/`[` に対応。
- **ROBUST アプレット一体実行**: `robust` マルチコールバイナリ経由の実行時、内蔵アプレットを直接ディスパッチできます。
  - 環境変数 `ROSH_PREFER_BUILTIN` で優先度を制御可能（`1` = 内蔵アプレット優先、`0` = `$PATH` 優先）。
  - `rosh` 起動時はデフォルト `1`、POSIX `sh` モード（`/bin/sh`）ではデフォルト `0`。
  - `builtin <cmd>` で明示的にビルトイン/内蔵アプレットを実行、`command <cmd>` でエイリアス/関数をバイパスできます。
- **ゼロ設定 `Tab` 補完**: 対話モードでは、シェルビルトイン・ROBUST アプレット・`$PATH` コマンド・ファイルパス・`$VAR` 変数名に加え、ROBUST アプレットの `--` 独自拡張オプションまで設定不要で補完します。
- **対話ラインエディタ & 履歴**: Pure Rust の `termios` ラインエディタを搭載。矢印キー・Emacs キーバインド（`Ctrl-A`/`E`/`K`/`U`/`W`/`L`）・`Ctrl-R` インクリメンタル履歴検索・永続履歴（`ROSH_HISTFILE` 既定 `~/.rosh_history`、`ROSH_HISTSIZE` 既定 `2000`）に対応。
- **zsh 風 `=cmd` パス展開**: クォートされていない `=cmd` を `$PATH` 上のフルパスへ展開します（例: `ls -l =ls`, `echo =sh`, `p==cat`）。非対話 `/bin/sh` モードでは自動無効化されるため、システムスクリプトを壊しません。
- **`PS1` プロンプトエスケープ**: `\u`（ユーザー名）、`\h`/`\H`（ホスト名）、`\w`/`\W`（`~` 省略付きカレントディレクトリ）、`\$`（root は `#`、それ以外は `$`）、`\n`, `\r`, `\e`, `\\`, `\[`/`\]` に対応。
- **起動・終了ファイル**:
  - ログインシェル（`rosh -l` / `rosh --login` / `-rosh`）: `~/.rosh_profile`、`~/.rologin`、または `~/.profile`
  - 対話シェル: `~/.roshrc`（および `$ENV` が設定されていればそのファイル。FreeBSD の `~/.shrc` 等）
  - ログアウト時: `~/.rosh_logout`
- **ジョブ制御**: バックグラウンド実行（`&`）、`jobs`、`fg`、`bg`、`wait`。

### 使用例

```sh
# 対話シェルを起動
rosh

# ワンライナー実行
rosh -c 'echo =ls; alias ll="ls -l"; ll /etc'

# 実行せず構文チェックのみ行う
rosh -n /etc/rc
```
