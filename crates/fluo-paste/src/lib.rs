//! 貼り付けの層。
//!
//! 整形済みテキストをクリップボードに置き、貼り付けのキー操作(Command と V)を送り、
//! その後クリップボードを元の中身に戻す。
//!
//! 送る前に、入力欄の読み取りで入力を受けている要素が入力欄かを見る(`focus`)。
//!
//! - 入力欄なら、上のとおり貼り付けて元の中身に戻す。
//! - 入力欄でない(デスクトップ、入力欄を選んでいないウェブの画面など)なら、キー操作を送らず、
//!   整形済みテキストをクリップボードに残す([`PasteOutcome::Copied`])。
//! - 分からない(要素を取れない、読み取りの機能を持たないアプリなど)なら、貼り付けたうえで
//!   元の中身に戻さず、整形済みテキストをクリップボードに残す。貼り付けが効かなかったときも
//!   失われない。
//!
//! 前面のアプリがリモート操作か仮想マシンのアプリ([`REMOTE_APPS`])なら、見立てをせず、
//! 前面をいったん常駐アプリにしてから戻し、Control と V を修飾キーの押下と離しのキー操作つきで
//! 送り、元の中身に戻さない。
//!
//! - 手順([`ClipboardPaster`])は OS に触れず、OS に触れる操作は [`System`] の向こうに置く。
//!   テストは代役の [`System`] で手順を確かめる。
//! - macOS の実装は `macos` にある。クリップボードは NSPasteboard、キー操作は CGEvent、
//!   アクセシビリティ権限は AXIsProcessTrusted を直接呼ぶ。
//! - 他のパッケージからは [`create`] だけを使う。

use std::time::Duration;

use fluo_core::{
    log, Component, ErrorKind, FormattedText, LayerError, PasteOutcome, Paster, Permission,
};

mod focus;
#[cfg(target_os = "macos")]
mod macos;

use focus::Focus;

/// 整形済みテキストをクリップボードに置いてから、キー操作を送るまでの待ち時間。
///
/// クリップボードへの書き込みは、戻った時点で OS のクリップボードの管理側へ届いている。
/// 待つのは、貼り付け先のアプリがクリップボードの変化の知らせを受け取る余裕のためで、
/// 短くてよい。
pub const WAIT_BEFORE_KEYS: Duration = Duration::from_millis(20);

/// V のキーを押してから離すまでの時間。押すと離すを間を空けずに送ると、
/// 取りこぼすアプリがある。
pub const KEY_HOLD: Duration = Duration::from_millis(10);

/// キー操作を送ってから、クリップボードを元の中身に戻すまでの待ち時間。
///
/// 貼り付け先のアプリは、キー操作を受け取ってからクリップボードを読む。読む前に戻すと
/// 元の中身が貼り付けられる。ブラウザなど、読むまでが遅いアプリに合わせて長めに取る。
/// 文字が貼り付け先に現れるのはこの待ち時間の前なので、利用者が感じる遅延には入らない。
pub const WAIT_BEFORE_RESTORE: Duration = Duration::from_millis(200);

/// リモート操作のアプリへ貼り付けるとき、クリップボードに置いてからキー操作を送るまでの
/// 待ち時間。リモート操作のアプリはクリップボードの変化を見つけてからリモート先へ知らせる。
/// 知らせが届く前に貼り付けると、リモート先では前の中身が貼り付けられる。
pub const WAIT_BEFORE_REMOTE_KEYS: Duration = Duration::from_millis(500);

/// 修飾キーを押してから V を押すまで、V を離してから修飾キーを離すまでの時間。
/// リモート操作のアプリが修飾キーの押下をリモート先へ先に送り終える余裕のため。
pub const MODIFIER_GAP: Duration = Duration::from_millis(50);

