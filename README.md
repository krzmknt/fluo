# Fluo

音声入力の整形・貼り付けツール。ホットキーを押して話すと、整形済みテキストが入力中のアプリに貼り付けられる常駐アプリである。対象は macOS 14.2 以上の Apple Silicon。

## インストール(利用者向け)

Rust などの道具は要らない。端末のアプリで次の 1 行を実行する。もう一度実行すると最新の版に更新する(設定ファイル、ユーザー辞書、モデルのファイル、API キーは残す)。

```sh
curl -fsSL https://raw.githubusercontent.com/krzmknt/fluo/main/scripts/install.sh | sh
```

`~/Applications/Fluo.app` に置き、ログイン時に起動するよう登録して起動する。管理者の権限は求めない。その後、メニューバー表示の案内に従ってアクセシビリティ権限とマイク権限を許可する。アンインストール(常駐アプリ、ログイン時の起動の登録、モデル、ログ、設定ファイル、ユーザー辞書、API キーを消す)は次の 1 行である。

```sh
curl -fsSL https://raw.githubusercontent.com/krzmknt/fluo/main/scripts/install.sh | sh -s -- uninstall
```

以下は開発者向けである。仕様は `.mica/specs/` の Spec にある(呼び口、置き場所、書式は「自作範囲と OSS 利用範囲」)。

## 用意

- Rust(stable)と Cargo。<https://rustup.rs> の手順で入れる。
- Xcode のコマンドラインツール(`xcode-select --install`)。音声認識のライブラリ(whisper.cpp)を C のコンパイラでビルドする。
- cmake。LLM 整形のライブラリ(llama.cpp)のビルドに使う(例: `brew install cmake`)。
- 初回のビルドは、依存するライブラリを crates.io から取得する。

## ビルド

```sh
cargo build                  # ワークスペース全体。実行ファイルは target/debug/fluo
cargo build --release        # 配布用。実行ファイルは target/release/fluo
cargo build -p fluo-rules    # パッケージを 1 つだけ
```

## テスト

```sh
cargo test                   # ワークスペース全体
cargo test -p fluo-control   # パッケージを 1 つだけ
```

テストはマイク、権限、通信を使わない。層は代役に、モデルのファイルの取得元と事業者の API も代役に差し替えてある。

## 起動

```sh
cargo run --release -p fluo            # 常駐アプリを起動する(メニューバー表示の「Quit Fluo」か、Control と C で止める)
cargo run -p fluo -- paths             # 設定ファイル、ユーザー辞書、モデルのファイル、ログの置き場所を出す
cargo run -p fluo -- key set groq      # クラウド実行の API キーを置く(remove、list もある)
cargo run -p fluo -- --help
```

- 最初の起動で、音声認識モデル(メモリ 16 GB 以上は 1.6 GB、未満は 0.6 GB)を取得する。進み具合はメニューバー表示の項目に出て、終わるまで録音を受け付けない。言語モデル(2.5 GB)も端末のメモリによらず裏で取得し、終わるまで規則整形だけで動く。
- 権限(マイク権限、アクセシビリティ権限)は、端末のアプリから起動したときは端末のアプリに対して求められる。
- 常駐アプリは同時に 1 つしか起動しない。2 つめは、何もせずに終わる。
- メモリの使用量は 10 分ごとにログへ書く(`memory resident_mb=… footprint_mb=…`)。発話ごとの時間もログに出る(`utterance done pasted=true total_ms=…`)。

置き場所を替えて試すときは、環境変数でディレクトリを指す。

```sh
FLUO_CONFIG_DIR=/tmp/fluo/config FLUO_DATA_DIR=/tmp/fluo/data FLUO_LOG_DIR=/tmp/fluo/logs cargo run -p fluo
```

## 確認用のプログラム

実機で層を 1 つずつ確かめるためのもの。どれも `cargo run -p <パッケージ> --example <名前>` で動く。

