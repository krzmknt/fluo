---
title: パブリックリポジトリを作り、タグを打つと配布物がリリースされるようにする
status: Active
assignee: ''
reviewer: ''
planned_start: '2026-12-13 01:00'
planned_end: '2026-12-13 02:00'
actual_start: '2026-12-13 00:47'
actual_end: '2026-12-13 00:50'
dependencies: []
size: 8
blocked: true
blocked_reason: ライセンスが未定で、インストール方法のタスクが作業中で、.mica/ を公開するかが未定のため、公開の push を止めている
blocked_ask: >-
  ライセンスを選ぶ(推奨 MIT)。push をインストール方法のタスクの完了後にするか今するか。.mica/ を公開するか(する場合は master
  をそのまま push)
---
# 公開とタグでのリリース

タグでのリリースの仕組み(`.github/workflows/release.yml`)と README の配布の手順はできた。gh の許可は受けたが、リポジトリの作成と push はまだしていない(2026-12-13 時点で `krzmknt/fluo` はない)。止めている理由は 2 つ: ライセンスが未定(推奨は MIT。未定のまま公開すると他人は使えないので、先に決めることを勧める)、[利用者向けのインストール方法を決めて作る(実行環境に依存しない)](/tfha2l3pjz) が作業中で README と scripts が途中のまま公開に入る。利用者は (1) ライセンスを答え、(2) そのタスクの完了を待つか今 push するかを答える。答えを受けて `LICENSE` を足し、下の手順 1〜3 をこちらで実行する。手順 4(証明書)は利用者が行う。`.mica/` は、最初の依頼に沿って入れないでいるだけで、公開してよい(中身は Spec・タスク・コメントと作業の記録で、秘密の値・メールアドレス・手元のパスは見つからなかった)。利用者が (3) `.mica/` を公開するかを答え、公開するなら枝 `public` は作らず `master` をそのまま `main` に push する。

## 利用者が実行するコマンド

リポジトリの直下で実行する。手元の履歴には `.mica/` の記録が入っているので、そのまま push せず、`.mica/` を除いた公開用の履歴(枝 `public`)を別に作って、それを公開の `main` にする。作業中のファイルと `master` は動かない。

```sh
cd ~/ghq/github.com/krzmknt/fluo

# 1. .mica/ を除いた公開用の 1 つめのコミットを作る
idx="$(mktemp -d)/index"
GIT_INDEX_FILE="$idx" git add -A -- . ':!.mica'
tree=$(GIT_INDEX_FILE="$idx" git write-tree)
git branch public "$(git commit-tree "$tree" -m "Fluo を公開する")"

# 2. 中身を目で確かめる(.mica/、target/、録音、証明書がないこと)
git ls-tree -r --name-only public | less

# 3. 公開リポジトリを作って push する
gh repo create krzmknt/fluo --public --source . --remote origin --description "Mac で話した言葉を整えて貼り付ける常駐アプリ"
git push origin public:main

# 4. 署名の証明書を CI に渡す(README の「配布物」の手順。キーチェーンアクセスで「Fluo Local Signing」だけを fluo-sign.p12 に書き出してから)
base64 -i fluo-sign.p12 | gh secret set FLUO_SIGN_P12_BASE64 --repo krzmknt/fluo
gh secret set FLUO_SIGN_P12_PASSWORD --repo krzmknt/fluo
rm -P fluo-sign.p12

# 5. 最初のリリース(版は Cargo.toml の [workspace.package] の version)
git tag v0.1.0 public
git push origin v0.1.0
gh run watch --repo krzmknt/fluo
```

2 回目からの公開は、前のコミットを親にして同じように作る。

```sh
idx="$(mktemp -d)/index"
GIT_INDEX_FILE="$idx" git add -A -- . ':!.mica'
tree=$(GIT_INDEX_FILE="$idx" git write-tree)
git branch -f public "$(git commit-tree "$tree" -p public -m "<変更の要約>")"
git push origin public:main
git tag v<版> public && git push origin v<版>
```

確かめ方: Actions の「Release」が緑になり、`https://github.com/krzmknt/fluo/releases/latest/download/latest.txt` が新しい版を返す。

## ライセンス(答えが要る)

組み込んでいる whisper.cpp と llama.cpp は MIT で、どの候補とも両立する。

- 推奨: MIT。短く、依存する主なライブラリと同じで、利用者にも分かりやすい。
- MIT OR Apache-2.0: Rust の慣習。特許の許諾が付くが、ファイルが 2 つになる。
- Apache-2.0 だけ: 特許の許諾と変更の明記を求める。
- GPL-3.0: 改変して配る人にもソースの公開を求める。

答えを受けて、`LICENSE` と `Cargo.toml` の `license` を足す。決めずに公開すると、他人は使えない扱い(全権利留保)になる。

## 公開前の確かめ

`.mica/` を除いた公開の対象(約 280 ファイル、7 MB)に、秘密の値、個人の情報、録音、モデルや大きなファイルはなかった。API キーらしい文字列はテスト用の作り物(`sk-test-…`、`sk-ant-other`)、`/Users/someone` はテストの例である。`target/` は `.gitignore` で除かれる。push の直前に、上の手順 2 でもう一度見る。

## できたもの

- `.github/workflows/release.yml`: `v*` のタグで、タグと版の照合、テスト、証明書の取り込み(一時のキーチェーン)、`scripts/dist.sh` での作成と署名、GitHub Releases への 3 つのファイルの公開を行う。秘密の値がなければ、その場かぎりの署名で公開せずに失敗する。
- README の「配布物」: タグでの公開と、証明書を CI に渡す手順に直した。
- Spec: タグでの公開、証明書の置き場所、`.mica/` を公開に入れないことを書いた。

## 残る不確かさ

- 自作の証明書は CI では信頼の登録をしないまま署名に使う(SHA-1 で指す)。手元では試せなかったので、最初のタグで「配布物を作る」の段が通るかを見る。通らなければ、そのログをこのタスクに書いてほしい。

## 目的

Fluo を配布できるようにする。GitHub の公開リポジトリ `krzmknt/fluo` を作ってコードを入れ、版のタグを push すると配布物が自動でリリースされるようにする。

## 要件

- 公開リポジトリの作成と push は、利用者が依頼済みである。
- push の前に、秘密の値、個人の情報、録音、大きなファイルが入らないことを確かめる。`.mica/` は、利用者が公開すると答えるまで入れない。
- Fluo のライセンスは、候補と推奨をこのタスクの本文に書いて尋ねる。
- `v<版>` のタグの push で、GitHub Actions がテスト、ビルド、署名、GitHub Releases への配布物(検査値と最新の版の知らせを含む)の公開まで行う。版とタグが合わなければ失敗する。
- 署名の証明書を CI に渡す方法と、登録が要る秘密の値は、利用者が行う手順として書く。秘密の値をリポジトリに置かない。
- 権限がなくて実行できない操作は、利用者が実行するコマンドをこのタスクの本文の先頭に書く。
- README の配布の手順を合わせて直す。
