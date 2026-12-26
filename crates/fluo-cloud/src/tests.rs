//! 事業者の代役になるサーバーを立てたテスト。

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use fluo_core::{
    Component, Config, DictionaryEntry, ErrorKind, FormattedText, LayerError, LlmFormatter, Paths,
    Place, Transcriber, UserDictionary, Utterance,
};

use crate::asr::CloudTranscriber;
use crate::keys::memory::MemoryStore;
use crate::keys::KeyStore;
use crate::llm::{CloudFormatter, ANTHROPIC_VERSION};
use crate::mock::{closed_url, Mock, Reply};
use crate::provider::{Endpoints, Limits, Provider};
use crate::usage::UsageLog;

/// テストに使う API キー。ログとエラーの文に出てはならない。
const KEY: &str = "sk-test-SECRET-0123456789abcdef";

/// 代役が返す生テキスト。ログとエラーの文に出てはならない。
const RAW: &str = "ひみつの生テキストです";

/// 音声認識の事業者とモデルの、すべての組。
const ASR_CASES: &[(Provider, &str, &str)] = &[
    (Provider::Groq, "whisper-large-v3-turbo", "/groq"),
    (Provider::OpenAi, "gpt-4o-mini-transcribe", "/openai"),
    (Provider::OpenAi, "gpt-4o-transcribe", "/openai"),
    (Provider::OpenAi, "gpt-transcribe", "/openai"),
];

/// ログを、テストのあいだ 1 つのファイルに書かせる。そのファイルを返す。
fn log_file() -> &'static PathBuf {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        let path = dir.join("fluo.log");
        fluo_core::log::init(&path).unwrap();
        path
    })
}

fn endpoints(mock: &Mock) -> Endpoints {
    Endpoints {
        groq_transcriptions: mock.url("/groq"),
        openai_transcriptions: mock.url("/openai"),
        anthropic_messages: mock.url("/anthropic"),
    }
}

fn closed_endpoints() -> Endpoints {
    Endpoints {
        groq_transcriptions: closed_url("/groq"),
        openai_transcriptions: closed_url("/openai"),
        anthropic_messages: closed_url("/anthropic"),
    }
}

/// 時間切れを早く確かめるための、短い時間の上限。
fn short_limits() -> Limits {
    Limits {
        asr_base: Duration::from_millis(300),
        asr_per_second: 0.0,
        llm: Duration::from_millis(300),
    }
}

fn all_keys() -> Arc<MemoryStore> {
    Arc::new(MemoryStore::with(&[
        (Provider::Groq, KEY),
        (Provider::OpenAi, KEY),
        (Provider::Anthropic, KEY),
    ]))
}

fn asr_config(provider: &str, model: &str) -> Config {
    let mut config = Config::default();
    config.asr.place = Place::Cloud;
    config.asr.cloud_provider = provider.to_string();
    config.asr.cloud_model = model.to_string();
    config
}

fn llm_config() -> Config {
    let mut config = Config::default();
    config.llm.place = Place::Cloud;
    config
}

/// 音声認識のクラウド実行と、その記録の置き場所。
struct Asr {
    transcriber: CloudTranscriber,
    paths: Paths,
    _dir: tempfile::TempDir,
}

fn asr(keys: Arc<dyn KeyStore>, endpoints: Endpoints, limits: Limits, config: &Config) -> Asr {
    make_asr(keys, endpoints, limits, config)
}

fn make_asr(keys: Arc<dyn KeyStore>, endpoints: Endpoints, limits: Limits, config: &Config) -> Asr {
    log_file();
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let mut transcriber = CloudTranscriber::new(keys, endpoints, limits, UsageLog::new(&paths));
    transcriber.configure(config).unwrap();
    Asr {
        transcriber,
        paths,
        _dir: dir,
    }
}

fn llm(keys: Arc<dyn KeyStore>, endpoints: Endpoints, limits: Limits) -> CloudFormatter {
    log_file();
    let mut formatter = CloudFormatter::new(keys, endpoints, limits);
    formatter.configure(&llm_config()).unwrap();
    formatter
}

fn utterance(seconds: f64) -> Utterance {
    let count = (seconds * f64::from(Utterance::SAMPLE_RATE)) as usize;
    Utterance::new(vec![0.1; count])
}

fn hints() -> Vec<String> {
    vec!["Fluo".to_string(), "Mica".to_string()]
}

fn dictionary() -> UserDictionary {
    UserDictionary {
        entries: vec![DictionaryEntry {
            word: "Fluo".to_string(),
            readings: vec!["フルオ".to_string()],
        }],
    }
}

