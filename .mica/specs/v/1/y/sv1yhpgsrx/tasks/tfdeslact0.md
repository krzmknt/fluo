---
title: 録音した音声を失わないようにし、処理に失敗したら保存した音声からやり直す
status: Review
assignee: ''
reviewer: ''
planned_start: '2026-12-15 19:00'
planned_end: '2026-12-15 20:00'
actual_start: '2026-12-15 18:34'
actual_end: '2026-12-15 18:46'
dependencies: []
size: 8
criteria:
  - id: k1hwdqotgq
    text: '録音の層: 録音中の音声を前回からの続きとして取り出せるようにする(マイクの不調でもそこまでの音声を返す)'
    met: true
    by: agent
    at: '2026-12-15T09:39:33.439Z'
  - id: krqcnodjpk
    text: 保存の置き場所と書き込み(1 分ごとの区切り、止めたら音声全体、利用者だけが読める権限、失敗の印、7 日で消す)
    met: true
    by: agent
    at: '2026-12-15T09:39:33.596Z'
  - id: k413qrmi7r
    text: '制御部: 録音中の保存、止めたら処理の前に全体を保存、失敗したら保存した音声から自動で 1 回やり直し、成功したら消す'
    met: true
    by: agent
    at: '2026-12-15T09:42:47.042Z'
  - id: kwdxg7g8zr
    text: 設定 record.save_audio と record.keep_days を足す
    met: true
    by: agent
    at: '2026-12-15T09:39:59.405Z'
  - id: koxol024jr
    text: メニューバー表示に保存した音声の一覧を出し、選ぶと制御部がもう一度処理する
    met: true
    by: agent
    at: '2026-12-15T09:44:22.482Z'
  - id: kk122hn2hk
    text: 原因のエラーを調べてタスク本文に書き、Spec に保存の方針とプライバシーへの影響を書く
    met: true
    by: agent
    at: '2026-12-15T09:46:17.284Z'
  - id: khjuwo67mn
    text: テストとリリースのビルドを通し、確かめる手順と起動し直す手順をタスク本文に書く
    met: true
    by: agent
    at: '2026-12-15T09:46:18.407Z'
deliverables:
  - id: dim3jmnklw
    kind: file
    target: files/tfdeslact0/saved.rs
    description: 保存した音声の置き場所(区切り・全体の書き込み、権限、失敗の印、期間で消す)
    addedBy: agent
    addedAt: '2026-12-15T09:46:17.440Z'
  - id: dqyj8ustp8
    kind: file
    target: files/tfdeslact0/saving.rs
    description: 制御部の保存と、保存した音声からのやり直し
    addedBy: agent
    addedAt: '2026-12-15T09:46:17.595Z'
  - id: d10lcbkqlu
    kind: file
    target: files/tfdeslact0/saving-2.rs
    description: やり直し・残す・消すのテスト
    addedBy: agent
    addedAt: '2026-12-15T09:46:17.754Z'
  - id: di4hidbakw
    kind: ref
    target: /snl7kaf1bn
    description: Spec に「保存した音声」の節を追加
    addedBy: agent
    addedAt: '2026-12-15T09:46:17.910Z'
acceptance:
  - id: ampuasghra
    text: 1 分を超えて話している間に recordings の下に part-0001.wav ができ、貼り付けまで済むと消える
    verdict: unchecked
    by: agent
    at: '2026-12-15T09:46:18.081Z'
  - id: avjfs0gmlg
    text: '処理が失敗したとき、メニューに「Process Again: …」の行が出て、選ぶと貼り付けられる'
    verdict: unchecked
    by: agent
    at: '2026-12-15T09:46:18.243Z'
---
# 目的

話し終えて止めたときに処理がエラーになり、話した内容が全部消えることがあった。絶対に失わないようにする。

## 要件

- 録音中の音声を、一定の長さごとにディスクへ保存し続ける(例: 1 分ごとに区切って保存)。録音の途中で常駐アプリが落ちても、そこまでの音声が残る。
- 止めたら、処理(音声認識、整形、貼り付け)に入る前に、音声全体の保存を済ませる。
- 処理がエラーになったら、保存した音声から自動で 1 回やり直す。それでも失敗したら、メニューバー表示から保存した音声を選んで、もう一度処理できる。
- 処理が成功して貼り付けまで済んだら、保存した音声を消す。失敗したものは、一定の期間(既定は 7 日)だけ残して消す。
- 保存先は利用者だけが読める場所と権限にする。ログには音声の内容を書かない。
- 今の Spec には「録音した発話をファイルに残さない」とある。この方針の変更を、プライバシーへの影響(保存する間と場所、消す条件)と合わせて Spec に書き、設定で保存をオフにできるかを決めて、このタスクの本文に書く。
- 原因となったエラーを調べて、このタスクの本文に書く(長い録音、時間切れ、モデルの読み込み、メモリなど)。
- 実機で確かめられていないことを確かめたと書かない。

## 結果

仕様は [Fluo(音声入力の整形・貼り付けツール)](/sv1yhpgsrx) の「録音した音声の保存」と、[自作範囲と OSS 利用範囲](/snl7kaf1bn) の「保存した音声」に書いた。保存は設定ファイルの `record.save_audio = false` でオフにできる(既定はオン)。実機のマイクと画面では確かめていない(確かめたのは代役の層を使ったテストとビルドだけ)。

## 原因

特定できていない。ログ(`~/Library/Logs/fluo/fluo.log`)を読む許可がなかったため。コードで見つけた、話した内容が全部消える経路は次のとおり。どれも今回の変更で、保存した音声からのやり直しと「Process Again」の行で救える。

- 録音中に既定のマイクが替わった(AirPods などの接続・切断)、マイクが抜かれた: 止めたときに「機器が使えない」となり、取り込めていた音声ごと捨てていた。長い録音ほど起きやすい。
- 音声認識モデルの読み込みが 60 秒で終わらない(起動直後、設定の変更の直後、メモリが足りないとき): 時間切れで捨てていた。
- 音声認識(ローカル実行)の失敗、クラウド実行とローカル実行の両方の失敗、貼り付けの失敗。
- 別の失い方として、録音の上限の長さ(既定 300 秒)を過ぎた分は捨てる(エラーにはならない)。これは今回変えていない。

原因を決めるには、端末で `grep -E "failed|utterance dropped|recording limit" ~/Library/Logs/fluo/fluo.log | tail -20` を実行し、出力をコメントに貼ってほしい(話した内容は入らない)。

## 確かめる手順

1. 動いている Fluo をメニューバー表示の「Quit Fluo」で止め、このリポジトリで `cargo run --release -p fluo` を実行して起動し直す。
2. 1 分を超えて話している間に `ls -l ~/Library/Application\ Support/fluo/recordings/*/` を実行し、`part-0001.wav` があり権限が `-rw-------` であることを見る。
3. 話し終えて貼り付けまで済んだら、同じディレクトリが消えていることを見る。
4. 失敗を起こすには、話している途中で AirPods などをつなぐか外して既定のマイクを替える。貼り付けまで進むか、だめならメニューに「Process Again: …」の行が出て、選ぶと貼り付けられることを見る。
5. 1 分を超えて話している途中で、端末で `pkill -9 -x fluo` して手順 1 のとおり起動し直すと、メニューに「Process Again: …」の行が出ることを見る(1 分に満たない録音は区切りがまだないので残らない)。
