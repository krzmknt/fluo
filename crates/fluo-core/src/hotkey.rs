//! ホットキーの組合せと、開始・終了の通知。

use std::fmt;

use crate::status::State;

/// 録音の開始・終了・取り消しの通知。ホットキーの層が制御部へ送る。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Start,
    Stop,
    /// 録音を捨てる。何も貼り付けない。修飾キーだけの組合せを押したまま別のキーが
    /// 押された(他のショートカットだった)ときに送る。
    Cancel,
}

/// 開始・終了の通知の送り先。制御部の窓口がこれを満たす。
pub trait TriggerSink: Send + Sync {
    /// 通知を送る。すぐに戻る(制御部のスレッドが後で処理する)。
    /// 録音中でないときの終了と取り消し、録音中または処理中の開始は、制御部が捨てる。
    fn trigger(&self, trigger: Trigger);

    /// 制御部のいまの状態。トグル式のホットキーは、録音中なら終了、そうでなければ開始を送る。
    fn state(&self) -> State;
}

/// メニューバー表示から始めたホットキーの登録の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyCapture {
    /// 押された組合せ。設定ファイルに書く。
    Recorded(HotkeyCombo),
    /// 取り消した(Escape を押した、メニューから取り消した)。いまの組合せのままにする。
    Cancelled,
    /// 時間切れ。いまの組合せのままにする。`anything_read` は、組合せにならない入力
    /// (左クリックだけ、修飾キー 1 つだけなど)を読んだか。偽なら何も読めていない
    /// (マウスの専用ソフトがボタンを横取りしている見込みがある)。
    TimedOut { anything_read: bool },
}

/// 押下式かトグル式か。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyMode {
    /// 押下式。押している間だけ録音する。
    Hold,
    /// トグル式。1 回押すごとに切り替える。
    Toggle,
}

impl Default for HotkeyMode {
    /// 既定は押下式。
    fn default() -> Self {
        HotkeyMode::Hold
    }
}

impl HotkeyMode {
    /// 設定ファイルの値から読む。
    pub fn parse(text: &str) -> Result<HotkeyMode, String> {
        match text {
            "hold" => Ok(HotkeyMode::Hold),
            "toggle" => Ok(HotkeyMode::Toggle),
            other => Err(format!(
                "\"{}\" is not a valid mode. Write \"hold\" or \"toggle\"",
                other
            )),
        }
    }

    /// 設定ファイルに書く値。
    pub fn as_str(self) -> &'static str {
        match self {
            HotkeyMode::Hold => "hold",
            HotkeyMode::Toggle => "toggle",
        }
    }
}

/// ホットキーの組合せ。次のどれかである。
///
/// - 1 つ以上の修飾キーと 1 つの通常のキー(`ctrl+alt+space`)。
/// - 2 つ以上の修飾キーだけ(`ctrl+alt`)。
/// - 0 個以上の修飾キーとマウスのボタン 1 つ(`mouse4`、`ctrl+mouse4`)。左クリック(`mouse1`)と
///   右クリック(`mouse2`)は、修飾キーを 1 つ以上伴うときだけ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
    /// 通常のキーの名前(小文字)。`space`、`a`、`f5` など。通常のキーがなければ空。
    pub key: &'static str,
    /// マウスのボタンの番号。1 が左、2 が右、3 が中央、4 以降がそのほかのボタン。
    pub button: Option<u8>,
}

/// マウスのボタンの番号の上限。
pub const MAX_MOUSE_BUTTON: u8 = 32;

const NAMED_KEYS: &[&str] = &[
    "space", "tab", "return", "escape", "delete", "up", "down", "left", "right", "-", "=", "[",
    "]", "\\", ";", "'", ",", ".", "/", "`",
];

const ALNUM_KEYS: &[&str] = &[
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9",
];

const FUNCTION_KEYS: &[&str] = &[
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14", "f15",
    "f16", "f17", "f18", "f19", "f20",
];