fn transcription_json() -> String {
    format!(r#"{{"text":" {} "}}"#, RAW)
}

fn message_json(text: &str) -> String {
    serde_json::json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "content": [{ "type": "text", "text": text }],
        "model": "claude-haiku-5-5",
        "stop_reason": "end_turn",
        "usage": { "input_tokens": 10, "output_tokens": 10 }
    })
    .to_string()
}

/// 事業者が、API キーを写した文を返す場合の本文。
fn error_json(kind: &str) -> String {
    serde_json::json!({
        "error": { "type": kind, "message": format!("Incorrect API key provided: {}", KEY) }
    })
    .to_string()
}

/// エラーのどこにも、API キーと生テキストが出ていないことを確かめる。
fn assert_no_secret(error: &LayerError) {
    for text in [
        error.message.clone(),
        error.to_string(),
        format!("{:?}", error),
    ] {
        assert!(!text.contains(KEY), "API キーが出ている: {}", text);
        assert!(
            !text.contains("SECRET"),
            "API キーの一部が出ている: {}",
            text
        );
        assert!(!text.contains(RAW), "生テキストが出ている: {}", text);
    }
}

// ---- 音声認識 ----

#[test]
fn asr_success_for_every_provider_and_model() {
    for (provider, model, path) in ASR_CASES {
        let mock = Mock::start(vec![Reply::ok(&transcription_json())]);
        let mut asr = asr(
            all_keys(),
            endpoints(&mock),
            Limits::default(),
            &asr_config(provider.name(), model),
        );
        let raw = asr
            .transcriber
            .transcribe(&utterance(10.0), &hints())
            .unwrap();
        assert_eq!(raw.as_str(), RAW, "{} {}", provider.name(), model);

        assert_eq!(mock.connections(), 1);
        let request = mock.last();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, *path);
        assert_eq!(
            request.header("authorization"),
            Some(format!("Bearer {}", KEY).as_str())
        );
        assert!(request
            .header("content-type")
            .unwrap()
            .starts_with("multipart/form-data; boundary=----fluo-boundary-"));
        let body = request.body_text();
        assert!(body.contains(&format!("name=\"model\"\r\n\r\n{}\r\n", model)));
        // 言語は日本語を指定する。
        assert!(body.contains("name=\"language\"\r\n\r\nja\r\n"));
        assert!(body.contains("name=\"response_format\"\r\n\r\njson\r\n"));
        // ユーザー辞書の語を手がかりとして渡す。
        assert!(body.contains("name=\"prompt\"\r\n\r\nFluo、Mica。\r\n"));
        // 発話は 16 kHz・モノラル・16 ビットの WAV で、10 秒ぶんある。
        assert!(body.contains("filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF"));
        assert!(request.body.len() > 320_000 && request.body.len() < 322_000);

        // 送った発話の長さが、当月の合計に足される。
        assert_eq!(crate::monthly_usage(&asr.paths), Duration::from_secs(10));
        asr.transcriber.transcribe(&utterance(2.5), &[]).unwrap();
        assert_eq!(
            crate::monthly_usage(&asr.paths),
            Duration::from_millis(12_500)
        );
        // 手がかりがなければ prompt を送らない。
        assert!(!mock.last().body_text().contains("name=\"prompt\""));
    }
}

#[test]
fn asr_timeout_for_every_provider() {
    for (provider, model, _) in ASR_CASES {
        let mock = Mock::start(vec![Reply::Stall(Duration::from_millis(1500))]);
        let mut asr = asr(
            all_keys(),
            endpoints(&mock),
            short_limits(),
            &asr_config(provider.name(), model),
        );
        let started = Instant::now();
        let error = asr
            .transcriber
            .transcribe(&utterance(1.0), &[])
            .unwrap_err();
        let elapsed = started.elapsed();
        assert_eq!(error.kind, ErrorKind::Timeout, "{}", provider.name());
        assert_eq!(error.component, Component::Asr);
        assert!(error.message.contains("0.3 s"));
        assert!(
            elapsed >= Duration::from_millis(250) && elapsed < Duration::from_millis(1200),
            "上限で打ち切っていない: {:?}",
            elapsed
        );
        assert_no_secret(&error);
    }
}

