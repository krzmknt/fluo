//! 音声認識の層(ローカル実行)の本体。
//!
//! 音声認識モデルの用意(ファイルの取得と読み込み)は、用意のためのスレッドで行う。
//! 制御部のスレッドから呼ばれる `configure` と `transcribe` は、取得を待たない。
//!
//! - `configure`: 実行場所がローカル実行なら、用意を始める(起動時に 1 回、ここで読み込みが
//!   始まり、読み込んだ音声認識モデルは持ったままにする)。音声認識モデルの名前が変わったら、
//!   前の用意を止めて、新しい音声認識モデルを用意し直す。
//! - `transcribe`: 用意が済んでいれば書き起こす。読み込みの途中なら終わるまで待つ。
//!   取得の途中なら「用意なし」を返す。用意を始めていなければ(実行場所がクラウド実行で、
//!   クラウド実行の失敗のやり直しとして呼ばれたとき)、ここで用意を始める。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fluo_core::{
    log, Abort, Component, Config, ErrorKind, LayerError, Paths, Place, RawText, Readiness,
    Transcriber, Utterance,
};
use fluo_models::{Download, FetchError, Fetcher, HttpTransport, ModelFile, Progress, Transport};

use crate::catalog;
use crate::chunk;
use crate::engine::{Engine, EngineLoader};
use crate::filter;
use crate::prompt;

/// ログに書く出どころの名前。
const LOG: &str = "asr";

/// 読み込みの途中に届いた発話が、読み込みの終わりを待つ時間の上限。
const LOAD_WAIT: Duration = Duration::from_secs(60);

/// 用意する音声認識モデル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelSpec {
    /// 量子化まで決まった名前。ログに書く。
    pub id: String,
    /// 取得するファイル(取得元の場所、検査値、大きさ)。
    pub file: ModelFile,
}

/// 設定に書かれた名前から、用意する音声認識モデルを決める関数。
pub(crate) type Resolver = Arc<dyn Fn(&str) -> Result<ModelSpec, String> + Send + Sync>;

/// 層が外から受け取るもの。テストでは代役に差し替える。
#[derive(Clone)]
pub(crate) struct Deps {
    /// モデルのファイルを置くディレクトリ。
    pub models_dir: PathBuf,
    /// 取得元との通信。
    pub transport: Arc<dyn Transport + Send + Sync>,
    /// 音声認識モデルのファイルを読み込む口。
    pub loader: Arc<dyn EngineLoader>,
    /// 名前から音声認識モデルを決める関数。
    pub resolver: Resolver,
}

/// `Arc` で持った通信を、共通の取得の仕組みへ渡すための包み。
struct SharedTransport(Arc<dyn Transport + Send + Sync>);

impl Transport for SharedTransport {
    fn open(&self, url: &str, offset: u64) -> Result<Download, FetchError> {
        self.0.open(url, offset)
    }
}

/// 音声認識モデルの用意の進み具合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preparation {
    /// 用意を始めていない。
    Idle,
    /// 音声認識モデルのファイルを取得している。
    Fetching {
        /// 取得を終えたバイト数。
        done: u64,
        /// 全体のバイト数。
        total: Option<u64>,
    },
    /// 音声認識モデルのファイルを読み込んでいる。
    Loading,
    /// 読み込みを終えた。発話を受け付ける。
    Ready,
    /// 用意に失敗した。
    Failed(LayerError),
}

/// 用意の状態。用意のためのスレッドと、制御部のスレッドが共有する。
enum Phase {
    Idle,
    Fetching {
        done: u64,
        total: Option<u64>,
    },
    Loading,
    /// 読み込みを終えた。次の `transcribe` が受け取る。
    Loaded(Box<dyn Engine>),
    /// 読み込んだ音声認識モデルを `LocalTranscriber` が持っている。
    Ready,
    Failed {
        error: LayerError,
        /// 次の発話で用意をやり直すか(通信の失敗など、時間が経てば直りうるもの)。
        retry: bool,
    },
}

