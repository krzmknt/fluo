//! 層のテスト。取得元と音声認識モデルの推論は代役に差し替える(通信も GPU も使わない)。

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fluo_core::{Abort, Component, Config, ErrorKind, Place, Transcriber, Utterance};
use fluo_models::{sha256_hex, Download, FetchError, ModelFile, Transport};

use crate::engine::{Engine, EngineLoader};
use crate::filter::Segment;
use crate::local::{Deps, LocalTranscriber, ModelSpec, Preparation, Resolver};

const WAIT: Duration = Duration::from_secs(10);

/// 代役のモデルのファイルの中身。先頭の 1 行が、代役の推論が返す文字列になる。
fn model_bytes(reply: &str) -> Vec<u8> {
    format!("FAKE-MODEL\n{}\n", reply).into_bytes()
}

fn spec(id: &str, bytes: &[u8]) -> ModelSpec {
    ModelSpec {
        id: id.to_string(),
        file: ModelFile {
            name: format!("{}.bin", id),
            url: format!("https://example.invalid/{}.bin", id),
            sha256: sha256_hex(bytes),
            size: Some(bytes.len() as u64),
        },
    }
}

/// 取得元の代役。
#[derive(Default)]
struct FakeTransport {
    /// 取得元の場所ごとの中身。
    files: Mutex<Vec<(String, Vec<u8>)>>,
    /// 次の取得を、この回数だけ通信の失敗にする。
    failures: AtomicUsize,
    /// 取得を頼まれた回数。
    opened: AtomicUsize,
    /// あれば、取得のたびに、ここから合図が届くまで中身を送らない。
    gate: Mutex<Option<mpsc::Receiver<()>>>,
}

impl FakeTransport {
    fn serve(&self, spec: &ModelSpec, bytes: &[u8]) {
        self.files
            .lock()
            .unwrap()
            .push((spec.file.url.clone(), bytes.to_vec()));
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }
}

impl Transport for FakeTransport {
    fn open(&self, url: &str, offset: u64) -> Result<Download, FetchError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let mut remaining = self.failures.load(Ordering::SeqCst);
        while remaining > 0 {
            match self.failures.compare_exchange(
                remaining,
                remaining - 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Err(FetchError::Network("つながらない".to_string())),
                Err(now) => remaining = now,
            }
        }
        let files = self.files.lock().unwrap();
        let data = files
            .iter()
            .find(|(known, _)| known == url)
            .map(|(_, data)| data.clone())
            .ok_or(FetchError::Http(404))?;
        let start = (offset as usize).min(data.len());
        let gate = self.gate.lock().unwrap().take();
        Ok(Download {
            offset: start as u64,
            total: Some(data.len() as u64),
            body: Box::new(GatedReader {
                data: io::Cursor::new(data[start..].to_vec()),
                gate,
            }),
        })
    }
}

/// 合図が届くまで読み出しを待たせる読み口。
struct GatedReader {
    data: io::Cursor<Vec<u8>>,
    gate: Option<mpsc::Receiver<()>>,
}

impl Read for GatedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if let Some(gate) = self.gate.take() {
            let _ = gate.recv();
        }
        self.data.read(buffer)
    }
}

/// 代役の推論が受け取ったものの記録。
#[derive(Default)]
struct Calls {
    /// 読み込んだファイルの名前。
    loaded: Mutex<Vec<String>>,
    /// 推論のたびの、発話の標本数と手がかり。
    transcribed: Mutex<Vec<(usize, Option<String>)>>,
    /// いま読み込まれている音声認識モデルの数。
    alive: AtomicUsize,
    /// あれば、次の推論の途中でこの合図を立てる。
    raise_during: Mutex<Option<Abort>>,
}

/// 読み込む口の代役。先頭の行が `FAKE-MODEL` のファイルだけを読み込める。
struct FakeLoader {
    calls: Arc<Calls>,
    /// 推論が返す区間。`None` なら、ファイルの 2 行目を 1 区間として返す。
    segments: Mutex<Option<Vec<Segment>>>,
    /// 推論を失敗させるか。
    fail_inference: bool,
}

impl FakeLoader {
    fn new(calls: Arc<Calls>) -> Self {
        FakeLoader {
            calls,
            segments: Mutex::new(None),
            fail_inference: false,
        }
    }
}

