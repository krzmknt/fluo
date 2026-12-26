//! ホットキーの層。
//!
//! 設定の組合せの押した・離したを、押下式かトグル式かに従って開始・終了・取り消しの通知に
//! 変えて制御部へ送る。
//!
//! - 修飾キーと通常のキーの組合せ: OS に登録し、押した・離したの通知を受ける。
//!   OS への登録は global-hotkey に任せる。
//! - 修飾キーだけの組合せ(既定の Control と Option): OS に登録できないので、待ち受けが
//!   まわるたびに、押されている修飾キーと、通常のキーが押された回数を読んで見張る。
//!
//! - マウスのボタンの組合せ: OS に登録できないので、他のアプリへ届くボタンの押した・離したの
//!   写しを受け取って見張る([`mouse`])。
//!
//! どれも、アクセシビリティ権限も入力監視権限も要らない。
//!
//! - [`convert`]: 通知の変換。OS を使わない。
//! - [`chord`]: 修飾キーだけの組合せの見張り。OS を使わない。
//! - [`mouse`]: マウスのボタンの組合せの見張り。OS を使わない。
//! - [`keys`]: 通常のキーの名前と、macOS のキーの番号の対応。
//! - `keyboard`: 修飾キーと、通常のキーが押された回数を OS から読む。
//! - `mouse_monitor`: マウスのボタンの押した・離したの写しを OS から受け取る。
//! - `macos`: OS への登録。

pub mod capture;
pub mod chord;
pub mod convert;
#[cfg(target_os = "macos")]
mod keyboard;
pub mod keys;
#[cfg(target_os = "macos")]
mod macos;
pub mod mouse;
#[cfg(target_os = "macos")]
mod mouse_monitor;

use std::sync::Arc;
use std::time::{Duration, Instant};

use fluo_core::{
    log, Component, HotkeyCapture, HotkeyCombo, HotkeyLayer, HotkeyMode, LayerError, TriggerSink,
};

use capture::{InputSnapshot, Recorder};
use convert::{Converter, KeyEvent};

/// ホットキーの登録を待つ長さ。過ぎたら取り消しにする。
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(30);

/// ログに書く出どころの名前。
const LOG: &str = "hotkey";

/// ホットキーの層を作る。常駐アプリが起動時に、メインスレッドで 1 回呼ぶ。
/// 開始・終了の通知は `sink` へ送る。
pub fn create(sink: Arc<dyn TriggerSink>) -> Box<dyn HotkeyLayer> {
    #[cfg(target_os = "macos")]
    {
        Box::new(Hotkey::new(macos::MacBackend::new(), sink))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(Hotkey::new(Unsupported, sink))
    }
}

