# ROBUST

[English](README.md) | **日本語**

**ROBUST** (*Rust-Only BSD USerland Toolkit* / *Rust One-binary BSD USerland Toolkit*)

FreeBSD ユーザーランドの基本コマンドを Pure Rust で実装した、極小 Jail・レスキュー環境・最小コンテナ向けの BSD 互換ワンバイナリツールキットです。

> **全 172 アプレット**を Pure Rust（C コンパイラ・外部 FFI ビルド依存ゼロ）で実装。ゼロ設定補完付き POSIX 互換シェル **`rosh`**、Markdown プレビュー付き軽量コンソールエディタ **`rustee`**、FreeBSD 互換 TUI ダイアログ **`bsddialog`/`dialog`**、Windows Shift_JIS 自動 UTF-8 変換対応 **`unzip`**、オプトインの **ROBUST 独自拡張を備えた 51 コマンド**、FreeBSD 上で **Capsicum サンドボックス対応の 79 コマンド**を含みます。FreeBSD 15.2 Jail のフル置き換え起動（`/etc/rc`、`service`、`dbus`、`avahi-daemon`、SSH ログイン）および GitHub Actions FreeBSD 15 VM + Jail CI で自動検証済みです。

## 主な特徴

- **極小 Jail / 最小コンテナ向けシングルバイナリ**
  ベースシステム一式を置かず、単一バイナリ＋シンボリックリンク（`robust --install --copy /path/to/jail/bin`）だけで Attack Surface とサイズを最小化します。
- **マルチコール・ジャンル別・カスタム・スクリプト埋め込み単一バイナリ対応**
  全入りの `robust` だけでなく、ジャンル別プロファイル（`profile-core`, `profile-text`, `profile-tui` 等）や対話 TUI ビルダー（`scripts/robust-builder.sh`）でのチェックボックス選択ビルド、さらにはシェルスクリプト＋`rosh`＋`bsddialog` をコンパイル時埋め込みで 1 バイナリ化（`ROBUST_EMBED_SCRIPT`・`--robust-inspect` で監査可能）できます。
- **FreeBSD ファーストの互換性**
  デフォルト動作は FreeBSD 本家コマンドと完全互換を目指しています（`sed -i ''`、`date -v`、`stat -f`、`env -L`、`chflags`、`rosh` での `/etc/rc` や `sysrc` 実行など）。
- **オプトインのモダンな独自拡張**
  `--json` 構造化出力、East Asian Width 対応 `--unicode`、`ps --tree`、`less --md` Markdown ビューア、`rosh` の対話拡張（`=cmd` 展開・ゼロ設定 Tab 補完など）をロングオプションで提供し、既存の BSD/POSIX スクリプトを壊しません。
- **FreeBSD Capsicum サンドボックス連携**
  FreeBSD 上では `#[cfg(target_os = "freebsd")]` を通じて、対象 79 アプレットが自動的に `cap_enter(2)` によるサンドボックス化を適用します。
- **Pure Rust による簡単なクロスビルド**
  C 依存を持たないため、`x86_64-unknown-freebsd` から `aarch64-unknown-freebsd`（Raspberry Pi 等）へのクロスビルドも容易です。

## クイックスタート

### ビルド

```sh
# 1. マルチコールバイナリ（全 172 アプレット入り）
cargo build --release -p robust-cli

# 2. 対話型 TUI ビルダー（ROBUST 自身の bsddialog でジャンル別・カスタム選択・配布パッケージ生成）
sh scripts/robust-builder.sh
sh scripts/robust-builder.sh profile tui -o dist/robust-tui

# 3. 特定のコマンドだけを含めた極小マルチコールバイナリ（例: cat と ls のみ）
cargo build --release -p robust-cli --no-default-features --features "cat,ls"

# 4. シェルスクリプト + rosh + bsddialog を単一実行バイナリに埋め込みビルド
sh scripts/robust-builder.sh bundle examples/hello-tui.sh -o dist/hello-tui --auto

# 5. 個別バイナリ（例: cat のみ）
cargo build --release -p cmd-cat

# 6. FreeBSD/arm64 向けクロスビルド（FreeBSD/amd64 上から）
cargo build --release -p robust-cli --target aarch64-unknown-freebsd
```

### インストール

```sh
# 任意のプレフィックス配下（例: ~/.local/bin）へ本体をインストール
cargo install --path crates/robust-cli --root ~/.local

# 有効な全アプレットのシンボリックリンクを一括生成（同一ディレクトリ内は相対リンク）
~/.local/bin/robust --install ~/.local/bin

# 極小 Jail 等へ本体コピー＋相対シンボリックリンクを一括配置
./target/release/robust --install --copy /path/to/jail/bin

# 既存リンクを上書きする場合
~/.local/bin/robust --install --force ~/.local/bin

# 本家コマンドと衝突させずに `ro` プレフィックス付き（roless, rosort 等）で一括配置
~/.local/bin/robust --install --prefix ro ~/.local/bin

# 特定のコマンドだけ好みの別名で配置（`ro<name>` はシンボリックリンク、それ以外は極小 exec ラッパーを自動生成）
~/.local/bin/robust --install ~/.local/bin less=roless sort=rosort less=mdview

# robust のシンボリックリンク・ラッパーを安全に一括削除
~/.local/bin/robust --uninstall ~/.local/bin
```

### 基本的な使い方

```sh
# ビルド情報・アプレット一覧の確認
robust --info
robust --list
robust --list --version
robust --list --long --extensions
robust --list --json

# サブコマンド形式で実行
robust ls -l --json
robust less --md README.ja.md
robust rustee README.ja.md
robust bsddialog --title "Hello" --msgbox "ROBUST へようこそ！" 0 0

# シンボリックリンク経由（argv[0] ディスパッチ）
ls -l
ps --tree
```

