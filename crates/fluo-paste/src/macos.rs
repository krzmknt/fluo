//! macOS の実装。
//!
//! クリップボードは NSPasteboard、キー操作は CGEvent、アクセシビリティ権限は
//! AXIsProcessTrusted、キー入力の保護の有無は IsSecureEventInputEnabled を直接呼ぶ。
//! どれも制御部のスレッド(メインスレッドではない)から呼べる。

use std::ffi::c_void;
use std::time::Duration;

use fluo_core::log;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSData, NSString};

use crate::focus::{classify, Facts, Focus};
use crate::{PasteKeys, System};

/// 文字列の種別。
const TYPE_TEXT: &str = "public.utf8-plain-text";

/// 一時的な中身であることを示す種別(nspasteboard.org の取り決め)。
/// クリップボードの履歴を取るアプリは、この種別が付いた中身を記録しない。
const TYPE_TRANSIENT: &str = "org.nspasteboard.TransientType";

/// V のキーの番号(kVK_ANSI_V)。キーの位置を指すので、V が別の位置にある配列
/// (Dvorak など)では貼り付けにならない。
const KEY_V: u16 = 9;

/// Command の修飾(kCGEventFlagMaskCommand)。
const FLAG_COMMAND: u64 = 1 << 20;

/// Control の修飾(kCGEventFlagMaskControl)。
const FLAG_CONTROL: u64 = 1 << 18;

/// 左の Control が押されていることを示す、キーごとの印(NX_DEVICELCTLKEYMASK)。
/// 実際のキーボードで左の Control を押すと、Control の修飾に加えてこの印が付く。
/// リモート操作のアプリは左右どちらの Control かをこの印で見分けてリモート先へ送るので、
/// 印がないと Control の押下として扱われない。
const FLAG_DEVICE_LEFT_CONTROL: u64 = 0x0000_0001;

/// 実際のキーボードのキー操作に付く印(NX_NONCOALSESCEDMASK)。
const FLAG_NON_COALESCED: u64 = 0x0000_0100;

/// 左の Control を押している間の、実際のキーボードと同じ修飾の印。
const FLAGS_LEFT_CONTROL_DOWN: u64 = FLAG_CONTROL | FLAG_DEVICE_LEFT_CONTROL | FLAG_NON_COALESCED;

/// 修飾キーを何も押していないときの、実際のキーボードと同じ修飾の印。
const FLAGS_NONE: u64 = FLAG_NON_COALESCED;

/// 左の Control のキーの番号(kVK_Control)。
const KEY_CONTROL: u16 = 59;

/// 修飾キーの押下・離しのキー操作の種類(kCGEventFlagsChanged)。実際のキーボードで
/// 修飾キーを押すと、この種類のキー操作が届く。
const EVENT_FLAGS_CHANGED: u32 = 12;

/// キー操作の出どころの状態(kCGEventSourceStatePrivate)。実際のキーボードの状態と
/// 切り離されるので、押されたままの修飾キーが混ざらない。
const SOURCE_STATE_PRIVATE: i32 = -1;

/// キー操作を差し込む場所(kCGSessionEventTap)。
const TAP_SESSION: u32 = 1;

/// キー操作の出どころの状態(kCGEventSourceStateHIDSystemState)。送ったキー操作が、
/// 実際のキーボードと同じく OS 全体の修飾キーの状態に入る。
const SOURCE_STATE_HID: i32 = 1;

/// キー操作を差し込む場所(kCGHIDEventTap)。実際のキーボードのキー操作が入る場所で、
/// ここに送ると OS 全体の修飾キーの状態が替わる。
const TAP_HID: u32 = 0;

