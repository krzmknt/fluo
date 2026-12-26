//! 開始の通知を受けたときに確かめること(権限、音声認識モデルの取得)と、録音の上限の長さ、
//! API キーが設定されていないときの実行場所を確かめる。

mod common;

use std::time::Duration;

use common::{quick, Harness, LOCAL_RAW};
use fluo_core::{Component, ErrorKind, Permission, Place, Settings, State};

#[test]
fn missing_microphone_permission_does_not_start_recording() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_microphone(Permission::Denied);

    harness.press();
    let seen = harness.expect(&[State::Error, State::Idle]);

    let error = seen[0].last_error.as_ref().expect("エラーが伝わらない");
    assert_eq!(error.component, Component::Record);
    assert_eq!(error.kind, ErrorKind::PermissionDenied);
    // 足りない権限だけを案内する。
    assert!(error.message.contains("Microphone"));
    assert!(!error.message.contains("Accessibility"));
    // 拒否のときは、録音の層を呼ばない。
    assert!(harness.shared.calls().is_empty());
    harness.release();
    harness.expect_quiet(Duration::from_millis(100));
    assert!(harness.shared.pasted().is_empty());
}

#[test]
fn undetermined_microphone_permission_asks_through_the_recorder_and_does_not_record() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_microphone(Permission::Undetermined);

    harness.press();
    let seen = harness.expect(&[State::Error, State::Idle]);

    let error = seen[0].last_error.as_ref().unwrap();
    assert_eq!(error.kind, ErrorKind::PermissionDenied);
    // 録音の層に確認の窓を出させる。代役は取り込みを始めてしまうので、捨てさせる。
    assert_eq!(
        harness.shared.calls(),
        vec!["record.start", "record.cancel"]
    );
}

#[test]
fn missing_accessibility_permission_does_not_start_recording() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_accessibility(Permission::Denied);

    harness.press();
    let seen = harness.expect(&[State::Error, State::Idle]);

    let error = seen[0].last_error.as_ref().unwrap();
    assert_eq!(error.component, Component::Paste);
    assert_eq!(error.kind, ErrorKind::PermissionDenied);
    assert!(error.message.contains("Accessibility"));
    assert!(!error.message.contains("Microphone"));
    assert!(harness.shared.calls().is_empty());
}

#[test]
fn both_missing_permissions_are_named() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_microphone(Permission::Denied);
    harness.shared.set_accessibility(Permission::Denied);

    harness.press();
    let seen = harness.expect(&[State::Error, State::Idle]);

    let error = seen[0].last_error.as_ref().unwrap();
    assert_eq!(error.component, Component::Control);
    assert!(error.message.contains("Microphone"));
    assert!(error.message.contains("Accessibility"));
}

#[test]
fn permissions_are_checked_on_every_start_trigger() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_microphone(Permission::Denied);
    harness.press();
    harness.expect(&[State::Error, State::Idle]);

    // 許可されたら、次の開始の通知から録音できる。
    harness.shared.set_microphone(Permission::Granted);
    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);

    // 外されたら、また録音を始めない。
    harness.shared.set_accessibility(Permission::Denied);
    harness.press();
    harness.expect(&[State::Error, State::Idle]);
    assert_eq!(harness.shared.count("record.start"), 1);
}

#[test]
fn does_not_record_while_the_asr_model_is_being_fetched() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_asr_fetching(true);

    harness.press();
    let seen = harness.expect(&[State::Error, State::Idle]);

    let error = seen[0].last_error.as_ref().unwrap();
    assert_eq!(error.component, Component::Asr);
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert!(error.message.contains("25%"));
    assert!(harness.shared.calls().is_empty());

    // 取得が終われば録音できる。
    harness.shared.set_asr_fetching(false);
    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);
}

fn cloud_asr() -> Settings {
    let mut settings = Settings::default();
    settings.config.asr.place = Place::Cloud;
    settings
}

#[test]
fn cloud_asr_with_an_api_key_records_while_the_local_model_is_being_fetched() {
    let harness = Harness::start_with(cloud_asr(), Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.shared.set_asr_fetching(true);

    harness.speak(&[State::Processing, State::Idle]);

    assert_eq!(harness.shared.count("asr.cloud"), 1);
    // 音声認識のローカル実行へは、設定どおりクラウド実行として伝わっている。
    assert_eq!(harness.shared.asr_local_places(), vec![Place::Cloud]);
}

#[test]
fn cloud_asr_without_an_api_key_is_configured_and_gated_as_local() {
    let shared_first = Harness::start_with(cloud_asr(), Vec::new(), quick());
    shared_first.expect(&[State::Idle]);
    // API キーが消された。次の開始の通知で、ローカル実行として設定を渡し直す。
    shared_first.shared.set_cloud_unavailable(true);
    shared_first.shared.set_asr_fetching(true);

    shared_first.press();
    let seen = shared_first.expect(&[State::Error, State::Idle]);

    assert_eq!(
        seen[0].last_error.as_ref().unwrap().kind,
        ErrorKind::NotReady
    );
    assert_eq!(
        shared_first.shared.asr_local_places(),
        vec![Place::Cloud, Place::Local]
    );
    assert!(shared_first.shared.calls().is_empty());
}

#[test]
fn recording_ends_by_itself_at_the_limit() {
    let mut settings = Settings::default();
    settings.config.record.max_seconds = 1;
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.expect(&[State::Idle]);

    harness.press();
    // 終了の通知を送らなくても、上限で処理中へ移り、貼り付けまで進む。
    harness.expect(&[State::Recording, State::Processing, State::Idle]);

    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules|llm.local", LOCAL_RAW)]
    );
    // 押下式で遅れて届く終了の通知は捨てられる。
    harness.release();
    harness.expect_quiet(Duration::from_millis(100));
    assert_eq!(harness.shared.count("record.stop"), 1);
}

#[test]
fn passes_settings_to_the_recorder_and_the_rule_formatter() {
    let mut settings = Settings::default();
    settings.config.record.max_seconds = 42;
    settings.config.rules.fillers_add = vec!["ですね".to_string()];
    let harness = Harness::start_with(settings.clone(), Vec::new(), quick());
    harness.expect(&[State::Idle]);

    assert_eq!(harness.shared.record_limits(), vec![42]);
    assert_eq!(
        harness.shared.rules_added(),
        vec![vec!["ですね".to_string()]]
    );

    settings.config.record.max_seconds = 60;
    harness.handle.update_settings(settings, Vec::new());
    harness.expect(&[State::Idle]);
    assert_eq!(harness.shared.record_limits(), vec![42, 60]);
}
