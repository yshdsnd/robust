# ROBUST ジャンル別ビルド・カスタムビルド・単一バイナリバンドルガイド

ROBUST は全 171 アプレットを含むフルバイナリだけでなく、**ジャンル別バイナリ**、**チェックボックスで選んだ最小カスタムバイナリ**、そして **シェルスクリプト + `rosh` + `bsddialog` + 必要コマンドを 1 ファイルに焼き込んだスタンドアロン実行バイナリ** を作成できます。

---

## 1. 対話型 TUI ビルダー（`scripts/robust-builder.sh`）

引数なしで実行すると、`bsddialog` による対話メニューが起動します。

```sh
sh scripts/robust-builder.sh
```

メニューから以下を選択できます：
1. **Full ROBUST build** — 全アプレット入りリリースバイナリ
2. **Genre profiles** — ジャンル別バイナリをチェックボックスで複数選択してビルド
3. **Custom applet selection** — 全クレートから使いたいものだけをチェックボックスで選んでビルド
4. **Script bundle** — シェルスクリプトと必要コマンド（自動検出可）を 1 バイナリに焼き込み
5. **Distribution package** — 配布用アーカイブ（`.tar.gz` / `.tar.zst` / `SHA256SUMS`）＋ TUI インストーラ `robust-setup` を生成

---

## 2. ジャンル別プロファイル（CLI / Cargo Feature）

`crates/robust-cli/Cargo.toml` に以下の 7 プロファイルが定義されています：

| プロファイル | Cargo Feature | 主な収録コマンド |
| :--- | :--- | :--- |
| `core` | `profile-core` | `rosh`, `ls`, `cp`, `mv`, `rm`, `cat`, `ps`, `kill`, `env`, `uname`, `id` 等 |
| `text` | `profile-text` | `awk`, `sed`, `grep`, `diff`, `patch`, `sort`, `uniq`, `wc`, `less`, `cut`, `tr`, `envsubst` 等 |
| `file` | `profile-file` | `ls`, `cp`, `mv`, `rm`, `find`, `stat`, `du`, `df`, `dd`, `chmod`, `chown` 等 |
| `archive` | `profile-archive` | `tar`, `unzip`, `gzip`, `bzip2`, `xz`, `zstd`, `compress` |
| `process` | `profile-process` | `ps`, `pkill`, `kill`, `env`, `nice`, `timeout`, `rowatch`, `uptime`, `xargs`, `date`, `getent` 等 |
| `hash-encode` | `profile-hash-encode` | `md5`/`sha*`, `cksum`, `base64`/`bintrans`, `hexdump`/`od`, `vis` |
| `tui` | `profile-tui` | `rosh`, `bsddialog`/`dialog`, `clear`, `rustee`, `less`, `rowatch` |

CLI からのビルド例：
```sh
sh scripts/robust-builder.sh profile text -o dist/robust-text
sh scripts/robust-builder.sh custom rosh,ls,cat,grep,awk -o dist/my-mini-robust
```

---

## 3. コンパイル時スクリプト埋め込み（単一バイナリ TUI / CLI 生成）

環境変数 `ROBUST_EMBED_SCRIPT` を指定してビルドすると、スクリプト本文がコンパイル時にバイナリへ直接焼き込まれます。

```sh
# 自動で必要コマンドを検出して単一バイナリ化（例: examples/hello-tui.sh）
sh scripts/robust-builder.sh bundle examples/hello-tui.sh -o dist/hello-tui --auto

# 実行
./dist/hello-tui arg1 arg2
```

### セキュリティ設計
- **末尾追記方式を採用しない**: 通常の `robust` バイナリにはスクリプト自動実行ロジックが一切入らないため、正規バイナリの末尾改ざんによるトロイの木馬化が構造的に不可能です。
- **`setuid` / `setgid` 実行拒否**: 特権ビットが付与された状態では埋め込みスクリプトの実行を拒否します。
- **完全な監査可能性（透過性）**: すべてのバンドルバイナリは、実行せずに中身のスクリプトと収録アプレット一覧を確認できます：
  ```sh
  ./dist/hello-tui --robust-inspect
  # または
  ROBUST_INSPECT=1 ./dist/hello-tui
  ```

---

## 4. ROBUST 配布用パッケージ生成（`dist`）

```sh
sh scripts/robust-builder.sh dist -o dist
```

以下を自動生成します：
- `robust`（フルバイナリ）
- `robust-setup`（`scripts/robust-installer.sh` を Step 2 の埋め込み機能で単一バイナリ化した `bsddialog` TUI インストーラ）
- `robust-<ver>-<arch>-<os>.tar.gz` / `.tar.zst`（ROBUST 自身の `tar` で生成）
- `robust-<ver>-<arch>-<os>.SHA256SUMS`（ROBUST 自身の `sha256sum` で生成）
