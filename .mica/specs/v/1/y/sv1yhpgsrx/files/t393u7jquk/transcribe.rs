//! 音声認識の層(ローカル実行)を、音声ファイルで確かめる道具。
//!
//! 使い方:
//!
//! ```sh
//! cargo run --release -p fluo-asr --example transcribe -- [指定] <WAV ファイル>...
//! ```
//!
//! - `--model <名前>`: 音声認識モデル(既定は設定の既定と同じ `large-v3-turbo`)。
//! - `--data-dir <ディレクトリ>`: モデルのファイルを置く場所の親(既定は常駐アプリと同じ)。
//!   なければ、ここへ取得する。
//! - `--hint <語>`: ユーザー辞書の語として渡す手がかり。何回でも書ける。
//! - `--say <文>`: macOS の読み上げの機能で文を合成し、その音声を発話にする。何回でも書ける。
//! - `--say-file <ファイル>`: ファイルの 1 行を 1 つの文として、同じく合成する。
//! - `--silence <秒>`: 無音の発話を足す。`--noise <秒>`: 小さな雑音の発話を足す。
//! - `--repeat <回数>`: 発話ごとの書き起こしの回数(既定は 1)。時間は回ごとに出す。
//! - `--log <ファイル>`: 層のログ(かかった時間、文字数、声がないとみた確率など)をファイルへ書く。
//! - `--verbose`:whisper.cpp の細かいログ(推論に使う GPU など)も出す。
//! - `--partial`: 発話の先頭から 1, 2, 3, 5, 8, 12, 18, 25 秒までを、録音を終えた後の
//!   音声認識の設定と途中の音声認識の設定のそれぞれで書き起こし、かかった時間と生テキストを並べる。
//!
//! WAV ファイルは、16 kHz、モノラル、16 ビットのものを受け付ける。作り方の例:
//!
//! ```sh
//! say -v Kyoko -o speech.aiff "今日は良い天気です"
//! afconvert -f WAVE -d LEI16@16000 -c 1 speech.aiff speech.wav
//! ```
//!
//! 書き起こした生テキストを標準出力へ出す(確認のための道具なので。常駐アプリは出さない)。

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use fluo_asr::{LocalTranscriber, Preparation};
use fluo_core::{Abort, Config, ErrorKind, Paths, Place, Transcriber, Utterance};

fn main() {
    if let Err(message) = run() {
        eprintln!("失敗: {}", message);
        std::process::exit(1);
    }
}

struct Input {
    label: String,
    samples: Vec<f32>,
}

