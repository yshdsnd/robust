# ROBUST 独自拡張アイデアリスト

ROBUST は **「デフォルト動作は FreeBSD 本家コマンドと完全互換」** を大原則としつつ、Rust で新規実装するからこそ実現できるモダンで便利な **ROBUST 独自拡張** を段階的に追加していく。

## 1. 独自拡張の設計ポリシー

1. **デフォルトは FreeBSD 100% 互換**
   * 既存シェルスクリプトや FreeBSD ATF テストを一切壊さない。
2. **ロングオプションで明示的にオプトイン**
   * `--json`, `--unicode`, `--parallel`, `--color` のようにロングオプションで提供し、FreeBSD 本家の短オプション体系と将来にわたって衝突させない。
3. **各アプレットの `--help` による拡張オプション案内**
   * 独自拡張を備えたアプレットは `--help` に対応し、標準の FreeBSD `usage:` に続けて `ROBUST extensions:` セクションで独自拡張オプションと説明を表示する（本家コマンドの短オプションや通常のエラー時 `usage:` には影響を与えない）。
4. **極小バイナリサイズとの両立**
   * 外部依存が大きい拡張（例: `rayon` 並列化や高度な Unicode テーブル等）は Cargo Feature Flag（例: `ext-parallel`, `ext-unicode`）で切り離し可能にし、「超極小 Jail 向けビルド」の軽さを損なわない。
5. **進捗ステータス凡例**
   * ✅ 実装済み / ⬜ 未着手（本家互換実装の完了後に順次追加）

---

## 2. 横断的な共通拡張（複数コマンド共通）

| 状態 | 拡張オプション | 概要 | 主な対象コマンド |
| :---: | :--- | :--- | :--- |
| ⬜ | `--json` | 従来のテキスト出力を壊さず構造化 JSON で出力（依存ゼロの軽量シリアライザで実現。FreeBSD `libxo` の思想をシンプルに展開） | `wc`, `stat`, `ls`, `du`, `df`, `id`, `uname`, `cksum`, `md5`/`sha256`, `which`, `printenv`, `hostname`, `nproc`, `realpath`, `uniq`, `tsort`, `grep`, `find` |
| ⬜ | `--unicode` | Unicode 空白（全角スペース `U+3000` 等）・East Asian Width（全角幅 2）・書記素クラスタ（絵文字/結合文字）を厳密に扱う | `tsort`, `fold`, `colrm`, `expand`, `unexpand`, `rev`, `cut`, `wc`, `tr` |
| ⬜ | `--parallel` / `--threads <N>` | `rayon` や SIMD を用いたマルチスレッド並列処理・高速化 | `wc`, `grep`, `sort`, `find`, `md5`/`sha256`, `cksum` |
| ⬜ | `--color[=auto\|always\|never]` | 制御文字・差分・マッチ箇所・複数ファイルヘッダなどの視認性向上 | `cat` (`-v`/`-E`/`-T`), `head`, `tail`, `grep`, `diff`, `ls` |
| ✅ | `robust --install` | 全アプレットのシンボリックリンク一括生成（`--copy`, `--force` 対応） | `robust-cli` |
| ✅ | `robust --uninstall` / `--info` / `--list` | 配置したリンクの安全な一括削除、`--info [--json]` でのビルド/Capsicum/件数表示、`--list [-l\|--long] [--json] [--extensions]` でのカテゴリ・Capsicum・拡張一覧表示 | `robust-cli` |

---

## 3. コマンド別 独自拡張リスト

### テキスト・ストリーム処理

| 状態 | コマンド | 拡張オプション | 内容 |
| :---: | :--- | :--- | :--- |
| ✅ | `tsort` | `--unicode`, `--json`, `--dot`, `--mermaid`, `--help` | 全角スペース等の Unicode 空白区切り対応 / ソート結果と検出サイクルの JSON 出力 / Graphviz DOT・Mermaid (`flowchart TD`) 形式でのグラフ出力 |
| 🚧 | `wc` | `--json` (✅), `--help` (✅), `--parallel` (⬜) | ファイル別・合計の構造化 JSON 出力 / 複数ファイル・大容量入力の並列カウント |
| ✅ | `cat` | `--color[=auto\|always\|never]`, `--help` | `-v` / `-E` / `-T` / `-A` での不可視文字・行末 `$`・タブ `^I` を色分け強調 |
| ✅ | `rev` | `--grapheme`, `--help` | UTF-8 書記素クラスタ単位で反転（絵文字 ZWJ・結合濁点等を壊さない） |
| ✅ | `fold` | `--unicode`, `--help` | East Asian Width に基づく全角幅 2 の厳密折り返し |
| ✅ | `colrm` | `--unicode`, `--help` | East Asian Width に基づく全角幅 2 のカラム削除 |
| ✅ | `expand` / `unexpand` | `--unicode`, `--help` | 全角幅 2 を考慮したタブ展開・圧縮 |
| ✅ | `cut` | `--complement`, `--output-delimiter=<str>`, `--help` | 指定外フィールドの抽出・出力区切り文字列の任意指定 |
| ✅ | `uniq` | `--json`, `--help` | 各行と出現回数の JSON 配列出力 |
| ✅ | `head` / `tail` | `--color[=auto\|always\|never]`, `--help` | 複数ファイル時の `==> filename <==` ヘッダ色付け |
| 🚧 | `grep` | `--json` (✅), `--color` (✅), `--help` (✅), `--parallel` (⬜) | マルチスレッド並列検索・マッチ行/位置の JSON 出力・カラー強調 |
| ⬜ | `sort` | `--parallel` | 並列マージソート |
| ✅ | `diff` | `--color[=auto\|always\|never]`, `--json`, `--help` | カラー unified/normal diff・差分ハンクの JSON 出力 |

