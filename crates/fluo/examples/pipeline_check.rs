//! 録音と貼り付けだけを代役にして、制御部と実際の層(音声認識、規則整形、LLM 整形)を通しで
//! 動かし、終了の通知から貼り付けまでの時間と、メモリの使用量を計る。
//!
//! マイク、ホットキー、ほかのアプリへのキー操作を使わないので、権限も人の発話も要らない。
//! 発話は、macOS の読み上げで合成するか、WAV のファイル(16 kHz、モノラル、16 ビット)から読む。
//!
//! 使い方:
//!
//! ```text
//! cargo run --release -p fluo --example pipeline_check -- --say "<読ませる文>" [--count <回数>] [--idle <秒>]
//! cargo run --release -p fluo --example pipeline_check -- <WAV のファイル> [--count <回数>] [--idle <秒>]
//! ```
//!
//! モデルのファイルは、常駐アプリと同じ置き場所(`fluo paths` の models)を使い、なければ取得する。
//! `--idle <秒>` を付けると、発話を終えた後にその時間だけ待機し、60 秒ごとにメモリを出す。
//! `--no-network` を付けると、IP の通信をすべて OS に拒ませた状態で動かす(モデルのファイルの
//! 取得が済んでいること)。通信しようとした層があれば、ログに取得や通信の失敗が出る。
//! `--realtime` を付けると、開始の通知から発話の長さだけ録音中にしておき、そのあいだ
//! 経過時間ぶんの発話を途中の音声として渡す(途中経過の表示のための途中の音声認識が回る)。
//! 録音中の GPU の使用率(`ioreg` の Device Utilization %)と、途中経過の表示へ送った回数と、
//! 送った途中経過の最大の文字数(`preview_max_chars`。中身は出さない)を出す。
//! `--no-preview` を付けると、途中経過の表示を切った設定で動かす(比べるため)。
//! 出す時間(`release_to_paste_ms`)は、終了の通知から貼り付けの層が呼ばれるまでである。
//! 実際の貼り付けでは、これに貼り付けの層の待ち時間(文字が現れるまで 30 ミリ秒)が加わる。

use std::fs;
use std::process::{Command, ExitCode};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use fluo_control::{Layers, Options};
use fluo_core::{
    Config, FormattedText, LayerError, PasteOutcome, Paster, Paths, Permission, Preview,
    PreviewSink, Recorder, Recording, Settings, State, Status, StatusSink, Trigger, TriggerSink,
    Utterance,
};

/// ファイルから読んだ発話を、録音の結果として返す代役。録音中の途中の音声のために、
/// 開始の指示からの経過時間ぶんの発話を、話している最中のものとして返す。
struct FileRecorder {
    samples: Vec<f32>,
    started: Option<Instant>,
}

impl Recorder for FileRecorder {
    fn permission(&self) -> Permission {
        Permission::Granted
    }

    fn start(&mut self) -> Result<(), LayerError> {
        self.started = Some(Instant::now());
        Ok(())
    }

    fn stop(&mut self) -> Result<Recording, LayerError> {
        self.started = None;
        Ok(Recording::Speech(Utterance::new(self.samples.clone())))
    }

    fn peek(&mut self, last: Duration) -> Result<Option<Utterance>, LayerError> {
        let Some(started) = self.started else {
            return Ok(None);
        };
        let rate = f64::from(Utterance::SAMPLE_RATE);
        let end = ((started.elapsed().as_secs_f64() * rate) as usize).min(self.samples.len());
        let start = end.saturating_sub((last.as_secs_f64() * rate) as usize);
        Ok(Some(Utterance::new(self.samples[start..end].to_vec())))
    }

    fn cancel(&mut self) {
        self.started = None;
    }
}

/// 途中経過の表示へ送られた回数と、送られた途中経過の最大の文字数を数える代役。中身は出さない。
struct CountingPreview(Arc<Mutex<(usize, usize)>>);

