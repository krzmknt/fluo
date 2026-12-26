//! メニューバー表示から始めたホットキーの登録で、押された組合せを読み取る。OS を使わない。
//!
//! 登録を待っているあいだだけ、待ち受けがまわるたびに、押されている修飾キーと通常のキーを
//! 読み、前回の読み取りから届いたマウスのボタンの押した・離した([`MouseEvent`])と合わせて
//! ([`InputSnapshot`])、前回との違いから組合せを決める。
//!
//! - 修飾キーと通常のキー: 修飾キーを押したまま通常のキーが押された時点で決まる。
//! - マウスのボタン: ボタンが押された時点で、そのボタンを押したときの修飾キーと合わせて
//!   決まる。左クリックと右クリックは、修飾キーなしでは決めない(読み流す)。
//! - 修飾キーだけ: 2 つ以上の修飾キーを押して、通常のキーもボタンも押さずに全部離した時点で、
//!   そのあいだに押された修飾キーの全部で決まる。修飾キー 1 つだけなら決めない。
//! - 修飾キーなしで Escape を押すと、取り消しになる。修飾キーなしのほかの通常のキーは読み流す。
//!
//! 登録を始めたときに押されていたキーは、押したにしない。
//!
//! 組合せにならない入力(左クリックだけ、修飾キー 1 つだけ、修飾キーなしの通常のキー)を
//! 読んだかを覚えておく([`Recorder::anything_read`])。時間切れのときに、何も読めなかったのか
//! (マウスの専用ソフトの横取りなど)、使えない入力だったのかを利用者へ伝えるのに使う。

use fluo_core::{HotkeyCapture, HotkeyCombo};

use crate::chord::{ALT, CMD, CTRL, SHIFT};
use crate::keys;
use crate::mouse::MouseEvent;

/// ある時点の入力の様子。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputSnapshot {
    /// 押されている修飾キー。
    pub modifiers: u8,
    /// 押されている通常のキー(macOS のキーの番号)。[`keys`] が名前を知っているキーだけ。
    pub keys: Vec<u16>,
    /// 通常のキーが押された回数の累計。名前を知らないキーが押されたことを知るのに使う。
    pub key_downs: u32,
    /// 前回の読み取りから届いた、マウスのボタンの押した・離した(届いた順)。
    pub mouse: Vec<MouseEvent>,
}

/// 押された組合せを読み取る。
#[derive(Debug, Default)]
pub struct Recorder {
    previous: Option<InputSnapshot>,
    /// 組合せにならない入力を読んだか。
    anything_read: bool,
    /// 修飾キーの押し始めを見たか(登録を始める前から押されていた修飾キーは読まない)。
    tracking: bool,
    /// 修飾キーを押し始めてから押された修飾キーの全部。
    peak: u8,
    /// 修飾キーを押し始めてから、修飾キーだけの組合せにならない操作(知らないキー)があったか。
    spoiled: bool,
}

const ESCAPE: u16 = 53;

fn combo(modifiers: u8) -> HotkeyCombo {
    HotkeyCombo {
        ctrl: modifiers & CTRL != 0,
        alt: modifiers & ALT != 0,
        shift: modifiers & SHIFT != 0,
        cmd: modifiers & CMD != 0,
        key: "",
        button: None,
    }
}

impl Recorder {
    pub fn new() -> Self {
        Recorder::default()
    }

    /// 登録を始めてから、組合せにならない入力を読んだか。
    pub fn anything_read(&self) -> bool {
        self.anything_read
    }