struct State {
    /// 用意をやり直すたびに増える番号。古い用意のスレッドの結果を捨てるのに使う。
    generation: u64,
    /// いまの用意のスレッドを止める合図。
    cancel: Arc<AtomicBool>,
    phase: Phase,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn preparation(&self) -> Preparation {
        match &self.lock().phase {
            Phase::Idle => Preparation::Idle,
            Phase::Fetching { done, total } => Preparation::Fetching {
                done: *done,
                total: *total,
            },
            Phase::Loading => Preparation::Loading,
            Phase::Loaded(_) | Phase::Ready => Preparation::Ready,
            Phase::Failed { error, .. } => Preparation::Failed(error.clone()),
        }
    }

    /// 用意のスレッドが状態を書く。番号が古ければ書かずに `false` を返す。
    fn publish(&self, generation: u64, phase: Phase) -> bool {
        let mut state = self.lock();
        if state.generation != generation {
            return false;
        }
        state.phase = phase;
        self.changed.notify_all();
        true
    }
}

/// 用意の進み具合を、制御部のスレッドの外(メニューバー表示へ伝えるスレッドなど)から読む口。
#[derive(Clone)]
pub struct Monitor(Arc<Shared>);

impl Monitor {
    /// 用意の進み具合。
    pub fn preparation(&self) -> Preparation {
        self.0.preparation()
    }
}

/// 音声認識の層(ローカル実行)。
pub struct LocalTranscriber {
    deps: Deps,
    shared: Arc<Shared>,
    /// いま使う音声認識モデル。`configure` が決める。
    model: Option<ModelSpec>,
    /// 読み込んだ音声認識モデル。読み込んだまま持つ。
    engine: Option<Box<dyn Engine>>,
    /// 直近の手がかり(ユーザー辞書の語の並びと、そこから作った文字列)。
    prompt_cache: Option<(Vec<String>, Option<String>)>,
}

impl LocalTranscriber {
    /// 層を作る。ここでは時間のかかる用意をしない。
    pub fn new(paths: &Paths) -> Self {
        let memory = catalog::physical_memory();
        let resolver: Resolver = Arc::new(move |name: &str| {
            catalog::resolve(name, memory).map(|model| ModelSpec {
                id: model.id.to_string(),
                file: model.file(),
            })
        });
        LocalTranscriber::with_deps(Deps {
            models_dir: paths.models_dir(),
            transport: Arc::new(HttpTransport::new()),
            loader: default_loader(),
            resolver,
        })
    }

