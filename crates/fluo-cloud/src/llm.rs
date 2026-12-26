//! LLM 整形のクラウド実行(Anthropic)。
//!
//! 整形プロンプト、言語モデルとの入出力の形、意味改変の検査は、LLM 整形のパッケージ
//! (`fluo-llm`)が公開するものを、ローカル実行と共通に使う。ここで行うのは、それを
//! Anthropic の Messages API(`POST /v1/messages`)の形に並べて送ることだけである。
//!
//! - 考えの過程(thinking)は切る。Claude Haiku 5.5 は指定がないと考えてから答えるので、
//!   遅延が延びる。
//! - `temperature` は送らない(API の版 2026-10-21 で廃止され、送ると断られる)。
//! - 最後を言語モデルの発言にする書き出しの指定(prefill)は使わない(断られる)。

use std::sync::Arc;
use std::time::Instant;

use fluo_core::{
    log, Component, Config, ErrorKind, FormattedText, LayerError, LlmFormatter, Place,
    UserDictionary,
};
use serde_json::{json, Value};

use crate::http;
use crate::keys::KeyStore;
use crate::provider::{quoted, Endpoints, Limits, Provider};

/// ログに書く出どころの名前。
const LOG: &str = "cloud";

/// Anthropic の API の版。
pub(crate) const ANTHROPIC_VERSION: &str = "2026-10-21";

/// 設定から決まる、使う事業者と言語モデル。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Selection {
    /// 設定をまだ受け取っていない、または実行場所がローカル実行である。
    Unused,
    /// 設定に誤りがある。
    Invalid(String),
    /// 使う。
    Use { provider: Provider, model: String },
}

pub(crate) struct CloudFormatter {
    keys: Arc<dyn KeyStore>,
    endpoints: Endpoints,
    limits: Limits,
    agent: ureq::Agent,
    selection: Selection,
}

impl CloudFormatter {
    pub fn new(keys: Arc<dyn KeyStore>, endpoints: Endpoints, limits: Limits) -> CloudFormatter {
        CloudFormatter {
            keys,
            endpoints,
            limits,
            agent: http::agent(),
            selection: Selection::Unused,
        }
    }
}

fn error(kind: ErrorKind, message: impl Into<String>) -> LayerError {
    LayerError::new(Component::Llm, kind, message)
}

fn select(config: &Config) -> Selection {
    if config.llm.place != Place::Cloud {
        return Selection::Unused;
    }
    let llm_providers: Vec<&str> = Provider::ALL
        .iter()
        .filter(|p| !p.llm_models().is_empty())
        .map(|p| p.name())
        .collect();
    let provider = match Provider::parse(&config.llm.cloud_provider) {
        Some(provider) if !provider.llm_models().is_empty() => provider,
        _ => {
            return Selection::Invalid(format!(
                "Available names for the LLM formatting cloud provider (llm.cloud_provider): {}",
                quoted(&llm_providers)
            ))
        }
    };
    if !provider
        .llm_models()
        .contains(&config.llm.cloud_model.as_str())
    {
        return Selection::Invalid(format!(
            "Available language models (llm.cloud_model) for {}: {}",
            provider.name(),
            quoted(provider.llm_models())
        ));
    }
    Selection::Use {
        provider,
        model: config.llm.cloud_model.clone(),
    }
}

