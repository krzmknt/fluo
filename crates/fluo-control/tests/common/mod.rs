//! 代役の層と、制御部を動かして確かめるための道具。
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use fluo_control::{Handle, Layers, Options};
use fluo_core::{
    Abort, Component, Config, ErrorKind, FormattedText, LayerError, LlmFormatter, PasteOutcome,
    Paster, Permission, Place, Preview, PreviewSink, RawText, Readiness, Recorder, Recording,
    RuleFormatter, Settings, State, Status, StatusSink, Transcriber, Trigger, TriggerSink,
    UserDictionary, Utterance,
};

/// 代役の音声認識(ローカル実行)が返す生テキスト。
pub const LOCAL_RAW: &str = "えー、ひみつの発話です";
/// 代役の音声認識(クラウド実行)が返す生テキスト。
pub const CLOUD_RAW: &str = "クラウドの生テキスト";

/// 状態が伝わるのを待つ上限。
const WAIT: Duration = Duration::from_secs(10);

/// 代役の層が共有する記録と筋書き。
#[derive(Default)]
pub struct Shared {
    /// 呼ばれた順の、呼び口の名前。
    calls: Mutex<Vec<String>>,
    /// 失敗させる呼び口の名前と、返すエラーの種類。
    failing: Mutex<HashMap<&'static str, ErrorKind>>,
    /// 貼り付けに渡された文字列。
    pasted: Mutex<Vec<String>>,
    /// 音声認識に渡された手がかり。
    hints: Mutex<Vec<Vec<String>>>,
    /// メニューバー表示へ伝わった設定。
    configs: Mutex<Vec<Config>>,
    /// 設定を受け取った回数(4 つの実装の合計)。
    configured: Mutex<usize>,
    /// 値があれば、音声認識(ローカル実行)は合図が届くまで戻らない。
    asr_gate: Mutex<Option<Receiver<()>>>,
    /// 録音の結果を「発話なし」にする。
    no_speech: Mutex<bool>,
    /// 音声認識(ローカル実行)が空の生テキストを返す。
    blank_raw: Mutex<bool>,
    /// 貼り付けが「クリップボードに残した」を返す。
    leave_on_clipboard: Mutex<bool>,
    /// 貼り付けが「入力欄がなく、クリップボードに残した」を返す。
    no_text_field: Mutex<bool>,
    /// マイク権限の状態。値がなければ許可済み。
    microphone: Mutex<Option<Permission>>,
    /// アクセシビリティ権限の状態。値がなければ許可済み。
    accessibility: Mutex<Option<Permission>>,
    /// 音声認識(ローカル実行)が、音声認識モデルのファイルを取得している途中だと答える。
    asr_fetching: Mutex<bool>,
    /// 音声認識(クラウド実行)が、API キーが設定されておらず使えないと答える。
    cloud_unavailable: Mutex<bool>,
    /// 音声認識(ローカル実行)へ渡された設定の、実行場所。
    asr_local_places: Mutex<Vec<Place>>,
    /// 録音の層と規則整形へ渡された設定の、録音の上限の長さとフィラーの一覧に足す語。
    record_limits: Mutex<Vec<u32>>,
    rules_added: Mutex<Vec<Vec<String>>>,
    /// 音声認識(ローカル実行)が途中の音声認識をできると答える。
    partial_available: Mutex<bool>,
    /// 途中の音声認識が順に返すもの。尽きたら最後のものを返し続ける。`None` は失敗。
    partial_script: Mutex<Vec<Option<String>>>,
    /// 値があれば、途中の音声認識は中断の合図が立つまで戻らない(この時間が上限)。
    partial_hold: Mutex<Option<Duration>>,
    /// 途中の音声認識が中断の合図で止まった回数。
    partial_aborted: Mutex<usize>,
    /// 途中経過の表示へ送られたもの。
    previews: Mutex<Vec<Preview>>,
    /// 値があれば、LLM 整形(ローカル実行)は文字列を返したうえで、一部を整えられなかった
    /// 理由として、この種類の知らせを残す。
    llm_warning: Mutex<Option<ErrorKind>>,
    /// 貼り付けの層が、入力を受けている欄をパスワード欄だと答える。
    protected: Mutex<bool>,
    /// メニューバー表示へ伝わった履歴(伝わるたびの写し)。
    histories: Mutex<Vec<Vec<fluo_core::HistoryEntry>>>,
    /// 履歴から選ばれてクリップボードに置かれた文字列。
    copied: Mutex<Vec<String>>,
    /// 次の 1 回だけ失敗させる呼び口の名前と、返すエラーの種類。
    failing_once: Mutex<HashMap<&'static str, ErrorKind>>,
    /// メニューバー表示へ伝わった、保存した音声の一覧(伝わるたびの写し)。
    saved_lists: Mutex<Vec<Vec<fluo_core::SavedEntry>>>,
}

