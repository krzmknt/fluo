//! 待ち受けが 1 回まわるたびに行うこと。OS の操作は [`Platform`] に任せ、テストでは代役に替える。

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use fluo_core::{log, Config, MenubarEvent, Permission, SettingChange, State, Status, StatusSink};

use crate::model::{
    hotkey_timeout_notification, items, notifications_for, sound_for, Action, Item, Model,
    ModelFetch, Notification, Permissions, Sound,
};

/// ログに書く出どころの名前。
const LOG: &str = "menubar";

/// 権限の状態を確かめ直す間隔。
const PERMISSION_INTERVAL: Duration = Duration::from_secs(2);

/// 最初の起動の案内を済ませた印のファイルの名前。データのディレクトリに置く。
pub const GUIDE_MARKER_NAME: &str = "permission-guide-shown";

/// ほかのスレッドから待ち受けへ送る伝言。
#[derive(Debug)]
pub(crate) enum Message {
    Status(Status),
    Config(Box<Config>),
    CloudKeys {
        asr: bool,
        llm: bool,
    },
    ModelFetch(ModelFetch),
    AsrFetch(ModelFetch),
    CloudUsage(Duration),
    Sounds(bool),
    /// ホットキーの登録を待っているか。
    HotkeyCapture(bool),
    /// ホットキーの登録が時間切れで終わった。組合せにならない入力を読んだか。
    HotkeyCaptureTimedOut(bool),
    /// 履歴(新しいものが先頭)。
    History(Vec<fluo_core::HistoryEntry>),
    /// 処理が失敗して残っている、保存した音声(新しいものが先頭)。
    Saved(Vec<fluo_core::SavedEntry>),
}

/// 制御部のスレッドから状態を送る口。
pub(crate) struct Sink(pub(crate) Sender<Message>);

impl StatusSink for Sink {
    fn show(&mut self, status: &Status) {
        let _ = self.0.send(Message::Status(status.clone()));
    }

    fn settings_changed(&mut self, config: &Config) {
        let _ = self.0.send(Message::Config(Box::new(config.clone())));
    }

    fn hotkey_capture(&mut self, capturing: bool) {
        let _ = self.0.send(Message::HotkeyCapture(capturing));
    }

    fn hotkey_capture_timed_out(&mut self, anything_read: bool) {
        let _ = self.0.send(Message::HotkeyCaptureTimedOut(anything_read));
    }

    fn history_changed(&mut self, entries: &[fluo_core::HistoryEntry]) {
        let _ = self.0.send(Message::History(entries.to_vec()));
    }

    fn saved_changed(&mut self, entries: &[fluo_core::SavedEntry]) {
        let _ = self.0.send(Message::Saved(entries.to_vec()));
    }
}

/// 制御部が伝えないことを、メニューバー表示へ伝える口。どのスレッドから呼んでもよい。
///
/// 伝えるまでの扱い: API キーは未設定(クラウド実行を選べない)、音声認識モデルと
/// 言語モデルの取得の進み具合は項目なし、当月の合計時間は 0 秒、音はオン。
#[derive(Clone)]
pub struct Feed(pub(crate) Sender<Message>);

impl Feed {
    /// 音声認識と LLM 整形のそれぞれについて、いまの設定の事業者に API キーが
    /// 設定されているかを伝える。設定されていない層は、クラウド実行を選べない表示になる。
    pub fn cloud_keys(&self, asr: bool, llm: bool) {
        let _ = self.0.send(Message::CloudKeys { asr, llm });
    }

    /// 言語モデルの取得の進み具合を伝える。
    pub fn model_fetch(&self, fetch: ModelFetch) {
        let _ = self.0.send(Message::ModelFetch(fetch));
    }

    /// 音声認識モデルの取得の進み具合を伝える。
    pub fn asr_model_fetch(&self, fetch: ModelFetch) {
        let _ = self.0.send(Message::AsrFetch(fetch));
    }

