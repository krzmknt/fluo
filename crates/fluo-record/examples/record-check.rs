//! 実機のマイクで録音を確かめるコマンド。
//!
//! ```sh
//! cargo run -p fluo-record --example record-check                # 3 秒録音する
//! cargo run -p fluo-record --example record-check -- 5           # 5 秒録音する
//! cargo run -p fluo-record --example record-check -- 5 --no-trim # 無音を切り落とさない
//! cargo run -p fluo-record --example record-check -- 5 --max 2   # 録音の上限の長さを 2 秒にする
//! ```
//!
//! 発話はファイルに残さず、長さと大きさだけを出す。

use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use fluo_core::{Permission, Recording, Utterance};
use fluo_record::RecorderOptions;

fn main() -> ExitCode {
    let mut seconds = 3.0;
    let mut options = RecorderOptions::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--no-trim" => {
                options.trim.threshold = 0.0;
                options.trim.padding = Duration::ZERO;
            }
            "--max" => match args.next().and_then(|v| v.parse::<f64>().ok()) {
                Some(max) if max > 0.0 => options.max_duration = Duration::from_secs_f64(max),
                _ => return usage(),
            },
            other => match other.parse::<f64>() {
                Ok(value) if value > 0.0 => seconds = value,
                _ => return usage(),
            },
        }
    }

    let mut recorder = fluo_record::create_with(options);
    println!("マイク権限: {}", permission_name(recorder.permission()));

    if recorder.permission() == Permission::Undetermined {
        // 録音の層が OS の確認の窓を出し、エラーを返す。答えを 60 秒まで待つ。
        if let Err(error) = recorder.start() {
            println!("開始: {}", error);
        } else {
            recorder.cancel();
        }
        let asked = Instant::now();
        while recorder.permission() == Permission::Undetermined
            && asked.elapsed() < Duration::from_secs(60)
        {
            sleep(Duration::from_millis(200));
        }
        println!("マイク権限: {}", permission_name(recorder.permission()));
    }

    if let Err(error) = recorder.start() {
        println!("開始のエラー: {}", error);
        return ExitCode::FAILURE;
    }
    println!("録音中({} 秒)。話してください", seconds);
    sleep(Duration::from_secs_f64(seconds));

    match recorder.stop() {
        Err(error) => {
            println!("終了のエラー: {}", error);
            ExitCode::FAILURE
        }
        Ok(Recording::NoSpeech) => {
            println!("結果: 発話なし");
            ExitCode::SUCCESS
        }
        Ok(Recording::Speech(utterance)) => {
            let samples = utterance.samples();
            let peak = samples.iter().fold(0.0f32, |max, s| max.max(s.abs()));
            let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
            println!(
                "結果: 発話 {} 標本、{} Hz、モノラル、{:.2} 秒",
                samples.len(),
                Utterance::SAMPLE_RATE,
                utterance.duration().as_secs_f64()
            );
            println!("大きさ: 最大 {:.4}、実効値 {:.4}", peak, power.sqrt());
            ExitCode::SUCCESS
        }
    }
}

fn permission_name(permission: Permission) -> &'static str {
    match permission {
        Permission::Granted => "許可済み",
        Permission::Undetermined => "未確認",
        Permission::Denied => "拒否",
    }
}

fn usage() -> ExitCode {
    eprintln!("使い方: record-check [秒] [--no-trim] [--max 秒]");
    ExitCode::FAILURE
}
