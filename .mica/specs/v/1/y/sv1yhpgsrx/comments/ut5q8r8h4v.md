---
id: "ut5q8r8h4v"
taskId: "tbo3lezwa5"
parentId: "uiple8q6mj"
prevId: "u8pn5rgvyf"
author: "human"
userId: "fdobytgdoc2rss2t9mq0"
createdAt: "2026-12-12T15:39:31.930Z"
quote: ""
---
利用者の実機で、修正後もまた「v」だけが入力されました。先にタスク本文へこの結果を書いてから、原因を調べ直してください。確かめること: (1) 今動いている常駐アプリ(PID 9116)が修正後のビルドで起動されたものか(起動時刻と実行ファイルの更新時刻)。(2) ~/Library/Logs/fluo/fluo.log に remote app の行が出ているか、focus role の行になっていて Windows App がリモート操作のアプリと判定されていないか(入っている Windows App のバンドル ID を実物の Info.plist で確かめる)。(3) Control の印は送れていても Windows App が受け取らない作り(送り方、順序、押下の間隔、イベントの送り先、アプリ独自のクリップボードや Unicode 入力のモード)。クリップボードに頼らず文字を直接打ち込む方式も案として比べてください。ログを読めないときは、利用者に貼ってもらうコマンドを 1 行で本文の先頭に書いてください。直ったことを実機で確かめていないのに直ったと書かないでください。
