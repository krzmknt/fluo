//! 修飾キーだけの組合せの見張り。OS を使わない。
//!
//! 修飾キーだけの組合せは OS のホットキー登録の API に登録できない。そこで、待ち受けが
//! まわるたびに「いま押されている修飾キー」と「通常のキーが押された回数」を読み([`Snapshot`])、
//! 前回との違いから、押した・離した・取り消しの通知を作る。
//!
//! - 押した: 修飾キーが、組合せより少ない状態から、ちょうど組合せどおりになった。
//!   同じ回に通常のキーも押されていたときは、他のショートカットとみなして扱わない。
//! - 取り消し: 組合せを押したまま、通常のキーが押されたか、組合せにない修飾キーが足された
//!   (他のショートカットだった)。
//! - 離した: 取り消しにならないまま、組合せの修飾キーのどれかが離された。
//!
//! 取り消しの後や、組合せより多い修飾キーから減って組合せどおりになったときは、
//! 組合せの修飾キーをいったん離すまで「押した」にしない。

use fluo_core::HotkeyCombo;

use crate::convert::KeyEvent;

/// Control の印。
pub const CTRL: u8 = 1;
/// Option の印。
pub const ALT: u8 = 1 << 1;
/// Shift の印。
pub const SHIFT: u8 = 1 << 2;
/// Command の印。
pub const CMD: u8 = 1 << 3;

/// ある時点のキーボードの様子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Snapshot {
    /// 押されている修飾キー([`CTRL`]、[`ALT`]、[`SHIFT`]、[`CMD`] の和)。
    pub modifiers: u8,
    /// 通常のキーが押された回数の累計。増え方だけを見る(どのキーかは分からない)。
    pub key_downs: u32,
}

/// 組合せの修飾キーの印。
pub fn modifiers_of(combo: &HotkeyCombo) -> u8 {
    let mut modifiers = 0;
    if combo.ctrl {
        modifiers |= CTRL;
    }
    if combo.alt {
        modifiers |= ALT;
    }
    if combo.shift {
        modifiers |= SHIFT;
    }
    if combo.cmd {
        modifiers |= CMD;
    }
    modifiers
}

/// 修飾キーだけの組合せ 1 つを見張る。
#[derive(Debug)]
pub struct ChordWatcher {
    /// 組合せの修飾キー。
    want: u8,
    /// 組合せが押されていて、まだ取り消しになっていないか。
    down: bool,
    /// 前回の様子。最初の 1 回は、比べる相手がないので覚えるだけにする。
    previous: Option<Snapshot>,
}

impl ChordWatcher {
    pub fn new(combo: &HotkeyCombo) -> Self {
        ChordWatcher {
            want: modifiers_of(combo),
            down: false,
            previous: None,
        }
    }