impl PreviewSink for CountingPreview {
    fn show(&mut self, preview: &Preview) {
        if let Preview::Recording { fixed, tail } = preview {
            let mut seen = self.0.lock().unwrap();
            seen.0 += 1;
            seen.1 = seen.1.max(fixed.chars().count() + tail.chars().count());
        }
    }
}

/// GPU の使用率(%)を、`ioreg` の `Device Utilization %` から読む。読めなければ `None`。
fn gpu_utilization() -> Option<u32> {
    let output = Command::new("/usr/sbin/ioreg")
        .args(["-r", "-d", "1", "-c", "IOAccelerator"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let key = "\"Device Utilization %\"=";
    let at = text.find(key)? + key.len();
    let digits: String = text[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// `stop` が立つまで、GPU の使用率を 200 ミリ秒ごとに読んで集める。
fn sample_gpu(stop: Arc<std::sync::atomic::AtomicBool>) -> thread::JoinHandle<Vec<u32>> {
    thread::spawn(move || {
        let mut samples = Vec::new();
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            if let Some(value) = gpu_utilization() {
                samples.push(value);
            }
            thread::sleep(Duration::from_millis(200));
        }
        samples
    })
}

/// 貼り付けを呼ばれた時刻と、渡された整形済みテキストを覚える代役。
struct CapturePaster(Arc<Mutex<Option<(Instant, String)>>>);

impl Paster for CapturePaster {
    fn permission(&self) -> Permission {
        Permission::Granted
    }

    fn paste(&mut self, text: &FormattedText) -> Result<PasteOutcome, LayerError> {
        *self.0.lock().unwrap() = Some((Instant::now(), text.as_str().to_string()));
        Ok(PasteOutcome::Pasted)
    }
}

struct ChannelSink(Sender<Status>);

impl StatusSink for ChannelSink {
    fn show(&mut self, status: &Status) {
        let _ = self.0.send(status.clone());
    }

    fn settings_changed(&mut self, _config: &Config) {}
}

/// WAV のファイル(16 ビット、モノラル)の標本を読む。
fn read_wav(path: &str) -> Result<Vec<f32>, String> {
    let bytes = fs::read(path).map_err(|error| format!("{} を読めない: {}", path, error))?;
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(format!("{} は WAV のファイルでない", path));
    }
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
            as usize;
        let body = at + 8;
        if &bytes[at..at + 4] == b"data" {
            let end = (body + size).min(bytes.len());
            return Ok(bytes[body..end]
                .chunks_exact(2)
                .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
                .collect());
        }
        at = body + size + (size & 1);
    }
    Err(format!("{} に音声の部分がない", path))
}

/// 標本を WAV のファイル(16 kHz、モノラル、16 ビット)に書く。
fn write_wav(path: &std::path::Path, samples: &[f32]) -> Result<(), String> {
    let data_size = (samples.len() * 2) as u32;
    let rate = Utterance::SAMPLE_RATE;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_size).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_size.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fs::write(path, bytes).map_err(|error| format!("{} を書けない: {}", path.display(), error))
}

