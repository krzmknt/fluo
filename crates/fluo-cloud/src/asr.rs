//! 音声認識のクラウド実行(Groq、OpenAI)。
//!
//! どちらの事業者も同じ形の API(`POST …/audio/transcriptions`、multipart/form-data)を持つ。
//! 発話は 16 kHz・モノラル・16 ビットの WAV にして送り、言語は日本語(`ja`)を指定し、
//! ユーザー辞書の語を `prompt` に入れて手がかりにする。

use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use fluo_core::{
    log, Component, Config, ErrorKind, LayerError, Place, RawText, Readiness, Transcriber,
    Utterance,
};

use crate::http;
use crate::keys::KeyStore;
use crate::provider::{quoted, Endpoints, Limits, Provider};
use crate::usage::UsageLog;

/// ログに書く出どころの名前。
const LOG: &str = "cloud";

/// 手がかりの長さの上限の目安(トークン)。Groq は `prompt` を 224 トークンまでとする。
/// 事業者の数え方は手元で再現できないので、ASCII の文字を 1、それ以外の文字を 2 と数え、
/// 余裕を残す。
pub(crate) const MAX_PROMPT_TOKENS: usize = 200;

/// 1 語の長さの上限(文字)。これを超える語は手がかりに入れない。
const MAX_WORD_CHARS: usize = 40;

/// 設定から決まる、使う事業者と音声認識モデル。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Selection {
    /// 設定をまだ受け取っていない、または実行場所がローカル実行である。
    Unused,
    /// 設定に誤りがある。
    Invalid(String),
    /// 使う。
    Use { provider: Provider, model: String },
}

pub(crate) struct CloudTranscriber {
    keys: Arc<dyn KeyStore>,
    endpoints: Endpoints,
    limits: Limits,
    usage: UsageLog,
    agent: ureq::Agent,
    selection: Selection,
}

impl CloudTranscriber {
    pub fn new(
        keys: Arc<dyn KeyStore>,
        endpoints: Endpoints,
        limits: Limits,
        usage: UsageLog,
    ) -> CloudTranscriber {
        CloudTranscriber {
            keys,
            endpoints,
            limits,
            usage,
            agent: http::agent(),
            selection: Selection::Unused,
        }
    }
}

fn error(kind: ErrorKind, message: impl Into<String>) -> LayerError {
    LayerError::new(Component::Asr, kind, message)
}

fn select(config: &Config) -> Selection {
    if config.asr.place != Place::Cloud {
        return Selection::Unused;
    }
    let asr_providers: Vec<&str> = Provider::ALL
        .iter()
        .filter(|p| !p.asr_models().is_empty())
        .map(|p| p.name())
        .collect();
    let provider = match Provider::parse(&config.asr.cloud_provider) {
        Some(provider) if !provider.asr_models().is_empty() => provider,
        _ => {
            return Selection::Invalid(format!(
            "Available names for the speech recognition cloud provider (asr.cloud_provider): {}",
            quoted(&asr_providers)
        ))
        }
    };
    if !provider
        .asr_models()
        .contains(&config.asr.cloud_model.as_str())
    {
        return Selection::Invalid(format!(
            "Available speech recognition models (asr.cloud_model) for {}: {}",
            provider.name(),
            quoted(provider.asr_models())
        ));
    }
    Selection::Use {
        provider,
        model: config.asr.cloud_model.clone(),
    }
}