fn component_of(name: &str) -> Component {
    if name.starts_with("record") {
        Component::Record
    } else if name.starts_with("asr") {
        Component::Asr
    } else if name.starts_with("rules") {
        Component::Rules
    } else if name.starts_with("llm") {
        Component::Llm
    } else {
        Component::Paste
    }
}

impl Shared {
    fn call(&self, name: &'static str) -> Result<(), LayerError> {
        self.calls.lock().unwrap().push(name.to_string());
        if let Some(kind) = self.failing_once.lock().unwrap().remove(name) {
            return Err(LayerError::new(component_of(name), kind, "代役の失敗"));
        }
        match self.failing.lock().unwrap().get(name) {
            Some(kind) => Err(LayerError::new(component_of(name), *kind, "代役の失敗")),
            None => Ok(()),
        }
    }

    /// 呼び口 `name` を、種類 `kind` のエラーで失敗させる。
    pub fn fail(&self, name: &'static str, kind: ErrorKind) {
        self.failing.lock().unwrap().insert(name, kind);
    }

    /// 呼び口 `name` を、次の 1 回だけ種類 `kind` のエラーで失敗させる。
    pub fn fail_once(&self, name: &'static str, kind: ErrorKind) {
        self.failing_once.lock().unwrap().insert(name, kind);
    }

