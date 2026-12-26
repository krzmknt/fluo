//! macOS のキーボードの様子を読む。修飾キーだけの組合せの見張り([`crate::chord`])が使う。
//!
//! 読むのは、いま押されている修飾キーと、通常のキーが押された回数の累計だけである。
//! どのキーが押されたかは読まない。キー操作の通知を受け取る仕組み(入力監視権限が要る)は
//! 使わないので、権限は要らない。

use crate::capture::InputSnapshot;
use crate::chord::{Snapshot, ALT, CMD, CTRL, SHIFT};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventSourceFlagsState(state_id: i32) -> u64;
    fn CGEventSourceCounterForEventType(state_id: i32, event_type: u32) -> u32;
    fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
}

/// キーボードそのものの状態(他のアプリが作ったキー操作を含まない)。
const HID_SYSTEM_STATE: i32 = 1;
/// 「通常のキーを押した」の種別。
const EVENT_KEY_DOWN: u32 = 10;

/// ホットキーの登録を待っているあいだだけ読む、キーボードの様子。押されている通常のキーは、
/// 名前を知っているキーの番号ごとに、いま押されているかを読む。マウスのボタンの押した・
/// 離したは入っていない(呼び出し側が `mouse_monitor` から足す)。
pub(crate) fn input_snapshot() -> InputSnapshot {
    let keyboard = snapshot();
    let mut keys = Vec::new();
    // SAFETY: どれも引数の値を受け取って値を返すだけの関数で、どのスレッドからでも呼べる。
    unsafe {
        for code in crate::keys::all_keycodes() {
            if CGEventSourceKeyState(HID_SYSTEM_STATE, code) {
                keys.push(code);
            }
        }
    }
    InputSnapshot {
        modifiers: keyboard.modifiers,
        keys,
        key_downs: keyboard.key_downs,
        mouse: Vec::new(),
    }
}

const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CONTROL: u64 = 0x0004_0000;
const FLAG_ALTERNATE: u64 = 0x0008_0000;
const FLAG_COMMAND: u64 = 0x0010_0000;

/// いまの様子を読む。
pub(crate) fn snapshot() -> Snapshot {
    // SAFETY: どちらも引数の値を受け取って値を返すだけの関数で、どのスレッドからでも呼べる。
    let (flags, key_downs) = unsafe {
        (
            CGEventSourceFlagsState(HID_SYSTEM_STATE),
            CGEventSourceCounterForEventType(HID_SYSTEM_STATE, EVENT_KEY_DOWN),
        )
    };
    Snapshot {
        modifiers: modifiers_from_flags(flags),
        key_downs,
    }
}

/// OS の修飾キーの印(キー操作・マウスの操作の通知の印と同じ並び)を、
/// [`crate::chord::CTRL`] などの和に直す。
pub(crate) fn modifiers_from_flags(flags: u64) -> u8 {
    let mut modifiers = 0;
    for (flag, modifier) in [
        (FLAG_CONTROL, CTRL),
        (FLAG_ALTERNATE, ALT),
        (FLAG_SHIFT, SHIFT),
        (FLAG_COMMAND, CMD),
    ] {
        if flags & flag != 0 {
            modifiers |= modifier;
        }
    }
    modifiers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_the_keyboard_does_not_fail() {
        // 中身は端末の様子によるので、読めることだけを確かめる。
        let now = snapshot();
        assert_eq!(now.modifiers & !(CTRL | ALT | SHIFT | CMD), 0);
    }

    #[test]
    fn flags_become_modifiers() {
        assert_eq!(modifiers_from_flags(0), 0);
        assert_eq!(
            modifiers_from_flags(FLAG_CONTROL | FLAG_COMMAND | 0x100),
            CTRL | CMD
        );
    }
}
