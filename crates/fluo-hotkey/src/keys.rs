//! 通常のキーの名前と、macOS のキーの番号(キーの位置を表す番号)の対応。
//!
//! 名前は設定ファイルに書く形(`fluo_core::HotkeyCombo::key`)で、英字と数字は 1 文字、
//! ほかは `space`、`f5` などである。

/// 英字、数字、記号の名前と番号。US 配列の位置で決まる。
const NAMED: &[(&str, u16)] = &[
    ("a", 0),
    ("s", 1),
    ("d", 2),
    ("f", 3),
    ("h", 4),
    ("g", 5),
    ("z", 6),
    ("x", 7),
    ("c", 8),
    ("v", 9),
    ("b", 11),
    ("q", 12),
    ("w", 13),
    ("e", 14),
    ("r", 15),
    ("y", 16),
    ("t", 17),
    ("1", 18),
    ("2", 19),
    ("3", 20),
    ("4", 21),
    ("6", 22),
    ("5", 23),
    ("=", 24),
    ("9", 25),
    ("7", 26),
    ("-", 27),
    ("8", 28),
    ("0", 29),
    ("]", 30),
    ("o", 31),
    ("u", 32),
    ("[", 33),
    ("i", 34),
    ("p", 35),
    ("return", 36),
    ("l", 37),
    ("j", 38),
    ("'", 39),
    ("k", 40),
    (";", 41),
    ("\\", 42),
    (",", 43),
    ("/", 44),
    ("n", 45),
    ("m", 46),
    (".", 47),
    ("tab", 48),
    ("space", 49),
    ("`", 50),
    ("delete", 51),
    ("escape", 53),
    ("left", 123),
    ("right", 124),
    ("down", 125),
    ("up", 126),
];

/// `f1` から `f20` の番号。
const FUNCTION: [u16; 20] = [
    122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90,
];

/// 通常のキーの名前から、macOS のキーの番号を引く。知らない名前は `None`。
pub fn mac_keycode(key: &str) -> Option<u16> {
    if let Some((_, code)) = NAMED.iter().find(|(name, _)| *name == key) {
        return Some(*code);
    }
    let number: usize = key.strip_prefix('f')?.parse().ok()?;
    FUNCTION.get(number.checked_sub(1)?).copied()
}

/// 名前を知っているキーの番号の全部。
pub fn all_keycodes() -> impl Iterator<Item = u16> {
    NAMED
        .iter()
        .map(|(_, code)| *code)
        .chain(FUNCTION.iter().copied())
}

/// macOS のキーの番号から、通常のキーの名前を引く。知らない番号は `None`。
pub fn key_name(code: u16) -> Option<&'static str> {
    if let Some((name, _)) = NAMED.iter().find(|(_, c)| *c == code) {
        return Some(name);
    }
    let index = FUNCTION.iter().position(|c| *c == code)?;
    fluo_core::hotkey::known_key(&format!("f{}", index + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluo_core::HotkeyCombo;

    #[test]
    fn key_names_round_trip() {
        for code in all_keycodes() {
            let name = key_name(code).unwrap();
            assert_eq!(mac_keycode(name), Some(code), "{}", name);
        }
        assert_eq!(key_name(49), Some("space"));
        assert_eq!(key_name(122), Some("f1"));
        assert_eq!(key_name(10), None);
    }

    #[test]
    fn known_keys() {
        assert_eq!(mac_keycode("space"), Some(49));
        assert_eq!(mac_keycode("a"), Some(0));
        assert_eq!(mac_keycode("0"), Some(29));
        assert_eq!(mac_keycode("f1"), Some(122));
        assert_eq!(mac_keycode("f20"), Some(90));
        assert_eq!(mac_keycode("f21"), None);
        assert_eq!(mac_keycode("f0"), None);
        assert_eq!(mac_keycode("nokey"), None);
    }

    #[test]
    fn every_key_the_settings_accept_has_a_keycode() {
        let mut names: Vec<String> = Vec::new();
        names.extend(('a'..='z').map(String::from));
        names.extend(('0'..='9').map(String::from));
        names.extend((1..=20).map(|n| format!("f{}", n)));
        for name in [
            "space", "tab", "return", "escape", "delete", "up", "down", "left", "right", "-", "=",
            "[", "]", "\\", ";", "'", ",", ".", "/", "`",
        ] {
            names.push(name.to_string());
        }
        let mut seen = std::collections::HashSet::new();
        for name in names {
            let combo = HotkeyCombo::parse(&format!("ctrl+{}", name)).unwrap();
            let code = mac_keycode(combo.key).unwrap_or_else(|| panic!("{} がない", name));
            assert!(seen.insert(code), "{} の番号が重なっている", name);
        }
    }
}
