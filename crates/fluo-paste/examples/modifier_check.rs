//! 送った Control の押下が、OS 全体の修飾キーの状態に現れるかを確かめる小さなプログラム。
//!
//! 使い方: `cargo run -p fluo-paste --example modifier_check`
//!
//! リモート操作のアプリには、修飾キーの状態を V のキー操作の印からではなく、OS 全体の
//! 修飾キーの状態から読むものがある。送り方ごとに Control の押下を送り、OS 全体の状態に
//! Control が現れるかを 1 行ずつ表示する。V は送らないので、何も入力されない。
//! アクセシビリティ権限は、このプログラムを起動した端末のアプリに対して許可する。

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::time::Duration;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> u8;
        fn CGEventSourceCreate(state: i32) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(source: *mut c_void, key: u16, down: bool) -> *mut c_void;
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventSetType(event: *mut c_void, kind: u32);
        fn CGEventPost(tap: u32, event: *mut c_void);
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }

    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(object: *const c_void);
    }

    const FLAG_CONTROL: u64 = 1 << 18;
    const KEY_CONTROL: u16 = 59;
    const EVENT_FLAGS_CHANGED: u32 = 12;
    const STATE_PRIVATE: i32 = -1;
    const STATE_COMBINED: i32 = 0;
    const STATE_HID: i32 = 1;
    const TAP_HID: u32 = 0;
    const TAP_SESSION: u32 = 1;

    unsafe fn post(source: *mut c_void, down: bool, tap: u32) {
        let event = CGEventCreateKeyboardEvent(source, KEY_CONTROL, down);
        CGEventSetType(event, EVENT_FLAGS_CHANGED);
        CGEventSetFlags(event, if down { FLAG_CONTROL } else { 0 });
        CGEventPost(tap, event);
        CFRelease(event);
    }

    fn check(name: &str, state: i32, tap: u32) {
        unsafe {
            let source = CGEventSourceCreate(state);
            post(source, true, tap);
            std::thread::sleep(Duration::from_millis(50));
            let hid = CGEventSourceFlagsState(STATE_HID) & FLAG_CONTROL != 0;
            let combined = CGEventSourceFlagsState(STATE_COMBINED) & FLAG_CONTROL != 0;
            let ns: usize = objc2::msg_send![objc2::class!(NSEvent), modifierFlags];
            let ns = ns as u64 & FLAG_CONTROL != 0;
            post(source, false, tap);
            std::thread::sleep(Duration::from_millis(50));
            let left = CGEventSourceFlagsState(STATE_HID) & FLAG_CONTROL != 0;
            CFRelease(source);
            println!(
                "{}: control_in_hid_state={} control_in_combined_state={} control_in_nsevent={} still_held_after_release={}",
                name, hid, combined, ns, left
            );
        }
    }

    pub fn run() {
        println!("accessibility={}", unsafe { AXIsProcessTrusted() != 0 });
        check("private source, session tap", STATE_PRIVATE, TAP_SESSION);
        check("hid source, hid tap", STATE_HID, TAP_HID);
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
    #[cfg(not(target_os = "macos"))]
    println!("not supported on this OS");
}
