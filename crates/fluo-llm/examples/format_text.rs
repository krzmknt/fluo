//! 標準入力の文字列を、実際の言語モデルで整形し、まとまりごとの結果を出す。
//!
//! ```sh
//! cargo run --release -p fluo-llm --example format_text -- <データのディレクトリ> [言語モデルの名前] < 発話.txt
//! ```
//!
//! 句読点のない長い発話など、実機で整わなかった入力を手元で確かめるためだけに使う。
//! 発話の内容を出す。

use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use fluo_core::{Config, ErrorKind, LlmFormatter, Paths, UserDictionary};
use fluo_llm::{catalog, ChunkOutcome};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data_dir = args.first().expect("データのディレクトリを渡す");
    let model = args
        .get(1)
        .map(String::as_str)
        .unwrap_or(catalog::DEFAULT_MODEL);
    let mut raw = String::new();
    std::io::stdin().read_to_string(&mut raw).expect("標準入力");
    // 常駐アプリと同じく、規則整形を通してから言語モデルへ渡す。
    let ruled = fluo_rules::create()
        .format(
            &fluo_core::RawText::new(raw.trim()),
            &UserDictionary::default(),
        )
        .expect("規則整形");
    let text = ruled.as_str();
    println!("# 規則整形の後: {}", text);

    let paths = Paths::under(Path::new(data_dir));
    let _ = fluo_core::log::init(&paths.log_file());
    let mut config = Config::default();
    config.llm.local_model = model.to_string();
    let mut llm = fluo_llm::create_local(&paths);
    llm.configure(&config).expect("設定");
    let dictionary = UserDictionary::default();
    let mut last = String::new();
    loop {
        match llm.format_report("確認", &dictionary) {
            Err(error) if error.kind == ErrorKind::NotReady => {
                if error.message != last {
                    eprintln!("用意なし: {}", error.message);
                    last = error.message;
                }
                thread::sleep(Duration::from_secs(2));
            }
            Err(error) => panic!("言語モデルを使えない: {}", error),
            Ok(_) => break,
        }
    }
    let started = Instant::now();
    let report = llm.format_report(text, &dictionary).expect("整形");
    println!(
        "# 入力 {} 文字、{} ms",
        text.chars().count(),
        started.elapsed().as_millis()
    );
    for (index, chunk) in report.chunks.iter().enumerate() {
        let outcome = match chunk.outcome {
            ChunkOutcome::Formatted => "整形".to_string(),
            ChunkOutcome::Rejected(reason) => format!("検査で捨てた({})", reason.as_str()),
            ChunkOutcome::TimedOut => "時間切れ".to_string(),
            ChunkOutcome::Failed => "失敗".to_string(),
        };
        println!(
            "\n## まとまり {}: {}、入力 {} 文字、{} ms\n入力: {}\n出力: {}",
            index + 1,
            outcome,
            chunk.input.chars().count(),
            chunk.elapsed.as_millis(),
            chunk.input,
            chunk.model_output.as_deref().unwrap_or("(なし)")
        );
    }
    println!("\n## 貼り付ける文字列\n{}", report.text());
}
