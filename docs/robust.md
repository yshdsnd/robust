# ROBUST — Rust-Only BSD USerland Toolkit

## 1. コンセプトとネーミング

* **プロジェクト名**: **ROBUST** (*Rust-Only BSD USerland Toolkit* / *Rust One-binary BSD USerland Toolkit*)
* **クレート名 / バイナリ名**:
  * メインクレート名: `robust-cli`（crates.io の名前被りを回避）
  * 共通ライブラリ: `robust-core`
  * 個別コマンド: `cmd-*`（例: `cmd-cat`, `cmd-echo`）
  * 出力バイナリ名: `robust`（マルチコール時）、`cat`, `echo` 等（個別ビルド時）
* **ライセンス**: `BSD-2-Clause`
* **商標・検索性の考え方**: 一般単語（`robust`）をプロジェクト名・バイナリ名に据えることで権利的な安全性を確保しつつ、クレート名に `robust-cli` のように文脈を付与して衝突を避ける。

## 2. プロジェクトの狙いと独自性

本家の FreeBSD ユーザーランド（`/bin`, `/usr/bin`）はすでに研ぎ澄まされた C 実装であり、単純な I/O 中心コマンドでは劇的な高速化は狙いにくい。しかし、以下の点に価値と独自性を置く。

1. **極小 Jail（および最小コンテナ）専用のシングルバイナリ**
   * `iocage` のようにベースシステム丸ごとや動的ライブラリ一式（`libc.so` 群など）を置かず、**静的リンクされた単一バイナリ（＋シンボリックリンク）だけ**を放り込むことで、攻撃対象領域（Attack Surface）を最小化する。
   * 既存の `/rescue`（管理コマンドが多すぎる）、`BusyBox` / `toybox`（Linux 寄り）、空っぽ Jail（メンテ不能）の隙間を埋めるポジション。
   * ベースシステムのアップデートと切り離し、バイナリ 1 ファイルの差し替えだけでツール群を更新可能。
2. **マルチコールと個別バイナリの両対応**
   * 1 ファイルにまとめた `robust` としても、必要なコマンドだけを取り出した個別バイナリ（`cat`, `echo` 等）としてもビルド可能。
   * さらに `robust-cli` 側で Feature Flag を用いることで、「特定の Jail に必要なコマンドだけを詰めた超極小 `robust`」を柔軟に構築できる。
3. **FreeBSD セキュリティ機構との重ね掛け**
   * FreeBSD 上での実行時のみ、`#[cfg(target_os = "freebsd")]` を通じて Capsicum（`cap_enter()`）によるサンドボックス化をデフォルトで適用する。
4. **クロスプラットフォームでの「BSD 互換だぜ！」運用**
   * カーネル依存コマンドをスコープ外とすることで、Linux 上でも `musl` による完全静的リンクでビルド可能。
   * `scratch` コンテナ用の BSD 互換デバッグツールボックスとして持ち歩け、`sed -i ""` や `date -v`、`stat -f` などの BSD 方言を Linux 上でも再現できる。
5. **圧倒的な検証しやすさ**
   * FreeBSD 本家の BSD ライセンス C ソースを仕様書代わりに参照でき、公式テストスイート（`kyua` / ATF）でエッジケースまで答え合わせが可能。
   * 一部の CPU バウンドなコマンド（`grep`, `wc`, `sort`, `find` 等）では、`rayon` や SIMD を用いて本家を上回る並列化・高速化に挑戦する余地がある。

## 3. コマンド移植の 3 分類

`/bin`, `/sbin`, `/usr/bin`, `/usr/sbin` を移植性で 3 段階に分類する。

### グループ 1: 支障なく移植できる（完全ポータブル層）

OS 固有のシステムコールに依存せず、`std::io` / `std::fs` と純粋な計算・文字列処理で完結するコマンド群。Linux でもそのまま BSD 互換として動作する。

