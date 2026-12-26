//! 音声認識モデルが、無音や雑音に対して出しがちな決まり文句の扱い。
//!
//! 音声認識モデルは、無音や雑音の区間に、学習に使われた動画の締めの文句や挨拶を
//! 書き起こすことがある。発話にない内容を貼り付けないために、次の順で落とす。
//! 文の単位(「。」「!」「?」と改行で区切る)で見る。
//!
//! 1. 注記だけの文(「(音楽)」「[拍手]」「♪」など)は落とす。
//! 2. 動画の締めの文句([`OUTRO_PHRASES`])は、発話の末尾に続いているものを落とす。
//!    生テキストの全体が締めの文句だけなら、生テキストは空になる。
//! 3. 声がない区間では、締めの文句に加えて、ありふれた挨拶([`GREETING_PHRASES`])と、
//!    短い語([`SHORT_WORD_CHARS`] 文字まで。「はい」「ごめん」など)も落とす。
//!    声がない区間とは、書き起こした文字の確からしさの平均が [`LOW_CONFIDENCE_THRESHOLD`] を
//!    下回る区間か、音声認識モデルが「声がない」とみた確率が [`NO_SPEECH_THRESHOLD`] 以上の区間。
//!    計ったかぎり後者の確率は無音でも 0 のままなので、実際に効くのは前者。
//! 4. 生テキストの全体が、手がかりとして渡した文字列そのものなら、空にする。
//!
//! ありふれた挨拶(「ありがとうございました」など)と短い語は、利用者が実際に口述することが
//! あるので、声がある区間では落とさない。声がない区間でも、一覧にない長い文は残す
//! (聞き取りにくい発話を捨てないため)。
//!
//! 生テキストが空になった発話は、制御部が何も貼り付けずに待機へ戻す(エラーにしない)。

/// 音声認識の結果の 1 区間。
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    /// 書き起こした文字列。
    pub text: String,
    /// 音声認識モデルが、この区間に声がないとみた確率(0.0 から 1.0)。
    pub no_speech_prob: f32,
    /// 書き起こした文字の確からしさの平均(0.0 から 1.0)。無音や雑音から書き起こした区間では
    /// 低くなる。
    pub confidence: f32,
}

/// 「声がない」とみなす確率の下限。whisper の既定の値と同じ。
pub const NO_SPEECH_THRESHOLD: f32 = 0.6;

/// 文字の確からしさの平均がこれを下回る区間は、声がない区間として扱う。
/// 計った値は、無音と雑音から出た語で 0.11 から 0.51、読み上げた発話で 0.93 以上。
pub const LOW_CONFIDENCE_THRESHOLD: f32 = 0.6;

/// 声がない区間で落とす短い語の長さの上限(句読点と空白を除いた文字数)。
pub const SHORT_WORD_CHARS: usize = 4;

/// 動画の締めの文句。口述で言うことがまずないもの。句読点と空白を除いた形で持つ。
pub const OUTRO_PHRASES: &[&str] = &[
    "ご視聴ありがとうございました",
    "ご視聴ありがとうございます",
    "ご視聴いただきありがとうございました",
    "ご視聴いただきありがとうございます",
    "最後までご視聴ありがとうございました",
    "最後までご視聴ありがとうございます",
    "最後までご視聴いただきありがとうございました",
    "最後までご視聴いただきありがとうございます",
    "最後までご覧いただきありがとうございました",
    "最後までご覧いただきありがとうございます",
    "字幕視聴ありがとうございました",
    "チャンネル登録お願いします",
    "チャンネル登録をお願いします",
    "チャンネル登録よろしくお願いします",
    "チャンネル登録をよろしくお願いします",
    "チャンネル登録お願いいたします",
    "チャンネル登録よろしくお願いいたします",
    "高評価とチャンネル登録お願いします",
    "高評価とチャンネル登録をお願いします",
    "高評価とチャンネル登録よろしくお願いします",
    "チャンネル登録と高評価お願いします",
    "チャンネル登録と高評価をお願いします",
    "チャンネル登録と高評価よろしくお願いします",
    "次回もお楽しみに",
    "次の動画でお会いしましょう",
    "また次の動画でお会いしましょう",
    "それではまた次の動画でお会いしましょう",
];