impl EngineLoader for FakeLoader {
    fn load(&self, path: &Path) -> Result<Box<dyn Engine>, String> {
        let contents = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut lines = contents.lines();
        if lines.next() != Some("FAKE-MODEL") {
            return Err("形式が違う".to_string());
        }
        let reply = lines.next().unwrap_or("").to_string();
        self.calls
            .loaded
            .lock()
            .unwrap()
            .push(path.file_name().unwrap().to_string_lossy().into_owned());
        self.calls.alive.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeEngine {
            calls: self.calls.clone(),
            segments: self
                .segments
                .lock()
                .unwrap()
                .clone()
                .unwrap_or(vec![Segment {
                    text: reply,
                    no_speech_prob: 0.0,
                    confidence: 1.0,
                }]),
            fail: self.fail_inference,
        }))
    }
}

struct FakeEngine {
    calls: Arc<Calls>,
    segments: Vec<Segment>,
    fail: bool,
}

impl Engine for FakeEngine {
    fn transcribe(
        &mut self,
        samples: &[f32],
        prompt: Option<&str>,
        abort: &AtomicBool,
    ) -> Result<Vec<Segment>, String> {
        self.calls
            .transcribed
            .lock()
            .unwrap()
            .push((samples.len(), prompt.map(str::to_string)));
        // 推論の途中で外から合図が立ったものとして扱う。
        if let Some(raise) = self.calls.raise_during.lock().unwrap().take() {
            raise.raise();
        }
        if abort.load(Ordering::SeqCst) {
            return Err("止めた".to_string());
        }
        if self.fail {
            return Err("計算できない".to_string());
        }
        Ok(self.segments.clone())
    }

    fn count_tokens(&self, text: &str) -> usize {
        text.chars().count()
    }
}

impl Drop for FakeEngine {
    fn drop(&mut self) {
        self.calls.alive.fetch_sub(1, Ordering::SeqCst);
    }
}

/// テストの舞台。モデル「alpha」と「beta」が選べる。
struct Stage {
    dir: tempfile::TempDir,
    transport: Arc<FakeTransport>,
    calls: Arc<Calls>,
    alpha: ModelSpec,
    beta: ModelSpec,
}

impl Stage {
    fn new() -> Stage {
        let alpha_bytes = model_bytes("アルファの結果。");
        let beta_bytes = model_bytes("ベータの結果。");
        let stage = Stage {
            dir: tempfile::tempdir().unwrap(),
            transport: Arc::new(FakeTransport::default()),
            calls: Arc::new(Calls::default()),
            alpha: spec("alpha", &alpha_bytes),
            beta: spec("beta", &beta_bytes),
        };
        stage.transport.serve(&stage.alpha, &alpha_bytes);
        stage.transport.serve(&stage.beta, &beta_bytes);
        stage
    }

    fn transcriber(&self) -> LocalTranscriber {
        self.transcriber_with(FakeLoader::new(self.calls.clone()))
    }

    fn transcriber_with(&self, loader: FakeLoader) -> LocalTranscriber {
        let (alpha, beta) = (self.alpha.clone(), self.beta.clone());
        let resolver: Resolver = Arc::new(move |name: &str| match name {
            // 設定の既定の名前は alpha を指す。
            "alpha" | "large-v3-turbo" => Ok(alpha.clone()),
            "beta" => Ok(beta.clone()),
            other => Err(format!("\"{}\" は使えない", other)),
        });
        LocalTranscriber::with_deps(Deps {
            models_dir: self.dir.path().join("models"),
            transport: self.transport.clone(),
            loader: Arc::new(loader),
            resolver,
        })
    }

    fn model_path(&self, spec: &ModelSpec) -> std::path::PathBuf {
        self.dir.path().join("models").join(&spec.file.name)
    }

    fn place(&self, spec: &ModelSpec, bytes: &[u8]) {
        std::fs::create_dir_all(self.dir.path().join("models")).unwrap();
        std::fs::write(self.model_path(spec), bytes).unwrap();
    }
}

fn config(model: &str, place: Place) -> Config {
    let mut config = Config::default();
    config.asr.local_model = model.to_string();
    config.asr.place = place;
    config
}

/// ローカル実行の設定を渡し、用意が終わる(読み込みを終える、または失敗する)まで待つ。
fn prepare(transcriber: &mut LocalTranscriber, model: &str) {
    transcriber.configure(&config(model, Place::Local)).unwrap();
    transcriber.wait_until_prepared(WAIT);
}