    /// いまの様子を受け取り、通知があれば返す。
    pub fn observe(&mut self, now: Snapshot) -> Option<KeyEvent> {
        let Some(previous) = self.previous.replace(now) else {
            return None;
        };
        let key_pressed = now.key_downs != previous.key_downs;
        let extra_modifier = now.modifiers & !self.want != 0;
        if self.down {
            if key_pressed || extra_modifier {
                self.down = false;
                return Some(KeyEvent::Cancelled);
            }
            if now.modifiers != self.want {
                self.down = false;
                return Some(KeyEvent::Released);
            }
            return None;
        }
        let was_fewer = previous.modifiers != self.want && previous.modifiers & !self.want == 0;
        if now.modifiers == self.want && was_fewer && !key_pressed {
            self.down = true;
            return Some(KeyEvent::Pressed);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watcher() -> ChordWatcher {
        let mut watcher = ChordWatcher::new(&HotkeyCombo::default());
        assert_eq!(watcher.observe(snapshot(0, 0)), None);
        watcher
    }

    fn snapshot(modifiers: u8, key_downs: u32) -> Snapshot {
        Snapshot {
            modifiers,
            key_downs,
        }
    }

    #[test]
    fn press_and_release_of_the_chord() {
        let mut watcher = watcher();
        assert_eq!(watcher.observe(snapshot(CTRL, 0)), None);
        assert_eq!(
            watcher.observe(snapshot(CTRL | ALT, 0)),
            Some(KeyEvent::Pressed)
        );
        // 押したままのあいだは何も出さない。
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 0)), None);
        assert_eq!(watcher.observe(snapshot(ALT, 0)), Some(KeyEvent::Released));
        assert_eq!(watcher.observe(snapshot(0, 0)), None);
    }

    #[test]
    fn both_modifiers_arriving_at_once_count_as_a_press() {
        let mut watcher = watcher();
        assert_eq!(
            watcher.observe(snapshot(CTRL | ALT, 0)),
            Some(KeyEvent::Pressed)
        );
        assert_eq!(watcher.observe(snapshot(0, 0)), Some(KeyEvent::Released));
    }

    #[test]
    fn another_key_while_held_cancels_and_stays_quiet_until_released() {
        let mut watcher = watcher();
        watcher.observe(snapshot(CTRL | ALT, 0));
        assert_eq!(
            watcher.observe(snapshot(CTRL | ALT, 1)),
            Some(KeyEvent::Cancelled)
        );
        // 押したままでも、キーを重ねても、もう通知しない。
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 1)), None);
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 2)), None);
        assert_eq!(watcher.observe(snapshot(CTRL, 2)), None);
        // 離してから押し直せば、また押したになる。
        assert_eq!(
            watcher.observe(snapshot(CTRL | ALT, 2)),
            Some(KeyEvent::Pressed)
        );
    }

    #[test]
    fn an_extra_modifier_while_held_cancels() {
        let mut watcher = watcher();
        watcher.observe(snapshot(CTRL | ALT, 0));
        assert_eq!(
            watcher.observe(snapshot(CTRL | ALT | SHIFT, 0)),
            Some(KeyEvent::Cancelled)
        );
        // Shift だけを離して組合せどおりに戻っても、押したにしない。
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 0)), None);
        assert_eq!(watcher.observe(snapshot(0, 0)), None);
    }

    #[test]
    fn a_key_and_a_release_seen_together_cancel() {
        let mut watcher = watcher();
        watcher.observe(snapshot(CTRL | ALT, 0));
        assert_eq!(watcher.observe(snapshot(0, 1)), Some(KeyEvent::Cancelled));
    }

    #[test]
    fn a_larger_chord_or_a_key_in_the_same_turn_is_not_a_press() {
        // Control と Option と Command から Command を離しても、押したにしない。
        let mut watcher = watcher();
        assert_eq!(watcher.observe(snapshot(CTRL | ALT | CMD, 0)), None);
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 0)), None);
        assert_eq!(watcher.observe(snapshot(0, 0)), None);
        // 組合せがそろうのと同じ回に通常のキーも押されていたら、他のショートカットである。
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 1)), None);
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 1)), None);
        assert_eq!(watcher.observe(snapshot(0, 1)), None);
    }

    #[test]
    fn a_chord_already_held_at_the_start_is_not_a_press() {
        let mut watcher = ChordWatcher::new(&HotkeyCombo::default());
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 7)), None);
        assert_eq!(watcher.observe(snapshot(CTRL | ALT, 7)), None);
        assert_eq!(watcher.observe(snapshot(0, 7)), None);
        assert_eq!(
            watcher.observe(snapshot(CTRL | ALT, 7)),
            Some(KeyEvent::Pressed)
        );
    }

    #[test]
    fn typing_without_the_chord_does_nothing() {
        let mut watcher = watcher();
        for count in 1..20 {
            assert_eq!(watcher.observe(snapshot(0, count)), None);
            assert_eq!(watcher.observe(snapshot(SHIFT, count)), None);
            assert_eq!(watcher.observe(snapshot(CTRL, count)), None);
        }
    }

    #[test]
    fn modifiers_of_reads_the_combo() {
        let combo = HotkeyCombo::parse("shift+cmd+ctrl").unwrap();
        assert_eq!(modifiers_of(&combo), CTRL | SHIFT | CMD);
        assert_eq!(modifiers_of(&HotkeyCombo::default()), CTRL | ALT);
    }
}
