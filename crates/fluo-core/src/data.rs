//! 層のあいだで受け渡すデータ。
//!
//! 発話、生テキスト、整形済みテキストは `Debug` で中身を出さない(長さだけを出す)。
//! `Display` も持たない。ログやエラーの文へ中身が紛れ込むのを型で防ぐためである。

use std::fmt;
use std::time::Duration;

/// 発話。16 kHz、モノラル、-1.0 から 1.0 の標本の並び。
#[derive(Clone, PartialEq)]
pub struct Utterance {
    samples: Vec<f32>,
}

impl Utterance {
    /// 標本化周波数(Hz)。音声認識が受け取る形式。
    pub const SAMPLE_RATE: u32 = 16_000;

    pub fn new(samples: Vec<f32>) -> Self {
        Utterance { samples }
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    pub fn into_samples(self) -> Vec<f32> {
        self.samples
    }

    /// 発話の長さ。
    pub fn duration(&self) -> Duration {
        Duration::from_secs_f64(self.samples.len() as f64 / f64::from(Self::SAMPLE_RATE))
    }
}

impl fmt::Debug for Utterance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Utterance({} samples)", self.samples.len())
    }
}

/// 録音の結果。
#[derive(Debug, Clone, PartialEq)]
pub enum Recording {
    /// 発話が取れた。
    Speech(Utterance),
    /// 発話なし(全体が無音、または短すぎる)。音声認識へ渡さず、エラーにもしない。
    NoSpeech,
}

/// 生テキスト。
#[derive(Clone, PartialEq, Eq)]
pub struct RawText(String);

impl RawText {
    pub fn new(text: impl Into<String>) -> Self {
        RawText(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }

    /// 空、または空白だけか。
    pub fn is_blank(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for RawText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RawText({} chars)", self.0.chars().count())
    }
}

/// 整形済みテキスト。規則整形の結果と LLM 整形の結果の両方に使う。
#[derive(Clone, PartialEq, Eq)]
pub struct FormattedText(String);

impl FormattedText {
    pub fn new(text: impl Into<String>) -> Self {
        FormattedText(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_string(self) -> String {
        self.0
    }

    /// 空、または空白だけか。
    pub fn is_blank(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for FormattedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FormattedText({} chars)", self.0.chars().count())
    }
}

/// ユーザー辞書の 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictionaryEntry {
    /// 登録された表記。
    pub word: String,
    /// 読みや誤った表記。規則整形がこれらを `word` へ置き換える。空でもよい。
    pub readings: Vec<String>,
}

/// ユーザー辞書。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserDictionary {
    pub entries: Vec<DictionaryEntry>,
}

impl UserDictionary {
    /// 登録された表記の一覧。音声認識への手がかりに使う。
    pub fn words(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.word.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_does_not_show_contents() {
        let raw = RawText::new("ひみつの発話");
        let formatted = FormattedText::new("ひみつの発話");
        let utterance = Utterance::new(vec![0.25; 4]);
        assert_eq!(format!("{:?}", raw), "RawText(6 chars)");
        assert_eq!(format!("{:?}", formatted), "FormattedText(6 chars)");
        assert_eq!(format!("{:?}", utterance), "Utterance(4 samples)");
        assert_eq!(
            format!("{:?}", Recording::Speech(utterance)),
            "Speech(Utterance(4 samples))"
        );
    }

    #[test]
    fn duration_follows_sample_rate() {
        let utterance = Utterance::new(vec![0.0; 24_000]);
        assert_eq!(utterance.duration(), Duration::from_millis(1500));
    }

    #[test]
    fn blank_texts() {
        assert!(RawText::new("  \n").is_blank());
        assert!(!RawText::new("あ").is_blank());
        assert!(FormattedText::new("").is_blank());
    }

    #[test]
    fn dictionary_words() {
        let dictionary = UserDictionary {
            entries: vec![DictionaryEntry {
                word: "Fluo".to_string(),
                readings: vec!["フルオ".to_string()],
            }],
        };
        assert_eq!(dictionary.words(), vec!["Fluo".to_string()]);
    }
}