/// 知っている通常のキーなら、その名前を返す。
pub fn known_key(key: &str) -> Option<&'static str> {
    ALNUM_KEYS
        .iter()
        .chain(NAMED_KEYS)
        .chain(FUNCTION_KEYS)
        .find(|name| **name == key)
        .copied()
}

/// `mouse4` の形の名前から、マウスのボタンの番号を読む。
fn mouse_button(token: &str) -> Option<Result<u8, String>> {
    let number = token.strip_prefix("mouse")?;
    Some(match number.parse::<u8>() {
        Ok(n) if (1..=MAX_MOUSE_BUTTON).contains(&n) => Ok(n),
        _ => Err(format!(
            "\"{}\" is not a mouse button. Write mouse1 to mouse{}",
            token, MAX_MOUSE_BUTTON
        )),
    })
}

impl HotkeyCombo {
    /// `ctrl+alt` や `ctrl+alt+space` の形の文字列から読む。大文字と小文字、前後の空白は区別しない。
    ///
    /// 修飾キーは `ctrl`(`control`)、`alt`(`option`、`opt`)、`shift`、`cmd`(`command`)。
    pub fn parse(text: &str) -> Result<HotkeyCombo, String> {
        let mut combo = HotkeyCombo {
            ctrl: false,
            alt: false,
            shift: false,
            cmd: false,
            key: "",
            button: None,
        };
        for token in text.split('+') {
            let token = token.trim().to_ascii_lowercase();
            match token.as_str() {
                "" => return Err(format!("\"{}\" has an empty key", text)),
                "ctrl" | "control" => combo.ctrl = true,
                "alt" | "option" | "opt" => combo.alt = true,
                "shift" => combo.shift = true,
                "cmd" | "command" => combo.cmd = true,
                other if mouse_button(other).is_some() => {
                    let button = mouse_button(other).expect("確かめた直後")?;
                    if combo.button.is_some() || !combo.key.is_empty() {
                        return Err(format!(
                            "\"{}\" has more than one key or mouse button. Write only one",
                            text
                        ));
                    }
                    combo.button = Some(button);
                }
                other => {
                    let key = match other {
                        "enter" => "return",
                        "esc" => "escape",
                        key => key,
                    };
                    if !combo.key.is_empty() || combo.button.is_some() {
                        return Err(format!(
                            "\"{}\" has two non-modifier keys. Write only one",
                            text
                        ));
                    }
                    let Some(key) = known_key(key) else {
                        return Err(format!("\"{}\" is not a known key", other));
                    };
                    combo.key = key;
                }
            }
        }
        let modifiers = combo.modifier_count();
        if let Some(button) = combo.button {
            if button <= 2 && modifiers == 0 {
                return Err(format!(
                    "\"{}\": the left and right mouse buttons need at least one modifier key",
                    text
                ));
            }
            return Ok(combo);
        }
        if modifiers == 0 {
            return Err(format!(
                "\"{}\" has no modifier key. Write at least one modifier",
                text
            ));
        }
        if combo.key.is_empty() && modifiers < 2 {
            return Err(format!(
                "\"{}\" is a single modifier key. Add a non-modifier key, or use two or more modifiers",
                text
            ));
        }
        Ok(combo)
    }

    /// 修飾キーだけの組合せか。
    pub fn is_modifier_only(&self) -> bool {
        self.key.is_empty() && self.button.is_none()
    }

    /// マウスのボタンの組合せか。
    pub fn is_mouse(&self) -> bool {
        self.button.is_some()
    }

    /// 修飾キーの数。
    pub fn modifier_count(&self) -> usize {
        [self.ctrl, self.alt, self.shift, self.cmd]
            .iter()
            .filter(|on| **on)
            .count()
    }
}

impl Default for HotkeyCombo {
    /// 既定は Control と Option(修飾キーだけ)。
    fn default() -> Self {
        HotkeyCombo {
            ctrl: true,
            alt: true,
            shift: false,
            cmd: false,
            key: "",
            button: None,
        }
    }
}