| パッケージと名前 | 確かめること |
| --- | --- |
| `fluo` の `pipeline_check` | 録音と貼り付けだけを代役にして、制御部と実際の音声認識・規則整形・LLM 整形を通しで動かす。終了の通知から貼り付けまでの時間と、メモリの使用量を出す。権限も人の発話も要らない |
| `fluo-record` の `record-check` | マイクからの録音 |
| `fluo-asr` の `transcribe` | 音声認識(ローカル実行) |
| `fluo-llm` の `format_samples` | LLM 整形(ローカル実行) |
| `fluo-cloud` の `cloud_check` | クラウド実行(実際の API) |
| `fluo-paste` の `paste_check` | 貼り付け |
| `fluo-paste` の `focus_check` | 入力欄の見立て(入力を受けている部品を入力欄と見るか)。入力欄の文字は読まない |
| `fluo-hotkey` の `probe` | ホットキーの登録と、押した・離した・取り消しの通知(既定は Control と Option だけの組合せ) |
| `fluo-menubar` の `states` | メニューバー表示の 4 つの状態 |

`pipeline_check` の使い方:

```sh
cargo run --release -p fluo --example pipeline_check -- --say "<読ませる文>" --count 50 --idle 600
```

発話は macOS の読み上げで合成する(`--say` の代わりに、16 kHz・モノラル・16 ビットの WAV のファイルも渡せる)。

## 配布物

```sh
sh scripts/make-cert.sh              # 初回だけ。自作の証明書「Fluo Local Signing」をキーチェーンに作る
sh scripts/dist.sh                   # 配布物を作る。自作の証明書で署名する
FLUO_SIGN_IDENTITY=- sh scripts/dist.sh  # その場かぎりの署名(手元での確認用。置き場所へは上げない)
```

署名は自作の証明書で行う(費用はかからない)。証明書がキーチェーンにないとき、`scripts/dist.sh` はその場かぎりの署名で作る。開発者の証明書に替えるときは、`FLUO_SIGN_IDENTITY` に証明書の名前を、`FLUO_NOTARY_PROFILE` に公証の資格情報の名前を渡す。

cmake が要る(LLM 整形のライブラリのビルドに使う。例: `brew install cmake`)。できるものは `target/dist/` の下の 3 つである。

- `Fluo-<版>-aarch64.tar.gz`: 配布物。中身は `Fluo.app`(実行ファイル、`Info.plist`、絵、`THIRD-PARTY-LICENSES.txt`)。
- `Fluo-<版>-aarch64.tar.gz.sha256`: 配布物の検査値(SHA-256)。
- `latest.txt`: 最新の版の知らせ(`version=`、`file=`、`sha256=` の 3 行)。

版は、直下の `Cargo.toml` の `[workspace.package]` の `version` である。上げたら `cargo update --workspace --offline` で `Cargo.lock` も合わせる(合わせないと `scripts/dist.sh` が止まる)。証明書と秘密の値は、ビルドする端末のキーチェーンと GitHub のリポジトリの秘密の値にだけ置き、リポジトリのファイルには置かない。元になるファイルは `dist/`(`Info.plist`、`Fluo.entitlements`、`icon.svg`)にある。

置き場所は GitHub Releases の `krzmknt/fluo` である。`v<版>` のタグを push すると、`.github/workflows/release.yml` がテスト、ビルド、署名をして、上の 3 つを公開する。タグと `Cargo.toml` の版が合わなければ、何も公開せずに失敗する。

```sh
git tag v<版> && git push origin v<版>
```

CI は、自作の証明書をリポジトリの秘密の値から受け取り、一時のキーチェーンに入れて署名する。手元と同じ証明書を使うので、版を上げても権限の許可は残る。初回だけ、次の手順で登録する。

1. キーチェーンアクセスの「ログイン」の「自分の証明書」で「Fluo Local Signing」だけを選び、「書き出す」で `fluo-sign.p12` に書き出す。書き出しのパスワードを決める。
2. 秘密の値を 2 つ登録し、書き出したファイルを消す。

```sh
base64 -i fluo-sign.p12 | gh secret set FLUO_SIGN_P12_BASE64 --repo krzmknt/fluo
gh secret set FLUO_SIGN_P12_PASSWORD --repo krzmknt/fluo   # 書き出しのパスワードを入れる
rm -P fluo-sign.p12
```

開発者の証明書に替えるときは、その .p12 を同じ 2 つに登録し、リポジトリの変数 `FLUO_SIGN_IDENTITY` に証明書の名前を入れる(公証は CI ではまだ行わない)。

変更のたびのビルドとテストは `.github/workflows/ci.yml` が回す。

## パッケージ

