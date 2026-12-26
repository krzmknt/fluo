//! 精度の計算: 文字誤り率、フィラー残存率、意味改変の候補。
//!
//! # 文字誤り率の数え方
//!
//! 1. 生テキストと、音声認識の正解の文字列を、それぞれ [`normalize`] でならす。
//!    - 空白(全角の空白、改行を含む)を除く。
//!    - 句読点とかっこ([`PUNCTUATION`])を除く。
//!    - 全角の英数字と記号を半角にそろえる。
//!    - それ以外(英字の大文字と小文字、ひらがなとカタカナ、漢数字と数字、長音の記号)は
//!      そろえない。表記の違いは誤りに数える。
//! 2. ならした 2 つの文字の並びの編集距離(置換、脱落、挿入を各 1 と数えた最小の回数)を出す。
//! 3. 発話 1 つの文字誤り率は、編集距離 ÷ 正解の文字数(ならした後)。
//! 4. 評価セット全体の文字誤り率は、編集距離の合計 ÷ 正解の文字数の合計
//!    (発話ごとの率の平均ではない。長い発話ほど重くなる)。
//!
//! # フィラー残存率の数え方
//!
//! 1. 台本のフィラーの一覧の語ごとに、整形済みテキスト(計測したもの)に出る回数と、
//!    整形済みテキストの正解に出る回数を数える。数える前に両方を [`normalize`] でならし、
//!    長い語から先に、重ならないように数える(「えーと」を「えー」としては数えない)。
//! 2. 残った数は、計測したものの回数から正解の回数を引いた数
//!    (0 より小さければ 0、台本でのその語の回数より大きければその回数)。
//!    正解にも出る語(「あの件」の「あの」)を、残ったフィラーに数えないためである。
//! 3. フィラー残存率は、残った数の合計 ÷ 台本のフィラーの数の合計。
//!
//! 音声認識がフィラーを別の表記で書き起こしたもの(「えー」を「ええ」)は数えそこねる。
//!
//! # 意味改変の候補
//!
//! 意味改変は機械だけでは決められない。整形済みテキストと、その正解とを [`normalize`] で
//! ならして編集距離を出し、正解の文字数で割った値(整形の差)が大きい発話と、出てくる数
//! (数字と漢数字)の集まりが正解と違う発話を、候補として並べる。件数は人が確定する。

use std::collections::HashMap;

/// 文字誤り率を数える前に除く句読点とかっこ。
pub const PUNCTUATION: &[char] = &[
    '、', '。', ',', '.', '・', '!', '?', '「', '」', '『', '』', '(', ')', '…', '‥', ':', ';',
    '"', '\'',
];

/// 意味改変の候補にする、整形の差のしきい値の既定。
pub const DEFAULT_CANDIDATE_THRESHOLD: f64 = 0.10;

/// 比べる前に文字列をならす。空白と句読点を除き、全角の英数字と記号を半角にそろえる。
pub fn normalize(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len() / 2);
    for c in text.chars() {
        let c = match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        };
        if c.is_whitespace() || PUNCTUATION.contains(&c) {
            continue;
        }
        out.push(c);
    }
    out
}

