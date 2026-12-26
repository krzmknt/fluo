//! 代役の層を使い、録音中の途中の音声認識と、途中経過の表示へ送るものを確かめる。

mod common;

use std::thread;
use std::time::{Duration, Instant};

use common::{quick, Harness, LOCAL_RAW};
use fluo_core::{Preview, Settings, State};

fn recording(fixed: &str, tail: &str) -> Preview {
    Preview::Recording {
        fixed: fixed.to_string(),
        tail: tail.to_string(),
    }
}

/// 途中の音声認識が `count` 回呼ばれるまで待つ。
fn wait_for_partials(harness: &Harness, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.shared.count("asr.partial") < count {
        assert!(Instant::now() < deadline, "途中の音声認識が回らない");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn shows_fixed_and_tail_then_processing_then_hides_after_paste() {
    let harness = Harness::start();
    harness.shared.script_partials(&[
        Some("明日の"),
        Some("明日の会議、"),
        Some("明日の会議、15 時から"),
    ]);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    let started = Instant::now();
    wait_for_partials(&harness, 3);
    // 最初の回は録音を始めて 0.5 秒の後、その後は前の回が終わってから 0.25 秒以上あける。
    assert!(started.elapsed() >= Duration::from_millis(950));
    // 3 回目の結果が送られるのを待ってから、録音を終える。
    thread::sleep(Duration::from_millis(100));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);

    assert_eq!(
        harness.shared.previews(),
        vec![
            recording("", ""),
            recording("", "明日の"),
            recording("明日の", "会議、"),
            recording("明日の会議", "、15 時から"),
            Preview::Processing,
            Preview::Hidden,
        ]
    );
    // 録音を終えた後の流れは今と同じ。
    assert_eq!(
        harness.shared.pasted(),
        vec![format!("{}|rules|llm.local", LOCAL_RAW)]
    );
    let calls = harness.shared.calls();
    let stop = calls.iter().position(|c| c == "record.stop").unwrap();
    assert_eq!(
        &calls[stop..],
        &["record.stop", "asr.local", "rules", "llm.local", "paste"]
    );
    harness.finish();
}

#[test]
fn the_stop_notice_stops_a_running_partial_at_once() {
    let harness = Harness::start();
    harness.shared.script_partials(&[Some("途中")]);
    harness.shared.hold_partials(Duration::from_secs(8));
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    wait_for_partials(&harness, 1);

    let released = Instant::now();
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);
    assert!(
        released.elapsed() < Duration::from_secs(2),
        "止めるのに {:?} かかった",
        released.elapsed()
    );
    assert_eq!(harness.shared.partial_aborted(), 1);
    assert_eq!(harness.shared.pasted().len(), 1);
    assert_eq!(
        harness.shared.previews(),
        vec![recording("", ""), Preview::Processing, Preview::Hidden]
    );
    harness.finish();
}

#[test]
fn the_cancel_notice_stops_a_running_partial_and_hides_the_preview() {
    let harness = Harness::start();
    harness.shared.script_partials(&[Some("途中")]);
    harness.shared.hold_partials(Duration::from_secs(8));
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    wait_for_partials(&harness, 1);

    harness.cancel();
    harness.expect(&[State::Idle]);
    assert_eq!(harness.shared.partial_aborted(), 1);
    assert!(harness.shared.pasted().is_empty());
    assert_eq!(
        harness.shared.previews(),
        vec![recording("", ""), Preview::Hidden]
    );
    harness.finish();
}

#[test]
fn failed_partials_are_dropped_without_an_error() {
    let harness = Harness::start();
    harness.shared.script_partials(&[None, Some("はい")]);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    wait_for_partials(&harness, 2);
    thread::sleep(Duration::from_millis(100));
    harness.release();
    let seen = harness.expect(&[State::Processing, State::Idle]);

    assert!(seen.iter().all(|status| status.last_error.is_none()));
    assert_eq!(
        harness.shared.previews(),
        vec![
            recording("", ""),
            recording("", "はい"),
            Preview::Processing,
            Preview::Hidden
        ]
    );
    harness.finish();
}