* **`/bin`**: `cat`, `echo`, `expr`, `pwd`, `realpath`, `sleep`, `test` (`[`)
* **`/usr/bin`**:
  * テキスト・ストリーム処理: `awk`, `col`, `colrm`, `comm`, `cut`, `diff`, `expand`, `fmt`, `fold`, `grep` / `egrep` / `fgrep`, `head`, `join`, `look`, `nl`, `paste`, `rev`, `rs`, `sed`, `sort`, `split`, `strings`, `tail`, `tr`, `tsort`, `unexpand`, `uniq`, `wc`
  * 変換・計算・エンコード: `base64`, `basename`, `bc`, `dc`, `dirname`, `factor`, `hexdump` / `hd`, `od`, `printf`, `seq`, `sha256` / `md5` / `cksum` 系, `uuencode` / `uudecode`, `vis` / `unvis`
  * その他小物: `cal` / `ncal`, `cmp`, `env`, `false`, `true`, `yes`, `tee`, `timeout`, `xargs`, `which`, `getopt`

### グループ 2: 一部オプション非対応だが使用上問題ない（実用十分層）

基本機能は共通。FreeBSD 固有のメタデータ（`chflags`, ACL, `extattr`, Capsicum 等）のみ `#[cfg(target_os = "freebsd")]` で分岐する。

* **`/bin`**: `cp`, `mv`, `rm`, `mkdir`, `rmdir`, `ln`, `chmod`, `link`, `unlink`, `dd`, `pax`, `ls`, `date`, `stty`, `hostname`, `domainname`
* **`/usr/bin`**: `find`, `stat`, `tar`, `gzip` / `gunzip`, `bzip2`, `xz`, `zstd`, `du`, `touch`, `truncate`, `mktemp`, `install`, `patch`, `id`, `whoami`, `groups`, `logname`, `uname`, `logger`, `mkfifo`, `mknod`, `time`, `nice`, `nohup`, `script`, `compress` / `uncompress`, `less` / `more`, `nc`
* **`/sbin`・`/usr/sbin`**: `chown`, `chgrp`, `md5`（リンク）, `nologin`

### グループ 3: OS 依存が強く無理・スコープ外

カーネル内部構造やデバイスドライバ、認証基盤に強く依存するもの、および実装コストが極端に高いもの。

* **`/bin`**: `ps`, `pkill` / `pgrep`, `chflags`, `getfacl` / `setfacl`
* **`/sbin`**: ストレージ・FS（`mount`, `umount`, `fsck`, `newfs`, `gpart`, `zpool`, `zfs` 等）、ネットワーク・FW（`ifconfig`, `route`, `pfctl`, `ipfw`, `ping` 等）、システム制御（`sysctl`, `kldload`, `reboot`, `init`, `dmesg`, `bectl` 等）
* **`/usr/bin`**: 監視・認証・低レイヤー（`top`, `truss`, `procstat`, `vmstat`, `sockstat`, `su`, `sudo`, `passwd`, `ldd`, `objdump` 等）
* **`/usr/sbin`**: ほぼ全部（`bhyve`, `jail`, `jls`, `jexec`, `service`, `daemon`, `cron`, `sshd`, `pkg`, `pw`, `tcpdump`, `iostat` 等）
* **意図的に避けるもの**:
  * `csh` / `tcsh`（歴史的構文と独自挙動が複雑）
  * `vi` / `nvi`（端末制御と状態管理だけで数年コース）
  * FreeBSD `/bin/sh` の完全互換（独自拡張やジョブ制御が重いため、必要なら最小の緊急用シェルにとどめるか外部に任せる）

## 4. Cargo ワークスペース構成と実装案

BusyBox 風のマルチコールバイナリ（`robust`）として `argv[0]` およびサブコマンド形式でディスパッチしつつ、各コマンドクレートに `src/main.rs` を持たせることで**個別バイナリ**としてもそのままビルドできる構成にする。

### ディレクトリ構成

```text
robust/
├── Cargo.toml
└── crates/
    ├── robust-core/
    │   ├── Cargo.toml
    │   └── src/
    │       └── lib.rs
    ├── cmd-cat/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs    # マルチコール(robust-cli)から呼ばれる run(args)
    │       └── main.rs   # 個別バイナリ `cat` 用エントリーポイント
    ├── cmd-echo/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       └── main.rs
    └── robust-cli/
        ├── Cargo.toml
        └── src/
            └── main.rs
```

### ルート `Cargo.toml`（リリースサイズ最適化込み）