/// ありふれた挨拶。声がない区間でだけ落とす。句読点と空白を除いた形で持つ。
pub const GREETING_PHRASES: &[&str] = &[
    "ありがとうございました",
    "ありがとうございます",
    "どうもありがとうございました",
    "お疲れ様でした",
    "お疲れさまでした",
    "おやすみなさい",
    "おはようございます",
    "こんにちは",
    "こんばんは",
    "さようなら",
    "はい",
    "ん",
];

/// 区間の並びから、決まり文句を落とした生テキストを作る。
/// `prompt` は手がかりとして渡した文字列(なければ `None`)。
pub fn clean(segments: &[Segment], prompt: Option<&str>) -> String {
    struct Sentence<'a> {
        text: &'a str,
        normalized: String,
        no_speech: bool,
        keep: bool,
    }

    let mut sentences: Vec<Sentence> = Vec::new();
    for segment in segments {
        let no_speech = segment.no_speech_prob >= NO_SPEECH_THRESHOLD
            || segment.confidence < LOW_CONFIDENCE_THRESHOLD;
        for text in split_sentences(&segment.text) {
            sentences.push(Sentence {
                text,
                normalized: normalize(text),
                no_speech,
                keep: true,
            });
        }
    }

    for sentence in &mut sentences {
        if sentence.normalized.is_empty() {
            // 注記や記号だけの文。空白だけの文もここに入るが、落としても文字は減らない。
            sentence.keep = sentence.text.trim().is_empty();
        } else if sentence.no_speech
            && (is_listed(OUTRO_PHRASES, &sentence.normalized)
                || is_listed(GREETING_PHRASES, &sentence.normalized)
                || sentence.normalized.chars().count() <= SHORT_WORD_CHARS)
        {
            sentence.keep = false;
        }
    }

    // 末尾に続く締めの文句。
    for sentence in sentences.iter_mut().rev() {
        if !sentence.keep || sentence.text.trim().is_empty() {
            continue;
        }
        if is_listed(OUTRO_PHRASES, &sentence.normalized) {
            sentence.keep = false;
        } else {
            break;
        }
    }

    let text: String = sentences
        .iter()
        .filter(|sentence| sentence.keep)
        .map(|sentence| sentence.text)
        .collect();
    let text = text.trim();

    if let Some(prompt) = prompt {
        let prompt = normalize(prompt);
        if !prompt.is_empty() && normalize(text) == prompt {
            return String::new();
        }
    }
    text.to_string()
}

fn is_listed(list: &[&str], normalized: &str) -> bool {
    list.contains(&normalized)
}

/// 文の終わり(「。」「!」「?」と改行)の後ろで区切る。区切った文をつなぐと元の文字列に戻る。
fn split_sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if is_sentence_end(c) {
            // 続く文の終わりの記号(「!?」など)は同じ文に入れる。
            let mut end = index + c.len_utf8();
            while let Some(&(next_index, next)) = chars.peek() {
                if is_sentence_end(next) {
                    end = next_index + next.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            sentences.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        sentences.push(&text[start..]);
    }
    sentences
}

fn is_sentence_end(c: char) -> bool {
    // U+FF01 と U+FF1F は、全角の感嘆符と疑問符。
    matches!(c, '。' | '!' | '?' | '\u{FF01}' | '\u{FF1F}' | '\n')
}

/// 見比べるための形にする。注記(かっこで囲んだ部分)、句読点、記号、空白を除く。
fn normalize(text: &str) -> String {
    let mut out = String::new();
    let mut closers: Vec<char> = Vec::new();
    for c in text.chars() {
        if let Some(&closer) = closers.last() {
            if c == closer {
                closers.pop();
            } else if let Some(nested) = annotation_closer(c) {
                closers.push(nested);
            }
            continue;
        }
        if let Some(closer) = annotation_closer(c) {
            closers.push(closer);
            continue;
        }
        if c.is_whitespace() || is_punctuation(c) {
            continue;
        }
        out.push(c);
    }
    out
}

/// 注記を囲むかっこの、閉じる側。
fn annotation_closer(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        // 全角の丸かっこと角かっこ。
        '\u{FF08}' => Some('\u{FF09}'),
        '\u{FF3B}' => Some('\u{FF3D}'),
        '【' => Some('】'),
        '《' => Some('》'),
        _ => None,
    }
}