/// 編集距離(置換、脱落、挿入を各 1 と数えた最小の回数)。
pub fn edit_distance(reference: &[char], hypothesis: &[char]) -> usize {
    let mut previous: Vec<usize> = (0..=hypothesis.len()).collect();
    let mut current = vec![0; hypothesis.len() + 1];
    for (i, r) in reference.iter().enumerate() {
        current[0] = i + 1;
        for (j, h) in hypothesis.iter().enumerate() {
            let substitute = previous[j] + usize::from(r != h);
            current[j + 1] = substitute.min(previous[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[hypothesis.len()]
}

/// 2 つの文字列の差。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Errors {
    /// 編集距離。
    pub edits: usize,
    /// 正解の文字数(ならした後)。
    pub reference_chars: usize,
}

impl Errors {
    /// 率。正解が空のときは、差がなければ 0、あれば 1。
    pub fn rate(&self) -> f64 {
        rate(self.edits, self.reference_chars)
    }
}

/// `edits ÷ total`。`total` が 0 のときは、`edits` が 0 なら 0、そうでなければ 1。
pub fn rate(edits: usize, total: usize) -> f64 {
    if total == 0 {
        return if edits == 0 { 0.0 } else { 1.0 };
    }
    edits as f64 / total as f64
}

/// 正解と、計測した文字列の差を数える。文字誤り率にも、整形の差にも使う。
pub fn errors(reference: &str, hypothesis: &str) -> Errors {
    let reference = normalize(reference);
    let hypothesis = normalize(hypothesis);
    Errors {
        edits: edit_distance(&reference, &hypothesis),
        reference_chars: reference.len(),
    }
}

/// 残ったフィラーの数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillerCount {
    /// 台本のフィラーの数。
    pub total: usize,
    /// 整形済みテキストに残った数。
    pub left: usize,
}

/// 整形済みテキストに残ったフィラーを数える。
pub fn fillers_left(fillers: &[String], formatted_reference: &str, formatted: &str) -> FillerCount {
    let mut expected: HashMap<Vec<char>, usize> = HashMap::new();
    for filler in fillers {
        *expected.entry(normalize(filler)).or_insert(0) += 1;
    }
    let mut words: Vec<&Vec<char>> = expected.keys().filter(|word| !word.is_empty()).collect();
    words.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    let in_hypothesis = count_words(&normalize(formatted), &words);
    let in_reference = count_words(&normalize(formatted_reference), &words);
    let mut left = 0;
    for (index, word) in words.iter().enumerate() {
        let extra = in_hypothesis[index].saturating_sub(in_reference[index]);
        left += extra.min(expected[*word]);
    }
    FillerCount {
        total: fillers.len(),
        left,
    }
}

/// `words`(長い順)が `text` に出る回数を、重ならないように数える。
fn count_words(text: &[char], words: &[&Vec<char>]) -> Vec<usize> {
    let mut counts = vec![0; words.len()];
    let mut position = 0;
    'scan: while position < text.len() {
        for (index, word) in words.iter().enumerate() {
            if text[position..].starts_with(word) {
                counts[index] += 1;
                position += word.len();
                continue 'scan;
            }
        }
        position += 1;
    }
    counts
}

/// 出てくる数(数字と漢数字)の集まりが、正解と違うか。
pub fn numbers_differ(formatted_reference: &str, formatted: &str) -> bool {
    let mut reference = fluo_llm::check::numbers(formatted_reference);
    let mut hypothesis = fluo_llm::check::numbers(formatted);
    reference.sort_unstable();
    hypothesis.sort_unstable();
    reference != hypothesis
}

/// 中央値。空なら `None`。偶数個のときは、まんなかの 2 つの平均。
pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let middle = sorted.len() / 2;
    Some(if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    })
}

