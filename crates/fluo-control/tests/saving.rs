//! 保存した音声: 録音した音声をディスクに残し、処理が失敗したら保存した音声からやり直す。

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{quick, sticky, Harness};
use fluo_core::{ErrorKind, Settings, State};

/// 条件が満たされるまで待つ(上限 5 秒)。
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < until, "{} にならない", what);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// 置き場所に残っている録音の数。
fn kept(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |entries| entries.count())
}

#[test]
fn a_failure_is_retried_once_from_the_saved_audio_and_then_removed() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.handle.open_saved(dir.clone());
    harness.shared.fail_once("asr.local", ErrorKind::Timeout);

    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("asr.local"), 2);
    assert_eq!(harness.shared.pasted().len(), 1);
    // 貼り付けまで済んだので、保存した音声は消えている。
    assert_eq!(kept(&dir), 0);
    harness.finish();
}

#[test]
fn a_second_failure_keeps_the_audio_and_it_can_be_processed_again_from_the_menu_bar() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    let harness = Harness::start_with(Settings::default(), Vec::new(), sticky());
    harness.expect(&[State::Idle]);
    harness.handle.open_saved(dir.clone());
    harness.shared.fail("asr.local", ErrorKind::Internal);

    let seen = harness.speak(&[State::Processing, State::Error]);
    let error = seen.last().unwrap().last_error.clone().unwrap();
    assert!(error.message.starts_with("Saved the recording"), "{}", error.message);
    assert_eq!(harness.shared.count("asr.local"), 2);
    assert!(harness.shared.pasted().is_empty());
    wait_until("一覧に 1 件", || harness.shared.saved().len() == 1);
    assert_eq!(kept(&dir), 1);

    // 直してから、メニューバー表示で選んでもう一度処理する。
    harness.shared.heal();
    let id = harness.shared.saved()[0].id;
    harness.handle.retry_saved(id);
    harness.expect(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);
    wait_until("一覧が空", || harness.shared.saved().is_empty());
    assert_eq!(kept(&dir), 0);
    harness.finish();
}

#[test]
fn audio_saved_before_a_microphone_failure_is_used_for_the_retry() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.handle.open_saved(dir.clone());
    // 止めたときに、録音中に既定のマイクが替わったと分かった。
    harness
        .shared
        .fail_once("record.stop", ErrorKind::DeviceUnavailable);

    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);
    assert_eq!(kept(&dir), 0);
    harness.finish();
}

#[test]
fn cancelling_removes_the_saved_audio() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.handle.open_saved(dir.clone());
    harness.press();
    harness.expect(&[State::Recording]);
    wait_until("録音の置き場所ができる", || kept(&dir) == 1);
    harness.cancel();
    harness.expect(&[State::Idle]);
    assert_eq!(kept(&dir), 0);
    harness.finish();
}

#[test]
fn with_saving_off_nothing_is_written_but_the_retry_still_runs_from_memory() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("recordings");
    let mut settings = Settings::default();
    settings.config.record.save_audio = false;
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.handle.open_saved(dir.clone());
    harness.shared.fail_once("asr.local", ErrorKind::Timeout);

    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.pasted().len(), 1);
    assert_eq!(kept(&dir), 0);
    harness.finish();
}
