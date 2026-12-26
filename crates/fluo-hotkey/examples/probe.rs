//! 実機の確認用。組合せを登録し、届いた開始・終了の通知を標準出力に出す。
//!
//! ```sh
//! cargo run -p fluo-hotkey --example probe -- [組合せ] [hold|toggle] [秒]
//! ```
//!
//! 既定は `ctrl+alt`(修飾キーだけ)、`hold`、20 秒。アクセシビリティ権限も入力監視権限も要らない。
//! 修飾キーだけの組合せでは、押したまま別のキーを押すと `Cancel` が出る。
//! マウスのボタンは `mouse4`、`ctrl+mouse3` のように書く。
//!
//! `cargo run -p fluo-hotkey --example probe -- capture` は、メニューバー表示の登録と同じ
//! 読み取りを 3 回行い、決まった組合せを出す。30 秒で何も決まらなければ
//! `TimedOut { anything_read: false }`(何も読めていない)か `true`(使えない入力だけ)を出す。
//! マウスのボタンの押した・離したの写しは、メインスレッドの待ち受けを回しているあいだだけ届く。
//!
//! `cargo run -p fluo-hotkey --example probe -- hid [秒]`(既定 30 秒)は、マウスのボタンが
//! どの層まで届くかを調べる。HID の層(IOKit でマウスの装置から直に読む値)と、アプリの層
//! (他のアプリへ届くボタンの押した・離したの写し、常駐アプリが使うもの)の両方を同時に出す。
//! HID の層の読み取りには入力監視権限が要る(実行する端末アプリの権限が使われる)。
//! キーボードのキーの値と、ポインターの移動は出さない。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fluo_core::{HotkeyCombo, HotkeyMode, State, Trigger, TriggerSink};
use objc2::rc::autoreleasepool;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSEventMask};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode};

/// 制御部の代わり。通知を出し、開始で録音中、終了で待機になる。
struct PrintSink {
    state: Mutex<State>,
    started: Instant,
}

impl TriggerSink for PrintSink {
    fn trigger(&self, trigger: Trigger) {
        println!(
            "{:>6} ms  {:?}",
            self.started.elapsed().as_millis(),
            trigger
        );
        *self.state.lock().unwrap() = match trigger {
            Trigger::Start => State::Recording,
            Trigger::Stop | Trigger::Cancel => State::Idle,
        };
    }

    fn state(&self) -> State {
        *self.state.lock().unwrap()
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    /// このプログラムに入力監視権限があるか(確認の窓は出さない)。
    fn CGPreflightListenEventAccess() -> bool;
}

/// 入力監視権限の有無と、キーボードの様子を出す。権限がないのに、キーを打つと
/// `key_downs` が増えるなら、修飾キーだけの組合せを権限なしで見張れている。
fn print_keyboard(label: &str) {
    // SAFETY: 引数のない、値を返すだけの関数である。
    let listen = unsafe { CGPreflightListenEventAccess() };
    if let Some(now) = fluo_hotkey::keyboard_snapshot() {
        println!(
            "{}: input_monitoring={} modifiers={:#06b} key_downs={}",
            label, listen, now.modifiers, now.key_downs
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("capture") {
        capture();
        return;
    }
    if args.first().map(String::as_str) == Some("hid") {
        let seconds: u64 = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(30);
        hid::run(seconds);
        return;
    }
    let combo = HotkeyCombo::parse(args.first().map(String::as_str).unwrap_or("ctrl+alt"))
        .expect("組合せを読めない");
    let mode = HotkeyMode::parse(args.get(1).map(String::as_str).unwrap_or("hold"))
        .expect("方式を読めない");
    let seconds: u64 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(20);

    let mtm = MainThreadMarker::new().expect("メインスレッドで動かす");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();

    let sink = Arc::new(PrintSink {
        state: Mutex::new(State::Idle),
        started: Instant::now(),
    });
    let mut hotkey = fluo_hotkey::create(sink);
    match hotkey.register(&combo, mode) {
        Ok(()) => println!("registered keys={} mode={}", combo, mode.as_str()),
        Err(error) => {
            println!("register failed: {}", error);
            return;
        }
    }

    print_keyboard("keyboard at start");
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        autoreleasepool(|_| {
            let until = NSDate::dateWithTimeIntervalSinceNow(0.02);
            let event = unsafe {
                app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&until),
                    NSDefaultRunLoopMode,
                    true,
                )
            };
            if let Some(event) = event {
                app.sendEvent(&event);
            }
        });
        hotkey.pump();
    }
    hotkey.unregister();
    print_keyboard("keyboard at end");
    println!("done");
}

