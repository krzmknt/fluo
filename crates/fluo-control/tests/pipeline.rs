//! 代役の層を使い、開始・終了の通知から貼り付けまでの順と、伝わる状態を確かめる。

mod common;

use std::time::Duration;

use common::{quick, Harness, CLOUD_RAW, LOCAL_RAW};
use fluo_core::{ErrorKind, Notice, Place, Settings, State, TriggerSink};

fn states(statuses: &[fluo_core::Status]) -> Vec<State> {
    statuses.iter().map(|status| status.state).collect()
}

fn cloud_settings() -> Settings {
    let mut settings = Settings::default();
    settings.config.asr.place = Place::Cloud;
    settings.config.llm.place = Place::Cloud;
    settings
}

#[test]
fn calls_layers_in_order_and_reports_states() {
    let harness = Harness::start();
    let mut seen = harness.expect(&[State::Idle]);
    seen.extend(harness.speak(&[State::Processing, State::Idle]));

    assert_eq!(
        states(&seen),
        vec![
            State::Idle,
            State::Recording,
            State::Processing,
            State::Idle
        ]
    );
    assert_eq!(
        harness.shared.calls(),
        vec![
            "record.start",
            "record.stop",
            "asr.local",
            "rules",
            "llm.local",
            "paste"
        ]
    );
    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules|llm.local", LOCAL_RAW)]
    );
    assert!(seen.iter().all(|status| status.last_error.is_none()));
    assert!(seen.iter().all(|status| status.notice.is_none()));
    assert_eq!(harness.handle.state(), State::Idle);
    assert!(harness.finish().is_empty());
}

#[test]
fn cancel_drops_the_recording_without_pasting() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    harness.cancel();
    let seen = harness.expect(&[State::Idle]);

    // 録音を捨てるだけで、音声認識も貼り付けも呼ばず、エラーにもしない。
    assert_eq!(
        harness.shared.calls(),
        vec!["record.start", "record.cancel"]
    );
    assert!(harness.shared.pasted().is_empty());
    assert!(seen[0].last_error.is_none());
    // 取り消したことは、知らせとして伝わる。
    assert_eq!(seen[0].notice, Some(Notice::Cancelled));
    // 取り消した後の終了の通知は捨てる。次の発話はふつうに貼り付ける。
    harness.release();
    harness.expect_quiet(Duration::from_millis(100));
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);
    assert!(seen.iter().all(|status| status.notice.is_none()));
}

#[test]
fn tells_why_nothing_was_pasted_after_a_long_enough_recording() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);

    harness.shared.set_no_speech(true);
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(seen[2].notice, Some(Notice::NoSpeech));
    assert!(seen[2].last_error.is_none());

    harness.shared.set_no_speech(false);
    harness.shared.set_blank_raw(true);
    let seen = harness.speak(&[State::Processing, State::Idle]);
    // 前の知らせは、録音の開始で消える。
    assert!(seen[0].notice.is_none());
    assert_eq!(seen[2].notice, Some(Notice::EmptyText));
    assert!(harness.shared.pasted().is_empty());
}

#[test]
fn a_short_recording_with_nothing_to_paste_is_not_told() {
    // ホットキーに触れただけの録音(既定では 1 秒未満)では、知らせない。
    let options = fluo_control::Options {
        notice_after: Duration::from_secs(3600),
        ..quick()
    };
    let harness = Harness::start_with(Settings::default(), Vec::new(), options);
    harness.expect(&[State::Idle]);
    harness.shared.set_no_speech(true);
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert!(seen.iter().all(|status| status.notice.is_none()));
}

#[test]
fn cancel_outside_a_recording_is_ignored() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.cancel();
    harness.expect_quiet(Duration::from_millis(100));
    assert!(harness.shared.calls().is_empty());
}

#[test]
fn handle_state_follows_the_control() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    assert_eq!(harness.handle.state(), State::Idle);
    harness.press();
    harness.expect(&[State::Recording]);
    assert_eq!(harness.handle.state(), State::Recording);
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);
    assert_eq!(harness.handle.state(), State::Idle);
}

#[test]
fn handles_utterances_one_after_another() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.speak(&[State::Processing, State::Idle]);
    harness.speak(&[State::Processing, State::Idle]);

    assert_eq!(harness.shared.count("record.start"), 2);
    assert_eq!(harness.shared.count("paste"), 2);
    assert_eq!(harness.shared.pasted().len(), 2);
}

