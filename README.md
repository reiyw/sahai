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

### Android 版

Android 版でできることは、デスクトップ版とほぼ同じです。

- サインイン
- 受信箱（要対応／すべて）
- スレッドの最新の返答
- 確認済みにする操作
- 新しい依頼と、スレッドへの追加の依頼

デスクトップ版との違いは次のとおりです。

- 対象のプロジェクトは選べず、サーバーのすべてのプロジェクトが対象です。
- 「ID をコピー」はありません。
- 「T3 で開く」は http(s) のリンクだけを開きます。

スマートフォンから T3 へは Tailscale でつなぎます。アドレスは `https://<マシン名>.<tailnet>.ts.net` の形です。

サインインは、デスクトップ版と同じ `sahai-core` の OAuth（ループバックへのリダイレクト）です。ただし、T3 の承認ページはブラウザーではなくアプリの画面の中で開きます。

- 理由: ブラウザーが前面にいるあいだ、Android はアプリを凍結します。Android 14 以降の、裏に回ったアプリの凍結です。凍結されると、`sahai-core` が `127.0.0.1` で待つリダイレクトに応答できず、承認ページが「Approving...」のまま止まります。
- 流れ: アプリの窓が承認ページに移ります。承認か拒否のあと（または 5 分で）、Rust 側が窓をアプリの画面に戻します。サインインできなかったときは、理由を `?signin_error=` で画面に渡します。
- 戻る操作: アプリのページを読み込むたびに WebView の履歴を消します（`forget_history`）。消さないと、Android の戻る操作で、終わったサインインの承認ページやリダイレクト先に戻れてしまいます。
- 平文の HTTP: release 版の Android は平文の HTTP を禁じます。リダイレクト先の `http://127.0.0.1:<port>/callback` を読めるように、`127.0.0.1` と `localhost` だけを許可しています（`gen/android/app/src/main/res/xml/network_security_config.xml`）。T3 のアドレス自体は https にします。
- アドレス: 最後に入力したアドレスを WebView の `localStorage` に覚えます。
- 保存先: サインインの情報と確認済みの記録は、アプリ専用のデータフォルダーに `sahai-core` の `Store` で保存します。