/// macOS の読み上げで `text` を合成し、16 kHz・モノラルの標本にする。
fn synthesize(text: &str) -> Result<Vec<f32>, String> {
    let dir = std::env::temp_dir().join(format!("fluo-pipeline-check-{}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    let aiff = dir.join("speech.aiff");
    let wav = dir.join("speech.wav");
    let voice = std::env::var("FLUO_SAY_VOICE").unwrap_or_else(|_| "Kyoko".to_string());
    let result = run_command(
        Command::new("/usr/bin/say")
            .arg("-v")
            .arg(&voice)
            .arg("-o")
            .arg(&aiff)
            .arg(text),
    )
    .and_then(|()| {
        run_command(
            Command::new("/usr/bin/afconvert")
                .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
                .arg(&aiff)
                .arg(&wav),
        )
    })
    .and_then(|()| read_wav(&wav.to_string_lossy()));
    let _ = fs::remove_dir_all(&dir);
    result
}

fn run_command(command: &mut Command) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|error| format!("{:?} を動かせない: {}", command.get_program(), error))?;
    if !output.status.success() {
        return Err(format!(
            "{:?} が失敗した: {}",
            command.get_program(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// プロセスのメモリの使用量(バイト)。物理メモリに載っている量と、OS がこのプロセスの
/// ものとして数える量(GPU に置いた分を含む)。
fn memory() -> (u64, u64) {
    fluo_core::memory::process_memory().map_or((0, 0), |memory| (memory.resident, memory.footprint))
}

fn memory_line(label: &str) {
    let (resident, footprint) = memory();
    println!(
        "memory {} resident_mb={} footprint_mb={}",
        label,
        resident / 1_000_000,
        footprint / 1_000_000
    );
}

/// 状態が `wanted` のどれかになるまで待つ。
fn wait_for(statuses: &Receiver<Status>, wanted: &[State], limit: Duration) -> Option<Status> {
    let deadline = Instant::now() + limit;
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        match statuses.recv_timeout(left) {
            Ok(status) if wanted.contains(&status.state) => return Some(status),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

/// 自分自身を、IP の通信をすべて OS に拒ませた状態(macOS のサンドボックス)で動かし直す。
/// 通信しようとすれば失敗し、層がそれをログとエラーに出す。
fn rerun_without_network(args: &[String]) -> Result<(), String> {
    const PROFILE: &str = "(version 1)(allow default)(deny network-outbound (remote ip \"*:*\"))";
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    // 読み上げの合成は、サンドボックスの外で済ませ、WAV のファイルで渡す。
    let mut passed = Vec::new();
    let mut wav = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--no-network" => {}
            "--say" => {
                index += 1;
                let text = args.get(index).ok_or("--say の後に読ませる文を書く")?;
                let path = std::env::temp_dir()
                    .join(format!("fluo-pipeline-check-{}.wav", std::process::id()));
                write_wav(&path, &synthesize(text)?)?;
                passed.push(path.to_string_lossy().into_owned());
                wav = Some(path);
            }
            other => passed.push(other.to_string()),
        }
        index += 1;
    }
    println!("network denied by the sandbox: {}", PROFILE);
    let status = Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(PROFILE)
        .arg(exe)
        .arg("--sandboxed")
        .args(&passed)
        .status();
    if let Some(path) = wav {
        let _ = fs::remove_file(path);
    }
    let status = status.map_err(|error| format!("sandbox-exec を動かせない: {}", error))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("通信を拒ませた状態での実行が失敗した: {}", status))
    }
}

/// 通信を拒まれていることを、自分で確かめる(拒まれていなければ `false`)。
fn network_is_denied() -> bool {
    use std::net::{SocketAddr, TcpStream};
    // 宛先は、文書の例のための番号(どこにも届かない)。サンドボックスは、接続を始める前に拒む。
    let address: SocketAddr = "192.0.2.1:443".parse().expect("宛先が読めない");
    match TcpStream::connect_timeout(&address, Duration::from_secs(3)) {
        Ok(_) => false,
        Err(error) => error.kind() == std::io::ErrorKind::PermissionDenied,
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--no-network") {
        return rerun_without_network(&args);
    }
    let mut wav = None;
    let mut say = None;
    let mut count = 1usize;
    let mut idle = Duration::ZERO;
    let mut realtime = false;
    let mut preview = true;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--sandboxed" => {
                if !network_is_denied() {
                    return Err("通信が拒まれていない".to_string());
                }
                println!("network is denied: confirmed");
            }
            "--say" => {
                index += 1;
                say = Some(
                    args.get(index)
                        .ok_or("--say の後に読ませる文を書く")?
                        .clone(),
                );
            }
            "--idle" => {
                index += 1;
                let seconds: u64 = args
                    .get(index)
                    .and_then(|text| text.parse().ok())
                    .ok_or("--idle の後に秒を書く")?;
                idle = Duration::from_secs(seconds);
            }
            "--realtime" => realtime = true,
            "--no-preview" => preview = false,
            "--count" => {
                index += 1;
                count = args
                    .get(index)
                    .and_then(|text| text.parse().ok())
                    .ok_or("--count の後に回数を書く")?;
            }
            text if wav.is_none() => wav = Some(text.to_string()),
            text => return Err(format!("知らない引数: {}", text)),
        }
        index += 1;
    }
    let samples = match (&say, &wav) {
        (Some(text), _) => synthesize(text)?,
        (None, Some(wav)) => read_wav(wav)?,
        (None, None) => return Err("WAV のファイルか、--say で読ませる文を指定する".to_string()),
    };
    if samples.is_empty() {
        return Err("発話が空である".to_string());
    }
    let seconds = samples.len() as f64 / f64::from(Utterance::SAMPLE_RATE);
    println!("utterance seconds={:.2}", seconds);

    let paths = Paths::from_env()?;
    // 層のログ(取得や通信の失敗を含む)を、常駐アプリと同じ置き場所に書かせる。
    match fluo_core::log::init(&paths.log_file()) {
        Ok(()) => println!("log {}", paths.log_file().display()),
        Err(error) => println!("log unavailable: {}", error),
    }
    let mut settings = Settings::default();
    settings.config.preview.enabled = preview;
    println!(
        "settings asr={} llm={} models={} preview={} realtime={}",
        settings.config.asr.local_model,
        settings.config.llm.local_model,
        paths.models_dir().display(),
        preview,
        realtime
    );
    memory_line("start");

    let (asr_local, asr_monitor) = fluo_asr::create_with_monitor(&paths);
    let (llm_local, llm_monitor) = fluo_llm::create_with_monitor(&paths);
    let pasted = Arc::new(Mutex::new(None));
    let (sender, statuses) = mpsc::channel();
    let speech = Duration::from_secs_f64(seconds);
    let previews = Arc::new(Mutex::new((0usize, 0usize)));
    let layers = Layers {
        recorder: Box::new(FileRecorder {
            samples,
            started: None,
        }),
        asr_local,
        asr_cloud: fluo_cloud::create_transcriber(&paths),
        rules: fluo_rules::create(),
        llm_local,
        llm_cloud: fluo_cloud::create_formatter(&paths),
        paster: Box::new(CapturePaster(Arc::clone(&pasted))),
        status: Box::new(ChannelSink(sender)),
        preview: Box::new(CountingPreview(Arc::clone(&previews))),
    };
    let (handle, control) = fluo_control::spawn(layers, settings, Vec::new(), Options::default())
        .map_err(|error| format!("制御部のスレッドを作れない: {}", error))?;

    // 失敗しても、制御部を終わらせて層を手放してから戻る(モデルを持ったままプロセスを
    // 終えると、GPU の後始末で異常終了する)。
    let result = drive(
        &handle,
        &statuses,
        &pasted,
        &asr_monitor,
        &llm_monitor,
        count,
        idle,
        realtime.then_some(speech),
        &previews,
    );
    handle.shutdown();
    let _ = control.join();
    result
}

