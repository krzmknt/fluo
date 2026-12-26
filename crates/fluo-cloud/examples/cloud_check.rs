//! 実際の API での確認に使う道具。キーチェーンに置いた API キーで、事業者の API を呼び、
//! 往復の時間を出す。常駐アプリには入らない。
//!
//! ```text
//! cargo run -p fluo-cloud --example cloud_check -- key list
//! cargo run -p fluo-cloud --example cloud_check -- key set groq
//! cargo run -p fluo-cloud --example cloud_check -- asr groq whisper-large-v3-turbo 発話.wav [手がかりの語…]
//! cargo run -p fluo-cloud --example cloud_check -- llm "規則整形を終えた文字列"
//! cargo run -p fluo-cloud --example cloud_check -- usage
//! ```
//!
//! `asr` に渡す WAV は、16 kHz・モノラル・16 ビットのもの。macOS では次で作れる。
//!
//! ```text
//! say -v Kyoko -o 発話.aiff "読み上げる文"
//! afconvert -f WAVE -d LEI16@16000 -c 1 発話.aiff 発話.wav
//! ```
//!
//! 結果の文字列を標準出力に出す(確認のための道具なので)。ログには出ない。

use std::time::Instant;

use fluo_core::{Config, FormattedText, Paths, Place, UserDictionary, Utterance};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("key") => fluo_cloud::run_key_command(&args[1..]),
        Some("asr") if args.len() >= 4 => asr(&args[1], &args[2], &args[3], &args[4..]),
        Some("llm") if args.len() == 2 => llm(&args[1]),
        Some("usage") => {
            let total = fluo_cloud::monthly_usage(&paths());
            println!(
                "当月にクラウド実行へ送った発話: {:.1} 秒",
                total.as_secs_f64()
            );
            0
        }
        _ => {
            eprintln!("使い方は、このファイルの先頭の説明にある");
            2
        }
    };
    std::process::exit(code);
}

fn paths() -> Paths {
    Paths::from_env().expect("置き場所が決まらない")
}

fn asr(provider: &str, model: &str, wav_path: &str, hints: &[String]) -> i32 {
    let bytes = std::fs::read(wav_path).expect("WAV を読めない");
    let utterance = read_wav(&bytes).expect("16 kHz・モノラル・16 ビットの WAV ではない");
    let mut config = Config::default();
    config.asr.place = Place::Cloud;
    config.asr.cloud_provider = provider.to_string();
    config.asr.cloud_model = model.to_string();
    let mut transcriber = fluo_cloud::create_transcriber(&paths());
    if let Err(error) = transcriber.configure(&config) {
        eprintln!("{}", error);
        return 1;
    }
    println!("発話の長さ: {:.2} 秒", utterance.duration().as_secs_f64());
    let started = Instant::now();
    let result = transcriber.transcribe(&utterance, hints);
    println!("往復の時間: {} ミリ秒", started.elapsed().as_millis());
    match result {
        Ok(raw) => {
            println!("生テキスト: {}", raw.as_str());
            0
        }
        Err(error) => {
            eprintln!("{}", error);
            1
        }
    }
}

fn llm(text: &str) -> i32 {
    let mut config = Config::default();
    config.llm.place = Place::Cloud;
    let mut formatter = fluo_cloud::create_formatter(&paths());
    if let Err(error) = formatter.configure(&config) {
        eprintln!("{}", error);
        return 1;
    }
    println!("入力の長さ: {} 文字", text.chars().count());
    let started = Instant::now();
    let result = formatter.format(&FormattedText::new(text), &UserDictionary::default());
    println!("往復の時間: {} ミリ秒", started.elapsed().as_millis());
    match result {
        Ok(formatted) => {
            println!("整形済みテキスト: {}", formatted.as_str());
            0
        }
        Err(error) => {
            eprintln!("{}", error);
            1
        }
    }
}

/// 16 kHz・モノラル・16 ビットの WAV を読む。
fn read_wav(bytes: &[u8]) -> Option<Utterance> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut position = 12;
    let mut format_ok = false;
    while position + 8 <= bytes.len() {
        let id = &bytes[position..position + 4];
        let size = u32::from_le_bytes(bytes[position + 4..position + 8].try_into().ok()?) as usize;
        let start = position + 8;
        let end = (start + size).min(bytes.len());
        let chunk = &bytes[start..end];
        if id == b"fmt " && chunk.len() >= 16 {
            let format = u16::from_le_bytes([chunk[0], chunk[1]]);
            let channels = u16::from_le_bytes([chunk[2], chunk[3]]);
            let rate = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            let bits = u16::from_le_bytes([chunk[14], chunk[15]]);
            format_ok =
                format == 1 && channels == 1 && rate == Utterance::SAMPLE_RATE && bits == 16;
        } else if id == b"data" {
            if !format_ok {
                return None;
            }
            let samples = chunk
                .chunks_exact(2)
                .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
                .collect();
            return Some(Utterance::new(samples));
        }
        position = start + size + (size % 2);
    }
    None
}