    pub(crate) fn with_deps(deps: Deps) -> Self {
        LocalTranscriber {
            deps,
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    generation: 0,
                    cancel: Arc::new(AtomicBool::new(false)),
                    phase: Phase::Idle,
                }),
                changed: Condvar::new(),
            }),
            model: None,
            engine: None,
            prompt_cache: None,
        }
    }

    /// 用意の進み具合。
    pub fn preparation(&self) -> Preparation {
        self.shared.preparation()
    }

    /// 用意の進み具合を、ほかのスレッドから読む口。
    pub fn monitor(&self) -> Monitor {
        Monitor(Arc::clone(&self.shared))
    }

    /// 用意が終わる(読み込みを終える、または失敗する)まで待つ。確認のための道具とテストが使う。
    /// `timeout` を過ぎたら、そのときの進み具合を返す。
    pub fn wait_until_prepared(&self, timeout: Duration) -> Preparation {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.lock();
        loop {
            let settled = matches!(
                state.phase,
                Phase::Loaded(_) | Phase::Ready | Phase::Failed { .. } | Phase::Idle
            );
            let now = Instant::now();
            if settled || now >= deadline {
                break;
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        drop(state);
        self.preparation()
    }

    /// 用意を始める。状態の鍵を持ったまま呼ぶ。
    fn start(&self, state: &mut State, model: &ModelSpec) {
        state.cancel.store(true, Ordering::Relaxed);
        state.generation += 1;
        state.cancel = Arc::new(AtomicBool::new(false));
        let fetcher = Fetcher::new(
            self.deps.models_dir.clone(),
            SharedTransport(self.deps.transport.clone()),
        );
        state.phase = if fetcher.is_ready(&model.file) {
            Phase::Loading
        } else {
            Phase::Fetching {
                done: 0,
                total: model.file.size,
            }
        };

        let worker = Worker {
            deps: self.deps.clone(),
            shared: self.shared.clone(),
            generation: state.generation,
            cancel: state.cancel.clone(),
            model: model.clone(),
        };
        let spawned = std::thread::Builder::new()
            .name("fluo-asr-prepare".to_string())
            .spawn(move || worker.run());
        if let Err(error) = spawned {
            state.phase = Phase::Failed {
                error: asr_error(
                    ErrorKind::Internal,
                    format!(
                        "Could not start preparing the speech recognition model: {}",
                        error
                    ),
                ),
                retry: true,
            };
        }
        self.shared.changed.notify_all();
    }

    /// 用意を止めて、読み込んだ音声認識モデルを手放す。
    fn reset(&mut self) {
        let mut state = self.shared.lock();
        state.cancel.store(true, Ordering::Relaxed);
        state.generation += 1;
        state.phase = Phase::Idle;
        self.shared.changed.notify_all();
        drop(state);
        self.engine = None;
        self.prompt_cache = None;
    }

    /// 読み込んだ音声認識モデルを使える状態にする。使えなければエラーを返す。
    fn ensure_engine(&mut self, model: &ModelSpec) -> Result<(), LayerError> {
        let deadline = Instant::now() + LOAD_WAIT;
        let mut state = self.shared.lock();
        loop {
            match std::mem::replace(&mut state.phase, Phase::Idle) {
                Phase::Ready => {
                    state.phase = Phase::Ready;
                    if self.engine.is_some() {
                        return Ok(());
                    }
                    // 持っているはずの音声認識モデルがない。用意し直す。
                    self.start(&mut state, model);
                }
                Phase::Loaded(engine) => {
                    state.phase = Phase::Ready;
                    self.engine = Some(engine);
                    self.prompt_cache = None;
                    return Ok(());
                }
                Phase::Idle => {
                    self.start(&mut state, model);
                }
                Phase::Fetching { done, total } => {
                    state.phase = Phase::Fetching { done, total };
                    return Err(asr_error(
                        ErrorKind::NotReady,
                        fetching_message(done, total),
                    ));
                }
                Phase::Loading => {
                    state.phase = Phase::Loading;
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(asr_error(
                            ErrorKind::Timeout,
                            "Loading the speech recognition model did not finish",
                        ));
                    }
                    state = self
                        .shared
                        .changed
                        .wait_timeout(state, deadline - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
                Phase::Failed { error, retry } => {
                    if retry {
                        self.start(&mut state, model);
                    } else {
                        state.phase = Phase::Failed {
                            error: error.clone(),
                            retry,
                        };
                    }
                    return Err(error);
                }
            }
        }
    }

    /// 音声認識モデルのファイルが端末にあるか。
    fn file_present(&self, model: &ModelSpec) -> bool {
        Fetcher::new(
            self.deps.models_dir.clone(),
            SharedTransport(self.deps.transport.clone()),
        )
        .is_ready(&model.file)
    }

    /// 途中の音声認識のために、読み込んだ音声認識モデルを使える状態にする。読み込みを
    /// 待たず、ファイルの取得もしない。ファイルがあって用意を始めていなければ、読み込みを
    /// 始めて「用意なし」を返す。
    fn take_engine_without_waiting(&mut self, model: &ModelSpec) -> Result<(), LayerError> {
        let mut state = self.shared.lock();
        match std::mem::replace(&mut state.phase, Phase::Idle) {
            Phase::Ready if self.engine.is_some() => {
                state.phase = Phase::Ready;
                return Ok(());
            }
            Phase::Loaded(engine) => {
                state.phase = Phase::Ready;
                self.engine = Some(engine);
                self.prompt_cache = None;
                return Ok(());
            }
            Phase::Idle | Phase::Ready => {
                if self.file_present(model) {
                    self.start(&mut state, model);
                }
            }
            other => state.phase = other,
        }
        Err(asr_error(
            ErrorKind::NotReady,
            "The speech recognition model is not loaded yet",
        ))
    }

    /// 手がかりの文字列。ユーザー辞書の語が前の発話と同じなら、作り直さない。
    fn prompt_for(&mut self, hints: &[String]) -> Option<String> {
        if let Some((cached_hints, prompt)) = &self.prompt_cache {
            if cached_hints.as_slice() == hints {
                return prompt.clone();
            }
        }
        let engine = self.engine.as_ref()?;
        let prompt = prompt::build(hints, &|text| engine.count_tokens(text));
        self.prompt_cache = Some((hints.to_vec(), prompt.clone()));
        prompt
    }
}

impl Transcriber for LocalTranscriber {
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        let model = (self.deps.resolver)(&config.asr.local_model)
            .map_err(|message| asr_error(ErrorKind::InvalidConfig, message))?;
        if self.model.as_ref() != Some(&model) {
            if self.model.is_some() {
                self.reset();
            }
            self.model = Some(model.clone());
        }
        // クラウド実行でも、途中経過の表示を出す設定で、音声認識モデルのファイルが端末に
        // あれば、途中の音声認識のために読み込んでおく(ファイルの取得はしない)。
        let wanted = config.asr.place == Place::Local
            || (config.preview.enabled && self.file_present(&model));
        if !wanted {
            return Ok(());
        }
        let mut state = self.shared.lock();
        if matches!(state.phase, Phase::Idle) {
            self.start(&mut state, &model);
        }
        Ok(())
    }

    fn partial_available(&self) -> bool {
        if self.engine.is_some() {
            return true;
        }
        let Some(model) = &self.model else {
            return false;
        };
        if self.deps.loader.available().is_err() {
            return false;
        }
        match &self.shared.lock().phase {
            Phase::Loaded(_) | Phase::Ready | Phase::Loading => true,
            Phase::Fetching { .. } | Phase::Failed { .. } => false,
            Phase::Idle => self.file_present(model),
        }
    }

    fn transcribe_partial(
        &mut self,
        utterance: &Utterance,
        hints: &[String],
        abort: &Abort,
    ) -> Result<RawText, LayerError> {
        if abort.is_raised() {
            return Err(cancelled());
        }
        if utterance.samples().is_empty() {
            return Ok(RawText::new(""));
        }
        let Some(model) = self.model.clone() else {
            return Err(asr_error(
                ErrorKind::NotReady,
                "The speech recognition model is not configured",
            ));
        };
        self.take_engine_without_waiting(&model)?;
        let prompt = self.prompt_for(hints);
        let engine = self.engine.as_mut().ok_or_else(|| {
            asr_error(
                ErrorKind::NotReady,
                "The speech recognition model is not loaded",
            )
        })?;
        // 末尾の 29 秒以内だけを書き起こす。
        let samples = utterance.samples();
        let samples = &samples[samples.len().saturating_sub(chunk::MAX_PIECE)..];
        // 途中経過は発話の内容そのものなので、ログに書かない。
        let segments = engine
            .transcribe_light(samples, prompt.as_deref(), abort.flag())
            .map_err(|message| {
                if abort.is_raised() {
                    cancelled()
                } else {
                    asr_error(
                        ErrorKind::Internal,
                        format!("Partial speech recognition failed: {}", message),
                    )
                }
            })?;
        Ok(RawText::new(filter::clean(&segments, prompt.as_deref())))
    }

    /// 音声認識モデルのファイルを取得しているあいだは、発話を受け取れない。
    fn readiness(&self) -> Readiness {
        match self.preparation() {
            Preparation::Fetching { done, total } => Readiness::Fetching { done, total },
            _ => Readiness::Ready,
        }
    }

    fn transcribe(
        &mut self,
        utterance: &Utterance,
        hints: &[String],
    ) -> Result<RawText, LayerError> {
        if utterance.samples().is_empty() {
            return Ok(RawText::new(""));
        }
        let model = match &self.model {
            Some(model) => model.clone(),
            // 設定を受け取る前に呼ばれた。既定の音声認識モデルを使う。
            None => {
                let name = Config::default().asr.local_model;
                let model = (self.deps.resolver)(&name)
                    .map_err(|message| asr_error(ErrorKind::InvalidConfig, message))?;
                self.model = Some(model.clone());
                model
            }
        };
        self.ensure_engine(&model)?;

        let prompt = self.prompt_for(hints);
        let started = Instant::now();
        let engine = self.engine.as_mut().ok_or_else(|| {
            asr_error(
                ErrorKind::NotReady,
                "The speech recognition model is not loaded",
            )
        })?;
        // 長い発話は、音声認識モデルが 1 回で読める長さに分けて、順に書き起こす。
        let samples = utterance.samples();
        let mut segments = Vec::new();
        for piece in chunk::split(samples) {
            let part = engine
                .transcribe(&samples[piece], prompt.as_deref(), &NEVER)
                .map_err(|message| {
                    asr_error(
                        ErrorKind::Internal,
                        format!("Speech recognition failed: {}", message),
                    )
                })?;
            segments.extend(part);
        }
        let text = filter::clean(&segments, prompt.as_deref());
        let raw_chars: usize = segments.iter().map(|s| s.text.trim().chars().count()).sum();
        let no_speech = segments
            .iter()
            .map(|segment| segment.no_speech_prob)
            .fold(0.0f32, f32::max);
        let confidence = segments
            .iter()
            .map(|segment| segment.confidence)
            .fold(1.0f32, f32::min);
        log::info(
            LOG,
            &format!(
                "transcribed model={} audio_ms={} elapsed_ms={} chars={} dropped_chars={} max_no_speech={:.2} min_confidence={:.2}",
                model.id,
                utterance.duration().as_millis(),
                started.elapsed().as_millis(),
                text.chars().count(),
                raw_chars.saturating_sub(text.chars().count()),
                no_speech,
                confidence
            ),
        );
        Ok(RawText::new(text))
    }
}

impl Drop for LocalTranscriber {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.cancel.store(true, Ordering::Relaxed);
        state.generation += 1;
        state.phase = Phase::Idle;
        self.shared.changed.notify_all();
    }
}

