//! macOS のウィンドウの操作。メインスレッドからだけ呼ぶ。
//!
//! - 種類は、前面に出ても入力先のアプリから入力の受け先を奪わないパネル
//!   (`NSWindowStyleMaskNonactivatingPanel`、枠なしなのでキー入力も受けない)にする。
//! - マウスの操作は表示のどこでも受ける(表示の上のクリックは下のアプリへ通らない)。待ち受けが
//!   まわるたびにマウスの位置とボタンを読み、表示の上で押したボタンを押したまま動かすと、
//!   表示がマウスに付いて動き、離した位置を覚える。マウスの位置とボタンは `NSEvent` の
//!   クラスの値を読むだけで、入力監視権限を求めない。
//! - 文字と印は、表示の上下の中央に置く。ラベルは `NSBox` ではなく、何もしない土台の
//!   ビューに載せる(`NSBox` の中身の余白で位置がずれないように)。
//! - 画面の共有と録画に写さない(`NSWindowSharingNone`)。
//! - 全画面のアプリの上と、どの操作スペースにも出す(`CanJoinAllSpaces`、
//!   `FullScreenAuxiliary`、ステータスバーの高さの重なり順)。
//! - 不透明度は背景の板の色の不透明度にだけ使い、設定の値(0〜100)をそのまま当てる。
//!   ウィンドウ全体の不透明度(`alphaValue`)は 1 のままにし、文字と印は薄めない。板は単色で、
//!   ぼかしや半透明の素材を使わない(100% で裏がまったく見えないように)。
//! - 位置は画面の 9 箇所に吸い付く。離した画面の一番近い箇所へ移し、箇所と画面を覚える。

use std::path::PathBuf;
use std::time::Instant;

use fluo_core::log;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSBox, NSBoxType, NSColor, NSEvent, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSLineBreakMode, NSPanel, NSScreen, NSStatusWindowLevel,
    NSTextField, NSTitlePosition, NSView, NSWindowCollectionBehavior, NSWindowSharingType,
    NSWindowStyleMask,
};
use objc2_foundation::{
    ns_string, NSAttributedString, NSAttributedStringKey, NSDictionary, NSMutableAttributedString,
    NSNumber, NSPoint, NSRect, NSSize, NSString,
};

use crate::place::{self, Kept, Rect};
use crate::text::{self, Content};
use crate::Surface;

/// ログに書く出どころの名前。
const LOG: &str = "preview";

/// 文字の大きさ(ポイント)。少し離れても読めるよう、メニューなどの標準(13)より大きくする。
const FONT_SIZE: f64 = 16.0;
/// 録音中の印と処理中の印の大きさ(ポイント)。
const MARK_SIZE: f64 = 10.0;
/// 文字の幅の下限(ポイント)。
const MIN_TEXT_WIDTH: f64 = 64.0;
/// 印の左の余白(ポイント)。
const PAD_LEFT: f64 = 12.0;
/// 印の欄の幅(ポイント)。
const MARK_WIDTH: f64 = 16.0;
/// 文字の右と上下の余白(ポイント)。
const PAD_RIGHT: f64 = 16.0;
const PAD_Y: f64 = 9.0;
/// 角の丸み(ポイント)。
const CORNER: f64 = 12.0;

/// 文字の左端の位置(ポイント)。
const TEXT_X: f64 = PAD_LEFT + MARK_WIDTH;

struct Window {
    panel: Retained<NSPanel>,
    background: Retained<NSBox>,
    mark: Retained<NSTextField>,
    label: Retained<NSTextField>,
}

/// ドラッグの様子。
struct Drag {
    /// 押した位置から、表示の左下までのずれ。
    offset: NSPoint,
}

pub(crate) struct MacSurface {
    window: Option<Window>,
    /// 動かした位置を覚えるファイル。
    position_file: PathBuf,
    /// 覚えている位置(9 箇所のどれかと、離した画面)。なければ下端の中央。
    kept: Kept,
    /// 背景の板の不透明度(0〜1)。
    opacity: f64,
    /// いま見せているもの。隠しているときは `None`。
    content: Option<Content>,
    /// 見せ始めた時刻(印の動きの基準)。
    shown_at: Instant,
    /// 最後に置いたときの、画面の使える範囲。変わったら置き直す。
    placed_on: Option<NSRect>,
    /// ドラッグしているあいだの様子。
    drag: Option<Drag>,
    /// 前回の待ち受けで、マウスの左ボタンが押されていたか。
    was_pressed: bool,
    /// 震わせているあいだの、震わせ始めた時刻と元の位置(左下)。
    shake: Option<(Instant, NSPoint)>,
}

