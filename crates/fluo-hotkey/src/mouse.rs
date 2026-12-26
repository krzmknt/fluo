//! マウスのボタンの組合せの見張り。OS を使わない。
//!
//! マウスのボタンは OS のホットキー登録の API に登録できない。そこで、他のアプリへ届く
//! マウスのボタンの押した・離したを OS から写しで受け取り([`MouseEvent`]、macOS では
//! `mouse_monitor`)、組合せのボタンの押した・離したの通知に変える。写しを受け取るだけで
//! 横取りはしない。マウスの操作の写しは、アクセシビリティ権限も入力監視権限も要らない。
//!
//! - 押した: 組合せのボタンが押され、そのとき修飾キーがちょうど組合せどおり。
//! - 離した: 押したにしたボタンが離された(修飾キーは問わない)。
//!
//! ボタンの状態を一定の間隔で読む方式はやめた。Logi Options+ などの専用ソフトが作り直して
//! 送るボタンの操作は、状態にも押された回数にも確実には現れないためである。

use fluo_core::HotkeyCombo;

use crate::chord::modifiers_of;
use crate::convert::KeyEvent;

/// マウスのボタンの押した・離したの 1 件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    /// ボタンの番号。1 が左、2 が右、3 が中央、4 以降が横のボタンなど。
    pub button: u8,
    /// 押したなら真、離したなら偽。
    pub pressed: bool,
    /// そのときに押されていた修飾キー([`crate::chord::CTRL`] などの和)。
    pub modifiers: u8,
}

/// マウスのボタンの組合せ 1 つを見張る。
#[derive(Debug)]
pub struct MouseWatcher {
    want: u8,
    button: u8,
    /// 押したにして、まだ離していないか。
    down: bool,
}

impl MouseWatcher {
    pub fn new(combo: &HotkeyCombo) -> Self {
        debug_assert!(combo.is_mouse());
        MouseWatcher {
            want: modifiers_of(combo),
            button: combo.button.unwrap_or(0),
            down: false,
        }
    }

    /// 届いた押した・離したを、届いた順に受け取り、通知を返す。登録のときに押されていた
    /// ボタンは、押したが届いていないので、離しても通知しない。
    pub fn observe(&mut self, events: &[MouseEvent]) -> Vec<KeyEvent> {
        let mut found = Vec::new();
        for event in events.iter().filter(|event| event.button == self.button) {
            if event.pressed {
                if !self.down && event.modifiers == self.want {
                    self.down = true;
                    found.push(KeyEvent::Pressed);
                }
            } else if self.down {
                self.down = false;
                found.push(KeyEvent::Released);
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chord::{CTRL, SHIFT};

    fn down(button: u8, modifiers: u8) -> MouseEvent {
        MouseEvent {
            button,
            pressed: true,
            modifiers,
        }
    }

    fn up(button: u8) -> MouseEvent {
        MouseEvent {
            button,
            pressed: false,
            modifiers: 0,
        }
    }

    fn watcher(keys: &str) -> MouseWatcher {
        MouseWatcher::new(&HotkeyCombo::parse(keys).unwrap())
    }

    #[test]
    fn press_and_release() {
        let mut watcher = watcher("mouse4");
        assert_eq!(watcher.observe(&[down(4, 0)]), vec![KeyEvent::Pressed]);
        assert!(watcher.observe(&[]).is_empty());
        assert_eq!(watcher.observe(&[up(4)]), vec![KeyEvent::Released]);
        assert!(watcher.observe(&[]).is_empty());
    }

    #[test]
    fn a_press_and_release_between_two_reads_are_both_reported() {
        // 専用ソフトが押したと離したを続けて送る場合も、取りこぼさない。
        let mut watcher = watcher("mouse5");
        assert_eq!(
            watcher.observe(&[down(5, 0), up(5)]),
            vec![KeyEvent::Pressed, KeyEvent::Released]
        );
    }

    #[test]
    fn other_buttons_are_ignored() {
        let mut watcher = watcher("mouse4");
        assert!(watcher
            .observe(&[down(1, 0), up(1), down(5, 0), up(5)])
            .is_empty());
    }

    #[test]
    fn modifiers_must_match_when_pressed_but_not_when_released() {
        let mut watcher = watcher("ctrl+mouse4");
        // 修飾キーなし、多すぎるときは押したにしない。
        assert!(watcher.observe(&[down(4, 0), up(4)]).is_empty());
        assert!(watcher.observe(&[down(4, CTRL | SHIFT), up(4)]).is_empty());
        assert_eq!(watcher.observe(&[down(4, CTRL)]), vec![KeyEvent::Pressed]);
        // 押したまま Control を離しても、ボタンを離すまで続く。
        assert_eq!(watcher.observe(&[up(4)]), vec![KeyEvent::Released]);
    }

    #[test]
    fn a_button_held_at_registration_is_not_a_press() {
        let mut watcher = watcher("mouse4");
        assert!(watcher.observe(&[up(4)]).is_empty());
        assert_eq!(watcher.observe(&[down(4, 0)]), vec![KeyEvent::Pressed]);
    }
}
