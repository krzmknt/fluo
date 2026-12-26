//! クラウド実行の失敗からローカル実行でやり直す流れを、制御部につないで確かめる。
//!
//! クラウド実行は本物で、宛先だけを事業者の代役のサーバーへ向ける。録音、音声認識と
//! LLM 整形のローカル実行、規則整形、貼り付けは代役である。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fluo_control::{Layers, Options};
use fluo_core::{
    Component, Config, ErrorKind, FormattedText, LayerError, LlmFormatter, PasteOutcome, Paster,
    Paths, Permission, Place, RawText, Recorder, Recording, RuleFormatter, Settings, State, Status,
    StatusSink, Transcriber, Trigger, TriggerSink, UserDictionary, Utterance,
};

use crate::asr::CloudTranscriber;
use crate::keys::memory::MemoryStore;
use crate::keys::KeyStore;
use crate::llm::CloudFormatter;
use crate::mock::{Mock, Reply};
use crate::provider::{Endpoints, Limits, Provider};
use crate::usage::UsageLog;

const KEY: &str = "sk-test-SECRET-0123456789abcdef";
/// ローカル実行の代役が返す生テキスト。
const LOCAL_RAW: &str = "ローカル実行の生テキストです";
/// ローカル実行の代役が、LLM 整形の結果の末尾に付ける印。
const LOCAL_LLM_MARK: &str = "(ローカル実行の LLM 整形)";

struct FixedRecorder;

impl Recorder for FixedRecorder {
    fn permission(&self) -> Permission {
        Permission::Granted
    }
    fn start(&mut self) -> Result<(), LayerError> {
        Ok(())
    }
    fn stop(&mut self) -> Result<Recording, LayerError> {
        Ok(Recording::Speech(Utterance::new(vec![0.1; 16_000])))
    }
    fn cancel(&mut self) {}
}

/// ローカル実行の代役。`ready` でなければ「用意なし」を返す。
struct LocalAsr {
    ready: bool,
    calls: Arc<AtomicUsize>,
}

impl Transcriber for LocalAsr {
    fn configure(&mut self, _config: &Config) -> Result<(), LayerError> {
        Ok(())
    }
    fn transcribe(&mut self, _: &Utterance, _: &[String]) -> Result<RawText, LayerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.ready {
            Ok(RawText::new(LOCAL_RAW))
        } else {
            Err(LayerError::new(
                Component::Asr,
                ErrorKind::NotReady,
                "代役: 音声認識モデルの用意がない",
            ))
        }
    }
}

struct LocalLlm {
    ready: bool,
    calls: Arc<AtomicUsize>,
}

impl LlmFormatter for LocalLlm {
    fn configure(&mut self, _config: &Config) -> Result<(), LayerError> {
        Ok(())
    }
    fn format(
        &mut self,
        text: &FormattedText,
        _: &UserDictionary,
    ) -> Result<FormattedText, LayerError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.ready {
            Ok(FormattedText::new(format!(
                "{}{}",
                text.as_str(),
                LOCAL_LLM_MARK
            )))
        } else {
            Err(LayerError::new(
                Component::Llm,
                ErrorKind::NotReady,
                "代役: 言語モデルの用意がない",
            ))
        }
    }
}

struct PassRules;

impl RuleFormatter for PassRules {
    fn format(&mut self, raw: &RawText, _: &UserDictionary) -> Result<FormattedText, LayerError> {
        Ok(FormattedText::new(raw.as_str()))
    }
}

struct CapturePaster(Arc<Mutex<Vec<String>>>);

impl Paster for CapturePaster {
    fn permission(&self) -> Permission {
        Permission::Granted
    }
    fn paste(&mut self, text: &FormattedText) -> Result<PasteOutcome, LayerError> {
        self.0.lock().unwrap().push(text.as_str().to_string());
        Ok(PasteOutcome::Pasted)
    }
}

struct Sink(Sender<Status>);

impl StatusSink for Sink {
    fn show(&mut self, status: &Status) {
        let _ = self.0.send(status.clone());
    }
    fn settings_changed(&mut self, _config: &Config) {}
}

/// 1 回の発話の結果。
struct Outcome {
    pasted: Vec<String>,
    /// 処理中の後に伝わった状態(エラーなら、そのエラーを持つ)。
    last: Status,
    local_asr_calls: usize,
    local_llm_calls: usize,
}