fn utterance() -> Utterance {
    Utterance::new(vec![0.1; 16_000])
}

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

#[test]
fn create_keeps_its_shape_and_does_not_prepare_before_configure() {
    let dir = tempfile::tempdir().unwrap();
    let transcriber = LocalTranscriber::new(&fluo_core::Paths::under(dir.path()));
    assert_eq!(transcriber.preparation(), Preparation::Idle);
    let _boxed: Box<dyn Transcriber> = crate::create(&fluo_core::Paths::under(dir.path()));
    assert!(!dir.path().join("data").exists());
}

#[test]
fn configure_fetches_and_loads_then_transcribes() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();

    prepare(&mut transcriber, "alpha");
    assert_eq!(transcriber.wait_until_prepared(WAIT), Preparation::Ready);
    assert!(stage.model_path(&stage.alpha).is_file());

    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
    assert_eq!(
        *stage.calls.transcribed.lock().unwrap(),
        vec![(16_000, None)]
    );
}

#[test]
fn the_model_stays_loaded_between_utterances() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();
    prepare(&mut transcriber, "alpha");

    for _ in 0..3 {
        transcriber.transcribe(&utterance(), &[]).unwrap();
    }
    // 設定が読み直されても(名前が同じなら)読み込み直さない。
    prepare(&mut transcriber, "alpha");
    transcriber.transcribe(&utterance(), &[]).unwrap();

    assert_eq!(*stage.calls.loaded.lock().unwrap(), vec!["alpha.bin"]);
    assert_eq!(stage.calls.alive.load(Ordering::SeqCst), 1);
    assert_eq!(stage.transport.opened(), 1);
}

#[test]
fn a_file_already_in_place_is_loaded_without_network() {
    let stage = Stage::new();
    stage.place(&stage.alpha, &model_bytes("アルファの結果。"));
    let mut transcriber = stage.transcriber();

    prepare(&mut transcriber, "alpha");
    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();

    assert_eq!(raw.as_str(), "アルファの結果。");
    assert_eq!(stage.transport.opened(), 0);
}

#[test]
fn hints_are_passed_as_a_prompt() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();
    prepare(&mut transcriber, "alpha");

    transcriber
        .transcribe(&utterance(), &strings(&["Fluo", "Kubernetes"]))
        .unwrap();
    transcriber.transcribe(&utterance(), &[]).unwrap();
    transcriber
        .transcribe(&utterance(), &strings(&["東京"]))
        .unwrap();

    let prompts: Vec<Option<String>> = stage
        .calls
        .transcribed
        .lock()
        .unwrap()
        .iter()
        .map(|(_, prompt)| prompt.clone())
        .collect();
    assert_eq!(
        prompts,
        vec![
            Some("Fluo、Kubernetes。".to_string()),
            None,
            Some("東京。".to_string())
        ]
    );
}

#[test]
fn unknown_model_name_is_an_invalid_config_and_keeps_the_current_model() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();
    prepare(&mut transcriber, "alpha");
    transcriber.transcribe(&utterance(), &[]).unwrap();

    let error = transcriber
        .configure(&config("gamma", Place::Local))
        .unwrap_err();
    assert_eq!(error.component, Component::Asr);
    assert_eq!(error.kind, ErrorKind::InvalidConfig);
    assert!(error.message.contains("gamma"));

    // 直前の音声認識モデルのまま動く。
    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
}

#[test]
fn changing_the_model_releases_the_old_one_and_loads_the_new_one() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();
    prepare(&mut transcriber, "alpha");
    assert_eq!(
        transcriber.transcribe(&utterance(), &[]).unwrap().as_str(),
        "アルファの結果。"
    );

    prepare(&mut transcriber, "beta");
    assert_eq!(
        transcriber.transcribe(&utterance(), &[]).unwrap().as_str(),
        "ベータの結果。"
    );

    assert_eq!(
        *stage.calls.loaded.lock().unwrap(),
        vec!["alpha.bin", "beta.bin"]
    );
    assert_eq!(stage.calls.alive.load(Ordering::SeqCst), 1);
}

#[test]
fn does_nothing_on_configure_when_the_place_is_cloud_but_prepares_on_demand() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();

    transcriber
        .configure(&config("alpha", Place::Cloud))
        .unwrap();
    assert_eq!(transcriber.preparation(), Preparation::Idle);
    assert_eq!(stage.transport.opened(), 0);

    // クラウド実行の失敗のやり直しとして呼ばれた。取得が要るので、まず「用意なし」を返す。
    let first = transcriber.transcribe(&utterance(), &[]);
    if let Err(error) = &first {
        assert_eq!(error.kind, ErrorKind::NotReady);
    }
    assert_eq!(transcriber.wait_until_prepared(WAIT), Preparation::Ready);
    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
}