impl MacSurface {
    pub(crate) fn new(position_file: PathBuf) -> Self {
        let kept = place::load(&position_file).unwrap_or_default();
        MacSurface {
            window: None,
            position_file,
            kept,
            opacity: f64::from(fluo_core::PreviewConfig::OPACITY_DEFAULT) / 100.0,
            content: None,
            shown_at: Instant::now(),
            placed_on: None,
            drag: None,
            was_pressed: false,
            shake: None,
        }
    }

    /// 文字と大きさを決め、画面の使える範囲 `visible` の覚えた箇所に置く。`animate` なら
    /// 動かす様子を見せる(離して箇所へ吸い付くとき)。
    fn layout(&mut self, visible: NSRect, animate: bool) {
        let Some(content) = self.content.clone() else {
            return;
        };
        let spot = self.kept.spot;
        let Some(window) = &self.window else {
            return;
        };
        let (max_width, max_height) = place::max_size(to_rect(visible));
        let max_text_width = (max_width - TEXT_X - PAD_RIGHT).max(MIN_TEXT_WIDTH);
        let line_height = line_height(&window.label);
        // 行数の上限はない。画面の使える範囲の高さに入りきらないときだけ、先頭を落とす。
        let max_text_height = (max_height - PAD_Y * 2.0).max(line_height);

        // 高さの上限に収まるまで、先頭を落とす(落とす文字数を二分探索で決める)。「…」は付けない。
        let fit_size = |drop: usize| -> NSSize {
            let (fixed, tail) = text::drop_head(&content.fixed, &content.tail, drop);
            window
                .label
                .setAttributedStringValue(&attributed(&content, &fixed, &tail, 0.0));
            window
                .label
                .sizeThatFits(NSSize::new(max_text_width, 100_000.0))
        };
        let mut fit = fit_size(0);
        if fit.height.ceil() > max_text_height {
            let total = content.fixed.chars().count() + content.tail.chars().count();
            let (mut low, mut high) = (1, total);
            while low < high {
                let middle = (low + high) / 2;
                if fit_size(middle).height.ceil() > max_text_height {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            fit = fit_size(low);
        }

        let text_width = fit.width.ceil().clamp(MIN_TEXT_WIDTH, max_text_width);
        let text_height = fit.height.ceil().clamp(line_height, max_text_height);
        let size = NSSize::new(TEXT_X + text_width + PAD_RIGHT, text_height + PAD_Y * 2.0);
        // 文字は上下の中央に置く。
        let text_y = ((size.height - text_height) / 2.0).round();
        window.label.setFrame(NSRect::new(
            NSPoint::new(TEXT_X, text_y),
            NSSize::new(text_width, text_height),
        ));
        // 印は、1 行なら表示の上下の中央、2 行以上なら 1 行目の上下の中央にそろえる。
        // 印の高さは印そのものの大きさで測る(行の高さの枠に入れると上に寄るため)。
        let mark_height = window
            .mark
            .sizeThatFits(NSSize::new(MARK_WIDTH, 1000.0))
            .height
            .ceil();
        let mark_center = if text_height < line_height * 1.5 {
            size.height / 2.0
        } else {
            text_y + text_height - line_height / 2.0
        };
        window.mark.setFrame(NSRect::new(
            NSPoint::new(PAD_LEFT, (mark_center - mark_height / 2.0).round()),
            NSSize::new(MARK_WIDTH, mark_height),
        ));
        window
            .background
            .setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));

        let (x, y) = place::origin(spot, size.width, size.height, to_rect(visible));
        let frame = NSRect::new(NSPoint::new(x, y), size);
        if animate {
            window.panel.setFrame_display_animate(frame, true, true);
        } else {
            window.panel.setFrame_display(frame, true);
        }
        window.background.setNeedsDisplay(true);
        self.placed_on = Some(visible);
    }

