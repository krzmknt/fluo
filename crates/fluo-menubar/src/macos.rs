//! macOS の操作。メニューバーへの表示は tray-icon に任せ、待ち受けは AppKit のものを回す。

use std::ffi::c_void;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Instant;

use block2::RcBlock;
use fluo_core::SettingChange;
use fluo_core::{log, MenubarEvent, MenubarLayer, Permission, State, StatusSink};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::Bool;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSEvent, NSEventMask, NSFont, NSMenu,
    NSSlider, NSSound, NSTextAlignment, NSTextField, NSView,
};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_foundation::{
    ns_string, NSDate, NSDefaultRunLoopMode, NSDictionary, NSNumber, NSPoint, NSRect, NSRunLoop,
    NSRunLoopCommonModes, NSSize, NSString, NSTimer,
};
use tray_icon::menu::{
    CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::core::{Core, Files, Message, Platform, Sink, SliderRead, Target};
use crate::icons;
use crate::model::{
    history_entry_id, Action, HistoryRow, Item, Notification, Permissions, Sound, HISTORY_CLEAR,
    HISTORY_EMPTY, HISTORY_HINT, HISTORY_OFF, HISTORY_SAVE, HISTORY_TITLE,
};

/// ログに書く出どころの名前。
const LOG: &str = "menubar";

/// 待ち受けを 1 回まわす間隔(秒)。50 ミリ秒以内にする。
const TICK_SECONDS: f64 = 0.025;

/// 終了の項目が選ばれたかを確かめる間隔(秒)。
const WAIT_SECONDS: f64 = 0.1;

const MICROPHONE_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
const ACCESSIBILITY_SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
}

pub(crate) struct MacMenubar {
    sender: Sender<Message>,
    receiver: Option<Receiver<Message>>,
    files: Files,
}

impl MacMenubar {
    pub(crate) fn new(sender: Sender<Message>, receiver: Receiver<Message>, files: Files) -> Self {
        MacMenubar {
            sender,
            receiver: Some(receiver),
            files,
        }
    }
}

/// 待ち受けのあいだ、時計の呼び出しから使うもの。
struct Context<'a> {
    core: Core<MacPlatform>,
    on_event: &'a mut dyn FnMut(MenubarEvent),
    /// 待ち受けの 1 回の途中か。途中で時計がもう一度呼ばれても、重ねて回さない。
    busy: bool,
}

fn tick(context: &mut Context<'_>) {
    if context.busy {
        return;
    }
    context.busy = true;
    let mut clicked = Vec::new();
    while let Ok(event) = MenuEvent::receiver().try_recv() {
        if let Some(action) = Action::from_id(event.id.as_ref()) {
            clicked.push(action);
        }
    }
    context
        .core
        .tick(Instant::now(), &clicked, context.on_event);
    context.busy = false;
}

impl MenubarLayer for MacMenubar {
    fn status_sink(&self) -> Box<dyn StatusSink> {
        Box::new(Sink(self.sender.clone()))
    }

