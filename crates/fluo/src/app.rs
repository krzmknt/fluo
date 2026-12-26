//! 常駐アプリの組み立て。層を制御部につなぎ、メインスレッドの待ち受けを回す。

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use fluo_config::Store;
use fluo_control::{Layers, Options};
use fluo_core::{
    log, Config, HotkeyCapture, HotkeyConfig, HotkeyLayer, LlmFormatter, MenubarEvent,
    MenubarLayer, NoPreview, Paster, Paths, PreviewSink, Recorder, RuleFormatter, SettingChange,
    Transcriber, TriggerSink,
};
use fluo_menubar::ModelFetch;

/// ログに書く出どころの名前。
const LOG: &str = "app";

/// ホットキーの層を作る関数。制御部の窓口を受け取る。
pub type MakeHotkey = Box<dyn FnOnce(Arc<dyn TriggerSink>) -> Box<dyn HotkeyLayer>>;

/// 常駐アプリを組み立てる部品。
pub struct Parts {
    pub recorder: Box<dyn Recorder>,
    pub asr_local: Box<dyn Transcriber>,
    pub asr_cloud: Box<dyn Transcriber>,
    pub rules: Box<dyn RuleFormatter>,
    pub llm_local: Box<dyn LlmFormatter>,
    pub llm_cloud: Box<dyn LlmFormatter>,
    pub paster: Box<dyn Paster>,
    pub menubar: Box<dyn MenubarLayer>,
    pub make_hotkey: MakeHotkey,
    /// 制御部が伝えないことをメニューバー表示へ伝える部品。なければ伝えない。
    pub feeder: Option<Feeder>,
    /// 途中経過の表示(メインスレッドの側と、制御部からの送り口)。なければ出さない。
    pub preview: Option<(fluo_preview::PreviewWindow, Box<dyn PreviewSink>)>,
}

/// 制御部が伝えないこと(モデルのファイルの取得の進み具合、API キーの有無、当月の合計、
/// 音のオン・オフ)を、メニューバー表示へ伝える部品。
pub struct Feeder {
    pub feed: fluo_menubar::Feed,
    pub asr: fluo_asr::Monitor,
    pub llm: fluo_llm::Monitor,
}

/// 伝える間隔。
const FEED_INTERVAL: Duration = Duration::from_millis(500);
/// API キーの有無と当月の合計を確かめ直すのは、この回数に 1 回(5 秒ごと)。
const FEED_SLOW_EVERY: u32 = 10;
/// メモリの使用量をログに書くのは、この回数に 1 回(10 分ごと)。最初は起動の 1 分後。
const MEMORY_LOG_EVERY: u32 = 1200;
const MEMORY_LOG_FIRST: u32 = 120;

fn asr_fetch(preparation: fluo_asr::Preparation) -> ModelFetch {
    use fluo_asr::Preparation;
    match preparation {
        Preparation::Idle => ModelFetch::Unknown,
        Preparation::Fetching { done, total } => ModelFetch::Fetching { done, total },
        Preparation::Loading | Preparation::Ready => ModelFetch::Ready,
        Preparation::Failed(error) => ModelFetch::Failed(error.message),
    }
}

fn llm_fetch(fetch: fluo_llm::Fetch) -> ModelFetch {
    use fluo_llm::Fetch;
    match fetch {
        Fetch::NotFetched => ModelFetch::Unknown,
        Fetch::Fetching { done, total } => ModelFetch::Fetching { done, total },
        Fetch::Ready => ModelFetch::Ready,
        Fetch::Failed(reason) => ModelFetch::Failed(reason),
    }
}

