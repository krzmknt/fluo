//! リモート操作のアプリが、送った修飾キーを受け取るかを送り方ごとに確かめる小さなプログラム。
//!
//! 使い方: `cargo run -p fluo-paste --example remote_probe -- [待つ秒数]`
//!
//! クリップボードを `[P]` にしてから、待つ秒数(既定は 5 秒)のあいだに貼り付け先(リモート先の
//! メモ帳など)をクリックしておく。続いて次の 4 つを空白で区切って順に送る。
//!
//! 1. Shift と V(左の Shift の印付き): 修飾キーが届けば `V`、届かなければ `v`
//! 2. Control と V(左の Control の印付き、常駐アプリの送り方): 届けば `[P]`、届かなければ `v`
//! 3. Control と V(Control の修飾だけ、前の送り方): 届けば `[P]`、届かなければ `v`
//! 4. Command と V(左の Command の印付き): Windows App の設定で Command が Control になるなら `[P]`
//!
//! どれも実際のキーボードと同じ場所(HID)へ送る。入った文字列(例: `V [P] v v`)で、どの送り方が
//! 届くかが分かる。アクセシビリティ権限は、このプログラムを起動した端末のアプリに対して許可する。

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;
    use std::io::Write;
    use std::time::Duration;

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
    const KEY_V: u16 = 9;
    const KEY_SPACE: u16 = 49;
    const GAP: Duration = Duration::from_millis(50);

    /// 修飾キー: キーの番号と、押している間の印。
    struct Modifier {
        key: u16,
        flags: u64,
    }

    const SHIFT: Modifier = Modifier { key: 56, flags: (1 << 17) | 0x2 | NON_COALESCED };
    const CONTROL: Modifier = Modifier { key: 59, flags: (1 << 18) | 0x1 | NON_COALESCED };
    const CONTROL_BARE: Modifier = Modifier { key: 59, flags: 1 << 18 };
    const COMMAND: Modifier = Modifier { key: 55, flags: (1 << 20) | 0x8 | NON_COALESCED };

    unsafe fn post(source: *mut c_void, key: u16, down: bool, flags: u64, flags_changed: bool) {
        let event = CGEventCreateKeyboardEvent(source, key, down);
        if flags_changed {
            CGEventSetType(event, EVENT_FLAGS_CHANGED);
        }
        CGEventSetFlags(event, flags);
        CGEventPost(TAP_HID, event);
        CFRelease(event);
    }

    unsafe fn tap(source: *mut c_void, key: u16) {
        post(source, key, true, NON_COALESCED, false);
        std::thread::sleep(GAP);
        post(source, key, false, NON_COALESCED, false);
        std::thread::sleep(GAP);
    }

    unsafe fn chord(source: *mut c_void, modifier: &Modifier) {
        let released = if modifier.flags & NON_COALESCED != 0 { NON_COALESCED } else { 0 };
        post(source, modifier.key, true, modifier.flags, true);
        std::thread::sleep(GAP);
        post(source, KEY_V, true, modifier.flags, false);
        std::thread::sleep(GAP);
        post(source, KEY_V, false, modifier.flags, false);
        std::thread::sleep(GAP);
        post(source, modifier.key, false, released, true);
        std::thread::sleep(Duration::from_millis(300));
    }

    pub fn run(seconds: u64) {
        println!("accessibility={}", unsafe { AXIsProcessTrusted() != 0 });
        let mut copy = std::process::Command::new("pbcopy")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .expect("pbcopy");
        copy.stdin.take().unwrap().write_all(b"[P]").unwrap();
        copy.wait().unwrap();
        println!("clipboard=[P]; {} 秒後に送る。貼り付け先をクリックしておく。", seconds);
        std::thread::sleep(Duration::from_secs(seconds));
        unsafe {
            let source = CGEventSourceCreate(STATE_HID);
            for (index, modifier) in [SHIFT, CONTROL, CONTROL_BARE, COMMAND].iter().enumerate() {
                if index > 0 {
                    tap(source, KEY_SPACE);
                }
                chord(source, modifier);
            }
            CFRelease(source);
        }
        println!("sent: 1=Shift+V 2=Control+V(left mark) 3=Control+V(bare) 4=Command+V");
    }
}

fn main() {
    let seconds: u64 = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(5);
    #[cfg(target_os = "macos")]
    mac::run(seconds);
    #[cfg(not(target_os = "macos"))]
    println!("not supported on this OS ({} s)", seconds);
}
