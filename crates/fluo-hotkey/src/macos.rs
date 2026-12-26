//! macOS への登録。global-hotkey が OS のホットキー登録の API を呼ぶ。
//!
//! 登録の前に、macOS 自身のショートカット(入力ソースの切り替え、Spotlight など)のうち
//! 有効なものと組合せが重なっていないかを調べる。重なっていると OS は登録を受け付けるが、
//! 押した・離したの通知は macOS のショートカットに取られて届かないためである。

use std::ffi::c_void;

use fluo_core::{Component, ErrorKind, HotkeyCombo, LayerError};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::capture::InputSnapshot;
use crate::chord::ChordWatcher;
use crate::convert::KeyEvent;
use crate::keyboard;
use crate::keys::mac_keycode;
use crate::mouse::{MouseEvent, MouseWatcher};
use crate::mouse_monitor::MouseMonitor;
use crate::Backend;

pub(crate) struct MacBackend {
    /// 最初の登録のときに作る(メインスレッドで作る必要がある)。
    manager: Option<GlobalHotKeyManager>,
    registered: Option<HotKey>,
    /// 修飾キーだけの組合せの見張り。OS には登録しない。
    chord: Option<ChordWatcher>,
    /// マウスのボタンの組合せの見張り。OS には登録しない。
    mouse: Option<MouseWatcher>,
    /// マウスのボタンの押した・離したの写しの受け取り。マウスのボタンの組合せを見張るあいだと、
    /// 登録を待っているあいだだけ動かす。
    monitor: Option<MouseMonitor>,
}

impl MacBackend {
    pub(crate) fn new() -> Self {
        MacBackend {
            manager: None,
            registered: None,
            chord: None,
            mouse: None,
            monitor: None,
        }
    }

    /// 写しの受け取りを始め(始めていなければ)、届いたものを取り出す。
    fn mouse_events(&mut self) -> Vec<MouseEvent> {
        if self.monitor.is_none() {
            self.monitor = MouseMonitor::start();
            match self.monitor {
                Some(_) => fluo_core::log::info(crate::LOG, "mouse monitor started"),
                None => fluo_core::log::warn(crate::LOG, "mouse monitor could not start"),
            }
        }
        let events = self
            .monitor
            .as_mut()
            .map(MouseMonitor::take)
            .unwrap_or_default();
        if !events.is_empty() {
            fluo_core::log::info(crate::LOG, &format!("mouse buttons={:?}", events));
        }
        events
    }
}

fn error(kind: ErrorKind, message: String) -> LayerError {
    LayerError::new(Component::Hotkey, kind, message)
}

impl Backend for MacBackend {
    fn register(&mut self, combo: &HotkeyCombo) -> Result<(), LayerError> {
        if combo.is_modifier_only() {
            // 修飾キーだけの組合せは OS に登録できない。待ち受けがまわるたびに見張る。
            let mut chord = ChordWatcher::new(combo);
            // いまの様子を覚えさせる(登録のときに押されていた組合せを、押したにしない)。
            chord.observe(keyboard::snapshot());
            self.chord = Some(chord);
            return Ok(());
        }
        if combo.is_mouse() {
            // マウスのボタンも OS に登録できない。押した・離したの写しを受け取って見張る。
            let _ = self.mouse_events();
            self.mouse = Some(MouseWatcher::new(combo));
            return Ok(());
        }
        let hotkey = to_hotkey(combo)?;
        if let Some(keycode) = mac_keycode(combo.key) {
            if system_shortcut_uses(keycode, carbon_modifiers(combo)) {
                return Err(error(
                    ErrorKind::Conflict,
                    format!(
                        "Hotkey {} conflicts with a macOS shortcut. Choose another combination in the config file, or turn off that shortcut in System Settings > Keyboard > Keyboard Shortcuts",
                        combo
                    ),
                ));
            }
        }
        if self.manager.is_none() {
            let manager = GlobalHotKeyManager::new().map_err(|cause| {
                error(
                    ErrorKind::Internal,
                    format!("Could not prepare hotkey registration: {}", cause),
                )
            })?;
            self.manager = Some(manager);
        }
        let manager = self.manager.as_ref().expect("just created");
        manager.register(hotkey).map_err(|cause| {
            error(
                ErrorKind::Conflict,
                format!(
                    "Could not register hotkey {}: another app uses the same combination. Choose another combination in the config file ({})",
                    combo, cause
                ),
            )
        })?;
        self.registered = Some(hotkey);
        Ok(())
    }

    fn unregister(&mut self) {
        self.chord = None;
        self.mouse = None;
        self.monitor = None;
        if let (Some(manager), Some(hotkey)) = (self.manager.as_ref(), self.registered.take()) {
            let _ = manager.unregister(hotkey);
        }
    }

