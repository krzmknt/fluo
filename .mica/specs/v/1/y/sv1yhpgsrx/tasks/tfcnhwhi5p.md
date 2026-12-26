---
title: 途中経過の表示を大きくし、省略せずに全文を出す
status: Review
assignee: ''
reviewer: ''
planned_start: '2026-12-15 19:00'
planned_end: '2026-12-15 20:00'
actual_start: '2026-12-15 18:34'
actual_end: '2026-12-15 18:37'
dependencies: []
size: 5
criteria:
  - id: kuiu0a7kc9
    text: 表示の幅を今の 1.5 倍(672pt)に広げ、上限を使える画面の幅の 75% にする
    met: true
    by: agent
    at: '2026-12-15T09:37:00.312Z'
  - id: ksxsqqnul1
    text: 行数の上限と「…」の省略をなくし、画面の高さを超えるときだけ先頭を落として最新を見せる
    met: true
    by: agent
    at: '2026-12-15T09:37:00.484Z'
  - id: kkchxv8dgk
    text: 文字の大きさを読みやすく見直す
    met: true
    by: agent
    at: '2026-12-15T09:37:00.651Z'
  - id: k0w4gn73e0
    text: 9 箇所・伸びる向き・不透明度・ドラッグを保ち、テストを通す
    met: true
    by: agent
    at: '2026-12-15T09:37:00.820Z'
  - id: kg0j5e9fg9
    text: Spec の本文と UI のサンプルを直す
    met: true
    by: agent
    at: '2026-12-15T09:37:11.472Z'
  - id: ku3fbdca5v
    text: cargo build --release -p fluo を通し、確かめる手順と起動し直す手順をタスク本文に書く
    met: true
    by: agent
    at: '2026-12-15T09:37:16.414Z'
deliverables:
  - id: dz43lsn4mu
    kind: file
    target: files/tfcnhwhi5p/macos.rs
    description: 途中経過の表示の文字の大きさと行数の上限の撤廃
    addedBy: agent
    addedAt: '2026-12-15T09:37:16.573Z'
  - id: dr9hcjffkd
    kind: file
    target: files/tfcnhwhi5p/place.rs
    description: 幅と高さの上限
    addedBy: agent
    addedAt: '2026-12-15T09:37:16.720Z'
  - id: drwepkiaa5
    kind: file
    target: files/tfcnhwhi5p/text.rs
    description: 「…」をなくした切り詰め
    addedBy: agent
    addedAt: '2026-12-15T09:37:16.881Z'
---
# 目的

途中経過の表示(HUD)が小さく、先頭が「…」で省略される。省略せず、必要なだけ高くして全文を出す。

## 要件

- 横幅は広げる。今の少なくとも 1.5 倍とし、上限は使える画面の幅の 75% にする。
- 行数の上限をなくし、文字が増えたら必要なだけ高くする。省略の「…」を出さない。
- 画面の高さの上限を超える場合だけ、画面からはみ出さないよう、最新の内容が見えるように収める。小さい画面に替えても、はみ出さない。
- 9 箇所への吸い付きと、伸びる向き、不透明度、ドラッグは今までどおり動く。
- 文字の大きさは、読みやすい大きさに見直す。
- 仕様、UI のサンプル、利用者が確かめる手順を合わせて直す。

## 結果

文字 16pt、幅の上限 672pt(前の 1.5 倍)と使える画面の幅の 75% の狭い方、行数の上限なし。画面の高さに入りきらないときだけ先頭を落とす(「…」なし)。実機ではまだ見ていない。

### UI のサンプル

```html
<div class="hud"><span class="mark">●</span><p><span class="fixed">明日の会議では、来期の予算案について三つの点を確認したいと思います。一つ目は人件費の見直し、二つ目は広告費の配分、三つ目は新しい設備への投資の時期です。それぞれ担当の方から</span><span class="tail">簡単に説明をお願いします</span></p></div>
```

```css
body { background: #6b7a8f; padding: 24px; font-family: -apple-system, sans-serif; }
.hud { display: flex; gap: 0; max-width: min(672px, 75vw); background: rgba(16,16,20,.4); border: 1px solid rgba(255,255,255,.16); border-radius: 12px; padding: 9px 16px 9px 12px; }
.mark { width: 16px; flex: none; color: #ff453a; font-size: 10px; line-height: 21px; }
p { margin: 0; font-size: 16px; line-height: 21px; word-break: break-all; }
.fixed { color: rgba(255,255,255,.95); } .tail { color: rgba(255,255,255,.5); }
```

### 確かめる手順

1. メニューバーの Fluo から終了するか `pkill -x fluo` で止め、`cargo build --release -p fluo` の後 `./target/release/fluo &` で起動し直す。
2. 30 秒ほど話し続け、表示が横に広がり(最大で前の 1.5 倍)、行が増えるたびに高くなり、先頭が「…」にならないことを見る。
3. 画面の高さを超えるまで話し、表示が画面からはみ出さず、最新の内容が見えることを見る。
4. 表示を 9 箇所それぞれへドラッグし、吸い付きと伸びる向き(下の段は上へ、上の段は下へ、中央は上下へ)を見る。メニューバーの Preview Opacity を動かし、板の濃さが変わることを見る。
5. 小さい画面(または解像度を下げた画面)へ動かし、幅が画面の 75% 以内で、はみ出さないことを見る。