#[test]
fn asr_invalid_key_and_rate_limit_for_every_provider() {
    let cases = [
        (401, "invalid_api_key", ErrorKind::Unauthorized),
        (429, "rate_limit_exceeded", ErrorKind::RateLimited),
    ];
    for (provider, model, _) in ASR_CASES {
        for (status, kind_name, kind) in cases {
            let mock = Mock::start(vec![Reply::Json(
                status,
                vec![("retry-after", "7".to_string())],
                error_json(kind_name),
            )]);
            let mut asr = asr(
                all_keys(),
                endpoints(&mock),
                Limits::default(),
                &asr_config(provider.name(), model),
            );
            let error = asr
                .transcriber
                .transcribe(&utterance(1.0), &hints())
                .unwrap_err();
            assert_eq!(error.kind, kind, "{} {}", provider.name(), status);
            assert_eq!(error.component, Component::Asr);
            assert!(error.message.contains(provider.name()));
            assert!(error
                .message
                .contains(&format!("HTTP {}, {}", status, kind_name)));
            assert_no_secret(&error);
            // やり直しはしない(制御部がローカル実行でやり直す)。
            assert_eq!(mock.connections(), 1);
        }
    }
}

#[test]
fn asr_network_failures() {
    for (provider, model, _) in ASR_CASES {
        // 接続を断られる。
        let mut asr = asr(
            all_keys(),
            closed_endpoints(),
            Limits::default(),
            &asr_config(provider.name(), model),
        );
        let error = asr
            .transcriber
            .transcribe(&utterance(1.0), &[])
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Network, "{}", provider.name());
        assert_no_secret(&error);
        // 届かなかった発話は、当月の合計に数えない。
        assert_eq!(crate::monthly_usage(&asr.paths), Duration::ZERO);

        // 事業者の側の障害。
        let mock = Mock::start(vec![Reply::status(503, "{}")]);
        let mut down = make_asr(
            all_keys(),
            endpoints(&mock),
            Limits::default(),
            &asr_config(provider.name(), model),
        );
        let error = down
            .transcriber
            .transcribe(&utterance(1.0), &[])
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Network);
    }
}

#[test]
fn asr_other_failures() {
    // 要求を断られた。
    let mock = Mock::start(vec![
        Reply::status(400, &error_json("invalid_request_error")),
        Reply::ok("<html>"),
        Reply::ok(r#"{"other":1}"#),
    ]);
    let mut asr = asr(
        all_keys(),
        endpoints(&mock),
        Limits::default(),
        &asr_config("groq", "whisper-large-v3-turbo"),
    );
    let error = asr
        .transcriber
        .transcribe(&utterance(1.0), &[])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Internal);
    assert_no_secret(&error);
    // 結果が読めない形である。
    for _ in 0..2 {
        let error = asr
            .transcriber
            .transcribe(&utterance(1.0), &[])
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::Internal);
    }
    // どれも事業者には届いているので、当月の合計に数える。
    assert_eq!(crate::monthly_usage(&asr.paths), Duration::from_secs(3));
}

// ---- LLM 整形 ----

const INPUT: &str = "Fluoの設定は3時から、じゃなくて4時からに変更になりました";
const OUTPUT: &str = "Fluoの設定は4時からに変更になりました。";

#[test]
fn llm_success() {
    let mock = Mock::start(vec![Reply::ok(&message_json(&format!(" {}\n", OUTPUT)))]);
    let mut formatter = llm(all_keys(), endpoints(&mock), Limits::default());
    let formatted = formatter
        .format(&FormattedText::new(INPUT), &dictionary())
        .unwrap();
    assert_eq!(formatted.as_str(), OUTPUT);

    assert_eq!(mock.connections(), 1);
    let request = mock.last();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/anthropic");
    assert_eq!(request.header("x-api-key"), Some(KEY));
    assert_eq!(request.header("anthropic-version"), Some(ANTHROPIC_VERSION));
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(request.header("authorization"), None);
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["model"], "claude-haiku-5-5");
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("temperature").is_none());
    assert!(body["max_tokens"].as_u64().unwrap() >= 128);
    // 整形プロンプトは LLM 整形のパッケージのもので、ユーザー辞書の語が添えてある。
    assert_eq!(
        body["system"],
        fluo_llm::prompt::system_prompt(&dictionary())
    );
    assert!(body["system"].as_str().unwrap().ends_with("登録語: Fluo"));
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), fluo_llm::prompt::EXAMPLES.len() * 2 + 1);
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(last["content"], fluo_llm::prompt::wrap_user(INPUT));
}

