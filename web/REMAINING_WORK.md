# Web版の完全同等化に向けた残作業

**完全同等化は未完了。PRはDraftを維持する。** この文書は引き継ぎ用の残作業一覧であり、以下の機能を実装済みとするものではない。

## 合意済みの方針

- Windows／Linuxに対応し、サーバーとクライアントをRustで実装する。ブラウザ側はGPUIをWebAssemblyにコンパイルし、既存エンジン・モデルを共有する。
- 認証はCloudflare Access側で行う。アプリのログイン機能は追加しない。
- 「ターミナルで開く」は、VS Codeのように**ブラウザ内に表示するターミナル**で対応する（実装済み。下記の優先度0を参照）。
- **「既定アプリで開く」は対応対象外**。ブラウザ端末またはサーバーの既定アプリを起動する機能は実装しない。
- **Windowsの仮想ディスプレイ（アプリ画面をブラウザに送って操作する機能）は見送り**。IddCxドライバーの署名、同じセッションでの入力の共有、ロック画面／UACを操作できない制約があるため。
- それ以外のネイティブ機能は対応状況を確認して同等化する。依存クレートをリンクしただけで実装済みと扱わない。

## 実装済みの土台

詳細と制約は[README](README.md)の機能表を参照。

- ネイティブの検索・フィルター・ソート、バックグラウンド索引、監視、タブ／分割／Miller列、写真マソンリー。
- ローカルのファイル操作、競合選択、Undo／Redo、ドライブ単位のキュー、停止／再開／キャンセル、ジョブ履歴、ZIP作成／展開、検証。
- テキスト選択とコピー、構文強調、Markdown、Office、RAW、画像、PDFページ操作、アーカイブ一覧、ブラウザ音声／動画再生。
- SFTP／WebDAVの接続保存・再接続・削除、SSHホスト鍵確認と信頼済みホスト鍵の一覧・削除、相互転送、リモートメディアのRange転送。
- 設定・セッション・ワークスペース・お気に入り・棚の保存、プロパティ表示、SHA-256。
- 今回は、既存frecencyモデルによる訪問履歴の保存・ランキング・無効化・消去と、インストール済み`arke-indexd`への接続を追加。ジャーナルが利用できなければ既存の走査／監視にフォールバックする。

## 優先度0：ブラウザ内ターミナル

仕様（キー、コピー／ペースト、寿命、セキュリティ）は[README](README.md)の「Embedded terminal」に記載。

- [x] RustサーバーにLinux PTY／Windows ConPTYのセッションを実装する（`portable-pty`、[セッション](../crates/server/src/terminals.rs)、[WebSocket](../crates/server/src/terminal_socket.rs)）。出力1 MiBを保持して再接続時に再送する。`--no-terminal`で無効化できる。
- [x] Rust/WASMクライアントにターミナルペインを実装し、現在のフォルダーから開けるようにする（サイドバーの「Terminal」、Ctrl+`、Ctrl+Shift+`で追加）。外部ターミナルは起動しない。
- [x] 入出力、サイズ変更、制御文字、Ctrl+C、コピー／ペースト、IME、フォーカス移動、複数セッション（タブ）、終了・切断・再接続時のプロセス寿命を定義して実装する。
  - 接続のないセッションは30分で終了する。終了済みセッションは10分間一覧に残る。上限は16セッション。
  - LinuxではClose時にセッション内の全プロセスへSIGHUP、続いてSIGKILLを送る。
  - ConPTY起動時のカーソル位置問い合わせにはサーバーが応答する。再送された出力内の問い合わせにクライアントは応答しない。
  - ロケール未設定のサーバーでは`LANG=C.UTF-8`を設定する。未設定だと日本語入力がreadlineのMetaキーとして解釈される。
