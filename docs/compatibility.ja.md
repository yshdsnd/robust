# FreeBSD 互換性リスト (Compatibility List)

[English](compatibility.md) | **日本語**

このドキュメントは、ROBUST の各コマンドと FreeBSD 本家ユーザーランド（FreeBSD 15.x ベース）との互換性状況、および**既知の差異・非互換点・意図的な制限事項**をまとめたものです。

---

## 1. FreeBSD 公式 Kyua テストスイート検証サマリー

FreeBSD 15.x の公式 ATF/Kyua テストスイート（`/usr/tests`）を用いた検証結果です。

| テストスイート | 対象コマンド数 | 結果 | 備考 |
| :--- | :---: | :---: | :--- |
| `/usr/tests/bin`（`sh` 除く） | 20 | **235 / 236 PASS** | スキップ 37 件（root 権限・`gdate`・sparse FS 依存）。残り 1 件は `chmod:v_flag`（FreeBSD 側の既知バグを期待するテストで、ROBUST は仕様通りに動作） |
| `/usr/tests/usr.bin` | 51（`unzip` 含む） | **50 / 51 完全 PASS** | `tar` のみ 38/76 PASS（libarchive 固有の非 tar 形式・外部コーデック等を除くコア機能は全通過）。`awk` (52/52), `diff` (32/32), `grep` (59/59), `ncal` (89/89), `sed` (18/18), `sort` (46/46), `unzip` (31/31) 等は 100% PASS |
| `/usr/tests/sbin/md5` | 1 | **282 / 282 PASS** | BSD 形式・GNU 互換 (`*sum`, `-b`/`-c`/`--ignore-missing`/`U`/`^` モード)・`-x`/`--self-test` 全通過 |
| `/usr/tests/usr.sbin/chown` | 1 | 7 skipped | 全件 root 権限必須のため非特権ユーザーではスキップ |
| FreeBSD 15.2 Jail フル置き換え | 全体 | **起動・運用 PASS** | `/etc/rc`, `service`, `sysrc`, `dbus`, `avahi-daemon`, SSH ログインを CI 含め自動検証 |

---

## 2. 構造上・設計上の既知の差異

### 2.1 マルチコールバイナリ構成による差異
ROBUST を単一マルチコールバイナリ（`robust` + シンボリックリンク）として配備した場合、個別バイナリと以下の差異が生じます。単独バイナリ（`cargo build -p cmd-<name>`）では発生しません。

- **プロセス名 (`comm`)**: `ps -o comm` 等で表示されるプロセス名が、アプレット名ではなく `robust` になる場合があります（例: `/usr/tests/usr.bin/yes` の `argv` テスト）。
- **バイナリ同士の比較**: `diff $(which diff) $(which ls)` のようにコマンドバイナリ自体を比較するテストでは、どちらも同一の `robust` バイナリを指すため「同一ファイル」と判定されます（例: `/usr/tests/usr.bin/diff` の `label` テスト）。

### 2.2 FreeBSD 固有機能と他 OS（Linux / macOS）での差異
- **Capsicum サンドボックス**: FreeBSD 上でのみ `cap_enter(2)` が有効になります（Linux / macOS では no-op）。
- **`chflags` / `ls -lo` / `ps -J`**: ファイルフラグや Jail ID 等は FreeBSD 固有機能のため、Linux / macOS では対象外またはホスト OS の仕様に従います。

---

## 3. コマンド別の既知の差異・未実装機能

実用上の影響度と実装コストの観点から、意図的に省略・簡略化している仕様の一覧です。

### `tar`（`/usr/tests/usr.bin/tar`: 38/76 PASS）
通常の tar アーカイブ作成・展開・一覧・圧縮（`gzip`, `bzip2`, `xz`, `zstd`, `compress` `.Z`）および主要オプション（`-c/-x/-t/-r/-u`, `-C`, `-T`, `-X`, `--exclude`, `--exclude-vcs`, `--strip-components`, `-H/-L/-h`, `-P`, `-O`, `-k`, `-U`, `-n`, `-q`, `-i`, `-b`, `--newer-than`, `--older-than`, `--safe-writes` 等）は互換動作します。以下は libarchive 固有・非 tar 機能のため対象外としています：