/// 用意を待ち、発話を `count` 回処理させ、`idle` のあいだ待機する。
#[allow(clippy::too_many_arguments)]
fn drive(
    handle: &fluo_control::Handle,
    statuses: &Receiver<Status>,
    pasted: &Arc<Mutex<Option<(Instant, String)>>>,
    asr_monitor: &fluo_asr::Monitor,
    llm_monitor: &fluo_llm::Monitor,
    count: usize,
    idle: Duration,
    speech: Option<Duration>,
    previews: &Arc<Mutex<(usize, usize)>>,
) -> Result<(), String> {
    // モデルのファイルの用意を待つ。
    let started = Instant::now();
    let mut last = String::new();
    loop {
        let asr = asr_monitor.preparation();
        let fetch = llm_monitor.fetch();
        let asr_ready = matches!(asr, fluo_asr::Preparation::Ready);
        let llm_ready = fetch == fluo_llm::Fetch::Ready;
        if let fluo_asr::Preparation::Failed(error) = &asr {
            return Err(format!("音声認識モデルを用意できない: {}", error));
        }
        if asr_ready && llm_ready {
            break;
        }
        let line = format!("preparing asr={:?} llm={:?}", asr, fetch);
        if line != last && started.elapsed().as_secs() % 5 == 0 {
            println!("{}", line);
            last = line;
        }
        thread::sleep(Duration::from_millis(200));
    }
    println!("prepared seconds={:.1}", started.elapsed().as_secs_f64());
    memory_line("prepared");

    let mut times = Vec::new();
    for round in 1..=count {
        while statuses.try_recv().is_ok() {}
        handle.trigger(Trigger::Start);
        wait_for(
            &statuses,
            &[State::Recording, State::Error],
            Duration::from_secs(10),
        )
        .filter(|status| status.state == State::Recording)
        .ok_or("録音中にならない")?;
        *pasted.lock().unwrap() = None;
        // 話している時間だけ録音中にしておき、そのあいだの GPU の使用率を読む。
        if let Some(speech) = speech {
            *previews.lock().unwrap() = (0, 0);
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let sampler = sample_gpu(Arc::clone(&stop));
            thread::sleep(speech + Duration::from_millis(300));
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let gpu = sampler.join().unwrap_or_default();
            let mean = gpu.iter().sum::<u32>() as f64 / gpu.len().max(1) as f64;
            println!(
                "round={} recording_ms={} preview_updates={} preview_max_chars={} gpu_samples={} gpu_mean_pct={:.0} gpu_max_pct={}",
                round,
                (speech + Duration::from_millis(300)).as_millis(),
                previews.lock().unwrap().0,
                previews.lock().unwrap().1,
                gpu.len(),
                mean,
                gpu.iter().max().copied().unwrap_or(0)
            );
        }
        let released = Instant::now();
        handle.trigger(Trigger::Stop);
        let status = wait_for(
            &statuses,
            &[State::Idle, State::Error],
            Duration::from_secs(120),
        )
        .ok_or("処理が終わらない")?;
        let Some((at, text)) = pasted.lock().unwrap().take() else {
            return Err(format!("貼り付けが呼ばれなかった: {:?}", status.last_error));
        };
        let ms = at.duration_since(released).as_millis();
        times.push(ms);
        let (resident, footprint) = memory();
        println!(
            "round={} release_to_paste_ms={} chars={} error={} resident_mb={} footprint_mb={}",
            round,
            ms,
            text.chars().count(),
            status
                .last_error
                .as_ref()
                .map_or("none".to_string(), |error| error.to_string()),
            resident / 1_000_000,
            footprint / 1_000_000
        );
        if round == 1 || round == count {
            println!("text round={} {}", round, text);
        }
        if status.state == State::Error {
            // エラーの表示が終わって待機へ戻るのを待つ。
            wait_for(&statuses, &[State::Idle], Duration::from_secs(10));
        }
    }
    let mut sorted = times.clone();
    sorted.sort_unstable();
    println!(
        "release_to_paste_ms first={} min={} median={} max={}",
        times[0],
        sorted[0],
        sorted[sorted.len() / 2],
        sorted[sorted.len() - 1]
    );

    let idle_started = Instant::now();
    while idle_started.elapsed() < idle {
        thread::sleep(Duration::from_secs(60).min(idle - idle_started.elapsed()));
        memory_line(&format!(
            "idle_s={} llm_loaded={}",
            idle_started.elapsed().as_secs(),
            llm_monitor.is_loaded()
        ));
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("pipeline_check: {}", message);
            ExitCode::FAILURE
        }
    }
}