/// 用意のためのスレッドの仕事。
struct Worker {
    deps: Deps,
    shared: Arc<Shared>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    model: ModelSpec,
}

impl Worker {
    fn run(self) {
        let fetcher = Fetcher::new(
            self.deps.models_dir.clone(),
            SharedTransport(self.deps.transport.clone()),
        );
        let file = &self.model.file;
        if let Err(message) = self.deps.loader.available() {
            self.fail(ErrorKind::NotReady, message, false);
            return;
        }
        // 壊れたファイルの取り直しは 1 回だけにする。
        let mut refetched = false;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return;
            }

            // 大きさの違うファイルは、壊れている。読み込まずに取り直す。
            if fetcher.is_ready(file) && !refetched {
                let actual = std::fs::metadata(fetcher.path(file)).map(|m| m.len()).ok();
                if let (Some(expected), Some(actual)) = (file.size, actual) {
                    if expected != actual {
                        log::warn(
                            LOG,
                            &format!(
                                "model={} file size differs (expected {}, actual {}); fetching again",
                                self.model.id, expected, actual
                            ),
                        );
                        if let Err(error) = fetcher.remove(file) {
                            self.fail(
                                ErrorKind::Internal,
                                format!(
                                    "Could not delete the broken speech recognition model file: {}",
                                    error
                                ),
                                false,
                            );
                            return;
                        }
                        refetched = true;
                    }
                }
            }