    /// メニューバー表示へ最後に伝わった、保存した音声の一覧。
    pub fn saved(&self) -> Vec<fluo_core::SavedEntry> {
        self.saved_lists
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    /// LLM 整形(ローカル実行)が、一部を整えられなかった知らせを残すようにする。
    pub fn warn_llm(&self, kind: ErrorKind) {
        *self.llm_warning.lock().unwrap() = Some(kind);
    }

    /// 入力を受けている欄をパスワード欄にする。
    pub fn set_protected(&self, value: bool) {
        *self.protected.lock().unwrap() = value;
    }

    /// メニューバー表示へ最後に伝わった履歴。
    pub fn history(&self) -> Vec<fluo_core::HistoryEntry> {
        self.histories
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    /// 履歴から選ばれてクリップボードに置かれた文字列。
    pub fn copied(&self) -> Vec<String> {
        self.copied.lock().unwrap().clone()
    }

    /// 失敗させるのをやめる。
    pub fn heal(&self) {
        self.failing.lock().unwrap().clear();
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn count(&self, name: &str) -> usize {
        self.calls().iter().filter(|call| *call == name).count()
    }

    pub fn pasted(&self) -> Vec<String> {
        self.pasted.lock().unwrap().clone()
    }

    pub fn hints(&self) -> Vec<Vec<String>> {
        self.hints.lock().unwrap().clone()
    }

    pub fn configs(&self) -> Vec<Config> {
        self.configs.lock().unwrap().clone()
    }

    pub fn configured(&self) -> usize {
        *self.configured.lock().unwrap()
    }

    pub fn set_no_speech(&self, value: bool) {
        *self.no_speech.lock().unwrap() = value;
    }

    pub fn set_blank_raw(&self, value: bool) {
        *self.blank_raw.lock().unwrap() = value;
    }

    pub fn set_leave_on_clipboard(&self, value: bool) {
        *self.leave_on_clipboard.lock().unwrap() = value;
    }

    pub fn set_no_text_field(&self, value: bool) {
        *self.no_text_field.lock().unwrap() = value;
    }

    pub fn set_microphone(&self, permission: Permission) {
        *self.microphone.lock().unwrap() = Some(permission);
    }

    pub fn set_accessibility(&self, permission: Permission) {
        *self.accessibility.lock().unwrap() = Some(permission);
    }

    pub fn set_asr_fetching(&self, value: bool) {
        *self.asr_fetching.lock().unwrap() = value;
    }

    pub fn set_cloud_unavailable(&self, value: bool) {
        *self.cloud_unavailable.lock().unwrap() = value;
    }

    pub fn asr_local_places(&self) -> Vec<Place> {
        self.asr_local_places.lock().unwrap().clone()
    }

    pub fn record_limits(&self) -> Vec<u32> {
        self.record_limits.lock().unwrap().clone()
    }

    pub fn rules_added(&self) -> Vec<Vec<String>> {
        self.rules_added.lock().unwrap().clone()
    }

    /// 途中の音声認識をできるようにし、返すものを決める。
    pub fn script_partials(&self, script: &[Option<&str>]) {
        *self.partial_available.lock().unwrap() = true;
        *self.partial_script.lock().unwrap() =
            script.iter().map(|item| item.map(str::to_string)).collect();
    }

    /// 途中の音声認識を、中断の合図が立つまで(上限 `limit`)戻らないようにする。
    pub fn hold_partials(&self, limit: Duration) {
        *self.partial_hold.lock().unwrap() = Some(limit);
    }

    pub fn partial_aborted(&self) -> usize {
        *self.partial_aborted.lock().unwrap()
    }

    pub fn previews(&self) -> Vec<Preview> {
        self.previews.lock().unwrap().clone()
    }

    /// 音声認識(ローカル実行)を、返した送り口から合図を送るまで止める。
    pub fn gate_asr(&self) -> Sender<()> {
        let (sender, receiver) = mpsc::channel();
        *self.asr_gate.lock().unwrap() = Some(receiver);
        sender
    }
}

struct FakeRecorder(Arc<Shared>);

impl Recorder for FakeRecorder {
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        self.0
            .record_limits
            .lock()
            .unwrap()
            .push(config.record.max_seconds);
        Ok(())
    }

    fn permission(&self) -> Permission {
        self.0
            .microphone
            .lock()
            .unwrap()
            .unwrap_or(Permission::Granted)
    }

    fn start(&mut self) -> Result<(), LayerError> {
        self.0.call("record.start")
    }

    fn stop(&mut self) -> Result<Recording, LayerError> {
        self.0.call("record.stop")?;
        if *self.0.no_speech.lock().unwrap() {
            Ok(Recording::NoSpeech)
        } else {
            Ok(Recording::Speech(Utterance::new(vec![0.1; 16_000])))
        }
    }

    fn peek(&mut self, last: Duration) -> Result<Option<Utterance>, LayerError> {
        self.0.call("record.peek")?;
        let samples = (last.as_secs_f64() * 16_000.0) as usize;
        Ok(Some(Utterance::new(vec![0.1; samples.min(16_000)])))
    }

    fn take_new(&mut self) -> Result<Option<Utterance>, LayerError> {
        // 呼ばれるたびに 0.5 秒ぶんを返す(呼び口の記録には残さない)。
        Ok(Some(Utterance::new(vec![0.1; 8_000])))
    }

    fn cancel(&mut self) {
        self.0
            .calls
            .lock()
            .unwrap()
            .push("record.cancel".to_string());
    }
}

struct FakeTranscriber {
    shared: Arc<Shared>,
    cloud: bool,
}

impl Transcriber for FakeTranscriber {
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        *self.shared.configured.lock().unwrap() += 1;
        if !self.cloud {
            self.shared
                .asr_local_places
                .lock()
                .unwrap()
                .push(config.asr.place);
        }
        Ok(())
    }

    fn readiness(&self) -> Readiness {
        if self.cloud && *self.shared.cloud_unavailable.lock().unwrap() {
            Readiness::Unavailable
        } else if !self.cloud && *self.shared.asr_fetching.lock().unwrap() {
            Readiness::Fetching {
                done: 250,
                total: Some(1000),
            }
        } else {
            Readiness::Ready
        }
    }

    fn transcribe(
        &mut self,
        _utterance: &Utterance,
        hints: &[String],
    ) -> Result<RawText, LayerError> {
        if self.cloud {
            self.shared.call("asr.cloud")?;
            return Ok(RawText::new(CLOUD_RAW));
        }
        let gate = self.shared.asr_gate.lock().unwrap().take();
        if let Some(gate) = gate {
            let _ = gate.recv_timeout(WAIT);
        }
        self.shared.call("asr.local")?;
        self.shared.hints.lock().unwrap().push(hints.to_vec());
        if *self.shared.blank_raw.lock().unwrap() {
            Ok(RawText::new("  "))
        } else {
            Ok(RawText::new(LOCAL_RAW))
        }
    }

    fn partial_available(&self) -> bool {
        !self.cloud && *self.shared.partial_available.lock().unwrap()
    }

    fn transcribe_partial(
        &mut self,
        _utterance: &Utterance,
        _hints: &[String],
        abort: &Abort,
    ) -> Result<RawText, LayerError> {
        self.shared.call("asr.partial")?;
        let cancelled = || LayerError::new(Component::Asr, ErrorKind::Cancelled, "止めた");
        let hold = *self.shared.partial_hold.lock().unwrap();
        if let Some(limit) = hold {
            let until = std::time::Instant::now() + limit;
            while !abort.is_raised() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if abort.is_raised() {
            *self.shared.partial_aborted.lock().unwrap() += 1;
            return Err(cancelled());
        }
        let mut script = self.shared.partial_script.lock().unwrap();
        let next = if script.len() > 1 {
            script.remove(0)
        } else {
            script.first().cloned().flatten()
        };
        match next {
            Some(text) => Ok(RawText::new(text)),
            None => Err(LayerError::new(
                Component::Asr,
                ErrorKind::Internal,
                "代役の失敗",
            )),
        }
    }
}

struct FakePreview(Arc<Shared>);

impl PreviewSink for FakePreview {
    fn show(&mut self, preview: &Preview) {
        self.0.previews.lock().unwrap().push(preview.clone());
    }
}

struct FakeRules(Arc<Shared>);

impl RuleFormatter for FakeRules {
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        self.0
            .rules_added
            .lock()
            .unwrap()
            .push(config.rules.fillers_add.clone());
        Ok(())
    }

    fn format(
        &mut self,
        raw: &RawText,
        _dictionary: &UserDictionary,
    ) -> Result<FormattedText, LayerError> {
        self.0.call("rules")?;
        Ok(FormattedText::new(format!("{}|rules", raw.as_str())))
    }
}

struct FakeLlm {
    shared: Arc<Shared>,
    cloud: bool,
}

impl LlmFormatter for FakeLlm {
    fn configure(&mut self, _config: &Config) -> Result<(), LayerError> {
        *self.shared.configured.lock().unwrap() += 1;
        Ok(())
    }