fn run() -> Result<(), String> {
    let mut model = Config::default().asr.local_model;
    let mut data_dir: Option<PathBuf> = None;
    let mut hints: Vec<String> = Vec::new();
    let mut repeat = 1usize;
    let mut verbose = false;
    let mut partial = false;
    let mut inputs: Vec<Input> = Vec::new();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("{} の後ろに値が要る", name))
        };
        match arg.as_str() {
            "--model" => model = value("--model")?,
            "--data-dir" => data_dir = Some(PathBuf::from(value("--data-dir")?)),
            "--hint" => hints.push(value("--hint")?),
            "--repeat" => {
                repeat = value("--repeat")?
                    .parse()
                    .map_err(|_| "--repeat は回数を書く".to_string())?
            }
            "--say" => {
                let text = value("--say")?;
                inputs.push(Input {
                    samples: synthesize(&text)?,
                    label: format!("読み上げ「{}」", text),
                });
            }
            "--say-file" => {
                let path = value("--say-file")?;
                let contents =
                    std::fs::read_to_string(&path).map_err(|e| format!("{}: {}", path, e))?;
                for (number, line) in contents.lines().enumerate() {
                    let text = line.trim();
                    if text.is_empty() {
                        continue;
                    }
                    inputs.push(Input {
                        samples: synthesize(text)?,
                        label: format!(
                            "読み上げ({} の {} 行目、{} 文字)",
                            path,
                            number + 1,
                            text.chars().count()
                        ),
                    });
                }
            }
            "--silence" => {
                let seconds = parse_seconds(&value("--silence")?)?;
                inputs.push(Input {
                    label: format!("無音 {} 秒", seconds),
                    samples: vec![0.0; (seconds * 16_000.0) as usize],
                });
            }
            "--noise" => {
                let seconds = parse_seconds(&value("--noise")?)?;
                inputs.push(Input {
                    label: format!("雑音 {} 秒", seconds),
                    samples: noise((seconds * 16_000.0) as usize),
                });
            }
            "--verbose" => verbose = true,
            "--partial" => partial = true,
            "--log" => {
                let path = value("--log")?;
                fluo_core::log::init(Path::new(&path)).map_err(|e| format!("{}: {}", path, e))?;
            }
            "--help" | "-h" => {
                println!("使い方は、このファイルの先頭の説明を読む(crates/fluo-asr/examples/transcribe.rs)");
                return Ok(());
            }
            other if other.starts_with("--") => return Err(format!("知らない指定: {}", other)),
            path => inputs.push(Input {
                label: path.to_string(),
                samples: read_wav(Path::new(path))?,
            }),
        }
    }
    if inputs.is_empty() {
        return Err("発話がない。WAV ファイルか --say を指定する".to_string());
    }

    let mut paths = Paths::from_env()?;
    if let Some(dir) = data_dir {
        paths.data_dir = dir;
    }
    fluo_asr::set_verbose(verbose);
    println!("whisper.cpp: {}", fluo_asr::system_info().trim());
    println!("音声認識モデル: {}", model);
    println!("モデルのファイルの場所: {}", paths.models_dir().display());
    println!("読み込む前のメモリ: {}", memory_line());

    let mut config = Config::default();
    config.asr.place = Place::Local;
    config.asr.local_model = model;
    let mut transcriber = LocalTranscriber::new(&paths);
    let started = Instant::now();
    transcriber
        .configure(&config)
        .map_err(|error| error.to_string())?;

    let mut last_percent = u64::MAX;
    loop {
        match transcriber.wait_until_prepared(Duration::from_millis(500)) {
            Preparation::Ready => break,
            Preparation::Failed(error) => return Err(error.to_string()),
            Preparation::Fetching {
                done,
                total: Some(total),
            } if total > 0 => {
                let percent = done * 100 / total;
                if percent / 10 != last_percent / 10 || last_percent == u64::MAX {
                    println!("取得中: {}%({} / {} バイト)", percent, done, total);
                }
                last_percent = percent;
            }
            _ => {}
        }
    }
    println!(
        "用意にかかった時間(取得があればそれを含む): {:.2} 秒",
        started.elapsed().as_secs_f64()
    );
    println!("読み込んだ後のメモリ: {}", memory_line());
    if !hints.is_empty() {
        println!("手がかり: {}", hints.join("、"));
    }

    if partial {
        return compare_partial(&mut transcriber, &inputs, &hints, repeat);
    }

    for input in &inputs {
        let utterance = Utterance::new(input.samples.clone());
        println!();
        println!(
            "発話: {}(長さ {:.2} 秒)",
            input.label,
            utterance.duration().as_secs_f64()
        );
        for round in 1..=repeat {
            let started = Instant::now();
            let result = transcriber.transcribe(&utterance, &hints);
            let elapsed = started.elapsed();
            match result {
                Ok(raw) => println!(
                    "  {} 回目: {:.2} 秒 生テキスト「{}」",
                    round,
                    elapsed.as_secs_f64(),
                    raw.as_str()
                ),
                Err(error) if error.kind == ErrorKind::NotReady => {
                    return Err(format!("用意が済んでいない: {}", error))
                }
                Err(error) => println!("  {} 回目: エラー {}", round, error),
            }
        }
    }
    println!();
    println!("書き起こした後のメモリ: {}", memory_line());
    Ok(())
}

/// 発話の先頭の部分を、録音を終えた後の設定と途中の音声認識の設定で書き起こして比べる。
fn compare_partial(
    transcriber: &mut LocalTranscriber,
    inputs: &[Input],
    hints: &[String],
    repeat: usize,
) -> Result<(), String> {
    const SECONDS: [usize; 8] = [1, 2, 3, 5, 8, 12, 18, 25];
    let abort = Abort::new();
    // 1 回目は GPU の準備で遅いので、計る前に 1 回まわす。
    let warm = Utterance::new(vec![0.0; 16_000]);
    let _ = transcriber.transcribe(&warm, hints);
    let _ = transcriber.transcribe_partial(&warm, hints, &abort);
    for input in inputs {
        println!();
        println!(
            "発話: {}(長さ {:.2} 秒)",
            input.label,
            input.samples.len() as f64 / 16_000.0
        );
        let mut lengths: Vec<usize> = SECONDS
            .iter()
            .map(|s| s * 16_000)
            .filter(|&n| n < input.samples.len())
            .collect();
        lengths.push(input.samples.len().min(29 * 16_000));
        for length in lengths {
            let utterance = Utterance::new(input.samples[..length].to_vec());
            for round in 1..=repeat {
                let started = Instant::now();
                let full = transcriber.transcribe(&utterance, hints);
                let full_time = started.elapsed();
                let started = Instant::now();
                let light = transcriber.transcribe_partial(&utterance, hints, &abort);
                let light_time = started.elapsed();
                let text = |r: Result<fluo_core::RawText, fluo_core::LayerError>| match r {
                    Ok(raw) => raw.as_str().to_string(),
                    Err(error) => format!("エラー {}", error),
                };
                println!(
                    "  {:5.1} 秒 {} 回目: 終えた後の設定 {:.2} 秒「{}」/ 途中の設定 {:.2} 秒「{}」",
                    length as f64 / 16_000.0,
                    round,
                    full_time.as_secs_f64(),
                    text(full),
                    light_time.as_secs_f64(),
                    text(light)
                );
            }
        }
    }
    Ok(())
}

