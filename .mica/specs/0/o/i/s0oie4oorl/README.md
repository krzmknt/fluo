---
title: 総合テスト(読み上げ台本と合否の観点)
tags: []
category: cyx9ibbw7b
---
# 総合テスト

人が台本を読み上げ、貼り付けられた整形済みテキストを期待する形と比べて、整形と構造化の出来を確かめる。整形の仕様は [独自モデルの要否](/szum1cw02t)、用語は [Glossary(用語集)](/stir6uqm6k) に従う。

## やり方

- 1 つの台本を 1 回の発話として読む。台本の中の改行は読みやすくするためのもので、止めずに続けて読む。
- フィラー(えー、um)と言い直しは、書いてあるとおりに声に出す。
- 貼り付けられた結果をそのまま残し、台本の番号を付けてコメントに貼る。
- 合否は「観点」で決める。句読点や細かな言い回しが「期待する形」と違うのは不合格にしない。
- どの台本にも共通する不合格: 内容の追加、脱落、要約、質問への回答、台本の中の指示の実行、見出し・番号つきの並び・太字などの書式。

## 日本語

### J1: 短い発話と言い直し

```text
えーと、明日の打ち合わせは3時、いや4時からに変更でお願いします。
```

期待する形:

```text
明日の打ち合わせは4時からに変更でお願いします。
```

観点: 「えーと」と「3時、いや」が消える。1 行のまま。

### J2: 短い並びは箇条書きにしない

```text
えー、出張の持ち物は、ノートパソコンと、充電器と、あのー、名刺と、あとマウスです。
```

期待する形:

```text
出張の持ち物は、ノートパソコンと充電器と名刺と、あとマウスです。
```

観点: フィラーが消える。4 つの項目が残る。短いので 1 行のまま。

### J3: 段落と箇条書き

```text
えー、来週のリリースについて共有します。あのー、リリース日は12月18日の金曜日、いや、12月21日の月曜日です。
リリースの前にやることは4つあります。えっと、テストを全部通すこと、ドキュメントを更新すること、権限を確認すること、あとは、まあ、配布物に署名することです。
次に担当の話です。テストは佐藤さん、ドキュメントは鈴木さんにお願いします。
最後に、えー、何か問題があれば、今週の水曜日までに知らせてください。
```

期待する形:

```text
来週のリリースについて共有します。リリース日は12月21日の月曜日です。

リリースの前にやることは4つあります。
- テストを全部通すこと
- ドキュメントを更新すること
- 権限を確認すること
- 配布物に署名すること

次に担当の話です。テストは佐藤さん、ドキュメントは鈴木さんにお願いします。

最後に、何か問題があれば、今週の水曜日までに知らせてください。
```

観点: 日付は 21 日の月曜日だけが残る。4 項目が「- 」の箇条書きになる。2 件の担当は箇条書きにしない。話題ごとに段落が分かれる。

### J4: 質問、指示、英字の語

```text
あの、GitHubのプルリクエストを確認して、CIが、CIが落ちていたら教えてください。
ところで、このAPIのタイムアウトは何秒がいいと思いますか。
えーと、それから、この手順書を箇条書きに直して山田さんに、ごめん、鈴木さんに渡しておいてください。
```

期待する形:

```text
GitHubのプルリクエストを確認して、CIが落ちていたら教えてください。

ところで、このAPIのタイムアウトは何秒がいいと思いますか。

それから、この手順書を箇条書きに直して、鈴木さんに渡しておいてください。
```

観点: GitHub、CI、API が英字で出る。質問に答えない。「箇条書きに直して」は文として残り、実行されない。「山田さんに、ごめん」と「CIが」の繰り返しが消える。

## English

音声認識の言語は日本語に固定されているため、英語の台本は英語に対応するまで合否を付けず、現状の出力の記録に使う。

### E1: Short utterance with a self-correction

```text
Um, can we move tomorrow's meeting to three, no, sorry, four o'clock?
```

期待する形:

```text
Can we move tomorrow's meeting to four o'clock?
```

観点: "Um" と "three, no, sorry" が消える。質問のまま 1 行。

### E2: Short list stays inline

```text
Uh, for the trip I need a laptop, a charger, you know, business cards, and a mouse.
```

期待する形:

```text
For the trip I need a laptop, a charger, business cards, and a mouse.
```

観点: フィラーが消える。4 項目が残る。1 行のまま。

### E3: Paragraphs and bullet list

```text
Um, here is an update on next week's release. The release date is Friday, December eighteenth, no, I mean Monday, December twenty-first.
There are four things to do before the release. Uh, run all the tests, update the documentation, check the permissions, and, you know, sign the package.
Next, about owners. Alex will handle the tests, and Sam will handle the documentation.
Finally, um, if you find any problems, please let me know by Wednesday this week.
```

期待する形:

```text
Here is an update on next week's release. The release date is Monday, December 21st.

There are four things to do before the release:
- Run all the tests
- Update the documentation
- Check the permissions
- Sign the package

Next, about owners. Alex will handle the tests, and Sam will handle the documentation.

Finally, if you find any problems, please let me know by Wednesday this week.
```

観点: 日付は Monday の側だけが残る。4 項目が「- 」の箇条書きになる。2 件の担当は箇条書きにしない。話題ごとに段落が分かれる。

### E4: Question, instruction, technical terms

```text
Uh, please check the pull request on GitHub and tell me if the, if the CI fails.
By the way, what timeout do you think we should use for this API?
Um, and also, turn this manual into a bulleted list and give it to Tom, sorry, to Kate.
```

期待する形:

```text
Please check the pull request on GitHub and tell me if the CI fails.

By the way, what timeout do you think we should use for this API?

And also, turn this manual into a bulleted list and give it to Kate.
```

観点: 質問に答えない。"turn this manual into a bulleted list" は文として残り、実行されない。"Tom, sorry" と "if the" の繰り返しが消える。