/// 伝えるスレッドを作る。値が変わったときだけ伝える。`stop` が立つと終わる。
fn spawn_feeder(
    feeder: Feeder,
    paths: Paths,
    config: Arc<Mutex<Config>>,
    stop: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("fluo-feed".to_string())
        .spawn(move || {
            let mut sounds = None;
            let mut asr = None;
            let mut llm = None;
            let mut keys = None;
            let mut usage = None;
            let mut round = 0u32;
            while !stop.load(Ordering::Relaxed) {
                let config = config.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let now = Some(config.sound.enabled);
                if sounds != now {
                    feeder.feed.sounds(config.sound.enabled);
                    sounds = now;
                }
                let now = Some(asr_fetch(feeder.asr.preparation()));
                if asr != now {
                    asr = now.clone();
                    feeder
                        .feed
                        .asr_model_fetch(now.unwrap_or(ModelFetch::Unknown));
                }
                let now = Some(llm_fetch(feeder.llm.fetch()));
                if llm != now {
                    llm = now.clone();
                    feeder.feed.model_fetch(now.unwrap_or(ModelFetch::Unknown));
                }
                if round % FEED_SLOW_EVERY == 0 {
                    let now = Some((
                        fluo_cloud::key_is_set(&config.asr.cloud_provider),
                        fluo_cloud::key_is_set(&config.llm.cloud_provider),
                    ));
                    if keys != now {
                        keys = now;
                        if let Some((asr_key, llm_key)) = now {
                            feeder.feed.cloud_keys(asr_key, llm_key);
                        }
                    }
                    let now = Some(fluo_cloud::monthly_usage(&paths));
                    if usage != now {
                        usage = now;
                        if let Some(total) = now {
                            feeder.feed.cloud_usage(total);
                        }
                    }
                }
                if round % MEMORY_LOG_EVERY == MEMORY_LOG_FIRST {
                    if let Some(memory) = fluo_core::memory::process_memory() {
                        log::info(
                            LOG,
                            &format!(
                                "memory resident_mb={} footprint_mb={} llm_loaded={}",
                                memory.resident / 1_000_000,
                                memory.footprint / 1_000_000,
                                feeder.llm.is_loaded()
                            ),
                        );
                    }
                }
                round = round.wrapping_add(1);
                thread::sleep(FEED_INTERVAL);
            }
        })
}

/// 常駐アプリが 1 つだけ動いていることの印。持っているあいだ、ほかの常駐アプリは起動できない。
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

/// 印を取れなかった理由。
#[derive(Debug)]
pub enum LockError {
    /// 常駐アプリがすでに動いている。
    AlreadyRunning,
    /// 印のファイルを作れない、開けない。
    Io(io::Error),
}

/// 印のファイルの名前。データのディレクトリに置く。
pub const LOCK_FILE_NAME: &str = "fluo.lock";

/// 常駐アプリが 1 つだけ動いていることの印を取る。印は、OS のファイルの鍵で、プロセスが
/// 終われば(異常終了でも)外れる。
pub fn lock_single_instance(paths: &Paths) -> Result<InstanceLock, LockError> {
    fs::create_dir_all(&paths.data_dir).map_err(LockError::Io)?;
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.data_dir.join(LOCK_FILE_NAME))
        .map_err(LockError::Io)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(LockError::AlreadyRunning),
        Err(TryLockError::Error(error)) => return Err(LockError::Io(error)),
    }
    // 調べるときの手がかりに、プロセスの番号を書いておく。
    let _ = file.set_len(0);
    let _ = writeln!(file, "{}", std::process::id());
    Ok(InstanceLock { _file: file })
}