- [x] WebSocketは同一オリジン（`Origin`と`Host`／`X-Forwarded-Host`の一致）のみ受け付ける。追加のアプリ認証は設けない。
- [ ] Cloudflare Access／cloudflared経由で、実環境のWebSocket接続と再接続を確認する。
- [x] Linuxで、対話シェル、Ctrl+C、日本語入力、履歴、vi、ペースト、範囲選択コピー、リサイズ、リロード後の再接続、非表示を実ブラウザ（Chromium）で検証する（`web/terminal-smoke.cjs`）。
- [ ] Windowsで、PowerShell／cmdと全画面アプリ（例：`edit`、`vim`）を実ブラウザで操作して検証する。
  - ConPTYの入出力・リサイズ・終了コードは統合テスト（`crates/server/tests/terminal.rs`）でCIが確認する。
  - Close時、シェルが起動したコンソール外のプロセスまで終了するかは未確認。
- [ ] 全画面アプリへのマウスイベント送信、ドックの高さ変更、フォント設定は未対応。

## 優先度1：操作と転送の不足・不整合

| 項目 | 現状／残作業 | 受け入れ条件 |
| --- | --- | --- |
| 大容量・フォルダー転送 | アップロードは8 MiBずつの分割送信でサイズ上限なし（Cloudflareのリクエスト上限も回避）。ファイル・フォルダー（選択・ドロップ）に対応し、進捗表示と取り消し、途切れた分割の再送、同名ファイルの保護あり。フォルダーや複数選択はサーバーが送りながら作るZIPで一括ダウンロード（進捗・取り消しはブラウザーのダウンロード一覧） | 実運用のCloudflare経由で数GB級の転送を確認する |
| リモート操作 | 上書き拒否が基本で、ローカル同等の競合選択／マージは未接続。リモートジョブにはUndoがない | 元アプリの対応範囲と照合し、競合の事前確認・選択・部分成功時の状態を揃える。Undoの可否を操作ごとに正しく表示する |
| 接続管理 | パスワード・保存資格情報・SSHエージェント・ホスト鍵確認に加え、サーバーのアカウントの`~/.ssh`にある秘密鍵（パスフレーズ付きも可）で接続できる。鍵そのものはブラウザに送らない。信頼済みのSSHホスト鍵を指紋付きで一覧し、確認のうえ削除できる（次回の接続で改めて確認する） | 既存の接続オプションを照合して不足を実装する |
| メタデータ | プロパティは主に表示。ごみ箱は、共有フォルダーから削除した項目の一覧・復元・完全削除・空にするをサイドバーの「Recycle Bin」から操作できる（Linuxのごみ箱とWindowsのごみ箱、共有フォルダー外の項目は見せない） | 元アプリが持つ属性／権限編集をOS別に接続する |