    /// 印を動かす。
    fn animate(&self) {
        let (Some(window), Some(content)) = (&self.window, &self.content) else {
            return;
        };
        let seconds = self.shown_at.elapsed().as_secs_f64();
        if content.copied {
            // コピーの知らせは動かさない。
            window.mark.setAlphaValue(1.0);
        } else if content.recording {
            window.mark.setAlphaValue(text::pulse(seconds));
        } else {
            window.mark.setAlphaValue(text::pulse(seconds * 2.0));
            // 「Processing」の後ろの 3 つの点を流す。文字の幅は変わらない。
            window.label.setAttributedStringValue(&attributed(
                content,
                &content.fixed,
                &content.tail,
                seconds,
            ));
        }
    }

    /// マウスの位置とボタンを読み、表示の上で押して動かしたら表示を付いて動かす。
    fn follow_mouse(&mut self, mtm: MainThreadMarker) {
        let Some(window) = &self.window else {
            return;
        };
        let mouse = NSEvent::mouseLocation();
        let pressed = NSEvent::pressedMouseButtons() & 1 == 1;
        let frame = window.panel.frame();
        let over_panel = mouse.x >= frame.origin.x
            && mouse.x <= frame.origin.x + frame.size.width
            && mouse.y >= frame.origin.y
            && mouse.y <= frame.origin.y + frame.size.height;

        match &self.drag {
            Some(drag) if pressed => {
                let origin = NSPoint::new(
                    (mouse.x - drag.offset.x).round(),
                    (mouse.y - drag.offset.y).round(),
                );
                window.panel.setFrameOrigin(origin);
            }
            Some(_) => {
                // 離した。マウスのある画面(なければ表示のある画面)の 9 箇所のうち、一番近い
                // 箇所へ吸い付かせ、箇所と画面を覚える。
                self.drag = None;
                let screen = screen_at(mtm, mouse)
                    .or_else(|| window.panel.screen())
                    .or_else(|| NSScreen::mainScreen(mtm));
                if let Some(screen) = screen {
                    let visible = screen.visibleFrame();
                    let spot = place::nearest(to_rect(window.panel.frame()), to_rect(visible));
                    self.kept = Kept {
                        spot,
                        screen: screen_number(&screen),
                    };
                    match place::save(&self.position_file, self.kept) {
                        Ok(()) => log::info(LOG, &format!("position saved: {}", spot.name())),
                        Err(error) => {
                            log::warn(LOG, &format!("could not save the position: {}", error))
                        }
                    }
                    self.layout(visible, true);
                }
            }
            None if pressed && !self.was_pressed && over_panel => {
                self.drag = Some(Drag {
                    offset: NSPoint::new(mouse.x - frame.origin.x, mouse.y - frame.origin.y),
                });
            }
            None => {}
        }
        self.was_pressed = pressed;
    }
}

/// 画面の番号(OS が画面ごとに振る番号)。
fn screen_number(screen: &NSScreen) -> Option<u32> {
    let description = screen.deviceDescription();
    let value = description.objectForKey(ns_string!("NSScreenNumber"))?;
    let number = value.downcast::<NSNumber>().ok()?;
    Some(number.unsignedIntValue())
}

/// 番号 `number` の画面。いまつながっていなければ `None`。
fn screen_by_number(mtm: MainThreadMarker, number: u32) -> Option<Retained<NSScreen>> {
    NSScreen::screens(mtm)
        .iter()
        .find(|screen| screen_number(screen) == Some(number))
}

/// 点 `point` を含む画面。
fn screen_at(mtm: MainThreadMarker, point: NSPoint) -> Option<Retained<NSScreen>> {
    NSScreen::screens(mtm).iter().find(|screen| {
        let frame = screen.frame();
        point.x >= frame.origin.x
            && point.x < frame.origin.x + frame.size.width
            && point.y >= frame.origin.y
            && point.y < frame.origin.y + frame.size.height
    })
}

/// 背景の板の色。不透明度 `opacity`(0〜1)をそのまま色の不透明度にする。
fn fill_color(opacity: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(16.0 / 255.0, 16.0 / 255.0, 20.0 / 255.0, opacity)
}