/// `probe -- capture`: メニューバー表示の「Set Hotkey…」と同じ読み取りを 3 回行い、
/// 決まった組合せを出す。Logicool の専用ソフトがボタンをどう渡すかを確かめるのに使う。
fn capture() {
    let mtm = MainThreadMarker::new().expect("メインスレッドで動かす");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let sink = Arc::new(PrintSink {
        state: Mutex::new(State::Idle),
        started: Instant::now(),
    });
    let mut hotkey = fluo_hotkey::create(sink);
    print_keyboard("keyboard at start");
    for round in 1..=3 {
        println!(
            "[{}] press a hotkey or a mouse button (Esc to cancel, 30 s)",
            round
        );
        hotkey.start_capture();
        let outcome = loop {
            autoreleasepool(|_| {
                let until = NSDate::dateWithTimeIntervalSinceNow(0.02);
                let event = unsafe {
                    app.nextEventMatchingMask_untilDate_inMode_dequeue(
                        NSEventMask::Any,
                        Some(&until),
                        NSDefaultRunLoopMode,
                        true,
                    )
                };
                if let Some(event) = event {
                    app.sendEvent(&event);
                }
            });
            hotkey.pump();
            if let Some(outcome) = hotkey.take_capture() {
                break outcome;
            }
        };
        println!("[{}] {:?}", round, outcome);
        if let fluo_core::HotkeyCapture::Recorded(combo) = outcome {
            println!("[{}] config value: keys = \"{}\"", round, combo);
        }
    }
    print_keyboard("keyboard at end");
}

/// `probe -- hid`: マウスのボタンが HID の層とアプリの層のどこまで届くかを出す。
///
/// 出す行:
/// - `hid-access`: このプログラムに入力監視権限があるか(`granted`/`denied`/`unknown`)。
/// - `hid-open`: IOKit で装置を開いた結果(`0x0` なら全部開けた。`0xe00002e2` は権限がない)。
/// - `device`: 見つかった装置(メーカーの番号、製品の番号、名前、主な用途)。
/// - `hid`: 装置から届いた値(用途のページ、用途、値)。ボタンは `page=0x09`、
///   メーカー独自のデータは `page=0xff..` で、中身を 16 進で出す。
/// - `appkit`: 他のアプリへ届いたボタンの押した・離したの写し(ボタンの番号は 1 から)。
///
/// ボタンを押して `hid` も `appkit` も出なければ、そのボタンは装置からこのコンピュータへ
/// 何も送っていない(専用ソフトがマウスの中で別の送り方に切り替えた場合など)。
mod hid {
    use std::collections::HashMap;
    use std::ffi::{c_char, c_void, CStr};
    use std::ptr::{self, NonNull};
    use std::time::{Duration, Instant};