- [x] Undoを途中で取り消し／失敗したときは、まだ戻していない項目だけを元ジョブに残し、全部戻ったときだけRedo可能にする。
- [x] Linuxでは`:`と`\`を含む名前を扱う（拒否はWindowsだけ）。索引検索もLinuxの名前の`\`を区切りにしない。
- [x] 表示設定（表示形式・並べ替え・隠しファイル）を変えると、ほかのタブはそのタブを開いたときに読み直す。

## 優先度1：画面・検索・プレビューの同等化

- [x] 画面構成をデスクトップ版（`.github/assets/hero.webp`）に揃える。窓枠上のサイドバー（Home、お気に入り、接続、シェルフ、タブ、Terminal、Settings）、検索ボックスの上部バー、角丸の紙面カードにパンくずのパスバー・アイコンのツールバー・Moreメニュー・並べ替え可能な詳細列（Windowsと同じ種類名と日時表記）・ステータスバーを置く。設定・接続・プロパティ・ジョブ履歴・シェルフ・競合はラベル付きの行を持つシートにする。アイコン表示は種類別の色付きアイコンとサムネイル、狭い画面では日付・種類列を隠し、サイドバーをドロワーにする。4つのブラウザスモーク（`web/*.cjs`）を新しい配置で通す。
- [x] ファイル一覧の右クリックメニュー（項目用とフォルダー背景用）、Home画面（お気に入りのカード、This server・保存済み接続・接続追加、最近のフォルダー／ファイル）、サイドバーのお気に入りのドラッグ並べ替え、ファイルのドラッグ＆ドロップ（フォルダー・お気に入り・ペインへ移動、Ctrlでコピー、PCからのドロップでアップロード）を入れた。
- [ ] 全コマンド／キー割り当て／コンテキストメニュー／Home・サイドバーを棚卸しし、Web画面への到達経路と挙動を対応付ける。ブラウザ予約キーには画面内の代替操作を設ける。
- [ ] カスタム列・グループ化・複合ソート・フォルダー別設定、写真タイムライン等の残る表示機能を接続する。写真マソンリー自体は共有済み。
- [ ] 監視による全件再取得を差分更新と照合し、大きな一覧で選択・スクロール・更新速度を確認する。
- [ ] 検索の残るネイティブ設定・操作と、訪問履歴設定のブラウザ操作を検証する。
- [ ] テキストの検索・折り返し・文字コード・全ファイルのページ読み込み等、残るプレビュー操作を接続する。
- [ ] SVG／PSD／AI／EPUB／フォント等、残る形式をネイティブと形式ごとに照合し、未接続のレンダラー・操作を実装する。元アプリにもない対応を同等化の要件と混同しない。
- [ ] アーカイブ内の移動・ファイルを開く・選択展開を揃える。（展開時のパスワードは、ジョブが「パスワードが必要」で失敗するとシートで尋ねて同じ展開先へやり直すようにした。）
- [ ] ブラウザで再生できないコーデックを確認し、ネイティブで再生できる形式にはサーバー側変換等の対応を決める。
- [ ] 別ウィンドウ／Quick Look操作を、ブラウザの1つのGPUIウィンドウ内で同等に操作できるようにする。

## 優先度2：設定・OS機能・検証

- [ ] 全設定と保存項目、お気に入り／ワークスペース管理・復元をネイティブと照合する。部分的な保存を設定全体の同等化完了と扱わない。
- [ ] 日本語を含むローカライズ、IME、キーボード操作、読み上げ、タッチ／モバイルを検証する。
- [ ] デバイス／マウント／MTP等のホスト機能について元アプリの対応範囲を確認し、対応可能な操作を明示的なcapabilityとUIに接続する。「既定アプリで開く」だけは合意により対象外。
- [ ] 実際にインストールしたWindows MFT／USNとLinux fanotifyサービスで、初回走査・リプレイ・ライブ追従・切断・再起動を検証する。今回は既存クライアントを接続した段階で、実サービスでの確認は未実施。
- [ ] `smoke.cjs`／`feature-smoke.cjs`／`parity-smoke.cjs`をCIに組み込み、画面・キーボード操作の回帰検出を継続する。
- [ ] OS別の全機能チェックリストを作り、実ブラウザで一巡する。大量ファイル・大容量ファイル・複数クライアントでも検証する。

## Pure Rust化（FFmpeg・外部ツール依存の除去）

**実施済み**

- 動画・音声の詳細（解像度・長さ・ビットレート）：FFmpegの`ffprobe`とGStreamerのdiscoverer（`arke-video-host --details`）を廃止し、[`arke-formats::media`](../crates/formats/src/media.rs)に置き換えた。MP4／MOV／M4A（断片化MP4を含む）、Matroska／WebM、AVI、ASF（WMV／WMA）、MPEG-TSは自前のコンテナパーサー、MP3／FLAC／Ogg／WAV／ADTS AACはSymphonia（MPL-2.0）のデマルチプレクサーで読む。デコードは行わない。ffmpegで生成した17形式で`ffprobe`の値と照合し、壊れた・途中で切れたファイル3,621件でハングやクラッシュがないことを確認した。
- PDF描画：popplerの`pdftoppm`／`pdfinfo`を廃止し、[`arke-formats::pdf`](../crates/formats/src/pdf.rs)（hayro、MIT/Apache-2.0）に置き換えた。Webサーバーのページ送り・サムネイルとLinuxデスクトップのプレビューが対象。埋め込まれていない日中韓フォントはシステムのフォントフォルダー（Noto CJK、IPA、WenQuanYi等）から補う。CIの`poppler-utils`インストールも削除した。
- Linuxデスクトップのフォント選択：GPUIがfont-kit経由でリンクしていたFreeType（C）を除いた。ファミリー内の太さ・スタイルの選択（CSS Fonts 3 §5.2）を[`third_party/gpui-pre-wgpu`](../third_party/README.md)に自前で実装し、font-kitの結果と20万通りのランダムな組み合わせで一致することを確認した。`arke`がリンクするのはxkbcommon、xcb、glibcのみになった。
- WebサーバーのPDFプレビュー・サムネイル：Windowsでも`Windows.Data.Pdf`ではなくhayroで描画し、全OSで同じ描画結果にした。埋め込みのない日中韓フォントはWindowsの標準フォント（游ゴシック、MSゴシック、Microsoft YaHei、SimSun、Microsoft JhengHei、MingLiU、Malgun Gothic、Gulim）でも補う。
- MPEG-TSの解像度：コンテナに記録がないため、PAT→PMTで映像PIDを見つけ、H.264／HEVCのSPS（指数ゴロム符号、スケーリングリスト、クロッピング・適合ウィンドウ、インターレース）とMPEG-2のシーケンスヘッダーを自前で解析する（[`media/sps.rs`](../crates/formats/src/media/sps.rs)）。ffmpegで作った11種類（4:2:0／4:2:2／4:4:4、10ビット、奇数サイズ、インターレース、M2TS）で`ffprobe`と一致し、壊したファイル660件でもハングやクラッシュはない。
- SSHの暗号：russhが要求するringを除いた。russh 0.66.1を[`third_party/russh`](../third_party/README.md)に取り込み、ringの代わりにRustCrypto（aes-gcm、chacha20、poly1305）を使う`rustcrypto`バックエンドを自作した（`chacha20-poly1305@openssh.com`はOpenSSHの仕様どおり2つの鍵で長さと本体を暗号化し、タグを定数時間で検証してから復号）。RSA鍵の署名はrsa 0.10（crypto-bigint、RUSTSEC-2023-0071の対象外）に移した。OpenSSH 9.6のsshdで暗号ごとに接続とRSA鍵ログインを確認した。
- TLSの暗号（Linuxデスクトップの更新確認・WebDAV）：ureqのrustlsをringからRustCryptoのプロバイダー（rustls-rustcrypto）に替えた。同プロバイダーにない、ringと同じ検査を[`linux/tls.rs`](../crates/platform/src/linux/tls.rs)で加えた：2048ビット未満のRSA鍵の署名を拒否し、X25519の共有秘密がすべて0なら失敗させる（RFC 8446 §7.4.2）。これで依存関係からringがなくなった。

**Pure Rust化していない部分（理由）**

| 部分 | 理由・扱い |
| --- | --- |
| Quick Lookの動画再生・動画サムネイル（`arke-video-host`、GStreamer。H.264等は`gstreamer1.0-libav`＝FFmpeg経由） | H.264／HEVC／VP9に実用品質のPure Rustデコーダーが存在しない（AV1のrav1dのみ）。別プロセスの任意機能で、未インストールでもArkeは動作しポスターフレームを表示する。Pure Rustデコーダーが成熟したら置き換える |
| Linux GUIのシステムライブラリ（xcb、Wayland、Vulkan） | X11・Wayland・GPUドライバーとの接続口そのもので、Pure Rustでの置き換えは原理的にできない（Wayland・VulkanはGPUIが実行時に読み込み、`arke`がリンクするのはxcbのみ） |
| キーボード配列（xkbcommon） | Pure Rust実装のkbvm（MIT/Apache-2.0、Jayコンポジターが採用）を評価した。Waylandの配列読み込み・状態管理・Compose（デッドキー）は置き換えられるが、X11から配列を読み込む部分がx11rb 0.14を要求し、GPUIとArkeのx11rb 0.13と合わない。GPUI内の97か所の呼び出しを書き換えると、日本語入力の前後で使うキー処理を実機のX11／Waylandで確認できないまま変えることになるため、今回は見送った。手順：x11rbを0.14に上げる → gpui-pre-linuxの`keyboard`まわりをkbvmの`StateMachine`／`LookupTable`／`ComposeTable`に置き換える → Xvfbとweston（headless）上でキー入力・修飾キー・デッドキー・配列切り替えを確認する |
| WindowsデスクトップアプリのPDF描画・メディア情報（Windows.Data.Pdf、プロパティシステム） | Windowsに標準で入っているOSのAPIで、追加のCライブラリや外部プログラムではない。`arke.exe`のサイズを増やさないため、デスクトップアプリでは使い続ける。Webサーバーは全OSでhayroを使う（下記） |

- [ ] `THIRD_PARTY_LICENSES.md`を`cargo xtask licenses`（cargo-about）で再生成する。今回は環境にcargo-aboutがなく未実施。`THIRD_PARTY_NOTICES.md`にはSymphonia、hayroと同梱フォント（Foxit）・CMap（Adobe）のライセンスを追記済み。
- [ ] rustls-rustcryptoはプレリリース（0.1.0-pre.0）。正式版が出たら更新し、`linux/tls.rs`の検査が上流に入っていれば外す。RustCryptoのAES-GCMはソフトウェア実装でも定数時間だが、ringより遅い。更新ファイルの取得速度を実機で確認する。
- [ ] hayroはプロセス内で描画する（popplerは8秒の制限時間つき別プロセスだった）。panicは捕捉するが、極端に重いPDFでの描画時間を実ファイルで確認する。

## 検証済みの範囲と完了条件

今回のソース変更では、`cargo fmt --all --check`とクライアント／プロトコル／サーバーのネイティブテスト30件が成功した。訪問履歴の再起動後の保持、無効化、消去、ルート外アクセス拒否も含む。ネイティブおよびWASMのClippyとWASMビルドも成功した。

直前のコミット`24f2deac`では[Windows／Linux／WASMのCI](https://github.com/ykwyuta/Arke/actions/runs/49093566567)が成功している。このCI結果と既存のブラウザスモーク成功は、今回追加した履歴UIや実ジャーナルの検証を代替しない。今回のコミットのCI結果はPR側で確認する。

Officeは元アプリ同様のテキスト主体のOOXMLプレビューで、旧DOC／XLS／PPTやOpenDocumentには未対応。RAWは埋め込みJPEGでありセンサーデータの現像は行わない。これらは既存機能の制約として区別する。

ブラウザ内ターミナルの追加分も確認済み。
- `cargo fmt --all --check`、サーバー／プロトコルのClippy（Linux、およびWindowsターゲットのテスト込み）、WASMクライアントのClippyが成功した。
- ネイティブテストが成功した。キー変換・ペースト・問い合わせ応答・選択・色のユニットテスト8件、PTYの統合テスト3件、サーバーのユニットテストを含む。
- Chromiumでの`web/terminal-smoke.cjs`が2回連続で成功した。

完了には上記の不足を解消し、ネイティブ全機能との対応表について両OSで受け入れ確認が必要。ブラウザ内ターミナルも対象に含める。

## 主な実装入口

- [ブラウザ本体](../crates/client/src/browser.rs)、[状態・設定](../crates/client/src/browser/state.rs)、[ツール](../crates/client/src/browser/tools.rs)
- [型付きプロトコル](../crates/protocol/src/lib.rs)、[設定・索引状態](../crates/protocol/src/workspace.rs)
- [サービス](../crates/server/src/service.rs)、[操作キュー・Undo](../crates/server/src/jobs.rs)、[ルート検証](../crates/server/src/root.rs)
- [索引・設定](../crates/server/src/workspace.rs)、[訪問履歴](../crates/server/src/history.rs)、[受け入れテスト](../crates/server/tests/parity.rs)
- ターミナル：[サーバーのセッション](../crates/server/src/terminals.rs)、[WebSocket](../crates/server/src/terminal_socket.rs)、[プロトコル](../crates/protocol/src/terminal.rs)、[パネル](../crates/client/src/terminal.rs)、[エミュレーター・キー変換](../crates/client/src/terminal_core.rs)、[統合テスト](../crates/server/tests/terminal.rs)