## 収録アプレット（全 172 コマンド）

| カテゴリ | 主なコマンド |
| :--- | :--- |
| **シェル・TUI** | `rosh`（`sh`, `-sh`, `-rosh` での POSIX / ログインシェル起動対応）、`rustee`（Markdown プレビュー付き軽量エディタ）、`bsddialog`/`dialog`（FreeBSD 互換 TUI ダイアログ）、`less`/`more`（`--md` Markdown ビューア）、`rowatch`（Linux `procps` の `watch` インスパイア定期実行）、`clear` |
| **ファイル・ディスク** | `ls`, `cp`, `mv`, `rm`, `mkdir`, `rmdir`, `ln`, `link`, `unlink`, `chmod`, `chown`, `chgrp`, `chflags`, `touch`, `truncate`, `mktemp`, `install`, `stat`, `readlink`, `du`, `df`, `find`, `dd`, `mkfifo`, `mknod`, `pax` |
| **テキスト・ストリーム** | `cat`, `head`, `tail`, `wc`, `grep`/`egrep`/`fgrep`, `sed`, `awk`, `diff`, `patch`, `sort`, `uniq`, `cut`, `paste`, `join`, `comm`, `tr`, `expand`, `unexpand`, `fold`, `fmt`, `col`, `colrm`, `rev`, `rs`, `nl`, `split`, `strings`, `tsort`, `look`, `vis`, `unvis`, `envsubst`, `less`/`more` |
| **アーカイブ・圧縮** | `tar`, `unzip`（Windows Shift_JIS 自動 UTF-8 変換対応）, `gzip`/`gunzip`/`zcat`, `bzip2`/`bunzip2`/`bzcat`, `xz`/`unxz`/`xzcat`, `zstd`/`unzstd`/`zstdcat`, `compress`/`uncompress` |
| **変換・ハッシュ** | `base64`, `uuencode`, `uudecode`, `b64encode`, `b64decode`, `bintrans`, `md5`/`md5sum`, `sha1`/`sha1sum`, `sha224`/`sha224sum`, `sha256`/`sha256sum`, `sha384`/`sha384sum`, `sha512`/`sha512sum`, `cksum`, `sum`, `hexdump`/`hd`, `od` |
| **プロセス・システム** | `ps`, `pgrep`, `pkill`, `kill`, `env`, `printenv`, `nice`, `nohup`, `timeout`, `time`, `sleep`, `rowatch`, `xargs`, `id`, `whoami`, `groups`, `logname`, `uname`, `uptime`, `hostname`, `domainname`, `nproc`, `date`, `stty`, `clear`, `logger`, `script`, `nc`, `nologin` |
| **パス・ユーティリティ** | `pwd`, `realpath`, `basename`, `dirname`, `which`, `test`/`[`, `expr`, `bc`, `dc`, `factor`, `seq`, `printf`, `echo`, `yes`, `true`, `false`, `tee`, `cmp`, `cal`, `ncal`, `getopt` |

全アプレットのカテゴリ・Capsicum 対応・独自拡張の有無は `robust --list --long` で確認できます。

## ドキュメント

### ユーザー向けドキュメント
- [FreeBSD 互換性リスト (日本語)](docs/compatibility.ja.md) / [Compatibility List (English)](docs/compatibility.md) — FreeBSD 公式 Kyua テスト結果、本家コマンドとの既知の差異・意図的な制限事項
- [拡張コマンド & `rosh` / `rustee` / `bsddialog` リファレンス (日本語)](docs/extensions-reference.ja.md) — `robust` 本体オプション、全 51 拡張アプレット、`less --md`、`rosh`、`rustee`、`bsddialog` の使い方ガイド
- [Extension, `rosh`, `rustee` & `bsddialog` Reference (English)](docs/extensions-reference.md)
- [ジャンル別ビルド・TUI ビルダー・スクリプト埋め込みガイド](docs/bundling-and-profiles.md) — プロファイル別ビルド、チェックボックス選択、単一バイナリバンドル、配布パッケージ生成
- [バージョニングポリシー](docs/versioning.md) — 本体・各コマンドごとのバージョン管理ルール（`robust --list --version`）

### 設計・開発ドキュメント
- [docs/robust.md](docs/robust.md) — コンセプト・設計方針・アーキテクチャ
- [docs/command-scope.md](docs/command-scope.md) — `/usr/src` 実査に基づくコマンド 3 分類
- [docs/roadmap.md](docs/roadmap.md) — 難易度別フェーズの実装予定コマンドリスト・進捗チェックリスト
- [docs/extensions.md](docs/extensions.md) — 独自拡張の設計ポリシー・構想メモ
- [docs/rosh-spec.md](docs/rosh-spec.md) — `rosh` シェル仕様書
- [docs/rustee-spec.md](docs/rustee-spec.md) — `rustee` 軽量コンソールエディタ仕様書

## 今後のロードマップ

- **Linux / macOS 対応** — Linux（`musl` 静的リンク含む）・macOS でのビルド＆テスト対応
- **Windows 対応** — ポータブル層を中心とした Windows ネイティブ対応
- **さらなる互換性チェック** — FreeBSD ATF/Kyua テストや実運用を通じたエッジケースの検証・改善
- **便利な独自拡張・小物ツールの追加** — `tree`・軽量 `jq`・`sponge` 等の追加検討

## ライセンス

[BSD-2-Clause](https://opensource.org/license/bsd-2-clause)
