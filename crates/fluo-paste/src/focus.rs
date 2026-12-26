//! 入力を受けている要素が入力欄かを、入力欄の読み取りで得た属性から決める。OS を使わない。
//!
//! 決め方の考え:
//!
//! - 入力欄だと分かる印が 1 つでもあれば「入力欄」にする(今と同じく貼り付ける)。
//! - 入力欄ではないと言い切れるのは、中身を出しているアプリが、入力欄でない部品
//!   (ボタン、一覧、表、ウェブの画面の本体、デスクトップなど)を入力の受け先として返したときだけ。
//!   入れ物の部品(ウェブの画面の本体、スクロールする領域など)は、中に部品を持つとき
//!   だけにする。Chromium 系のアプリ(Chrome、Electron)は読み取りの機能が切れていると、
//!   入力欄を選んでいても中身のない入れ物を返すからである。
//! - それ以外(要素を取れない、時間切れ、ウィンドウやグループなど何でもありうる部品、
//!   知らない役割)は「分からない」にする。

/// 入力を受けている要素の見立て。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Focus {
    /// 入力欄にカーソルがある。
    Field,
    /// 入力欄にカーソルがない(デスクトップ、入力欄を選んでいないウェブの画面など)。
    NoField,
    /// 分からない。
    Unknown,
}

/// 入力を受けている要素について読んだこと。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Facts {
    /// 役割(`AXRole`)。
    pub role: String,
    /// 細かい役割(`AXSubrole`)。
    pub subrole: String,
    /// 文字を書き換えられる部品にある属性のどれかを持つ(`AXEditableAncestor`、
    /// `AXInsertionPointLineNumber`)、または選ばれている範囲(`AXSelectedTextRange`)を
    /// 書き換えられる。
    pub text_editing: bool,
    /// 子の部品の数。読めなければ 0。
    pub children: usize,
}

/// 文字を入力する部品の役割。
const FIELD_ROLES: &[&str] = &["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"];

/// 文字を入力する部品の細かい役割。
const FIELD_SUBROLES: &[&str] = &["AXSearchField", "AXSecureTextField"];

/// 入力欄ではない部品の役割。これが入力の受け先なら、入力欄にカーソルはない。
const NON_FIELD_ROLES: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXDisclosureTriangle",
    "AXSlider",
    "AXIncrementor",
    "AXList",
    "AXOutline",
    "AXTable",
    "AXBrowser",
    "AXRow",
    "AXCell",
    "AXColumn",
    "AXImage",
    "AXLink",
    "AXStaticText",
    "AXTabGroup",
    "AXToolbar",
    "AXMenuBar",
    "AXMenuBarItem",
    "AXMenu",
    "AXMenuItem",
    "AXColorWell",
];

/// 中に部品を持つときだけ、入力欄ではないと言える入れ物の役割。
const NON_FIELD_CONTAINERS: &[&str] = &["AXWebArea", "AXScrollArea", "AXSplitGroup"];

/// 入力の受け先の要素を取れたときの見立て。
pub(crate) fn classify(facts: &Facts) -> Focus {
    let role = facts.role.as_str();
    let subrole = facts.subrole.as_str();
    if FIELD_ROLES.contains(&role) || FIELD_SUBROLES.contains(&subrole) || facts.text_editing {
        return Focus::Field;
    }
    if NON_FIELD_ROLES.contains(&role) {
        return Focus::NoField;
    }
    if NON_FIELD_CONTAINERS.contains(&role) && facts.children > 0 {
        return Focus::NoField;
    }
    Focus::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(role: &str, subrole: &str, text_editing: bool, children: usize) -> Facts {
        Facts {
            role: role.to_string(),
            subrole: subrole.to_string(),
            text_editing,
            children,
        }
    }

    #[test]
    fn text_parts_are_fields() {
        // テキストエディット、端末のアプリ(ターミナル、iTerm2)、ブラウザーの入力欄。
        for role in ["AXTextArea", "AXTextField", "AXComboBox"] {
            assert_eq!(
                classify(&facts(role, "", false, 0)),
                Focus::Field,
                "{}",
                role
            );
        }
        assert_eq!(
            classify(&facts("AXTextField", "AXSecureTextField", false, 0)),
            Focus::Field
        );
        // ウェブの編集できる領域(contenteditable)の中は、役割がグループでも入力欄。
        assert_eq!(classify(&facts("AXGroup", "", true, 3)), Focus::Field);
        // 編集の印があれば、ウェブの画面の本体でも入力欄(Google ドキュメントなど)。
        assert_eq!(classify(&facts("AXWebArea", "", true, 9)), Focus::Field);
    }

    #[test]
    fn non_text_parts_are_not_fields() {
        for role in [
            "AXList",
            "AXButton",
            "AXOutline",
            "AXTable",
            "AXImage",
            "AXLink",
        ] {
            assert_eq!(
                classify(&facts(role, "", false, 0)),
                Focus::NoField,
                "{}",
                role
            );
        }
        // 入力欄を選んでいないウェブの画面、デスクトップ。
        assert_eq!(classify(&facts("AXWebArea", "", false, 12)), Focus::NoField);
        assert_eq!(
            classify(&facts("AXScrollArea", "", false, 1)),
            Focus::NoField
        );
    }

    #[test]
    fn empty_containers_and_vague_roles_are_unknown() {
        // 読み取りの機能が切れた Chromium 系のアプリは、中身のない入れ物を返す。
        assert_eq!(classify(&facts("AXWebArea", "", false, 0)), Focus::Unknown);
        assert_eq!(
            classify(&facts("AXScrollArea", "", false, 0)),
            Focus::Unknown
        );
        // 自前で描く端末のアプリなどは、ウィンドウやグループを返しうる。
        for role in ["AXWindow", "AXGroup", "AXUnknown", "AXApplication", ""] {
            assert_eq!(
                classify(&facts(role, "", false, 4)),
                Focus::Unknown,
                "{}",
                role
            );
        }
    }
}