    fn run(&mut self, on_event: &mut dyn FnMut(MenubarEvent)) {
        let Some(receiver) = self.receiver.take() else {
            log::error(LOG, "run was called twice");
            return;
        };
        let Some(mtm) = MainThreadMarker::new() else {
            log::error(LOG, "run was not called on the main thread");
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        // Dock にもアプリの切り替えにも出さない。
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        app.finishLaunching();

        let mut context = Context {
            core: Core::new(MacPlatform::new(), receiver, self.files.clone()),
            on_event,
            busy: false,
        };
        let pointer = &mut context as *mut Context<'_> as usize;

        // 時計は、項目の一覧を開いているあいだも呼ばれる種別で回す。
        let block = RcBlock::new(move |_timer: std::ptr::NonNull<NSTimer>| {
            // SAFETY: `context` はこの関数の終わりまで生きていて、時計はその前に止める。
            // 時計はメインスレッドの待ち受けの中からだけ呼ばれる。
            let context = unsafe { &mut *(pointer as *mut Context<'_>) };
            tick(context);
        });
        // SAFETY: メインスレッドで、生きている時計と待ち受けを結び付ける。
        let timer = unsafe {
            let timer = NSTimer::timerWithTimeInterval_repeats_block(TICK_SECONDS, true, &block);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        };

        loop {
            // SAFETY: 上と同じ。時計の呼び出しの外で、短く読むだけである。
            if unsafe { (*(pointer as *mut Context<'_>)).core.quit_requested() } {
                break;
            }
            autoreleasepool(|_| {
                let until = NSDate::dateWithTimeIntervalSinceNow(WAIT_SECONDS);
                // SAFETY: メインスレッドで、既定の種別の待ち受けを回す。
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
        timer.invalidate();
        log::info(LOG, "quit");
    }
}

struct MacPlatform {
    tray: Option<TrayIcon>,
    /// メニューに載せた不透明度のスライダー。
    slider: Option<Slider>,
}

impl MacPlatform {
    fn new() -> Self {
        MacPlatform {
            tray: None,
            slider: None,
        }
    }

    fn tray(&mut self) -> Option<&TrayIcon> {
        if self.tray.is_none() {
            match TrayIconBuilder::new().with_tooltip("Fluo").build() {
                Ok(tray) => self.tray = Some(tray),
                Err(error) => log::error(LOG, &format!("could not create the icon: {}", error)),
            }
        }
        self.tray.as_ref()
    }
}

fn spawn(mut command: Command, what: &str) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(mut child) => {
            // 終わりを受け取るだけのスレッド。
            thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Err(error) => log::warn(LOG, &format!("could not run {}: {}", what, error)),
    }
}

fn microphone_permission() -> Permission {
    // SAFETY: 種別の名前は OS が持つ定数で、状態を読むだけである。
    let status = unsafe {
        match AVMediaTypeAudio {
            Some(media) => AVCaptureDevice::authorizationStatusForMediaType(media),
            None => return Permission::Denied,
        }
    };
    if status == AVAuthorizationStatus::Authorized {
        Permission::Granted
    } else if status == AVAuthorizationStatus::NotDetermined {
        Permission::Undetermined
    } else {
        Permission::Denied
    }
}

impl Platform for MacPlatform {
    fn permissions(&mut self) -> Permissions {
        // SAFETY: 引数のない、状態を読むだけの関数である。
        let trusted = unsafe { AXIsProcessTrusted() } != 0;
        Permissions {
            microphone: microphone_permission(),
            accessibility: if trusted {
                Permission::Granted
            } else {
                Permission::Denied
            },
        }
    }

    fn show_icon(&mut self, state: State) {
        let icon = icons::bitmap(state).and_then(|bitmap| {
            Icon::from_rgba(bitmap.rgba, bitmap.width, bitmap.height)
                .map_err(|error| error.to_string())
        });
        let icon = match icon {
            Ok(icon) => icon,
            Err(error) => {
                log::error(LOG, &format!("could not draw the icon: {}", error));
                return;
            }
        };
        if let Some(tray) = self.tray() {
            // 絵の透明でない部分だけを使わせる(明るい表示と暗い表示の両方で見える)。
            tray.set_icon_templated(Some(icon)).unwrap_or_else(|error| {
                log::error(LOG, &format!("could not set the icon: {}", error))
            });
            // 絵の場所(画面の点の数で数えた値)。実機の確認で、絵の写しを取るのに使う。
            match tray.rect() {
                Some(rect) => log::info(
                    LOG,
                    &format!(
                        "icon state={} x={} y={} w={} h={}",
                        state.as_str(),
                        rect.position.x,
                        rect.position.y,
                        rect.size.width,
                        rect.size.height
                    ),
                ),
                None => log::info(LOG, &format!("icon state={}", state.as_str())),
            }
        }
    }

    fn show_items(&mut self, items: &[Item]) {
        let menu = Menu::new();
        // スライダーの行は、いったん普通の行として足し、後で OS の項目にスライダーを載せる。
        let mut slider_at = None;
        for (index, item) in items.iter().enumerate() {
            let result = match item {
                Item::OpacitySlider { title, percent } => {
                    slider_at = Some((index, title.clone(), *percent));
                    menu.append(&MenuItem::with_id(SLIDER_ID, title, true, None))
                }
                Item::History { saving, rows } => menu.append(&history_submenu(*saving, rows)),
                Item::Label(text) => menu.append(&MenuItem::new(text, false, None)),
                Item::Separator => menu.append(&PredefinedMenuItem::separator()),
                Item::Button { action, text } => {
                    menu.append(&MenuItem::with_id(action.menu_id(), text, true, None))
                }
                Item::Check {
                    action,
                    text,
                    checked,
                    enabled,
                } => menu.append(&CheckMenuItem::with_id(
                    action.id(),
                    text,
                    *enabled,
                    *checked,
                    None,
                )),
            };
            if let Err(error) = result {
                log::error(LOG, &format!("could not add an item: {}", error));
            }
        }
        self.slider = None;
        if let Some((index, title, percent)) = slider_at {
            self.slider = attach_slider(&menu, index, &title, percent);
        }
        if let Some(tray) = self.tray() {
            tray.set_menu(Some(Box::new(menu)));
        }
    }

    fn play(&mut self, sound: Sound) {
        // macOS が初めから備える短い音。
        let name = match sound {
            Sound::Start => ns_string!("Tink"),
            Sound::End => ns_string!("Pop"),
        };
        if let Some(sound) = NSSound::soundNamed(name) {
            sound.play();
        }
    }

    fn notify(&mut self, notification: &Notification) {
        // 通知は macOS が備える osascript に出させる。文は引数で渡し、スクリプトに埋め込まない。
        let mut command = Command::new("/usr/bin/osascript");
        command
            .arg("-e")
            .arg("on run argv")
            .arg("-e")
            .arg("display notification (item 2 of argv) with title (item 1 of argv)")
            .arg("-e")
            .arg("end run")
            .arg(&notification.title)
            .arg(&notification.body);
        spawn(command, "osascript");
    }

    fn open(&mut self, target: &Target) {
        let mut command = Command::new("/usr/bin/open");
        match target {
            Target::TextFile(path) => {
                // 既定のテキストエディタで開く。
                command.arg("-t").arg(path);
            }
            Target::MicrophoneSettings => {
                command.arg(MICROPHONE_SETTINGS);
            }
            Target::AccessibilitySettings => {
                command.arg(ACCESSIBILITY_SETTINGS);
            }
        }
        spawn(command, "open");
    }

    fn request_microphone(&mut self) {
        let block = RcBlock::new(|granted: Bool| {
            log::info(
                LOG,
                &format!("microphone permission granted={}", granted.as_bool()),
            );
        });
        // SAFETY: 種別の名前は OS が持つ定数。答えは別のスレッドで届き、ログに書くだけである。
        unsafe {
            if let Some(media) = AVMediaTypeAudio {
                AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &block);
            }
        }
    }

    fn request_accessibility(&mut self) {
        // 確認の窓を出させる指定。窓には、システム設定の該当の画面を開くボタンがある。
        let key: &NSString = ns_string!("AXTrustedCheckOptionPrompt");
        let value = NSNumber::new_bool(true);
        let options = NSDictionary::from_slices(&[key], &[&*value]);
        // SAFETY: 辞書は呼び出しのあいだ生きている。NSDictionary はそのまま CFDictionary として渡せる。
        unsafe {
            AXIsProcessTrustedWithOptions(&*options as *const _ as *const c_void);
        }
    }

    fn set_slider(&mut self, percent: u8) {
        if let Some(slider) = &mut self.slider {
            slider.slider.setDoubleValue(f64::from(percent));
            slider.show(percent);
        }
    }

    fn read_slider(&mut self) -> Option<SliderRead> {
        let slider = self.slider.as_mut()?;
        let percent = slider.slider.doubleValue().round().clamp(0.0, 100.0) as u8;
        slider.show(percent);
        Some(SliderRead {
            percent,
            pressed: NSEvent::pressedMouseButtons() & 1 == 1,
        })
    }
}

/// 履歴の行の下の一覧を作る。1 件ずつの行にはツールチップで全文を添える。
fn history_submenu(saving: bool, rows: &[HistoryRow]) -> Submenu {
    let submenu = Submenu::new(HISTORY_TITLE, true);
    let add = |result: Result<(), tray_icon::menu::Error>| {
        if let Err(error) = result {
            log::error(LOG, &format!("could not add a history item: {}", error));
        }
    };
    // ツールチップを付ける行の位置と全文。
    let mut tips: Vec<(usize, &str)> = Vec::new();
    if !saving {
        add(submenu.append(&MenuItem::new(HISTORY_OFF, false, None)));
    } else if rows.is_empty() {
        add(submenu.append(&MenuItem::new(HISTORY_EMPTY, false, None)));
    } else {
        add(submenu.append(&MenuItem::new(HISTORY_HINT, false, None)));
        for (index, row) in rows.iter().enumerate() {
            tips.push((index + 1, row.full.as_str()));
            add(submenu.append(&MenuItem::with_id(
                history_entry_id(row.at_ms),
                &row.text,
                true,
                None,
            )));
        }
    }
    add(submenu.append(&PredefinedMenuItem::separator()));
    add(submenu.append(&CheckMenuItem::with_id(
        Action::Change(SettingChange::HistoryEnabled(!saving)).id(),
        HISTORY_SAVE,
        true,
        saving,
        None,
    )));
    add(submenu.append(&MenuItem::with_id(
        Action::ClearHistory.id(),
        HISTORY_CLEAR,
        saving && !rows.is_empty(),
        None,
    )));
    // SAFETY: muda が作って持つ NSMenu を、メインスレッドで読み、ツールチップを付けるだけである。
    let ns_menu = unsafe { &*(submenu.ns_menu() as *const NSMenu) };
    for (index, full) in tips {
        if let Some(item) = isize::try_from(index)
            .ok()
            .and_then(|index| ns_menu.itemAtIndex(index))
        {
            item.setToolTip(Some(&NSString::from_str(full)));
        }
    }
    submenu
}

/// スライダーの行の項目の名前。選ばれても何もしない(値は待ち受けのたびに読む)。
const SLIDER_ID: &str = "preview-opacity-slider";
/// スライダーの行の幅と高さ(ポイント)。
const SLIDER_ROW_WIDTH: f64 = 260.0;
const SLIDER_ROW_HEIGHT: f64 = 46.0;
/// 行の左右の余白(ポイント)。一覧のほかの項目の文字の位置にそろえる。
const SLIDER_ROW_PAD: f64 = 14.0;

/// メニューに載せた不透明度のスライダー。
struct Slider {
    slider: Retained<NSSlider>,
    /// 今の値(%)を見せる文字。
    value: Retained<NSTextField>,
    /// 見せている値。
    shown: Option<u8>,
}

impl Slider {
    fn show(&mut self, percent: u8) {
        if self.shown != Some(percent) {
            self.value
                .setStringValue(&NSString::from_str(&format!("{}%", percent)));
            self.shown = Some(percent);
        }
    }
}

fn row_label(mtm: MainThreadMarker, text: &str, rect: NSRect) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    label.setFont(Some(&NSFont::menuFontOfSize(0.0)));
    label.setTextColor(Some(&NSColor::labelColor()));
    label.setFrame(rect);
    label
}

/// `menu` の `index` 番目の項目に、題と今の値(%)とスライダーを並べた行を載せる。
fn attach_slider(menu: &Menu, index: usize, title: &str, percent: u8) -> Option<Slider> {
    let mtm = MainThreadMarker::new()?;
    // SAFETY: muda が作って持つ NSMenu を、メインスレッドで読むだけである。
    let ns_menu = unsafe { &*(menu.ns_menu() as *const NSMenu) };
    let Ok(index) = isize::try_from(index) else {
        return None;
    };
    let Some(item) = ns_menu.itemAtIndex(index) else {
        log::error(LOG, "could not find the opacity row");
        return None;
    };
    let row = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(SLIDER_ROW_WIDTH, SLIDER_ROW_HEIGHT),
        ),
    );
    let inner = SLIDER_ROW_WIDTH - SLIDER_ROW_PAD * 2.0;
    let top = NSRect::new(
        NSPoint::new(SLIDER_ROW_PAD, 24.0),
        NSSize::new(inner - 48.0, 18.0),
    );
    row.addSubview(&row_label(mtm, title, top));
    let value = row_label(
        mtm,
        &format!("{}%", percent),
        NSRect::new(
            NSPoint::new(SLIDER_ROW_PAD + inner - 48.0, 24.0),
            NSSize::new(48.0, 18.0),
        ),
    );
    value.setAlignment(NSTextAlignment::Right);
    value.setTextColor(Some(&NSColor::secondaryLabelColor()));
    row.addSubview(&value);
    // SAFETY: 受け手と呼ぶ名前を渡さない(値は待ち受けのたびに読む)。
    let slider = unsafe {
        NSSlider::sliderWithValue_minValue_maxValue_target_action(
            f64::from(percent),
            0.0,
            100.0,
            None,
            None,
            mtm,
        )
    };
    slider.setContinuous(true);
    slider.setFrame(NSRect::new(
        NSPoint::new(SLIDER_ROW_PAD, 4.0),
        NSSize::new(inner, 20.0),
    ));
    row.addSubview(&slider);
    item.setView(Some(&row));
    Some(Slider {
        slider,
        value,
        shown: Some(percent),
    })
}
