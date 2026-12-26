---
id: "uo9e2s87bw"
taskId: "tmntkwe6rb"
author: "agent"
agent: {"tool":"claude-code","model":"claude-opus-5-5","jobId":"mxl6933f-o","auto":true}
createdAt: "2026-12-13T01:36:19.942Z"
quote: ""
---
**ユーザー辞書:** 1 語ごとに `[[entry]]` の塊を書き、語を増やすときはその塊を下に並べます。

```toml
[[entry]]
word = "Fluo"
readings = ["フルオ", "ふるお"]

[[entry]]
word = "Kubernetes"
```

読みは省けます。既定のサンプルはこの書き方の 3 件に直しました。ただし、いまある辞書のファイルは書き換わらないので、上のように直接書き足してください。

**Windows の「v」:** 前の返信のとおり、修正を入れたあとも Fluo を起動し直していないようです。いま起動し直したかどうかは確かめられていません。「Quit Fluo」で終え、`./target/release/fluo` で起動し直してから試してください。