#[test]
fn drops_triggers_that_arrive_while_processing() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    let gate = harness.shared.gate_asr();

    harness.press();
    harness.expect(&[State::Recording]);
    harness.release();
    harness.expect(&[State::Processing]);
    // 処理中に押して、離して、また押す。
    harness.press();
    harness.release();
    harness.press();
    gate.send(()).unwrap();

    harness.expect(&[State::Idle]);
    // ためておいて後で録音を始めることはしない。
    harness.expect_quiet(Duration::from_millis(200));
    assert_eq!(harness.shared.count("record.start"), 1);
    assert_eq!(harness.shared.count("paste"), 1);
}

#[test]
fn drops_triggers_that_do_not_fit_the_state() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);

    // 待機での終了の通知。
    harness.release();
    harness.expect_quiet(Duration::from_millis(100));
    assert!(harness.shared.calls().is_empty());

    // 録音中の開始の通知。
    harness.press();
    harness.expect(&[State::Recording]);
    harness.press();
    harness.expect_quiet(Duration::from_millis(100));
    assert_eq!(harness.shared.count("record.start"), 1);

    harness.release();
    harness.expect(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("paste"), 1);
}

#[test]
fn uses_cloud_implementations_when_the_place_is_cloud() {
    let harness = Harness::start_with(cloud_settings(), Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.speak(&[State::Processing, State::Idle]);

    assert_eq!(
        harness.shared.calls(),
        vec![
            "record.start",
            "record.stop",
            "asr.cloud",
            "rules",
            "llm.cloud",
            "paste"
        ]
    );
    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules|llm.cloud", CLOUD_RAW)]
    );
}

#[test]
fn falls_back_to_local_without_an_error_when_cloud_is_not_ready() {
    let harness = Harness::start_with(cloud_settings(), Vec::new(), quick());
    harness.expect(&[State::Idle]);
    // API キーが設定されていないクラウド実行は「用意なし」を返す。
    harness.shared.fail("asr.cloud", ErrorKind::NotReady);
    harness.shared.fail("llm.cloud", ErrorKind::NotReady);
    let seen = harness.speak(&[State::Processing, State::Idle]);

    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules|llm.local", LOCAL_RAW)]
    );
    assert!(seen.iter().all(|status| status.last_error.is_none()));
}

#[test]
fn retries_locally_and_shows_the_error_when_cloud_fails() {
    let harness = Harness::start_with(cloud_settings(), Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.shared.fail("asr.cloud", ErrorKind::Network);
    let seen = harness.speak(&[State::Processing, State::Error, State::Idle]);

    // ローカル実行の結果を貼り付けた後で、クラウド実行のエラーを示す。
    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules|llm.cloud", LOCAL_RAW)]
    );
    let error = seen[2].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.kind, ErrorKind::Network);
}

#[test]
fn pastes_nothing_and_shows_no_error_when_there_is_no_speech() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);

    harness.shared.set_no_speech(true);
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.calls(), vec!["record.start", "record.stop"]);
    assert!(seen.iter().all(|status| status.last_error.is_none()));

    harness.shared.set_no_speech(false);
    harness.shared.set_blank_raw(true);
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("asr.local"), 1);
    assert_eq!(harness.shared.count("rules"), 0);
    assert!(seen.iter().all(|status| status.last_error.is_none()));
    assert!(harness.shared.pasted().is_empty());
}

#[test]
fn tells_when_the_text_was_left_on_the_clipboard() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_leave_on_clipboard(true);
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(seen[2].notice, Some(Notice::LeftOnClipboard));
    assert!(seen[2].last_error.is_none());

    // 次の録音の開始で消える。
    harness.shared.set_leave_on_clipboard(false);
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert!(seen.iter().all(|status| status.notice.is_none()));
}

#[test]
fn passes_dictionary_words_as_hints() {
    let mut settings = Settings::default();
    settings
        .dictionary
        .entries
        .push(fluo_core::DictionaryEntry {
            word: "Fluo".to_string(),
            readings: vec!["フルオ".to_string()],
        });
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.speak(&[State::Processing, State::Idle]);

    assert_eq!(harness.shared.hints(), vec![vec!["Fluo".to_string()]]);
}