impl Transcriber for CloudTranscriber {
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        self.selection = select(config);
        match &self.selection {
            Selection::Invalid(message) => Err(error(ErrorKind::InvalidConfig, message.clone())),
            _ => Ok(()),
        }
    }

    /// API キーが設定されていない(または設定がクラウド実行を使える形でない)ときは、使えない。
    /// 通信はしない。キーチェーンを読めなかったときは、使えるものとして扱い、発話のときに
    /// エラーを返す。
    fn readiness(&self) -> Readiness {
        match &self.selection {
            Selection::Use { provider, .. } => match self.keys.get(*provider) {
                Ok(None) => Readiness::Unavailable,
                Ok(Some(_)) | Err(_) => Readiness::Ready,
            },
            Selection::Unused | Selection::Invalid(_) => Readiness::Unavailable,
        }
    }

    fn transcribe(
        &mut self,
        utterance: &Utterance,
        hints: &[String],
    ) -> Result<RawText, LayerError> {
        let (provider, model) = match &self.selection {
            Selection::Unused => {
                return Err(error(
                    ErrorKind::NotReady,
                    "Speech recognition is not set to run in the cloud",
                ))
            }
            Selection::Invalid(message) => {
                return Err(error(ErrorKind::InvalidConfig, message.clone()))
            }
            Selection::Use { provider, model } => (*provider, model.as_str()),
        };
        // API キーは発話のたびに読む(常駐アプリの動作中の設定と削除がすぐ効く)。
        // 設定されていなければ、ここで戻り、通信しない。
        let key = match self.keys.get(provider) {
            Ok(Some(key)) => key,
            Ok(None) => {
                return Err(error(
                    ErrorKind::NotReady,
                    format!("No API key is set for {}", provider.name()),
                ))
            }
            Err(store_error) => return Err(error(ErrorKind::Internal, store_error.0)),
        };
        if utterance.samples().is_empty() {
            return Ok(RawText::new(""));
        }

        let url = match provider {
            Provider::Groq => &self.endpoints.groq_transcriptions,
            Provider::OpenAi => &self.endpoints.openai_transcriptions,
            Provider::Anthropic => unreachable!("select は音声認識をしない事業者を通さない"),
        };
        let length = utterance.duration();
        let limit = self.limits.asr(length);
        let boundary = boundary();
        let body = multipart_body(
            &boundary,
            model,
            build_prompt(hints).as_deref(),
            &encode_wav(utterance),
        );
        let request = self
            .agent
            .post(url)
            .set("Authorization", &format!("Bearer {}", key.expose()))
            .set(
                "Content-Type",
                &format!("multipart/form-data; boundary={}", boundary),
            );

        let started = Instant::now();
        let result = http::send(provider, request, &body, limit, &key);
        let elapsed = started.elapsed();
        // 届かなかったとき以外は、送ったものとして数える(時間切れでも事業者は受け取っている
        // ことがある)。
        let sent = !matches!(&result, Err(failure) if failure.kind == ErrorKind::Network);
        if sent {
            if let Err(io_error) = self.usage.add(length) {
                log::warn(
                    LOG,
                    &format!("asr usage not recorded io_kind={:?}", io_error.kind()),
                );
            }
        }
        let outcome = result
            .map_err(|failure| error(failure.kind, failure.message))
            .and_then(|text| parse_text(provider, &text));
        log::info(
            LOG,
            &format!(
                "asr provider={} model={} audio_ms={} elapsed_ms={} result={}",
                provider.name(),
                model,
                length.as_millis(),
                elapsed.as_millis(),
                match &outcome {
                    Ok(_) => "ok",
                    Err(layer_error) => layer_error.kind.as_str(),
                }
            ),
        );
        outcome
    }
}

/// 事業者の返した JSON(`{"text": "…"}`)から生テキストを取り出す。
fn parse_text(provider: Provider, body: &str) -> Result<RawText, LayerError> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| Some(value.get("text")?.as_str()?.trim().to_string()))
        .map(RawText::new)
        .ok_or_else(|| {
            error(
                ErrorKind::Internal,
                format!("Could not read the response from {}", provider.name()),
            )
        })
}

/// ユーザー辞書の語を、手がかりの文字列にする。語を「、」でつなぎ「。」で結ぶ
/// (例: `Fluo、Kubernetes。`)。並びの先頭から、上限に収まる分だけを入れる。
pub(crate) fn build_prompt(hints: &[String]) -> Option<String> {
    let mut words: Vec<String> = Vec::new();
    let mut tokens = estimate_tokens("。");
    for hint in hints {
        let word: String = hint.chars().filter(|c| !c.is_control()).collect();
        let word = word.trim();
        if word.is_empty()
            || word.chars().count() > MAX_WORD_CHARS
            || words.iter().any(|w| w == word)
        {
            continue;
        }
        let cost = estimate_tokens(word) + estimate_tokens("、");
        if tokens + cost > MAX_PROMPT_TOKENS {
            break;
        }
        tokens += cost;
        words.push(word.to_string());
    }
    if words.is_empty() {
        None
    } else {
        Some(format!("{}。", words.join("、")))
    }
}

