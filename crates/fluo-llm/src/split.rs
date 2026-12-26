//! 長い発話を文の切れ目で分ける。ローカル実行とクラウド実行が共通に使える。
//!
//! 分けたものを順につなぐと、もとの文字列に戻る(1 文字も足さず、落とさない)。

/// 1 つのまとまりの文字数の目安。これを超えないように文をまとめる。
///
/// 20 秒の発話にあたる。まとまりが短いほど、言語モデルが内容を落としたり足したりしにくく、
/// 時間切れになったときに整形を省く範囲も小さくなる。短すぎると、言い直しが文をまたぐときに
/// 前後がつながらない。
pub const TARGET_CHARS: usize = 120;

/// 文の終わりになる文字。
fn ends_sentence(c: char) -> bool {
    matches!(c, '。' | '!' | '?' | '\u{FF01}' | '\u{FF1F}' | '\n')
}

/// 文の終わりの後ろに続けて付く文字(閉じかっこ、重ねた記号、空白)。
fn trails_sentence(c: char) -> bool {
    ends_sentence(c) || c.is_whitespace() || matches!(c, '」' | '』' | ')' | '\u{FF09}')
}

/// 文字列を文に分ける。文の終わりの記号と、その後ろの空白は、前の文に付ける。
pub fn sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        if !ends_sentence(c) {
            continue;
        }
        while let Some(&(_, next)) = chars.peek() {
            if trails_sentence(next) {
                chars.next();
            } else {
                break;
            }
        }
        let end = chars.peek().map(|&(index, _)| index).unwrap_or(text.len());
        out.push(&text[start..end]);
        start = end;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// 文字列を、[`TARGET_CHARS`] を目安にしたまとまりに分ける。
///
/// 文の切れ目で分ける。目安の 1.5 倍より長い文は、読点か空白、なければ目安の文字数で分ける。
pub fn chunks(text: &str) -> Vec<&str> {
    chunks_of(text, TARGET_CHARS)
}