#[link(name = "AppKit", kind = "framework")]
extern "C" {}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementCreateSystemWide() -> *const c_void;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *mut *const c_void,
    ) -> i32;
    fn AXUIElementIsAttributeSettable(
        element: *const c_void,
        attribute: *const c_void,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementGetAttributeValueCount(
        element: *const c_void,
        attribute: *const c_void,
        count: *mut isize,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(element: *const c_void, seconds: f32) -> i32;
    fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
    fn AXUIElementSetAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *const c_void,
    ) -> i32;
    fn CGEventSourceCreate(state: i32) -> *mut c_void;
    fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventSetType(event: *mut c_void, kind: u32);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(object: *const c_void);
    fn CFGetTypeID(object: *const c_void) -> usize;
    fn CFStringGetTypeID() -> usize;
    static kCFBooleanTrue: *const c_void;
}

/// 入力欄の読み取りで、1 回の問い合わせを待つ上限(秒)。応答の遅いアプリで貼り付けを
/// 待たせすぎない。超えたら「分からない」として扱う。
const AX_TIMEOUT_SECONDS: f32 = 0.25;

/// 持ち主の CF の値。落とすときに解放する。
struct Owned(*const c_void);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

impl Owned {
    /// 属性の値。取れなければ `None`。
    fn attribute(&self, name: &str) -> Option<Owned> {
        let name = NSString::from_str(name);
        let mut value: *const c_void = std::ptr::null();
        let code = unsafe {
            AXUIElementCopyAttributeValue(self.0, &*name as *const NSString as _, &mut value)
        };
        if code == 0 && !value.is_null() {
            Some(Owned(value))
        } else {
            if !value.is_null() {
                unsafe { CFRelease(value) };
            }
            None
        }
    }

    /// 文字列の属性の値。取れなければ空。
    fn string(&self, name: &str) -> String {
        let Some(value) = self.attribute(name) else {
            return String::new();
        };
        unsafe {
            if CFGetTypeID(value.0) != CFStringGetTypeID() {
                return String::new();
            }
            (*(value.0 as *const NSString)).to_string()
        }
    }

    fn settable(&self, name: &str) -> bool {
        let name = NSString::from_str(name);
        let mut settable: u8 = 0;
        let code = unsafe {
            AXUIElementIsAttributeSettable(self.0, &*name as *const NSString as _, &mut settable)
        };
        code == 0 && settable != 0
    }

    fn count(&self, name: &str) -> usize {
        let name = NSString::from_str(name);
        let mut count: isize = 0;
        let code = unsafe {
            AXUIElementGetAttributeValueCount(self.0, &*name as *const NSString as _, &mut count)
        };
        if code == 0 {
            count.max(0) as usize
        } else {
            0
        }
    }
}

/// 入力を受けている要素を読む。取れなければ `None`。
/// 入力欄の文字は読まない(役割と、書き換えられるかと、子の数だけを読む)。
pub(crate) fn focused_facts() -> Option<Facts> {
    autoreleasepool(|_| {
        let system = Owned(unsafe { AXUIElementCreateSystemWide() });
        if system.0.is_null() {
            return None;
        }
        unsafe { AXUIElementSetMessagingTimeout(system.0, AX_TIMEOUT_SECONDS) };
        let element = system.attribute("AXFocusedUIElement").or_else(|| {
            // システム全体から取れなければ、前面のアプリから取る。
            let app = system.attribute("AXFocusedApplication")?;
            unsafe { AXUIElementSetMessagingTimeout(app.0, AX_TIMEOUT_SECONDS) };
            app.attribute("AXFocusedUIElement")
        })?;
        unsafe { AXUIElementSetMessagingTimeout(element.0, AX_TIMEOUT_SECONDS) };
        Some(Facts {
            role: element.string("AXRole"),
            subrole: element.string("AXSubrole"),
            text_editing: element.attribute("AXEditableAncestor").is_some()
                || element.settable("AXSelectedTextRange"),
            children: element.count("AXChildren"),
        })
    })
}

/// 前面のアプリのバンドル ID。分からなければ空。
pub(crate) fn frontmost_bundle_id() -> String {
    autoreleasepool(|_| unsafe {
        let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        let app: Option<Retained<AnyObject>> = msg_send![&*workspace, frontmostApplication];
        let Some(app) = app else {
            return String::new();
        };
        let bundle: Option<Retained<NSString>> = msg_send![&*app, bundleIdentifier];
        bundle.map(|id| id.to_string()).unwrap_or_default()
    })
}

