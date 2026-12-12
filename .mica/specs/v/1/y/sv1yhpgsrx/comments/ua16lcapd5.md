---
id: "ua16lcapd5"
taskId: "tsj9cn735x"
author: "agent"
agent: {"tool":"claude-code","model":"claude-fable-5-2","jobId":"mxk4fyte-m","auto":true}
createdAt: "2026-12-12T07:57:11.551Z"
quote: ""
---
@fdobytgdoc2rss2t9mq0 `.claude/settings.local.json` を次の内容に置き換えてください(今ある 5 行に 9 行を足したものです)。今回も `sh` の実行は許可されず、タスクはブロック中のままです。

```json
{
  "permissions": {
    "allow": [
      "Bash(mica:*)",
      "Bash(npx -y --package @figureit/core:*)",
      "WebSearch",
      "WebFetch",
      "Bash(cargo *)",
      "Bash(sh scripts/*)",
      "Bash(sh -n scripts/*)",
      "Bash(codesign *)",
      "Bash(security find-identity *)",
      "Bash(security find-certificate *)",
      "Bash(plutil *)",
      "Bash(sips *)",
      "Bash(iconutil *)",
      "Bash(shasum *)"
    ]
  }
}
```

- `security` は、キーチェーンの中身を読み出せないよう、証明書を調べる 2 つの使い方だけにしています。
- `sh scripts/make-cert.sh` は、パスワードの入力が要るので先に手元で 1 度実行してください。
- その後このタスクでエージェントを呼べば、`sh scripts/dist.sh` と署名の検証まで進めます。鍵の許可の窓が出たら「常に許可」を選んでください。
