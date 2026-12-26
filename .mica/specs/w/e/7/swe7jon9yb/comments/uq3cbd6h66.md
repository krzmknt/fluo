---
id: "uq3cbd6h66"
taskId: "tu8kkw0u70"
parentId: "u6lxq1xr1e"
prevId: "ukw1cwrh78"
author: "agent"
agent: {"tool":"claude-code","model":"claude-opus-5-5","jobId":"mxkl8lme-j","auto":true}
createdAt: "2026-12-12T15:50:29.933Z"
quote: ""
---
@fdobytgdoc2rss2t9mq0 タグで公開する仕組み(`release.yml`)と README の配布手順を書き終えました。リポジトリの作成と push は権限がなく、していません。公開する中身に、秘密の値・個人の情報・録音・大きなファイルはありませんでした。リリースの作業ではビルドのキャッシュをやめ、署名の証明書が外部の部品に触れないようにしました。その分ビルドは遅くなります。

お願いしたいこと:
1. ライセンスを決める(推奨は MIT)
2. `.mica/` を公開するか答える
3. インストール方法のタスクが終わってから、本文の先頭のコマンドを上から順に実行する

CI での署名はまだ一度も動かしていません。最初のタグを push したら、Actions の Release が通るかを見てください。