    fn format(
        &mut self,
        text: &FormattedText,
        _dictionary: &UserDictionary,
    ) -> Result<FormattedText, LayerError> {
        let name = if self.cloud { "llm.cloud" } else { "llm.local" };
        self.shared.call(name)?;
        Ok(FormattedText::new(format!("{}|{}", text.as_str(), name)))
    }

    fn take_warning(&mut self) -> Option<LayerError> {
        if self.cloud {
            return None;
        }
        let kind = self.shared.llm_warning.lock().unwrap().take()?;
        Some(LayerError::new(
            Component::Llm,
            kind,
            "LLM formatting skipped 1 of 3 parts",
        ))
    }
}

struct FakePaster(Arc<Shared>);

impl Paster for FakePaster {
    fn permission(&self) -> Permission {
        self.0
            .accessibility
            .lock()
            .unwrap()
            .unwrap_or(Permission::Granted)
    }

    fn paste(&mut self, text: &FormattedText) -> Result<PasteOutcome, LayerError> {
        self.0.call("paste")?;
        self.0
            .pasted
            .lock()
            .unwrap()
            .push(text.as_str().to_string());
        if *self.0.no_text_field.lock().unwrap() {
            Ok(PasteOutcome::Copied)
        } else if *self.0.leave_on_clipboard.lock().unwrap() {
            Ok(PasteOutcome::LeftOnClipboard)
        } else {
            Ok(PasteOutcome::Pasted)
        }
    }

    fn protected_target(&mut self) -> bool {
        *self.0.protected.lock().unwrap()
    }

    fn copy_text(&mut self, text: &str) -> Result<(), LayerError> {
        self.0.call("copy")?;
        self.0.copied.lock().unwrap().push(text.to_string());
        Ok(())
    }
}

struct FakeStatusSink {
    shared: Arc<Shared>,
    sender: Sender<Status>,
}

impl StatusSink for FakeStatusSink {
    fn show(&mut self, status: &Status) {
        let _ = self.sender.send(status.clone());
    }

    fn settings_changed(&mut self, config: &Config) {
        self.shared.configs.lock().unwrap().push(config.clone());
    }

    fn history_changed(&mut self, entries: &[fluo_core::HistoryEntry]) {
        self.shared
            .histories
            .lock()
            .unwrap()
            .push(entries.to_vec());
    }

