//! 代役の層のどれかが失敗したときの、状態と貼り付けの扱いを確かめる。

mod common;

use std::time::Duration;

use common::{quick, sticky, Harness, LOCAL_RAW};
use fluo_core::{Component, ErrorKind, LayerError, Place, Settings, State};

/// 録音の終了より後の層 `name` が失敗すると、エラーになってから待機へ戻り、
/// 何も貼り付けられないことを確かめる。
fn drops_the_utterance_when(name: &'static str, component: Component) -> Harness {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.fail(name, ErrorKind::Internal);

    let seen = harness.speak(&[State::Processing, State::Error, State::Idle]);

    let error = seen[2].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.component, component);
    assert_eq!(error.kind, ErrorKind::Internal);
    assert!(harness.shared.pasted().is_empty());
    harness
}

#[test]
fn recorder_start_failure_shows_error_then_idle() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness
        .shared
        .fail("record.start", ErrorKind::PermissionDenied);

    harness.press();
    let seen = harness.expect(&[State::Error, State::Idle]);

    let error = seen[0].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.component, Component::Record);
    assert_eq!(error.kind, ErrorKind::PermissionDenied);
    assert_eq!(harness.shared.calls(), vec!["record.start"]);
    // 離したときの終了の通知は捨てられる。
    harness.release();
    harness.expect_quiet(Duration::from_millis(100));
    assert_eq!(harness.shared.count("paste"), 0);
}

#[test]
fn recorder_stop_failure_drops_the_utterance() {
    let harness = drops_the_utterance_when("record.stop", Component::Record);
    assert_eq!(harness.shared.count("asr.local"), 0);
    assert_eq!(harness.shared.count("paste"), 0);
}

#[test]
fn asr_failure_drops_the_utterance() {
    let harness = drops_the_utterance_when("asr.local", Component::Asr);
    assert_eq!(harness.shared.count("rules"), 0);
    assert_eq!(harness.shared.count("paste"), 0);
}

#[test]
fn rules_failure_drops_the_utterance() {
    let harness = drops_the_utterance_when("rules", Component::Rules);
    assert_eq!(harness.shared.count("llm.local"), 0);
    assert_eq!(harness.shared.count("paste"), 0);
}

#[test]
fn paste_failure_shows_error_then_idle() {
    let harness = drops_the_utterance_when("paste", Component::Paste);
    assert_eq!(harness.shared.count("paste"), 1);
}

#[test]
fn llm_failure_pastes_the_rule_formatted_text() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.fail("llm.local", ErrorKind::Timeout);

    let seen = harness.speak(&[State::Processing, State::Error, State::Idle]);

    // 規則整形までの結果を貼り付けてから、エラーを示す。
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
        vec![format!("{}|rules", LOCAL_RAW)]
    );
    let error = seen[2].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.component, Component::Llm);
    assert_eq!(error.kind, ErrorKind::Timeout);
}

#[test]
fn partly_skipped_llm_formatting_pastes_and_shows_why() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.warn_llm(ErrorKind::Rejected);

    let seen = harness.speak(&[State::Processing, State::Error, State::Idle]);

    // 言語モデルが返した文字列を貼り付けてから、整えられなかった理由を示す。
    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules|llm.local", LOCAL_RAW)]
    );
    let error = seen[2].last_error.as_ref().expect("理由が伝わらない");
    assert_eq!(error.component, Component::Llm);
    assert_eq!(error.kind, ErrorKind::Rejected);
}

#[test]
fn llm_failure_in_cloud_and_local_pastes_the_rule_formatted_text() {
    let mut settings = Settings::default();
    settings.config.llm.place = Place::Cloud;
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.shared.fail("llm.cloud", ErrorKind::Network);
    harness.shared.fail("llm.local", ErrorKind::NotReady);

    let seen = harness.speak(&[State::Processing, State::Error, State::Idle]);

    assert_eq!(harness.shared.count("llm.cloud"), 1);
    assert_eq!(harness.shared.count("llm.local"), 1);
    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules", LOCAL_RAW)]
    );
    // 示すのは、元の原因であるクラウド実行のエラー。
    let error = seen[2].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.kind, ErrorKind::Network);
}

#[test]
fn asr_failure_in_cloud_and_local_pastes_nothing() {
    let mut settings = Settings::default();
    settings.config.asr.place = Place::Cloud;
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.shared.fail("asr.cloud", ErrorKind::Timeout);
    harness.shared.fail("asr.local", ErrorKind::NotReady);

    let seen = harness.speak(&[State::Processing, State::Error, State::Idle]);

    assert_eq!(harness.shared.count("paste"), 0);
    let error = seen[2].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.kind, ErrorKind::Timeout);
}

#[test]
fn works_again_after_a_failure_and_clears_the_error() {
    let harness = drops_the_utterance_when("asr.local", Component::Asr);
    harness.shared.heal();

    let seen = harness.speak(&[State::Processing, State::Idle]);

    // 直近のエラーは、エラーなく発話の処理が終わるまで残る。
    assert!(seen[0].last_error.is_some());
    assert!(seen[2].last_error.is_none());
    assert_eq!(harness.shared.pasted().len(), 1);
}

#[test]
fn a_start_trigger_ends_the_error_display_early() {
    let harness = Harness::start_with(Settings::default(), Vec::new(), sticky());
    harness.expect(&[State::Idle]);
    harness.shared.fail("asr.local", ErrorKind::Internal);
    harness.speak(&[State::Processing, State::Error]);
    // エラーを示す時間が長いので、自分からは待機へ戻らない。
    harness.expect_quiet(Duration::from_millis(100));

    harness.shared.heal();
    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);
}

#[test]
fn an_error_reported_from_outside_shows_error_then_idle() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);

    harness.handle.report(LayerError::new(
        Component::Hotkey,
        ErrorKind::Conflict,
        "組合せが他のアプリと重なった",
    ));

    let seen = harness.expect(&[State::Error, State::Idle]);
    let error = seen[0].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.component, Component::Hotkey);
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert!(harness.shared.calls().is_empty());
}