```toml
[workspace]
resolver = "2"
members = [
    "crates/robust-core",
    "crates/cmd-cat",
    "crates/cmd-echo",
    "crates/robust-cli",
]

[workspace.package]
version = "0.1.0"
edition = "2024"
license = "BSD-2-Clause"

[profile.release]
opt-level = "z"      # サイズ優先
lto = true           # Link Time Optimization
codegen-units = 1    # 最適化効率を上げる
strip = true         # シンボル情報を削除
panic = "abort"      # アンワインド用コードを省く
```

### `crates/robust-core/src/lib.rs`

```rust
use std::process::ExitCode;

/// 各コマンドが実装する共通の戻り値型
pub type CmdResult = ExitCode;

/// FreeBSD上でのみCapsicumサンドボックスに入るフック
#[cfg(target_os = "freebsd")]
pub fn enter_sandbox() -> Result<(), std::io::Error> {
    // 将来的に libc::cap_enter() 等を実装
    Ok(())
}

/// FreeBSD以外のOS（Linux等）では何もしない
#[cfg(not(target_os = "freebsd"))]
pub fn enter_sandbox() -> Result<(), std::io::Error> {
    Ok(())
}
```

### 個別コマンドクレート例（`crates/cmd-cat`）

**`crates/cmd-cat/Cargo.toml`**
```toml
[package]
name = "cmd-cat"
version.workspace = true
edition.workspace = true
license.workspace = true

[[bin]]
name = "cat"
path = "src/main.rs"

[dependencies]
robust-core = { path = "../robust-core" }
```

**`crates/cmd-cat/src/main.rs`**
```rust
use std::env;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    cmd_cat::run(&args)
}
```

### `crates/robust-cli/Cargo.toml`（Feature Flag 対応）

Feature Flag を使うことで、用途（極小 Jail など）に応じてマルチコールバイナリに含めるコマンドを切り替えられる。

```toml
[package]
name = "robust-cli"
version.workspace = true
edition.workspace = true
license.workspace = true

[[bin]]
name = "robust"
path = "src/main.rs"

[features]
default = ["cat", "echo"]
cat = ["dep:cmd-cat"]
echo = ["dep:cmd-echo"]

[dependencies]
robust-core = { path = "../robust-core" }
cmd-cat = { path = "../cmd-cat", optional = true }
cmd-echo = { path = "../cmd-echo", optional = true }
```

### `crates/robust-cli/src/main.rs`

```rust
use std::env;
use std::path::Path;
use std::process::ExitCode;

fn dispatch(cmd: &str, args: &[String]) -> Option<ExitCode> {
    match cmd {
        #[cfg(feature = "cat")]
        "cat" => Some(cmd_cat::run(args)),
        #[cfg(feature = "echo")]
        "echo" => Some(cmd_echo::run(args)),
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();

    // argv[0] からファイル名部分を取り出す
    let prog_name = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("robust");

    // 1. シンボリックリンク経由（例: ./cat file.txt）
    if prog_name != "robust" {
        if let Some(code) = dispatch(prog_name, &args[1..]) {
            return code;
        }
        eprintln!("robust: applet not found: {prog_name}");
        return ExitCode::FAILURE;
    }

    // 2. 直接実行（例: ./robust cat file.txt）
    if let Some(subcmd) = args.get(1) {
        if subcmd == "--list" {
            #[cfg(feature = "cat")]
            println!("cat");
            #[cfg(feature = "echo")]
            println!("echo");
            return ExitCode::SUCCESS;
        }
        if let Some(code) = dispatch(subcmd, &args[2..]) {
            return code;
        }
        eprintln!("robust: unknown command: {subcmd}");
        return ExitCode::FAILURE;
    }

    eprintln!("usage: robust <command> [args...]");
    eprintln!("       robust --list");
    ExitCode::FAILURE
}
```

### ビルドの使い分け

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

## 5. 今後の拡張アイデア（ネタ帳）

* `--install <dir>` オプションを実装し、指定ディレクトリへシンボリックリンクを一括生成できるようにする。
* FreeBSD 固有機能として、`robust-core` に Capsicum（`cap_enter()`）の本実装を追加する。
* `ls`, `stat`, `wc`, `du` 等に、従来のテキスト出力を壊さない共通の `--json` 構造化出力オプションを組み込む。
* Linux 向けに `musl` ターゲットでの完全静的ビルドを CI に組み込み、`scratch` コンテナで動作確認する。