struct Case {
    config: Config,
    keys: Arc<dyn KeyStore>,
    local_asr_ready: bool,
    local_llm_ready: bool,
}

fn keys() -> Arc<dyn KeyStore> {
    Arc::new(MemoryStore::with(&[
        (Provider::Groq, KEY),
        (Provider::Anthropic, KEY),
    ]))
}

fn cloud_asr_config() -> Config {
    let mut config = Config::default();
    config.asr.place = Place::Cloud;
    config
}

fn cloud_llm_config() -> Config {
    let mut config = Config::default();
    config.llm.place = Place::Cloud;
    config
}

fn next(statuses: &Receiver<Status>, wanted: &[State]) -> Status {
    loop {
        let status = statuses
            .recv_timeout(Duration::from_secs(20))
            .expect("状態が伝わらない");
        if wanted.contains(&status.state) {
            return status;
        }
    }
}

/// 代役のサーバー `mock` へ向けたクラウド実行を制御部につなぎ、発話を 1 回処理させる。
fn speak_once(mock: &Mock, case: Case) -> Outcome {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    let endpoints = Endpoints {
        groq_transcriptions: mock.url("/groq"),
        openai_transcriptions: mock.url("/openai"),
        anthropic_messages: mock.url("/anthropic"),
    };
    let limits = Limits {
        asr_base: Duration::from_millis(300),
        asr_per_second: 0.0,
        llm: Duration::from_millis(300),
    };
    let pasted = Arc::new(Mutex::new(Vec::new()));
    let asr_calls = Arc::new(AtomicUsize::new(0));
    let llm_calls = Arc::new(AtomicUsize::new(0));
    let (sender, statuses) = mpsc::channel();
    let layers = Layers {
        recorder: Box::new(FixedRecorder),
        asr_local: Box::new(LocalAsr {
            ready: case.local_asr_ready,
            calls: Arc::clone(&asr_calls),
        }),
        asr_cloud: Box::new(CloudTranscriber::new(
            Arc::clone(&case.keys),
            endpoints.clone(),
            limits,
            UsageLog::new(&paths),
        )),
        rules: Box::new(PassRules),
        llm_local: Box::new(LocalLlm {
            ready: case.local_llm_ready,
            calls: Arc::clone(&llm_calls),
        }),
        llm_cloud: Box::new(CloudFormatter::new(case.keys, endpoints, limits)),
        paster: Box::new(CapturePaster(Arc::clone(&pasted))),
        status: Box::new(Sink(sender)),
        preview: Box::new(fluo_core::NoPreview),
    };
    let settings = Settings {
        config: case.config,
        dictionary: UserDictionary::default(),
    };
    let options = Options {
        error_display: Duration::from_millis(50),
        ..Options::default()
    };
    let (handle, thread) = fluo_control::spawn(layers, settings, Vec::new(), options).unwrap();

    next(&statuses, &[State::Idle]);
    handle.trigger(Trigger::Start);
    next(&statuses, &[State::Recording]);
    handle.trigger(Trigger::Stop);
    next(&statuses, &[State::Processing]);
    let last = next(&statuses, &[State::Idle, State::Error]);
    handle.shutdown();
    thread.join().unwrap();

    let pasted = pasted.lock().unwrap().clone();
    Outcome {
        pasted,
        last,
        local_asr_calls: asr_calls.load(Ordering::SeqCst),
        local_llm_calls: llm_calls.load(Ordering::SeqCst),
    }
}

fn shown_error(outcome: &Outcome) -> &LayerError {
    assert_eq!(outcome.last.state, State::Error, "エラーが示されない");
    outcome.last.last_error.as_ref().expect("エラーがない")
}

