//! 層の本体のテスト。言語モデルも通信も使わず、推論と取得元を代役に差し替える。

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use fluo_core::{
    Component, Config, DictionaryEntry, ErrorKind, FormattedText, LlmFormatter, Paths,
    UserDictionary,
};
use fluo_models::{sha256_hex, Download, FetchError, Transport};

use crate::catalog::{ChatFormat, ModelSpec};
use crate::engine::{Engine, EngineError, EngineLoader};
use crate::local::{time_limit, ChunkOutcome, LocalLlm, Options, TransportFactory};
use crate::prompt::{FormatRequest, CLOSE_TAG, OPEN_TAG};
use crate::RejectReason;

const MODEL_DATA: &[u8] = b"fake language model file for tests, not a real gguf";

/// テスト用の言語モデル。検査値は `MODEL_DATA` のものである。
fn test_model(name: &str) -> Option<&'static ModelSpec> {
    static FIRST: OnceLock<ModelSpec> = OnceLock::new();
    static SECOND: OnceLock<ModelSpec> = OnceLock::new();
    let make = |name: &'static str, file_name: &'static str| ModelSpec {
        name,
        title: "テスト用",
        license: "MIT",
        source: "テスト",
        chat_format: ChatFormat::ChatMlNoThink,
        file_name,
        url: "https://example.invalid/model.gguf",
        sha256: Box::leak(sha256_hex(MODEL_DATA).into_boxed_str()),
        size: MODEL_DATA.len() as u64,
    };
    static BROKEN: OnceLock<ModelSpec> = OnceLock::new();
    match name {
        // 取得元の中身と検査値が合わない言語モデル。
        "broken-model" => Some(BROKEN.get_or_init(|| ModelSpec {
            sha256: Box::leak(sha256_hex(b"something else").into_boxed_str()),
            ..make("broken-model", "broken-model.gguf")
        })),
        "test-model" => Some(FIRST.get_or_init(|| make("test-model", "test-model.gguf"))),
        "other-model" => Some(SECOND.get_or_init(|| make("other-model", "other-model.gguf"))),
        _ => None,
    }
}

/// 取得元の代役。
#[derive(Clone)]
struct FakeSource {
    /// 通信に失敗させる。
    fail: Arc<AtomicBool>,
    /// 半分を送ったところで、これが `true` になるまで止まる。
    release: Arc<AtomicBool>,
    /// 取得を頼まれた回数。
    opens: Arc<AtomicUsize>,
}

impl FakeSource {
    fn new() -> Self {
        FakeSource {
            fail: Arc::new(AtomicBool::new(false)),
            release: Arc::new(AtomicBool::new(true)),
            opens: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn factory(&self) -> TransportFactory {
        let source = self.clone();
        Arc::new(move || Box::new(source.clone()) as Box<dyn Transport + Send>)
    }
}

impl Transport for FakeSource {
    fn open(&self, _url: &str, offset: u64) -> Result<Download, FetchError> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        if self.fail.load(Ordering::SeqCst) {
            return Err(FetchError::Network("つながらない".to_string()));
        }
        Ok(Download {
            offset,
            total: Some(MODEL_DATA.len() as u64),
            body: Box::new(GatedReader {
                data: MODEL_DATA[offset as usize..].to_vec(),
                position: 0,
                release: Arc::clone(&self.release),
            }),
        })
    }
}

struct GatedReader {
    data: Vec<u8>,
    position: usize,
    release: Arc<AtomicBool>,
}

impl Read for GatedReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let half = self.data.len() / 2;
        if self.position >= half {
            while !self.release.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(2));
            }
        }
        let limit = if self.position < half {
            half
        } else {
            self.data.len()
        };
        let count = buffer.len().min(limit - self.position);
        buffer[..count].copy_from_slice(&self.data[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }
}

type Reply = Arc<dyn Fn(&FormatRequest, Instant) -> Result<String, EngineError> + Send + Sync>;

/// 推論の代役。
struct FakeLoader {
    reply: Reply,
    loads: AtomicUsize,
    unloads: Arc<AtomicUsize>,
    /// 受け取った整形プロンプト(指示)。
    systems: Arc<Mutex<Vec<String>>>,
}

impl FakeLoader {
    fn new(reply: Reply) -> Arc<Self> {
        Arc::new(FakeLoader {
            reply,
            loads: AtomicUsize::new(0),
            unloads: Arc::new(AtomicUsize::new(0)),
            systems: Arc::new(Mutex::new(Vec::new())),
        })
    }