#[test]
fn llm_timeout() {
    let mock = Mock::start(vec![Reply::Stall(Duration::from_millis(1500))]);
    let mut formatter = llm(all_keys(), endpoints(&mock), short_limits());
    let started = Instant::now();
    let error = formatter
        .format(&FormattedText::new(INPUT), &dictionary())
        .unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert_eq!(error.component, Component::Llm);
    assert!(
        elapsed >= Duration::from_millis(250) && elapsed < Duration::from_millis(1200),
        "上限で打ち切っていない: {:?}",
        elapsed
    );
    assert_no_secret(&error);
}

#[test]
fn llm_invalid_key_rate_limit_and_other_failures() {
    let cases = [
        (401, "authentication_error", ErrorKind::Unauthorized),
        (403, "permission_error", ErrorKind::Unauthorized),
        (429, "rate_limit_error", ErrorKind::RateLimited),
        (402, "billing_error", ErrorKind::RateLimited),
        (529, "overloaded_error", ErrorKind::Network),
        (500, "api_error", ErrorKind::Network),
        (504, "timeout_error", ErrorKind::Timeout),
        (400, "invalid_request_error", ErrorKind::Internal),
    ];
    for (status, kind_name, kind) in cases {
        let mock = Mock::start(vec![Reply::status(status, &error_json(kind_name))]);
        let mut formatter = llm(all_keys(), endpoints(&mock), Limits::default());
        let error = formatter
            .format(&FormattedText::new(INPUT), &dictionary())
            .unwrap_err();
        assert_eq!(error.kind, kind, "{}", status);
        assert_eq!(error.component, Component::Llm);
        assert!(error
            .message
            .contains(&format!("HTTP {}, {}", status, kind_name)));
        assert_no_secret(&error);
        assert_eq!(mock.connections(), 1);
    }
}

#[test]
fn llm_network_failure() {
    let mut formatter = llm(all_keys(), closed_endpoints(), Limits::default());
    let error = formatter
        .format(&FormattedText::new(INPUT), &dictionary())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Network);
    assert_no_secret(&error);
}

#[test]
fn llm_output_goes_through_the_meaning_check() {
    let answer = "ひみつの回答: 設定は4時からです。変更の理由は会議が延びたためです。";
    let mock = Mock::start(vec![
        // 内容を足した出力。
        Reply::ok(&message_json(answer)),
        // ユーザー辞書の表記が消えた出力。
        Reply::ok(&message_json("フルオの設定は4時からに変更になりました。")),
        // 断り。
        Reply::ok(r#"{"content":[],"stop_reason":"refusal"}"#),
        // 考えの過程が付いた出力(文字列の部分だけを使う)。
        Reply::ok(
            &serde_json::json!({
                "content": [
                    { "type": "thinking", "thinking": "", "signature": "x" },
                    { "type": "text", "text": OUTPUT }
                ],
                "stop_reason": "end_turn"
            })
            .to_string(),
        ),
    ]);
    let mut formatter = llm(all_keys(), endpoints(&mock), Limits::default());
    let input = FormattedText::new(INPUT);
    for reason in ["too_much_added", "dictionary_word_lost", "refusal"] {
        let error = formatter.format(&input, &dictionary()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Rejected, "{}", reason);
        assert!(error.message.contains(reason), "{}", error.message);
        // 言語モデルの出力と入力は、エラーの文に出さない。
        assert!(!error.message.contains("ひみつ") && !error.message.contains("4時"));
    }
    assert_eq!(
        formatter.format(&input, &dictionary()).unwrap().as_str(),
        OUTPUT
    );
}

#[test]
fn llm_blank_text_is_returned_without_communication() {
    let mock = Mock::start(vec![Reply::ok(&message_json("x"))]);
    let mut formatter = llm(all_keys(), endpoints(&mock), Limits::default());
    let formatted = formatter
        .format(&FormattedText::new(" \n"), &dictionary())
        .unwrap();
    assert!(formatted.is_blank());
    assert_eq!(mock.connections(), 0);
}

// ---- API キーが設定されていないとき ----

#[test]
fn nothing_is_sent_without_an_api_key() {
    let mock = Mock::start(vec![Reply::ok(&transcription_json())]);
    let no_keys: Arc<MemoryStore> = Arc::new(MemoryStore::default());

    // 音声認識: 設定をクラウド実行にし、どの事業者とモデルを選んでも通信しない。
    for (provider, model, _) in ASR_CASES {
        let mut asr = asr(
            no_keys.clone(),
            endpoints(&mock),
            Limits::default(),
            &asr_config(provider.name(), model),
        );
        let error = asr
            .transcriber
            .transcribe(&utterance(10.0), &hints())
            .unwrap_err();
        // 制御部は「用意なし」を見て、エラーを示さずにローカル実行を使う。
        assert_eq!(error.kind, ErrorKind::NotReady, "{}", provider.name());
        assert!(error.message.contains("No API key is set for"));
        assert_eq!(crate::monthly_usage(&asr.paths), Duration::ZERO);
    }

    // LLM 整形。
    let mut formatter = llm(no_keys.clone(), endpoints(&mock), Limits::default());
    let error = formatter
        .format(&FormattedText::new(INPUT), &dictionary())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);

    // 他の事業者の API キーだけが設定されていても、選んだ事業者へは通信しない。
    let only_openai: Arc<MemoryStore> = Arc::new(MemoryStore::with(&[(Provider::OpenAi, KEY)]));
    let mut asr_groq = asr(
        only_openai.clone(),
        endpoints(&mock),
        Limits::default(),
        &asr_config("groq", "whisper-large-v3-turbo"),
    );
    let error = asr_groq
        .transcriber
        .transcribe(&utterance(1.0), &[])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);
    let mut formatter = llm(only_openai, endpoints(&mock), Limits::default());
    let error = formatter
        .format(&FormattedText::new(INPUT), &dictionary())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);

    // キーチェーンが読めないときも通信しない。
    let broken: Arc<MemoryStore> = Arc::new(MemoryStore::failing());
    let mut asr_broken = asr(
        broken.clone(),
        endpoints(&mock),
        Limits::default(),
        &asr_config("groq", "whisper-large-v3-turbo"),
    );
    let error = asr_broken
        .transcriber
        .transcribe(&utterance(1.0), &[])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Internal);
    let mut formatter = llm(broken, endpoints(&mock), Limits::default());
    let error = formatter
        .format(&FormattedText::new(INPUT), &dictionary())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Internal);

    // 代役には 1 回も接続が届いていない。
    assert_eq!(mock.connections(), 0);
    assert!(mock.received().is_empty());
}