fn parse_seconds(text: &str) -> Result<f64, String> {
    match text.parse::<f64>() {
        Ok(seconds) if (0.0..=600.0).contains(&seconds) => Ok(seconds),
        _ => Err(format!("秒数が読めない: {}", text)),
    }
}

/// 決まった並びの、小さな雑音。
fn noise(count: usize) -> Vec<f32> {
    let mut state: u32 = 0x1234_5678;
    (0..count)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            ((state as f32 / u32::MAX as f32) - 0.5) * 0.02
        })
        .collect()
}

/// macOS の読み上げの機能で文を合成し、16 kHz・モノラルの標本にする。
fn synthesize(text: &str) -> Result<Vec<f32>, String> {
    let dir = std::env::temp_dir().join(format!("fluo-asr-say-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let aiff = dir.join("speech.aiff");
    let wav = dir.join("speech.wav");
    let voice = std::env::var("FLUO_SAY_VOICE").unwrap_or_else(|_| "Kyoko".to_string());
    run_command(
        Command::new("/usr/bin/say")
            .arg("-v")
            .arg(&voice)
            .arg("-o")
            .arg(&aiff)
            .arg(text),
    )?;
    run_command(
        Command::new("/usr/bin/afconvert")
            .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
            .arg(&aiff)
            .arg(&wav),
    )?;
    let samples = read_wav(&wav);
    let _ = std::fs::remove_dir_all(&dir);
    samples
}

fn run_command(command: &mut Command) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|e| format!("{:?} を動かせない: {}", command.get_program(), e))?;
    if !output.status.success() {
        return Err(format!(
            "{:?} が失敗した: {}",
            command.get_program(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

/// 16 kHz、モノラル、16 ビットの WAV ファイルを読む。
fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let bad = |what: &str| format!("{}: {}", path.display(), what);
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad("WAV ファイルでない"));
    }
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);

    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut position = 12;
    while position + 8 <= bytes.len() {
        let id = &bytes[position..position + 4];
        let size = u32_at(position + 4) as usize;
        let body = position + 8;
        let end = (body + size).min(bytes.len());
        if id == b"fmt " && size >= 16 && body + 16 <= bytes.len() {
            format = Some((
                u16_at(body),
                u16_at(body + 2),
                u32_at(body + 4),
                u16_at(body + 14),
            ));
        } else if id == b"data" {
            let (kind, channels, rate, bits) = format.ok_or_else(|| bad("fmt がない"))?;
            if kind != 1 || channels != 1 || rate != 16_000 || bits != 16 {
                return Err(bad(&format!(
                    "16 kHz・モノラル・16 ビットでない(形式 {}、{} チャンネル、{} Hz、{} ビット)",
                    kind, channels, rate, bits
                )));
            }
            return Ok(bytes[body..end]
                .chunks_exact(2)
                .map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.0)
                .collect());
        }
        position = body + size + (size & 1);
    }
    Err(bad("data がない"))
}

/// このプロセスが使っているメモリ。
fn memory_line() -> String {
    match memory_usage() {
        Some((footprint, resident)) => format!(
            "{:.2} GB(物理メモリの使用量)、うち常駐 {:.2} GB",
            footprint as f64 / 1e9,
            resident as f64 / 1e9
        ),
        None => "分からない".to_string(),
    }
}

/// (物理メモリの使用量、常駐している大きさ)をバイトで返す。
/// 物理メモリの使用量は、アクティビティモニタの「メモリ」と同じ値(GPU に置いた分を含む)。
#[cfg(target_os = "macos")]
fn memory_usage() -> Option<(u64, u64)> {
    use std::ffi::{c_int, c_void};
    extern "C" {
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    }
    // rusage_info_v2: 先頭の 16 バイトが識別子で、後ろに 64 ビットの値が並ぶ。
    // 並びは ri_user_time, ri_system_time, ri_pkg_idle_wkups, ri_interrupt_wkups, ri_pageins,
    // ri_wired_size, ri_resident_size, ri_phys_footprint, ...。
    const RUSAGE_INFO_V2: c_int = 2;
    let mut buffer = [0u64; 64];
    // SAFETY: 書き込み先は rusage_info_v2 より大きい。
    let status = unsafe {
        proc_pid_rusage(
            std::process::id() as c_int,
            RUSAGE_INFO_V2,
            buffer.as_mut_ptr() as *mut c_void,
        )
    };
    if status != 0 {
        return None;
    }
    Some((buffer[9], buffer[8]))
}

#[cfg(not(target_os = "macos"))]
fn memory_usage() -> Option<(u64, u64)> {
    None
}