            if !fetcher.is_ready(file) {
                log::info(LOG, &format!("model={} fetching", self.model.id));
                if !self.shared.publish(
                    self.generation,
                    Phase::Fetching {
                        done: 0,
                        total: file.size,
                    },
                ) {
                    return;
                }
                let started = Instant::now();
                let mut on_progress = |progress: Progress| {
                    self.shared.publish(
                        self.generation,
                        Phase::Fetching {
                            done: progress.done,
                            total: progress.total,
                        },
                    );
                };
                match fetcher.fetch(file, &self.cancel, &mut on_progress) {
                    Ok(_) => log::info(
                        LOG,
                        &format!(
                            "model={} fetched elapsed_ms={}",
                            self.model.id,
                            started.elapsed().as_millis()
                        ),
                    ),
                    Err(FetchError::Cancelled) => return,
                    Err(error) => {
                        let (kind, retry) = match &error {
                            FetchError::ChecksumMismatch { .. } => (ErrorKind::Internal, false),
                            FetchError::Io(_) => (ErrorKind::Internal, true),
                            _ => (ErrorKind::Network, true),
                        };
                        self.fail(
                            kind,
                            format!("Could not download the speech recognition model: {}", error),
                            retry,
                        );
                        return;
                    }
                }
            }

            if !self.shared.publish(self.generation, Phase::Loading) {
                return;
            }
            let started = Instant::now();
            match self.deps.loader.load(&fetcher.path(file)) {
                Ok(engine) => {
                    log::info(
                        LOG,
                        &format!(
                            "model={} loaded elapsed_ms={}",
                            self.model.id,
                            started.elapsed().as_millis()
                        ),
                    );
                    // 番号が古ければ、読み込んだ音声認識モデルはここで手放される。
                    self.shared.publish(self.generation, Phase::Loaded(engine));
                    return;
                }
                Err(message) => {
                    // 置いてあるファイルが壊れていないかを、検査値で確かめる。
                    let broken = matches!(fetcher.verify(file), Ok(false));
                    if broken && !refetched {
                        log::warn(
                            LOG,
                            &format!(
                                "model={} file is broken (checksum differs); fetching again",
                                self.model.id
                            ),
                        );
                        if fetcher.remove(file).is_ok() {
                            refetched = true;
                            continue;
                        }
                    }
                    self.fail(
                        ErrorKind::Internal,
                        format!("Could not load the speech recognition model: {}", message),
                        false,
                    );
                    return;
                }
            }
        }
    }

    fn fail(&self, kind: ErrorKind, message: String, retry: bool) {
        let error = asr_error(kind, message);
        if self.shared.publish(
            self.generation,
            Phase::Failed {
                error: error.clone(),
                retry,
            },
        ) {
            log::error(
                LOG,
                &format!("model={} prepare failed: {}", self.model.id, error),
            );
        }
    }
}