    fn loads(&self) -> usize {
        self.loads.load(Ordering::SeqCst)
    }

    fn unloads(&self) -> usize {
        self.unloads.load(Ordering::SeqCst)
    }
}

impl EngineLoader for FakeLoader {
    fn load(&self, path: &Path, _spec: &ModelSpec) -> Result<Box<dyn Engine>, String> {
        assert!(path.is_file(), "取得を終えたファイルだけを読み込む");
        self.loads.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(FakeEngine {
            reply: Arc::clone(&self.reply),
            unloads: Arc::clone(&self.unloads),
            systems: Arc::clone(&self.systems),
        }))
    }
}

struct FakeEngine {
    reply: Reply,
    unloads: Arc<AtomicUsize>,
    systems: Arc<Mutex<Vec<String>>>,
}

impl Engine for FakeEngine {
    fn generate(
        &mut self,
        request: &FormatRequest,
        deadline: Instant,
    ) -> Result<String, EngineError> {
        self.systems.lock().unwrap().push(request.system.clone());
        (self.reply)(request, deadline)
    }
}

impl Drop for FakeEngine {
    fn drop(&mut self) {
        self.unloads.fetch_add(1, Ordering::SeqCst);
    }
}

/// 目印の中の文字列。
fn body(request: &FormatRequest) -> String {
    request
        .user
        .replace(OPEN_TAG, "")
        .replace(CLOSE_TAG, "")
        .trim()
        .to_string()
}

/// 「えーと」を除いて返す、行儀のよい言語モデル。
fn polite() -> Reply {
    Arc::new(|request, _| Ok(body(request).replace("えーと", "")))
}

struct Fixture {
    _dir: tempfile::TempDir,
    paths: Paths,
    source: FakeSource,
    loader: Arc<FakeLoader>,
    llm: LocalLlm,
}

fn fixture_with(reply: Reply, options: Options, model_present: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    if model_present {
        std::fs::create_dir_all(paths.models_dir()).unwrap();
        std::fs::write(paths.models_dir().join("test-model.gguf"), MODEL_DATA).unwrap();
    }
    let source = FakeSource::new();
    let loader = FakeLoader::new(reply);
    let llm = LocalLlm::with_parts(
        paths.models_dir(),
        source.factory(),
        Arc::clone(&loader) as Arc<dyn EngineLoader>,
        options,
    );
    Fixture {
        _dir: dir,
        paths,
        source,
        loader,
        llm,
    }
}

fn options() -> Options {
    Options {
        retry_interval: Duration::from_millis(20),
        fetch_delay: Duration::ZERO,
        find_model: test_model,
        ..Options::default()
    }
}

fn config(model: &str) -> Config {
    let mut config = Config::default();
    config.llm.local_model = model.to_string();
    config
}

fn text(value: &str) -> FormattedText {
    FormattedText::new(value)
}

fn none() -> UserDictionary {
    UserDictionary::default()
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "待っても起きない: {}",
            what
        );
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn create_does_nothing_slow_and_reports_not_ready_before_configure() {
    let dir = tempfile::tempdir().unwrap();
    let mut llm = crate::create(&Paths::under(dir.path()));
    let error = llm.format(&text("テスト"), &none()).unwrap_err();
    assert_eq!(error.component, Component::Llm);
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert!(!dir.path().join("data").exists());
}

#[test]
fn reports_not_ready_while_the_model_file_is_missing() {
    let mut f = fixture_with(polite(), options(), false);
    f.source.fail.store(true, Ordering::SeqCst);
    f.llm.configure(&config("test-model")).unwrap();

    let error = f
        .llm
        .format(&text("えーと今日は晴れです"), &none())
        .unwrap_err();
    assert_eq!(error.component, Component::Llm);
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert!(!error.message.contains("晴れ"));
    assert_eq!(f.loader.loads(), 0);
    assert!(!f.llm.is_ready());

    // 通信が戻れば、やり直しの取得が終わり、整形できるようになる。
    wait_until("取得のやり直し", || {
        f.source.opens.load(Ordering::SeqCst) >= 2
    });
    f.source.fail.store(false, Ordering::SeqCst);
    wait_until("取得の完了", || f.llm.is_ready());
    let formatted = f
        .llm
        .format(&text("えーと今日は晴れです"), &none())
        .unwrap();
    assert_eq!(formatted.as_str(), "今日は晴れです");
}

