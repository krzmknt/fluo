//! 入力を受けている要素を Fluo が入力欄と見るかを、実機で確かめるプログラム。
//!
//! 使い方: `cargo run -p fluo-paste --example focus_check -- [待つ秒数] [回数]`
//!
//! 待つ秒数(既定は 5 秒)のあいだに確かめるアプリへ切り替え、入力欄にカーソルを置く
//! (または入力欄を選ばない状態にする)。待った後、1 秒ごとに回数(既定は 1 回)だけ、
//! 入力を受けている要素の役割と見立てを表示する。
//!
//! - `Field`: 入力欄。今と同じく貼り付け、クリップボードを元の中身に戻す。
//! - `NoField`: 入力欄でない。貼り付けず、整形済みテキストをクリップボードに残してコピーの
//!   知らせを出す。
//! - `Unknown`: 分からない。貼り付けたうえで、整形済みテキストをクリップボードに残す。
//! - `remote`: リモート操作か仮想マシンのアプリ。見立てをせず、Control と V で貼り付け、
//!   整形済みテキストをクリップボードに残す。
//!
//! 行の先頭の `app=` は前面のアプリのバンドル ID。
//!
//! 入力欄の文字は読まない。アクセシビリティ権限は、起動した端末のアプリに許可しておく。

use std::time::Duration;

fn main() {
    let args: Vec<u64> = std::env::args()
        .skip(1)
        .filter_map(|arg| arg.parse().ok())
        .collect();
    let wait = args.first().copied().unwrap_or(5);
    let times = args.get(1).copied().unwrap_or(1).max(1);
    println!("{} 秒後に読む。確かめるアプリへ切り替える。", wait);
    std::thread::sleep(Duration::from_secs(wait));
    for index in 0..times {
        if index > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        println!("{}", fluo_paste::describe_focus());
    }
}
