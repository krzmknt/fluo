//! 通信と、失敗の種類の見分け。
//!
//! エラーの文は、決まった文、事業者の名前、HTTP の状態の番号、事業者の返した種類の名前
//! (英小文字、数字、下線だけ)から作る。事業者の返した文そのものは入れない
//! (発話の内容や API キーが写っていることがあるため)。

use std::io;
use std::time::{Duration, Instant};

use fluo_core::ErrorKind;

use crate::keys::ApiKey;
use crate::provider::Provider;

/// 通信の失敗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub kind: ErrorKind,
    pub message: String,
}

/// 通信の口を作る。転送(リダイレクト)には従わない(API キーを他の宛先へ送らないため)。
pub(crate) fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).build()
}

/// 要求を送り、成功(2xx)なら本文を返す。`limit` は接続から本文の受け取りまでの全体の上限。
pub(crate) fn send(
    provider: Provider,
    request: ureq::Request,
    body: &[u8],
    limit: Duration,
    key: &ApiKey,
) -> Result<String, Failure> {
    let started = Instant::now();
    let result = request.timeout(limit).send_bytes(body);
    let failure = match result {
        Ok(response) => {
            let status = response.status();
            match response.into_string() {
                Ok(text) if (200..300).contains(&status) => return Ok(text),
                Ok(text) => classify_status(provider, status, &text),
                Err(error) => classify_io(provider, &error, started.elapsed(), limit),
            }
        }
        Err(ureq::Error::Status(status, response)) => {
            let text = response.into_string().unwrap_or_default();
            classify_status(provider, status, &text)
        }
        Err(ureq::Error::Transport(transport)) => {
            let timed_out = source_is_timeout(&transport)
                || transport.to_string().contains("timed out")
                || near_limit(started.elapsed(), limit);
            if timed_out {
                timeout(provider, limit)
            } else {
                network(provider)
            }
        }
    };
    Err(Failure {
        kind: failure.kind,
        message: key.scrub(&failure.message),
    })
}

fn near_limit(elapsed: Duration, limit: Duration) -> bool {
    elapsed.as_secs_f64() >= limit.as_secs_f64() * 0.95
}

fn is_timeout_kind(kind: io::ErrorKind) -> bool {
    matches!(kind, io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
}

fn source_is_timeout(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = error.source();
    while let Some(source) = current {
        if let Some(io_error) = source.downcast_ref::<io::Error>() {
            if is_timeout_kind(io_error.kind()) {
                return true;
            }
        }
        current = source.source();
    }
    false
}

fn classify_io(
    provider: Provider,
    error: &io::Error,
    elapsed: Duration,
    limit: Duration,
) -> Failure {
    if is_timeout_kind(error.kind()) || near_limit(elapsed, limit) {
        timeout(provider, limit)
    } else {
        network(provider)
    }
}

fn timeout(provider: Provider, limit: Duration) -> Failure {
    Failure {
        kind: ErrorKind::Timeout,
        message: format!(
            "No response from {} within the time limit ({:.1} s)",
            provider.name(),
            limit.as_secs_f64()
        ),
    }
}

fn network(provider: Provider) -> Failure {
    Failure {
        kind: ErrorKind::Network,
        message: format!("Could not connect to {}", provider.name()),
    }
}

/// HTTP の状態の番号から、失敗の種類を決める。
///
/// - 401、403: API キーが無効。
/// - 429、402: 利用の上限(回数や量の上限、支払いの上限)。
/// - 408、504: 時間切れ。
/// - そのほかの 5xx(529 を含む): 通信できない(事業者の側の障害)。
/// - それ以外: その他。
pub(crate) fn classify_status(provider: Provider, status: u16, body: &str) -> Failure {
    let name = provider.name();
    let detail = match error_type(body) {
        Some(kind) => format!("HTTP {}, {}", status, kind),
        None => format!("HTTP {}", status),
    };
    let (kind, message) = match status {
        401 | 403 => (
            ErrorKind::Unauthorized,
            format!(
                "{} rejected the API key ({}). Set it again with fluo key set {}",
                name, detail, name
            ),
        ),
        429 | 402 => (
            ErrorKind::RateLimited,
            format!("{} reported a rate limit ({})", name, detail),
        ),
        408 | 504 => (
            ErrorKind::Timeout,
            format!("{} reported a timeout ({})", name, detail),
        ),
        500..=599 => (
            ErrorKind::Network,
            format!("{} failed on its side ({})", name, detail),
        ),
        _ => (
            ErrorKind::Internal,
            format!("{} rejected the request ({})", name, detail),
        ),
    };
    Failure { kind, message }
}

/// 事業者の返したエラーの本文から、種類の名前(`error.type`、なければ `error.code`)を取り出す。
/// 英小文字、数字、下線だけの短い名前でなければ捨てる。
fn error_type(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let error = value.get("error")?;
    ["type", "code"]
        .iter()
        .filter_map(|field| error.get(field)?.as_str())
        .find(|name| {
            !name.is_empty()
                && name.len() <= 48
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_codes_map_to_kinds() {
        let kind = |status| classify_status(Provider::Groq, status, "").kind;
        assert_eq!(kind(401), ErrorKind::Unauthorized);
        assert_eq!(kind(403), ErrorKind::Unauthorized);
        assert_eq!(kind(429), ErrorKind::RateLimited);
        assert_eq!(kind(402), ErrorKind::RateLimited);
        assert_eq!(kind(408), ErrorKind::Timeout);
        assert_eq!(kind(504), ErrorKind::Timeout);
        assert_eq!(kind(500), ErrorKind::Network);
        assert_eq!(kind(529), ErrorKind::Network);
        assert_eq!(kind(400), ErrorKind::Internal);
        assert_eq!(kind(302), ErrorKind::Internal);
    }

    #[test]
    fn only_a_plain_type_name_is_taken_from_the_body() {
        let body = r#"{"error":{"type":"rate_limit_error","message":"ひみつの発話"}}"#;
        let failure = classify_status(Provider::Anthropic, 429, body);
        assert_eq!(
            failure.message,
            "anthropic reported a rate limit (HTTP 429, rate_limit_error)"
        );
        let body = r#"{"error":{"type":"Incorrect API key: sk-abc","code":"invalid_api_key"}}"#;
        let failure = classify_status(Provider::OpenAi, 401, body);
        assert!(failure.message.contains("invalid_api_key"));
        assert!(!failure.message.contains("sk-abc"));
        let failure = classify_status(Provider::OpenAi, 401, "<html>sk-abc</html>");
        assert!(!failure.message.contains("sk-abc"));
    }
}