impl LlmFormatter for CloudFormatter {
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        self.selection = select(config);
        match &self.selection {
            Selection::Invalid(message) => Err(error(ErrorKind::InvalidConfig, message.clone())),
            _ => Ok(()),
        }
    }

    fn format(
        &mut self,
        text: &FormattedText,
        dictionary: &UserDictionary,
    ) -> Result<FormattedText, LayerError> {
        let (provider, model) = match &self.selection {
            Selection::Unused => {
                return Err(error(
                    ErrorKind::NotReady,
                    "LLM formatting is not set to run in the cloud",
                ))
            }
            Selection::Invalid(message) => {
                return Err(error(ErrorKind::InvalidConfig, message.clone()))
            }
            Selection::Use { provider, model } => (*provider, model.as_str()),
        };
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
        if text.is_blank() {
            return Ok(text.clone());
        }

        let chars = text.as_str().chars().count();
        let body = request_body(model, text.as_str(), dictionary).to_string();
        let request = self
            .agent
            .post(&self.endpoints.anthropic_messages)
            .set("x-api-key", key.expose())
            .set("anthropic-version", ANTHROPIC_VERSION)
            .set("content-type", "application/json");

        let started = Instant::now();
        let result = http::send(provider, request, body.as_bytes(), self.limits.llm, &key);
        let elapsed = started.elapsed();
        let outcome = result
            .map_err(|failure| error(failure.kind, failure.message))
            .and_then(|response| parse_output(provider, &response))
            .and_then(
                |output| match fluo_llm::check(text.as_str(), &output, dictionary) {
                    Ok(()) => Ok(FormattedText::new(output)),
                    Err(reason) => Err(error(
                        ErrorKind::Rejected,
                        format!(
                            "Discarded the result: it failed the meaning check ({})",
                            reason.as_str()
                        ),
                    )),
                },
            );
        log::info(
            LOG,
            &format!(
                "llm provider={} model={} chars={} elapsed_ms={} result={}",
                provider.name(),
                model,
                chars,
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

/// Messages API へ送る本文を作る。
pub(crate) fn request_body(model: &str, text: &str, dictionary: &UserDictionary) -> Value {
    let request = fluo_llm::build_request(text, dictionary);
    let mut messages = Vec::with_capacity(request.examples.len() * 2 + 1);
    for (input, output) in &request.examples {
        messages.push(json!({ "role": "user", "content": input }));
        messages.push(json!({ "role": "assistant", "content": output }));
    }
    messages.push(json!({ "role": "user", "content": request.user }));
    json!({
        "model": model,
        "max_tokens": max_tokens(text),
        "system": request.system,
        "messages": messages,
        "thinking": { "type": "disabled" },
    })
}

/// 出力の長さの上限(トークン)。整形は文字を増やさないので、入力の文字数から決める
/// (日本語は 1 文字が 1〜2 トークン)。
fn max_tokens(text: &str) -> u64 {
    (text.chars().count() as u64 * 2 + 64).clamp(128, 16_384)
}

/// Messages API の返した JSON から、言語モデルの出力を取り出す。
fn parse_output(provider: Provider, body: &str) -> Result<String, LayerError> {
    let unreadable = || {
        error(
            ErrorKind::Internal,
            format!("Could not read the response from {}", provider.name()),
        )
    };
    let value: Value = serde_json::from_str(body).map_err(|_| unreadable())?;
    let blocks = value
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(unreadable)?;
    match value.get("stop_reason").and_then(Value::as_str) {
        Some("refusal") => {
            return Err(error(
                ErrorKind::Rejected,
                "The language model refused to format the text (refusal)",
            ))
        }
        Some("max_tokens") => {
            return Err(error(
                ErrorKind::Internal,
                "The language model output was cut off (max_tokens)",
            ))
        }
        _ => {}
    }
    // 考えの過程などの、文字列でない部分は捨てる。
    let output: String = blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect();
    Ok(fluo_llm::extract_output(&output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_has_the_prompt_examples_and_no_removed_parameters() {
        let body = request_body(
            "claude-haiku-5-5",
            "今日は晴れです",
            &UserDictionary::default(),
        );
        assert_eq!(body["model"], "claude-haiku-5-5");
        assert_eq!(body["thinking"]["type"], "disabled");
        assert!(body.get("temperature").is_none());
        assert!(body["system"].as_str().unwrap().contains("意味を足さない"));
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len() % 2, 1);
        assert!(messages.len() >= 3);
        let last = messages.last().unwrap();
        assert_eq!(last["role"], "user");
        assert_eq!(last["content"], "<発話>\n今日は晴れです\n</発話>");
        assert_eq!(messages[1]["role"], "assistant");
    }

    #[test]
    fn max_tokens_follows_the_input_length() {
        assert_eq!(max_tokens("あ"), 128);
        assert_eq!(max_tokens(&"あ".repeat(350)), 764);
        assert_eq!(max_tokens(&"あ".repeat(100_000)), 16_384);
    }

    #[test]
    fn output_takes_only_text_blocks() {
        let body = r#"{"content":[{"type":"thinking","thinking":"","signature":"x"},
            {"type":"text","text":" 整えた文です。\n"}],"stop_reason":"end_turn"}"#;
        assert_eq!(
            parse_output(Provider::Anthropic, body).unwrap(),
            "整えた文です。"
        );
        let refusal = r#"{"content":[],"stop_reason":"refusal"}"#;
        assert_eq!(
            parse_output(Provider::Anthropic, refusal).unwrap_err().kind,
            ErrorKind::Rejected
        );
        let cut = r#"{"content":[{"type":"text","text":"整えた"}],"stop_reason":"max_tokens"}"#;
        assert_eq!(
            parse_output(Provider::Anthropic, cut).unwrap_err().kind,
            ErrorKind::Internal
        );
        assert_eq!(
            parse_output(Provider::Anthropic, "<html>")
                .unwrap_err()
                .kind,
            ErrorKind::Internal
        );
    }
}