#[test]
fn removing_the_key_stops_communication_at_once() {
    let mock = Mock::start(vec![Reply::ok(&transcription_json())]);
    let keys = all_keys();
    let mut asr = asr(
        keys.clone(),
        endpoints(&mock),
        Limits::default(),
        &asr_config("groq", "whisper-large-v3-turbo"),
    );
    asr.transcriber.transcribe(&utterance(1.0), &[]).unwrap();
    assert_eq!(mock.connections(), 1);
    keys.remove(Provider::Groq).unwrap();
    let error = asr
        .transcriber
        .transcribe(&utterance(1.0), &[])
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert_eq!(mock.connections(), 1);
}

// ---- 設定 ----

#[test]
fn nothing_is_sent_when_the_place_is_not_cloud() {
    let mock = Mock::start(vec![Reply::ok(&transcription_json())]);
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());

    // 設定を受け取る前と、実行場所がローカル実行のとき。
    let mut transcriber = CloudTranscriber::new(
        all_keys(),
        endpoints(&mock),
        Limits::default(),
        UsageLog::new(&paths),
    );
    let mut formatter = CloudFormatter::new(all_keys(), endpoints(&mock), Limits::default());
    for configure in [false, true] {
        if configure {
            transcriber.configure(&Config::default()).unwrap();
            formatter.configure(&Config::default()).unwrap();
        }
        let error = transcriber.transcribe(&utterance(1.0), &[]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotReady);
        let error = formatter
            .format(&FormattedText::new(INPUT), &dictionary())
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotReady);
    }

    assert_eq!(mock.connections(), 0);
}

