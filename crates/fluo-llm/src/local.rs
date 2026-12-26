//! LLM 整形(ローカル実行)の本体。
//!
//! - 言語モデルのファイルは、[`LocalLlm::configure`] が呼ばれたときに、取得のためのスレッドで
//!   取得を始める。取得が終わるまで、整形は「用意なし」を返す。
//! - 言語モデルは、最初の整形のときに読み込み、最後の整形から [`IDLE_UNLOAD`] が過ぎたら手放す。
//! - 長い発話は文の切れ目でまとまりに分け、まとまりごとに整形と意味改変の検査を行い、つなぎ直す。
//! - 推論の時間が上限([`time_limit`])を超えたら、そこから後ろのまとまりは整形を省き、
//!   規則整形までの文字列のまま返す。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::{Duration, Instant};

use fluo_core::{
    log, Component, Config, ErrorKind, FormattedText, LayerError, LlmFormatter, UserDictionary,
};
use fluo_models::{Download, FetchError, Fetcher, HttpTransport, Progress, Transport};

use crate::catalog::{self, ModelSpec};
use crate::check::{self, RejectReason};
use crate::engine::{Engine, EngineError, EngineLoader};
use crate::prompt;
use crate::split;

const LOG: &str = "llm";

/// 言語モデルを手放すまでの時間。最後の整形からこの時間が過ぎたら、メモリを返す。
///
/// 口述は数分のうちに何度も続くことが多く、そのあいだは読み込み(約 1 秒)を繰り返さない。
/// 5 分のあいだ使わなければ、別の作業に移ったとみなす。
pub const IDLE_UNLOAD: Duration = Duration::from_secs(300);

/// 推論の時間の上限の最大値。60 秒の発話の遅延の下限(10 秒)から、音声認識の分を引いたもの。
pub const TIME_LIMIT_MAX: Duration = Duration::from_secs(8);
/// 推論の時間の上限のうち、入力の長さによらない分。
pub const TIME_LIMIT_BASE: Duration = Duration::from_millis(1500);
/// 推論の時間の上限のうち、入力 1 文字あたりの分。
pub const TIME_LIMIT_PER_CHAR: Duration = Duration::from_millis(25);

/// 取得に失敗したとき、やり直すまでの時間。
const RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// 設定を受け取ってから取得を始めるまでの時間。
///
/// 設定ファイルを書いている途中の値(言語モデルの名前の書きかけ、オンとオフの切り替え)で
/// 大きなファイルの取得を始めないためと、起動してすぐ終わる実行(他のパッケージのテスト)が
/// 通信を始めないためである。
pub const FETCH_DELAY: Duration = Duration::from_secs(3);

/// 推論の時間の上限。入力の文字数に比例し、[`TIME_LIMIT_MAX`] を超えない。
///
/// 10 秒の発話(70 文字)で約 3.3 秒、60 秒の発話(350 文字)で 8 秒になる。
/// 言語モデルの読み込みの時間は含めない。
pub fn time_limit(chars: usize) -> Duration {
    (TIME_LIMIT_BASE + TIME_LIMIT_PER_CHAR * chars as u32).min(TIME_LIMIT_MAX)
}

/// 動きを決める値。テストで短くする。
#[derive(Debug, Clone)]
pub struct Options {
    /// 言語モデルを手放すまでの時間。
    pub idle_unload: Duration,
    /// 取得に失敗したとき、やり直すまでの時間。
    pub retry_interval: Duration,
    /// 設定を受け取ってから取得を始めるまでの時間。
    pub fetch_delay: Duration,
    /// 推論の時間の上限を、入力の文字数から決める関数。
    pub time_limit: fn(usize) -> Duration,
    /// 設定の名前から言語モデルを探す関数。
    pub find_model: fn(&str) -> Option<&'static ModelSpec>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            idle_unload: IDLE_UNLOAD,
            retry_interval: RETRY_INTERVAL,
            fetch_delay: FETCH_DELAY,
            time_limit,
            find_model: catalog::find,
        }
    }
}