#[test]
fn the_setting_turns_the_preview_off() {
    let mut settings = Settings::default();
    settings.config.preview.enabled = false;
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.shared.script_partials(&[Some("途中")]);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    thread::sleep(Duration::from_millis(1300));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);

    assert!(harness.shared.previews().is_empty());
    assert_eq!(harness.shared.count("asr.partial"), 0);
    assert_eq!(harness.shared.pasted().len(), 1);
    harness.finish();
}

#[test]
fn no_preview_without_partial_speech_recognition() {
    // 音声認識がクラウド実行で、ローカル実行の音声認識モデルが端末にないときなど。
    let harness = Harness::start();
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    thread::sleep(Duration::from_millis(1300));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);

    assert!(harness.shared.previews().is_empty());
    assert_eq!(harness.shared.count("record.peek"), 0);
    harness.finish();
}

#[test]
fn processing_turns_into_the_copied_notice_without_a_text_field() {
    let harness = Harness::start();
    harness.shared.script_partials(&[Some("明日の")]);
    harness.shared.set_no_text_field(true);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    wait_for_partials(&harness, 1);
    thread::sleep(Duration::from_millis(100));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);

    assert_eq!(
        harness.shared.previews(),
        vec![
            recording("", ""),
            recording("", "明日の"),
            Preview::Processing,
            Preview::Copied,
        ]
    );
    harness.finish();
}

#[test]
fn the_copied_notice_shows_even_with_the_preview_off() {
    let mut settings = Settings::default();
    settings.config.preview.enabled = false;
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.shared.set_no_text_field(true);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    thread::sleep(Duration::from_millis(1300));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);
    assert_eq!(harness.shared.previews(), vec![Preview::Copied]);

    // 次の録音を始めたら、残っているコピーの知らせを消す。
    harness.shared.set_no_text_field(false);
    harness.press();
    harness.expect(&[State::Recording]);
    thread::sleep(Duration::from_millis(1300));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);
    assert_eq!(
        harness.shared.previews(),
        vec![Preview::Copied, Preview::Hidden]
    );
    harness.finish();
}

#[test]
fn no_speech_shakes_the_preview_without_processing() {
    let harness = Harness::start();
    harness.shared.script_partials(&[Some("途中")]);
    harness.shared.set_no_speech(true);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    wait_for_partials(&harness, 1);
    thread::sleep(Duration::from_millis(100));
    harness.release();
    let seen = harness.expect(&[State::Processing, State::Idle]);

    // 「Processing」は出さず、震わせて消す合図だけを送る。
    assert_eq!(
        harness.shared.previews(),
        vec![recording("", ""), recording("", "途中"), Preview::Nothing]
    );
    assert!(seen.iter().all(|status| status.last_error.is_none()));
    harness.finish();
}

#[test]
fn no_words_recognized_shakes_the_preview_after_processing() {
    let harness = Harness::start();
    harness.shared.script_partials(&[Some("途中")]);
    harness.shared.set_blank_raw(true);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    wait_for_partials(&harness, 1);
    thread::sleep(Duration::from_millis(100));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);

    assert_eq!(
        harness.shared.previews(),
        vec![
            recording("", ""),
            recording("", "途中"),
            Preview::Processing,
            Preview::Nothing
        ]
    );
    harness.finish();
}

#[test]
fn no_speech_shows_nothing_with_the_preview_off() {
    let mut settings = Settings::default();
    settings.config.preview.enabled = false;
    let harness = Harness::start_with(settings, Vec::new(), quick());
    harness.shared.script_partials(&[Some("途中")]);
    harness.shared.set_no_speech(true);
    harness.expect(&[State::Idle]);
    harness.press();
    harness.expect(&[State::Recording]);
    thread::sleep(Duration::from_millis(300));
    harness.release();
    harness.expect(&[State::Processing, State::Idle]);

    assert!(harness.shared.previews().is_empty());
    harness.finish();
}
