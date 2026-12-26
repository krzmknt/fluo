//! 長い途中経過を渡して、途中経過の表示が行数に合わせて高くなり、上限で止まるかを確かめる。
//! 実際のウィンドウを作って測る(画面に一瞬出る)。マイクも音声認識も使わない。
//!
//! ```text
//! cargo run -p fluo-preview --example grow_check
//! ```
//!
//! 文字数ごとに、表示の幅と高さ(ポイント)を出す。高さが文字数とともに増え、上限で止まれば
//! 期待どおりである。

#[cfg(target_os = "macos")]
fn main() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    let dir = std::env::temp_dir().join(format!("fluo-grow-check-{}", std::process::id()));
    let (mut window, mut sink) = fluo_preview::create(&dir);
    let sentence = "明日の会議は午後三時からに変更になりました。資料は前日までに共有してください。";
    let mut previous = 0.0;
    let mut grew = 0;
    for chars in [10, 40, 80, 120, 160, 200, 260, 320, 400, 600, 1000] {
        let text: String = sentence.chars().cycle().take(chars).collect();
        sink.show(&fluo_core::Preview::Recording {
            fixed: text,
            tail: "続き".to_string(),
        });
        window.pump();
        let windows = app.windows();
        let Some(panel) = windows.iter().find(|w| w.isVisible()) else {
            println!("{chars} chars: no visible window");
            continue;
        };
        let frame = panel.frame();
        if frame.size.height > previous + 0.5 {
            grew += 1;
        }
        previous = frame.size.height;
        println!(
            "{:>5} chars: width {:>5.0} height {:>5.0}",
            chars, frame.size.width, frame.size.height
        );
    }
    sink.show(&fluo_core::Preview::Hidden);
    window.pump();
    let _ = std::fs::remove_dir_all(&dir);
    println!("height grew {grew} times");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("macOS only");
}