#[test]
fn fetches_in_the_background_and_reports_not_ready_until_done() {
    let mut f = fixture_with(polite(), options(), false);
    f.source.release.store(false, Ordering::SeqCst);

    let started = Instant::now();
    f.llm.configure(&config("test-model")).unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "configure は待たない"
    );

    wait_until("取得の開始", || {
        f.source.opens.load(Ordering::SeqCst) == 1
    });
    let error = f.llm.format(&text("今日は晴れです"), &none()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert!(
        error.message.contains("Downloading the language model"),
        "{}",
        error.message
    );
    assert!(!f.paths.models_dir().join("test-model.gguf").exists());
    assert_eq!(f.loader.loads(), 0);

    f.source.release.store(true, Ordering::SeqCst);
    wait_until("取得の完了", || f.llm.is_ready());
    assert!(f.paths.models_dir().join("test-model.gguf").is_file());
    assert!(f.llm.format(&text("今日は晴れです"), &none()).is_ok());
}

#[test]
fn does_not_fetch_again_when_the_checksum_differs() {
    let mut f = fixture_with(polite(), options(), false);
    f.llm.configure(&config("broken-model")).unwrap();
    wait_until("取得の失敗", || {
        matches!(
            f.llm.format(&text("今日は晴れです"), &none()),
            Err(error) if error.kind == ErrorKind::NotReady && error.message.contains("Checksum mismatch")
        )
    });
    // やり直しの間隔(20 ミリ秒)を何度か過ぎても、取り直さない。
    thread::sleep(Duration::from_millis(150));
    assert_eq!(f.source.opens.load(Ordering::SeqCst), 1);
    assert!(!f.paths.models_dir().join("broken-model.gguf").exists());
    assert_eq!(f.loader.loads(), 0);
}

#[test]
fn loads_on_first_use_and_keeps_the_model_between_utterances() {
    let mut f = fixture_with(polite(), options(), true);
    f.llm.configure(&config("test-model")).unwrap();
    assert!(f.llm.is_ready());
    assert_eq!(
        f.source.opens.load(Ordering::SeqCst),
        0,
        "取得済みなら通信しない"
    );
    assert_eq!(f.loader.loads(), 0, "使うまで読み込まない");
    assert!(!f.llm.is_loaded());

    let first = f
        .llm
        .format(&text("えーと会議は4時からです"), &none())
        .unwrap();
    assert_eq!(first.as_str(), "会議は4時からです");
    let second = f.llm.format(&text("資料を送ります"), &none()).unwrap();
    assert_eq!(second.as_str(), "資料を送ります");
    assert_eq!(f.loader.loads(), 1);
    assert!(f.llm.is_loaded());

    // 同じ設定をもう一度受け取っても、読み込み直さない。
    f.llm.configure(&config("test-model")).unwrap();
    assert!(f.llm.is_loaded());
    assert_eq!(f.loader.unloads(), 0);
}

#[test]
fn unloads_after_the_idle_time_and_reloads_on_next_use() {
    let mut f = fixture_with(
        polite(),
        Options {
            idle_unload: Duration::from_millis(60),
            ..options()
        },
        true,
    );
    f.llm.configure(&config("test-model")).unwrap();
    f.llm.format(&text("一回目です"), &none()).unwrap();
    assert!(f.llm.is_loaded());

    wait_until("手放し", || !f.llm.is_loaded());
    assert_eq!(f.loader.unloads(), 1);

    f.llm.format(&text("二回目です"), &none()).unwrap();
    assert_eq!(f.loader.loads(), 2);
    assert!(f.llm.is_loaded());
}