    use block2::RcBlock;
    use objc2::rc::autoreleasepool;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSEvent, NSEventMask, NSEventType,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode};

    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFIndex = isize;
    type IOReturn = i32;
    type Ref = *mut c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopDefaultMode: CFStringRef;
        fn CFRunLoopGetMain() -> Ref;
        fn CFStringCreateWithCString(alloc: Ref, s: *const c_char, encoding: u32) -> CFStringRef;
        fn CFStringGetCString(
            s: CFStringRef,
            buf: *mut c_char,
            size: CFIndex,
            encoding: u32,
        ) -> bool;
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(n: CFTypeRef, kind: CFIndex, out: *mut c_void) -> bool;
        fn CFSetGetCount(set: CFTypeRef) -> CFIndex;
        fn CFSetGetValues(set: CFTypeRef, values: *mut CFTypeRef);
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "IOKit", kind = "framework")]
    extern "C" {
        fn IOHIDCheckAccess(request: u32) -> u32;
        fn IOHIDManagerCreate(alloc: Ref, options: u32) -> Ref;
        fn IOHIDManagerSetDeviceMatching(manager: Ref, matching: CFTypeRef);
        fn IOHIDManagerRegisterInputValueCallback(
            manager: Ref,
            callback: extern "C" fn(*mut c_void, IOReturn, *mut c_void, Ref),
            context: *mut c_void,
        );
        fn IOHIDManagerScheduleWithRunLoop(manager: Ref, run_loop: Ref, mode: CFStringRef);
        fn IOHIDManagerOpen(manager: Ref, options: u32) -> IOReturn;
        fn IOHIDManagerClose(manager: Ref, options: u32) -> IOReturn;
        fn IOHIDManagerCopyDevices(manager: Ref) -> CFTypeRef;
        fn IOHIDDeviceGetProperty(device: Ref, key: CFStringRef) -> CFTypeRef;
        fn IOHIDValueGetElement(value: Ref) -> Ref;
        fn IOHIDValueGetIntegerValue(value: Ref) -> CFIndex;
        fn IOHIDValueGetLength(value: Ref) -> CFIndex;
        fn IOHIDValueGetBytePtr(value: Ref) -> *const u8;
        fn IOHIDElementGetUsagePage(element: Ref) -> u32;
        fn IOHIDElementGetUsage(element: Ref) -> u32;
        fn IOHIDElementGetDevice(element: Ref) -> Ref;
    }

    const UTF8: u32 = 0x0800_0100;
    const SINT64: CFIndex = 4;
    const APPLE: i64 = 0x05ac;

    struct Context {
        started: Instant,
        last: HashMap<(usize, u32, u32), Vec<u8>>,
    }

    /// 装置の性質を読む。文字列か数を文字にして返す。
    fn property(device: Ref, name: &CStr) -> Option<String> {
        // SAFETY: 終端つきの文字列から鍵を作り、使い終えたら手放す。返る値は装置が持つ。
        // 種類を確かめてから読む。
        unsafe {
            let key = CFStringCreateWithCString(ptr::null_mut(), name.as_ptr(), UTF8);
            let value = IOHIDDeviceGetProperty(device, key);
            CFRelease(key);
            if value.is_null() {
                return None;
            }
            if CFGetTypeID(value) == CFStringGetTypeID() {
                let mut buf = [0 as c_char; 256];
                if CFStringGetCString(value, buf.as_mut_ptr(), buf.len() as CFIndex, UTF8) {
                    return Some(CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned());
                }
            } else if CFGetTypeID(value) == CFNumberGetTypeID() {
                let mut n: i64 = 0;
                if CFNumberGetValue(value, SINT64, &mut n as *mut i64 as *mut c_void) {
                    return Some(format!("{:#x}", n));
                }
            }
        }
        None
    }

    fn vendor(device: Ref) -> i64 {
        property(device, c"VendorID")
            .and_then(|v| i64::from_str_radix(v.trim_start_matches("0x"), 16).ok())
            .unwrap_or(0)
    }

    extern "C" fn on_value(
        context: *mut c_void,
        _result: IOReturn,
        _sender: *mut c_void,
        value: Ref,
    ) {
        // SAFETY: `run` が渡した `Context` で、`run` が管理を閉じるまで有効である。
        let context = unsafe { &mut *(context as *mut Context) };
        // SAFETY: IOKit が渡す、呼び出しのあいだ有効な値である。
        let (page, usage, device, bytes, integer) = unsafe {
            let element = IOHIDValueGetElement(value);
            let length = IOHIDValueGetLength(value).max(0) as usize;
            let pointer = IOHIDValueGetBytePtr(value);
            let bytes = if pointer.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(pointer, length).to_vec()
            };
            (
                IOHIDElementGetUsagePage(element),
                IOHIDElementGetUsage(element),
                IOHIDElementGetDevice(element),
                bytes,
                IOHIDValueGetIntegerValue(value),
            )
        };
        // キーボードのキー(打った文字が出るので出さない)、ポインターの移動、タッチ。
        if page == 0x07 || page == 0x0d || (page == 0x01 && (0x30..=0x32).contains(&usage)) {
            return;
        }
        // Apple の装置のメーカー独自のデータ(内蔵の感知器などが絶えず送る)。
        if page >= 0xff00 && vendor(device) == APPLE {
            return;
        }
        // 同じ値が続くものは出さない。
        let slot = (device as usize, page, usage);
        if context.last.get(&slot) == Some(&bytes) {
            return;
        }
        context.last.insert(slot, bytes.clone());
        let name = property(device, c"Product").unwrap_or_default();
        let shown = if bytes.len() > 4 || page >= 0xff00 {
            bytes
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            integer.to_string()
        };
        println!(
            "{:>6} ms  hid    device=\"{}\" page={:#04x} usage={:#04x} value={}",
            context.started.elapsed().as_millis(),
            name,
            page,
            usage,
            shown
        );
    }

    pub fn run(seconds: u64) {
        let mtm = MainThreadMarker::new().expect("メインスレッドで動かす");
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        // SAFETY: 引数は列挙の値(1 は入力の見張り)。
        let access = match unsafe { IOHIDCheckAccess(1) } {
            0 => "granted",
            1 => "denied",
            _ => "unknown",
        };
        println!("hid-access: input_monitoring={}", access);

        let started = Instant::now();
        let mut context = Box::new(Context {
            started,
            last: HashMap::new(),
        });
        // SAFETY: 作った管理は、このプログラムの終わりに閉じる。`context` は閉じるまで生きる。
        let manager = unsafe {
            let manager = IOHIDManagerCreate(ptr::null_mut(), 0);
            IOHIDManagerSetDeviceMatching(manager, ptr::null());
            IOHIDManagerRegisterInputValueCallback(
                manager,
                on_value,
                &mut *context as *mut Context as *mut c_void,
            );
            IOHIDManagerScheduleWithRunLoop(manager, CFRunLoopGetMain(), kCFRunLoopDefaultMode);
            let opened = IOHIDManagerOpen(manager, 0);
            println!("hid-open: result={:#x}", opened as u32);
            manager
        };
        // SAFETY: 管理が返す装置の集まりを読み、手放す。
        unsafe {
            let set = IOHIDManagerCopyDevices(manager);
            if !set.is_null() {
                let count = CFSetGetCount(set).max(0) as usize;
                let mut devices = vec![ptr::null(); count];
                CFSetGetValues(set, devices.as_mut_ptr());
                for device in devices {
                    let device = device as Ref;
                    println!(
                        "device vendor={} product={} name=\"{}\" usage_page={} usage={} transport={}",
                        property(device, c"VendorID").unwrap_or_default(),
                        property(device, c"ProductID").unwrap_or_default(),
                        property(device, c"Product").unwrap_or_default(),
                        property(device, c"PrimaryUsagePage").unwrap_or_default(),
                        property(device, c"PrimaryUsage").unwrap_or_default(),
                        property(device, c"Transport").unwrap_or_default(),
                    );
                }
                CFRelease(set);
            }
        }

        let block = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit が渡す、呼び出しのあいだ有効な通知である。
            let event = unsafe { event.as_ref() };
            let kind = match event.r#type() {
                NSEventType::LeftMouseDown
                | NSEventType::RightMouseDown
                | NSEventType::OtherMouseDown => "down",
                NSEventType::LeftMouseUp
                | NSEventType::RightMouseUp
                | NSEventType::OtherMouseUp => "up",
                _ => return,
            };
            println!(
                "{:>6} ms  appkit {} button={}",
                started.elapsed().as_millis(),
                kind,
                event.buttonNumber() + 1
            );
        });
        let mask = NSEventMask::LeftMouseDown
            | NSEventMask::LeftMouseUp
            | NSEventMask::RightMouseDown
            | NSEventMask::RightMouseUp
            | NSEventMask::OtherMouseDown
            | NSEventMask::OtherMouseUp;
        let token = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &block);
        println!("appkit-monitor: started={}", token.is_some());
        println!("press each mouse button one at a time ({} s)", seconds);

        let deadline = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < deadline {
            autoreleasepool(|_| {
                let until = NSDate::dateWithTimeIntervalSinceNow(0.02);
                let event = unsafe {
                    app.nextEventMatchingMask_untilDate_inMode_dequeue(
                        NSEventMask::Any,
                        Some(&until),
                        NSDefaultRunLoopMode,
                        true,
                    )
                };
                if let Some(event) = event {
                    app.sendEvent(&event);
                }
            });
        }
        if let Some(token) = token {
            // SAFETY: 見張りが返した印を 1 回だけ渡す。
            unsafe { NSEvent::removeMonitor(&token) };
        }
        // SAFETY: 上で開いた管理を閉じて手放す。以後 `context` は使われない。
        unsafe {
            IOHIDManagerClose(manager, 0);
            CFRelease(manager as CFTypeRef);
        }
        drop(context);
        println!("done");
    }
}
