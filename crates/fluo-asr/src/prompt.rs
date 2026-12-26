//! ユーザー辞書の語を、音声認識への手がかりの文字列にする。
//!
//! 手がかりは、音声認識モデルが発話の前に読む文として渡す。語を「、」でつなぎ「。」で結ぶ
//! (例: `Fluo、Kubernetes。`)。音声認識モデルが読める手がかりの長さには上限があるので、
//! ユーザー辞書の並びの先頭から、上限に収まる分だけを入れる。

/// 手がかりに使うトークン数の上限。whisper が受け付けるのは 224 までで、余裕を残す。
pub const MAX_PROMPT_TOKENS: usize = 200;

/// 1 語の長さの上限(文字)。これを超える語は手がかりに入れない。
const MAX_WORD_CHARS: usize = 40;

/// 手がかりの文字列を作る。入れる語がなければ `None`。
/// `count_tokens` は、文字列が音声認識モデルで何トークンになるかを返す。
pub fn build(hints: &[String], count_tokens: &dyn Fn(&str) -> usize) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    for hint in hints {
        let word = clean(hint);
        if word.is_empty() || word.chars().count() > MAX_WORD_CHARS || words.contains(&word) {
            continue;
        }
        words.push(word);
    }

    let mut prompt = String::new();
    for word in &words {
        let candidate = if prompt.is_empty() {
            format!("{}。", word)
        } else {
            format!("{}、{}。", prompt.trim_end_matches('。'), word)
        };
        if count_tokens(&candidate) > MAX_PROMPT_TOKENS {
            break;
        }
        prompt = candidate;
    }

    if prompt.is_empty() {
        None
    } else {
        Some(prompt)
    }
}

/// 制御文字を除き、前後の空白を落とす。
fn clean(word: &str) -> String {
    word.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    /// 1 文字を 1 トークンと数える代役。
    fn by_chars(text: &str) -> usize {
        text.chars().count()
    }

    #[test]
    fn no_hints_no_prompt() {
        assert_eq!(build(&[], &by_chars), None);
        assert_eq!(build(&strings(&["", "  ", "\n"]), &by_chars), None);
    }

    #[test]
    fn joins_words() {
        assert_eq!(
            build(&strings(&["Fluo", "Kubernetes"]), &by_chars).unwrap(),
            "Fluo、Kubernetes。"
        );
        assert_eq!(build(&strings(&["Fluo"]), &by_chars).unwrap(), "Fluo。");
    }

    #[test]
    fn cleans_and_skips_duplicates() {
        assert_eq!(
            build(&strings(&[" Fluo\n", "Fluo", "東\u{0}京"]), &by_chars).unwrap(),
            "Fluo、東京。"
        );
    }

    #[test]
    fn skips_too_long_words() {
        let long = "あ".repeat(MAX_WORD_CHARS + 1);
        assert_eq!(
            build(&strings(&[&long, "Fluo"]), &by_chars).unwrap(),
            "Fluo。"
        );
    }

    #[test]
    fn keeps_the_first_words_within_the_token_limit() {
        let hints: Vec<String> = (0..200).map(|i| format!("語{:03}", i)).collect();
        let prompt = build(&hints, &by_chars).unwrap();
        assert!(by_chars(&prompt) <= MAX_PROMPT_TOKENS);
        assert!(prompt.starts_with("語000、語001、"));
        assert!(prompt.ends_with('。'));
        assert!(!prompt.contains("語199"));
        // 次の 1 語を足すと上限を超える。
        let kept = prompt.matches('語').count();
        assert!(by_chars(&prompt) + by_chars(&format!("、{}", hints[kept])) > MAX_PROMPT_TOKENS);
    }
}