#[test]
fn unknown_providers_and_models_are_config_errors() {
    let mock = Mock::start(vec![Reply::ok(&transcription_json())]);
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let mut transcriber = CloudTranscriber::new(
        all_keys(),
        endpoints(&mock),
        Limits::default(),
        UsageLog::new(&paths),
    );
    for (provider, model) in [
        ("deepgram", "nova-3"),
        ("anthropic", "claude-haiku-5-5"),
        ("groq", "gpt-4o-transcribe"),
        ("openai", "whisper-large-v3-turbo"),
        ("", ""),
    ] {
        let error = transcriber
            .configure(&asr_config(provider, model))
            .unwrap_err();
        assert_eq!(
            error.kind,
            ErrorKind::InvalidConfig,
            "{} {}",
            provider,
            model
        );
        assert_eq!(error.component, Component::Asr);
        let error = transcriber.transcribe(&utterance(1.0), &[]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidConfig);
    }

    let mut formatter = CloudFormatter::new(all_keys(), endpoints(&mock), Limits::default());
    for (provider, model) in [("openai", "gpt-5"), ("anthropic", "claude-opus-5-5")] {
        let mut config = llm_config();
        config.llm.cloud_provider = provider.to_string();
        config.llm.cloud_model = model.to_string();
        let error = formatter.configure(&config).unwrap_err();
        assert_eq!(
            error.kind,
            ErrorKind::InvalidConfig,
            "{} {}",
            provider,
            model
        );
        let error = formatter
            .format(&FormattedText::new(INPUT), &dictionary())
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidConfig);
    }

    // 実行場所がローカル実行なら、名前が誤っていても何も言わない(使われないため)。
    let mut local = asr_config("deepgram", "nova-3");
    local.asr.place = Place::Local;
    assert!(transcriber.configure(&local).is_ok());

    // 設定を直せば、また使える。
    transcriber
        .configure(&asr_config("openai", "gpt-4o-mini-transcribe"))
        .unwrap();
    assert_eq!(mock.connections(), 0);
    transcriber.transcribe(&utterance(1.0), &[]).unwrap();
    assert_eq!(mock.connections(), 1);
    assert_eq!(mock.last().path, "/openai");
}

// ---- 公開する関数 ----

#[test]
fn public_constructors_do_not_communicate_or_touch_the_keychain_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    // 既定の設定(完全ローカル)では、キーチェーンも読まずに「用意なし」を返す。
    let mut transcriber = crate::create_transcriber(&paths);
    transcriber.configure(&Config::default()).unwrap();
    let error = transcriber.transcribe(&utterance(1.0), &[]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);
    let mut formatter = crate::create_formatter(&paths);
    formatter.configure(&Config::default()).unwrap();
    let error = formatter
        .format(&FormattedText::new(INPUT), &dictionary())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert_eq!(crate::monthly_usage(&paths), Duration::ZERO);
    assert_eq!(crate::run_key_command(&[]), 2);
}

// ---- ログ ----

#[test]
fn api_key_and_texts_do_not_appear_in_the_log() {
    let path = log_file();

    // 成功と失敗をひととおり起こす。事業者は API キーを写した文を返す。
    let mock = Mock::start(vec![
        Reply::ok(&transcription_json()),
        Reply::status(401, &error_json("invalid_api_key")),
        Reply::status(429, &error_json("rate_limit_exceeded")),
        Reply::status(400, &format!("Bad key {}", KEY)),
        Reply::ok(&message_json(OUTPUT)),
        Reply::status(401, &error_json("authentication_error")),
        Reply::ok(&message_json("ひみつの回答をここに長々と書き足しました。")),
    ]);
    let mut asr = asr(
        all_keys(),
        endpoints(&mock),
        Limits::default(),
        &asr_config("groq", "whisper-large-v3-turbo"),
    );
    assert!(asr
        .transcriber
        .transcribe(&utterance(1.0), &hints())
        .is_ok());
    for _ in 0..3 {
        let error = asr
            .transcriber
            .transcribe(&utterance(1.0), &hints())
            .unwrap_err();
        assert_no_secret(&error);
    }
    let mut formatter = llm(all_keys(), endpoints(&mock), Limits::default());
    let input = FormattedText::new(INPUT);
    assert!(formatter.format(&input, &dictionary()).is_ok());
    for _ in 0..2 {
        let error = formatter.format(&input, &dictionary()).unwrap_err();
        assert_no_secret(&error);
    }
    assert_eq!(mock.connections(), 7);

    let log = fs::read_to_string(path).unwrap();
    // ログは書かれている。
    assert!(log.contains("asr provider=groq model=whisper-large-v3-turbo audio_ms=1000"));
    assert!(log.contains("result=ok"));
    assert!(log.contains("result=unauthorized"));
    assert!(log.contains("result=rate_limited"));
    assert!(log.contains("llm provider=anthropic model=claude-haiku-5-5"));
    assert!(log.contains("result=rejected"));
    // API キー、生テキスト、整形の入力と出力、ユーザー辞書の語は書かれていない。
    for secret in [
        KEY,
        "SECRET",
        "Bearer",
        RAW,
        "ひみつ",
        "4時から",
        "Fluo",
        "Mica",
    ] {
        assert!(!log.contains(secret), "ログに {} が出ている", secret);
    }
}