/// 前面が `app` と同じ(`same`)か違うかになるまで、`limit` まで待つ。
fn wait_frontmost(app: &str, same: bool, limit: Duration) -> bool {
    let start = std::time::Instant::now();
    loop {
        if (frontmost_bundle_id() == app) == same {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// アプリを前面にする。アクセシビリティの読み取りで前面の印(AXFrontmost)を立て、
/// ほかのアプリを無視して前面にする指定(NSApplicationActivateIgnoringOtherApps)でも頼む。
/// 手元で確かめると、この 2 つを合わせると前面が替わった(`examples/clipboard_probe.rs`)。
unsafe fn activate(app: &AnyObject) {
    let pid: i32 = msg_send![app, processIdentifier];
    let element = AXUIElementCreateApplication(pid);
    if !element.is_null() {
        let name = NSString::from_str("AXFrontmost");
        AXUIElementSetAttributeValue(element, cf(&name), kCFBooleanTrue);
        CFRelease(element);
    }
    let _: bool = msg_send![app, activateWithOptions: ACTIVATE_IGNORING_OTHER_APPS];
}

/// 前面のアプリをいったん常駐アプリにしてから戻す。
///
/// 前面のまま整形済みテキストを置いて Control と V を送ると、Windows App のリモート先には
/// 前の中身が貼り付けられた(2026-12-13、利用者の実機)。Windows App は手元のクリップボードの
/// 変化を、前面になったときにリモート先へ渡すと見立てている(実機では確かめていない)。常駐アプリはウィンドウを持たないので、
/// 前面にしても画面は替わらず、全画面のリモート先でも別の画面(Space)へ移らない。
/// 前面が戻ったと確かめられなければ `Err` を返す(キー操作を別のアプリへ送らないため)。
pub(crate) fn switch_away_and_back(app_id: &str) -> Result<(), String> {
    autoreleasepool(|_| unsafe {
        let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        let app: Option<Retained<AnyObject>> = msg_send![&*workspace, frontmostApplication];
        let Some(app) = app else {
            return Err("no frontmost app".to_string());
        };
        let me: Retained<AnyObject> = msg_send![class!(NSRunningApplication), currentApplication];
        activate(&me);
        let away = wait_frontmost(app_id, false, FRONTMOST_LIMIT);
        activate(&app);
        if !wait_frontmost(app_id, true, FRONTMOST_LIMIT) {
            return Err(format!("{} did not come back to the front", app_id));
        }
        if !away {
            log::warn("paste", "could not switch away from the remote app");
        }
        Ok(())
    })
}

/// 前面のアプリが替わるのを待つ上限。
const FRONTMOST_LIMIT: Duration = Duration::from_millis(500);

/// NSApplicationActivateIgnoringOtherApps。
const ACTIVATE_IGNORING_OTHER_APPS: usize = 1 << 1;

fn cf(string: &NSString) -> *const c_void {
    string as *const NSString as *const c_void
}

/// 1 つのキー操作を作って `tap` へ送る。`flags_changed` なら修飾キーの押下・離しの種類にする。
unsafe fn post_key(
    source: *mut c_void,
    tap: u32,
    key: u16,
    down: bool,
    flags: u64,
    flags_changed: bool,
) -> Result<(), String> {
    let event = CGEventCreateKeyboardEvent(source, key, down);
    if event.is_null() {
        return Err("Could not create the keystroke".to_string());
    }
    if flags_changed {
        CGEventSetType(event, EVENT_FLAGS_CHANGED);
    }
    CGEventSetFlags(event, flags);
    CGEventPost(tap, event);
    CFRelease(event);
    Ok(())
}

/// Control の押下、V の押下と離し、Control の離しを順に送る。
///
/// リモート操作のアプリは修飾キーの状態を、修飾キーそのもののキー操作や OS 全体の修飾キーの
/// 状態から読むので、V の印だけでは足りない。実際のキーボードと同じ場所(HID)へ送る。
/// 手元で確かめると、利用者のセッションへ送った Control は OS 全体の修飾キーの状態に入らず、
/// 入るまでの時間もばらついたが、HID へ送ると毎回入った(`examples/modifier_check.rs`)。
/// 修飾の印は実際のキーボードと同じく、左の Control の印(`FLAG_DEVICE_LEFT_CONTROL`)まで付ける。
/// Control の修飾だけでは、Windows App のリモート先に「v」だけが入った(2026-12-13、利用者の実機)。
/// 途中で失敗しても Control は離す。
unsafe fn post_control_v(hold: Duration) -> Result<(), String> {
    let source = CGEventSourceCreate(SOURCE_STATE_HID);
    if source.is_null() {
        return Err("Could not create the keystroke event source".to_string());
    }
    let down = FLAGS_LEFT_CONTROL_DOWN;
    let result = post_key(source, TAP_HID, KEY_CONTROL, true, down, true).and_then(|()| {
        std::thread::sleep(crate::MODIFIER_GAP);
        let pressed = post_key(source, TAP_HID, KEY_V, true, down, false).and_then(|()| {
            std::thread::sleep(hold);
            post_key(source, TAP_HID, KEY_V, false, down, false)
        });
        std::thread::sleep(crate::MODIFIER_GAP);
        let released = post_key(source, TAP_HID, KEY_CONTROL, false, FLAGS_NONE, true);
        pressed.and(released)
    });
    CFRelease(source);
    result
}

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

/// 1 つの項目の中身。種別とデータの組の並び。
type SavedItem = Vec<(Retained<NSString>, Retained<NSData>)>;

/// macOS への操作。
pub(crate) struct MacSystem {
    /// 使うクリップボードの名前。`None` は利用者のクリップボード。
    /// テストは名前つきの別のクリップボードを使い、利用者の中身に触れない。
    pasteboard_name: Option<String>,
    /// 最後に戻した中身と、戻した直後の変更の通し番号。
    ///
    /// 戻した中身はこのプロセスが持ち主になる。持ち主がメインスレッド以外から自分の中身を
    /// 読み出すと OS が警告を出すので、次の退避のときに通し番号が同じなら、読み出さずに
    /// これを使う。
    kept: Option<(i64, Kept)>,
}

/// 戻した中身の控え。
struct Kept(Vec<SavedItem>);

// 中身は書き換えられない NSString と NSData だけで、どちらもスレッドをまたいで使える。
unsafe impl Send for Kept {}

impl MacSystem {
    /// 利用者のクリップボードを使う。
    pub(crate) fn general() -> Self {
        MacSystem {
            pasteboard_name: None,
            kept: None,
        }
    }

    #[cfg(test)]
    fn named(name: &str) -> Self {
        MacSystem {
            pasteboard_name: Some(name.to_string()),
            kept: None,
        }
    }

    /// 退避した中身をクリップボードに書く。
    fn write_items(&self, saved: &[SavedItem]) -> Result<(), String> {
        autoreleasepool(|_| {
            let pasteboard = self.pasteboard();
            let _: isize = unsafe { msg_send![&*pasteboard, clearContents] };
            // 項目が 1 つ(ほとんどの場合)なら、項目を作らずにクリップボードへ直接書く。
            if let [entries] = saved {
                for (kind, data) in entries {
                    let set: bool =
                        unsafe { msg_send![&*pasteboard, setData: &**data, forType: &**kind] };
                    if !set {
                        return Err(format!("Could not restore clipboard type {}", kind));
                    }
                }
                return Ok(());
            }
            if saved.is_empty() {
                return Ok(());
            }
            let mut items: Vec<Retained<AnyObject>> = Vec::with_capacity(saved.len());
            for entries in saved {
                let item: Retained<AnyObject> = unsafe { msg_send![class!(NSPasteboardItem), new] };
                for (kind, data) in entries {
                    let set: bool =
                        unsafe { msg_send![&*item, setData: &**data, forType: &**kind] };
                    if !set {
                        return Err(format!("Could not restore clipboard type {}", kind));
                    }
                }
                items.push(item);
            }
            let array = NSArray::from_retained_slice(&items);
            let written: bool = unsafe { msg_send![&*pasteboard, writeObjects: &*array] };
            if written {
                Ok(())
            } else {
                Err("Could not write to the clipboard".to_string())
            }
        })
    }

    fn pasteboard(&self) -> Retained<AnyObject> {
        match &self.pasteboard_name {
            None => unsafe { msg_send![class!(NSPasteboard), generalPasteboard] },
            Some(name) => {
                let name = NSString::from_str(name);
                unsafe { msg_send![class!(NSPasteboard), pasteboardWithName: &*name] }
            }
        }
    }
}

impl System for MacSystem {
    type Saved = Vec<SavedItem>;

    fn accessibility_granted(&self) -> bool {
        unsafe { AXIsProcessTrusted() != 0 }
    }

    fn secure_input(&self) -> bool {
        unsafe { IsSecureEventInputEnabled() != 0 }
    }

    fn secure_field(&mut self) -> bool {
        focused_facts().is_some_and(|facts| facts.subrole == "AXSecureTextField")
    }

    fn focus(&mut self) -> Focus {
        match focused_facts() {
            Some(facts) => {
                let focus = classify(&facts);
                log::info(
                    "paste",
                    &format!(
                        "focus role={} subrole={} editing={} children={} -> {:?}",
                        facts.role, facts.subrole, facts.text_editing, facts.children, focus
                    ),
                );
                focus
            }
            None => {
                log::info("paste", "focus not readable -> Unknown");
                Focus::Unknown
            }
        }
    }

    fn save(&mut self) -> Vec<SavedItem> {
        if let Some((count, kept)) = &self.kept {
            if *count == self.change_count() {
                return kept.0.clone();
            }
        }
        self.kept = None;
        autoreleasepool(|_| {
            let pasteboard = self.pasteboard();
            let items: Option<Retained<NSArray<AnyObject>>> =
                unsafe { msg_send![&*pasteboard, pasteboardItems] };
            let Some(items) = items else {
                return Vec::new();
            };
            let mut saved = Vec::new();
            for item in items.iter() {
                let types: Retained<NSArray<NSString>> = unsafe { msg_send![&*item, types] };
                let mut entries: SavedItem = Vec::new();
                for kind in types.iter() {
                    // 中身を後から用意する種別も、ここで読むことで実体になる。
                    let data: Option<Retained<NSData>> =
                        unsafe { msg_send![&*item, dataForType: &*kind] };
                    if let Some(data) = data {
                        entries.push((kind, data));
                    }
                }
                if !entries.is_empty() {
                    saved.push(entries);
                }
            }
            saved
        })
    }

    fn put_text(&mut self, text: &str, transient: bool) -> Result<i64, String> {
        autoreleasepool(|_| {
            let pasteboard = self.pasteboard();
            let _: isize = unsafe { msg_send![&*pasteboard, clearContents] };
            let written: bool = unsafe {
                msg_send![
                    &*pasteboard,
                    setString: &*NSString::from_str(text),
                    forType: &*NSString::from_str(TYPE_TEXT)
                ]
            };
            if !written {
                return Err("Could not write to the clipboard".to_string());
            }
            if transient {
                let marked: bool = unsafe {
                    msg_send![
                        &*pasteboard,
                        setString: &*NSString::from_str(""),
                        forType: &*NSString::from_str(TYPE_TRANSIENT)
                    ]
                };
                if !marked {
                    return Err("Could not mark the clipboard contents as transient".to_string());
                }
            }
            let count: isize = unsafe { msg_send![&*pasteboard, changeCount] };
            Ok(count as i64)
        })
    }

    fn change_count(&self) -> i64 {
        autoreleasepool(|_| {
            let pasteboard = self.pasteboard();
            let count: isize = unsafe { msg_send![&*pasteboard, changeCount] };
            count as i64
        })
    }

    fn restore(&mut self, saved: Vec<SavedItem>) -> Result<(), String> {
        self.kept = None;
        self.write_items(&saved)?;
        self.kept = Some((self.change_count(), Kept(saved)));
        Ok(())
    }

    fn frontmost_app(&mut self) -> String {
        frontmost_bundle_id()
    }

    fn switch_away_and_back(&mut self, app: &str) -> Result<(), String> {
        switch_away_and_back(app)
    }

    fn send_paste_keys(&mut self, keys: PasteKeys, hold: Duration) -> Result<(), String> {
        unsafe {
            if keys == PasteKeys::ControlV {
                return post_control_v(hold);
            }
            let source = CGEventSourceCreate(SOURCE_STATE_PRIVATE);
            if source.is_null() {
                return Err("Could not create the keystroke event source".to_string());
            }
            let down = CGEventCreateKeyboardEvent(source, KEY_V, true);
            let up = CGEventCreateKeyboardEvent(source, KEY_V, false);
            let result = if down.is_null() || up.is_null() {
                Err("Could not create the keystroke".to_string())
            } else {
                // 修飾を Command だけに決める。押されたままの Control や Option は付かない。
                CGEventSetFlags(down, FLAG_COMMAND);
                CGEventSetFlags(up, FLAG_COMMAND);
                CGEventPost(TAP_SESSION, down);
                std::thread::sleep(hold);
                CGEventPost(TAP_SESSION, up);
                Ok(())
            };
            if !down.is_null() {
                CFRelease(down);
            }
            if !up.is_null() {
                CFRelease(up);
            }
            CFRelease(source);
            result
        }
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    /// テストごとの名前つきクリップボード。終わったら OS から消す。
    struct Scratch {
        system: MacSystem,
    }

    impl Scratch {
        fn new() -> Self {
            let name = format!(
                "fluo-paste-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            );
            let scratch = Scratch {
                system: MacSystem::named(&name),
            };
            let pasteboard = scratch.system.pasteboard();
            let _: isize = unsafe { msg_send![&*pasteboard, clearContents] };
            scratch
        }

        fn set(&self, kind: &str, bytes: &[u8]) {
            let pasteboard = self.system.pasteboard();
            let data = NSData::with_bytes(bytes);
            let set: bool = unsafe {
                msg_send![&*pasteboard, setData: &*data, forType: &*NSString::from_str(kind)]
            };
            assert!(set, "{}", kind);
        }

        fn get(&self, kind: &str) -> Option<Vec<u8>> {
            let pasteboard = self.system.pasteboard();
            let data: Option<Retained<NSData>> =
                unsafe { msg_send![&*pasteboard, dataForType: &*NSString::from_str(kind)] };
            data.map(|data| data.to_vec())
        }

        fn types(&self) -> Vec<String> {
            let pasteboard = self.system.pasteboard();
            let types: Option<Retained<NSArray<NSString>>> =
                unsafe { msg_send![&*pasteboard, types] };
            types
                .map(|types| types.iter().map(|kind| kind.to_string()).collect())
                .unwrap_or_default()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let pasteboard = self.system.pasteboard();
            let _: () = unsafe { msg_send![&*pasteboard, releaseGlobally] };
        }
    }

    #[test]
    fn text_is_written_with_the_transient_mark() {
        let mut scratch = Scratch::new();
        let before = scratch.system.change_count();
        let written = scratch.system.put_text("日本語の文。", true).unwrap();
        assert!(written > before);
        assert_eq!(scratch.system.change_count(), written);
        assert_eq!(scratch.get(TYPE_TEXT).unwrap(), "日本語の文。".as_bytes());
        assert!(scratch.types().iter().any(|kind| kind == TYPE_TRANSIENT));
    }

    #[test]
    fn text_left_for_the_user_has_no_transient_mark() {
        let mut scratch = Scratch::new();
        scratch.system.put_text("日本語の文。", false).unwrap();
        assert_eq!(scratch.get(TYPE_TEXT).unwrap(), "日本語の文。".as_bytes());
        assert!(!scratch.types().iter().any(|kind| kind == TYPE_TRANSIENT));
    }

    #[test]
    fn saves_and_restores_text_image_and_rich_text() {
        let mut scratch = Scratch::new();
        let png: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        let rtf = br"{\rtf1\ansi {\b bold}}";
        scratch.set(TYPE_TEXT, "元の文字列".as_bytes());
        scratch.set("public.png", &png);
        scratch.set("public.rtf", rtf);
        scratch.set("public.file-url", b"file:///tmp/fluo-paste-test.txt");

        let saved = scratch.system.save();
        scratch.system.put_text("整形済みの文。", true).unwrap();
        assert!(scratch.get("public.png").is_none());

        scratch.system.restore(saved).unwrap();
        assert_eq!(scratch.get(TYPE_TEXT).unwrap(), "元の文字列".as_bytes());
        assert_eq!(scratch.get("public.png").unwrap(), png);
        assert_eq!(scratch.get("public.rtf").unwrap(), rtf);
        assert_eq!(
            scratch.get("public.file-url").unwrap(),
            b"file:///tmp/fluo-paste-test.txt"
        );
        assert!(!scratch.types().iter().any(|kind| kind == TYPE_TRANSIENT));
    }

    #[test]
    fn second_save_reuses_the_restored_contents_until_the_clipboard_changes() {
        let mut scratch = Scratch::new();
        scratch.set(TYPE_TEXT, "元の文字列".as_bytes());
        let saved = scratch.system.save();
        scratch.system.put_text("一回め。", true).unwrap();
        scratch.system.restore(saved).unwrap();
        assert!(scratch.system.kept.is_some());

        let again = scratch.system.save();
        assert_eq!(again[0][0].1.to_vec(), "元の文字列".as_bytes());

        // 他の書き込みで通し番号が進むと、控えは使わず読み直す。
        let pasteboard = scratch.system.pasteboard();
        let _: isize = unsafe { msg_send![&*pasteboard, clearContents] };
        scratch.set(TYPE_TEXT, "新しい文字列".as_bytes());
        let fresh = scratch.system.save();
        assert!(scratch.system.kept.is_none());
        assert_eq!(fresh[0][0].1.to_vec(), "新しい文字列".as_bytes());
    }

    #[test]
    fn restoring_an_empty_clipboard_leaves_it_empty() {
        let mut scratch = Scratch::new();
        let saved = scratch.system.save();
        assert!(saved.is_empty());
        scratch.system.put_text("整形済みの文。", true).unwrap();
        scratch.system.restore(saved).unwrap();
        assert!(scratch.get(TYPE_TEXT).is_none());
    }

    #[test]
    fn saves_and_restores_several_items() {
        let mut scratch = Scratch::new();
        let pasteboard = scratch.system.pasteboard();
        let mut items: Vec<Retained<AnyObject>> = Vec::new();
        for name in ["一つめ", "二つめ"] {
            let item: Retained<AnyObject> = unsafe { msg_send![class!(NSPasteboardItem), new] };
            let _: bool = unsafe {
                msg_send![
                    &*item,
                    setString: &*NSString::from_str(name),
                    forType: &*NSString::from_str(TYPE_TEXT)
                ]
            };
            items.push(item);
        }
        let array = NSArray::from_retained_slice(&items);
        let written: bool = unsafe { msg_send![&*pasteboard, writeObjects: &*array] };
        assert!(written);

        let saved = scratch.system.save();
        assert_eq!(saved.len(), 2);
        scratch.system.put_text("整形済みの文。", true).unwrap();
        scratch.system.restore(saved).unwrap();
        let restored = scratch.system.save();
        assert_eq!(restored.len(), 2);
        assert_eq!(restored[1][0].1.to_vec(), "二つめ".as_bytes());
    }
}