/// 目安の 1.5 倍より長い文を、目安の文字数までにある最後の切れ目で分ける。切れ目がなければ
/// 目安の文字数で分ける。
///
/// 音声認識が句読点を付けず、規則整形でも句点を補えなかった長い文が、1 つのまとまりのまま
/// 言語モデルへ渡って時間切れになるのを防ぐ。分けたものを順につなぐと、もとの文に戻る。
fn pieces(sentence: &str, target: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = sentence;
    while rest.chars().count() > target + target / 2 {
        let mut cut = None;
        // 分ける位置の候補。強いものから、読点か空白、「て」「で」の後ろで漢字かカタカナが
        // 始まる所(「予定で|来週」)、ほかの助詞の後ろで漢字かカタカナが始まる所。
        let mut breaks: [Option<usize>; 3] = [None; 3];
        let mut previous = None;
        for (count, (index, c)) in rest.char_indices().enumerate() {
            if count >= target {
                cut = Some(index);
                break;
            }
            if count >= target / 3 {
                if c == '、' || c == '\u{FF0C}' || c.is_whitespace() {
                    breaks[0] = Some(index + c.len_utf8());
                } else if !is_hiragana(c) && !c.is_ascii_punctuation() {
                    match previous {
                        Some('て' | 'で') => breaks[1] = Some(index),
                        Some('と' | 'が' | 'は' | 'を' | 'に' | 'も') => {
                            breaks[2] = Some(index)
                        }
                        _ => {}
                    }
                }
            }
            previous = Some(c);
        }
        let Some(cut) = breaks.iter().flatten().next().copied().or(cut) else {
            break;
        };
        out.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

fn is_hiragana(c: char) -> bool {
    ('\u{3041}'..='\u{309F}').contains(&c) || c == 'ー'
}

/// 文字列を、`target` 文字を目安にしたまとまりに分ける。
pub fn chunks_of(text: &str, target: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut end = 0;
    let mut count = 0;
    let parts = sentences(text)
        .into_iter()
        .flat_map(|sentence| pieces(sentence, target));
    for sentence in parts {
        let length = sentence.chars().count();
        if count > 0 && count + length > target {
            out.push(&text[start..end]);
            start = end;
            count = 0;
        }
        end += sentence.len();
        count += length;
    }
    if start < text.len() {
        out.push(&text[start..]);
    }
    out
}

/// まとまりを、整える中身と、後ろの空白に分ける。空白は言語モデルへ渡さず、後でつなぎ直す。
pub fn split_trailing_space(chunk: &str) -> (&str, &str) {
    let body = chunk.trim_end();
    (body, &chunk[body.len()..])
}

/// まとまりをまたいで 1 つの段落につなぐ長さの上限(文字数)。
///
/// 言語モデルはまとまりごとに整えるので、まとまりの境は話題の切れ目を知らない。境の前後が
/// どちらも文の段落なら 1 つの段落につなぐが、つないだ段落がこれを超えるなら、境で段落を
/// 分ける(長い発話が改行のない 1 つの段落に戻らないため)。まとまり 2 つ分より少し短い。
pub const PARAGRAPH_MAX_CHARS: usize = 200;

/// 整えたまとまりのあいだに置く区切りを決める。
///
/// `before` は前のまとまりまでをつないだ文字列、`after` は次のまとまりの整えた文字列
/// (どちらも後ろの空白なし)、`trailing` は
/// 前のまとまりの入力の後ろにあった空白である。段落と箇条書きに分けない(`layout` でない)
/// ときと、`trailing` に改行があるときは、`trailing` をそのまま使う。分けるときは次のとおり。
///
/// - 後ろが箇条書きの行(`- `)で始まり、前が箇条書きの行か「:」で終わる行なら、改行 1 つ
///   (箇条書きを続ける)。
/// - 前後のどちらかが箇条書きなら、空行(段落を分ける)。
/// - どちらも文の段落なら、つないだ段落が [`PARAGRAPH_MAX_CHARS`] を超えるときだけ空行、
///   それ以外は `trailing`(同じ段落につなぐ)。
pub fn separator(before: &str, after: &str, trailing: &str, layout: bool) -> String {
    if !layout || before.is_empty() || after.is_empty() || trailing.contains('\n') {
        return trailing.to_string();
    }
    let bullet = crate::check::BULLET;
    let last_line = before.lines().last().unwrap_or("").trim();
    let first_line = after.lines().next().unwrap_or("").trim_start();
    let before_is_bullet = last_line.starts_with(bullet);
    if first_line.starts_with(bullet) {
        let leads_list =
            before_is_bullet || last_line.ends_with(':') || last_line.ends_with('\u{FF1A}');
        return if leads_list { "\n" } else { "\n\n" }.to_string();
    }
    if before_is_bullet {
        return "\n\n".to_string();
    }
    let last_paragraph = before.rsplit("\n\n").next().unwrap_or("");
    let first_paragraph = after.split("\n\n").next().unwrap_or("");
    if last_paragraph.chars().count() + first_paragraph.chars().count() > PARAGRAPH_MAX_CHARS {
        "\n\n".to_string()
    } else {
        trailing.to_string()
    }
}

/// 次のまとまりと一緒に整え直す、前のかたまりの長さの上限(文字数)。
///
/// 見直す範囲は、直前の 1 つのかたまりと次のまとまりだけにする(それより前は整え直さない)。
/// 言語モデルに渡す長さは、まとまり 2 つ分ほどに収まる。
pub const CARRY_MAX_CHARS: usize = TARGET_CHARS;

/// それまでにつないだ文字列(後ろの空白なし)のうち、次のまとまりと一緒に整え直す部分の
/// 始まり(バイトの位置)を返す。整え直さないときは `None`。
///
/// 整え直すのは、最後のかたまり(最後の空行より後ろ。段落 1 つか、前置きの行と箇条書き)
/// で、[`CARRY_MAX_CHARS`] 文字以下のときだけである。前のまとまりで始まった数え上げや
/// 箇条書きを、次のまとまりの項目と 1 つの箇条書きにまとめられるようにするためである。
pub fn carry_start(joined: &str) -> Option<usize> {
    if joined.trim().is_empty() {
        return None;
    }
    let start = joined.rfind("\n\n").map(|index| index + 2).unwrap_or(0);
    let block = &joined[start..];
    (block.chars().count() <= CARRY_MAX_CHARS).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carries_only_the_last_short_block() {
        assert_eq!(carry_start(""), None);
        assert_eq!(carry_start("一つ目の段落です。"), Some(0));
        let text = "前の段落です。\n\nお願い:\n- 一つ目\n- 二つ目";
        assert_eq!(
            &text[carry_start(text).unwrap()..],
            "お願い:\n- 一つ目\n- 二つ目"
        );
        let long = format!("前の段落です。\n\n{}", "あ".repeat(CARRY_MAX_CHARS + 1));
        assert_eq!(carry_start(&long), None);
    }

    #[test]
    fn separator_keeps_lists_and_paragraphs_across_chunks() {
        // 分けない発話は、入力の空白のまま。
        assert_eq!(separator("前の文。", "後の文。", "", false), "");
        assert_eq!(separator("- 前", "- 後", " ", false), " ");
        // 箇条書きがまとまりをまたいで続く。
        assert_eq!(
            separator("持ち物:\n- 充電器", "- 社員証\n\n次の話です。", "", true),
            "\n"
        );
        // 前置きの文の後ろで、箇条書きが次のまとまりから始まる。
        assert_eq!(
            separator("連絡です。\n\n持ち物:", "- 充電器\n- 社員証", "", true),
            "\n"
        );
        // 文の段落の後ろで、箇条書きが始まる。
        assert_eq!(separator("連絡です。", "- 充電器", "", true), "\n\n");
        // 箇条書きの後ろで、文の段落が始まる。
        assert_eq!(
            separator("- 充電器\n- 社員証", "次の話です。", "", true),
            "\n\n"
        );
        // 短い段落どうしは、同じ段落につなぐ。
        assert_eq!(
            separator(
                "前の段落。\n\n短い文。",
                "続きの文。\n\n別の段落。",
                "",
                true
            ),
            ""
        );
        // つなぐと長すぎる段落は、境で分ける。
        let long = "あ".repeat(120);
        assert_eq!(separator(&long, &long, "", true), "\n\n");
        // 入力にあった改行は、そのまま使う。
        assert_eq!(separator("前。", "後。", "\n", true), "\n");
        // 空のまとまりの前後は、入力の空白のまま。
        assert_eq!(separator("", "後。", " ", true), " ");
    }

    #[test]
    fn sentences_keep_every_character() {
        let text = "一つ目です。二つ目ですか? 三つ目!!\n四つ目「はい。」五つ目";
        let parts = sentences(text);
        assert_eq!(
            parts,
            vec![
                "一つ目です。",
                "二つ目ですか? ",
                "三つ目!!\n",
                "四つ目「はい。」",
                "五つ目"
            ]
        );
        assert_eq!(parts.concat(), text);
    }

    #[test]
    fn short_text_is_one_chunk() {
        assert_eq!(
            chunks("今日は晴れです。散歩に行きます。"),
            vec!["今日は晴れです。散歩に行きます。"]
        );
        assert!(chunks("").is_empty());
    }

    #[test]
    fn long_text_is_split_at_sentence_ends() {
        let sentence = "これは二十文字ちょうどの文になっています。";
        assert_eq!(sentence.chars().count(), 21);
        let text = sentence.repeat(12);
        let parts = chunks(&text);
        assert_eq!(parts.concat(), text);
        assert_eq!(parts.len(), 3);
        for part in &parts {
            assert!(part.chars().count() <= TARGET_CHARS);
            assert!(part.ends_with('。'));
        }
    }

    #[test]
    fn a_sentence_a_little_longer_than_the_target_stays_whole() {
        let long = "あ".repeat(170);
        let text = format!("短い文。{}。終わり。", long);
        let parts = chunks(&text);
        assert_eq!(parts.concat(), text);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[1].chars().count(), 171);
    }

    #[test]
    fn a_long_sentence_is_split_at_commas() {
        let clause = format!("{}、", "い".repeat(49));
        let text = clause.repeat(8);
        let parts = chunks(&text);
        assert_eq!(parts.concat(), text);
        assert!(parts.len() >= 3, "{:?}", parts);
        for part in &parts {
            assert!(part.chars().count() <= TARGET_CHARS, "{}", part);
            assert!(part.ends_with('、'));
        }
    }

    #[test]
    fn text_without_any_break_is_cut_at_the_target() {
        let text = "句点のない文字列".repeat(40);
        let parts = chunks(&text);
        assert_eq!(parts.concat(), text);
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].chars().count(), TARGET_CHARS);
        assert!(parts
            .iter()
            .all(|part| part.chars().count() <= TARGET_CHARS * 3 / 2));
    }

    #[test]
    fn a_long_sentence_without_commas_is_split_after_te_or_de() {
        let text = "今日の振り返りとしては午前中にログの調査をして午後からはゲートウェイの設計の検討をして夕方にレビューの指摘の対応をしたという流れで明日は設計の続きとテストの追加とリリースの準備をする予定で来週の頭にはリリースしたいというところでただリリースの前にもう一度全体の動作確認をしておきたいのと設定ファイルの移行の手順を書いておきたいのとあと利用者向けの説明の文章を用意しておきたいという感じで全部で三つくらいやることが残っている状況";
        let parts = chunks(text);
        assert_eq!(parts.concat(), text);
        assert!(parts.len() >= 2);
        assert!(parts[0].ends_with("予定で"), "{:?}", parts);
        assert!(parts[1].starts_with("来週"));
    }

    #[test]
    fn trailing_space_is_kept_aside() {
        assert_eq!(split_trailing_space("一行目。\n\n"), ("一行目。", "\n\n"));
        assert_eq!(split_trailing_space("そのまま"), ("そのまま", ""));
    }
}