fn to_rect(rect: NSRect) -> Rect {
    Rect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

fn line_height(label: &NSTextField) -> f64 {
    let font = NSFont::systemFontOfSize(FONT_SIZE);
    let white = NSColor::whiteColor();
    label.setAttributedStringValue(&styled("Ag", &white, &font));
    label
        .sizeThatFits(NSSize::new(1000.0, 1000.0))
        .height
        .ceil()
}

fn small_label(
    mtm: MainThreadMarker,
    text: &str,
    size: f64,
    color: &NSColor,
) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.setEditable(false);
    label.setSelectable(false);
    label.setBezeled(false);
    label.setDrawsBackground(false);
    label.setAttributedStringValue(&styled(text, color, &NSFont::systemFontOfSize(size)));
    label
}

fn build(mtm: MainThreadMarker, opacity: f64) -> Window {
    let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(200.0, 40.0));
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        rect,
        style,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: 閉じても解放しない(Retained が持つ)。
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setHidesOnDeactivate(false);
    panel.setLevel(NSStatusWindowLevel);
    // 表示のどこでも掴めるように、マウスの操作を受ける。枠なしで入力先のアプリを手放させない
    // パネルなので、押してもキー入力の受け先は変わらない。
    panel.setIgnoresMouseEvents(false);
    panel.setSharingType(NSWindowSharingType::None);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    // 半透明の表示に影を付けると濁るので、付けない。縁の細い線で輪郭を出す。
    panel.setHasShadow(false);
    // ウィンドウ全体は薄めない(背景の色の不透明度と掛け合わさって、100% でも透けるため)。
    panel.setAlphaValue(1.0);

    let background = NSBox::initWithFrame(NSBox::alloc(mtm), rect);
    background.setBoxType(NSBoxType::Custom);
    background.setTitlePosition(NSTitlePosition::NoTitle);
    background.setCornerRadius(CORNER);
    background.setFillColor(&fill_color(opacity));
    background.setBorderWidth(1.0);
    background.setBorderColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
        1.0, 1.0, 1.0, 0.16,
    ));
    // 土台のビューに背景の板と文字を並べて載せる。
    let root = NSView::initWithFrame(NSView::alloc(mtm), rect);
    root.addSubview(&background);
    panel.setContentView(Some(&root));

    let mark = small_label(mtm, "●", MARK_SIZE, &NSColor::systemRedColor());
    root.addSubview(&mark);

    let label = NSTextField::labelWithString(&NSString::from_str(""), mtm);
    label.setEditable(false);
    label.setSelectable(false);
    label.setBezeled(false);
    label.setDrawsBackground(false);
    label.setMaximumNumberOfLines(0);
    label.setLineBreakMode(NSLineBreakMode::ByCharWrapping);
    root.addSubview(&label);

    log::info(LOG, "window created");
    Window {
        panel,
        background,
        mark,
        label,
    }
}

/// 文字列に色と大きさを付ける。
fn styled(text: &str, color: &NSColor, font: &NSFont) -> Retained<NSAttributedString> {
    // SAFETY: OS が持つ定数を読むだけである。
    let (font_key, color_key): (&NSAttributedStringKey, &NSAttributedStringKey) =
        unsafe { (NSFontAttributeName, NSForegroundColorAttributeName) };
    let values: [&AnyObject; 2] = [font, color];
    let attributes = NSDictionary::from_slices(&[font_key, color_key], &values);
    // SAFETY: 文字列と、値の型が合った属性を渡す。
    unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(text),
            Some(&attributes),
        )
    }
}

fn white(alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, alpha)
}

/// 見せる文字列。処理中なら、後ろに `seconds` に合わせた濃さの点を 3 つ添える。
fn attributed(
    content: &Content,
    fixed: &str,
    tail: &str,
    seconds: f64,
) -> Retained<NSAttributedString> {
    let font = NSFont::systemFontOfSize(FONT_SIZE);
    let whole = NSMutableAttributedString::new();
    if !fixed.is_empty() {
        whole.appendAttributedString(&styled(fixed, &white(0.95), &font));
    }
    if !tail.is_empty() {
        let alpha = if content.recording { 0.5 } else { 0.85 };
        whole.appendAttributedString(&styled(tail, &white(alpha), &font));
    }
    if !content.recording && !content.copied {
        whole.appendAttributedString(&styled(" ", &white(0.0), &font));
        for alpha in text::wave(seconds) {
            whole.appendAttributedString(&styled("•", &white(alpha), &font));
        }
    }
    Retained::into_super(whole)
}