#[test]
fn transcribe_before_configure_uses_the_default_model() {
    let stage = Stage::new();
    stage.place(&stage.alpha, &model_bytes("アルファの結果。"));
    let mut transcriber = stage.transcriber();

    // ファイルが置いてあれば、読み込みを待って書き起こす。
    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
}

#[test]
fn reports_not_ready_with_progress_while_fetching() {
    let stage = Stage::new();
    let (open_gate, gate) = mpsc::channel();
    *stage.transport.gate.lock().unwrap() = Some(gate);
    let mut transcriber = stage.transcriber();

    transcriber
        .configure(&config("alpha", Place::Local))
        .unwrap();
    let error = transcriber.transcribe(&utterance(), &[]).unwrap_err();
    assert_eq!(error.component, Component::Asr);
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert!(
        error
            .message
            .contains("Downloading the speech recognition model"),
        "{}",
        error.message
    );
    assert!(matches!(
        transcriber.preparation(),
        Preparation::Fetching { .. }
    ));
    assert!(stage.calls.transcribed.lock().unwrap().is_empty());

    open_gate.send(()).unwrap();
    assert_eq!(transcriber.wait_until_prepared(WAIT), Preparation::Ready);
    assert!(transcriber.transcribe(&utterance(), &[]).is_ok());
}

#[test]
fn a_network_failure_is_reported_and_retried_on_the_next_utterance() {
    let stage = Stage::new();
    stage.transport.failures.store(1, Ordering::SeqCst);
    let mut transcriber = stage.transcriber();

    prepare(&mut transcriber, "alpha");
    assert!(matches!(
        transcriber.wait_until_prepared(WAIT),
        Preparation::Failed(_)
    ));
    let error = transcriber.transcribe(&utterance(), &[]).unwrap_err();
    assert_eq!(error.component, Component::Asr);
    assert_eq!(error.kind, ErrorKind::Network);

    // 失敗を返した発話が、用意のやり直しを始めている。
    assert_eq!(transcriber.wait_until_prepared(WAIT), Preparation::Ready);
    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
}

#[test]
fn a_missing_source_is_an_error_not_a_crash() {
    let stage = Stage::new();
    stage.transport.files.lock().unwrap().clear();
    let mut transcriber = stage.transcriber();

    prepare(&mut transcriber, "alpha");
    assert!(matches!(
        transcriber.wait_until_prepared(WAIT),
        Preparation::Failed(_)
    ));
    let error = transcriber.transcribe(&utterance(), &[]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Network);
    assert!(!stage.model_path(&stage.alpha).exists());
}

#[test]
fn a_download_with_a_wrong_checksum_is_rejected_and_not_fetched_again_and_again() {
    let stage = Stage::new();
    // 取得元が、大きさは同じで中身の違うファイルを返す。
    let good = model_bytes("アルファの結果。");
    let mut bad = good.clone();
    let last = bad.len() - 2;
    bad[last] ^= 0x01;
    stage.transport.files.lock().unwrap().clear();
    stage.transport.serve(&stage.alpha, &bad);
    let mut transcriber = stage.transcriber();

    prepare(&mut transcriber, "alpha");
    assert!(matches!(
        transcriber.wait_until_prepared(WAIT),
        Preparation::Failed(_)
    ));
    for _ in 0..3 {
        let error = transcriber.transcribe(&utterance(), &[]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Internal);
        assert!(
            error.message.contains("Checksum mismatch"),
            "{}",
            error.message
        );
    }
    assert!(!stage.model_path(&stage.alpha).exists());
    assert!(stage.calls.loaded.lock().unwrap().is_empty());
    assert_eq!(stage.transport.opened(), 1);
}

#[test]
fn a_truncated_file_is_fetched_again() {
    let stage = Stage::new();
    stage.place(&stage.alpha, b"FAKE-MODEL\n");
    let mut transcriber = stage.transcriber();

    prepare(&mut transcriber, "alpha");
    assert_eq!(transcriber.wait_until_prepared(WAIT), Preparation::Ready);

    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
    assert_eq!(stage.transport.opened(), 1);
}