#[test]
fn asr_cloud_failure_is_retried_locally_and_the_error_is_shown() {
    for (reply, kind) in [
        (
            Reply::status(500, r#"{"error":{"message":"down"}}"#),
            ErrorKind::Network,
        ),
        (Reply::Stall(Duration::from_secs(2)), ErrorKind::Timeout),
        (
            Reply::status(401, r#"{"error":{"message":"bad key"}}"#),
            ErrorKind::Unauthorized,
        ),
        (
            Reply::status(429, r#"{"error":{"message":"slow down"}}"#),
            ErrorKind::RateLimited,
        ),
    ] {
        let mock = Mock::start(vec![reply]);
        let outcome = speak_once(
            &mock,
            Case {
                config: cloud_asr_config(),
                keys: keys(),
                local_asr_ready: true,
                local_llm_ready: true,
            },
        );

        // クラウド実行へ 1 回送り、失敗したので、ローカル実行の生テキストを LLM 整形して貼り付けた。
        assert_eq!(mock.connections(), 1);
        assert_eq!(outcome.local_asr_calls, 1);
        assert_eq!(
            outcome.pasted,
            vec![format!("{}{}", LOCAL_RAW, LOCAL_LLM_MARK)]
        );
        // 貼り付けの後に、クラウド実行のエラーを示す。
        let error = shown_error(&outcome);
        assert_eq!(error.component, Component::Asr);
        assert_eq!(error.kind, kind);
        assert!(!error.message.contains(KEY));
    }
}

#[test]
fn asr_cloud_failure_without_a_local_model_pastes_nothing() {
    let mock = Mock::start(vec![Reply::status(500, "{}")]);
    let outcome = speak_once(
        &mock,
        Case {
            config: cloud_asr_config(),
            keys: keys(),
            local_asr_ready: false,
            local_llm_ready: true,
        },
    );

    assert_eq!(mock.connections(), 1);
    assert_eq!(outcome.local_asr_calls, 1);
    assert!(outcome.pasted.is_empty());
    // 元の原因であるクラウド実行のエラーを示す。
    let error = shown_error(&outcome);
    assert_eq!(error.component, Component::Asr);
    assert_eq!(error.kind, ErrorKind::Network);
}

#[test]
fn llm_cloud_failure_is_retried_locally_and_the_error_is_shown() {
    for (reply, kind) in [
        (
            Reply::status(
                529,
                r#"{"error":{"type":"overloaded_error","message":"busy"}}"#,
            ),
            ErrorKind::Network,
        ),
        (Reply::Stall(Duration::from_secs(2)), ErrorKind::Timeout),
    ] {
        let mock = Mock::start(vec![reply]);
        let outcome = speak_once(
            &mock,
            Case {
                config: cloud_llm_config(),
                keys: keys(),
                local_asr_ready: true,
                local_llm_ready: true,
            },
        );

        assert_eq!(mock.connections(), 1);
        assert_eq!(outcome.local_llm_calls, 1);
        assert_eq!(
            outcome.pasted,
            vec![format!("{}{}", LOCAL_RAW, LOCAL_LLM_MARK)]
        );
        let error = shown_error(&outcome);
        assert_eq!(error.component, Component::Llm);
        assert_eq!(error.kind, kind);
    }
}

#[test]
fn llm_cloud_failure_without_a_local_model_pastes_the_rule_formatted_text() {
    let mock = Mock::start(vec![Reply::status(500, "{}")]);
    let outcome = speak_once(
        &mock,
        Case {
            config: cloud_llm_config(),
            keys: keys(),
            local_asr_ready: true,
            local_llm_ready: false,
        },
    );

    assert_eq!(mock.connections(), 1);
    assert_eq!(outcome.local_llm_calls, 1);
    // 規則整形までの結果を貼り付ける。
    assert_eq!(outcome.pasted, vec![LOCAL_RAW.to_string()]);
    let error = shown_error(&outcome);
    assert_eq!(error.component, Component::Llm);
    assert_eq!(error.kind, ErrorKind::Network);
}

#[test]
fn layers_without_an_api_key_run_locally_without_any_connection() {
    let mut config = Config::default();
    config.asr.place = Place::Cloud;
    config.llm.place = Place::Cloud;
    let mock = Mock::start(vec![Reply::status(500, "{}")]);
    let outcome = speak_once(
        &mock,
        Case {
            config,
            keys: Arc::new(MemoryStore::with(&[])),
            local_asr_ready: true,
            local_llm_ready: true,
        },
    );

    assert_eq!(mock.connections(), 0);
    assert_eq!(outcome.local_asr_calls, 1);
    assert_eq!(outcome.local_llm_calls, 1);
    assert_eq!(
        outcome.pasted,
        vec![format!("{}{}", LOCAL_RAW, LOCAL_LLM_MARK)]
    );
    // エラーは示さない。
    assert_eq!(outcome.last.state, State::Idle);
    assert!(outcome.last.last_error.is_none());
}
