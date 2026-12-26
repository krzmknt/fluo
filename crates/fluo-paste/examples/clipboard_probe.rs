//! リモート操作のアプリが、手元のクリップボードの変化をいつリモート先へ渡すかを確かめる
//! 小さなプログラム。
//!
//! 使い方: `cargo run -p fluo-paste --example clipboard_probe -- [待つ秒数] [keys|nokeys]`
//!
//! クリップボードを `[0]` にしてから、待つ秒数(既定は 5 秒)のあいだに貼り付け先(リモート先の
//! メモ帳など)をクリックしておく。続いて次の 3 つを空白で区切って順に行う。どれも Control と V
//! (左の Control の印付き、常駐アプリの送り方)で貼り付ける。
//!
//! 1. クリップボードを `[1]` にし、500 ミリ秒待って貼り付ける(前の送り方)
//! 2. クリップボードを `[2]` にし、2 秒待って貼り付ける(待ち時間だけ延ばす)
//! 3. クリップボードを `[3]` にし、このプログラムを前面にしてから前のアプリを前面に戻し、
//!    500 ミリ秒待って貼り付ける(常駐アプリの送り方)
//!
//! 入った文字列(例: `[0] [0] [3]`)で、どの方法でリモート先へクリップボードが渡るかが分かる。
//! `nokeys` を付けるとキー操作を送らず、前面のアプリの移り変わりだけを出す。

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::io::Write;
    use std::time::{Duration, Instant};

    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn CGEventSourceCreate(state: i32) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventSetType(event: *mut c_void, kind: u32);
        fn CGEventPost(tap: u32, event: *mut c_void);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(object: *const c_void);
    }

    const STATE_HID: i32 = 1;
    const TAP_HID: u32 = 0;
    const EVENT_FLAGS_CHANGED: u32 = 12;
    const NON_COALESCED: u64 = 0x100;
    const CONTROL_DOWN: u64 = (1 << 18) | 0x1 | NON_COALESCED;
    const KEY_V: u16 = 9;
    const KEY_CONTROL: u16 = 59;
    const KEY_SPACE: u16 = 49;
    const GAP: Duration = Duration::from_millis(50);

    unsafe fn post(source: *mut c_void, key: u16, down: bool, flags: u64, flags_changed: bool) {
        let event = CGEventCreateKeyboardEvent(source, key, down);
        if flags_changed {
            CGEventSetType(event, EVENT_FLAGS_CHANGED);
        }
        CGEventSetFlags(event, flags);
        CGEventPost(TAP_HID, event);
        CFRelease(event);
    }

    fn keys(send: bool, control_v: bool) {
        if !send {
            return;
        }
        unsafe {
            let source = CGEventSourceCreate(STATE_HID);
            if control_v {
                post(source, KEY_CONTROL, true, CONTROL_DOWN, true);
                std::thread::sleep(GAP);
                post(source, KEY_V, true, CONTROL_DOWN, false);
                std::thread::sleep(Duration::from_millis(10));
                post(source, KEY_V, false, CONTROL_DOWN, false);
                std::thread::sleep(GAP);
                post(source, KEY_CONTROL, false, NON_COALESCED, true);
            } else {
                post(source, KEY_SPACE, true, NON_COALESCED, false);
                std::thread::sleep(GAP);
                post(source, KEY_SPACE, false, NON_COALESCED, false);
            }
            std::thread::sleep(Duration::from_millis(300));
            CFRelease(source);
        }
    }

    fn copy(text: &str) {
        let mut child = std::process::Command::new("pbcopy")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("pbcopy");
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        child.wait().unwrap();
    }

    fn frontmost() -> Option<Retained<AnyObject>> {
        unsafe {
            let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
            msg_send![&*workspace, frontmostApplication]
        }
    }

    fn bundle_id(app: &AnyObject) -> String {
        let id: Option<Retained<NSString>> = unsafe { msg_send![app, bundleIdentifier] };
        id.map(|id| id.to_string()).unwrap_or_default()
    }

    /// 前面のアプリのバンドル ID。NSWorkspace の前面のアプリは実行ループで更新されるので、
    /// 少し回してから読む。
    fn frontmost_id() -> String {
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 0) };
        frontmost().map(|app| bundle_id(&app)).unwrap_or_default()
    }

    /// 前面が `want` と同じか違うかになるまで待つ。待った時間を返す。
    fn wait_front(want: &str, same: bool) -> Option<Duration> {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(1000) {
            if (frontmost_id() == want) == same {
                return Some(start.elapsed());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    /// アクセシビリティの読み取りで、アプリを前面にする(AXFrontmost)。
    fn set_frontmost(app: &AnyObject) -> i32 {
        unsafe {
            let pid: i32 = msg_send![app, processIdentifier];
            let element = AXUIElementCreateApplication(pid);
            let name = NSString::from_str("AXFrontmost");
            let result = AXUIElementSetAttributeValue(
                element,
                &*name as *const NSString as *const c_void,
                kCFBooleanTrue,
            );
            CFRelease(element);
            let _: bool = msg_send![app, activateWithOptions: 2usize];
            result
        }
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> *const c_void;
        fn AXUIElementSetAttributeValue(
            element: *const c_void,
            name: *const c_void,
            value: *const c_void,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, once: u8) -> i32;
    }

    /// 前面のアプリをいったんこのプログラム(常駐アプリと同じく、ウィンドウのない
    /// メニューバーのアプリにする)にしてから戻す。
    fn round_trip() {
        autoreleasepool(|_| unsafe {
            let Some(app) = frontmost() else {
                println!("no frontmost app");
                return;
            };
            let id = bundle_id(&app);
            let me: Retained<AnyObject> =
                msg_send![class!(NSRunningApplication), currentApplication];
            let asked = set_frontmost(&me);
            let away = wait_front(&id, false);
            println!("front {} -> self asked={} after={:?} now={}", id, asked, away, frontmost_id());
            let back = set_frontmost(&app);
            let returned = wait_front(&id, true);
            println!("back asked={} after={:?} now={}", back, returned, frontmost_id());
        })
    }

    pub fn run(seconds: u64, send: bool) {
        println!("accessibility={}", unsafe { AXIsProcessTrusted() != 0 });
        unsafe {
            let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
            // NSApplicationActivationPolicyAccessory: 常駐アプリと同じ。
            let _: bool = msg_send![&*app, setActivationPolicy: 1isize];
        }
        copy("[0]");
        println!("clipboard=[0]; {} 秒後に始める。貼り付け先をクリックしておく。", seconds);
        std::thread::sleep(Duration::from_secs(seconds));
        println!("front={}", frontmost_id());

        copy("[1]");
        std::thread::sleep(Duration::from_millis(500));
        keys(send, true);
        keys(send, false);

        copy("[2]");
        std::thread::sleep(Duration::from_secs(2));
        keys(send, true);
        keys(send, false);

        copy("[3]");
        round_trip();
        std::thread::sleep(Duration::from_millis(500));
        keys(send, true);
        println!("done: 1=wait 0.5 s  2=wait 2 s  3=switch away and back, wait 0.5 s");
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().and_then(|value| value.parse().ok()).unwrap_or(5);
    let send = args.next().as_deref() != Some("nokeys");
    #[cfg(target_os = "macos")]
    mac::run(seconds, send);
    #[cfg(not(target_os = "macos"))]
    println!("not supported on this OS ({} s, keys={})", seconds, send);
}