当面は [Tauri 2](https://v2.tauri.app/) で作ります。最終的には Kotlin（Jetpack Compose）のネイティブアプリにして、`sahai-core` を UniFFI で呼ぶ予定です。

- GPUI は Android で動きません。
- Tauri なら、`sahai-core` をそのまま Rust から呼べます。画面は WebView なので、日本語入力も Android 標準のものが使えます。
- ネイティブに移るときに書き直すのは画面だけです。そのため Tauri のコマンドは、素のデータを受け取って返す形に保ちます（UniFFI の関数にそのまま置き換えられるように）。

構成は次のとおりです。

- `android/ui/`: 画面。ビルド手順のない素の HTML と JavaScript で、`window.__TAURI__` からコマンドを呼びます。
- `android/src-tauri/`: Rust 側。`sahai-core` を呼ぶ Tauri のコマンドです。リポジトリの workspace の外にあり、`Cargo.lock` も別です。デスクトップ版のビルドと CI に Tauri と WebView のライブラリを持ち込まないためです。
- `android/src-tauri/gen/android/`: `tauri android init` が生成した Android（Gradle）のプロジェクトで、コミットしてあります。手を入れたのは次の 3 か所です。
  - release 版の署名の設定（`app/build.gradle.kts`）。
  - ループバックにだけ平文の HTTP を許す設定（`AndroidManifest.xml` と `res/xml/network_security_config.xml`）。
  - キーボードの分だけ画面を縮める処理（`MainActivity.kt` と、`AndroidManifest.xml` の `windowSoftInputMode`）。
- アイコンの元画像は `android/icon/sahai.png` です。変えたら `npx tauri icon icon/sahai.png` で各サイズを作り直します。
- Tauri の版は CLI（`package.json`）とクレート（`Cargo.toml`）で固定しています。上げるときは両方そろえます。

APK は CI の `android` ジョブがビルドし、`sahai-android-aarch64` という artifact に1週間残します。対象は arm64 の端末です。

- 公開: main への push で CI がすべて通ると、その APK を `android-v<version>` という GitHub の release に載せます（`android-release` ジョブ）。デスクトップ版の release（`v<version>`）とは別です。デスクトップ版の release があれば、そちらが「Latest」になります。
- 更新: スマートフォンには [Obtainium](https://github.com/ImranR98/Obtainium) で入れます。Obtainium が release を見張り、新しい APK を裏で入れます。
  - 登録: Obtainium の Add に `https://github.com/reiyw/sahai` を入れます。設定は初期値のままで、6 時間ごとに確かめます。デスクトップ版の release は APK がないので読み飛ばされます。
  - 裏で入るのは Android 12 以降で、Obtainium から入れたものだけです。手で入れた APK がある場合も、Obtainium から一度更新すれば対象になります。
  - 電池: Android の設定で、Obtainium の電池の使用を「制限なし」にします。しばらく開かないでいると、Android が Obtainium を使われていないアプリとみなして裏の処理を止め、更新が入らなくなるためです。
  - Google は、確認を受けていない開発者のアプリのインストールを、認定 Android 端末で制限する予定です（2027 年に世界へ拡大）。Obtainium の開発者は確認を受けないとしているので、使えなくなったら別の方法に変えます。
- 版: `<tauri.conf.json の版の上 2 桁>.<CI の実行番号>` です。`versionCode` も実行番号から作るので、後の CI でできた APK ほど新しい版になります。手元でビルドした APK は `tauri.conf.json` の版のままなので、CI の APK の上には入りません。
- 署名はアプリ専用の鍵です。どの実行の APK も、前に入れたものの上にそのままインストールでき、サインインも残ります。
  - 鍵の SHA-256: `3a68344cfe6dd83f699a515edb5f445d83df9f68b461c233fa6fc2bdd7d7f814`。CI の `android` ジョブが、ビルドした APK の値をログに出します。
  - CI は、リポジトリの secret `ANDROID_KEYSTORE_BASE64`（鍵ファイルを base64 にしたもの）と `ANDROID_KEYSTORE_PASSWORD` から `gen/android/keystore.properties` を書きます。
  - `keystore.properties` は `storeFile`（鍵ファイルの絶対パス）、`keyAlias`（`sahai`）、`password` の 3 行で、コミットしません。
  - このファイルがないとき（フォークからの pull request、鍵のないマシン）は、デバッグ鍵で署名します。その APK は、アプリ専用の鍵の APK の上には入りません。
  - 鍵の元は開発用の VM の `~/.config/sahai/`（`android-release.jks` とパスワードの `android-release.password`）にあり、VM の `gen/android/keystore.properties` もこれを指しています。
  - secret は GitHub から読み出せません。鍵ファイルとパスワードは VM の外にも控えておきます。鍵をなくすと、次の APK は一度アンインストールしないと入りません（アプリのデータも消えます）。
- release 版にしているのは大きさのためです。debug 版は Rust を最適化せずデバッグ情報も残すので、APK が 300 MB になります。release 版は 18 MB 程度です。

ローカルでビルドするには、JDK 17、Android SDK（`platform-tools`、`platforms`、`build-tools`）、NDK が要ります。`compileSdk` の platform は Gradle が自動で取ってきます。初回のビルドは数分かかります。

```sh
export JAVA_HOME=... ANDROID_HOME=... NDK_HOME=$ANDROID_HOME/ndk/<版>
rustup target add aarch64-linux-android
cd android
npm ci
npx tauri android build --apk --target aarch64
```

- `cargo fmt --all` は `android/src-tauri` を含みません。`cargo fmt --manifest-path android/src-tauri/Cargo.toml` を別に実行します。
- clippy は Android 向けにかけます。C のコードをビルドするクレート（ring と rusqlite）のために、NDK の clang を指定します。

  ```sh
  CC_aarch64_linux_android=$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android24-clang \
  AR_aarch64_linux_android=$NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-ar \
  cargo clippy --manifest-path android/src-tauri/Cargo.toml --target aarch64-linux-android -- -D warnings
  ```


開発用の VM には、エミュレーターまで入っています。

- 場所: SDK は `~/Android/Sdk`、JDK 17 は `~/Android/jdk-17` です。T3 Code も、`ANDROID_HOME` がなければ `~/Android/Sdk` を探します。
- AVD: `Sahai_Pixel_6`（Android 16、x86_64）です。
- 動画: T3 の Device パネルで動画を流すための `ffmpeg`（libx264 つき）も入れてあります。
- KVM の権限: ユーザーを `kvm` グループに入れてあります。
  - グループに入る前から動いているプロセスと、そこから起動したプロセスには、この権限がありません。T3 Code もその一つです。
  - `sg kvm -c '...'` で起動すれば、グループの権限で動きます。
  - `sudo setfacl -m u:$USER:rw /dev/kvm` でも権限を足せます。ただし、この ACL はエミュレーターを止めたときや、画面へのログインやログアウトで消えます。
- GPU: T3 の Device パネルは、エミュレーターを `-gpu auto` で起動します。この VM ではそれだと Chrome の GPU プロセスが落ち続けて、Chrome の画面が止まります（Sahai の WebView は描けます）。Chrome を使うときは、`-gpu swiftshader_indirect` を付けて自分で起動します。
- エミュレーター向けのビルド: エミュレーターは x86_64 なので、`--target x86_64` でビルドします。
- 起動: エージェントが画面なしで起動するときは、次のようにします。起動したあと T3 の `device_open` に `emulator-5554` を渡すと、Device パネルにつながります。

```sh
sg kvm -c "$HOME/Android/Sdk/emulator/emulator -avd Sahai_Pixel_6 -no-window -no-audio -no-snapshot-save -gpu swiftshader_indirect -port 5554" &
adb wait-for-device
```

- T3 につなぐ: このマシンの T3（`127.0.0.1:3773`）にエミュレーターの中から届くよう、`adb reverse tcp:3773 tcp:3773` で転送します。アプリには `http://127.0.0.1:3773` を入力します。
- 承認: 承認ページのサインイン用のコードは `t3 auth pairing create` で作ります。依頼を送れるのは、「What it may do」で Supervised 以上を選んだときです。確かめたあとは、`t3 auth session list` で Sahai のセッションを探し、`t3 auth session revoke` で取り消します。

- 画面の確かめ方: 変更のたびに、すべての画面を標準のキーボード（Gboard）で一通り操作します。
  - 戻る操作: 「← 戻る」と Android の戻る操作の両方を、それぞれの画面で試します。受信箱とサインインの画面では、Android の戻る操作でアプリを閉じます。
  - キーボード: 入力欄を押して、入力欄と送信ボタンがキーボードの上に残ることを見ます。`agent-device` は自分の入力方法に切り替えるので、そのままではキーボードが出ません。`adb shell ime set com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME` で戻します。
  - WebView の中: エミュレーターでは release 版の WebView も調べられます。`adb forward tcp:9333 localabstract:webview_devtools_remote_<アプリの pid>` で DevTools のプロトコルにつながります。
- 初回起動では WebView の準備に数秒かかり、その間は白い画面です。
- T3 の Device パネルとエージェント用の `device_*` ツールを使うには、T3 の Settings → Integrations → Devices で、Device hub と Agent device access をオンにします（[devices.md](https://github.com/pingdotgg/t3code/blob/main/docs/user/devices.md)）。
- T3 のデバイス機能は `avdmanager` を呼びます。T3 の PATH に `java` がないと、エミュレーターの起動が「Failed while waiting for Sahai_Pixel_6 to come online」で失敗します。
  開発用の VM では、`~/.local/bin/java` から `~/Android/jdk-17/bin/java` へのシンボリックリンクを置いて解決しています。
- T3 の `agent-device snapshot -i` は、WebView の中の入力欄やボタンも `@e` の番号で返します。ただし、ページを読み込んだ直後は WebView 1 つしか返さないことがあります。そのときは少し待つか、スクリーンショットの座標を指定して操作します。

### リリース

`Cargo.toml` の `workspace.package.version` を上げてマージし、そのコミットに `v<version>` のタグを付けて push します。`.github/workflows/release.yml` が Windows 版と macOS 版をビルドし、GitHub の release に載せます。タグと `Cargo.toml` の版が違うと失敗します。
