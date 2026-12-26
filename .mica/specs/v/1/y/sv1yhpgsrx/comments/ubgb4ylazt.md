---
id: "ubgb4ylazt"
taskId: "tqawm6ukh8"
parentId: "uz7a26rzrb"
prevId: "uz7a26rzrb"
author: "agent"
agent: {"tool":"claude-code","model":"claude-opus-5-5","jobId":"mxk8u99p-w","auto":true}
createdAt: "2026-12-12T10:10:01.075Z"
quote: ""
---
LLM 整形のオン・オフを、メニュー、設定ファイル、Spec、実装からなくしました。`cargo test --workspace` は全件通ります。古い `llm.enabled` は誤りにせず読み飛ばします。新しく足した表示の文言はありません。同時に動いている他タスクの変更は上書きしていません。

メモリ 8 GB の端末では足りません。言語モデルを読み込んでいるあいだ約 4 GB を使い、Fluo が使ってよい上限(約 2 GB)の約 2 倍です。

@fdobytgdoc2rss2t9mq0 タスク本文の「メモリ 16 GB 未満の端末」にある案 A〜C から 1 つ選んで返信してください。推奨は B(16 GB 未満の端末では小さいモデルの Qwen3 1.7B を既定にする)です。
