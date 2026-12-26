//! 設定の読み直しと、誤りのある設定ファイルの扱いを、設定のパッケージとつないで確かめる。

mod common;

use std::fs;
use std::time::Duration;

use common::{quick, Harness};
use fluo_config::Store;
use fluo_core::{Component, ErrorKind, LayerError, Paths, Place, Settings, State};

#[test]
fn invalid_config_file_keeps_previous_settings_and_reports_the_error() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    fs::create_dir_all(&paths.config_dir).unwrap();
    fs::write(paths.config_file(), "[llm]\nplace = \"cloud\"\n").unwrap();
    let mut store = Store::load(&paths);
    let harness = Harness::start_with(store.settings().clone(), store.errors(), quick());
    let first = harness.next();
    assert_eq!(first.state, State::Idle);
    assert!(first.config_error.is_none());

    // 誤りのある設定ファイルを置く。
    fs::write(paths.config_file(), "[llm]\nplace = \"remote\"\n").unwrap();
    assert!(store.refresh());
    let update = store.update();
    harness
        .handle
        .update_settings(update.settings, update.errors);

    // エラーが伝わる。状態は待機のまま。
    let status = harness.next();
    assert_eq!(status.state, State::Idle);
    let error = status.config_error.expect("設定のエラーが伝わらない");
    assert_eq!(error.component, Component::Config);
    assert_eq!(error.kind, ErrorKind::InvalidConfig);

    // 直前の設定(LLM 整形はクラウド実行)のまま動く。
    let seen = harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("llm.local"), 0);
    assert_eq!(harness.shared.count("llm.cloud"), 1);
    assert!(seen.iter().all(|status| status.config_error.is_some()));

    // 直すと読み込まれ、エラーが消える。
    fs::write(paths.config_file(), "[llm]\nplace = \"local\"\n").unwrap();
    assert!(store.refresh());
    let update = store.update();
    harness
        .handle
        .update_settings(update.settings, update.errors);
    let status = harness.next();
    assert_eq!(status.state, State::Idle);
    assert!(status.config_error.is_none());
    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("llm.local"), 1);
}

#[test]
fn config_error_at_start_is_reported_and_does_not_stop_the_app() {
    let error = LayerError::new(
        Component::Config,
        ErrorKind::InvalidConfig,
        "config.toml: 誤り",
    );
    let harness = Harness::start_with(Settings::default(), vec![error.clone()], quick());

    let first = harness.next();
    assert_eq!(first.state, State::Idle);
    assert_eq!(first.config_error, Some(error));

    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);
}

#[test]
fn settings_are_passed_to_the_layers_and_the_menubar() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    // 起動時に、音声認識と LLM 整形のローカル実行とクラウド実行の 4 つへ設定を渡す。
    assert_eq!(harness.shared.configured(), 4);
    assert_eq!(harness.shared.configs().len(), 1);

    let mut settings = Settings::default();
    settings.config.llm.place = Place::Cloud;
    harness.handle.update_settings(settings.clone(), Vec::new());
    harness.expect(&[State::Idle]);
    assert_eq!(harness.shared.configured(), 8);
    assert_eq!(
        harness.shared.configs(),
        vec![Settings::default().config, settings.config]
    );

    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("llm.local"), 0);
}

#[test]
fn settings_that_arrive_while_recording_apply_after_the_utterance() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);

    harness.press();
    harness.expect(&[State::Recording]);
    let mut settings = Settings::default();
    settings.config.llm.place = Place::Cloud;
    harness.handle.update_settings(settings, Vec::new());
    harness.expect_quiet(Duration::from_millis(100));
    assert_eq!(harness.shared.configured(), 4);

    // この発話は、録音を始めたときの設定(LLM 整形はオン)で処理する。
    harness.release();
    harness.expect(&[State::Processing, State::Idle, State::Idle]);
    assert_eq!(harness.shared.count("llm.local"), 1);
    assert_eq!(harness.shared.configured(), 8);

    // 次の発話から反映される。
    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("llm.local"), 1);
    assert_eq!(harness.shared.pasted().len(), 2);
}