### パス・環境・ユーティリティ

| 状態 | コマンド | 拡張オプション | 内容 |
| :---: | :--- | :--- | :--- |
| ✅ | `printenv` | `--json`, `--sort`, `--help` | 環境変数を JSON オブジェクトで出力 / キー名昇順ソート出力 |
| ✅ | `which` | `--json`, `--resolve`, `--help` | 検出結果の JSON 出力 / シンボリックリンク解決後の実体パス併記 |
| ✅ | `realpath` | `--relative-to=<dir>`, `--help` | 指定ディレクトリからの相対パスを計算して出力 |
| ✅ | `sleep` | `--until <HH:MM\|ISO8601>`, `--help` | 指定時刻までスリープ |
| ✅ | `hostname` / `nproc` / `uname` / `id` / `date` | `--json`, `--help` | ホスト・CPU・カーネル・ユーザー/グループ・日時情報の JSON 出力 |

### ファイル・システム・ハッシュ（今後実装予定コマンド）

| 状態 | コマンド | 拡張オプション | 内容 |
| :---: | :--- | :--- | :--- |
| ✅ | `stat` / `ls` / `du` / `df` | `--json`, `--help` (`ls` は `--color` も対応) | ファイルメタデータ・容量・マウント情報の構造化 JSON 出力 |
| ✅ | `ps` / `pgrep` | `--json`, `--tree` (`ps`), `--help` | プロセス一覧・検索結果の構造化 JSON 出力 / 親子関係ツリー表示 |
| 🚧 | `find` | `--json` (✅), `--help` (✅), `--parallel` (⬜) | 並列ディレクトリ走査・結果の JSON 出力 |
| 🚧 | `md5` / `sha256` / `cksum` | `--json` (`md5`/`sha*` ✅), `--help` (`md5`/`sha*` ✅), `--parallel` (⬜) | 複数ファイルの並列ハッシュ計算・JSON 出力 |

---

## 4. ROBUST 独自アプレット（FreeBSD 非標準・実用追加）

ワンバイナリで極小 Jail やレスキュー環境を完結させるための、ROBUST オリジナルの軽量アプレット構想（Cargo Feature Flag で着脱可能）。

| 状態 | アプレット名 | 概要 |
| :---: | :--- | :--- |
| ⬜ | **`rustee`** | **Rust + FreeBSD `ee`** に由来する超軽量コンソールテキストエディタ（600〜800 LOC 規模・外部依存ゼロ）。`termios` + ANSI 直描画・UTF-8 対応・画面下ショートカット常時表示（保存・終了・検索・行ジャンプ・行切り取り）で、Jail 内の設定ファイル編集を `vi`/`ee` なしで完結させる。 |
| ⬜ | **`rosh`** | **ROBUST Shell** — POSIX sh 実用コア（パイプ・リダイレクト・ヒアドキュメント・変数/算術/コマンド置換・制御構文・主要ビルトイン）＋ ROBUST 独自拡張（内蔵アプレット直接実行・対話履歴/補完・`--strict`）を備えた軽量シェル。`sh` リンク起動時は純 POSIX 互換モードで動作し、ワンバイナリ Jail の完結を目指す。 |

---

## 5. パッケージング・ビルド構成アイデア（完成後フェーズ）

| 状態 | アイデア | 概要 |
| :---: | :--- | :--- |
| ⬜ | **カテゴリ別分割バイナリ（`robust-text`, `robust-fileutils`, `robust-archive` 等）** | コマンド数の増加に伴い、全入り 1 バイナリだけでなく Cargo Feature グループ（`text`, `file`, `path`, `process`, `system`, `encode`, `hash`, `archive`, `misc`, `minimal-jail` 等）でジャンル別バイナリを切り出し可能にする。`robust-cli` 側で `argv[0]` が `robust-*` の場合も親バイナリ扱いとすることで、`robust-archive --install /usr/local/bin` のように部分導入・部分管理が可能になる。 |