#[test]
fn using_the_model_postpones_the_unload() {
    let mut f = fixture_with(
        polite(),
        Options {
            idle_unload: Duration::from_millis(300),
            ..options()
        },
        true,
    );
    f.llm.configure(&config("test-model")).unwrap();
    for _ in 0..5 {
        f.llm.format(&text("続けて話しています"), &none()).unwrap();
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(f.loader.loads(), 1);
    assert_eq!(f.loader.unloads(), 0);
}

#[test]
fn rejects_an_output_that_answers_the_question() {
    let reply: Reply = Arc::new(|_, _| Ok("日本の首都は東京です。".to_string()));
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();

    let error = f
        .llm
        .format(&text("日本の首都はどこですか"), &none())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Rejected);
    assert!(error.message.contains("question_lost"));
    assert!(!error.message.contains("東京"));

    let report = f
        .llm
        .format_report("日本の首都はどこですか", &none())
        .unwrap();
    assert_eq!(
        report.chunks[0].outcome,
        ChunkOutcome::Rejected(RejectReason::QuestionLost)
    );
    assert_eq!(report.text(), "日本の首都はどこですか");
    assert!(!format!("{:?}", report).contains("首都"));
}

#[test]
fn strips_thinking_and_tags_from_the_model_output() {
    let reply: Reply = Arc::new(|request, _| {
        Ok(format!(
            "<think>\n考え\n</think>\n\n<発話>\n{}。\n</発話>\n",
            body(request)
        ))
    });
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();
    let formatted = f.llm.format(&text("今日は晴れです"), &none()).unwrap();
    assert_eq!(formatted.as_str(), "今日は晴れです。");
}

#[test]
fn returns_timeout_when_inference_exceeds_the_limit() {
    let reply: Reply = Arc::new(|_, deadline| {
        while Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        Err(EngineError::Timeout)
    });
    let mut f = fixture_with(
        reply,
        Options {
            time_limit: |_| Duration::from_millis(30),
            ..options()
        },
        true,
    );
    f.llm.configure(&config("test-model")).unwrap();
    let started = Instant::now();
    let error = f.llm.format(&text("今日は晴れです"), &none()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn reports_an_inference_failure_as_internal() {
    let reply: Reply = Arc::new(|_, _| Err(EngineError::Failed("計算に失敗".to_string())));
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();
    let error = f.llm.format(&text("今日は晴れです"), &none()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Internal);
}

/// 60 秒の発話にあたる入力。文が 7 つで、3 つのまとまり(3 文、2 文、2 文)に分かれる。
fn long_text() -> String {
    [
        "えーと今日の定例では三つの話題を扱いました。",
        "一つ目は来月のリリースの日程で、検証に時間がかかっているので二十二日に延ばすことにしました。",
        "当初の予定は十五日でしたが、関係する部署との調整も必要になったためです。",
        "二つ目は問い合わせ対応の当番で、今週は田中さん、来週は佐藤さんが担当します。",
        "引き継ぎの資料は共有フォルダに置いてあるので、当番の前に目を通しておいてください。\n",
        "三つ目は新しく入るメンバーの受け入れで、初日は九時半に受付へ迎えに行き、午前中に開発環境の準備を済ませる予定です。",
        "えーと議事録は今日中に共有します。",
    ]
    .concat()
}

#[test]
fn splits_a_long_utterance_and_joins_the_results() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_in_reply = Arc::clone(&seen);
    let reply: Reply = Arc::new(move |request, _| {
        let body = body(request);
        seen_in_reply.lock().unwrap().push(body.chars().count());
        Ok(body.replace("えーと", ""))
    });
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();

    let input = long_text();
    let formatted = f.llm.format(&text(&input), &none()).unwrap();
    assert_eq!(formatted.as_str(), input.replace("えーと", ""));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "まとまりの数");
    // 言語モデルへ渡すのは、まとまりと、一緒に整え直す直前のかたまりまで(全体は渡さない)。
    assert!(seen
        .iter()
        .all(|&chars| chars <= crate::split::TARGET_CHARS + crate::split::CARRY_MAX_CHARS + 2));
}

#[test]
fn a_list_that_spans_chunks_stays_one_list() {
    // 言語モデルの代役は、まとまりの文を 1 つずつ箇条書きの行にする。
    let reply: Reply = Arc::new(|request, _| {
        assert!(request.system.contains(crate::prompt::LAYOUT_RULE));
        Ok(crate::split::sentences(&body(request))
            .iter()
            .map(|sentence| format!("- {}", sentence.trim().trim_start_matches("- ")))
            .collect::<Vec<_>>()
            .join("\n"))
    });
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();

    let input = crate::check::tests::DESIGN_REQUEST;
    let report = f.llm.format_report(input, &none()).unwrap();
    assert!(report.chunks.len() >= 3, "まとまりの数");
    assert!(report
        .chunks
        .iter()
        .all(|chunk| chunk.outcome == ChunkOutcome::Formatted));
    let text = report.text();
    // 空行がなく、すべての行が箇条書きの行(まとまりの境でも箇条書きが続く)。
    assert!(!text.contains("\n\n"), "{}", text);
    assert!(text.lines().all(|line| line.starts_with("- ")), "{}", text);
    assert_eq!(text.lines().count(), crate::split::sentences(input).len());
}