/// リモート操作と仮想マシンのアプリ(バンドル ID)。リモート先は Windows を主に想定し、
/// 貼り付けは Control と V にする。
///
/// これらのアプリは修飾キーの状態を、修飾キーそのものの押下と離しのキー操作から読む。
/// V のキー操作に Command の修飾の印を付けただけでは修飾が伝わらず、リモート先に「v」だけが
/// 入る。そのため修飾キーの押下と離しのキー操作も送る。
pub const REMOTE_APPS: &[&str] = &[
    // Windows App(旧 Microsoft Remote Desktop)と、その以前の版・ベータ版。
    "com.microsoft.rdc.macos",
    "com.microsoft.rdc.mac",
    "com.microsoft.rdc.osx.beta",
    "com.microsoft.rdc.macos.beta",
    // Citrix Workspace のリモート先の画面。
    "com.citrix.receiver.icaviewer.mac",
    // Omnissa(VMware)Horizon Client。
    "com.vmware.horizon",
    "com.omnissa.horizon.client.mac",
    // 仮想マシン。
    "com.vmware.fusion",
    "com.parallels.desktop.console",
    "org.virtualbox.app.VirtualBoxVM",
];

/// 貼り付けのキー操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasteKeys {
    /// Command と V。修飾は V のキー操作の印だけで伝える(macOS のアプリ)。
    CommandV,
    /// Control と V。Control の押下と離しのキー操作も送る(リモート操作のアプリ)。
    ControlV,
}

/// 前面のアプリがリモート操作か仮想マシンのアプリか。
fn is_remote_app(bundle_id: &str) -> bool {
    REMOTE_APPS.contains(&bundle_id)
}