#[test]
fn a_broken_file_of_the_right_size_is_fetched_again() {
    let stage = Stage::new();
    let good = model_bytes("アルファの結果。");
    let broken = vec![b'x'; good.len()];
    stage.place(&stage.alpha, &broken);
    let mut transcriber = stage.transcriber();

    prepare(&mut transcriber, "alpha");
    assert_eq!(transcriber.wait_until_prepared(WAIT), Preparation::Ready);

    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
    assert_eq!(std::fs::read(stage.model_path(&stage.alpha)).unwrap(), good);
}

#[test]
fn a_file_that_cannot_be_loaded_is_an_error_not_a_crash() {
    let stage = Stage::new();
    // 検査値は合うが、読み込む口が受け付けない中身。
    let unreadable = b"NOT-A-MODEL\n".to_vec();
    let unreadable_spec = spec("alpha", &unreadable);
    stage.transport.files.lock().unwrap().clear();
    stage.transport.serve(&unreadable_spec, &unreadable);
    let resolver: Resolver = {
        let spec = unreadable_spec.clone();
        Arc::new(move |_name: &str| Ok(spec.clone()))
    };
    let mut transcriber = LocalTranscriber::with_deps(Deps {
        models_dir: stage.dir.path().join("models"),
        transport: stage.transport.clone(),
        loader: Arc::new(FakeLoader::new(stage.calls.clone())),
        resolver,
    });

    prepare(&mut transcriber, "alpha");
    assert!(matches!(
        transcriber.wait_until_prepared(WAIT),
        Preparation::Failed(_)
    ));
    for _ in 0..2 {
        let error = transcriber.transcribe(&utterance(), &[]).unwrap_err();
        assert_eq!(error.component, Component::Asr);
        assert_eq!(error.kind, ErrorKind::Internal);
        assert!(
            error.message.contains("Could not load"),
            "{}",
            error.message
        );
    }
    // 取得は 1 回だけ(検査値の合うファイルを取り直し続けない)。
    assert_eq!(stage.transport.opened(), 1);
}

#[test]
fn an_inference_failure_is_an_error_and_the_next_utterance_still_works() {
    let stage = Stage::new();
    let mut loader = FakeLoader::new(stage.calls.clone());
    loader.fail_inference = true;
    let mut transcriber = stage.transcriber_with(loader);
    prepare(&mut transcriber, "alpha");

    let error = transcriber.transcribe(&utterance(), &[]).unwrap_err();
    assert_eq!(error.component, Component::Asr);
    assert_eq!(error.kind, ErrorKind::Internal);
    assert!(transcriber.transcribe(&utterance(), &[]).is_err());
    assert_eq!(stage.calls.transcribed.lock().unwrap().len(), 2);
}

#[test]
fn boilerplate_from_silence_becomes_empty_raw_text() {
    let stage = Stage::new();
    let loader = FakeLoader::new(stage.calls.clone());
    *loader.segments.lock().unwrap() = Some(vec![Segment {
        text: "ご視聴ありがとうございました。".to_string(),
        no_speech_prob: 0.2,
        confidence: 0.94,
    }]);
    let mut transcriber = stage.transcriber_with(loader);
    prepare(&mut transcriber, "alpha");

    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert!(raw.is_blank());
}

#[test]
fn boilerplate_after_speech_is_removed() {
    let stage = Stage::new();
    let loader = FakeLoader::new(stage.calls.clone());
    *loader.segments.lock().unwrap() = Some(vec![
        Segment {
            text: "明日の会議は十時からです。".to_string(),
            no_speech_prob: 0.01,
            confidence: 0.98,
        },
        Segment {
            text: "ありがとうございました。".to_string(),
            no_speech_prob: 0.0,
            confidence: 0.3,
        },
    ]);
    let mut transcriber = stage.transcriber_with(loader);
    prepare(&mut transcriber, "alpha");

    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "明日の会議は十時からです。");
}

#[test]
fn an_empty_utterance_gives_empty_raw_text_without_preparing() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();

    let raw = transcriber
        .transcribe(&Utterance::new(Vec::new()), &[])
        .unwrap();

    assert!(raw.is_blank());
    assert_eq!(transcriber.preparation(), Preparation::Idle);
    assert_eq!(stage.transport.opened(), 0);
}