impl Surface for MacSurface {
    fn show(&mut self, content: &Content) {
        let Some(mtm) = MainThreadMarker::new() else {
            log::error(LOG, "show was not called on the main thread");
            return;
        };
        let opacity = self.opacity;
        let window = self.window.get_or_insert_with(|| build(mtm, opacity));
        let was_visible = window.panel.isVisible();
        let changed_kind = self.content.as_ref().is_none_or(|previous| {
            previous.recording != content.recording || previous.copied != content.copied
        });
        if !was_visible || changed_kind {
            self.shown_at = Instant::now();
            // コピーの知らせは、同じ印の欄に済みの印を出す。
            let (mark, color) = if content.copied {
                ("✓", NSColor::systemGreenColor())
            } else if content.recording {
                ("●", NSColor::systemRedColor())
            } else {
                ("●", white(0.9))
            };
            window.mark.setAttributedStringValue(&styled(
                mark,
                &color,
                &NSFont::systemFontOfSize(MARK_SIZE),
            ));
        }
        self.content = Some(content.clone());
        // 震わせていたら止める(位置は下で置き直す)。
        self.shake = None;

        // ドラッグ中は位置を変えない(大きさは離したときに合わせる)。
        if self.drag.is_some() {
            return;
        }
        // 見せ始めは、覚えた画面がつながっていればその画面、なければ入力を受けているアプリの
        // 画面(なければ主な画面)に置く。見せているあいだは表示のある画面に置く。
        let window = self.window.as_ref().expect("built above");
        let screen = if was_visible {
            window.panel.screen().or_else(|| NSScreen::mainScreen(mtm))
        } else {
            self.kept
                .screen
                .and_then(|number| screen_by_number(mtm, number))
                .or_else(|| NSScreen::mainScreen(mtm))
        };
        let Some(screen) = screen else {
            return;
        };
        self.layout(screen.visibleFrame(), false);
        self.animate();
        let window = self.window.as_ref().expect("built above");
        if !window.panel.isVisible() {
            window.panel.orderFrontRegardless();
        }
    }

    fn hide(&mut self) {
        if let Some(window) = &self.window {
            window.panel.orderOut(None);
        }
        self.content = None;
        self.drag = None;
        self.placed_on = None;
        self.shake = None;
    }

    fn shake(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        if self.content.is_none() || !window.panel.isVisible() {
            return;
        }
        // ドラッグ中なら、離した扱いにせずドラッグをやめ、いまの位置で震わせる。
        self.drag = None;
        self.shake = Some((Instant::now(), window.panel.frame().origin));
    }

    fn set_opacity(&mut self, percent: u8) {
        self.opacity = f64::from(percent.min(100)) / 100.0;
        if let Some(window) = &self.window {
            window.background.setFillColor(&fill_color(self.opacity));
        }
    }

    fn tick(&mut self) {
        if self.content.is_none() {
            return;
        }
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if let Some((started, origin)) = self.shake {
            // 震わせているあいだは、ドラッグも置き直しもしない(消すのは呼び出し側)。
            if let Some(window) = &self.window {
                let dx = text::shake_offset(started.elapsed().as_secs_f64());
                window
                    .panel
                    .setFrameOrigin(NSPoint::new(origin.x + dx, origin.y));
            }
            self.animate();
            return;
        }
        self.follow_mouse(mtm);
        if self.drag.is_none() {
            // 画面の大きさや配置が変わったら、表示のある画面の中へ置き直す。
            let screen = self
                .window
                .as_ref()
                .and_then(|window| window.panel.screen())
                .or_else(|| NSScreen::mainScreen(mtm));
            if let Some(screen) = screen {
                let visible = screen.visibleFrame();
                if self.placed_on != Some(visible) {
                    self.layout(visible, false);
                }
            }
        }
        self.animate();
    }
}