impl fmt::Display for HotkeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        for (on, name) in [
            (self.ctrl, "ctrl"),
            (self.alt, "alt"),
            (self.shift, "shift"),
            (self.cmd, "cmd"),
            (!self.key.is_empty(), self.key),
        ] {
            if on {
                parts.push(name.to_string());
            }
        }
        if let Some(button) = self.button {
            parts.push(format!("mouse{}", button));
        }
        write!(f, "{}", parts.join("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_control_option_only() {
        let combo = HotkeyCombo::default();
        assert_eq!(combo.to_string(), "ctrl+alt");
        assert!(combo.is_modifier_only());
        assert_eq!(HotkeyCombo::parse("ctrl+alt").unwrap(), combo);
    }

    #[test]
    fn parse_accepts_modifier_only_combos_of_two_or_more() {
        let combo = HotkeyCombo::parse(" Option + Control ").unwrap();
        assert_eq!(combo, HotkeyCombo::default());
        let combo = HotkeyCombo::parse("cmd+shift+ctrl").unwrap();
        assert_eq!(combo.to_string(), "ctrl+shift+cmd");
        assert!(combo.is_modifier_only());
        assert!(!HotkeyCombo::parse("ctrl+alt+space")
            .unwrap()
            .is_modifier_only());
        assert!(HotkeyCombo::parse("ctrl").is_err());
        assert!(HotkeyCombo::parse("ctrl+control").is_err());
    }

    #[test]
    fn parse_accepts_aliases_and_case() {
        let combo = HotkeyCombo::parse(" Control + Option + Space ").unwrap();
        assert_eq!(combo.to_string(), "ctrl+alt+space");
        let combo = HotkeyCombo::parse("cmd+shift+F5").unwrap();
        assert_eq!(combo.to_string(), "shift+cmd+f5");
        let combo = HotkeyCombo::parse("ctrl+enter").unwrap();
        assert_eq!(combo.key, "return");
    }

    #[test]
    fn parse_rejects_bad_combos() {
        assert!(HotkeyCombo::parse("alt").is_err());
        assert!(HotkeyCombo::parse("space").is_err());
        assert!(HotkeyCombo::parse("ctrl+a+b").is_err());
        assert!(HotkeyCombo::parse("ctrl+nokey").is_err());
        assert!(HotkeyCombo::parse("ctrl++a").is_err());
        assert!(HotkeyCombo::parse("ctrl+f21").is_err());
        assert!(HotkeyCombo::parse("").is_err());
    }

    #[test]
    fn parse_accepts_mouse_buttons() {
        let combo = HotkeyCombo::parse("mouse4").unwrap();
        assert_eq!(combo.button, Some(4));
        assert!(combo.is_mouse() && !combo.is_modifier_only());
        assert_eq!(combo.to_string(), "mouse4");
        let combo = HotkeyCombo::parse("Mouse3 + Ctrl").unwrap();
        assert_eq!(combo.to_string(), "ctrl+mouse3");
        assert_eq!(HotkeyCombo::parse("cmd+mouse1").unwrap().button, Some(1));
        assert_eq!(HotkeyCombo::parse("alt+mouse32").unwrap().button, Some(32));
        // 左クリックと右クリックは、単独では登録できない。
        assert!(HotkeyCombo::parse("mouse1").is_err());
        assert!(HotkeyCombo::parse("mouse2").is_err());
        assert!(HotkeyCombo::parse("mouse0").is_err());
        assert!(HotkeyCombo::parse("mouse33").is_err());
        assert!(HotkeyCombo::parse("ctrl+a+mouse4").is_err());
        assert!(HotkeyCombo::parse("mouse4+mouse5").is_err());
        assert!(HotkeyCombo::parse("mouse4+a").is_err());
    }

    #[test]
    fn mode_round_trip() {
        assert_eq!(HotkeyMode::parse("hold").unwrap(), HotkeyMode::Hold);
        assert_eq!(HotkeyMode::parse("toggle").unwrap(), HotkeyMode::Toggle);
        assert!(HotkeyMode::parse("push").is_err());
        assert_eq!(HotkeyMode::Toggle.as_str(), "toggle");
    }
}