#[test]
fn a_counted_list_is_revised_together_with_the_previous_block() {
    // 1 つ目のまとまりの終わりで数え上げが始まり、2 つ目のまとまりで続く。
    let first = "今日は手順を説明します。準備のために、まずリポジトリを取ってきて、作業用のブランチを作っておいてください。それができたら設定ファイルを開いてください。手順は三つあります。";
    let second = "一つ目はビルドです。二つ目はテストで、単体テストと結合テストの両方を回します。三つ目は配布物を作って、署名を確かめることです。以上です、よろしくお願いします。";
    let input = format!("{}{}", first, second);
    assert_eq!(crate::split::chunks(&input).len(), 2);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_in_reply = Arc::clone(&seen);
    // 言語モデルの代役: 「手順は三つあります。」の後ろの「一つ目」からの文を箇条書きにする。
    let reply: Reply = Arc::new(move |request, _| {
        let body = body(request);
        seen_in_reply.lock().unwrap().push(body.clone());
        let mut out = Vec::new();
        for sentence in crate::split::sentences(&body) {
            let sentence = sentence.trim().trim_start_matches("- ");
            if ["一つ目", "二つ目", "三つ目"]
                .iter()
                .any(|head| sentence.starts_with(head))
            {
                out.push(format!("\n- {}", sentence));
            } else if sentence.starts_with("以上") || sentence.starts_with("手順は") {
                out.push(format!("\n\n{}", sentence));
            } else {
                out.push(sentence.to_string());
            }
        }
        Ok(out.concat().trim().to_string())
    });
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();

    let report = f.llm.format_report(&input, &none()).unwrap();
    assert!(report
        .chunks
        .iter()
        .all(|chunk| chunk.outcome == ChunkOutcome::Formatted));
    // 2 回目は、1 回目に整えた最後のかたまり(「手順は三つあります。」)と一緒に渡した。
    let seen = seen.lock().unwrap();
    assert!(seen[1].starts_with("手順は三つあります。"), "{}", seen[1]);
    assert!(!seen[1].contains("今日は手順"), "それより前は渡さない");
    assert!(report.chunks[1].carried > 0);
    assert_eq!(
        report.text(),
        "今日は手順を説明します。準備のために、まずリポジトリを取ってきて、作業用のブランチを作っておいてください。それができたら設定ファイルを開いてください。\n\n手順は三つあります。\n- 一つ目はビルドです。\n- 二つ目はテストで、単体テストと結合テストの両方を回します。\n- 三つ目は配布物を作って、署名を確かめることです。\n\n以上です、よろしくお願いします。"
    );
}

#[test]
fn a_rejected_revision_keeps_the_previous_block() {
    // 直前のかたまりと一緒に渡されたときだけ、内容を足す。
    let reply: Reply = Arc::new(|request, _| {
        let body = body(request);
        if body.contains("手順は三つ") && body.contains("一つ目") {
            Ok(format!("{}なお、手順書は来週に改訂される予定です。", body))
        } else {
            Ok(body)
        }
    });
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();
    let first = "今日は手順を説明します。準備のために、まずリポジトリを取ってきて、作業用のブランチを作っておいてください。それができたら設定ファイルを開いてください。手順は三つあります。";
    let second = "一つ目はビルドです。二つ目はテストで、単体テストと結合テストの両方を回します。三つ目は配布物を作って、署名を確かめることです。以上です、よろしくお願いします。";
    let input = format!("{}{}", first, second);
    let report = f.llm.format_report(&input, &none()).unwrap();
    assert_eq!(
        report.chunks[1].outcome,
        ChunkOutcome::Rejected(RejectReason::LongAddedRun)
    );
    assert_eq!(report.chunks[1].carried, 0);
    assert_eq!(report.text(), input);
}