/// 最大。空なら `None`。
pub fn maximum(values: &[f64]) -> Option<f64> {
    values.iter().copied().reduce(f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fillers(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    // ---- 文字誤り率。答えは手で出したもの。 ----

    #[test]
    fn identical_texts_have_no_errors() {
        let errors = errors("今日は良い天気です。", "今日は良い天気です。");
        assert_eq!(errors.edits, 0);
        assert_eq!(errors.reference_chars, 9);
        assert_eq!(errors.rate(), 0.0);
    }

    #[test]
    fn one_substitution_in_nine_characters() {
        // 正解「今日は良い天気です」(9 文字)に対して「良」が「い」に替わった。
        let errors = errors("今日は、良い天気です。", "今日はいい天気です");
        assert_eq!(errors.edits, 1);
        assert_eq!(errors.reference_chars, 9);
        assert!((errors.rate() - 1.0 / 9.0).abs() < 1e-12);
    }

    #[test]
    fn one_deletion_and_one_insertion_in_five_characters() {
        // 「い」が落ち、「か」が足された。2 ÷ 5 = 0.4。
        let errors = errors("あいうえお", "あうえおか");
        assert_eq!(errors.edits, 2);
        assert!((errors.rate() - 0.4).abs() < 1e-12);
    }

    #[test]
    fn punctuation_spaces_and_width_are_ignored() {
        // 句読点、空白、全角と半角の違いは数えない。
        let errors = errors(
            "ＡＰＩ　の応答は、１２３件です。",
            "API の応答は 123 件です",
        );
        assert_eq!(errors.edits, 0);
        assert_eq!(errors.reference_chars, 13);
    }

    #[test]
    fn notation_differences_are_counted() {
        // 大文字と小文字、漢数字と数字、カタカナと英字の違いは誤りに数える。
        assert_eq!(errors("GitHub", "github").edits, 2);
        assert_eq!(errors("3時", "三時").edits, 1);
        // 「GitHub」(6 文字)と「ギットハブ」(5 文字)は 1 文字も合わない。置換 5 と脱落 1。
        assert_eq!(errors("GitHub", "ギットハブ").edits, 6);
    }

    #[test]
    fn empty_hypothesis_is_all_deletions() {
        let errors = errors("あいう", "");
        assert_eq!(errors.edits, 3);
        assert_eq!(errors.rate(), 1.0);
    }

    #[test]
    fn empty_reference() {
        assert_eq!(errors("", "").rate(), 0.0);
        assert_eq!(errors("。", "あ").rate(), 1.0);
    }

    #[test]
    fn overall_rate_is_the_sum_of_edits_over_the_sum_of_characters() {
        // 発話 1: 1 ÷ 9。発話 2: 2 ÷ 5。全体は 3 ÷ 14(率の平均 0.2556 ではない)。
        let first = errors("今日は良い天気です", "今日はいい天気です");
        let second = errors("あいうえお", "あうえおか");
        let overall = rate(
            first.edits + second.edits,
            first.reference_chars + second.reference_chars,
        );
        assert!((overall - 3.0 / 14.0).abs() < 1e-12);
    }

    // ---- フィラー残存率。答えは手で出したもの。 ----

    #[test]
    fn no_filler_is_left() {
        let count = fillers_left(
            &fillers(&["えー", "あのー"]),
            "明日は晴れです。",
            "明日は晴れです。",
        );
        assert_eq!(count, FillerCount { total: 2, left: 0 });
    }

    #[test]
    fn one_of_two_fillers_is_left() {
        let count = fillers_left(
            &fillers(&["えー", "あのー"]),
            "明日は晴れです。",
            "えー、明日は晴れです。",
        );
        assert_eq!(count, FillerCount { total: 2, left: 1 });
    }

    #[test]
    fn a_word_that_is_also_in_the_reference_is_not_counted() {
        // 「あの件」の「あの」は文の一部。フィラーの「あの」は除かれている。
        let list = fillers(&["えー", "あの"]);
        let reference = "あの件は明日です。";
        assert_eq!(fillers_left(&list, reference, "あの件は明日です。").left, 0);
        // フィラーの「あの」も残っている(2 回出て、正解は 1 回)。
        assert_eq!(
            fillers_left(&list, reference, "あの、あの件は明日です。").left,
            1
        );
        // 「えー」だけが残っている。
        assert_eq!(
            fillers_left(&list, reference, "えー、あの件は明日です。").left,
            1
        );
    }

    #[test]
    fn the_same_filler_twice() {
        let list = fillers(&["えー", "えー"]);
        assert_eq!(
            fillers_left(
                &list,
                "始めます。終わります。",
                "えー始めます。えー、終わります。"
            )
            .left,
            2
        );
        assert_eq!(
            fillers_left(
                &list,
                "始めます。終わります。",
                "始めます。えー、終わります。"
            )
            .left,
            1
        );
        // 台本の数より多くは数えない。
        assert_eq!(
            fillers_left(&list, "始めます。", "えーえーえー始めます。").left,
            2
        );
    }

    #[test]
    fn longer_fillers_are_matched_first() {
        // 「えーと」が残っている。「えー」が残っているとは数えない。
        let list = fillers(&["えー", "えーと"]);
        let count = fillers_left(&list, "それでは始めます。", "えーと、それでは始めます。");
        assert_eq!(count, FillerCount { total: 2, left: 1 });
    }

    #[test]
    fn residual_rate_over_several_utterances() {
        // 発話 1 は 2 つのうち 1 つ、発話 2 は 3 つのうち 0。全体は 1 ÷ 5 = 0.2。
        let first = fillers_left(
            &fillers(&["えー", "まあ"]),
            "行きます。",
            "まあ、行きます。",
        );
        let second = fillers_left(
            &fillers(&["えっと", "あのー", "えー"]),
            "帰ります。",
            "帰ります。",
        );
        let overall = rate(first.left + second.left, first.total + second.total);
        assert!((overall - 0.2).abs() < 1e-12);
    }

    #[test]
    fn an_utterance_without_fillers_counts_nothing() {
        assert_eq!(
            fillers_left(&[], "行きます。", "えー、行きます。"),
            FillerCount { total: 0, left: 0 }
        );
    }

    // ---- 意味改変の候補。 ----

    #[test]
    fn changed_numbers_are_noticed() {
        assert!(!numbers_differ("会議は4時からです。", "会議は四時からです"));
        assert!(numbers_differ("会議は4時からです。", "会議は3時からです。"));
        assert!(numbers_differ(
            "会議は4時からです。",
            "会議は3時、いや、4時からです。"
        ));
    }

    #[test]
    fn median_and_maximum() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), Some(2.5));
        assert_eq!(maximum(&[4.0, 1.0, 9.0, 3.0]), Some(9.0));
        assert_eq!(maximum(&[]), None);
    }
}
