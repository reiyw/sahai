# Sahai

人間の判断が必要な案件を集める GPUI デスクトップアプリ。現在は、最初の連携先として T3 Code を扱います。

## 入手

[Releases](https://github.com/reiyw/sahai/releases) から、Windows 版（`sahai-windows-x86_64.zip`）または macOS 版（Apple Silicon 用、`sahai-macos-aarch64.tar.gz`）をダウンロードします。どちらも署名していません。

- Windows では、初回起動時に SmartScreen の警告が出ます。「詳細情報」から実行してください。
- macOS では、ブラウザでダウンロードしたファイルに付く隔離属性のせいで Gatekeeper が起動を止めます。展開後に `xattr -d com.apple.quarantine sahai` を実行してください。

## 起動

T3 Code のサーバーに、T3 が外部のアプリ向けに用意している MCP（`<サーバー>/mcp`）で接続します。T3 CLI は要りません。

```sh
sahai                                     # サーバーのすべてのプロジェクト
sahai /path/to/project-a project-b-id     # 指定したプロジェクトだけ
```

引数は、サーバー上のプロジェクトの ID、フォルダーのパス、またはその中のパスです。パスはサーバー側のものとして比べ、シンボリックリンクは解決しません。

初回は、サインイン画面にサーバーのアドレスを入れて「ブラウザーでサインイン」を押します。既定は同じマシンの T3（`http://127.0.0.1:3773`）で、環境変数 `T3_SERVER` で変えられます。ブラウザーに T3 の承認ページが開くので、そこで承認します。

- 承認には、そのブラウザーが T3 にサインイン済みであるか、ペアリングコード（`t3 auth pairing create`、または T3 の Settings → Sharing & access）が要ります。
- アクセスは、送信もするので読み取りのみではなく、操作できる権限で承認してください。
- 承認すると、ブラウザーは Sahai が `127.0.0.1` の空きポートで待ち受けているアドレスに戻ります。Sahai はそこでコードを受け取り、トークンに替えます。
- T3 はリフレッシュトークンを出さないので、トークンの期限（30 日）が来たらサインイン画面に戻ります。T3 側で取り消したときも同じです。

### 別のマシンの T3 につなぐ

T3 の OAuth は、`https` か `localhost` のアドレスでしか通りません。LAN の `http` では使えないので、Tailscale Serve で T3 を `https` で公開して使います。

1. tailnet で MagicDNS と HTTPS 証明書を有効にします。
2. T3 のマシンで `t3 serve --tailscale-serve` を使うか、T3 の Settings → Sharing & access → Tailscale HTTPS を有効にします。
3. Sahai のサインイン画面に `https://<マシン名>.<tailnet>.ts.net` を入れます。

この経路は、まだ実機で試していません。

## 操作

- **要対応**には、入力・承認待ちを先頭に、返答や失敗の未確認項目が並びます。**すべて**では実行中や確認済みも表示します。T3 側で整理済み・スヌーズ中のものとサブエージェントは対象外です。
- **新しい依頼**でプロジェクトとモデルを選んで本文を送ると T3 にスレッドができます。既存の行を選んで送ると、そのスレッドへの追加依頼になります。追加依頼は実行中のターンを止めず、その後に続けます（T3 CLI の `thread send` と同じ）。新規スレッドの題は本文の1行目（80文字まで）です。
  - モデルの一覧は、T3 で有効なプロバイダーのものです。前回スレッドを始めたモデルを次も選んだ状態にします。
  - プロジェクトに既定のモデルがあるときだけ「プロジェクトの既定」を選べます。既定のないプロジェクトでは、モデルを選ばないと送れません。
  - 送信は失敗しても再送しません。失敗と表示されても T3 に届いている可能性があるためです。
- 行を選ぶと、直近20件のメッセージから最新ターンに属する最後の返答を表示します。失敗や中断で終わったターンでは、そのエラーを優先します。2万文字を超える返答は途中までです。**T3 で開く**は T3 が返すリンクを OS の既定ハンドラーで開きます。リンクを返さない環境では ID をコピーできます。
- **確認済みにする**と、そのターンのその結果だけを受信箱から外します。T3 のスレッドには変更を加えません。同じスレッドで次のターンが終わると再び表示します。
- 表示中は15秒間隔で同期し、起動時にも最新状態を取得します。閉じていた間に複数ターンが終了していた場合、一覧の対象は各スレッドの最新ターンです。OS へのバックグラウンド通知はありません。

T3 がスレッドと会話の正本です。Sahai が保存するのは、確認済みにした結果（プロジェクトのフォルダー・スレッド・ターン・状態）と、サインインのトークンだけです。保存先は既定で `~/.t3-inbox`、変更は `T3_INBOX_HOME` で指定します。

- 確認済みの結果は `inbox.sqlite3`（SQLite）です。マシンごとに別々で、ほかのマシンの Sahai とは共有しません。
- 前回のモデルは `model.json` です。
- トークンは `credentials.json` です。期限までは T3 を操作できる鍵なので、Linux と macOS では本人だけが読める権限（600）で作ります。OS のキーチェーンは使っていません。**サインアウト**はこのファイルを消すだけで、サーバー側のトークンは期限まで有効です。すぐ無効にするには T3 の Settings → Sharing & access で取り消します。

## 開発

Cargo workspace で、crate は二つです。

- `crates/sahai-core`: T3 の MCP への接続とサインイン、受信箱の分類、確認済みの保存。GUI に依存しないので、WSL を含むどのマシンでもビルドとテストができます。
- `crates/sahai`: GPUI のウィンドウ。

```sh
cargo test -p sahai-core
```

T3 との接続は、T3 が外部の MCP クライアント向けに公開しているものだけを使います（[outside-agents.md](https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/docs/user/outside-agents.md)）。

- 通信は MCP の Streamable HTTP です。`initialize` でセッションを開き、ツールは `tools/call` で呼びます。応答は JSON か SSE です。
- サインインは OAuth 2.1 で、PKCE を使い、その場でクライアントを登録し、ループバックにリダイレクトします。
- 使うツールは `t3_project_list`、`t3_thread_list`、`t3_thread_read`、`t3_thread_launch`、`t3_thread_send`、`orchestrator_capabilities`（モデルの一覧）の6つです。
- スレッドの外から `t3_thread_launch` を呼ぶと、モデルはプロジェクトの既定（`defaultModelSelection`）になります。既定がないと「Pass modelSelection」というエラーで断られるので、Sahai は選ばれたモデルを `modelSelection`（`instanceId` と `model`）で渡します。
- 一覧、最新の返答、エラーの取り出し方は T3 CLI の `t3 thread` と同じにしています。
- 参照したのは、[T3 CLI の thread.ts](https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/apps/server/src/cli/thread.ts)、[MCP クライアント](https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/apps/server/src/mcp/AcpMcpStdioBridge.ts)、[OAuth](https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/apps/server/src/auth/McpOAuth.ts)、[MCP 型定義](https://github.com/pingdotgg/t3code/blob/23edd5bf83519a18e85277abc618d79e07447513/packages/contracts/src/orchestratorMcp.ts) です。

以前は T3 CLI（`t3 thread ... --json`）を呼んでいました。それを MCP に直接つなぐ形に変えたのは、次の理由からです。

- Android 版は CLI を使えず、MCP しか使えません。
- 別のマシンの T3 にもつなげます。
- 呼ぶたびに Node のプロセスを起動せずに済みます。

その代わり、CLI ならサーバーと同じマシンで要らなかったサインインが必要になりました。

テストは偽の HTTP サーバー（`t3.rs` の `fake`）を相手に動かすので、T3 は要りません。本物の T3 で確かめるときは、デスクトップ版でサインインしてください。

ブラウザーを使わずに本物の T3 で確かめることもできます。2026-12-04 に、この VM の T3 でサインインから一覧、詳細、新規スレッド、追加依頼まで、この方法で確かめました。

1. T3 の持ち主の了承を得て、`t3 auth pairing create --scope orchestration:read --scope orchestration:operate --ttl 5m` でペアリングコードを作ります。
2. `SignIn::start` が返す承認ページのアドレスのクエリを `authorization` に入れて、`POST /oauth/mcp/decision` に `{"authorization": {...}, "decision": {"_tag": "pairing-code", "access": "approval-required", "code": "<コード>"}}` を送ります。
3. 返ってきた `redirectTo` を GET すると、`finish` がトークンを受け取ります。

承認を自動で通すことになるので、エージェントに任せるときは持ち主の明示の許可が要ります。終わったら `t3 auth session list` で該当のセッション（client の label が Sahai）を探し、`t3 auth session revoke` で取り消します。UI は [GPUI](https://gpui.rs/) と、日本語入力に対応した GPUI Component のテキスト欄を使います。

### Windows 版と macOS 版のビルド

GPUI は Linux から Windows 版や macOS 版をクロスビルドできません。

- Windows 版は、シェーダーをビルド時に Windows SDK の `fxc.exe` でコンパイルします。この処理はビルドするマシンが Windows のときだけ走ります。そのため Linux でビルドすると、release 版はシェーダーのファイルがなくコンパイルに失敗します。debug 版は実行時にビルドしたマシンのシェーダーのソースを読むので、コピー先では動きません（gpui 0.2.2 の `build.rs` と `directx_renderer.rs`）。
- macOS 版は、macOS SDK のヘッダーと Xcode の Metal コンパイラーを使います。

そのため Windows 版と macOS 版は、GitHub Actions のそれぞれのランナーでビルドします（`.github/workflows/ci.yml`）。pull request ごとに両方のバイナリが実行の artifact に1週間残るので、マージ前に実機で試せます。

Linux 版なら WSLg でも UI を確認できます。ビルドには C/C++ コンパイラーと次のパッケージ（Debian・Ubuntu の名前）が要ります。

```sh
sudo apt-get install g++ libfontconfig-dev libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libvulkan-dev
cargo run -p sahai -- /path/to/project
```

### リリース

`Cargo.toml` の `workspace.package.version` を上げてマージし、そのコミットに `v<version>` のタグを付けて push します。`.github/workflows/release.yml` が Windows 版と macOS 版をビルドし、GitHub の release に載せます。タグと `Cargo.toml` の版が違うと失敗します。
