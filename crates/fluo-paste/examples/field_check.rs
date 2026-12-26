//! 入力先アプリの入力欄で、逐次の書き込みに要る操作ができるかを実機で確かめるプログラム。
//!
//! 使い方: `cargo run -p fluo-paste --example field_check -- [待つ秒数] [--read-only] [--app-ax]`
//!
//! 起動したら、待つ秒数(既定は 5 秒)のあいだに確かめる入力欄へカーソルを置く。
//! 次を順に試して、結果を表示する。
//!
//! 1. 入力欄の読み取り(文字数、カーソル位置、選ばれている範囲)。キー入力の保護、
//!    検索欄かどうか、変換中の文字の有無、入力ソース、押されている修飾キーも表示する。
//! 2. カーソル位置への書き足し(入力欄に直接頼む)。
//! 3. 位置を指定した選択と、選んだ文字の読み取り。
//! 4. 置き換え(入力欄に直接頼む手段)と読み直し。
//! 5. 置き換え(選んだ範囲へ貼り付けのキー操作で貼る手段)と読み直し。
//! 6. 後片付け(試験の文字を消し、入力欄を元の文字数に戻す)。
//!
//! 書き込むのは試験の文字だけで、元からある文字には触れない。選ばれている範囲が
//! あるときは、書き込みの試験を省く。入力欄の文字は表示もせず、ファイルにも残さない。
//! 比べた結果(一致したか)と文字数だけを表示する。
//!
//! `--read-only` は 1 だけを行う。`--app-ax` は、入力欄が読めないときに、アプリが持つ
//! 読み取りの機能(Chrome の AXEnhancedUserInterface、Electron の AXManualAccessibility)を
//! オンにして読み直す。オンにしたままにはせず、終わりにオフへ戻す。
//!
//! アクセシビリティ権限は、このプログラムを起動した端末のアプリに対して許可する。

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macOS でだけ動く。");
}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::time::Duration;

    use fluo_core::FormattedText;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::{NSArray, NSString};

    type CFTypeRef = *const c_void;
    type AXUIElementRef = *const c_void;
    type AXError = i32;

    const AX_SUCCESS: AXError = 0;
    const AX_VALUE_CFRANGE: u32 = 4;
    const KEY_DELETE: u16 = 51;
    const SOURCE_STATE_PRIVATE: i32 = -1;
    const SOURCE_STATE_COMBINED: i32 = 0;
    const TAP_SESSION: u32 = 1;

    /// 書き足す試験の文字。絵文字を含め、位置の単位(UTF-16)を確かめる。
    const PROBE_INSERT: &str = "[fluo]試験😀";
    /// 入力欄に直接頼んで置き換える文字。
    const PROBE_DIRECT: &str = "[fluo]置換A";
    /// 貼り付けのキー操作で置き換える文字。
    const PROBE_PASTE: &str = "[fluo]置換B";

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct CFRange {
        location: isize,
        length: isize,
    }

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateSystemWide() -> AXUIElementRef;
        fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
        fn AXUIElementCopyAttributeValue(
            e: AXUIElementRef,
            a: CFTypeRef,
            v: *mut CFTypeRef,
        ) -> AXError;
        fn AXUIElementSetAttributeValue(e: AXUIElementRef, a: CFTypeRef, v: CFTypeRef) -> AXError;
        fn AXUIElementIsAttributeSettable(e: AXUIElementRef, a: CFTypeRef, s: *mut u8) -> AXError;
        fn AXUIElementCopyAttributeNames(e: AXUIElementRef, names: *mut CFTypeRef) -> AXError;
        fn AXUIElementCopyParameterizedAttributeNames(
            e: AXUIElementRef,
            names: *mut CFTypeRef,
        ) -> AXError;
        fn AXUIElementCopyParameterizedAttributeValue(
            e: AXUIElementRef,
            a: CFTypeRef,
            p: CFTypeRef,
            v: *mut CFTypeRef,
        ) -> AXError;
        fn AXUIElementGetPid(e: AXUIElementRef, pid: *mut i32) -> AXError;
        fn AXUIElementSetMessagingTimeout(e: AXUIElementRef, seconds: f32) -> AXError;
        fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
        fn AXValueGetValue(v: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
        fn AXIsProcessTrusted() -> u8;
        fn CGEventSourceCreate(state: i32) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(object: CFTypeRef);
        fn CFGetTypeID(object: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(n: CFTypeRef, kind: isize, out: *mut c_void) -> u8;
        static kCFBooleanTrue: CFTypeRef;
        static kCFBooleanFalse: CFTypeRef;
    }

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn IsSecureEventInputEnabled() -> u8;
        fn TISCopyCurrentKeyboardInputSource() -> CFTypeRef;
        fn TISGetInputSourceProperty(source: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
        static kTISPropertyInputSourceID: CFTypeRef;
    }

    /// 持ち主の CF の値。落とすときに解放する。
    struct Cf(CFTypeRef);

    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn name(s: &str) -> Retained<NSString> {
        NSString::from_str(s)
    }

    fn ptr(s: &NSString) -> CFTypeRef {
        s as *const NSString as CFTypeRef
    }

    fn ax_error(code: AXError) -> &'static str {
        match code {
            0 => "成功",
            -25200 => "失敗",
            -25201 => "引数が不正",
            -25202 => "要素が不正",
            -25204 => "応答なし",
            -25205 => "属性に対応しない",
            -25206 => "動作に対応しない",
            -25211 => "API が無効",
            -25212 => "値なし",
            -25213 => "引数付き属性に対応しない",
            _ => "その他のエラー",
        }
    }

    /// 入力欄の要素。
    struct Element(Cf);

    impl Element {
        fn get(&self, attr: &str) -> Result<Cf, AXError> {
            let attr = name(attr);
            let mut value: CFTypeRef = std::ptr::null();
            let code = unsafe { AXUIElementCopyAttributeValue(self.0 .0, ptr(&attr), &mut value) };
            if code == AX_SUCCESS && !value.is_null() {
                Ok(Cf(value))
            } else if code == AX_SUCCESS {
                Err(-25212)
            } else {
                Err(code)
            }
        }

        fn string(&self, attr: &str) -> Result<String, AXError> {
            let value = self.get(attr)?;
            to_string(&value).ok_or(-25201)
        }

        fn range(&self, attr: &str) -> Result<CFRange, AXError> {
            let value = self.get(attr)?;
            let mut range = CFRange {
                location: 0,
                length: 0,
            };
            let ok = unsafe {
                AXValueGetValue(
                    value.0,
                    AX_VALUE_CFRANGE,
                    &mut range as *mut CFRange as *mut c_void,
                )
            };
            if ok != 0 {
                Ok(range)
            } else {
                Err(-25201)
            }
        }

        fn number(&self, attr: &str) -> Result<i64, AXError> {
            let value = self.get(attr)?;
            unsafe {
                if CFGetTypeID(value.0) != CFNumberGetTypeID() {
                    return Err(-25201);
                }
                let mut out: i64 = 0;
                // kCFNumberSInt64Type
                CFNumberGetValue(value.0, 4, &mut out as *mut i64 as *mut c_void);
                Ok(out)
            }
        }

        fn settable(&self, attr: &str) -> Result<bool, AXError> {
            let attr = name(attr);
            let mut out: u8 = 0;
            let code = unsafe { AXUIElementIsAttributeSettable(self.0 .0, ptr(&attr), &mut out) };
            if code == AX_SUCCESS {
                Ok(out != 0)
            } else {
                Err(code)
            }
        }

        fn set(&self, attr: &str, value: CFTypeRef) -> Result<(), AXError> {
            let attr = name(attr);
            let code = unsafe { AXUIElementSetAttributeValue(self.0 .0, ptr(&attr), value) };
            if code == AX_SUCCESS {
                Ok(())
            } else {
                Err(code)
            }
        }

        fn set_string(&self, attr: &str, text: &str) -> Result<(), AXError> {
            let text = name(text);
            self.set(attr, ptr(&text))
        }

        fn set_range(&self, attr: &str, range: CFRange) -> Result<(), AXError> {
            let value = Cf(unsafe {
                AXValueCreate(AX_VALUE_CFRANGE, &range as *const CFRange as *const c_void)
            });
            self.set(attr, value.0)
        }

        fn string_for_range(&self, range: CFRange) -> Result<String, AXError> {
            let param = Cf(unsafe {
                AXValueCreate(AX_VALUE_CFRANGE, &range as *const CFRange as *const c_void)
            });
            let attr = name("AXStringForRange");
            let mut value: CFTypeRef = std::ptr::null();
            let code = unsafe {
                AXUIElementCopyParameterizedAttributeValue(
                    self.0 .0,
                    ptr(&attr),
                    param.0,
                    &mut value,
                )
            };
            if code != AX_SUCCESS {
                return Err(code);
            }
            let value = Cf(value);
            to_string(&value).ok_or(-25201)
        }

        fn names(&self, parameterized: bool) -> Vec<String> {
            let mut value: CFTypeRef = std::ptr::null();
            let code = unsafe {
                if parameterized {
                    AXUIElementCopyParameterizedAttributeNames(self.0 .0, &mut value)
                } else {
                    AXUIElementCopyAttributeNames(self.0 .0, &mut value)
                }
            };
            if code != AX_SUCCESS || value.is_null() {
                return Vec::new();
            }
            let value = Cf(value);
            let array = unsafe { &*(value.0 as *const NSArray<NSString>) };
            array.iter().map(|s| s.to_string()).collect()
        }

        fn pid(&self) -> Option<i32> {
            let mut pid = 0;
            let code = unsafe { AXUIElementGetPid(self.0 .0, &mut pid) };
            (code == AX_SUCCESS).then_some(pid)
        }
    }

    fn to_string(value: &Cf) -> Option<String> {
        unsafe {
            if CFGetTypeID(value.0) != CFStringGetTypeID() {
                return None;
            }
            Some((*(value.0 as *const NSString)).to_string())
        }
    }

    fn system_wide() -> Element {
        let e = Element(Cf(unsafe { AXUIElementCreateSystemWide() }));
        unsafe { AXUIElementSetMessagingTimeout(e.0 .0, 1.0) };
        e
    }

    fn application(pid: i32) -> Element {
        let e = Element(Cf(unsafe { AXUIElementCreateApplication(pid) }));
        unsafe { AXUIElementSetMessagingTimeout(e.0 .0, 1.0) };
        e
    }

    /// 入力を受けている入力欄。システム全体から取れなければ、前面のアプリから取る。
    fn focused(pid: i32) -> Result<Element, AXError> {
        match system_wide().get("AXFocusedUIElement") {
            Ok(value) => Ok(Element(value)),
            Err(_) => application(pid).get("AXFocusedUIElement").map(Element),
        }
    }

    /// 前面のアプリの名前、バンドル ID、プロセス番号。
    fn frontmost() -> (String, String, i32) {
        objc2::rc::autoreleasepool(|_| unsafe {
            let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
            let app: Option<Retained<AnyObject>> = msg_send![&*workspace, frontmostApplication];
            let Some(app) = app else {
                return ("(不明)".into(), "(不明)".into(), -1);
            };
            let name: Option<Retained<NSString>> = msg_send![&*app, localizedName];
            let bundle: Option<Retained<NSString>> = msg_send![&*app, bundleIdentifier];
            let pid: i32 = msg_send![&*app, processIdentifier];
            (
                name.map(|s| s.to_string()).unwrap_or_default(),
                bundle.map(|s| s.to_string()).unwrap_or_default(),
                pid,
            )
        })
    }

    fn input_source() -> String {
        unsafe {
            let source = TISCopyCurrentKeyboardInputSource();
            if source.is_null() {
                return "(不明)".into();
            }
            let source = Cf(source);
            let id = TISGetInputSourceProperty(source.0, kTISPropertyInputSourceID);
            if id.is_null() {
                return "(不明)".into();
            }
            (*(id as *const NSString)).to_string()
        }
    }

    fn modifiers() -> String {
        let flags = unsafe { CGEventSourceFlagsState(SOURCE_STATE_COMBINED) };
        let mut held = Vec::new();
        for (bit, label) in [
            (1u64 << 17, "Shift"),
            (1 << 18, "Control"),
            (1 << 19, "Option"),
            (1 << 20, "Command"),
            (1 << 23, "Fn"),
        ] {
            if flags & bit != 0 {
                held.push(label);
            }
        }
        if held.is_empty() {
            "なし".into()
        } else {
            held.join("+")
        }
    }

    fn utf16_len(s: &str) -> isize {
        s.encode_utf16().count() as isize
    }

    /// UTF-16 の位置で切り出す。
    fn slice16(s: &str, range: CFRange) -> Option<String> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let start = usize::try_from(range.location).ok()?;
        let end = start.checked_add(usize::try_from(range.length).ok()?)?;
        String::from_utf16(units.get(start..end)?).ok()
    }

    fn mark(ok: bool) -> &'static str {
        if ok {
            "OK"
        } else {
            "NG"
        }
    }

    fn sleep_ms(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn send_delete() -> bool {
        unsafe {
            let source = CGEventSourceCreate(SOURCE_STATE_PRIVATE);
            if source.is_null() {
                return false;
            }
            let down = CGEventCreateKeyboardEvent(source, KEY_DELETE, true);
            let up = CGEventCreateKeyboardEvent(source, KEY_DELETE, false);
            let ok = !down.is_null() && !up.is_null();
            if ok {
                CGEventSetFlags(down, 0);
                CGEventSetFlags(up, 0);
                CGEventPost(TAP_SESSION, down);
                sleep_ms(10);
                CGEventPost(TAP_SESSION, up);
            }
            for e in [down, up] {
                if !e.is_null() {
                    CFRelease(e);
                }
            }
            CFRelease(source);
            ok
        }
    }

    /// 書き込みの試験の 1 段の結果。
    #[derive(Default)]
    struct Summary {
        read: bool,
        insert: Option<bool>,
        select: Option<bool>,
        selected_read: Option<bool>,
        direct: Option<bool>,
        paste: Option<bool>,
        cleanup: Option<bool>,
        units_utf16: Option<bool>,
        marked: String,
        secure: bool,
        search: bool,
        app_ax: bool,
    }

    fn opt(v: Option<bool>) -> &'static str {
        match v {
            Some(true) => "OK",
            Some(false) => "NG",
            None => "-",
        }
    }

    /// 読み直して、元の文字列の `start` の位置に `expected` が入っているか、
    /// カーソルがその末尾にあるかを確かめる。元の前後の文字が変わっていないかも見る。
    fn verify(field: &Element, original: &str, start: isize, expected: &str) -> (bool, String) {
        let Ok(value) = field.string("AXValue") else {
            return (false, "読み直しで文字を読めない".into());
        };
        let units: Vec<u16> = original.encode_utf16().collect();
        let mut want: Vec<u16> = units[..start as usize].to_vec();
        want.extend(expected.encode_utf16());
        want.extend_from_slice(&units[start as usize..]);
        let text_ok = value.encode_utf16().eq(want.iter().copied());
        let caret = field.range("AXSelectedTextRange");
        let caret_ok = caret
            == Ok(CFRange {
                location: start + utf16_len(expected),
                length: 0,
            });
        let detail = format!(
            "文字 {}、カーソルが末尾 {}(文字数 {} → {}、カーソル {:?})",
            mark(text_ok),
            mark(caret_ok),
            units.len(),
            utf16_len(&value),
            caret.map(|r| (r.location, r.length)).ok()
        );
        (text_ok && caret_ok, detail)
    }

    /// 範囲を位置で選び、選ばれた範囲と選ばれた文字を確かめる。
    fn select(field: &Element, range: CFRange, expected: &str) -> (bool, bool) {
        let set = field.set_range("AXSelectedTextRange", range);
        sleep_ms(80);
        let now = field.range("AXSelectedTextRange");
        let select_ok = set.is_ok() && now == Ok(range);
        let selected = field.string("AXSelectedText");
        let by_range = field.string_for_range(range);
        let read_ok = selected.as_deref() == Ok(expected);
        println!(
            "  位置を指定した選択: 頼み {} / 選ばれた範囲 {:?} → {}",
            set.map(|_| "成功").unwrap_or_else(ax_error),
            now.map(|r| (r.location, r.length)).ok(),
            mark(select_ok)
        );
        println!(
            "  選んだ文字の読み取り: AXSelectedText {} / AXStringForRange {}",
            match &selected {
                Ok(s) => mark(s == expected),
                Err(e) => ax_error(*e),
            },
            match &by_range {
                Ok(s) => mark(s == expected),
                Err(e) => ax_error(*e),
            }
        );
        (select_ok, read_ok)
    }

    pub fn main() {
        let mut seconds: u64 = 5;
        let mut read_only = false;
        let mut want_app_ax = false;
        for arg in std::env::args().skip(1) {
            match arg.as_str() {
                "--read-only" => read_only = true,
                "--app-ax" => want_app_ax = true,
                other => seconds = other.parse().unwrap_or(seconds),
            }
        }
        let trusted = unsafe { AXIsProcessTrusted() != 0 };
        println!(
            "アクセシビリティ権限: {}",
            if trusted { "許可済み" } else { "未許可" }
        );
        if !trusted {
            println!("このプログラムを起動した端末のアプリに、アクセシビリティ権限を許可してから起動し直す。");
            return;
        }
        println!(
            "{} 秒後に確かめる。確かめる入力欄へカーソルを置く(文字は選ばない)。",
            seconds
        );
        std::thread::sleep(Duration::from_secs(seconds));

        let mut summary = Summary::default();
        let (app_name, bundle, pid) = frontmost();
        println!("== 入力先: {}({})", app_name, bundle);
        println!("  入力ソース: {}", input_source());
        println!("  押されている修飾キー: {}", modifiers());
        summary.secure = unsafe { IsSecureEventInputEnabled() != 0 };
        println!(
            "  キー入力の保護: {}",
            if summary.secure { "オン" } else { "オフ" }
        );

        let mut field = focused(pid);
        let readable = |f: &Result<Element, AXError>| {
            f.as_ref()
                .map(|e| e.range("AXSelectedTextRange").is_ok() && e.string("AXValue").is_ok())
                .unwrap_or(false)
        };
        let app = application(pid);
        if !readable(&field) && want_app_ax {
            println!("  入力欄を読めないので、アプリの読み取りの機能をオンにして読み直す。");
            for attr in ["AXManualAccessibility", "AXEnhancedUserInterface"] {
                let r = app.set(attr, unsafe { kCFBooleanTrue });
                println!(
                    "    {} をオン: {}",
                    attr,
                    r.map(|_| "成功").unwrap_or_else(ax_error)
                );
            }
            summary.app_ax = true;
            sleep_ms(1000);
            field = focused(pid);
        }

        let field = match field {
            Ok(field) => field,
            Err(code) => {
                println!("  入力を受けている要素: 取れない({})", ax_error(code));
                finish(&app, &app_name, &summary);
                return;
            }
        };
        if let Some(owner) = field.pid() {
            if owner != pid {
                println!(
                    "  注意: 入力を受けている要素のプロセス({})が前面のアプリ({})と違う",
                    owner, pid
                );
            }
        }

        // 1. 入力欄の読み取り
        println!("-- 1. 入力欄の読み取り");
        let role = field
            .string("AXRole")
            .unwrap_or_else(|e| format!("({})", ax_error(e)));
        let subrole = field.string("AXSubrole").unwrap_or_else(|_| "-".into());
        let role_desc = field
            .string("AXRoleDescription")
            .unwrap_or_else(|_| "-".into());
        summary.search = subrole == "AXSearchField"
            || role_desc.contains("検索")
            || role_desc.contains("search");
        println!("  役割: {} / {} / {}", role, subrole, role_desc);
        println!(
            "  検索欄: {}",
            if summary.search {
                "はい"
            } else {
                "いいえ"
            }
        );
        let value = field.string("AXValue");
        let selection = field.range("AXSelectedTextRange");
        let count = field.number("AXNumberOfCharacters");
        println!(
            "  文字: {}",
            match &value {
                Ok(v) => format!("読める(UTF-16 で {} 個)", utf16_len(v)),
                Err(e) => format!("読めない({})", ax_error(*e)),
            }
        );
        println!(
            "  カーソル位置と選ばれている範囲: {}",
            match selection {
                Ok(r) => format!("位置 {}、長さ {}", r.location, r.length),
                Err(e) => format!("読めない({})", ax_error(e)),
            }
        );
        println!(
            "  AXNumberOfCharacters: {}",
            count
                .map(|n| n.to_string())
                .unwrap_or_else(|e| ax_error(e).into())
        );
        for attr in ["AXValue", "AXSelectedText", "AXSelectedTextRange"] {
            println!(
                "  {} を書き換えられるか: {}",
                attr,
                field
                    .settable(attr)
                    .map(|b| if b { "はい" } else { "いいえ" })
                    .unwrap_or_else(ax_error)
            );
        }
        let attrs = field.names(false);
        let params = field.names(true);
        // WebKit(Safari、メール)は AXTextInputMarkedRange で知らせる。
        let marked = [
            "AXTextInputMarkedRange",
            "AXMarkedTextRange",
            "AXMarkedRange",
        ]
        .iter()
        .find(|a| attrs.iter().any(|name| name == *a))
        .map(|a| field.range(a));
        // 属性を持つ入力欄は、変換中の文字がないとき値を返さない。
        summary.marked = match marked {
            Some(Ok(r)) if r.length > 0 => format!("あり(長さ {})", r.length),
            Some(_) => "なし".into(),
            None if input_source().contains("Japanese") || input_source().contains("Kotoeri") => {
                "分からない(入力欄が知らせない。日本語入力はオン)".into()
            }
            None => "分からない(入力欄が知らせない)".into(),
        };
        println!("  変換中の文字: {}", summary.marked);
        println!("  属性: {}", attrs.join(", "));
        println!("  引数付き属性: {}", params.join(", "));
        summary.read = value.is_ok() && selection.is_ok();
        if let (Ok(v), Some(n)) = (&value, count.ok()) {
            summary.units_utf16 = Some(utf16_len(v) as i64 == n);
        }

        if read_only || !summary.read {
            if !summary.read {
                println!("入力欄を読めないので、書き込みの試験を省く。");
            }
            finish(&app, &app_name, &summary);
            return;
        }
        let original = value.unwrap();
        let start = selection.unwrap();
        if start.length != 0 {
            println!("文字が選ばれているので、書き込みの試験を省く(元の文字を置き換えないため)。");
            finish(&app, &app_name, &summary);
            return;
        }
        if summary.secure {
            println!("キー入力の保護がオンなので、書き込みの試験を省く。");
            finish(&app, &app_name, &summary);
            return;
        }
        let at = start.location;

        // 2. 書き足し(入力欄に直接頼む)
        println!("-- 2. カーソル位置への書き足し(入力欄に直接頼む)");
        let r = field.set_string("AXSelectedText", PROBE_INSERT);
        sleep_ms(150);
        println!("  頼み: {}", r.map(|_| "成功").unwrap_or_else(ax_error));
        let (mut ok, detail) = verify(&field, &original, at, PROBE_INSERT);
        println!("  読み直し: {}", detail);
        if !ok {
            println!("  直接の書き足しが効かないので、貼り付けのキー操作で書き足す。");
            let current = field.string("AXValue").unwrap_or_default();
            if utf16_len(&current) != utf16_len(&original) {
                println!(
                    "  文字数が変わっているので、ここで止める。試験の文字が残っていれば手で消す。"
                );
                summary.insert = Some(false);
                finish(&app, &app_name, &summary);
                return;
            }
            let pasted = fluo_paste::create().paste(&FormattedText::new(PROBE_INSERT.to_string()));
            sleep_ms(300);
            let (pasted_ok, detail) = verify(&field, &original, at, PROBE_INSERT);
            println!(
                "  貼り付け: {:?} / 読み直し: {}",
                pasted.map_err(|e| e.to_string()),
                detail
            );
            ok = pasted_ok;
        }
        summary.insert = Some(r.is_ok() && ok);
        if !ok {
            println!("書き足しを読み直しで確かめられないので、ここで止める。試験の文字が残っていれば手で消す。");
            finish(&app, &app_name, &summary);
            return;
        }
        if let Ok(n) = field.number("AXNumberOfCharacters") {
            summary.units_utf16 =
                Some(n == utf16_len(&original) as i64 + utf16_len(PROBE_INSERT) as i64);
        }

        // 3. 位置を指定した選択と、選んだ文字の読み取り
        println!("-- 3. 位置を指定した選択");
        let (sel, sel_read) = select(
            &field,
            CFRange {
                location: at,
                length: utf16_len(PROBE_INSERT),
            },
            PROBE_INSERT,
        );
        summary.select = Some(sel);
        summary.selected_read = Some(sel_read);
        let current = PROBE_INSERT;
        if !sel {
            println!("選択できないので、置き換えの試験を省く。");
            cleanup(&field, &original, at, current, &mut summary);
            finish(&app, &app_name, &summary);
            return;
        }

        // 4. 置き換え(入力欄に直接頼む)
        println!("-- 4. 置き換え(入力欄に直接頼む)");
        let r = field.set_string("AXSelectedText", PROBE_DIRECT);
        sleep_ms(150);
        let (ok, detail) = verify(&field, &original, at, PROBE_DIRECT);
        println!(
            "  頼み: {} / 読み直し: {}",
            r.map(|_| "成功").unwrap_or_else(ax_error),
            detail
        );
        summary.direct = Some(r.is_ok() && ok);
        let current = if ok {
            PROBE_DIRECT
        } else if verify(&field, &original, at, PROBE_INSERT).0 {
            PROBE_INSERT
        } else {
            println!("読み直しが合わないので、ここで止める。試験の文字が残っていれば手で消す。");
            finish(&app, &app_name, &summary);
            return;
        };

        // 5. 置き換え(選んだ範囲へ貼り付けのキー操作で貼る)
        println!("-- 5. 置き換え(選んだ範囲へ貼り付けのキー操作で貼る)");
        let (sel, _) = select(
            &field,
            CFRange {
                location: at,
                length: utf16_len(current),
            },
            current,
        );
        let current = if sel {
            let pasted = fluo_paste::create().paste(&FormattedText::new(PROBE_PASTE.to_string()));
            sleep_ms(300);
            let (ok, detail) = verify(&field, &original, at, PROBE_PASTE);
            println!(
                "  貼り付け: {:?} / 読み直し: {}",
                pasted.map_err(|e| e.to_string()),
                detail
            );
            summary.paste = Some(ok);
            if ok {
                PROBE_PASTE
            } else if verify(&field, &original, at, current).0 {
                current
            } else {
                println!(
                    "読み直しが合わないので、ここで止める。試験の文字が残っていれば手で消す。"
                );
                finish(&app, &app_name, &summary);
                return;
            }
        } else {
            summary.paste = Some(false);
            current
        };

        // 6. 後片付け
        cleanup(&field, &original, at, current, &mut summary);
        finish(&app, &app_name, &summary);
    }

    /// 試験の文字を消す。入力欄に直接頼み、効かなければ、選んだ文字を確かめてから
    /// 削除のキー操作を 1 回送る(選ばれた範囲だけが消える)。
    fn cleanup(field: &Element, original: &str, at: isize, current: &str, summary: &mut Summary) {
        println!("-- 6. 後片付け");
        let range = CFRange {
            location: at,
            length: utf16_len(current),
        };
        let (sel, sel_read) = select(field, range, current);
        if !(sel && sel_read) {
            println!("  試験の文字を選んで確かめられない。手で消す。");
            summary.cleanup = Some(false);
            return;
        }
        let r = field.set_string("AXSelectedText", "");
        sleep_ms(150);
        let mut restored = field.string("AXValue").as_deref() == Ok(original);
        if !restored
            && slice16(&field.string("AXValue").unwrap_or_default(), range).as_deref()
                == Some(current)
            && field.string("AXSelectedText").as_deref() == Ok(current)
        {
            send_delete();
            sleep_ms(200);
            restored = field.string("AXValue").as_deref() == Ok(original);
        }
        println!(
            "  直接の削除: {} / 元の文字に戻った: {}",
            r.map(|_| "成功").unwrap_or_else(ax_error),
            mark(restored)
        );
        if !restored {
            println!("  試験の文字が残っていれば手で消す。");
        }
        summary.cleanup = Some(restored);
    }

    fn finish(app: &Element, app_name: &str, s: &Summary) {
        if s.app_ax {
            for attr in ["AXManualAccessibility", "AXEnhancedUserInterface"] {
                let _ = app.set(attr, unsafe { kCFBooleanFalse });
            }
        }
        println!("== 結果の行(コメントに貼る)");
        println!(
            "{},読み取り {},書き足し {},選択 {},選んだ文字の読み取り {},直接の置き換え {},貼り付けでの置き換え {},後片付け {},位置の単位 UTF-16 {},キー入力の保護 {},検索欄 {},変換中の文字 {},アプリの読み取りの機能 {},入力ソース {},修飾キー {}",
            app_name,
            mark(s.read),
            opt(s.insert),
            opt(s.select),
            opt(s.selected_read),
            opt(s.direct),
            opt(s.paste),
            opt(s.cleanup),
            opt(s.units_utf16),
            if s.secure { "オン" } else { "オフ" },
            if s.search { "はい" } else { "いいえ" },
            s.marked,
            if s.app_ax { "オンにした" } else { "使わず" },
            input_source(),
            modifiers(),
        );
    }
}