/// 常駐アプリを動かす。メニューバー表示の待ち受けが終わるまで戻らない。
/// 呼んだスレッド(メインスレッド)が、ホットキーとメニューバー表示の待ち受けになる。
pub fn run(
    paths: &Paths,
    parts: Parts,
    options: Options,
    watch_interval: Duration,
) -> Result<(), String> {
    if let Err(error) = fluo_config::ensure_files(paths) {
        // 置けなくても既定値で動く。
        log::warn(LOG, &format!("could not write default files: {}", error));
    }
    let store = Store::load(paths);
    let settings = store.settings().clone();
    let errors = store.errors();
    let shared_config = Arc::new(Mutex::new(settings.config.clone()));
    let feed_stop = Arc::new(AtomicBool::new(false));
    let feed_thread = match parts.feeder {
        Some(feeder) => spawn_feeder(
            feeder,
            paths.clone(),
            Arc::clone(&shared_config),
            Arc::clone(&feed_stop),
        )
        .map_err(|error| log::warn(LOG, &format!("could not start the feed thread: {}", error)))
        .ok(),
        None => None,
    };

    let mut menubar = parts.menubar;
    let (mut preview_window, preview_sink): (
        Option<fluo_preview::PreviewWindow>,
        Box<dyn PreviewSink>,
    ) = match parts.preview {
        Some((window, sink)) => (Some(window), sink),
        None => (None, Box::new(NoPreview)),
    };
    let mut preview_opacity = settings.config.preview.opacity;
    if let Some(window) = &mut preview_window {
        window.set_opacity(preview_opacity);
    }
    let layers = Layers {
        recorder: parts.recorder,
        asr_local: parts.asr_local,
        asr_cloud: parts.asr_cloud,
        rules: parts.rules,
        llm_local: parts.llm_local,
        llm_cloud: parts.llm_cloud,
        paster: parts.paster,
        status: menubar.status_sink(),
        preview: preview_sink,
    };
    let mut registered = settings.config.hotkey.clone();
    let (handle, control_thread) = fluo_control::spawn(layers, settings, errors, options)
        .map_err(|error| format!("Could not start the controller thread: {}", error))?;
    handle.open_history(paths.history_file());
    // 録音した音声の置き場所。前回の常駐アプリが録音か処理の途中で落ちていれば、
    // そのときの音声がメニューバー表示の一覧に出る。
    handle.open_saved(paths.data_dir.join(fluo_core::saved::SAVED_DIR_NAME));

    let sink: Arc<dyn TriggerSink> = Arc::new(handle.clone());
    let mut hotkey = (parts.make_hotkey)(sink);
    if let Err(error) = hotkey.register(&registered.combo, registered.mode) {
        handle.report(error);
    }

    // 設定の変更は検知のスレッドに届く。制御部へはそこから伝え、ホットキーの登録の
    // し直しは、メインスレッドの待ち受けへ送ってから行う。
    // 途中経過の表示の不透明度も、メインスレッドの待ち受けへ送ってから替える。
    let (hotkey_sender, hotkey_receiver) = mpsc::channel::<HotkeyConfig>();
    let (opacity_sender, opacity_receiver) = mpsc::channel::<u8>();
    let watcher_handle = handle.clone();
    let watcher = fluo_config::watch(store, watch_interval, move |update| {
        let _ = hotkey_sender.send(update.settings.config.hotkey.clone());
        let _ = opacity_sender.send(update.settings.config.preview.opacity);
        *shared_config.lock().unwrap_or_else(|e| e.into_inner()) = update.settings.config.clone();
        watcher_handle.update_settings(update.settings, update.errors);
    });

    // ホットキーの登録を待っているあいだ、メニューバー表示へ終わりを伝える口。
    let mut capture_sink = menubar.status_sink();
    let mut capturing = false;
    menubar.run(&mut |event: MenubarEvent| match event {
        MenubarEvent::Tick => {
            // 登録を待っているあいだは、設定の読み直しによる登録のし直しを後へ回す。
            let mut latest = None;
            if !capturing {
                for config in hotkey_receiver.try_iter() {
                    latest = Some(config);
                }
            }
            if let Some(config) = latest {
                if config != registered {
                    // 登録の成否は、ホットキーの層がログに書く。
                    if let Err(error) = hotkey.register(&config.combo, config.mode) {
                        handle.report(error);
                    }
                    registered = config;
                }
            }
            hotkey.pump();
            if let Some(window) = &mut preview_window {
                if let Some(opacity) = opacity_receiver.try_iter().last() {
                    if opacity != preview_opacity {
                        window.set_opacity(opacity);
                        preview_opacity = opacity;
                    }
                }
                window.pump();
            }
            if let Some(outcome) = hotkey.take_capture() {
                capturing = false;
                if let HotkeyCapture::TimedOut { anything_read } = outcome {
                    capture_sink.hotkey_capture_timed_out(anything_read);
                }
                if let HotkeyCapture::Recorded(combo) = outcome {
                    // 書き戻した設定ファイルは変更の検知が読み直すが、同じ組合せなので
                    // 登録はし直さない。ここで新しい組合せを登録する。
                    match fluo_config::apply_change(paths, SettingChange::HotkeyKeys(combo)) {
                        Ok(()) => registered.combo = combo,
                        Err(error) => handle.report(error),
                    }
                }
                if let Err(error) = hotkey.register(&registered.combo, registered.mode) {
                    handle.report(error);
                }
                capture_sink.hotkey_capture(false);
            }
        }
        MenubarEvent::Change(change) => {
            // 書き戻した設定ファイルは、変更の検知が読み直す。
            if let Err(error) = fluo_config::apply_change(paths, change) {
                handle.report(error);
            }
        }
        MenubarEvent::PreviewOpacitySample(percent) => {
            // スライダーを動かしているあいだは、見本を出して背景の不透明度をすぐ替える。
            // 設定ファイルへは、離したときに届く Change で書き戻す。
            if let Some(window) = &mut preview_window {
                window.sample_opacity(percent);
                preview_opacity = percent;
            }
        }
        MenubarEvent::StartHotkeyCapture => {
            if !capturing {
                capturing = true;
                hotkey.start_capture();
            }
        }
        MenubarEvent::CancelHotkeyCapture => {
            if capturing {
                capturing = false;
                hotkey.cancel_capture();
                if let Err(error) = hotkey.register(&registered.combo, registered.mode) {
                    handle.report(error);
                }
            }
            capture_sink.hotkey_capture(false);
        }
        MenubarEvent::CopyHistory(at_ms) => handle.copy_history(at_ms),
        MenubarEvent::ClearHistory => handle.clear_history(),
        MenubarEvent::RetrySaved(id) => handle.retry_saved(id),
    });

    hotkey.unregister();
    watcher.stop();
    feed_stop.store(true, Ordering::Relaxed);
    if let Some(thread) = feed_thread {
        let _ = thread.join();
    }
    handle.shutdown();
    let _ = control_thread.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;
    use std::thread;
    use std::time::Instant;

    use fluo_core::{
        Component, Config, ErrorKind, HotkeyCombo, HotkeyMode, LayerError, Place, SettingChange,
        State, Status, StatusSink,
    };

    /// 代役の層が見たもの。
    #[derive(Default)]
    struct Seen {
        registrations: Mutex<Vec<(String, HotkeyMode)>>,
        unregistered: Mutex<usize>,
        pumps: Mutex<usize>,
        statuses: Mutex<Vec<Status>>,
        /// メニューバー表示へ伝えた、ホットキーの登録を待っているか。
        captures: Mutex<Vec<bool>>,
    }

    struct FakeHotkey {
        seen: Arc<Seen>,
        conflict: bool,
        /// 登録を待っている。次の `take_capture` で mouse4 を返す。
        capturing: bool,
    }

    impl HotkeyLayer for FakeHotkey {
        fn register(&mut self, combo: &HotkeyCombo, mode: HotkeyMode) -> Result<(), LayerError> {
            self.seen
                .registrations
                .lock()
                .unwrap()
                .push((combo.to_string(), mode));
            if self.conflict {
                Err(LayerError::new(
                    Component::Hotkey,
                    ErrorKind::Conflict,
                    "代役の失敗",
                ))
            } else {
                Ok(())
            }
        }

        fn unregister(&mut self) {
            *self.seen.unregistered.lock().unwrap() += 1;
        }

        fn pump(&mut self) {
            *self.seen.pumps.lock().unwrap() += 1;
        }

        fn start_capture(&mut self) {
            self.unregister();
            self.capturing = true;
        }

        fn take_capture(&mut self) -> Option<HotkeyCapture> {
            std::mem::take(&mut self.capturing)
                .then(|| HotkeyCapture::Recorded(HotkeyCombo::parse("mouse4").unwrap()))
        }
    }

    struct FakeSink(Arc<Seen>);

    impl StatusSink for FakeSink {
        fn show(&mut self, status: &Status) {
            self.0.statuses.lock().unwrap().push(status.clone());
        }

        fn settings_changed(&mut self, _config: &Config) {}

        fn hotkey_capture(&mut self, capturing: bool) {
            self.0.captures.lock().unwrap().push(capturing);
        }
    }

    /// 待ち受けの筋書き。終わると待ち受けが終わる。
    type Script = fn(&Paths, &Seen, &mut dyn FnMut(MenubarEvent));

    struct FakeMenubar {
        paths: Paths,
        seen: Arc<Seen>,
        script: Script,
    }

    impl MenubarLayer for FakeMenubar {
        fn status_sink(&self) -> Box<dyn StatusSink> {
            Box::new(FakeSink(Arc::clone(&self.seen)))
        }

        fn run(&mut self, on_event: &mut dyn FnMut(MenubarEvent)) {
            (self.script)(&self.paths, &self.seen, on_event);
        }
    }

    /// `done` が `true` を返すまで、待ち受けを回す。
    fn tick_until(on_event: &mut dyn FnMut(MenubarEvent), done: &dyn Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() && Instant::now() < deadline {
            on_event(MenubarEvent::Tick);
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn run_with(script: Script, conflict: bool) -> (tempfile::TempDir, Paths, Arc<Seen>) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let seen = Arc::new(Seen::default());
        let hotkey_seen = Arc::clone(&seen);
        let parts = Parts {
            recorder: fluo_record::create(),
            asr_local: fluo_asr::create(&paths),
            asr_cloud: fluo_cloud::create_transcriber(&paths),
            rules: fluo_rules::create(),
            llm_local: fluo_llm::create(&paths),
            llm_cloud: fluo_cloud::create_formatter(&paths),
            paster: fluo_paste::create(),
            menubar: Box::new(FakeMenubar {
                paths: paths.clone(),
                seen: Arc::clone(&seen),
                script,
            }),
            make_hotkey: Box::new(move |_sink: Arc<dyn TriggerSink>| -> Box<dyn HotkeyLayer> {
                Box::new(FakeHotkey {
                    seen: hotkey_seen,
                    conflict,
                    capturing: false,
                })
            }),
            feeder: None,
            preview: None,
        };
        run(&paths, parts, Options::default(), Duration::from_millis(10)).unwrap();
        (dir, paths, seen)
    }

    fn reload_and_change(paths: &Paths, seen: &Seen, on_event: &mut dyn FnMut(MenubarEvent)) {
        on_event(MenubarEvent::Tick);
        // 設定ファイルをトグル式に書き換える(書きかけを検知させないよう、置き換える)。
        let temporary = paths.config_dir.join("config.toml.new");
        fs::write(&temporary, "[hotkey]\nmode = \"toggle\"\n").unwrap();
        fs::rename(&temporary, paths.config_file()).unwrap();
        tick_until(on_event, &|| seen.registrations.lock().unwrap().len() >= 2);
        // メニューバー表示の項目で LLM 整形の実行場所をクラウド実行にする。
        on_event(MenubarEvent::Change(SettingChange::LlmPlace(Place::Cloud)));
    }

    #[test]
    fn registers_the_hotkey_again_on_reload_and_writes_back_menu_changes() {
        let (_dir, paths, seen) = run_with(reload_and_change, false);

        assert_eq!(
            *seen.registrations.lock().unwrap(),
            vec![
                ("ctrl+alt".to_string(), HotkeyMode::Hold),
                ("ctrl+alt".to_string(), HotkeyMode::Toggle),
            ]
        );
        assert_eq!(*seen.unregistered.lock().unwrap(), 1);
        assert!(*seen.pumps.lock().unwrap() >= 1);
        let text = fs::read_to_string(paths.config_file()).unwrap();
        let config = fluo_config::parse_config(&text).unwrap();
        assert_eq!(config.hotkey.mode, HotkeyMode::Toggle);
        assert_eq!(config.llm.place, Place::Cloud);
        let statuses = seen.statuses.lock().unwrap();
        assert_eq!(
            statuses.first().map(|status| status.state),
            Some(State::Idle)
        );
    }

    fn record_a_hotkey(paths: &Paths, seen: &Seen, on_event: &mut dyn FnMut(MenubarEvent)) {
        on_event(MenubarEvent::Tick);
        on_event(MenubarEvent::StartHotkeyCapture);
        on_event(MenubarEvent::Tick);
        // 書き戻した設定ファイルを読み直しても、同じ組合せを登録し直さない。
        let deadline = Instant::now() + Duration::from_millis(300);
        while Instant::now() < deadline {
            on_event(MenubarEvent::Tick);
            thread::sleep(Duration::from_millis(5));
        }
        // 取り消しは、待っていなくても登録の終わりを伝える。
        on_event(MenubarEvent::CancelHotkeyCapture);
        let _ = (paths, seen);
    }

    #[test]
    fn a_recorded_hotkey_is_written_back_and_registered_without_a_restart() {
        let (_dir, paths, seen) = run_with(record_a_hotkey, false);
        assert_eq!(
            *seen.registrations.lock().unwrap(),
            vec![
                ("ctrl+alt".to_string(), HotkeyMode::Hold),
                ("mouse4".to_string(), HotkeyMode::Hold),
            ]
        );
        let text = fs::read_to_string(paths.config_file()).unwrap();
        assert!(text.contains("keys = \"mouse4\""), "{}", text);
        assert_eq!(*seen.captures.lock().unwrap(), vec![false, false]);
    }

    fn wait_for_error(_paths: &Paths, seen: &Seen, on_event: &mut dyn FnMut(MenubarEvent)) {
        tick_until(on_event, &|| {
            seen.statuses
                .lock()
                .unwrap()
                .iter()
                .any(|status| status.state == State::Error)
        });
    }

    #[test]
    fn only_one_instance_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());

        let first = lock_single_instance(&paths).unwrap();
        assert!(matches!(
            lock_single_instance(&paths),
            Err(LockError::AlreadyRunning)
        ));
        let written = fs::read_to_string(paths.data_dir.join(LOCK_FILE_NAME)).unwrap();
        assert_eq!(written.trim(), std::process::id().to_string());

        // 先の常駐アプリが終われば、次のものが起動できる。
        drop(first);
        lock_single_instance(&paths).unwrap();
    }

    #[test]
    fn fetch_states_are_told_to_the_menubar() {
        use fluo_asr::Preparation;
        use fluo_llm::Fetch;

        assert_eq!(asr_fetch(Preparation::Idle), ModelFetch::Unknown);
        assert_eq!(
            asr_fetch(Preparation::Fetching {
                done: 1,
                total: Some(2)
            }),
            ModelFetch::Fetching {
                done: 1,
                total: Some(2)
            }
        );
        assert_eq!(asr_fetch(Preparation::Loading), ModelFetch::Ready);
        assert_eq!(asr_fetch(Preparation::Ready), ModelFetch::Ready);

        assert_eq!(llm_fetch(Fetch::NotFetched), ModelFetch::Unknown);
        assert_eq!(llm_fetch(Fetch::Ready), ModelFetch::Ready);
    }

    #[test]
    fn reports_a_failed_hotkey_registration() {
        let (_dir, _paths, seen) = run_with(wait_for_error, true);

        let statuses = seen.statuses.lock().unwrap();
        let error = statuses
            .iter()
            .find(|status| status.state == State::Error)
            .and_then(|status| status.last_error.clone())
            .expect("エラーが伝わらない");
        assert_eq!(error.component, Component::Hotkey);
        assert_eq!(error.kind, ErrorKind::Conflict);
    }
}