Cargo のワークスペースで、`crates/` の下に 1 パッケージずつ置く。層のパッケージは `fluo-core`(と、モデルを使う層は `fluo-models`)だけに依存し、互いには依存しない。`fluo-cloud` だけは、`fluo-llm` が公開する整形プロンプトと意味改変の検査を使う(llama.cpp を除いた形で依存する)。

| パッケージ | 中身 |
| --- | --- |
| `fluo` | 実行ファイル。層を制御部につなぎ、メインスレッドの待ち受けを回す |
| `fluo-core` | 共通の部分。呼び口、受け渡すデータ、エラー、状態、置き場所、ログ |
| `fluo-control` | 制御部 |
| `fluo-config` | 設定。設定ファイルとユーザー辞書の読み込み、変更の検知、書き戻し |
| `fluo-models` | モデルのファイルの取得 |
| `fluo-record` | 録音の層 |
| `fluo-asr` | 音声認識の層(ローカル実行) |
| `fluo-rules` | 規則整形 |
| `fluo-llm` | LLM 整形(ローカル実行) |
| `fluo-cloud` | クラウド実行(音声認識と LLM 整形)、API キー |
| `fluo-paste` | 貼り付けの層 |
| `fluo-hotkey` | ホットキーの層 |
| `fluo-menubar` | メニューバー表示の層 |
| `fluo-eval` | 評価セットの台本を読み、録音の補助と、精度・遅延・メモリの計測を行う道具(常駐アプリには入らない) |

## 評価

評価セットの台本(100 発話)は `eval/script.toml`、評価用のユーザー辞書は `eval/dictionary.toml` にある。録音した発話は個人の声なのでリポジトリに置かない。置き場所は `--recordings` か環境変数 `FLUO_EVAL_RECORDINGS` で指す(既定は `~/Library/Application Support/fluo/eval/recordings`)。

```sh
cargo run --release -p fluo-eval -- script                      # 台本の数を出す
cargo run --release -p fluo-eval -- record                      # 台本を 1 発話ずつ表示して録音する(続きから再開する)
cargo run --release -p fluo-eval -- run --name local            # 完全ローカルで計測し、target/eval/local/ に csv を出す
cargo run --release -p fluo-eval -- run --name local-llm-off --llm off
cargo run --release -p fluo-eval -- run --name cloud-llm --llm cloud   # API キーが要る(fluo key set anthropic)
cargo run --release -p fluo-eval -- compare --out target/eval/compare.csv target/eval/local target/eval/local-llm-off
cargo run --release -p fluo-eval -- --help
```

`run` は、発話ごとの結果(`utterances.csv`)、意味改変の候補(`candidates.csv`)、遅延(`latency.csv`、`latency_summary.csv`)、メモリ(`memory.csv`)、構成 1 つを 1 行にまとめたもの(`summary.csv`)を出す。意味改変の件数は、人が `candidates.csv` の `altered` の列に 1(意味改変)か 0(違う)を書いて確定し、`compare` が数える。文字誤り率とフィラー残存率の数え方は `crates/fluo-eval/src/metrics.rs` の先頭にある。

## 置き場所

| もの | 既定の場所 | 替える環境変数 |
| --- | --- | --- |
| 設定ファイル | `~/.config/fluo/config.toml` | `FLUO_CONFIG_DIR` |
| ユーザー辞書 | `~/.config/fluo/dictionary.toml` | `FLUO_CONFIG_DIR` |
| モデルのファイル | `~/Library/Application Support/fluo/models/` | `FLUO_DATA_DIR` |
| ログ | `~/Library/Logs/fluo/fluo.log` | `FLUO_LOG_DIR` |
| 当月の合計の記録 | `~/Library/Application Support/fluo/cloud-usage.json` | `FLUO_DATA_DIR` |
| 常駐アプリが 1 つだけ動いていることの印 | `~/Library/Application Support/fluo/fluo.lock` | `FLUO_DATA_DIR` |
| 権限の案内を済ませた印 | `~/Library/Application Support/fluo/permission-guide-shown` | `FLUO_DATA_DIR` |
| API キー | macOS のキーチェーン(サービスの名前は `fluo`、アカウントの名前は事業者の名前) | なし |

ログには、発話の内容、生テキスト、整形済みテキスト、API キーを書かない。