/// 取得元との通信を作る関数。取得のたびに 1 つ作る。
pub type TransportFactory = Arc<dyn Fn() -> Box<dyn Transport + Send> + Send + Sync>;

struct BoxedTransport(Box<dyn Transport + Send>);

impl Transport for BoxedTransport {
    fn open(&self, url: &str, offset: u64) -> Result<Download, FetchError> {
        self.0.open(url, offset)
    }
}

/// 言語モデルのファイルの用意の状態。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Readiness {
    /// 設定をまだ受け取っていない。
    Unconfigured,
    /// 設定の言語モデルの名前が、選べる名前にない。
    UnknownModel(String),
    /// 取得している。
    Fetching { done: u64, total: Option<u64> },
    /// 取得に失敗した。少し待ってやり直す。
    Failed(String),
    /// 取得を終えた。
    Ready(PathBuf),
}

struct FetchState {
    /// 設定が変わるたびに増える番号。古い取得のスレッドが、新しい状態を書き換えないようにする。
    generation: u64,
    model: Option<&'static ModelSpec>,
    readiness: Readiness,
    /// いまの取得を止める合図。
    cancel: Arc<AtomicBool>,
}

struct EngineSlot {
    engine: Option<Box<dyn Engine>>,
    /// 読み込んでいる言語モデルの名前。
    model: Option<&'static str>,
    last_used: Instant,
}

struct Shared {
    fetch: Mutex<FetchState>,
    slot: Mutex<EngineSlot>,
    /// 手放しを見張るスレッドを起こす合図。
    wake: Condvar,
    /// 層が捨てられた。
    stop: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 言語モデルを読み込んだことのある層。プロセスの終了のときに手放すために覚えておく。
static LOADED: Mutex<Vec<Weak<Shared>>> = Mutex::new(Vec::new());

extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

/// プロセスの終了のときに呼ばれ、読み込んだままの言語モデルを手放す。
///
/// llama.cpp は、言語モデルを持ったままプロセスが終わると、GPU の後始末で異常終了する。
/// 常駐アプリが層を捨てずに終了しても(終了の項目、`exit`)そうならないよう、ここで手放す。
/// 整形の途中なら、最長で 2 秒だけ終わりを待つ。
extern "C" fn unload_at_exit() {
    let Ok(loaded) = LOADED.try_lock() else {
        return;
    };
    for shared in loaded.iter().filter_map(Weak::upgrade) {
        let started = Instant::now();
        loop {
            if let Ok(mut slot) = shared.slot.try_lock() {
                slot.engine = None;
                slot.model = None;
                break;
            }
            if started.elapsed() > Duration::from_secs(2) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// 読み込んだ層を覚え、プロセスの終了のときの手放しを登録する。
///
/// 終了のときの処理は、登録の逆の順に呼ばれる。llama.cpp は最初の読み込みのときに自分の
/// 後始末を登録するので、読み込みの後で登録すれば、こちらが先に呼ばれる。
fn remember_loaded(shared: &Arc<Shared>) {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    let mut loaded = lock(&LOADED);
    loaded.retain(|known| known.strong_count() > 0);
    if !loaded
        .iter()
        .any(|known| known.as_ptr() == Arc::as_ptr(shared))
    {
        loaded.push(Arc::downgrade(shared));
    }
    drop(loaded);
    REGISTERED.call_once(|| {
        // SAFETY: `unload_at_exit` は引数を取らず、巻き戻しを起こさない。
        unsafe {
            atexit(unload_at_exit);
        }
    });
}

/// まとまり 1 つの扱い。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkOutcome {
    /// 言語モデルの出力を使った。
    Formatted,
    /// 意味改変の検査で捨て、規則整形までの文字列を使った。
    Rejected(RejectReason),
    /// 時間の上限を超え、規則整形までの文字列を使った。
    TimedOut,
    /// 入力が長すぎる、または推論に失敗し、規則整形までの文字列を使った。
    Failed,
}

/// まとまり 1 つの結果。
#[derive(Clone, PartialEq, Eq)]
pub struct ChunkResult {
    /// 規則整形までの文字列。
    pub input: String,
    /// 言語モデルの出力(取り出しを終えたもの)。推論が終わらなかったときは `None`。
    pub model_output: Option<String>,
    /// このまとまりで使った文字列(一緒に整え直した直前のかたまりを含む)。区切りは付かない。
    pub text: String,
    pub outcome: ChunkOutcome,
    /// 一緒に整え直した直前のかたまりの文字数。整え直さなかったときは 0。
    pub carried: usize,
    /// 推論にかかった時間。
    pub elapsed: Duration,
}

impl std::fmt::Debug for ChunkResult {
    /// 発話の内容を出さない(長さだけを出す)。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ChunkResult({} chars → {} chars, {:?}, {} ms)",
            self.input.chars().count(),
            self.text.chars().count(),
            self.outcome,
            self.elapsed.as_millis()
        )
    }
}

/// 整形 1 回の結果。
#[derive(Clone, PartialEq, Eq)]
pub struct FormatReport {
    /// まとまりをつなぎ直した文字列。
    pub text: String,
    pub chunks: Vec<ChunkResult>,
    /// 言語モデルの読み込みにかかった時間。読み込み済みだったときは `None`。
    pub load: Option<Duration>,
}

impl std::fmt::Debug for FormatReport {
    /// 発話の内容を出さない(長さだけを出す)。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FormatReport")
            .field("chars", &self.text.chars().count())
            .field("chunks", &self.chunks)
            .field("load", &self.load)
            .finish()
    }
}

