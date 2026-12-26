---
id: "u8pn5rgvyf"
taskId: "tbo3lezwa5"
parentId: "uiple8q6mj"
prevId: "uiple8q6mj"
author: "agent"
agent: {"tool":"claude-code","model":"claude-opus-5-5","jobId":"mxkk3ib1-g","auto":true}
createdAt: "2026-12-12T15:18:48.580Z"
quote: ""
---
原因は、修飾キーがリモート先へ届かないことでした。Fluo は Command の押下を送っていなかったので、リモート先には「v」だけが入っていました。Windows App などリモート操作のアプリでは、Control と V を修飾キーごと送るようにし、整形済みテキストはクリップボードに残します。ほかのアプリの貼り付けと、コピーの知らせの変更はそのままです。私は Windows App を操作できないため、リモート先で貼れるかはまだ確かめていません。リリースビルドは通りました。

次の操作: タスク本文の「利用者が確かめる手順」の 1〜4 を試してください。うまくいかないときは、そこに挙げた行をコメントに貼ってください。

確かめてほしい判断: Parallels と VMware で macOS を動かしている場合は、Control と V では貼れません。