| カテゴリ | 未実装・差異の内容 | 実用影響・方針 |
| :--- | :--- | :--- |
| 非 tar 形式 | `mtree`, `cpio` (`newc`), `zip` / 暗号化 `zip` (`--passphrase`) | 低（ZIP 展開は専用 `unzip` アプレットを提供） |
| 外部・特殊コーデック | `grzip`, `lrzip`, `lzip`, `lz4`, `lzma`, `lzop`, `uuencode`/`b64encode` フィルタ | 低（標準の `gz`/`bz2`/`xz`/`zst`/`Z` をサポート） |
| BSD 拡張メタデータ | POSIX ACL (`--acls`), 拡張属性 (`--xattrs`), ファイルフラグ (`--fflags`, `--nodump`) | 中（通常アーカイブ用途では不要。必要時は本家 `bsdtar` を併用） |
| 高度な変換・構文 | `@archive` によるアーカイブ間コピー、ハードリンク対象への `-s` 正規表現変換、自然言語形式の `--mtime` | 低（エポック秒指定の `--mtime` は対応） |
| 表示文字列 | `--help` / `--version` の先頭識別子が `bsdtar` ではなく `tar (ROBUST)` | なし（意図的な表記） |

### `rosh` / `sh`（POSIX シェル）
FreeBSD の `/etc/rc`・`service`・`sysrc` および一般的な POSIX シェルスクリプトは動作します。
- `/usr/tests/bin/sh` に含まれる `ash` 特有の細部（複雑な `alias` 展開のエッジケース、一部の `set -o` 特殊オプション、非対話サブシェル内のジョブ制御細部等）については、100% のバグ互換までは追っていません。
- 対話利用向けの ROBUST 独自拡張（`=cmd` 展開・ゼロ設定 Tab 補完など）はデフォルトまたはオプトインで提供しています。

### `md5` / `sha1` / `sha256` / `sha512`（`/usr/tests/sbin/md5`: 282/282 PASS）
- FreeBSD BSD 形式・GNU 互換モード（`md5sum` / `sha*sum` の `-b`/`-c`/`--tag`/`--zero`/`--ignore-missing`/`U`/`^` モード）・`-x`/`--self-test` すべて Kyua テスト全通過です。

### `ps`
- FreeBSD 環境でのプロセス一覧・`TT`・`STAT`・`-o` フォーマット・`-J` フィルタ等に対応しています。
- `--libxo`（libxo 構造化出力。代わりに ROBUST の `--json` を提供）および `-M core` / `-N system`（カーネルクラッシュダンプ解析）は対象外です。

### `sort`
- FreeBSD Kyua テスト **46/46 PASS**（ロケール月名 `-M`、任意精度 `-n`、生バイト `-d/-f/-i`、旧式 `+POS1 [-POS2]` 含む）。
- 実装はインメモリソートのため、`-T dir`（一時ディレクトリ）および `-S size`（バッファサイズ）は互換性のため受理しますが、RAM を超える超巨大ファイルの外部マージソートは行いません。

### `diff`
- FreeBSD Kyua テスト **32/32 PASS**（Unified/Context/Normal/Ed/RCS/Ifdef/Side-by-Side/Group-Format、関数見出し `-p`、ナノ秒タイムスタンプ、ディレクトリループ検出含む）。
- `-l`（`pr` ページネーション）および `-A algo`（アルゴリズム切替）はオプションを受理しますが、常に Myers O(ND) アルゴリズムで直接出力します。

### `grep` / `egrep` / `fgrep` / `rgrep`
- FreeBSD Kyua テスト **59/59 PASS**。
- 正規表現エンジンには線形時間で安全な Rust `regex` クレート（+ BRE→ERE 変換）を使用しているため、複雑な後方参照（`\1` 等）を含む一部パターンは本家 POSIX regex と挙動が異なる場合があります。

### `rustee` / `rowatch` / `unzip`（ROBUST 固有・拡張ユーティリティ）
- **`rustee`**: FreeBSD の `ee` 代替として設計された軽量エディタ（Markdown プレビュー付き）であり、`ee` と全キーバインド完全一致ではありません。
- **`rowatch`**: Linux `procps` の `watch` に着想を得た定期実行コマンドです。FreeBSD 本家の `watch(8)`（TTY スヌーピング）との名前衝突を避けるため `rowatch` としています。
- **`unzip`**: FreeBSD Kyua テスト **31/31 PASS** に加え、Windows 製 ZIP の Shift_JIS (CP932) ファイル名自動 UTF-8 変換に対応しています。

---

## 4. 残存非互換の優先度・方針まとめ

| 優先度 | 対象 | 方針 |
| :--- | :--- | :--- |
| **対応不要（設計上・対象外）** | マルチコール `comm` / `which` 比較、`tar` の非 tar 形式・外部コーデック・`bsdtar` 文字列、`ps --libxo` / `-M/-N`、`chmod:v_flag`（本家バグ再現） | 本ドキュメントに記載のうえ現行仕様を維持 |
| **実用上問題なし（低優先）** | `sort` の外部マージソート、`diff -l` ページネーション、`rosh` の `ash` 極小エッジケース、`tar` の ACL/xattr/fflags | 実運用で必要になった際に個別検討 |
| **改善余地あり（中優先）** | `tar` の `-s` ハードリンク変換・`@archive` | 要望やテスト要件に応じて今後対応可能 |