impl FormatReport {
    /// まとまりをつなぎ直した文字列。
    pub fn text(&self) -> String {
        self.text.clone()
    }

    fn count(&self, matches: fn(&ChunkOutcome) -> bool) -> usize {
        self.chunks
            .iter()
            .filter(|chunk| matches(&chunk.outcome))
            .count()
    }
}

/// 言語モデルのファイルの取得の進み具合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetch {
    /// 取得していない(設定をまだ受け取っていない)。
    NotFetched,
    /// 取得している。取得を終えたバイト数と、分かっていれば全体のバイト数。
    Fetching { done: u64, total: Option<u64> },
    /// 取得を終えた。
    Ready,
    /// 取得に失敗した、または設定の言語モデルの名前が選べない。理由を添える。
    Failed(String),
}

/// 取得の進み具合と読み込みの有無を、制御部のスレッドの外から読む口。
#[derive(Clone)]
pub struct Monitor(Arc<Shared>);

impl Monitor {
    /// 言語モデルのファイルの取得の進み具合。
    pub fn fetch(&self) -> Fetch {
        match &lock(&self.0.fetch).readiness {
            Readiness::Unconfigured => Fetch::NotFetched,
            Readiness::UnknownModel(name) => {
                Fetch::Failed(format!("Language model \"{}\" is not available", name))
            }
            Readiness::Fetching { done, total } => Fetch::Fetching {
                done: *done,
                total: *total,
            },
            Readiness::Failed(reason) => Fetch::Failed(reason.clone()),
            Readiness::Ready(_) => Fetch::Ready,
        }
    }

    /// 言語モデルを読み込んでいるか。
    pub fn is_loaded(&self) -> bool {
        lock(&self.0.slot).engine.is_some()
    }
}

/// LLM 整形(ローカル実行)。
pub struct LocalLlm {
    shared: Arc<Shared>,
    models_dir: PathBuf,
    transports: TransportFactory,
    loader: Arc<dyn EngineLoader>,
    options: Options,
    /// 直前の整形で、言語モデルで整えられなかったまとまりがあったときの理由。
    warning: Option<LayerError>,
}

impl LocalLlm {
    /// HTTP(S) で取得し、`loader` で読み込む。
    pub fn new(models_dir: PathBuf, loader: Arc<dyn EngineLoader>) -> Self {
        LocalLlm::with_parts(
            models_dir,
            Arc::new(|| Box::new(HttpTransport::new()) as Box<dyn Transport + Send>),
            loader,
            Options::default(),
        )
    }