    /// 当月にクラウド実行へ送った発話の合計時間を伝える。
    pub fn cloud_usage(&self, total: Duration) {
        let _ = self.0.send(Message::CloudUsage(total));
    }

    /// 録音の開始と終了を音で知らせるかを伝える。
    pub fn sounds(&self, enabled: bool) {
        let _ = self.0.send(Message::Sounds(enabled));
    }
}

/// 開くもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Target {
    /// 文字のファイル。既定のエディタで開く。
    TextFile(PathBuf),
    /// システム設定のマイク権限の画面。
    MicrophoneSettings,
    /// システム設定のアクセシビリティ権限の画面。
    AccessibilitySettings,
}

/// OS の操作。
pub(crate) trait Platform {
    /// 権限の状態を確かめる。
    fn permissions(&mut self) -> Permissions;
    /// メニューバーの絵を替える。
    fn show_icon(&mut self, state: State);
    /// 項目の並びを替える。
    fn show_items(&mut self, items: &[Item]);
    /// 音を鳴らす。
    fn play(&mut self, sound: Sound);
    /// 通知を出す。
    fn notify(&mut self, notification: &Notification);
    /// 開く。
    fn open(&mut self, target: &Target);
    /// マイク権限の確認の窓を OS に出させる(未確認のときだけ意味がある)。
    fn request_microphone(&mut self);
    /// アクセシビリティ権限の確認の窓を OS に出させる。窓からシステム設定の画面へ進める。
    fn request_accessibility(&mut self);
    /// 並びを作り直さずに、不透明度のスライダーの値(パーセント)と添えた値を合わせる。
    fn set_slider(&mut self, percent: u8);
    /// 不透明度のスライダーの今の値。スライダーがなければ `None`。
    fn read_slider(&mut self) -> Option<SliderRead>;
}

/// 不透明度のスライダーを読んだ結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SliderRead {
    /// 値(パーセント)。
    pub percent: u8,
    /// マウスのボタンを押したままか(動かしている途中か)。
    pub pressed: bool,
}

/// 置き場所のうち、メニューバー表示が使うもの。
#[derive(Debug, Clone)]
pub(crate) struct Files {
    pub config: PathBuf,
    pub dictionary: PathBuf,
    /// 最初の起動の案内を済ませた印。
    pub guide_marker: PathBuf,
}

pub(crate) struct Core<P: Platform> {
    pub(crate) platform: P,
    model: Model,
    receiver: Receiver<Message>,
    files: Files,
    shown_icon: Option<State>,
    shown_items: Option<Vec<Item>>,
    permissions_checked: Option<Instant>,
    guided: bool,
    quit: bool,
    /// スライダーで動かしている途中の値。離したら設定に書き戻す。
    sliding: Option<u8>,
    /// スライダーが持っているはずの値。
    slider_known: Option<u8>,
}

impl<P: Platform> Core<P> {
    pub(crate) fn new(platform: P, receiver: Receiver<Message>, files: Files) -> Self {
        Core {
            platform,
            model: Model::default(),
            receiver,
            files,
            shown_icon: None,
            shown_items: None,
            permissions_checked: None,
            guided: false,
            quit: false,
            sliding: None,
            slider_known: None,
        }
    }

    /// 終了の項目が選ばれたか。
    pub(crate) fn quit_requested(&self) -> bool {
        self.quit
    }

    /// 待ち受けが 1 回まわるたびに呼ぶ。`clicked` は、前回から選ばれた項目。
    pub(crate) fn tick(
        &mut self,
        now: Instant,
        clicked: &[Action],
        on_event: &mut dyn FnMut(MenubarEvent),
    ) {
        self.receive();
        self.check_permissions(now);
        self.guide_once();
        for action in clicked {
            self.act(*action, on_event);
        }
        self.slide(on_event);
        self.render();
        on_event(MenubarEvent::Tick);
    }

