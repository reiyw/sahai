# Sahai

人間の判断が必要な案件を集める GPUI デスクトップアプリ。現在は、最初の連携先として T3 Code を扱います。

## 入手

[Releases](https://github.com/reiyw/sahai/releases) から、Windows 版（`sahai-windows-x86_64.zip`）または macOS 版（Apple Silicon 用、`sahai-macos-aarch64.tar.gz`）をダウンロードします。どちらも署名していません。

- Windows では、初回起動時に SmartScreen の警告が出ます。「詳細情報」から実行してください。
- macOS では、ブラウザでダウンロードしたファイルに付く隔離属性のせいで Gatekeeper が起動を止めます。展開後に `xattr -d com.apple.quarantine sahai` を実行してください。

## 起動

公式の T3 CLI が必要です。T3 サーバーを起動したホストで、対象プロジェクトが登録済みであることを確認してください。最初に次のコマンドで既存スレッドを取得できるか確認できます。

```sh
t3 thread list --project /path/to/project-a --json
```

引数は T3 に登録されたプロジェクトのパスまたは ID です。省略するとカレントディレクトリが対象です。

```sh
sahai /path/to/project-a /path/to/project-b
```

CLI は PATH から探します（Windows では `t3.cmd` なども見つけます）。別の場所にあるときは `T3_BIN` で指定します。

## 操作

- **要対応**には、入力・承認待ちを先頭に、返答や失敗の未確認項目が並びます。**すべて**では実行中や確認済みも表示します。T3 側で整理済み・スヌーズ中のものとサブエージェントは対象外です。
- **新しい依頼**でプロジェクトを選んで本文を送ると T3 にスレッドができます。既存の行を選んで送ると、そのスレッドへの追加依頼になります。本文は標準入力で渡します。送信は失敗しても再送しません。失敗と表示されても T3 に届いている可能性があるためです。
- 行を選ぶと直近6件のメッセージから最新ターンに属する最後の返答、またはエラーを表示します。**T3 で開く**は T3 が返すリンクを OS の既定ハンドラーで開きます。リンクを返さない環境では ID をコピーできます。
- **確認済みにする**と、そのターンのその結果だけを受信箱から外します。T3 のスレッドには変更を加えません。同じスレッドで次のターンが終わると再び表示します。
- 表示中は15秒間隔で同期し、起動時にも最新状態を取得します。閉じていた間に複数ターンが終了していた場合、一覧の対象は各スレッドの最新ターンです。OS へのバックグラウンド通知はありません。

T3 がスレッドと会話の正本です。Sahai が保存するのは、確認済みにした結果（プロジェクト・スレッド・ターン・状態）だけです。保存先は SQLite で、既定は `~/.t3-inbox`、変更は `T3_INBOX_HOME` で指定します。同一プロジェクトは毎回同じパスまたは ID で指定してください。

## 開発

Cargo workspace で、crate は二つです。

- `crates/sahai-core`: T3 CLI の呼び出し、受信箱の分類、確認済みの保存。GUI に依存しないので、WSL を含むどのマシンでもビルドとテストができます。
- `crates/sahai`: GPUI のウィンドウ。

```sh
cargo test -p sahai-core
```

T3 CLI の呼び出しは `t3 thread <subcommand> --json` の出力に依存します。契約は [T3 thread.ts](https://github.com/pingdotgg/t3code/blob/a75e74eb48d6bb7b758401bc85a8d24d9c690bfa/apps/server/src/cli/thread.ts) と [MCP 型定義](https://github.com/pingdotgg/t3code/blob/a75e74eb48d6bb7b758401bc85a8d24d9c690bfa/packages/contracts/src/orchestratorMcp.ts) を参照してください。UI は [GPUI](https://gpui.rs/) と、日本語入力に対応した GPUI Component のテキスト欄を使います。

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

### UI のスクリーンショット

画面のない Linux（開発用 VM など）で Linux 版を動かし、ウィンドウを PNG に撮れます。エージェントが UI の変更を自分で見て確かめるための仕組みで、1 回の撮影は差分ビルド込みで 5〜6 秒です。上のパッケージに加えて、次が要ります。

```sh
sudo apt-get install xvfb mesa-vulkan-drivers fonts-noto-cjk imagemagick xdotool xclip
tools/ui-shot/shot.py
```

`shot.py` は Sahai をビルドし、Xvfb の上で Mesa のソフトウェア Vulkan（lavapipe）を使って起動し、`target/ui-shot/inbox.png`（受信箱の一覧）と `target/ui-shot/detail.png`（先頭の行を選んだ詳細）を保存して終了します。GPU は要りません。引数に手順を並べると、クリックや入力を挟んで撮れます。座標は撮った画像のピクセルで、左上が 0,0 です。

```sh
tools/ui-shot/shot.py shot:before click:180,330 click:600,560 type:"retry " paste:"日本語の依頼" shot:typed click:870,640 shot:sent
```

手順の一覧は `tools/ui-shot/shot.py --help` にあります。送信した依頼は `target/ui-shot/sent.jsonl` に記録されます。

表示するデータは `tools/ui-shot/fixture.json` です。T3 CLI の代わりに `tools/ui-shot/fake-t3` が `T3_BIN` として、このファイルから `t3 thread list|show|start|send --json` に答えます。入力待ち、処理待ち、返答あり、失敗、実行中、確認済み、一覧の取得に失敗するプロジェクト（同期エラーの表示）が入っています。確認済みは、撮影ごとに作る一時的な `T3_INBOX_HOME` に、`shot.py` が起動前に書き込みます。別の状態を見たいときは fixture を書き換えるか、`--fixture` で別のファイルを渡します。本物の T3 と `~/.t3-inbox` には触れません。

この仕組みで確かめられるのは、レイアウトと状態ごとの表示です。次のことは確かめられないので、今まで通り CI の artifact を Windows と macOS の実機で見て確認します。

- 見た目の最終確認。Linux は文字の描画（Windows は DirectWrite、macOS は CoreText）、DPI、ウィンドウ枠が違います。撮影ではウィンドウマネージャーがなく、枠もタイトルバーもありません。
- 日本語入力（IME）。`paste:` はクリップボードから貼り付けるだけで、変換中の表示や確定の動作は通りません。

作るときにはまった点は次のとおりです。

- GPUI 0.2.2 の X11 クライアントは、ウィンドウを表示した直後のイベントを読み残したまま待つことがあり、ウィンドウマネージャーもマウスもない Xvfb では最初のフレームが描かれません。`shot.py` は描かれるまでポインターを画面の隅で動かして、イベントを起こします。
- ウィンドウマネージャーがないと、キー入力はポインターの下のウィンドウに届きます。`shot.py` はクリックのたびにポインターをウィンドウの外へ戻す（ホバー表示を写さないため）ので、起動時にウィンドウへフォーカスを固定しています。
- xdotool は ASCII 以外の文字を、空いたキーに一時的に割り当てて打ちます。GPUI はキーマップの変更を読む前にそのキーを処理することがあり、文字が欠けます。日本語は `paste:` で入れます。
- Xvfb は Composite 拡張を無効にして起動します。有効だと 32 ビットのビジュアルがあり、GPUI が透過ウィンドウを作ります。

### リリース

`Cargo.toml` の `workspace.package.version` を上げてマージし、そのコミットに `v<version>` のタグを付けて push します。`.github/workflows/release.yml` が Windows 版と macOS 版をビルドし、GitHub の release に載せます。タグと `Cargo.toml` の版が違うと失敗します。
