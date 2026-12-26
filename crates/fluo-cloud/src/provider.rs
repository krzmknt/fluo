//! 事業者と、事業者ごとに使えるモデルの名前、API の宛先、通信の時間の上限。
//!
//! 名前と API の形は、各事業者の公式の文書で 2026-12-12 に確かめた。

use std::time::Duration;

/// クラウド実行の事業者。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    /// Groq。音声認識。
    Groq,
    /// OpenAI。音声認識。
    OpenAi,
    /// Anthropic。LLM 整形。
    Anthropic,
}

impl Provider {
    /// すべての事業者。`fluo key list` が出す順でもある。
    pub const ALL: [Provider; 3] = [Provider::Groq, Provider::OpenAi, Provider::Anthropic];

    /// 設定ファイルと `fluo key` に書く名前。
    pub fn name(self) -> &'static str {
        match self {
            Provider::Groq => "groq",
            Provider::OpenAi => "openai",
            Provider::Anthropic => "anthropic",
        }
    }

    /// 名前から読む。
    pub fn parse(name: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.name() == name)
    }

    /// この事業者で使える音声認識モデルの名前。音声認識をしない事業者は空。
    ///
    /// OpenAI の `gpt-4o-mini-transcribe` と `gpt-4o-transcribe` は 2027-02-26 に止まると
    /// 事業者が告知している。後継の `gpt-transcribe` も選べるようにしてある。
    pub fn asr_models(self) -> &'static [&'static str] {
        match self {
            Provider::Groq => &["whisper-large-v3-turbo"],
            Provider::OpenAi => &[
                "gpt-4o-mini-transcribe",
                "gpt-4o-transcribe",
                "gpt-transcribe",
            ],
            Provider::Anthropic => &[],
        }
    }

    /// この事業者で使える言語モデルの名前。LLM 整形をしない事業者は空。
    pub fn llm_models(self) -> &'static [&'static str] {
        match self {
            Provider::Anthropic => &["claude-haiku-5-5"],
            Provider::Groq | Provider::OpenAi => &[],
        }
    }
}

/// 名前の一覧(エラーの文に使う)。
pub(crate) fn quoted(names: &[&str]) -> String {
    names
        .iter()
        .map(|name| format!("\"{}\"", name))
        .collect::<Vec<_>>()
        .join(", ")
}

/// API の宛先。テストでは代役のサーバーへ向ける。
#[derive(Debug, Clone)]
pub(crate) struct Endpoints {
    pub groq_transcriptions: String,
    pub openai_transcriptions: String,
    pub anthropic_messages: String,
}

impl Endpoints {
    /// 事業者の公式の宛先。
    pub fn official() -> Endpoints {
        Endpoints {
            groq_transcriptions: "https://api.groq.com/openai/v1/audio/transcriptions".to_string(),
            openai_transcriptions: "https://api.openai.com/v1/audio/transcriptions".to_string(),
            anthropic_messages: "https://api.anthropic.com/v1/messages".to_string(),
        }
    }
}

/// 通信の時間の上限。接続から結果の受け取りまでの全体にかかる。
///
/// 遅延の下限(10 秒の発話で 4 秒以内、60 秒の発話で 10 秒以内)に収まるよう決めてある。
/// 完全クラウドで 10 秒の発話なら 2.0 秒 + 1.8 秒 = 3.8 秒、60 秒の発話なら 7.0 秒 + 1.8 秒 =
/// 8.8 秒が上限になる。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// 音声認識: 発話の長さによらない分。
    pub asr_base: Duration,
    /// 音声認識: 発話 1 秒あたりに足す分(秒)。
    pub asr_per_second: f64,
    /// LLM 整形: 固定の上限。
    pub llm: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            asr_base: Duration::from_millis(1000),
            asr_per_second: 0.1,
            llm: Duration::from_millis(1800),
        }
    }
}

impl Limits {
    /// 発話の長さに応じた、音声認識の時間の上限。
    pub fn asr(&self, utterance: Duration) -> Duration {
        self.asr_base + utterance.mul_f64(self.asr_per_second)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for provider in Provider::ALL {
            assert_eq!(Provider::parse(provider.name()), Some(provider));
        }
        assert_eq!(Provider::parse("deepgram"), None);
        assert_eq!(Provider::parse("Groq"), None);
    }

    #[test]
    fn limits_fit_the_latency_floor() {
        let limits = Limits::default();
        let total = |seconds| limits.asr(Duration::from_secs(seconds)) + limits.llm;
        assert_eq!(
            limits.asr(Duration::from_secs(10)),
            Duration::from_millis(2000)
        );
        assert!(total(10) < Duration::from_secs(4));
        assert!(total(60) < Duration::from_secs(10));
    }
}