    /// 不透明度のスライダーを読む。値が変わったら見本を出させ、離したら設定に書き戻させる。
    fn slide(&mut self, on_event: &mut dyn FnMut(MenubarEvent)) {
        let Some(read) = self.platform.read_slider() else {
            return;
        };
        let current = self.model.config.preview.opacity;
        // 利用者が動かしたかは、スライダーが前に持っていた値と比べて決める(設定ファイルで
        // 替えた値をまだスライダーへ合わせていないときに、古い値を書き戻さないように)。
        let known = self.slider_known.unwrap_or(read.percent);
        self.slider_known = Some(read.percent);
        if read.percent != known {
            on_event(MenubarEvent::PreviewOpacitySample(read.percent));
            self.sliding = Some(read.percent);
        }
        if read.pressed {
            return;
        }
        if let Some(percent) = self.sliding.take() {
            if percent != current {
                on_event(MenubarEvent::Change(SettingChange::PreviewOpacity(percent)));
                // 読み直しが届くまで、スライダーを元の値へ戻さない。
                self.model.config.preview.opacity = percent;
            }
        }
    }

    fn receive(&mut self) {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                Message::Status(status) => {
                    let before = std::mem::replace(&mut self.model.status, status);
                    let after = &self.model.status;
                    if self.model.sounds {
                        if let Some(sound) = sound_for(before.state, after.state) {
                            self.platform.play(sound);
                        }
                    }
                    for notification in notifications_for(&before, after) {
                        self.platform.notify(&notification);
                    }
                }
                Message::Config(config) => self.model.config = *config,
                Message::CloudKeys { asr, llm } => {
                    self.model.asr_key = asr;
                    self.model.llm_key = llm;
                }
                Message::ModelFetch(fetch) => self.model.model_fetch = fetch,
                Message::AsrFetch(fetch) => self.model.asr_fetch = fetch,
                Message::CloudUsage(total) => self.model.cloud_usage = total,
                Message::Sounds(enabled) => self.model.sounds = enabled,
                Message::HotkeyCapture(capturing) => self.model.recording_hotkey = capturing,
                Message::HotkeyCaptureTimedOut(anything_read) => {
                    let notification = hotkey_timeout_notification(anything_read);
                    self.model.hotkey_setup_note = Some(notification.body.clone());
                    self.platform.notify(&notification);
                }
                Message::History(entries) => self.model.history = entries,
                Message::Saved(entries) => self.model.saved = entries,
            }
        }
    }

    fn check_permissions(&mut self, now: Instant) {
        let due = match self.permissions_checked {
            None => true,
            Some(last) => now.duration_since(last) >= PERMISSION_INTERVAL,
        };
        if due {
            self.permissions_checked = Some(now);
            self.model.permissions = self.platform.permissions();
        }
    }

    /// インストール直後の最初の起動のときに 1 度だけ、足りない権限の案内を自分から始める。
    fn guide_once(&mut self) {
        if self.guided {
            return;
        }
        self.guided = true;
        if self.files.guide_marker.exists() {
            return;
        }
        // 印を置けなければ、次の起動でも案内することになるが、案内は出す。
        if let Some(parent) = self.files.guide_marker.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(error) = fs::write(&self.files.guide_marker, b"") {
            log::warn(LOG, &format!("could not write the guide marker: {}", error));
        }
        let permissions = self.model.permissions;
        if permissions.microphone == Permission::Undetermined {
            log::info(LOG, "first launch: guiding microphone permission");
            self.platform.request_microphone();
        }
        if permissions.accessibility != Permission::Granted {
            log::info(LOG, "first launch: guiding accessibility permission");
            self.platform.request_accessibility();
        }
    }

    fn act(&mut self, action: Action, on_event: &mut dyn FnMut(MenubarEvent)) {
        // OS は選ばれた項目の印を自分で替える。設定の読み直しが届くまで、
        // いまの設定どおりの表示に戻しておく。
        self.shown_items = None;
        match action {
            Action::Change(change) => on_event(MenubarEvent::Change(change)),
            Action::GuideMicrophone => {
                if self.model.permissions.microphone == Permission::Undetermined {
                    self.platform.request_microphone();
                } else {
                    self.platform.open(&Target::MicrophoneSettings);
                }
            }
            Action::GuideAccessibility => {
                self.platform.open(&Target::AccessibilitySettings);
            }
            Action::OpenConfig => {
                let target = Target::TextFile(self.files.config.clone());
                self.platform.open(&target);
            }
            Action::OpenDictionary => {
                let target = Target::TextFile(self.files.dictionary.clone());
                self.platform.open(&target);
            }
            Action::RecordHotkey => {
                self.model.recording_hotkey = true;
                self.model.hotkey_setup_note = None;
                on_event(MenubarEvent::StartHotkeyCapture);
            }
            Action::CancelHotkeyRecording => {
                self.model.recording_hotkey = false;
                on_event(MenubarEvent::CancelHotkeyCapture);
            }
            Action::CopyHistory(at_ms) => on_event(MenubarEvent::CopyHistory(at_ms)),
            Action::ClearHistory => on_event(MenubarEvent::ClearHistory),
            Action::RetrySaved(id) => on_event(MenubarEvent::RetrySaved(id)),
            Action::Quit => self.quit = true,
        }
    }

    fn render(&mut self) {
        let state = self.model.status.state;
        if self.shown_icon != Some(state) {
            self.platform.show_icon(state);
            self.shown_icon = Some(state);
        }
        let items = items(&self.model);
        if self.shown_items.as_ref() != Some(&items) {
            let only_slider = self
                .shown_items
                .as_ref()
                .is_some_and(|shown| Item::same_except_slider(shown, &items));
            match Item::slider_percent(&items) {
                // 値だけが変わったら、開いている一覧を閉じないように値だけを合わせる。
                Some(percent) if only_slider => {
                    if self.sliding.is_none() {
                        self.platform.set_slider(percent);
                        self.slider_known = Some(percent);
                    }
                }
                percent => {
                    self.platform.show_items(&items);
                    self.slider_known = percent;
                }
            }
            self.shown_items = Some(items);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluo_core::{Component, ErrorKind, HotkeyMode, LayerError, Notice, Place, SettingChange};
    use std::sync::mpsc;

    #[derive(Default)]
    struct FakePlatform {
        permissions: Option<Permissions>,
        icons: Vec<State>,
        items: Vec<Vec<Item>>,
        sounds: Vec<Sound>,
        notifications: Vec<Notification>,
        opened: Vec<Target>,
        microphone_requests: usize,
        accessibility_requests: usize,
        slider: Option<SliderRead>,
        slider_sets: Vec<u8>,
    }

    impl Platform for FakePlatform {
        fn permissions(&mut self) -> Permissions {
            self.permissions.unwrap_or(Permissions::GRANTED)
        }
        fn show_icon(&mut self, state: State) {
            self.icons.push(state);
        }
        fn show_items(&mut self, items: &[Item]) {
            self.items.push(items.to_vec());
        }
        fn play(&mut self, sound: Sound) {
            self.sounds.push(sound);
        }
        fn notify(&mut self, notification: &Notification) {
            self.notifications.push(notification.clone());
        }
        fn open(&mut self, target: &Target) {
            self.opened.push(target.clone());
        }
        fn request_microphone(&mut self) {
            self.microphone_requests += 1;
        }
        fn request_accessibility(&mut self) {
            self.accessibility_requests += 1;
        }
        fn set_slider(&mut self, percent: u8) {
            self.slider_sets.push(percent);
            if let Some(read) = &mut self.slider {
                read.percent = percent;
            }
        }
        fn read_slider(&mut self) -> Option<SliderRead> {
            self.slider
        }
    }

    #[test]
    fn the_slider_samples_while_dragging_and_writes_on_release() {
        let mut fixture = Fixture::new();
        fixture.tick(&[]);
        let shown = fixture.core.platform.items.len();
        fixture.core.platform.slider = Some(SliderRead {
            percent: 40,
            pressed: false,
        });
        fixture.tick(&[]);
        fixture.events.clear();

        // 動かしているあいだは見本だけ。書き戻さない。
        fixture.core.platform.slider = Some(SliderRead {
            percent: 70,
            pressed: true,
        });
        fixture.tick(&[]);
        fixture.tick(&[]);
        fixture.core.platform.slider = Some(SliderRead {
            percent: 100,
            pressed: true,
        });
        fixture.tick(&[]);
        let changes = |events: &[MenubarEvent]| {
            events
                .iter()
                .filter(|event| !matches!(event, MenubarEvent::Tick))
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(
            changes(&fixture.events),
            vec![
                MenubarEvent::PreviewOpacitySample(70),
                MenubarEvent::PreviewOpacitySample(100),
            ]
        );

        // 離したら 1 度だけ書き戻し、並びは作り直さない(開いている一覧を閉じない)。
        fixture.events.clear();
        fixture.core.platform.slider = Some(SliderRead {
            percent: 100,
            pressed: false,
        });
        fixture.tick(&[]);
        fixture.tick(&[]);
        assert_eq!(
            changes(&fixture.events),
            vec![MenubarEvent::Change(SettingChange::PreviewOpacity(100))]
        );
        assert_eq!(fixture.core.platform.items.len(), shown);

        // 設定ファイルで替えた値は、並びを作り直さずにスライダーへ合わせる。
        let mut config = Config::default();
        config.preview.opacity = 25;
        fixture.sink.settings_changed(&config);
        fixture.events.clear();
        fixture.tick(&[]);
        fixture.tick(&[]);
        // スライダーに残っていた古い値を、動かしたものとして書き戻さない。
        assert!(changes(&fixture.events).is_empty());
        assert_eq!(fixture.core.platform.slider_sets.last(), Some(&25));
        assert_eq!(fixture.core.platform.items.len(), shown);
    }

    struct Fixture {
        core: Core<FakePlatform>,
        sink: Sink,
        feed: Feed,
        events: Vec<MenubarEvent>,
        now: Instant,
        _dir: tempfile::TempDir,
    }

    impl Fixture {
        /// 案内を済ませた印がある状態で始める。
        fn new() -> Fixture {
            let fixture = Fixture::first_launch(Permissions::GRANTED);
            fs::write(&fixture.core.files.guide_marker, b"").unwrap();
            fixture
        }

        fn first_launch(permissions: Permissions) -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            let (sender, receiver) = mpsc::channel();
            let files = Files {
                config: dir.path().join("config.toml"),
                dictionary: dir.path().join("dictionary.toml"),
                guide_marker: dir.path().join("data").join(GUIDE_MARKER_NAME),
            };
            fs::create_dir_all(dir.path().join("data")).unwrap();
            let platform = FakePlatform {
                permissions: Some(permissions),
                ..FakePlatform::default()
            };
            Fixture {
                core: Core::new(platform, receiver, files),
                sink: Sink(sender.clone()),
                feed: Feed(sender),
                events: Vec::new(),
                now: Instant::now(),
                _dir: dir,
            }
        }

        fn tick(&mut self, clicked: &[Action]) {
            self.now += Duration::from_millis(25);
            let events = &mut self.events;
            self.core
                .tick(self.now, clicked, &mut |event| events.push(event));
        }

        fn show(&mut self, state: State) {
            self.sink.show(&status(state));
            self.tick(&[]);
        }

        fn last_items(&self) -> &[Item] {
            self.core.platform.items.last().unwrap()
        }
    }

    fn status(state: State) -> Status {
        Status {
            state,
            last_error: None,
            config_error: None,
            notice: None,
            dictionary_words: 0,
        }
    }

    fn check_of(items: &[Item], wanted: Action) -> (bool, bool) {
        items
            .iter()
            .find_map(|item| match item {
                Item::Check {
                    action,
                    checked,
                    enabled,
                    ..
                } if *action == wanted => Some((*checked, *enabled)),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn every_tick_is_reported_and_nothing_is_redrawn_without_a_change() {
        let mut fixture = Fixture::new();
        fixture.tick(&[]);
        fixture.tick(&[]);
        fixture.tick(&[]);
        assert_eq!(fixture.events, vec![MenubarEvent::Tick; 3]);
        assert_eq!(fixture.core.platform.icons, vec![State::Idle]);
        assert_eq!(fixture.core.platform.items.len(), 1);
    }

    #[test]
    fn the_icon_follows_the_four_states() {
        let mut fixture = Fixture::new();
        fixture.tick(&[]);
        for state in [
            State::Recording,
            State::Processing,
            State::Error,
            State::Idle,
        ] {
            fixture.show(state);
        }
        assert_eq!(
            fixture.core.platform.icons,
            vec![
                State::Idle,
                State::Recording,
                State::Processing,
                State::Error,
                State::Idle
            ]
        );
        assert_eq!(
            fixture.last_items()[0],
            Item::Label("Fluo: Idle".to_string())
        );
    }

    #[test]
    fn sounds_mark_recording_and_can_be_turned_off() {
        let mut fixture = Fixture::new();
        fixture.show(State::Recording);
        fixture.show(State::Processing);
        fixture.show(State::Idle);
        assert_eq!(fixture.core.platform.sounds, vec![Sound::Start, Sound::End]);

        fixture.feed.sounds(false);
        fixture.show(State::Recording);
        fixture.show(State::Processing);
        assert_eq!(fixture.core.platform.sounds.len(), 2);
    }

    #[test]
    fn a_reloaded_config_changes_the_items() {
        let mut fixture = Fixture::new();
        fixture.tick(&[]);
        let toggle = Action::Change(SettingChange::HotkeyMode(HotkeyMode::Toggle));
        assert_eq!(check_of(fixture.last_items(), toggle), (false, true));

        let mut config = Config::default();
        config.hotkey.mode = HotkeyMode::Toggle;
        fixture.sink.settings_changed(&config);
        fixture.tick(&[]);
        assert_eq!(check_of(fixture.last_items(), toggle), (true, true));
    }

    #[test]
    fn choosing_a_setting_reports_the_change_and_redraws() {
        let mut fixture = Fixture::new();
        fixture.tick(&[]);
        let change = SettingChange::HotkeyMode(HotkeyMode::Toggle);
        fixture.tick(&[Action::Change(change)]);
        assert_eq!(
            fixture.events,
            vec![
                MenubarEvent::Tick,
                MenubarEvent::Change(change),
                MenubarEvent::Tick
            ]
        );
        // 設定の読み直しが届くまでは、いまの設定どおりに描き直す。
        assert_eq!(fixture.core.platform.items.len(), 2);
        assert_eq!(
            fixture.core.platform.items[0],
            fixture.core.platform.items[1]
        );
        assert!(!fixture.core.quit_requested());
    }

    #[test]
    fn cloud_becomes_choosable_once_the_key_is_reported() {
        let mut fixture = Fixture::new();
        fixture.tick(&[]);
        let asr_cloud = Action::Change(SettingChange::AsrPlace(Place::Cloud));
        let llm_cloud = Action::Change(SettingChange::LlmPlace(Place::Cloud));
        assert_eq!(check_of(fixture.last_items(), asr_cloud), (false, false));
        fixture.feed.cloud_keys(true, false);
        fixture.tick(&[]);
        assert_eq!(check_of(fixture.last_items(), asr_cloud), (false, true));
        assert_eq!(check_of(fixture.last_items(), llm_cloud), (false, false));
    }

    #[test]
    fn progress_and_usage_reach_the_items() {
        let mut fixture = Fixture::new();
        fixture.feed.model_fetch(ModelFetch::Ready);
        fixture.feed.cloud_usage(Duration::from_secs(90));
        fixture.tick(&[]);
        let items = fixture.last_items();
        assert!(items.contains(&Item::Label("Language model: downloaded".to_string())));
        assert!(items.contains(&Item::Label(
            "Audio sent to the cloud this month: 1 min 30 s".to_string()
        )));
    }

    #[test]
    fn files_open_and_quit_ends_the_loop() {
        let mut fixture = Fixture::new();
        fixture.tick(&[Action::OpenConfig, Action::OpenDictionary]);
        assert_eq!(
            fixture.core.platform.opened,
            vec![
                Target::TextFile(fixture.core.files.config.clone()),
                Target::TextFile(fixture.core.files.dictionary.clone()),
            ]
        );
        assert!(!fixture.core.quit_requested());
        fixture.tick(&[Action::Quit]);
        assert!(fixture.core.quit_requested());
    }

    #[test]
    fn hotkey_setup_starts_and_ends_through_the_items() {
        let mut fixture = Fixture::new();
        fixture.tick(&[Action::RecordHotkey]);
        assert!(fixture.events.contains(&MenubarEvent::StartHotkeyCapture));
        assert!(fixture.last_items().iter().any(|item| matches!(
            item,
            Item::Button {
                action: Action::CancelHotkeyRecording,
                ..
            }
        )));
        // 常駐アプリが登録を終えたと伝えると、元の項目に戻る。
        fixture.sink.hotkey_capture(false);
        fixture.tick(&[]);
        assert!(fixture.last_items().iter().any(|item| matches!(
            item,
            Item::Button {
                action: Action::RecordHotkey,
                ..
            }
        )));
        fixture.tick(&[Action::RecordHotkey, Action::CancelHotkeyRecording]);
        assert!(fixture.events.contains(&MenubarEvent::CancelHotkeyCapture));
        assert!(!fixture.core.model.recording_hotkey);
    }

    #[test]
    fn a_timed_out_hotkey_setup_is_notified_and_shown_until_the_next_setup() {
        let mut fixture = Fixture::new();
        fixture.tick(&[Action::RecordHotkey]);
        fixture.sink.hotkey_capture_timed_out(false);
        fixture.sink.hotkey_capture(false);
        fixture.tick(&[]);
        let notified = &fixture.core.platform.notifications;
        assert_eq!(notified.len(), 1);
        assert_eq!(notified[0].title, "Fluo: Hotkey not changed");
        let note = notified[0].body.clone();
        assert!(fixture.last_items().contains(&Item::Label(note.clone())));
        fixture.tick(&[Action::RecordHotkey]);
        assert!(!fixture.last_items().contains(&Item::Label(note)));
    }

    #[test]
    fn copied_is_not_an_os_notification() {
        // コピーの知らせは途中経過の表示の場所に出す。OS の通知は出さない。
        let mut fixture = Fixture::new();
        fixture.show(State::Processing);
        let mut copied = status(State::Idle);
        copied.notice = Some(Notice::Copied);
        fixture.sink.show(&copied);
        fixture.tick(&[]);
        assert!(fixture.core.platform.notifications.is_empty());
    }

    #[test]
    fn hotkey_conflict_and_clipboard_notice_are_notified() {
        let mut fixture = Fixture::new();
        fixture.tick(&[]);
        let mut error_status = status(State::Error);
        error_status.last_error = Some(LayerError::new(
            Component::Hotkey,
            ErrorKind::Conflict,
            "ホットキーを登録できない",
        ));
        fixture.sink.show(&error_status);
        fixture.tick(&[]);
        let mut notice_status = status(State::Idle);
        notice_status.notice = Some(Notice::LeftOnClipboard);
        fixture.sink.show(&notice_status);
        fixture.tick(&[]);
        let titles: Vec<&str> = fixture
            .core
            .platform
            .notifications
            .iter()
            .map(|notification| notification.title.as_str())
            .collect();
        assert_eq!(
            titles,
            vec![
                "Fluo: Could not register the hotkey",
                "Fluo: Could not paste"
            ]
        );
    }

    #[test]
    fn permissions_are_checked_again_and_only_missing_ones_are_offered() {
        let mut fixture = Fixture::new();
        fixture.core.platform.permissions = Some(Permissions {
            microphone: Permission::Granted,
            accessibility: Permission::Denied,
        });
        fixture.tick(&[]);
        let offered = |items: &[Item], wanted: Action| {
            items
                .iter()
                .any(|item| matches!(item, Item::Button { action, .. } if *action == wanted))
        };
        assert!(offered(fixture.last_items(), Action::GuideAccessibility));
        assert!(!offered(fixture.last_items(), Action::GuideMicrophone));

        // 利用者が許可すると、確かめ直しの後に項目が消える。
        fixture.core.platform.permissions = Some(Permissions::GRANTED);
        fixture.tick(&[]);
        assert!(offered(fixture.last_items(), Action::GuideAccessibility));
        fixture.now += PERMISSION_INTERVAL;
        fixture.tick(&[]);
        assert!(!offered(fixture.last_items(), Action::GuideAccessibility));
    }

    #[test]
    fn guide_items_open_the_matching_settings() {
        let mut fixture = Fixture::new();
        fixture.core.platform.permissions = Some(Permissions {
            microphone: Permission::Denied,
            accessibility: Permission::Denied,
        });
        fixture.tick(&[Action::GuideMicrophone, Action::GuideAccessibility]);
        assert_eq!(
            fixture.core.platform.opened,
            vec![Target::MicrophoneSettings, Target::AccessibilitySettings]
        );
        assert_eq!(fixture.core.platform.microphone_requests, 0);

        // 未確認のマイク権限は、OS の確認の窓で許可を求める。
        let mut fixture = Fixture::new();
        fixture.core.platform.permissions = Some(Permissions {
            microphone: Permission::Undetermined,
            accessibility: Permission::Granted,
        });
        fixture.tick(&[Action::GuideMicrophone]);
        assert_eq!(fixture.core.platform.microphone_requests, 1);
        assert!(fixture.core.platform.opened.is_empty());
    }

    #[test]
    fn the_first_launch_guides_missing_permissions_only_once() {
        let missing = Permissions {
            microphone: Permission::Undetermined,
            accessibility: Permission::Denied,
        };
        let mut fixture = Fixture::first_launch(missing);
        fixture.tick(&[]);
        fixture.tick(&[]);
        assert_eq!(fixture.core.platform.microphone_requests, 1);
        assert_eq!(fixture.core.platform.accessibility_requests, 1);
        assert!(fixture.core.files.guide_marker.exists());

        // 次の起動では、権限が足りないままでも自分からは案内しない。
        let (_sender, receiver) = mpsc::channel();
        let platform = FakePlatform {
            permissions: Some(missing),
            ..FakePlatform::default()
        };
        let mut second = Core::new(platform, receiver, fixture.core.files.clone());
        second.tick(Instant::now(), &[], &mut |_| {});
        assert_eq!(second.platform.microphone_requests, 0);
        assert_eq!(second.platform.accessibility_requests, 0);
    }

    #[test]
    fn the_first_launch_does_not_guide_granted_permissions() {
        let mut fixture = Fixture::first_launch(Permissions {
            microphone: Permission::Granted,
            accessibility: Permission::Denied,
        });
        fixture.tick(&[]);
        assert_eq!(fixture.core.platform.microphone_requests, 0);
        assert_eq!(fixture.core.platform.accessibility_requests, 1);
        assert!(fixture.core.files.guide_marker.exists());
    }
}