#[test]
fn errors_do_not_contain_the_raw_text() {
    let stage = Stage::new();
    let mut loader = FakeLoader::new(stage.calls.clone());
    loader.fail_inference = true;
    let mut transcriber = stage.transcriber_with(loader);
    prepare(&mut transcriber, "alpha");

    let error = transcriber
        .transcribe(&utterance(), &strings(&["ひみつの語"]))
        .unwrap_err();
    assert!(!error.message.contains("アルファの結果"));
    assert!(!error.message.contains("ひみつの語"));
}

#[test]
fn dropping_the_layer_stops_a_fetch_in_progress() {
    let stage = Stage::new();
    let (open_gate, gate) = mpsc::channel();
    *stage.transport.gate.lock().unwrap() = Some(gate);
    let mut transcriber = stage.transcriber();
    transcriber
        .configure(&config("alpha", Place::Local))
        .unwrap();
    // 取得が始まるのを待つ。
    let deadline = std::time::Instant::now() + WAIT;
    while stage.transport.opened() == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }

    drop(transcriber);
    open_gate.send(()).unwrap();

    // 止めた取得は、取得を終えたファイルを置かない。
    let deadline = std::time::Instant::now() + Duration::from_millis(300);
    while std::time::Instant::now() < deadline {
        assert!(!stage.model_path(&stage.alpha).exists());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(stage.calls.loaded.lock().unwrap().is_empty());
}

#[test]
fn partial_transcribes_only_the_last_29_seconds() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();
    prepare(&mut transcriber, "alpha");
    assert!(transcriber.partial_available());

    let long = Utterance::new(vec![0.1; 40 * 16_000]);
    let raw = transcriber
        .transcribe_partial(&long, &strings(&["Fluo"]), &Abort::new())
        .unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
    assert_eq!(
        *stage.calls.transcribed.lock().unwrap(),
        vec![(29 * 16_000, Some("Fluo。".to_string()))]
    );
}

#[test]
fn partial_stops_when_the_abort_is_raised() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();
    prepare(&mut transcriber, "alpha");

    // 立っていれば、推論を呼ばずに止める。
    let abort = Abort::new();
    abort.raise();
    let error = transcriber
        .transcribe_partial(&utterance(), &[], &abort)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Cancelled);
    assert!(stage.calls.transcribed.lock().unwrap().is_empty());

    // 推論の途中で立てば、推論を止めて「止めた」を返す。
    let abort = Abort::new();
    *stage.calls.raise_during.lock().unwrap() = Some(abort.clone());
    let error = transcriber
        .transcribe_partial(&utterance(), &[], &abort)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Cancelled);

    // 録音を終えた後の音声認識は、合図に関わらず走る。
    let raw = transcriber.transcribe(&utterance(), &[]).unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
}

#[test]
fn partial_does_not_wait_or_fetch() {
    let stage = Stage::new();
    let mut transcriber = stage.transcriber();
    // ファイルがなく、クラウド実行: 途中の音声認識はできず、取得も始めない。
    transcriber
        .configure(&config("alpha", Place::Cloud))
        .unwrap();
    assert!(!transcriber.partial_available());
    let error = transcriber
        .transcribe_partial(&utterance(), &[], &Abort::new())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert_eq!(stage.transport.opened(), 0);
    assert_eq!(transcriber.preparation(), Preparation::Idle);
}

#[test]
fn cloud_place_loads_a_local_model_in_place_for_partials() {
    let stage = Stage::new();
    stage.place(&stage.alpha, &model_bytes("アルファの結果。"));
    let mut transcriber = stage.transcriber();

    transcriber
        .configure(&config("alpha", Place::Cloud))
        .unwrap();
    assert!(transcriber.partial_available());
    assert_eq!(transcriber.wait_until_prepared(WAIT), Preparation::Ready);
    let raw = transcriber
        .transcribe_partial(&utterance(), &[], &Abort::new())
        .unwrap();
    assert_eq!(raw.as_str(), "アルファの結果。");
    assert_eq!(stage.transport.opened(), 0);
}

#[test]
fn cloud_place_with_the_preview_off_does_not_load() {
    let stage = Stage::new();
    stage.place(&stage.alpha, &model_bytes("アルファの結果。"));
    let mut transcriber = stage.transcriber();
    let mut config = config("alpha", Place::Cloud);
    config.preview.enabled = false;
    transcriber.configure(&config).unwrap();
    assert_eq!(transcriber.preparation(), Preparation::Idle);
}
