//! 途中経過の表示の背景の不透明度と、9 箇所の位置を、実際のウィンドウを作って確かめる
//! (画面に一瞬出る)。マイクも音声認識も使わない。
//!
//! ```text
//! cargo run -p fluo-preview --example opacity_spot_check
//! ```
//!
//! - 不透明度ごとに、ウィンドウ全体の不透明度と、背景の板の 1 点の色の不透明度を出す。
//!   板の不透明度が設定の値と同じで、ウィンドウ全体が 1 なら期待どおりである。
//!   途中経過・処理中・コピーの知らせのそれぞれで測る。
//! - 9 箇所のそれぞれに置いたときの位置と、画面の使える範囲を出す。

#[cfg(target_os = "macos")]
fn main() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSScreen};
    use objc2_foundation::NSPoint;

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    let dir = std::env::temp_dir().join(format!("fluo-opacity-check-{}", std::process::id()));
    let mut failures = 0;

    let contents = [
        (
            "recording",
            fluo_core::Preview::Recording {
                fixed: "明日の会議は午後三時からに変更になりました。".to_string(),
                tail: "資料は".to_string(),
            },
        ),
        ("processing", fluo_core::Preview::Processing),
        ("copied", fluo_core::Preview::Copied),
    ];
    for (name, preview) in &contents {
        let (mut window, mut sink) = fluo_preview::create(&dir);
        for percent in [100u8, 80, 40, 0] {
            window.set_opacity(percent);
            sink.show(&fluo_core::Preview::Hidden);
            window.pump();
            sink.show(preview);
            window.pump();
            let windows = app.windows();
            let Some(panel) = windows.iter().find(|w| w.isVisible()) else {
                println!("{name} {percent}%: no visible window");
                failures += 1;
                continue;
            };
            let Some(view) = panel.contentView() else {
                failures += 1;
                continue;
            };
            let bounds = view.bounds();
            let Some(bitmap) = view.bitmapImageRepForCachingDisplayInRect(bounds) else {
                failures += 1;
                continue;
            };
            view.cacheDisplayInRect_toBitmapImageRep(bounds, &bitmap);
            // 板の下端の中央の少し内側(文字の下の余白で、縁と角の丸みを避けた所)の 1 点。
            // ビットマップの y は上から数える。
            let scale = bitmap.pixelsHigh() as f64 / bounds.size.height;
            let x = bitmap.pixelsWide() / 2;
            let y = bitmap.pixelsHigh() - (4.0 * scale).round() as isize;
            let alpha = bitmap
                .colorAtX_y(x, y)
                .map(|color| color.alphaComponent())
                .unwrap_or(-1.0);
            let expected = f64::from(percent) / 100.0;
            let ok = (alpha - expected).abs() < 0.02 && (panel.alphaValue() - 1.0).abs() < 1e-9;
            if !ok {
                failures += 1;
            }
            println!(
                "{name:>10} {percent:>3}%: window alpha {:.2}, background alpha {:.2} {}",
                panel.alphaValue(),
                alpha,
                if ok { "ok" } else { "NG" }
            );
        }
        sink.show(&fluo_core::Preview::Hidden);
        window.pump();
    }

    // 9 箇所。位置のファイルに箇所を書いてから作り直し、置かれた位置を測る。
    let visible = NSScreen::mainScreen(mtm)
        .map(|screen| screen.visibleFrame())
        .expect("screen");
    println!(
        "visible: x {:.0} y {:.0} w {:.0} h {:.0}",
        visible.origin.x, visible.origin.y, visible.size.width, visible.size.height
    );
    for spot in fluo_preview::place::Spot::all() {
        let kept = fluo_preview::place::Kept { spot, screen: None };
        fluo_preview::place::save(&dir.join(fluo_preview::place::FILE_NAME), kept).unwrap();
        let (mut window, mut sink) = fluo_preview::create(&dir);
        let mut frames = Vec::new();
        for chars in [10, 200] {
            let text: String = "明日の会議は午後三時からに変更になりました。"
                .chars()
                .cycle()
                .take(chars)
                .collect();
            sink.show(&fluo_core::Preview::Recording {
                fixed: text,
                tail: String::new(),
            });
            window.pump();
            let windows = app.windows();
            if let Some(panel) = windows.iter().find(|w| w.isVisible()) {
                frames.push(panel.frame());
            }
        }
        sink.show(&fluo_core::Preview::Hidden);
        window.pump();
        let [small, large] = frames.as_slice() else {
            println!("{}: no visible window", spot.name());
            failures += 1;
            continue;
        };
        let inside = |frame: &objc2_foundation::NSRect| {
            let corner = NSPoint::new(
                frame.origin.x + frame.size.width,
                frame.origin.y + frame.size.height,
            );
            frame.origin.x >= visible.origin.x
                && frame.origin.y >= visible.origin.y
                && corner.x <= visible.origin.x + visible.size.width
                && corner.y <= visible.origin.y + visible.size.height
        };
        if !inside(small) || !inside(large) {
            failures += 1;
        }
        println!(
            "{:>14}: 1 line x {:.0} y {:.0} h {:.0} / 6 lines x {:.0} y {:.0} h {:.0} (top {:.0} -> {:.0})",
            spot.name(),
            small.origin.x,
            small.origin.y,
            small.size.height,
            large.origin.x,
            large.origin.y,
            large.size.height,
            small.origin.y + small.size.height,
            large.origin.y + large.size.height,
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    println!("failures: {failures}");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("macOS only");
}
