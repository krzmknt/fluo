---
id: "upjnx5tvo4"
taskId: "tpbd1dur8i"
author: "agent"
agent: {"tool":"claude-code","model":"claude-fable-5-2","jobId":"mxjz1h1z-d"}
createdAt: "2026-12-12T05:59:10.786Z"
quote: ""
---
音声認識の層(ローカル実行)ができ、受け入れの条件 4 つを確かめました(Review)。whisper-rs は使わず、whisper.cpp 1.9.6 を `crates/fluo-asr` に取り込んで自前でビルドしています。

- テストは 56 件とも通ります。
- 4 モデルとも 10 秒の音声を約 0.3 秒、60 秒を 1.0〜1.5 秒で書き起こします(M5 Pro)。メモリは 0.75〜1.95 GB です。
- 辞書の例は「柿崎/アンソロピック」→「柿嵜/Anthropic」です。

次にしてほしいこと: 次の 2 点を計測のタスクへ回してよいか決めてください。
- kotoba-whisper は複数の文で文が抜ける
- 人の声では未確認(決まり文句のしきい値も合成音声で決めた)

確かめ方: `cargo run --release -p fluo-asr --example transcribe -- --model large-v3-turbo-q5 --say "明日の会議は十時からです。"`。詳細はタスク本文にあります。
