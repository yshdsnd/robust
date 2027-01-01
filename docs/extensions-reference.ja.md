# ROBUST 拡張コマンド & `rosh` / `rustee` / `bsddialog` リファレンス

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
| `robust --list [-l\|--long] [-v\|--version] [--json] [--extensions]` | 収録アプレット一覧を表示。`-l`/`--long` でバージョン・カテゴリ・Capsicum・拡張一覧を併記、`-v`/`--version` で各クレートのバージョン表示、`--extensions` で拡張ありアプレットのみ抽出、`--json` で JSON 出力 |
| `robust --install [--copy] [--force] [--prefix <pfx>] [--only <list>] <dir> [applet[=alias] ...]` | `<dir>` にアプレットを配置。`--copy` で `robust` 本体もコピー、`--force` で上書き、`--prefix ro` で `roless` / `rosort` のようにプレフィックス付与、`--only` や `applet=alias` で個別配置・任意別名に対応（`ro<name>` は起動オーバーヘッドゼロのシンボリックリンク、それ以外の任意別名は極小 `exec` ラッパーを自動生成） |
| `robust --uninstall [--prefix <pfx>] <dir> [name ...]` | `<dir>` 内の `robust` を指すシンボリックリンクおよび `robust` 生成ラッパーを安全に削除 |
| `robust <applet> [args...]` | シンボリックリンクなしで `<applet>` を直接実行 |

---

## 2. 構造化 JSON 出力（`--json`）

外部依存ゼロの軽量シリアライザにより、**34 アプレット**が `--json` 構造化出力に対応しています。

| コマンド | 内容・使用例 |
| :--- | :--- |
| `ls`, `stat`, `du`, `df`, `find` | ディレクトリ一覧・メタデータ・ディスク使用量・マウント情報・検索結果（`ls -la --json`, `df -h --json`, `find /etc -name '*.conf' --json`） |
| `ps`, `pgrep`, `printenv` | プロセス一覧・一致 PID・環境変数（`ps aux --json`, `pgrep -l sshd --json`, `printenv --json`） |
| `uname`, `uptime`, `hostname`, `nproc`, `id`, `date` | カーネル・稼働時間/ロードアベレージ・ホスト名・CPU 数・ユーザー/グループ・日時情報（`uname -a --json`, `uptime --json`, `id --json`, `date --json`） |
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
| `unzip` | `-O`, `--encoding <enc>` | Windows で作成された非 UTF-8（Shift_JIS / CP932）の日本語ファイル名を自動的に UTF-8 へ変換して一覧表示・展開します（`-O` で任意の文字コード指定も可能）。Zip Slip 防御を標準搭載。 |
| `rowatch` | `-n`, `-d`, `-t`, `-e`, `-g`, `-x` | Linux `procps` の `watch(1)` インスパイアの ROBUST オリジナルコマンド（FreeBSD 標準 `/usr/sbin/watch` (`watch(8)`) との名前衝突を避けるため `rowatch` と命名）。コマンドを定期実行しチラつきなく画面更新します（`-d` で前回出力との差分ハイライト）。 |
| `envsubst` | `-v`, `--variables` | 標準入力の `$VAR` / `${VAR}` を環境変数で展開します（展開対象変数のフィルタ指定・一覧抽出に対応）。 |
| `clear` | `-x` | 端末画面をクリアします（`-x` でスクロールバック履歴を保持）。 |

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

---

## 6. `rustee` — ROBUST 軽量コンソールエディタ

`rustee` は FreeBSD `ee` に着想を得た Pure Rust の軽量コンソールテキストエディタです。UTF-8 / 全角幅対応、LF/CRLF 改行コード維持、アトミック保存、128 段階 Undo、`less --md` とレンダラを共有する Markdown プレビューを備えます。

### オプション

`rustee [+line] [-r | --readonly] [-n | --linenum] [-t width] [--help] [--version] [file]`

### 主なキーバインド

| キー | 動作 |
| :--- | :--- |
| `Esc` | `ee` 風メニューを表示（`1. Leave editor` / `2. Save` / `3. Save as...` / `4. Open file...` / `5. Markdown preview` / `6. Toggle line numbers` / `7. Help` / `8. Cancel`）。`Esc` → `Enter` で即終了可能 |
| `Shift+方向キー` / `Ctrl-Space` | 範囲選択（反転ハイライト。Shift+方向キー非対応端末では `Ctrl-Space` で選択マーク切替） |
| `Ctrl-C` / `Ctrl-X` / `Ctrl-V` | コピー / 切り取り（選択範囲または現在行） / 貼り付け |
| `Ctrl-S` / `Ctrl-U` | 上書き保存 / Undo（最大 128 段階。※`Ctrl-Z` はシェルサスペンド誤爆防止のため未割当） |
| `Ctrl-F`（`Ctrl-N`） / `Ctrl-R` / `Ctrl-G` | 検索（次を検索） / 対話置換（`y`/`n`/`a`/`q`） / 行ジャンプ |
| `Ctrl-P` / `F5` | Markdown プレビュー切替 |
| `Alt-N` / `Ctrl-L` | 行番号表示切替 / 画面再描画 |

---

## 7. `bsddialog` / `dialog` & コンパイル時スクリプト埋め込み

`bsddialog`（`dialog` エイリアス対応）は、Pure Rust で実装された FreeBSD 互換 TUI ダイアログツールです：
- **対応ウィジェット**: `--msgbox`, `--yesno`, `--infobox`, `--inputbox`, `--passwordbox`（`--insecure`）, `--menu`, `--radiolist`, `--checklist`, `--gauge`（標準入力からの進捗＆`XXX` テキスト更新）, `--textbox`, `--pause`
- **共通オプション**: `--title`, `--backtitle`, `--hline`, 各ボタンラベル変更、`--default-no`, `--default-item`, `--stdout` / `--stderr` / `--output-fd`, `--separate-output`, `--quoted`, `--ascii-lines`, `--theme 3d|blackwhite`, `--and-dialog` 連結、`--print-maxsize`

さらに `rosh` と **コンパイル時スクリプト埋め込み（`ROBUST_EMBED_SCRIPT`）** を組み合わせることで、シェルスクリプト＋`bsddialog`＋必要コマンドを 1 つの監査可能な実行バイナリに固められます：

```sh
# 必要コマンドを自動検出して単一バイナリ TUI アプリを生成
sh scripts/robust-builder.sh bundle examples/hello-tui.sh -o dist/hello-tui --auto

# 実行せずに埋め込みスクリプトと収録アプレットを監査
./dist/hello-tui --robust-inspect
```

ジャンル別プロファイル・対話 TUI ビルダー（`scripts/robust-builder.sh`）・配布パッケージ生成の詳細は [docs/bundling-and-profiles.md](bundling-and-profiles.md) を参照してください。
