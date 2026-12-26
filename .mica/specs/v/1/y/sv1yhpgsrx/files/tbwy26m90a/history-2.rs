//! 履歴: 貼り付けの層へ渡した整形済みテキストを残し、選ばれたらクリップボードへ置く。

mod common;

use std::time::{Duration, Instant};

use common::{Harness, quick};
use fluo_core::{ErrorKind, HistoryOutcome, Preview, Settings, State};

/// 条件が満たされるまで待つ(上限 5 秒)。
fn wait_until(what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < until, "{} にならない", what);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn pasted_text_is_kept_newest_first() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.speak(&[State::Processing, State::Idle]);
    harness.shared.set_no_text_field(true);
    harness.speak(&[State::Processing, State::Idle]);

    let history = harness.shared.history();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].outcome, HistoryOutcome::Copied);
    assert_eq!(history[1].outcome, HistoryOutcome::Pasted);
    assert_eq!(history[1].text, harness.shared.pasted()[0]);
}

#[test]
fn text_that_could_not_be_pasted_is_kept() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_leave_on_clipboard(true);
    harness.speak(&[State::Processing, State::Idle]);
    harness.shared.set_leave_on_clipboard(false);
    harness.shared.fail("paste", ErrorKind::Internal);
    harness.speak(&[State::Processing, State::Error, State::Idle]);

    let outcomes: Vec<_> = harness
        .shared
        .history()
        .iter()
        .map(|entry| entry.outcome)
        .collect();
    assert_eq!(
        outcomes,
        vec![HistoryOutcome::Failed, HistoryOutcome::LeftOnClipboard]
    );
}

#[test]
fn password_fields_are_not_kept() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.shared.set_protected(true);
    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.count("paste"), 1);
    assert!(harness.shared.history().is_empty());
}

#[test]
fn nothing_is_kept_while_off_and_turning_it_off_clears() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.speak(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.history().len(), 1);

    let mut off = Settings::default();
    off.config.history.enabled = false;
    harness.handle.update_settings(off, Vec::new());
    harness.expect(&[State::Idle]);
    assert!(harness.shared.history().is_empty());

    harness.speak(&[State::Processing, State::Idle]);
    assert!(harness.shared.history().is_empty());
}

#[test]
fn a_chosen_entry_goes_to_the_clipboard_with_the_copy_notice() {
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.speak(&[State::Processing, State::Idle]);
    let entry = harness.shared.history()[0].clone();

    harness.handle.copy_history(entry.at_ms);
    wait_until("コピー", || !harness.shared.copied().is_empty());
    assert_eq!(harness.shared.copied(), vec![entry.text]);
    wait_until("コピーの知らせ", || {
        harness.shared.previews().contains(&Preview::Copied)
    });

    // ない印は何もしない。
    harness.handle.copy_history(entry.at_ms + 999_999);
    harness.handle.clear_history();
    wait_until("全消去", || harness.shared.history().is_empty());
    assert_eq!(harness.shared.copied().len(), 1);
}

#[test]
fn the_history_file_is_read_written_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(fluo_core::history::HISTORY_FILE_NAME);

    let harness = Harness::start_with(Settings::default(), Vec::new(), quick());
    harness.expect(&[State::Idle]);
    harness.handle.open_history(path.clone());
    harness.speak(&[State::Processing, State::Idle]);
    assert!(path.exists());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(&harness.shared.pasted()[0]));
    harness.finish();

    // 起動し直しても残っている。
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.handle.open_history(path.clone());
    wait_until("読み込み", || harness.shared.history().len() == 1);
    harness.handle.clear_history();
    wait_until("全消去", || !path.exists());
}