    fn poll(&mut self) -> Vec<KeyEvent> {
        let id = self.registered.map(|hotkey| hotkey.id());
        let mut events = Vec::new();
        if let Some(chord) = self.chord.as_mut() {
            let now = keyboard::snapshot();
            if let Some(event) = chord.observe(now) {
                // 取り消しの理由(別の修飾キーか、通常のキーか)を後から読めるようにする。
                fluo_core::log::info(
                    crate::LOG,
                    &format!(
                        "chord event={:?} modifiers={:#06b} key_downs={}",
                        event, now.modifiers, now.key_downs
                    ),
                );
                events.push(event);
            }
        }
        if self.mouse.is_some() {
            let buttons = self.mouse_events();
            let watcher = self.mouse.as_mut().expect("checked above");
            let found = watcher.observe(&buttons);
            if !found.is_empty() {
                fluo_core::log::info(crate::LOG, &format!("mouse events={:?}", found));
            }
            events.extend(found);
        }
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            // 外した組合せの通知が残っていても、捨てる。
            if Some(event.id) != id {
                continue;
            }
            events.push(match event.state {
                HotKeyState::Pressed => KeyEvent::Pressed,
                HotKeyState::Released => KeyEvent::Released,
            });
        }
        events
    }

    fn input(&mut self) -> InputSnapshot {
        let mut input = keyboard::input_snapshot();
        input.mouse = self.mouse_events();
        input
    }
}

fn to_hotkey(combo: &HotkeyCombo) -> Result<HotKey, LayerError> {
    let code = to_code(combo.key).ok_or_else(|| {
        error(
            ErrorKind::InvalidConfig,
            format!("The key \"{}\" cannot be used in a hotkey", combo.key),
        )
    })?;
    let mut modifiers = Modifiers::empty();
    if combo.ctrl {
        modifiers |= Modifiers::CONTROL;
    }
    if combo.alt {
        modifiers |= Modifiers::ALT;
    }
    if combo.shift {
        modifiers |= Modifiers::SHIFT;
    }
    if combo.cmd {
        modifiers |= Modifiers::META;
    }
    if modifiers.is_empty() {
        // 修飾キーのない組合せは登録しない(設定のパッケージも受け付けない)。
        return Err(error(
            ErrorKind::InvalidConfig,
            format!("Hotkey {} has no modifier key", combo),
        ));
    }
    Ok(HotKey::new(Some(modifiers), code))
}

fn to_code(key: &str) -> Option<Code> {
    let code = match key {
        "a" => Code::KeyA,
        "b" => Code::KeyB,
        "c" => Code::KeyC,
        "d" => Code::KeyD,
        "e" => Code::KeyE,
        "f" => Code::KeyF,
        "g" => Code::KeyG,
        "h" => Code::KeyH,
        "i" => Code::KeyI,
        "j" => Code::KeyJ,
        "k" => Code::KeyK,
        "l" => Code::KeyL,
        "m" => Code::KeyM,
        "n" => Code::KeyN,
        "o" => Code::KeyO,
        "p" => Code::KeyP,
        "q" => Code::KeyQ,
        "r" => Code::KeyR,
        "s" => Code::KeyS,
        "t" => Code::KeyT,
        "u" => Code::KeyU,
        "v" => Code::KeyV,
        "w" => Code::KeyW,
        "x" => Code::KeyX,
        "y" => Code::KeyY,
        "z" => Code::KeyZ,
        "0" => Code::Digit0,
        "1" => Code::Digit1,
        "2" => Code::Digit2,
        "3" => Code::Digit3,
        "4" => Code::Digit4,
        "5" => Code::Digit5,
        "6" => Code::Digit6,
        "7" => Code::Digit7,
        "8" => Code::Digit8,
        "9" => Code::Digit9,
        "f1" => Code::F1,
        "f2" => Code::F2,
        "f3" => Code::F3,
        "f4" => Code::F4,
        "f5" => Code::F5,
        "f6" => Code::F6,
        "f7" => Code::F7,
        "f8" => Code::F8,
        "f9" => Code::F9,
        "f10" => Code::F10,
        "f11" => Code::F11,
        "f12" => Code::F12,
        "f13" => Code::F13,
        "f14" => Code::F14,
        "f15" => Code::F15,
        "f16" => Code::F16,
        "f17" => Code::F17,
        "f18" => Code::F18,
        "f19" => Code::F19,
        "f20" => Code::F20,
        "space" => Code::Space,
        "tab" => Code::Tab,
        "return" => Code::Enter,
        "escape" => Code::Escape,
        "delete" => Code::Backspace,
        "up" => Code::ArrowUp,
        "down" => Code::ArrowDown,
        "left" => Code::ArrowLeft,
        "right" => Code::ArrowRight,
        "-" => Code::Minus,
        "=" => Code::Equal,
        "[" => Code::BracketLeft,
        "]" => Code::BracketRight,
        "\\" => Code::Backslash,
        ";" => Code::Semicolon,
        "'" => Code::Quote,
        "," => Code::Comma,
        "." => Code::Period,
        "/" => Code::Slash,
        "`" => Code::Backquote,
        _ => return None,
    };
    Some(code)
}

// macOS のショートカットの一覧が使う、修飾キーの印。
const CMD_KEY: u32 = 0x0100;
const SHIFT_KEY: u32 = 0x0200;
const OPTION_KEY: u32 = 0x0800;
const CONTROL_KEY: u32 = 0x1000;
const MODIFIER_MASK: u32 = CMD_KEY | SHIFT_KEY | OPTION_KEY | CONTROL_KEY;

