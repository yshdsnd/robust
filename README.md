# ROBUST

**ROBUST** (*Rust-Only BSD USerland Toolkit* / *Rust One-binary BSD USerland Toolkit*)

FreeBSD ユーザーランドの基本コマンドを Rust で実装する、極小 Jail・最小コンテナ向けの BSD 互換ツールキットです。

## コンセプト

* **極小 Jail / 最小コンテナ向けシングルバイナリ**
  ベースシステム全体や動的ライブラリ（`libc.so` 等）を置かず、静的リンクされた単一バイナリ（＋シンボリックリンク）だけで Attack Surface を最小化します。
* **マルチコール & 個別バイナリ両対応**
  BusyBox 風のマルチコールバイナリ `robust`（Feature Flag で含めるコマンドを選択可能）としても、`cat` / `echo` などの個別バイナリとしてもビルドできます。
* **FreeBSD セキュリティ機構との連携**
  FreeBSD 上では `#[cfg(target_os = "freebsd")]` を通じて Capsicum（`cap_enter()`）によるサンドボックス化を適用します。
* **クロスプラットフォームな BSD 互換**
  カーネル依存コマンドをスコープ外とすることで、Linux (`musl` 静的リンク) 等でも BSD 方言互換ツールボックスとして持ち歩けます。

## ビルド方法

```sh
# 1. マルチコールバイナリ（デフォルトの全コマンド入り）
cargo build --release -p robust-cli

# 2. 特定のコマンドだけを含めた極小マルチコールバイナリ（例: cat のみ）
cargo build --release -p robust-cli --no-default-features --features "cat"

# 3. 個別バイナリ（例: cat のみ）
cargo build --release -p cmd-cat

# 4. ワークスペース全体をまとめてビルド
cargo build --release --workspace
```

## インストール

```sh
# 任意のプレフィックス配下（例: ~/.local/bin や /usr/local/robust/bin）へ本体をインストール
cargo install --path crates/robust-cli --root ~/.local

# 有効な全コマンドのシンボリックリンクを一括生成（同一ディレクトリ内なら相対リンク）
~/.local/bin/robust --install ~/.local/bin

# 極小 Jail 等へ本体コピー＋相対シンボリックリンクを一括配置
./target/release/robust --install --copy /path/to/jail/bin

# 既存リンクを上書きする場合
~/.local/bin/robust --install --force ~/.local/bin
```

## 実行例

```sh
# サブコマンド形式で実行
./target/release/robust --list
./target/release/robust echo hello world

# シンボリックリンク経由（argv[0] ディスパッチ）
ln -s /path/to/robust ./echo
./echo hello world
```

## ドキュメント

* [docs/robust.md](docs/robust.md) — コンセプト・設計方針・アーキテクチャ
* [docs/command-scope.md](docs/command-scope.md) — `/usr/src` 実査に基づくコマンド 3 分類
* [docs/roadmap.md](docs/roadmap.md) — 難易度別フェーズの実装予定コマンドリスト・進捗チェックリスト
* [docs/extensions.md](docs/extensions.md) — ROBUST 独自拡張アイデアリスト（`--json`, `--unicode`, `--parallel` 等）

## ライセンス

[BSD-2-Clause](https://opensource.org/license/bsd-2-clause)