fn estimate_tokens(text: &str) -> usize {
    text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

/// 発話を、16 kHz・モノラル・16 ビットの WAV にする。
pub(crate) fn encode_wav(utterance: &Utterance) -> Vec<u8> {
    let samples = utterance.samples();
    let data_len = (samples.len() * 2) as u32;
    let rate = Utterance::SAMPLE_RATE;
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt の長さ
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // モノラル
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes()); // 1 秒あたりのバイト数
    wav.extend_from_slice(&2u16.to_le_bytes()); // 1 標本のバイト数
    wav.extend_from_slice(&16u16.to_le_bytes()); // 1 標本のビット数
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        wav.extend_from_slice(&value.to_le_bytes());
    }
    wav
}

/// multipart の区切りの文字列。WAV の中身と重ならないよう、長く、毎回替える。
fn boundary() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("----fluo-boundary-{:032x}", nanos)
}

/// multipart/form-data の本文を作る。
pub(crate) fn multipart_body(
    boundary: &str,
    model: &str,
    prompt: Option<&str>,
    wav: &[u8],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 1024);
    let mut field = |name: &str, value: &str| {
        body.extend_from_slice(
            format!(
                "--{}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                boundary, name, value
            )
            .as_bytes(),
        );
    };
    field("model", model);
    field("language", "ja");
    field("response_format", "json");
    if let Some(prompt) = prompt {
        field("prompt", prompt);
    }
    body.extend_from_slice(
        format!(
            "--{}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\n\
             Content-Type: audio/wav\r\n\r\n",
            boundary
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(format!("\r\n--{}--\r\n", boundary).as_bytes());
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn prompt_joins_cleans_and_skips() {
        assert_eq!(build_prompt(&[]), None);
        assert_eq!(build_prompt(&strings(&["", " \n"])), None);
        assert_eq!(
            build_prompt(&strings(&[" Fluo\n", "Fluo", "東\u{0}京"])).unwrap(),
            "Fluo、東京。"
        );
        let long = "あ".repeat(MAX_WORD_CHARS + 1);
        assert_eq!(build_prompt(&strings(&[&long, "Mica"])).unwrap(), "Mica。");
    }

    #[test]
    fn prompt_keeps_the_first_words_within_the_limit() {
        let hints: Vec<String> = (0..200).map(|i| format!("語{:03}", i)).collect();
        let prompt = build_prompt(&hints).unwrap();
        assert!(estimate_tokens(&prompt) <= MAX_PROMPT_TOKENS);
        assert!(prompt.starts_with("語000、語001、"));
        assert!(!prompt.contains("語199"));
    }

    #[test]
    fn wav_header_and_samples() {
        let wav = encode_wav(&Utterance::new(vec![0.0, 1.0, -1.0, 2.0]));
        assert_eq!(wav.len(), 44 + 8);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(wav[4..8].try_into().unwrap()), 36 + 8);
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 8);
        let sample = |i: usize| i16::from_le_bytes(wav[44 + i * 2..46 + i * 2].try_into().unwrap());
        assert_eq!(
            [sample(0), sample(1), sample(2), sample(3)],
            [0, i16::MAX, -i16::MAX, i16::MAX]
        );
    }

    #[test]
    fn multipart_has_the_fields() {
        let body = multipart_body("B", "whisper-large-v3-turbo", Some("Fluo。"), b"WAVDATA");
        let text = String::from_utf8(body).unwrap();
        assert!(text.contains("name=\"model\"\r\n\r\nwhisper-large-v3-turbo\r\n"));
        assert!(text.contains("name=\"language\"\r\n\r\nja\r\n"));
        assert!(text.contains("name=\"response_format\"\r\n\r\njson\r\n"));
        assert!(text.contains("name=\"prompt\"\r\n\r\nFluo。\r\n"));
        assert!(text.contains(
            "filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\nWAVDATA\r\n--B--\r\n"
        ));
        let without = String::from_utf8(multipart_body("B", "m", None, b"")).unwrap();
        assert!(!without.contains("name=\"prompt\""));
    }
}