fn carbon_modifiers(combo: &HotkeyCombo) -> u32 {
    let mut modifiers = 0;
    if combo.cmd {
        modifiers |= CMD_KEY;
    }
    if combo.shift {
        modifiers |= SHIFT_KEY;
    }
    if combo.alt {
        modifiers |= OPTION_KEY;
    }
    if combo.ctrl {
        modifiers |= CONTROL_KEY;
    }
    modifiers
}

type CFTypeRef = *const c_void;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn CopySymbolicHotKeys(out: *mut CFTypeRef) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(
        allocator: CFTypeRef,
        text: *const std::ffi::c_char,
        encoding: u32,
    ) -> CFTypeRef;
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFDictionaryGetValue(dictionary: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFNumberGetValue(number: CFTypeRef, the_type: isize, value: *mut c_void) -> u8;
    fn CFBooleanGetValue(boolean: CFTypeRef) -> u8;
    fn CFRelease(value: CFTypeRef);
}

/// `CFNumberGetValue` に渡す、64 ビットの整数の種別。
const CF_NUMBER_SINT64: isize = 4;

/// macOS の有効なショートカット。キーの番号と修飾キーの印の組。
pub(crate) fn system_shortcuts() -> Vec<(u16, u32)> {
    let mut shortcuts = Vec::new();
    // SAFETY: 返った配列はこちらが持ち主で、読み終えてから手放す。中の辞書と値は
    // 配列が生きているあいだだけ使う。
    unsafe {
        let mut array: CFTypeRef = std::ptr::null();
        if CopySymbolicHotKeys(&mut array) != 0 || array.is_null() {
            return shortcuts;
        }
        let key_enabled = key(c"kHISymbolicHotKeyEnabled");
        let key_code = key(c"kHISymbolicHotKeyCode");
        let key_modifiers = key(c"kHISymbolicHotKeyModifiers");
        if !(key_enabled.is_null() || key_code.is_null() || key_modifiers.is_null()) {
            for index in 0..CFArrayGetCount(array) {
                let entry = CFArrayGetValueAtIndex(array, index);
                if entry.is_null() {
                    continue;
                }
                let enabled = CFDictionaryGetValue(entry, key_enabled);
                if enabled.is_null() || CFBooleanGetValue(enabled) == 0 {
                    continue;
                }
                let (Some(code), Some(modifiers)) = (
                    number(CFDictionaryGetValue(entry, key_code)),
                    number(CFDictionaryGetValue(entry, key_modifiers)),
                ) else {
                    continue;
                };
                if !(0..=0xFFFF).contains(&code) {
                    continue;
                }
                shortcuts.push((code as u16, modifiers as u32 & MODIFIER_MASK));
            }
        }
        for value in [key_enabled, key_code, key_modifiers, array] {
            if !value.is_null() {
                CFRelease(value);
            }
        }
    }
    shortcuts
}

/// `CFStringCreateWithCString` に渡す、UTF-8 の種別。
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// 一覧の辞書を引く名前を作る。使い終えたら手放す。
unsafe fn key(name: &std::ffi::CStr) -> CFTypeRef {
    CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), CF_STRING_ENCODING_UTF8)
}

unsafe fn number(value: CFTypeRef) -> Option<i64> {
    if value.is_null() {
        return None;
    }
    let mut out: i64 = 0;
    let ok = CFNumberGetValue(value, CF_NUMBER_SINT64, &mut out as *mut i64 as *mut c_void);
    (ok != 0).then_some(out)
}

fn system_shortcut_uses(keycode: u16, modifiers: u32) -> bool {
    system_shortcuts()
        .iter()
        .any(|&(code, mods)| code == keycode && mods == modifiers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_with_a_keycode_has_a_code() {
        for name in [
            "a", "z", "0", "9", "f1", "f20", "space", "delete", "`", "\\",
        ] {
            assert!(mac_keycode(name).is_some());
            assert!(to_code(name).is_some(), "{} がない", name);
        }
        assert!(to_code("nokey").is_none());
    }

    #[test]
    fn hotkey_keeps_the_modifiers_apart() {
        let a = to_hotkey(&HotkeyCombo::parse("ctrl+alt+space").unwrap()).unwrap();
        let b = to_hotkey(&HotkeyCombo::parse("cmd+shift+space").unwrap()).unwrap();
        assert_ne!(a.id(), b.id());
        assert_eq!(
            carbon_modifiers(&HotkeyCombo::default()),
            CONTROL_KEY | OPTION_KEY
        );
    }

    #[test]
    fn a_modifier_only_combo_is_watched_without_registering() {
        let mut backend = MacBackend::new();
        backend.register(&HotkeyCombo::default()).unwrap();
        assert!(backend.chord.is_some());
        assert!(backend.registered.is_none());
        assert!(backend.manager.is_none());
        backend.unregister();
        assert!(backend.chord.is_none());
    }

    #[test]
    fn reading_the_system_shortcuts_does_not_fail() {
        // 中身は端末の設定によるので、読めることだけを確かめる。
        let _ = system_shortcuts();
    }
}