    /// 取得元との通信、読み込み、動きを決める値を指定して作る。テストで代役を渡す。
    pub fn with_parts(
        models_dir: PathBuf,
        transports: TransportFactory,
        loader: Arc<dyn EngineLoader>,
        options: Options,
    ) -> Self {
        let shared = Arc::new(Shared {
            fetch: Mutex::new(FetchState {
                generation: 0,
                model: None,
                readiness: Readiness::Unconfigured,
                cancel: Arc::new(AtomicBool::new(false)),
            }),
            slot: Mutex::new(EngineSlot {
                engine: None,
                model: None,
                last_used: Instant::now(),
            }),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        spawn_idle_watcher(Arc::clone(&shared), options.idle_unload);
        LocalLlm {
            shared,
            models_dir,
            transports,
            loader,
            options,
            warning: None,
        }
    }

    /// 言語モデルを読み込んでいるか。
    pub fn is_loaded(&self) -> bool {
        lock(&self.shared.slot).engine.is_some()
    }

    /// 取得の進み具合と読み込みの有無を、ほかのスレッドから読む口。
    pub fn monitor(&self) -> Monitor {
        Monitor(Arc::clone(&self.shared))
    }

    /// 言語モデルのファイルの取得を終えているか。
    pub fn is_ready(&self) -> bool {
        matches!(lock(&self.shared.fetch).readiness, Readiness::Ready(_))
    }

    fn unload(&self) {
        let mut slot = lock(&self.shared.slot);
        if slot.engine.take().is_some() {
            log::info(LOG, "model unloaded reason=reconfigured");
        }
        slot.model = None;
    }

    fn start_fetch(&self, spec: &'static ModelSpec) {
        let file = spec.model_file();
        let fetcher = Fetcher::new(self.models_dir.clone(), BoxedTransport((self.transports)()));
        let mut state = lock(&self.shared.fetch);
        state.cancel.store(true, Ordering::Relaxed);
        state.generation += 1;
        state.model = Some(spec);
        state.cancel = Arc::new(AtomicBool::new(false));
        if fetcher.is_ready(&file) {
            // 取得済み。通信しない。
            state.readiness = Readiness::Ready(fetcher.path(&file));
            return;
        }
        state.readiness = Readiness::Fetching {
            done: 0,
            total: Some(spec.size),
        };
        let generation = state.generation;
        let cancel = Arc::clone(&state.cancel);
        drop(state);

        let shared = Arc::clone(&self.shared);
        let retry_interval = self.options.retry_interval;
        let fetch_delay = self.options.fetch_delay;
        let transports = Arc::clone(&self.transports);
        let models_dir = self.models_dir.clone();
        let spawned = thread::Builder::new()
            .name("fluo-llm-fetch".to_string())
            .spawn(move || {
                let waited = Instant::now();
                while waited.elapsed() < fetch_delay {
                    if cancel.load(Ordering::Relaxed) || shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    thread::sleep(fetch_delay.min(Duration::from_millis(50)));
                }
                log::info(LOG, &format!("fetch start model={}", spec.name));
                let mut fetcher = fetcher;
                loop {
                    let result = fetcher.fetch(&file, &cancel, &mut |progress: Progress| {
                        let mut state = lock(&shared.fetch);
                        if state.generation == generation {
                            state.readiness = Readiness::Fetching {
                                done: progress.done,
                                total: progress.total,
                            };
                        }
                    });
                    let mut state = lock(&shared.fetch);
                    if state.generation != generation || shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    match result {
                        Ok(path) => {
                            log::info(LOG, &format!("fetch done model={}", spec.name));
                            state.readiness = Readiness::Ready(path);
                            return;
                        }
                        Err(FetchError::Cancelled) => return,
                        Err(error) => {
                            log::warn(
                                LOG,
                                &format!("fetch failed model={} error={}", spec.name, error),
                            );
                            state.readiness = Readiness::Failed(error.to_string());
                            // 検査値が合わない、取得元にファイルがない、といった失敗は、やり直しても
                            // 同じ結果になる。大きなファイルを取り直し続けないよう、ここでやめる
                            // (設定が変わるか、常駐アプリを起動し直せば、もう一度取得する)。
                            let permanent = match error {
                                FetchError::ChecksumMismatch { .. } => true,
                                FetchError::Http(code) => {
                                    (400..500).contains(&code) && code != 408 && code != 429
                                }
                                _ => false,
                            };
                            if permanent {
                                return;
                            }
                        }
                    }
                    drop(state);
                    // 少し待ってやり直す。取得した分は残っていて、続きから再開する。
                    let waited = Instant::now();
                    while waited.elapsed() < retry_interval {
                        if cancel.load(Ordering::Relaxed) || shared.stop.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(retry_interval.min(Duration::from_millis(200)));
                    }
                    fetcher = Fetcher::new(models_dir.clone(), BoxedTransport(transports()));
                }
            });
        if let Err(error) = spawned {
            let mut state = lock(&self.shared.fetch);
            if state.generation == generation {
                state.readiness =
                    Readiness::Failed(format!("Could not start the download thread: {}", error));
            }
        }
    }

    /// 整形し、まとまりごとの結果を返す。[`LlmFormatter::format`] の中身である。
    ///
    /// 言語モデルの用意がないときは「用意なし」のエラーを返す。用意があれば、まとまりごとの
    /// 結果を返す(検査で捨てたまとまり、時間切れのまとまりも、規則整形までの文字列で入る)。
    pub fn format_report(
        &mut self,
        text: &str,
        dictionary: &UserDictionary,
    ) -> Result<FormatReport, LayerError> {
        let (spec, path) = {
            let state = lock(&self.shared.fetch);
            let not_ready =
                |message: String| LayerError::new(Component::Llm, ErrorKind::NotReady, message);
            match (&state.readiness, state.model) {
                (Readiness::Ready(path), Some(spec)) => (spec, path.clone()),
                (Readiness::Fetching { done, total }, _) => {
                    let percent = match total {
                        Some(total) if *total > 0 => format!("{}%", done * 100 / total),
                        _ => format!("{} MB", done / 1_000_000),
                    };
                    return Err(not_ready(format!(
                        "Downloading the language model ({})",
                        percent
                    )));
                }
                (Readiness::Failed(message), _) => {
                    return Err(not_ready(format!(
                        "The language model is not downloaded: {}",
                        message
                    )))
                }
                (Readiness::UnknownModel(name), _) => {
                    return Err(not_ready(format!(
                        "Language model \"{}\" is not available. Available names: {}",
                        name,
                        catalog::names()
                    )))
                }
                _ => {
                    return Err(not_ready(
                        "LLM formatting has not received its settings yet".to_string(),
                    ))
                }
            }
        };

        let mut slot = lock(&self.shared.slot);
        let mut load = None;
        if slot.engine.is_none() || slot.model != Some(spec.name) {
            slot.engine = None;
            let started = Instant::now();
            let engine = self.loader.load(&path, spec).map_err(|message| {
                log::error(LOG, &format!("model load failed model={}", spec.name));
                LayerError::new(Component::Llm, ErrorKind::Internal, message)
            })?;
            slot.engine = Some(engine);
            slot.model = Some(spec.name);
            load = Some(started.elapsed());
            remember_loaded(&self.shared);
            log::info(
                LOG,
                &format!(
                    "model loaded model={} ms={}",
                    spec.name,
                    started.elapsed().as_millis()
                ),
            );
        }
        let engine = slot.engine.as_mut().expect("just loaded");

        let started = Instant::now();
        let deadline = started + (self.options.time_limit)(text.chars().count());
        // 段落と箇条書きに分けてよいかは、まとまりではなく発話の全体の長さで決める。
        let layout = check::allows_layout(text);
        let mut chunks = Vec::new();
        // それまでにつないだ文字列(後ろの空白なし)と、前のまとまりの入力の後ろの空白。
        let mut joined = String::new();
        let mut pending_trailing = "";
        for chunk in split::chunks(text) {
            let (body, trailing) = split::split_trailing_space(chunk);
            let chunk_started = Instant::now();
            // 長い発話では、直前のかたまり(段落か箇条書き)を、このまとまりと一緒に整え直す。
            // 見直す範囲はそこまでで、それより前は整え直さない。
            let carry = if layout && !body.is_empty() {
                split::carry_start(&joined)
            } else {
                None
            };
            let carried = carry.map(|start| &joined[start..]).unwrap_or("");
            let window = if carried.is_empty() {
                body.to_string()
            } else {
                let separator = split::separator(&joined, body, pending_trailing, layout);
                format!("{}{}{}", carried, separator, body)
            };
            let mut result = ChunkResult {
                input: window.clone(),
                model_output: None,
                text: body.to_string(),
                outcome: ChunkOutcome::TimedOut,
                carried: 0,
                elapsed: Duration::ZERO,
            };
            if body.is_empty() {
                result.outcome = ChunkOutcome::Formatted;
            } else if chunk_started < deadline {
                let request = prompt::build_request_with_layout(&window, dictionary, layout);
                match engine.generate(&request, deadline) {
                    Ok(raw) => {
                        let output = prompt::extract_output(&raw);
                        match check::check_with_layout(&window, &output, dictionary, layout) {
                            Ok(()) => {
                                result.text = output.clone();
                                result.outcome = ChunkOutcome::Formatted;
                                result.carried = carried.chars().count();
                            }
                            Err(reason) => result.outcome = ChunkOutcome::Rejected(reason),
                        }
                        result.model_output = Some(output);
                    }
                    Err(EngineError::Timeout) => result.outcome = ChunkOutcome::TimedOut,
                    Err(EngineError::TooLong) => {
                        log::warn(LOG, "chunk skipped reason=too_long");
                        result.outcome = ChunkOutcome::Failed;
                    }
                    Err(EngineError::Failed(message)) => {
                        log::warn(LOG, &format!("inference failed error={}", message));
                        result.outcome = ChunkOutcome::Failed;
                    }
                }
            }
            if result.carried > 0 {
                // 整え直した直前のかたまりを、言語モデルの出力で置き換える。
                joined.truncate(carry.expect("carried"));
                joined.push_str(&result.text);
            } else {
                // 前のまとまりまでをつないだ文字列を見て区切りを決める(段落がまとまりを
                // いくつもまたいで長くなるのを止めるため)。
                let separator = split::separator(&joined, &result.text, pending_trailing, layout);
                joined.push_str(&separator);
                joined.push_str(&result.text);
            }
            pending_trailing = trailing;
            result.elapsed = chunk_started.elapsed();
            chunks.push(result);
        }
        joined.push_str(pending_trailing);
        slot.last_used = Instant::now();
        drop(slot);
        self.shared.wake.notify_all();

        let report = FormatReport {
            text: joined,
            chunks,
            load,
        };
        log::info(
            LOG,
            &format!(
                "format chars={} chunks={} formatted={} rejected={} timed_out={} failed={} ms={}",
                text.chars().count(),
                report.chunks.len(),
                report.count(|outcome| matches!(outcome, ChunkOutcome::Formatted)),
                report.count(|outcome| matches!(outcome, ChunkOutcome::Rejected(_))),
                report.count(|outcome| matches!(outcome, ChunkOutcome::TimedOut)),
                report.count(|outcome| matches!(outcome, ChunkOutcome::Failed)),
                started.elapsed().as_millis()
            ),
        );
        for chunk in &report.chunks {
            if let ChunkOutcome::Rejected(reason) = chunk.outcome {
                log::warn(LOG, &format!("chunk rejected reason={}", reason.as_str()));
            }
        }
        Ok(report)
    }
}

impl LlmFormatter for LocalLlm {
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        let name = config.llm.local_model.as_str();
        let Some(spec) = (self.options.find_model)(name) else {
            let mut state = lock(&self.shared.fetch);
            state.cancel.store(true, Ordering::Relaxed);
            state.generation += 1;
            state.model = None;
            state.readiness = Readiness::UnknownModel(name.to_string());
            drop(state);
            self.unload();
            return Err(LayerError::new(
                Component::Llm,
                ErrorKind::InvalidConfig,
                format!(
                    "Language model \"{}\" is not available. Available names: {}",
                    name,
                    catalog::names()
                ),
            ));
        };
        let unchanged = {
            let state = lock(&self.shared.fetch);
            state.model.map(|model| model.name) == Some(spec.name)
        };
        if unchanged {
            // 同じ言語モデル。取得も読み込みも、そのまま続ける。
            return Ok(());
        }
        self.unload();
        self.start_fetch(spec);
        Ok(())
    }

    /// まとまりが 1 つでも言語モデルの出力を使えたら、つなぎ直した文字列を返す。整えられ
    /// なかったまとまりがあれば、その数と最初の理由を [`LlmFormatter::take_warning`] に残す。
    ///
    /// 1 つも使えなかったときは、短い発話では最初のまとまりの理由でエラーを返す(制御部が
    /// 規則整形までの結果を貼り付ける)。長い発話(段落と箇条書きに分ける発話)では、まとまりの
    /// 境で段落に分けた規則整形までの文字列を返し、理由を知らせに残す。
    fn format(
        &mut self,
        text: &FormattedText,
        dictionary: &UserDictionary,
    ) -> Result<FormattedText, LayerError> {
        self.warning = None;
        let report = self.format_report(text.as_str(), dictionary)?;
        let total = report.chunks.len();
        let skipped: Vec<&ChunkResult> = report
            .chunks
            .iter()
            .filter(|chunk| chunk.outcome != ChunkOutcome::Formatted)
            .collect();
        let Some(first) = skipped.first() else {
            return Ok(FormattedText::new(report.text()));
        };
        let (kind, reason) = match first.outcome {
            ChunkOutcome::Rejected(reason) => (
                ErrorKind::Rejected,
                format!("it failed the meaning check ({})", reason.as_str()),
            ),
            ChunkOutcome::TimedOut => (ErrorKind::Timeout, "time limit reached".to_string()),
            _ => (ErrorKind::Internal, "inference failed".to_string()),
        };
        if skipped.len() == total && !check::allows_layout(text.as_str()) {
            let message = match first.outcome {
                ChunkOutcome::Rejected(reason) => format!(
                    "Discarded the language model output: it failed the meaning check ({})",
                    reason.as_str()
                ),
                ChunkOutcome::TimedOut => {
                    "LLM formatting did not finish within the time limit".to_string()
                }
                _ => "Language model inference failed".to_string(),
            };
            return Err(LayerError::new(Component::Llm, kind, message));
        }
        let message = if skipped.len() == total {
            format!(
                "LLM formatting skipped; pasted with rule-based punctuation only: {}",
                reason
            )
        } else {
            format!(
                "LLM formatting skipped {} of {} parts: {}",
                skipped.len(),
                total,
                reason
            )
        };
        self.warning = Some(LayerError::new(Component::Llm, kind, message));
        Ok(FormattedText::new(report.text()))
    }

    fn take_warning(&mut self) -> Option<LayerError> {
        self.warning.take()
    }
}

impl Drop for LocalLlm {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        lock(&self.shared.fetch)
            .cancel
            .store(true, Ordering::Relaxed);
        // 言語モデルを手放す。見張りのスレッドが合図を待ち始める前に起こして取りこぼさないよう、
        // 鍵を取ってから起こす。
        let mut slot = lock(&self.shared.slot);
        slot.engine = None;
        slot.model = None;
        drop(slot);
        self.shared.wake.notify_all();
    }
}

/// 最後の整形から `idle` が過ぎたら言語モデルを手放すスレッドを作る。
fn spawn_idle_watcher(shared: Arc<Shared>, idle: Duration) {
    let spawned = thread::Builder::new()
        .name("fluo-llm-idle".to_string())
        .spawn(move || {
            let mut slot = lock(&shared.slot);
            loop {
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                if slot.engine.is_none() {
                    // 読み込まれるまで待つ。
                    slot = shared
                        .wake
                        .wait(slot)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    continue;
                }
                let unused = slot.last_used.elapsed();
                if unused >= idle {
                    slot.engine = None;
                    slot.model = None;
                    log::info(LOG, "model unloaded reason=idle");
                    continue;
                }
                slot = shared
                    .wake
                    .wait_timeout(slot, idle - unused)
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .0;
            }
        });
    if spawned.is_err() {
        log::warn(LOG, "idle watcher not started");
    }
}