    fn saved_changed(&mut self, entries: &[fluo_core::SavedEntry]) {
        self.shared
            .saved_lists
            .lock()
            .unwrap()
            .push(entries.to_vec());
    }
}

/// 代役の層をつないだ制御部。
pub struct Harness {
    pub shared: Arc<Shared>,
    pub handle: Handle,
    statuses: Receiver<Status>,
    thread: Option<JoinHandle<()>>,
}

/// エラーを示す時間を短くした、テスト用の値。
pub fn quick() -> Options {
    Options {
        error_display: Duration::from_millis(30),
        notice_after: Duration::ZERO,
    }
}

/// エラーを示したまま待機へ戻らない、テスト用の値。
pub fn sticky() -> Options {
    Options {
        error_display: Duration::from_secs(3600),
        notice_after: Duration::ZERO,
    }
}

impl Harness {
    /// 既定の設定で始める。
    pub fn start() -> Harness {
        Harness::start_with(Settings::default(), Vec::new(), quick())
    }

    pub fn start_with(settings: Settings, errors: Vec<LayerError>, options: Options) -> Harness {
        let shared = Arc::new(Shared::default());
        let (sender, statuses) = mpsc::channel();
        let layers = Layers {
            recorder: Box::new(FakeRecorder(Arc::clone(&shared))),
            asr_local: Box::new(FakeTranscriber {
                shared: Arc::clone(&shared),
                cloud: false,
            }),
            asr_cloud: Box::new(FakeTranscriber {
                shared: Arc::clone(&shared),
                cloud: true,
            }),
            rules: Box::new(FakeRules(Arc::clone(&shared))),
            llm_local: Box::new(FakeLlm {
                shared: Arc::clone(&shared),
                cloud: false,
            }),
            llm_cloud: Box::new(FakeLlm {
                shared: Arc::clone(&shared),
                cloud: true,
            }),
            paster: Box::new(FakePaster(Arc::clone(&shared))),
            status: Box::new(FakeStatusSink {
                shared: Arc::clone(&shared),
                sender,
            }),
            preview: Box::new(FakePreview(Arc::clone(&shared))),
        };
        let (handle, thread) = fluo_control::spawn(layers, settings, errors, options).unwrap();
        Harness {
            shared,
            handle,
            statuses,
            thread: Some(thread),
        }
    }

    /// 次に伝わる状態を待つ。
    pub fn next(&self) -> Status {
        self.statuses.recv_timeout(WAIT).expect("状態が伝わらない")
    }

    /// 状態が `expected` の順に伝わるのを待ち、伝わったものを返す。
    pub fn expect(&self, expected: &[State]) -> Vec<Status> {
        let mut seen = Vec::new();
        for (index, state) in expected.iter().enumerate() {
            let status = self.next();
            assert_eq!(
                status.state,
                *state,
                "{} 番目の状態が違う(ここまで: {:?})",
                index + 1,
                seen
            );
            seen.push(status);
        }
        seen
    }

    /// `duration` のあいだ、何も伝わらないことを確かめる。
    pub fn expect_quiet(&self, duration: Duration) {
        if let Ok(status) = self.statuses.recv_timeout(duration) {
            panic!("伝わらないはずの状態が伝わった: {:?}", status);
        }
    }

    pub fn press(&self) {
        self.handle.trigger(Trigger::Start);
    }

    pub fn release(&self) {
        self.handle.trigger(Trigger::Stop);
    }

    /// 取り消しの通知を送る(修飾キーだけの組合せを押したまま、別のキーが押された)。
    pub fn cancel(&self) {
        self.handle.trigger(Trigger::Cancel);
    }

    /// 開始の通知を送り、録音中になってから終了の通知を送る。
    /// 録音中と、その後に伝わるはずの状態 `then` を待って返す。
    pub fn speak(&self, then: &[State]) -> Vec<Status> {
        self.press();
        let mut seen = self.expect(&[State::Recording]);
        self.release();
        seen.extend(self.expect(then));
        seen
    }

    /// 制御部を終わらせ、残っていた状態(伝わったが待たれなかったもの)を返す。
    pub fn finish(mut self) -> Vec<Status> {
        self.handle.shutdown();
        if let Some(thread) = self.thread.take() {
            thread.join().expect("制御部のスレッドが落ちた");
        }
        self.statuses.try_iter().collect()
    }
}