#[test]
fn long_prose_chunks_do_not_become_one_paragraph() {
    // 言語モデルの代役は、まとまりを改行のない 1 つの段落で返す。
    let reply: Reply = Arc::new(|request, _| Ok(body(request)));
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();

    let input = crate::check::tests::DESIGN_REQUEST;
    let text = f.llm.format(&text(input), &none()).unwrap();
    let paragraphs: Vec<&str> = text.as_str().split("\n\n").collect();
    assert!(paragraphs.len() >= 2, "{}", text.as_str());
    assert!(paragraphs.iter().all(|paragraph| paragraph.chars().count()
        <= crate::split::PARAGRAPH_MAX_CHARS
        || !paragraph.contains('。')
        || crate::split::sentences(paragraph).len() == 1));
    assert_eq!(text.as_str().replace("\n\n", ""), input);
}

#[test]
fn short_utterances_are_asked_for_one_line() {
    let reply: Reply = Arc::new(|request, _| {
        assert!(request.system.contains(crate::prompt::ONE_LINE_RULE));
        Ok(format!("{}\n- 追記", body(request)))
    });
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();
    let report = f.llm.format_report("今日は晴れです", &none()).unwrap();
    assert_eq!(
        report.chunks[0].outcome,
        ChunkOutcome::Rejected(RejectReason::LineBreakAdded)
    );
}

#[test]
fn a_rejected_chunk_falls_back_to_the_rule_formatted_text() {
    // 当番の話のまとまりだけ、内容を足す。
    let reply: Reply = Arc::new(|request, _| {
        let body = body(request);
        if body.contains("当番") {
            Ok(format!("{}なお、当番表は毎週月曜日に更新されます。", body))
        } else {
            Ok(body.replace("えーと", ""))
        }
    });
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();

    let input = long_text();
    let report = f.llm.format_report(&input, &none()).unwrap();
    let outcomes: Vec<_> = report.chunks.iter().map(|chunk| chunk.outcome).collect();
    assert_eq!(
        outcomes,
        vec![
            ChunkOutcome::Formatted,
            ChunkOutcome::Rejected(RejectReason::LongAddedRun),
            ChunkOutcome::Formatted
        ]
    );
    let formatted = f.llm.format(&text(&input), &none()).unwrap();
    assert_eq!(formatted.as_str(), input.replace("えーと", ""));
    assert!(!formatted.as_str().contains("当番表"));
    // 捨てたまとまりの数と理由を、利用者に示せるよう残す。
    let warning = f.llm.take_warning().expect("理由が残らない");
    assert_eq!(warning.kind, ErrorKind::Rejected);
    assert_eq!(
        warning.message,
        "LLM formatting skipped 1 of 3 parts: it failed the meaning check (long_added_run)"
    );
    assert!(f.llm.take_warning().is_none());
}

#[test]
fn a_long_utterance_that_could_not_be_formatted_is_still_split_into_paragraphs() {
    // どのまとまりにも内容を足す(すべて捨てられる)。
    let reply: Reply =
        Arc::new(|request, _| Ok(format!("{}なお、詳細は来週に決まります。", body(request))));
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();

    // 句点のない長い発話。読点の後ろで、まとまりに分かれる。
    let clause = format!("{}、", "今日の会議では予算と日程の話をしました".repeat(3));
    let input = clause.repeat(5);
    let formatted = f.llm.format(&text(&input), &none()).unwrap();
    assert!(
        formatted.as_str().contains("\n\n"),
        "{}",
        formatted.as_str()
    );
    assert_eq!(formatted.as_str().replace("\n\n", ""), input);
    let warning = f.llm.take_warning().expect("理由が残らない");
    assert!(warning
        .message
        .starts_with("LLM formatting skipped; pasted with rule-based punctuation only"));
}

#[test]
fn chunks_after_the_time_limit_are_left_as_they_are() {
    // 1 つのまとまりに 40 ミリ秒かかり、上限は 60 ミリ秒。2 つ目の途中で時間切れになる。
    let reply: Reply = Arc::new(|request, deadline| {
        let until = Instant::now() + Duration::from_millis(40);
        while Instant::now() < until {
            if Instant::now() >= deadline {
                return Err(EngineError::Timeout);
            }
            thread::sleep(Duration::from_millis(2));
        }
        Ok(body(request).replace("えーと", ""))
    });
    let mut f = fixture_with(
        reply,
        Options {
            time_limit: |_| Duration::from_millis(60),
            ..options()
        },
        true,
    );
    f.llm.configure(&config("test-model")).unwrap();

    let input = long_text();
    let report = f.llm.format_report(&input, &none()).unwrap();
    let outcomes: Vec<_> = report.chunks.iter().map(|chunk| chunk.outcome).collect();
    assert_eq!(
        outcomes,
        vec![
            ChunkOutcome::Formatted,
            ChunkOutcome::TimedOut,
            ChunkOutcome::TimedOut
        ]
    );
    // 1 つ目のまとまりだけ整形され、残りは規則整形までの文字列のまま。
    let expected = input.replacen("えーと", "", 1);
    assert_eq!(report.text(), expected);
    assert_eq!(
        f.llm.format(&text(&input), &none()).unwrap().as_str(),
        expected
    );
}