/// 貼り付けの層を作る。常駐アプリが起動時に 1 回呼ぶ。
pub fn create() -> Box<dyn Paster> {
    #[cfg(target_os = "macos")]
    {
        Box::new(ClipboardPaster::new(macos::MacSystem::general()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        Box::new(UnsupportedPaster)
    }
}

/// 入力を受けている要素の役割と見立てを 1 行で返す。確かめる道具
/// (`examples/focus_check.rs`)が使う。入力欄の文字は読まない。
#[doc(hidden)]
pub fn describe_focus() -> String {
    #[cfg(target_os = "macos")]
    {
        let app = macos::frontmost_bundle_id();
        if is_remote_app(&app) {
            return format!("app={} -> remote (Control+V, kept on clipboard)", app);
        }
        match macos::focused_facts() {
            Some(facts) => format!(
                "app={} role={} subrole={} editing={} children={} -> {:?}",
                app,
                facts.role,
                facts.subrole,
                facts.text_editing,
                facts.children,
                focus::classify(&facts)
            ),
            None => format!("focused element not readable -> {:?}", Focus::Unknown),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        "not supported on this OS".to_string()
    }
}

/// 貼り付けの手順が OS に頼む操作。
trait System: Send {
    /// 退避したクリップボードの中身。
    type Saved;

    /// アクセシビリティ権限が許可済みか。
    fn accessibility_granted(&self) -> bool;

    /// いま入力を受けている欄が、キー入力を保護している(パスワード欄など)か。
    fn secure_input(&self) -> bool;

    /// 入力を受けている要素がパスワード欄(`AXSecureTextField`)か。読めなければ偽。
    fn secure_field(&mut self) -> bool {
        false
    }

    /// 入力を受けている要素が入力欄か。
    fn focus(&mut self) -> Focus;

    /// 前面のアプリのバンドル ID。分からなければ空。
    fn frontmost_app(&mut self) -> String;

    /// 前面のアプリ `app` をいったん常駐アプリにしてから戻す。リモート操作のアプリに
    /// クリップボードの変化をリモート先へ渡させるため。戻せなければ `Err`。
    fn switch_away_and_back(&mut self, app: &str) -> Result<(), String>;

    /// クリップボードの中身を、すべての項目のすべての種別について退避する。
    fn save(&mut self) -> Self::Saved;

    /// クリップボードを文字列だけにする。`transient` が真なら、一時的な中身であることを
    /// 示す種別を付ける。書き込んだ後の変更の通し番号を返す。
    fn put_text(&mut self, text: &str, transient: bool) -> Result<i64, String>;

    /// クリップボードの変更の通し番号。中身が替わるたびに増える。
    fn change_count(&self) -> i64;

    /// 退避した中身をクリップボードに戻す。
    fn restore(&mut self, saved: Self::Saved) -> Result<(), String>;

    /// 貼り付けのキー操作を送る。V は `hold` のあいだ押す。
    fn send_paste_keys(&mut self, keys: PasteKeys, hold: Duration) -> Result<(), String>;

    /// 待つ。
    fn sleep(&mut self, duration: Duration);
}

/// クリップボードとキー操作による貼り付け。
struct ClipboardPaster<S: System> {
    system: S,
}

impl<S: System> ClipboardPaster<S> {
    fn new(system: S) -> Self {
        ClipboardPaster { system }
    }

    /// 貼り付けずに、整形済みテキストをクリップボードに残す。
    /// 利用者が自分で貼り付けるための中身なので、一時的な中身の種別は付けない。
    fn leave_on_clipboard(
        &mut self,
        text: &FormattedText,
        reason: &str,
    ) -> Result<PasteOutcome, LayerError> {
        self.system
            .put_text(text.as_str(), false)
            .map_err(internal)?;
        log::warn(Component::Paste.as_str(), reason);
        Ok(PasteOutcome::LeftOnClipboard)
    }

    /// 入力欄か分からないときの貼り付け。整形済みテキストを一時的な中身の目印なしで置き、
    /// キー操作を送って、元の中身には戻さない。
    fn paste_and_keep(&mut self, text: &FormattedText) -> Result<PasteOutcome, LayerError> {
        self.system
            .put_text(text.as_str(), false)
            .map_err(internal)?;
        self.system.sleep(WAIT_BEFORE_KEYS);
        if let Err(message) = self.system.send_paste_keys(PasteKeys::CommandV, KEY_HOLD) {
            log::warn(
                Component::Paste.as_str(),
                &format!("left on clipboard: could not send keys: {}", message),
            );
            return Ok(PasteOutcome::LeftOnClipboard);
        }
        log::info(
            Component::Paste.as_str(),
            "text field unknown; pasted and kept on clipboard",
        );
        Ok(PasteOutcome::Pasted)
    }

    /// リモート操作のアプリへの貼り付け。整形済みテキストを一時的な中身の目印なしで置き、
    /// 前面をいったん常駐アプリにしてから戻し、リモート先へ届くのを待ってから Control と V を
    /// 送り、元の中身には戻さない。
    /// リモート先はクリップボードを貼り付けのときに読みに来ることがあり、戻すと前の中身が
    /// 貼り付けられうる。リモート先で貼り付けられたかは分からないので、残しておく。
    /// 前面が戻らなければ、キー操作を別のアプリへ送らないよう、送らずに残す。
    fn paste_to_remote(
        &mut self,
        text: &FormattedText,
        app: &str,
    ) -> Result<PasteOutcome, LayerError> {
        self.system
            .put_text(text.as_str(), false)
            .map_err(internal)?;
        if let Err(message) = self.system.switch_away_and_back(app) {
            log::warn(
                Component::Paste.as_str(),
                &format!("left on clipboard: could not switch back: {}", message),
            );
            return Ok(PasteOutcome::LeftOnClipboard);
        }
        self.system.sleep(WAIT_BEFORE_REMOTE_KEYS);
        if let Err(message) = self.system.send_paste_keys(PasteKeys::ControlV, KEY_HOLD) {
            log::warn(
                Component::Paste.as_str(),
                &format!("left on clipboard: could not send keys: {}", message),
            );
            return Ok(PasteOutcome::LeftOnClipboard);
        }
        log::info(
            Component::Paste.as_str(),
            &format!(
                "remote app {}; switched away and back, pasted with Control+V and kept on clipboard",
                app
            ),
        );
        Ok(PasteOutcome::Pasted)
    }
}

impl<S: System> Paster for ClipboardPaster<S> {
    fn permission(&self) -> Permission {
        // macOS はアクセシビリティ権限について「未確認」と「未許可」を区別して返さない。
        if self.system.accessibility_granted() {
            Permission::Granted
        } else {
            Permission::Denied
        }
    }

    fn protected_target(&mut self) -> bool {
        self.system.secure_input()
            || (self.system.accessibility_granted() && self.system.secure_field())
    }

    fn copy_text(&mut self, text: &str) -> Result<(), LayerError> {
        self.system.put_text(text, false).map_err(internal)?;
        Ok(())
    }

    fn paste(&mut self, text: &FormattedText) -> Result<PasteOutcome, LayerError> {
        if !self.system.accessibility_granted() {
            return self.leave_on_clipboard(text, "left on clipboard: accessibility not granted");
        }
        if self.system.secure_input() {
            return self.leave_on_clipboard(text, "left on clipboard: secure input is on");
        }

        // リモート操作のアプリは、入力欄の見立てをしない。入力欄はリモート先にあり、
        // 手元から読めないからである。
        let app = self.system.frontmost_app();
        if is_remote_app(&app) {
            return self.paste_to_remote(text, &app);
        }

        match self.system.focus() {
            Focus::Field => {}
            Focus::NoField => {
                self.system
                    .put_text(text.as_str(), false)
                    .map_err(internal)?;
                log::info(Component::Paste.as_str(), "no text field; copied");
                return Ok(PasteOutcome::Copied);
            }
            Focus::Unknown => return self.paste_and_keep(text),
        }

        let saved = self.system.save();
        let written = self
            .system
            .put_text(text.as_str(), true)
            .map_err(internal)?;
        self.system.sleep(WAIT_BEFORE_KEYS);

        if let Err(message) = self.system.send_paste_keys(PasteKeys::CommandV, KEY_HOLD) {
            // 元の中身は捨て、整形済みテキストを残す。
            drop(saved);
            return self.leave_on_clipboard(
                text,
                &format!("left on clipboard: could not send keys: {}", message),
            );
        }

        self.system.sleep(WAIT_BEFORE_RESTORE);

        // 待っているあいだに利用者や他のアプリがクリップボードを替えていたら、
        // その中身を上書きしない。
        if self.system.change_count() == written {
            self.system.restore(saved).map_err(|message| {
                internal(format!(
                    "Pasted, but could not restore the previous clipboard contents: {}",
                    message
                ))
            })?;
        } else {
            log::info(
                Component::Paste.as_str(),
                "clipboard changed during paste; not restored",
            );
        }
        Ok(PasteOutcome::Pasted)
    }
}

fn internal(message: impl Into<String>) -> LayerError {
    LayerError::new(Component::Paste, ErrorKind::Internal, message)
}

/// 対応していない OS での実装。貼り付けようとすると「用意なし」を返す。
#[cfg(not(target_os = "macos"))]
struct UnsupportedPaster;

#[cfg(not(target_os = "macos"))]
impl Paster for UnsupportedPaster {
    fn permission(&self) -> Permission {
        Permission::Undetermined
    }

    fn paste(&mut self, _text: &FormattedText) -> Result<PasteOutcome, LayerError> {
        Err(LayerError::new(
            Component::Paste,
            ErrorKind::NotReady,
            "Pasting is not supported on this OS",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 代役。クリップボードの中身を文字列の並びで持ち、呼ばれた操作を記録する。
    struct FakeSystem {
        granted: bool,
        secure: bool,
        clipboard: Vec<String>,
        count: i64,
        calls: Vec<String>,
        fail_keys: bool,
        fail_restore: bool,
        /// 真なら、戻す前の待ち時間のあいだに他のアプリがクリップボードを替える。
        changed_by_other: bool,
        /// キー操作が届いた時点のクリップボードの中身(貼り付け先が貼るもの)。
        pasted: Option<Vec<String>>,
        /// 入力を受けている要素の見立て。
        focus: Focus,
        /// 前面のアプリのバンドル ID。
        app: String,
        /// 真なら、前面をいったん替えた後に戻せない。
        fail_switch: bool,
    }

    impl FakeSystem {
        fn new() -> Self {
            FakeSystem {
                granted: true,
                secure: false,
                clipboard: vec!["元の文字列".into(), "image/png:元の画像".into()],
                count: 7,
                calls: Vec::new(),
                fail_keys: false,
                fail_restore: false,
                changed_by_other: false,
                pasted: None,
                focus: Focus::Field,
                app: "com.apple.TextEdit".into(),
                fail_switch: false,
            }
        }
    }

    impl System for FakeSystem {
        type Saved = Vec<String>;

        fn accessibility_granted(&self) -> bool {
            self.granted
        }

        fn secure_input(&self) -> bool {
            self.secure
        }

        fn focus(&mut self) -> Focus {
            self.calls.push("focus".into());
            self.focus
        }

        fn frontmost_app(&mut self) -> String {
            self.app.clone()
        }

        fn switch_away_and_back(&mut self, app: &str) -> Result<(), String> {
            self.calls.push(format!("switch {}", app));
            if self.fail_switch {
                return Err("戻らない".into());
            }
            Ok(())
        }

        fn save(&mut self) -> Vec<String> {
            self.calls.push("save".into());
            self.clipboard.clone()
        }

        fn put_text(&mut self, text: &str, transient: bool) -> Result<i64, String> {
            self.calls.push(format!("put transient={}", transient));
            self.clipboard = vec![text.to_string()];
            self.count += 1;
            Ok(self.count)
        }

        fn change_count(&self) -> i64 {
            self.count
        }

        fn restore(&mut self, saved: Vec<String>) -> Result<(), String> {
            self.calls.push("restore".into());
            if self.fail_restore {
                return Err("書き込めない".into());
            }
            self.clipboard = saved;
            self.count += 1;
            Ok(())
        }

        fn send_paste_keys(&mut self, keys: PasteKeys, hold: Duration) -> Result<(), String> {
            let name = match keys {
                PasteKeys::CommandV => "keys",
                PasteKeys::ControlV => "keys control",
            };
            self.calls
                .push(format!("{} hold={}ms", name, hold.as_millis()));
            if self.fail_keys {
                return Err("作れない".into());
            }
            self.pasted = Some(self.clipboard.clone());
            Ok(())
        }

        fn sleep(&mut self, duration: Duration) {
            self.calls.push(format!("sleep {}ms", duration.as_millis()));
            if duration == WAIT_BEFORE_RESTORE && self.changed_by_other {
                self.clipboard = vec!["他のアプリの中身".into()];
                self.count += 1;
            }
        }
    }

    fn text() -> FormattedText {
        FormattedText::new("整形済みの文。")
    }

    #[test]
    fn secure_input_is_a_protected_target_and_copy_keeps_the_text() {
        let mut paster = ClipboardPaster::new(FakeSystem::new());
        assert!(!paster.protected_target());
        paster.system.secure = true;
        assert!(paster.protected_target());
        paster.copy_text("履歴の文").unwrap();
        assert_eq!(paster.system.clipboard, vec!["履歴の文".to_string()]);
        assert_eq!(paster.system.calls, vec!["put transient=false"]);
    }

    #[test]
    fn pastes_then_restores_everything() {
        let mut paster = ClipboardPaster::new(FakeSystem::new());
        assert_eq!(paster.paste(&text()).unwrap(), PasteOutcome::Pasted);
        let system = &paster.system;
        assert_eq!(
            system.calls,
            vec![
                "focus",
                "save",
                "put transient=true",
                "sleep 20ms",
                "keys hold=10ms",
                "sleep 200ms",
                "restore",
            ]
        );
        assert_eq!(system.pasted, Some(vec!["整形済みの文。".to_string()]));
        assert_eq!(system.clipboard, vec!["元の文字列", "image/png:元の画像"]);
    }

    #[test]
    fn total_wait_is_within_target() {
        let total = WAIT_BEFORE_KEYS + KEY_HOLD + WAIT_BEFORE_RESTORE;
        assert!(total <= Duration::from_millis(300), "{:?}", total);
    }

    #[test]
    fn without_permission_leaves_text_and_sends_no_keys() {
        let mut system = FakeSystem::new();
        system.granted = false;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(paster.permission(), Permission::Denied);
        assert_eq!(
            paster.paste(&text()).unwrap(),
            PasteOutcome::LeftOnClipboard
        );
        assert_eq!(paster.system.calls, vec!["put transient=false"]);
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn permission_granted_is_reported() {
        let paster = ClipboardPaster::new(FakeSystem::new());
        assert_eq!(paster.permission(), Permission::Granted);
    }

    #[test]
    fn secure_input_leaves_text_and_sends_no_keys() {
        let mut system = FakeSystem::new();
        system.secure = true;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(
            paster.paste(&text()).unwrap(),
            PasteOutcome::LeftOnClipboard
        );
        assert_eq!(paster.system.calls, vec!["put transient=false"]);
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn key_failure_leaves_text_without_transient_mark() {
        let mut system = FakeSystem::new();
        system.fail_keys = true;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(
            paster.paste(&text()).unwrap(),
            PasteOutcome::LeftOnClipboard
        );
        assert_eq!(paster.system.calls.last().unwrap(), "put transient=false");
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn does_not_overwrite_a_clipboard_changed_by_another_app() {
        let mut system = FakeSystem::new();
        system.changed_by_other = true;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(paster.paste(&text()).unwrap(), PasteOutcome::Pasted);
        assert!(!paster.system.calls.contains(&"restore".to_string()));
        assert_eq!(paster.system.clipboard, vec!["他のアプリの中身"]);
    }

    #[test]
    fn restore_failure_is_an_error_without_the_text() {
        let mut system = FakeSystem::new();
        system.fail_restore = true;
        let mut paster = ClipboardPaster::new(system);
        let error = paster.paste(&text()).unwrap_err();
        assert_eq!(error.component, Component::Paste);
        assert_eq!(error.kind, ErrorKind::Internal);
        assert!(!error.message.contains("整形済みの文"));
    }

    #[test]
    fn without_a_text_field_copies_and_sends_no_keys() {
        let mut system = FakeSystem::new();
        system.focus = Focus::NoField;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(paster.paste(&text()).unwrap(), PasteOutcome::Copied);
        assert_eq!(paster.system.calls, vec!["focus", "put transient=false"]);
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
        assert_eq!(paster.system.pasted, None);
    }

    #[test]
    fn unknown_focus_pastes_and_keeps_the_text() {
        let mut system = FakeSystem::new();
        system.focus = Focus::Unknown;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(paster.paste(&text()).unwrap(), PasteOutcome::Pasted);
        assert_eq!(
            paster.system.calls,
            vec![
                "focus",
                "put transient=false",
                "sleep 20ms",
                "keys hold=10ms"
            ]
        );
        assert_eq!(
            paster.system.pasted,
            Some(vec!["整形済みの文。".to_string()])
        );
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn unknown_focus_with_key_failure_leaves_the_text() {
        let mut system = FakeSystem::new();
        system.focus = Focus::Unknown;
        system.fail_keys = true;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(
            paster.paste(&text()).unwrap(),
            PasteOutcome::LeftOnClipboard
        );
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn remote_app_pastes_with_control_v_and_keeps_the_text() {
        let mut system = FakeSystem::new();
        system.app = "com.microsoft.rdc.macos".into();
        // 見立ては読まない。入力欄でないと出ても貼り付ける。
        system.focus = Focus::NoField;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(paster.paste(&text()).unwrap(), PasteOutcome::Pasted);
        assert_eq!(
            paster.system.calls,
            vec![
                "put transient=false",
                "switch com.microsoft.rdc.macos",
                "sleep 500ms",
                "keys control hold=10ms"
            ]
        );
        assert_eq!(
            paster.system.pasted,
            Some(vec!["整形済みの文。".to_string()])
        );
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn remote_app_that_does_not_come_back_gets_no_keys() {
        let mut system = FakeSystem::new();
        system.app = "com.microsoft.rdc.macos".into();
        system.fail_switch = true;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(
            paster.paste(&text()).unwrap(),
            PasteOutcome::LeftOnClipboard
        );
        assert_eq!(paster.system.pasted, None);
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn remote_app_with_key_failure_leaves_the_text() {
        let mut system = FakeSystem::new();
        system.app = "com.microsoft.rdc.macos".into();
        system.fail_keys = true;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(
            paster.paste(&text()).unwrap(),
            PasteOutcome::LeftOnClipboard
        );
        assert_eq!(paster.system.clipboard, vec!["整形済みの文。"]);
    }

    #[test]
    fn secure_input_in_a_remote_app_sends_no_keys() {
        let mut system = FakeSystem::new();
        system.app = "com.microsoft.rdc.macos".into();
        system.secure = true;
        let mut paster = ClipboardPaster::new(system);
        assert_eq!(
            paster.paste(&text()).unwrap(),
            PasteOutcome::LeftOnClipboard
        );
        assert_eq!(paster.system.calls, vec!["put transient=false"]);
    }

    #[test]
    fn other_apps_are_not_remote() {
        assert!(is_remote_app("com.microsoft.rdc.macos"));
        assert!(!is_remote_app("com.apple.TextEdit"));
        assert!(!is_remote_app("com.apple.ScreenSharing"));
        assert!(!is_remote_app(""));
    }

    #[test]
    fn create_returns_a_paster() {
        let paster = create();
        // 権限の状態は端末によるので、呼べることだけを確かめる。
        let _ = paster.permission();
    }
}
