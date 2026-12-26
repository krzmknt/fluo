---
title: 話した内容の履歴を見て、もう一度貼り付けられるようにする
status: Review
assignee: ''
reviewer: ''
planned_start: '2026-12-15 19:00'
planned_end: '2026-12-15 20:00'
actual_start: '2026-12-15 18:34'
actual_end: '2026-12-15 18:47'
dependencies: []
size: 8
criteria:
  - id: k56gxywuvi
    text: '履歴の保存(共通の部分): 新しい順、50 件・7 日、ファイルの権限 0600、全消去'
    met: true
    by: agent
    at: '2026-12-15T09:42:27.674Z'
  - id: k4b3fwz99r
    text: '制御部: 貼り付け・コピー・クリップボードに残した・貼り付けの失敗のときに履歴へ足し、パスワード欄では残さず、ログに中身を書かない'
    met: true
    by: agent
    at: '2026-12-15T09:42:27.831Z'
  - id: kmq8rb9zfn
    text: 設定 history.enabled の読み書きと、オフで履歴を消す
    met: true
    by: agent
    at: '2026-12-15T09:42:27.987Z'
  - id: kw1mknxle8
    text: >-
      メニューバー表示: History の一覧(先頭だけ、全文はツールチップ)、選ぶとクリップボードへ、Save History と Clear
      History
    met: true
    by: agent
    at: '2026-12-15T09:42:28.144Z'
  - id: kuwbv56nr3
    text: テストを足して通し、cargo build --release -p fluo を通す
    met: true
    by: agent
    at: '2026-12-15T09:43:57.915Z'
  - id: krfoloic8e
    text: Spec(Fluo・用語集・メニューの項目)に履歴の決まりを書き、タスク本文に確かめる手順と起動し直す手順を書く
    met: true
    by: agent
    at: '2026-12-15T09:43:58.566Z'
deliverables:
  - id: d8v2vd46pt
    kind: file
    target: files/tbwy26m90a/history.rs
    description: 'Saves the history (newest first, 50 entries, 7 days, 0600)'
    addedBy: agent
    addedAt: '2026-12-15T09:43:58.078Z'
  - id: ddj40p5ul8
    kind: file
    target: files/tbwy26m90a/history-2.rs
    description: Controller tests for the history
    addedBy: agent
    addedAt: '2026-12-15T09:43:58.232Z'
  - id: du1vlwpn5s
    kind: ref
    target: /sv1yhpgsrx
    description: History section in the Fluo Spec
    addedBy: agent
    addedAt: '2026-12-15T09:43:58.392Z'
---
# 目的

過去に話した内容をもう一度貼り付けたい。整形済みテキストの履歴を見て、選んで貼り付けられるようにする。

## 要件

- 貼り付けた整形済みテキストを、新しいものから履歴に残す。
- メニューバー表示から履歴を開き、1 件選ぶとクリップボードに入れる(選んだ後の貼り付け操作の方法も決める)。長いものは先頭だけを一覧に出し、全文を見られるようにする。
- 件数の上限と保存期間を決める。履歴の全消去と、履歴の保存のオフを設定とメニューで選べる。
- 履歴は発話の内容そのものなので、保存先と権限、ログに書かないこと、パスワード欄などでは残さないことを決めて Spec に書く。
- 「入力欄がないのでクリップボードに残した」場合と、処理に失敗して貼り付けられなかった場合も、履歴で取り出せるようにする。
- 表示の文言は英語にする。

## 結果

決まりは [Fluo(音声入力の整形・貼り付けツール)](/sv1yhpgsrx) の「履歴」に書いた。代役の層を使うテストでは確かめた。実機(メニューの表示、ツールチップ、⌘V での貼り付け、パスワード欄の判定)ではまだ確かめていない。

## 起動し直す手順

1. 動いている Fluo をメニューバー表示の「Quit Fluo」で止める(インストールして常駐させている場合は `launchctl bootout gui/$(id -u)/io.github.krzmknt.fluo`)。
2. `cargo build --release -p fluo` の後、`./target/release/fluo` で起動する。

## 確かめる手順

1. テキストエディタに 1 回話して貼り付ける。デスクトップを選んだ状態でも 1 回話す。
2. メニューバー表示の「History」を開き、新しい順に 2 件あり、2 件目に「(not pasted)」が付くことを見る。長い発話は先頭 40 文字と「…」で、行にポインタを置くと全文のツールチップが出ることを見る。
3. 1 件を選び、コピーの知らせが出た後、テキストエディタで ⌘V を押して貼り付くことを見る。
4. Safari などのパスワード欄に話して貼り付け、履歴に増えないことを見る。
5. 「Clear History」で一覧が「No history yet」になり、`~/Library/Application Support/fluo/history.txt` が消えることを見る。`ls -l` で、ある間は `-rw-------` であることも見る。
6. 「Save History」の印を外すと「History is off」になり、設定ファイルに `[history] enabled = false` が書かれることを見る。