/// いまのキーボードの様子(押されている修飾キーと、通常のキーが押された回数の累計)。
/// 実機の確認用(`examples/probe.rs`)。読めない OS では `None`。
pub fn keyboard_snapshot() -> Option<chord::Snapshot> {
    #[cfg(target_os = "macos")]
    {
        Some(keyboard::snapshot())
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// OS への登録を受け持つ部分。テストでは代役に差し替える。
pub(crate) trait Backend {
    /// 組合せを登録する。呼ばれるとき、登録済みの組合せはない。
    /// 修飾キーだけの組合せは、OS に登録せずに見張りを始める。
    fn register(&mut self, combo: &HotkeyCombo) -> Result<(), LayerError>;

    /// 登録を外す。登録がなければ何もしない。
    fn unregister(&mut self);

    /// 届いている押した・離した・取り消しの通知を、届いた順に取り出す。
    fn poll(&mut self) -> Vec<KeyEvent>;

    /// ホットキーの登録を待っているあいだの、入力の様子を読む。
    fn input(&mut self) -> InputSnapshot;
}

#[cfg(not(target_os = "macos"))]
struct Unsupported;

#[cfg(not(target_os = "macos"))]
impl Backend for Unsupported {
    fn register(&mut self, _combo: &HotkeyCombo) -> Result<(), LayerError> {
        Err(LayerError::new(
            Component::Hotkey,
            fluo_core::ErrorKind::NotReady,
            "Hotkeys are not supported on this OS",
        ))
    }

    fn unregister(&mut self) {}

    fn poll(&mut self) -> Vec<KeyEvent> {
        Vec::new()
    }

    fn input(&mut self) -> InputSnapshot {
        InputSnapshot::default()
    }
}

/// 登録を待っているあいだの様子。
struct Capturing {
    recorder: Recorder,
    deadline: Instant,
}

pub(crate) struct Hotkey<B: Backend> {
    backend: B,
    sink: Arc<dyn TriggerSink>,
    converter: Converter,
    capturing: Option<Capturing>,
    captured: Option<HotkeyCapture>,
}

impl<B: Backend> Hotkey<B> {
    pub(crate) fn new(backend: B, sink: Arc<dyn TriggerSink>) -> Self {
        Hotkey {
            backend,
            sink,
            converter: Converter::new(HotkeyMode::default()),
            capturing: None,
            captured: None,
        }
    }

    /// 登録を待っているあいだの 1 回分。組合せが決まったら待つのをやめる。
    fn pump_capture(&mut self) {
        // 外した組合せの通知が残っていても、捨てる。
        let _ = self.backend.poll();
        let input = self.backend.input();
        let Some(capturing) = self.capturing.as_mut() else {
            return;
        };
        let outcome = match capturing.recorder.observe(input) {
            Some(outcome) => outcome,
            None if Instant::now() >= capturing.deadline => HotkeyCapture::TimedOut {
                anything_read: capturing.recorder.anything_read(),
            },
            None => return,
        };
        log::info(LOG, &format!("capture outcome={:?}", outcome));
        self.capturing = None;
        self.captured = Some(outcome);
    }

    /// 登録を外し、押下式で押されたままなら終了の通知を送る。
    fn drop_registration(&mut self) {
        // 外す前に届いていた通知は、いまの方式で処理しておく。
        self.pump();
        self.backend.unregister();
        if let Some(trigger) = self.converter.release() {
            self.sink.trigger(trigger);
        }
    }
}

impl<B: Backend> HotkeyLayer for Hotkey<B> {
    fn register(&mut self, combo: &HotkeyCombo, mode: HotkeyMode) -> Result<(), LayerError> {
        self.drop_registration();
        self.converter = if combo.is_modifier_only() {
            Converter::for_chord(mode)
        } else {
            Converter::new(mode)
        };
        let result = self.backend.register(combo).map_err(|error| {
            debug_assert_eq!(error.component, Component::Hotkey);
            log::warn(LOG, &format!("register failed keys={} {}", combo, error));
            error
        });
        if result.is_ok() {
            log::info(
                LOG,
                &format!("registered keys={} mode={}", combo, mode.as_str()),
            );
        }
        result
    }

    fn unregister(&mut self) {
        self.drop_registration();
    }

    fn start_capture(&mut self) {
        self.drop_registration();
        self.captured = None;
        self.capturing = Some(Capturing {
            recorder: Recorder::new(),
            deadline: Instant::now() + CAPTURE_TIMEOUT,
        });
        log::info(LOG, "capture started");
    }

    fn cancel_capture(&mut self) {
        if self.capturing.take().is_some() {
            log::info(LOG, "capture cancelled from the menu");
        }
    }

    fn take_capture(&mut self) -> Option<HotkeyCapture> {
        self.captured.take()
    }

    fn pump(&mut self) {
        if self.capturing.is_some() {
            self.pump_capture();
            return;
        }
        for event in self.backend.poll() {
            let trigger = self.converter.on_key(event, self.sink.state());
            // 押しても何も起きないときに、組合せが届いたかどうかを切り分けられるようにする。
            // 押しっぱなしの繰り返し(通知を送らない「押した」)は書かない。
            if trigger.is_some() || event != KeyEvent::Pressed {
                log::info(LOG, &format!("key={:?} trigger={:?}", event, trigger));
            }
            if let Some(trigger) = trigger {
                self.sink.trigger(trigger);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluo_core::{ErrorKind, State, Trigger};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// 代役の制御部。受け取った通知を覚え、開始で録音中、終了と取り消しで待機になる。
    struct FakeSink {
        triggers: Mutex<Vec<Trigger>>,
        state: Mutex<State>,
    }

    impl FakeSink {
        fn new() -> Arc<FakeSink> {
            Arc::new(FakeSink {
                triggers: Mutex::new(Vec::new()),
                state: Mutex::new(State::Idle),
            })
        }

        fn taken(&self) -> Vec<Trigger> {
            std::mem::take(&mut *self.triggers.lock().unwrap())
        }
    }

    impl TriggerSink for FakeSink {
        fn trigger(&self, trigger: Trigger) {
            self.triggers.lock().unwrap().push(trigger);
            *self.state.lock().unwrap() = match trigger {
                Trigger::Start => State::Recording,
                Trigger::Stop | Trigger::Cancel => State::Idle,
            };
        }

        fn state(&self) -> State {
            *self.state.lock().unwrap()
        }
    }

    /// 代役の OS。
    #[derive(Default)]
    struct Shared {
        registered: Option<String>,
        /// 登録と解除の記録。
        calls: Vec<String>,
        events: VecDeque<KeyEvent>,
        /// 重なる組合せ。
        taken: Option<String>,
        /// 登録を待っているあいだに読ませる入力の様子。尽きたら最後の様子のまま。
        inputs: VecDeque<InputSnapshot>,
        last_input: InputSnapshot,
    }

    struct FakeBackend(Arc<Mutex<Shared>>);

    impl Backend for FakeBackend {
        fn register(&mut self, combo: &HotkeyCombo) -> Result<(), LayerError> {
            let mut shared = self.0.lock().unwrap();
            assert!(shared.registered.is_none(), "外さずに登録した");
            let name = combo.to_string();
            if shared.taken.as_deref() == Some(name.as_str()) {
                shared.calls.push(format!("conflict {}", name));
                return Err(LayerError::new(
                    Component::Hotkey,
                    ErrorKind::Conflict,
                    "代役の重なり",
                ));
            }
            shared.calls.push(format!("register {}", name));
            shared.registered = Some(name);
            Ok(())
        }

        fn unregister(&mut self) {
            let mut shared = self.0.lock().unwrap();
            if let Some(name) = shared.registered.take() {
                shared.calls.push(format!("unregister {}", name));
            }
        }

        fn poll(&mut self) -> Vec<KeyEvent> {
            self.0.lock().unwrap().events.drain(..).collect()
        }

        fn input(&mut self) -> InputSnapshot {
            let mut shared = self.0.lock().unwrap();
            if let Some(next) = shared.inputs.pop_front() {
                shared.last_input = next;
            }
            // マウスのボタンの押した・離したは、1 回だけ届く。
            let input = shared.last_input.clone();
            shared.last_input.mouse.clear();
            input
        }
    }

    fn setup() -> (Hotkey<FakeBackend>, Arc<FakeSink>, Arc<Mutex<Shared>>) {
        let sink = FakeSink::new();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let hotkey = Hotkey::new(FakeBackend(Arc::clone(&shared)), sink.clone());
        (hotkey, sink, shared)
    }

    fn push(shared: &Arc<Mutex<Shared>>, events: &[KeyEvent]) {
        shared.lock().unwrap().events.extend(events.iter().copied());
    }

    /// 修飾キーと通常のキーの組合せ。
    fn key_combo() -> HotkeyCombo {
        HotkeyCombo::parse("ctrl+alt+space").unwrap()
    }

    #[test]
    fn modifier_only_hold_cancels_on_another_shortcut() {
        let (mut hotkey, sink, shared) = setup();
        hotkey
            .register(&HotkeyCombo::default(), HotkeyMode::Hold)
            .unwrap();
        assert_eq!(
            shared.lock().unwrap().registered.as_deref(),
            Some("ctrl+alt")
        );
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Released]);
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Start, Trigger::Stop]);
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Cancelled]);
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Start, Trigger::Cancel]);
    }

    #[test]
    fn modifier_only_toggle_switches_on_release_and_cancels_on_another_shortcut() {
        let (mut hotkey, sink, shared) = setup();
        hotkey
            .register(&HotkeyCombo::default(), HotkeyMode::Toggle)
            .unwrap();
        // 待機中の他のショートカットは、何も送らない。
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Cancelled]);
        hotkey.pump();
        assert!(sink.taken().is_empty());
        push(&shared, &[KeyEvent::Pressed]);
        hotkey.pump();
        assert!(sink.taken().is_empty());
        push(&shared, &[KeyEvent::Released]);
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Start]);
        // 録音中の他のショートカットは、録音を取り消す。
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Cancelled]);
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Cancel]);
        push(
            &shared,
            &[
                KeyEvent::Pressed,
                KeyEvent::Released,
                KeyEvent::Pressed,
                KeyEvent::Released,
            ],
        );
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Start, Trigger::Stop]);
    }

    #[test]
    fn hold_mode_sends_start_and_stop_and_ignores_repeats() {
        let (mut hotkey, sink, shared) = setup();
        hotkey.register(&key_combo(), HotkeyMode::Hold).unwrap();
        push(
            &shared,
            &[KeyEvent::Pressed, KeyEvent::Pressed, KeyEvent::Pressed],
        );
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Start]);
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Released]);
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Stop]);
        hotkey.pump();
        assert!(sink.taken().is_empty());
    }

    #[test]
    fn toggle_mode_alternates_per_press() {
        let (mut hotkey, sink, shared) = setup();
        hotkey.register(&key_combo(), HotkeyMode::Toggle).unwrap();
        push(
            &shared,
            &[KeyEvent::Pressed, KeyEvent::Pressed, KeyEvent::Released],
        );
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Start]);
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Released]);
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Stop]);
    }

    #[test]
    fn conflict_is_returned_and_nothing_stays_registered() {
        let (mut hotkey, _sink, shared) = setup();
        hotkey.register(&key_combo(), HotkeyMode::Hold).unwrap();
        let other = HotkeyCombo::parse("cmd+space").unwrap();
        shared.lock().unwrap().taken = Some(other.to_string());
        let error = hotkey.register(&other, HotkeyMode::Hold).unwrap_err();
        assert_eq!(error.component, Component::Hotkey);
        assert_eq!(error.kind, ErrorKind::Conflict);
        let shared = shared.lock().unwrap();
        assert_eq!(shared.registered, None);
        assert_eq!(
            shared.calls,
            vec![
                "register ctrl+alt+space",
                "unregister ctrl+alt+space",
                "conflict cmd+space"
            ]
        );
    }

    #[test]
    fn registering_again_replaces_the_combo_and_the_mode() {
        let (mut hotkey, sink, shared) = setup();
        hotkey
            .register(&HotkeyCombo::default(), HotkeyMode::Hold)
            .unwrap();
        let other = HotkeyCombo::parse("ctrl+shift+f5").unwrap();
        hotkey.register(&other, HotkeyMode::Toggle).unwrap();
        assert_eq!(
            shared.lock().unwrap().registered.as_deref(),
            Some("ctrl+shift+f5")
        );
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Released]);
        hotkey.pump();
        // トグル式なので、離しても終了は送らない。
        assert_eq!(sink.taken(), vec![Trigger::Start]);
    }

    #[test]
    fn registering_again_while_held_stops_the_recording() {
        let (mut hotkey, sink, shared) = setup();
        hotkey
            .register(&HotkeyCombo::default(), HotkeyMode::Hold)
            .unwrap();
        push(&shared, &[KeyEvent::Pressed]);
        hotkey
            .register(&HotkeyCombo::default(), HotkeyMode::Toggle)
            .unwrap();
        assert_eq!(sink.taken(), vec![Trigger::Start, Trigger::Stop]);
    }

    #[test]
    fn unregister_removes_the_registration() {
        let (mut hotkey, sink, shared) = setup();
        hotkey
            .register(&HotkeyCombo::default(), HotkeyMode::Hold)
            .unwrap();
        hotkey.unregister();
        hotkey.unregister();
        assert_eq!(shared.lock().unwrap().registered, None);
        assert!(sink.taken().is_empty());
    }

    /// ボタン `button` を押した(0 なら何もなし)入力の様子。
    fn input(button: u8) -> InputSnapshot {
        let mouse = (button != 0)
            .then_some(mouse::MouseEvent {
                button,
                pressed: true,
                modifiers: 0,
            })
            .into_iter()
            .collect();
        InputSnapshot {
            mouse,
            ..InputSnapshot::default()
        }
    }

    #[test]
    fn capture_unregisters_and_returns_the_pressed_button() {
        let (mut hotkey, sink, shared) = setup();
        hotkey
            .register(&HotkeyCombo::default(), HotkeyMode::Hold)
            .unwrap();
        hotkey.start_capture();
        assert_eq!(shared.lock().unwrap().registered, None);
        shared
            .lock()
            .unwrap()
            .inputs
            .extend([input(1), input(0), input(4)]);
        // 登録を待っているあいだの押した・離したは、録音を始めない。
        push(&shared, &[KeyEvent::Pressed]);
        hotkey.pump();
        hotkey.pump();
        assert_eq!(hotkey.take_capture(), None);
        hotkey.pump();
        assert_eq!(
            hotkey.take_capture(),
            Some(HotkeyCapture::Recorded(
                HotkeyCombo::parse("mouse4").unwrap()
            ))
        );
        assert_eq!(hotkey.take_capture(), None);
        assert!(sink.taken().is_empty());
        // 待つのをやめた後は、ふだんどおり通知を処理する。
        hotkey
            .register(&HotkeyCombo::parse("mouse4").unwrap(), HotkeyMode::Toggle)
            .unwrap();
        push(&shared, &[KeyEvent::Pressed, KeyEvent::Released]);
        hotkey.pump();
        assert_eq!(sink.taken(), vec![Trigger::Start]);
    }

    #[test]
    fn a_cancelled_capture_returns_nothing() {
        let (mut hotkey, _sink, shared) = setup();
        hotkey.start_capture();
        hotkey.cancel_capture();
        shared.lock().unwrap().inputs.extend([input(0), input(5)]);
        hotkey.pump();
        hotkey.pump();
        assert_eq!(hotkey.take_capture(), None);
    }

    #[test]
    fn a_timed_out_capture_tells_whether_anything_was_read() {
        let (mut hotkey, _sink, shared) = setup();
        hotkey.start_capture();
        hotkey.pump();
        hotkey.capturing.as_mut().unwrap().deadline = Instant::now();
        hotkey.pump();
        assert_eq!(
            hotkey.take_capture(),
            Some(HotkeyCapture::TimedOut {
                anything_read: false
            })
        );
        // 左クリックだけを読んだときは、読めたことを伝える。
        hotkey.start_capture();
        shared.lock().unwrap().inputs.extend([input(0), input(1)]);
        hotkey.pump();
        hotkey.pump();
        hotkey.capturing.as_mut().unwrap().deadline = Instant::now();
        hotkey.pump();
        assert_eq!(
            hotkey.take_capture(),
            Some(HotkeyCapture::TimedOut {
                anything_read: true
            })
        );
    }
}
