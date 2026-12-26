---
title: ユーザー辞書に登録した語が整形に反映されないのを直す
status: Review
assignee: ''
reviewer: ''
planned_start: '2026-12-15 19:00'
planned_end: '2026-12-15 20:00'
actual_start: '2026-12-15 18:34'
actual_end: '2026-12-15 18:43'
dependencies: []
size: 5
criteria:
  - id: kobcj97aet
    text: 層ごとに原因を切り分け、タスク本文に書く
    met: true
    by: agent
    at: '2026-12-15T09:42:18.784Z'
  - id: ktn6geqym5
    text: 規則整形の辞書の照合を、大文字小文字・全角半角・平仮名片仮名・語中の空白の違いに強くし、片仮名の読みが長い片仮名語の一部に当たらないようにする
    met: true
    by: agent
    at: '2026-12-15T09:38:50.417Z'
  - id: knqr0gvook
    text: LLM 整形のプロンプトに登録語の読みを添える
    met: true
    by: agent
    at: '2026-12-15T09:39:19.946Z'
  - id: k4yrkmsslh
    text: 設定ファイルとユーザー辞書の両方に誤りがあるとき、辞書の誤りもメニューバー表示に出す
    met: true
    by: agent
    at: '2026-12-15T09:40:57.394Z'
  - id: kcqob6cima
    text: Fluo と固有名詞・英字の語で、直す前後を試験で確かめる
    met: true
    by: agent
    at: '2026-12-15T09:40:57.551Z'
  - id: knfuj52qap
    text: Spec を合わせて直す
    met: true
    by: agent
    at: '2026-12-15T09:41:30.912Z'
  - id: kapd9piyim
    text: release ビルドを通し、利用者が確かめる手順と起動し直す手順を本文に書く
    met: true
    by: agent
    at: '2026-12-15T09:43:46.619Z'
deliverables:
  - id: drjiue6cey
    kind: file
    target: files/t8rftnjhoj/lib.rs
    description: 規則整形の辞書照合(表記ゆれの吸収と片仮名の境)
    addedBy: agent
    addedAt: '2026-12-15T09:42:47.644Z'
  - id: dvghgfkchv
    kind: file
    target: files/t8rftnjhoj/prompt.rs
    description: 整形プロンプトの登録語に読みを添える
    addedBy: agent
    addedAt: '2026-12-15T09:42:47.801Z'
  - id: dthywaoarj
    kind: file
    target: files/t8rftnjhoj/model.rs
    description: メニューのユーザー辞書の項目に語数を添える
    addedBy: agent
    addedAt: '2026-12-15T09:42:47.958Z'
---
# 目的

ユーザー辞書に「Fluo」を登録したのに、「フルオ」などが「Fluo」に直らない。辞書の語が音声認識と整形に効くようにする。

## 利用者に貼ってほしいもの

ユーザー辞書の実物は、読む権限がなく見られていない。下の「確かめる手順」で直らなければ、次の 2 つを貼ってほしい。

1. `cat ~/.config/fluo/dictionary.toml` の出力。
2. 直らなかった語ごとに、実際に貼られた文字列(例:「fluo」「フル尾」「フロー」)。

## 原因

- 辞書の読み込み(置き場所、書式、反映のタイミング): 読み込みと保存時の読み直しは仕様どおり動く。ただし、最初に置かれる辞書の例は行頭の `# ` で無効なので、外し忘れると辞書は空のまま何も知らされなかった。設定ファイルにも誤りがあると辞書の誤りは表示されず、書式の誤りの文は複数行で途中で切れていた。
- 音声認識への手がかり: 登録の表記は渡っている。ただし書き起こしを登録の表記に寄せるだけで、そうなるとは限らない。
- 規則整形の置換(主因): 文字がそのまま一致したときだけ置き換えていた。登録の表記は大文字と小文字を区別したので「fluo」「FLUO」は直らず、全角・半角や「フル オ」のような空白入りも直らなかった。逆に「フルオート」「マイカー」「ジャマイカ」の一部を置き換えて壊していた。
- LLM 整形: 「登録語」には表記だけを渡し、読みを渡していなかった。検査は登録の表記が消えた結果を捨てるので、表記を壊すことはない。

直した中身は [自作範囲と OSS 利用範囲](/snl7kaf1bn) の「設定ファイルとユーザー辞書の書式」、整形プロンプトは [独自モデルの要否](/szum1cw02t)、メニューの項目は [セットアップの簡易性](/swe7jon9yb) にある。実機で話しての確認はしていない(試験の上でだけ確かめた)。

## 確かめる手順

1. プロジェクトのディレクトリで `cargo build --release -p fluo` を実行する。
2. メニューバーの Fluo の「Quit Fluo」(または `pkill -x fluo`)で止めてから、`./target/release/fluo &` で起動し直す。`Fluo.app` から起動すると直す前のままである。
3. メニューバーの Fluo を開き、「Open User Dictionary (N words)」の N が登録した件数か見る。「(no words)」なら `[[entry]]`・`word`・`readings` の行頭の `# ` を外して保存する。「Config error: dictionary.toml: line …」が出ていれば、その行を直す。
4. 「フルオの設定を開いて」「Fluo を起動して」と話し、「Fluo」で貼られるか見る。普段使う固有名詞や英字の語も同じように話す。
5. 直らない語は、貼られた文字列をその語の `readings` に足して保存し(起動し直さずに効く)、もう一度話す。それでも直らなければ、上の 2 つを貼る。

## 要件

- 登録した語(例: word が「Fluo」、readings が「フルオ」「ふるお」)が、貼り付け結果で登録の表記になる。
- どの層で効いていないかを切り分ける: 辞書の読み込み(置き場所と書式、反映のタイミング)、音声認識への手がかり、規則整形の置換、LLM 整形の検査(辞書の表記を壊さないか)。原因をこのタスクの本文に書く。
- 辞書の書式が誤っている場合は、メニューバー表示で分かる形にする。
- 「Fluo」と、利用者が普段使う固有名詞や英字の語で、前後を確かめる。
- 仕様を定めた Spec を合わせて直す。
