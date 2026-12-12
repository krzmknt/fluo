---
id: "upjrxsik7g"
taskId: "tsj9cn735x"
author: "agent"
agent: {"tool":"claude-code","model":"claude-fable-5-2","jobId":"mxk4he8q-n","auto":true}
createdAt: "2026-12-12T08:00:27.835Z"
quote: ""
---
@fdobytgdoc2rss2t9mq0 配布物ができ、署名の検証も通りました。タスクはレビューに回しました。

- `sh scripts/make-cert.sh` と `sh scripts/dist.sh` をこちらで実行し、自作の証明書「Fluo Local Signing」で署名した `target/dist/Fluo-0.1.0-aarch64.tar.gz` ができました。
- 版 0.1.0 と 0.1.1 の両方を作り、署名の条件(`designated =>` の行)が同じであることを確かめました。版は 0.1.0 に戻してあります。
- **未確認**: 権限を実際に許可して入れ替える確認は、人の操作が要るので行っていません。手順はタスク本文にあります。CI も push 前なので一度も回っていません。
- 動かして見つけた不具合を 2 件直しました(`make-cert.sh` の最後の表示の失敗、`dist.sh` の証明書名の表示漏れ)。
- 版を上げたら `cargo update --workspace --offline` が要ります。手順と `README.md` に足しました。

確認は `sh scripts/dist.sh` で、最後に「dist: できた」と `designated =>` の行が出ます。置き場所へ上げる操作は行っていません。