    /// いまの様子を受け取り、組合せが決まった(または取り消した)ら返す。
    pub fn observe(&mut self, now: InputSnapshot) -> Option<HotkeyCapture> {
        // マウスのボタン。押したの通知なので、最初の読み取りで届いたものも使う
        // (項目を選んだクリックは自分のアプリへのものなので、写しは届かない)。
        for event in now.mouse.iter().filter(|event| event.pressed) {
            if event.button <= 2 && event.modifiers == 0 {
                // 左クリックと右クリックは、単独では登録しない。
                self.anything_read = true;
                continue;
            }
            let mut combo = combo(event.modifiers);
            combo.button = Some(event.button);
            self.previous = Some(now);
            return Some(HotkeyCapture::Recorded(combo));
        }

        let previous = self.previous.replace(now.clone())?;
        if now.modifiers != 0 || now.key_downs != previous.key_downs {
            self.anything_read = true;
        }

        // 通常のキー。
        let new_keys: Vec<u16> = now
            .keys
            .iter()
            .copied()
            .filter(|code| !previous.keys.contains(code))
            .collect();
        if let Some(&code) = new_keys.first() {
            if now.modifiers == 0 {
                if code == ESCAPE {
                    return Some(HotkeyCapture::Cancelled);
                }
            } else if let Some(name) = keys::key_name(code) {
                let mut combo = combo(now.modifiers);
                combo.key = name;
                return Some(HotkeyCapture::Recorded(combo));
            }
        } else if now.key_downs != previous.key_downs && now.modifiers != 0 {
            // 名前を知らないキー(または読み取る前に離されたキー)。
            self.spoiled = true;
        }

        // 修飾キーだけ。
        if now.modifiers != 0 {
            if previous.modifiers == 0 {
                self.tracking = true;
                self.peak = 0;
                self.spoiled = false;
            }
            self.peak |= now.modifiers;
        } else if previous.modifiers != 0 {
            let tracking = std::mem::take(&mut self.tracking);
            let peak = std::mem::take(&mut self.peak);
            let spoiled = std::mem::take(&mut self.spoiled);
            if tracking && !spoiled && peak.count_ones() >= 2 {
                return Some(HotkeyCapture::Recorded(combo(peak)));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(modifiers: u8, keys: &[u16], key_downs: u32, mouse: &[MouseEvent]) -> InputSnapshot {
        InputSnapshot {
            modifiers,
            keys: keys.to_vec(),
            key_downs,
            mouse: mouse.to_vec(),
        }
    }

    fn press(button: u8, modifiers: u8) -> MouseEvent {
        MouseEvent {
            button,
            pressed: true,
            modifiers,
        }
    }

    fn release(button: u8) -> MouseEvent {
        MouseEvent {
            button,
            pressed: false,
            modifiers: 0,
        }
    }

    const NONE: &[MouseEvent] = &[];

    fn recorder() -> Recorder {
        let mut recorder = Recorder::new();
        assert_eq!(recorder.observe(at(0, &[], 0, NONE)), None);
        assert!(!recorder.anything_read());
        recorder
    }

    fn recorded(capture: Option<HotkeyCapture>) -> String {
        match capture {
            Some(HotkeyCapture::Recorded(combo)) => combo.to_string(),
            other => panic!("組合せが決まっていない: {:?}", other),
        }
    }

    #[test]
    fn modifiers_and_a_key() {
        let mut r = recorder();
        assert_eq!(r.observe(at(CTRL, &[], 0, NONE)), None);
        assert_eq!(r.observe(at(CTRL | ALT, &[], 0, NONE)), None);
        assert_eq!(
            recorded(r.observe(at(CTRL | ALT, &[49], 1, NONE))),
            "ctrl+alt+space"
        );
    }

    #[test]
    fn modifiers_only_are_recorded_when_all_are_released() {
        let mut r = recorder();
        assert_eq!(r.observe(at(CTRL, &[], 0, NONE)), None);
        assert_eq!(r.observe(at(CTRL | ALT | CMD, &[], 0, NONE)), None);
        assert_eq!(r.observe(at(ALT, &[], 0, NONE)), None);
        assert_eq!(recorded(r.observe(at(0, &[], 0, NONE))), "ctrl+alt+cmd");
    }

    #[test]
    fn a_single_modifier_is_not_recorded() {
        let mut r = recorder();
        assert_eq!(r.observe(at(SHIFT, &[], 0, NONE)), None);
        assert_eq!(r.observe(at(0, &[], 0, NONE)), None);
        assert!(r.anything_read());
        // その後の組合せは読める。
        assert_eq!(r.observe(at(CTRL, &[], 0, NONE)), None);
        assert_eq!(r.observe(at(CTRL | SHIFT, &[], 0, NONE)), None);
        assert_eq!(recorded(r.observe(at(0, &[], 0, NONE))), "ctrl+shift");
    }

    #[test]
    fn an_unknown_key_spoils_a_modifier_only_combo() {
        let mut r = recorder();
        assert_eq!(r.observe(at(CTRL | ALT, &[], 0, NONE)), None);
        assert_eq!(r.observe(at(CTRL | ALT, &[], 1, NONE)), None);
        assert_eq!(r.observe(at(0, &[], 1, NONE)), None);
    }

    #[test]
    fn mouse_buttons_with_and_without_modifiers() {
        let mut r = recorder();
        assert_eq!(recorded(r.observe(at(0, &[], 0, &[press(4, 0)]))), "mouse4");
        let mut r = recorder();
        assert_eq!(
            recorded(r.observe(at(0, &[], 0, &[press(3, CTRL), release(3)]))),
            "ctrl+mouse3"
        );
        // 修飾キーを押してからボタンを押したときは、修飾キーだけの組合せにしない。
        let mut r = recorder();
        assert_eq!(r.observe(at(CMD, &[], 0, NONE)), None);
        assert_eq!(
            recorded(r.observe(at(CMD, &[], 0, &[press(1, CMD)]))),
            "cmd+mouse1"
        );
    }

    #[test]
    fn a_button_pressed_before_the_first_read_is_recorded() {
        // 専用ソフトが押したと離したを続けて送り、最初の読み取りまでに届いた場合。
        let mut r = Recorder::new();
        assert_eq!(
            recorded(r.observe(at(0, &[], 0, &[press(6, 0), release(6)]))),
            "mouse6"
        );
    }

    #[test]
    fn left_and_right_clicks_alone_are_ignored() {
        let mut r = recorder();
        assert_eq!(r.observe(at(0, &[], 0, &[press(1, 0), release(1)])), None);
        assert!(r.anything_read());
        assert_eq!(r.observe(at(0, &[], 0, &[press(2, 0)])), None);
        assert_eq!(
            recorded(r.observe(at(0, &[], 0, &[release(2), press(5, 0)]))),
            "mouse5"
        );
    }

    #[test]
    fn escape_cancels_and_other_keys_alone_are_ignored() {
        let mut r = recorder();
        assert_eq!(r.observe(at(0, &[0], 1, NONE)), None);
        assert!(r.anything_read());
        assert_eq!(r.observe(at(0, &[], 1, NONE)), None);
        assert_eq!(
            r.observe(at(0, &[53], 2, NONE)),
            Some(HotkeyCapture::Cancelled)
        );
    }

    #[test]
    fn nothing_read_stays_false_while_nothing_is_pressed() {
        let mut r = recorder();
        for _ in 0..3 {
            assert_eq!(r.observe(at(0, &[], 0, NONE)), None);
        }
        assert!(!r.anything_read());
    }

    #[test]
    fn things_held_when_the_capture_starts_are_not_recorded() {
        let mut r = Recorder::new();
        assert_eq!(r.observe(at(CTRL | ALT, &[49], 5, NONE)), None);
        assert_eq!(r.observe(at(CTRL | ALT, &[49], 5, NONE)), None);
        // 離しても、押し始めを見ていない修飾キーだけの組合せは決めない。
        assert_eq!(r.observe(at(0, &[], 5, NONE)), None);
    }
}