fn is_punctuation(c: char) -> bool {
    matches!(
        c,
        '。' | '、'
            | '.'
            | ','
            | '!'
            | '?'
            // 全角のピリオド、コンマ、感嘆符、疑問符。
            | '\u{FF0E}'
            | '\u{FF0C}'
            | '\u{FF01}'
            | '\u{FF1F}'
            | '・'
            | '…'
            | '‥'
            | '♪'
            | '♫'
            | '〜'
            | '~'
            | '―'
            | '—'
            | '*'
            | '「'
            | '」'
            | '『'
            | '』'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech(text: &str) -> Segment {
        Segment {
            text: text.to_string(),
            no_speech_prob: 0.05,
            confidence: 0.95,
        }
    }

    fn silence(text: &str) -> Segment {
        Segment {
            text: text.to_string(),
            no_speech_prob: 0.9,
            confidence: 0.95,
        }
    }

    /// 音声認識モデルが自信なく書き起こした区間(無音や雑音から出た語にあたる)。
    fn unsure(text: &str) -> Segment {
        Segment {
            text: text.to_string(),
            no_speech_prob: 0.0,
            confidence: 0.4,
        }
    }

    #[test]
    fn keeps_ordinary_speech_as_is() {
        let segments = [
            speech("今日は会議があります。"),
            speech("資料を送ってください。"),
        ];
        assert_eq!(
            clean(&segments, None),
            "今日は会議があります。資料を送ってください。"
        );
    }

    #[test]
    fn trims_only_the_ends() {
        let segments = [speech(" Fluo を 使う。 "), speech("次へ進む")];
        assert_eq!(clean(&segments, None), "Fluo を 使う。 次へ進む");
    }

    #[test]
    fn empty_input_gives_empty_text() {
        assert_eq!(clean(&[], None), "");
        assert_eq!(clean(&[speech("  ")], None), "");
    }

    #[test]
    fn drops_text_that_is_only_an_outro() {
        assert_eq!(clean(&[speech("ご視聴ありがとうございました")], None), "");
        assert_eq!(clean(&[speech("ご視聴ありがとうございました。")], None), "");
        assert_eq!(
            clean(
                &[speech(
                    "ご視聴ありがとうございました。チャンネル登録よろしくお願いします!"
                )],
                None
            ),
            ""
        );
    }

    #[test]
    fn drops_an_outro_at_the_end_of_speech() {
        let segments = [
            speech("明日の予定を確認します。"),
            speech("ご視聴ありがとうございました。"),
        ];
        assert_eq!(clean(&segments, None), "明日の予定を確認します。");

        let one = [speech(
            "明日の予定を確認します。最後までご視聴いただきありがとうございました。",
        )];
        assert_eq!(clean(&one, None), "明日の予定を確認します。");
    }

    #[test]
    fn keeps_an_outro_phrase_in_the_middle_of_speech() {
        // 末尾でも、声がない区間でもなければ、利用者が言ったものとして残す。
        let segments = [
            speech("動画の最後に、ご視聴ありがとうございました。"),
            speech("と入れてください。"),
        ];
        assert_eq!(
            clean(&segments, None),
            "動画の最後に、ご視聴ありがとうございました。と入れてください。"
        );
    }

    #[test]
    fn keeps_a_greeting_when_there_is_speech() {
        assert_eq!(
            clean(&[speech("ありがとうございました。")], None),
            "ありがとうございました。"
        );
        assert_eq!(clean(&[speech("こんにちは")], None), "こんにちは");
    }

    #[test]
    fn drops_a_greeting_in_a_no_speech_segment() {
        assert_eq!(clean(&[silence("ありがとうございました。")], None), "");
        let segments = [speech("資料を送ります。"), silence("おやすみなさい。")];
        assert_eq!(clean(&segments, None), "資料を送ります。");
    }

    #[test]
    fn keeps_other_text_in_a_no_speech_segment() {
        // 一覧にない文は、声がないとみた区間でも残す(小さな声の発話を捨てないため)。
        assert_eq!(
            clean(&[silence("資料を送ります。")], None),
            "資料を送ります。"
        );
    }

    #[test]
    fn threshold_is_inclusive() {
        let at = Segment {
            text: "ありがとうございました".to_string(),
            no_speech_prob: NO_SPEECH_THRESHOLD,
            confidence: 0.95,
        };
        let below = Segment {
            text: "ありがとうございました".to_string(),
            no_speech_prob: NO_SPEECH_THRESHOLD - 0.01,
            confidence: 0.95,
        };
        assert_eq!(clean(&[at], None), "");
        assert_eq!(clean(&[below], None), "ありがとうございました");
    }

    #[test]
    fn confidence_threshold_is_exclusive() {
        let at = Segment {
            text: "はい".to_string(),
            no_speech_prob: 0.0,
            confidence: LOW_CONFIDENCE_THRESHOLD,
        };
        let below = Segment {
            text: "はい".to_string(),
            no_speech_prob: 0.0,
            confidence: LOW_CONFIDENCE_THRESHOLD - 0.01,
        };
        assert_eq!(clean(&[at], None), "はい");
        assert_eq!(clean(&[below], None), "");
    }

    #[test]
    fn drops_a_short_word_the_model_is_unsure_of() {
        // 無音や雑音から出る短い語。一覧にない語(「ごめん」)も落とす。
        assert_eq!(clean(&[unsure("はい")], None), "");
        assert_eq!(clean(&[unsure("ごめん")], None), "");
        assert_eq!(clean(&[unsure("ありがとうございました。")], None), "");
        let segments = [speech("資料を送ります。"), unsure("ごめん")];
        assert_eq!(clean(&segments, None), "資料を送ります。");
    }

    #[test]
    fn keeps_a_short_word_the_model_is_sure_of() {
        assert_eq!(clean(&[speech("はい")], None), "はい");
        assert_eq!(clean(&[speech("ごめん")], None), "ごめん");
    }

    #[test]
    fn keeps_a_longer_sentence_the_model_is_unsure_of() {
        // 聞き取りにくい発話を捨てないよう、短い語と一覧の文句のほかは残す。
        assert_eq!(
            clean(&[unsure("資料を送ります。")], None),
            "資料を送ります。"
        );
    }

    #[test]
    fn drops_annotations() {
        assert_eq!(clean(&[speech("(音楽)")], None), "");
        assert_eq!(clean(&[speech("[拍手]")], None), "");
        assert_eq!(clean(&[speech("♪")], None), "");
        assert_eq!(
            clean(&[speech("【音楽】\n資料を送ります。")], None),
            "資料を送ります。"
        );
        assert_eq!(
            clean(&[speech("(字幕:誰か)ご視聴ありがとうございました")], None),
            ""
        );
    }

    #[test]
    fn handles_full_width_marks() {
        // 全角の感嘆符で終わる締めの文句、全角のかっこの注記。
        assert_eq!(
            clean(
                &[speech(
                    "資料を送ります。ご視聴ありがとうございました\u{FF01}"
                )],
                None
            ),
            "資料を送ります。"
        );
        assert_eq!(clean(&[speech("\u{FF08}音楽\u{FF09}")], None), "");
        assert_eq!(
            split_sentences("本当\u{FF1F}はい"),
            vec!["本当\u{FF1F}", "はい"]
        );
    }

    #[test]
    fn keeps_parentheses_inside_a_sentence() {
        assert_eq!(
            clean(&[speech("関数(引数なし)を呼ぶ。")], None),
            "関数(引数なし)を呼ぶ。"
        );
    }

    #[test]
    fn drops_an_echo_of_the_prompt() {
        let prompt = "Fluo、Kubernetes。";
        assert_eq!(clean(&[speech("Fluo、Kubernetes。")], Some(prompt)), "");
        assert_eq!(clean(&[speech("Fluo Kubernetes")], Some(prompt)), "");
        assert_eq!(
            clean(&[speech("Fluo を Kubernetes で動かす。")], Some(prompt)),
            "Fluo を Kubernetes で動かす。"
        );
    }

    #[test]
    fn splitting_keeps_every_character() {
        let text = "一つ目。二つ目!?三つ目\n四つ目";
        let sentences = split_sentences(text);
        assert_eq!(
            sentences,
            vec!["一つ目。", "二つ目!?", "三つ目\n", "四つ目"]
        );
        assert_eq!(sentences.concat(), text);
    }
}
