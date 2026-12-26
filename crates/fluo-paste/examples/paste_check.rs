//! 実機で貼り付けを確かめるための小さなプログラム。
//!
//! 使い方: `cargo run -p fluo-paste --example paste_check -- [待つ秒数] [貼り付ける文]`
//!
//! `cargo run -p fluo-paste --example paste_check -- status` は、権限の状態だけを表示する。
//!
//! 起動したら、待つ秒数(既定は 5 秒)のあいだに貼り付け先の入力欄へカーソルを置く。
//! アクセシビリティ権限は、このプログラムを起動した端末のアプリに対して許可する。

use std::time::{Duration, Instant};

use fluo_core::FormattedText;

fn main() {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some("status") {
        // 権限の状態だけを表示する。クリップボードにもキー操作にも触れない。
        println!(
            "アクセシビリティ権限: {:?}",
            fluo_paste::create().permission()
        );
        return;
    }
    let seconds: u64 = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(5);
    let text = args.next().unwrap_or_else(|| {
        "これは Fluo の貼り付けの確認です。句読点、漢字、カタカナを含みます。".to_string()
    });

    let mut paster = fluo_paste::create();
    println!("アクセシビリティ権限: {:?}", paster.permission());
    println!(
        "{} 秒後に貼り付ける。貼り付け先の入力欄へカーソルを置く。",
        seconds
    );
    std::thread::sleep(Duration::from_secs(seconds));

    let started = Instant::now();
    let result = paster.paste(&FormattedText::new(text));
    println!(
        "結果: {:?}({} ミリ秒)",
        result,
        started.elapsed().as_millis()
    );
}