#[test]
fn passes_dictionary_words_to_the_prompt_and_protects_them() {
    let reply: Reply = Arc::new(|request, _| Ok(body(request).replace("Fluo", "フルオ")));
    let mut f = fixture_with(reply, options(), true);
    f.llm.configure(&config("test-model")).unwrap();
    let dictionary = UserDictionary {
        entries: vec![DictionaryEntry {
            word: "Fluo".to_string(),
            readings: vec!["フルオ".to_string()],
        }],
    };

    let error = f
        .llm
        .format(&text("Fluoの設定を開いて"), &dictionary)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Rejected);
    assert!(error.message.contains("dictionary_word_lost"));
    let systems = f.loader.systems.lock().unwrap();
    assert!(systems[0].ends_with("登録語: Fluo(読み: フルオ)"));
}

#[test]
fn an_unknown_model_name_is_a_configuration_error() {
    let mut f = fixture_with(polite(), options(), true);
    let error = f.llm.configure(&config("gemma-3-4b")).unwrap_err();
    assert_eq!(error.component, Component::Llm);
    assert_eq!(error.kind, ErrorKind::InvalidConfig);
    assert!(error.message.contains("gemma-3-4b"));
    let error = f.llm.format(&text("今日は晴れです"), &none()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotReady);
    assert_eq!(f.source.opens.load(Ordering::SeqCst), 0);
}

#[test]
fn waits_before_fetching_and_a_change_within_the_wait_fetches_nothing() {
    let mut f = fixture_with(
        polite(),
        Options {
            fetch_delay: Duration::from_millis(150),
            ..options()
        },
        false,
    );
    f.llm.configure(&config("test-model")).unwrap();
    thread::sleep(Duration::from_millis(30));
    // 選べない名前に替えると、待っている取得は始まらない。
    f.llm.configure(&config("gemma-3-4b")).unwrap_err();
    thread::sleep(Duration::from_millis(250));
    assert_eq!(f.source.opens.load(Ordering::SeqCst), 0);
}

#[test]
fn switching_the_model_unloads_the_old_one_and_fetches_the_new_one() {
    let mut f = fixture_with(polite(), options(), true);
    f.llm.configure(&config("test-model")).unwrap();
    f.llm.format(&text("一回目です"), &none()).unwrap();
    assert!(f.llm.is_loaded());

    f.llm.configure(&config("other-model")).unwrap();
    assert!(!f.llm.is_loaded());
    assert_eq!(f.loader.unloads(), 1);
    wait_until("取得の完了", || f.llm.is_ready());
    assert!(f.paths.models_dir().join("other-model.gguf").is_file());
    f.llm.format(&text("二回目です"), &none()).unwrap();
    assert_eq!(f.loader.loads(), 2);
}

#[test]
fn time_limit_grows_with_the_input_and_is_capped() {
    assert_eq!(time_limit(0), Duration::from_millis(1500));
    assert_eq!(time_limit(70), Duration::from_millis(3250));
    assert_eq!(time_limit(350), Duration::from_secs(8));
    assert_eq!(time_limit(5000), Duration::from_secs(8));
}

#[cfg(not(feature = "llama"))]
#[test]
fn without_the_llama_feature_loading_fails_without_crashing() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::under(dir.path());
    std::fs::create_dir_all(paths.models_dir()).unwrap();
    let spec = crate::catalog::find(crate::catalog::DEFAULT_MODEL).unwrap();
    std::fs::write(paths.models_dir().join(spec.file_name), b"x").unwrap();
    let mut llm = crate::create(&paths);
    llm.configure(&Config::default()).unwrap();
    let error = llm.format(&text("今日は晴れです"), &none()).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Internal);
}