/// 録音を終えた後の音声認識に渡す、立たない中断の合図。録音を終えた後の音声認識は止めない。
static NEVER: AtomicBool = AtomicBool::new(false);

fn cancelled() -> LayerError {
    asr_error(
        ErrorKind::Cancelled,
        "Partial speech recognition was stopped",
    )
}

fn asr_error(kind: ErrorKind, message: impl Into<String>) -> LayerError {
    LayerError::new(Component::Asr, kind, message)
}

fn fetching_message(done: u64, total: Option<u64>) -> String {
    match total {
        Some(total) if total > 0 => format!(
            "Downloading the speech recognition model ({}%). Wait until it finishes",
            (done.min(total) * 100) / total
        ),
        _ => "Downloading the speech recognition model. Wait until it finishes".to_string(),
    }
}

/// whisper.cpp で読み込む口。
#[cfg(fluo_whisper)]
fn default_loader() -> Arc<dyn EngineLoader> {
    Arc::new(crate::whisper::WhisperLoader)
}

/// 対象でない環境(macOS の Apple Silicon 以外)では、読み込みが必ず失敗する。
#[cfg(not(fluo_whisper))]
fn default_loader() -> Arc<dyn EngineLoader> {
    const MESSAGE: &str =
        "Local speech recognition is not available here (it needs macOS on Apple Silicon)";
    struct Unsupported;
    impl EngineLoader for Unsupported {
        fn available(&self) -> Result<(), String> {
            Err(MESSAGE.to_string())
        }
        fn load(&self, _path: &std::path::Path) -> Result<Box<dyn Engine>, String> {
            Err(MESSAGE.to_string())
        }
    }
    Arc::new(Unsupported)
}
