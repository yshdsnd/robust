# ROBUST バージョニングポリシー (Versioning Policy)

ROBUST では、**本体 (`robust-cli`)**・**共通基盤 (`robust-core`)**・**各コマンドクレート (`crates/cmd-*`)** のそれぞれが独立したセマンティックバージョン（`MAJOR.MINOR.PATCH`）を持ちます。

ベースラインは **`0.2.0`**（全 163 アプレット実装＋FreeBSD 15.2 Jail フル置き換え稼働＋GitHub Actions CI 整備完了時点）とします。

---

## 1. バージョン更新ルール

| 変更の種類 | 上げる桁 | 例 |
| :--- | :--- | :--- |
| **バグ修正・互換性修正・小さな改善** | **PATCH**（末尾を +1） | `0.2.0` → `0.2.1` |
| **新機能追加・独自拡張オプション追加・新コマンド追加** | **MINOR**（中央を +1、PATCH は `0`） | `0.2.3` → `0.3.0` |
| **破壊的変更**（CLI 仕様や互換性の大きな変更） | **MAJOR**（先頭を +1） | `0.x.y` → `1.0.0` |

### 適用対象ごとの運用
1. **各コマンドクレート (`crates/cmd-*/Cargo.toml`)**
   - コマンドに修正・機能追加を行ったら、**変更した該当クレートの `Cargo.toml` の `version` を更新**します（例: `cmd-find` のバグ修正なら `crates/cmd-find/Cargo.toml` を `0.2.0` → `0.2.1`）。
   - 複数アプレットを共有するクレート（例: `cmd-grep` → `grep`/`egrep`/`fgrep`、`cmd-md5` → `md5`/`sha256` 等）では、同一クレート内のアプレットが同じバージョンを共有します。
2. **本体 (`crates/robust-cli/Cargo.toml` およびルート `Cargo.toml`)**
   - `robust-cli` 自体の変更や、いずれかのコマンドクレート・`robust-core` の更新を取り込むリリース/PR では、`crates/robust-cli/Cargo.toml` の `version` の末尾も +1（または機能追加なら MINOR +1）します。
3. **共通基盤 (`crates/robust-core/Cargo.toml`)**
   - `robust-core` にバグ修正・機能追加を行った場合は `crates/robust-core/Cargo.toml` のバージョンを更新します。
4. **ドキュメントのみ・CI 設定のみの変更**
   - バイナリ挙動に影響しないドキュメント修正や CI 調整ではバージョンを上げなくても構いません。

---

## 2. バージョンの確認方法

`robust-cli` はビルド時 (`build.rs`) に全 `crates/cmd-*/Cargo.toml` から各コマンドのバージョンを自動収集してバイナリに埋め込みます。

```sh
# 本体バージョンの確認
robust --version
robust --info

# 各コマンドのバージョン一覧を表示
robust --list --version
robust --list -v

# バージョン・カテゴリ・Capsicum・拡張オプションの一覧テーブル
robust --list --long
robust --list -l

# JSON 形式で各コマンドのバージョンを取得
robust --list --json
```
