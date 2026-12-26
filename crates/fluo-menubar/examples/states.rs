//! 実機の確認用。メニューバー表示だけを動かし、4 つの状態を順に示す。
//!
//! ```sh
//! FLUO_CONFIG_DIR=/tmp/fluo/config FLUO_DATA_DIR=/tmp/fluo/data FLUO_LOG_DIR=/tmp/fluo/logs \
//!   cargo run -p fluo-menubar --example states -- [--seconds 3] [--quiet] [--once] [--capture <ディレクトリ> [--scale 2]]
//! ```
//!
//! - 状態を、待機、録音中、処理中、エラーの順に `--seconds` 秒ずつ示して繰り返す。
//! - 項目を選ぶと、届いた知らせを標準出力に出す(設定ファイルには書かない)。
//! - `--quiet` は音を消す。`--once` は 1 巡で終える。
//! - `--capture` は、状態ごとにメニューバーの絵の写しを `<状態>.png` で置く(`--once` を兼ねる)。
//!   絵の場所はログから読むので、`FLUO_LOG_DIR` を空のディレクトリにしておく。
//!   `--scale` は画面の点の数と写しの座標の比(高精細の画面は 2)。
//! - `--root <ディレクトリ>` は、環境変数の代わりに、置き場所をすべてそのディレクトリの下にする
//!   (`config/`、`data/`、`logs/`)。`data/permission-guide-shown` がなければ、権限の案内が始まる。

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use fluo_core::{
    log, Component, ErrorKind, LayerError, MenubarEvent, Notice, Paths, State, Status,
};
use fluo_menubar::ModelFetch;

struct Options {
    seconds: f64,
    quiet: bool,
    once: bool,
    capture: Option<PathBuf>,
    scale: f64,
    root: Option<PathBuf>,
}

fn options() -> Options {
    let mut options = Options {
        seconds: 3.0,
        quiet: false,
        once: false,
        capture: None,
        scale: 2.0,
        root: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seconds" => {
                options.seconds = args.next().and_then(|v| v.parse().ok()).unwrap_or(3.0)
            }
            "--quiet" => options.quiet = true,
            "--once" => options.once = true,
            "--capture" => {
                options.capture = args.next().map(PathBuf::from);
                options.once = true;
            }
            "--scale" => options.scale = args.next().and_then(|v| v.parse().ok()).unwrap_or(2.0),
            "--root" => options.root = args.next().map(PathBuf::from),
            other => eprintln!("知らない引数: {}", other),
        }
    }
    options
}

fn status(state: State) -> Status {
    let last_error = (state == State::Error).then(|| {
        LayerError::new(
            Component::Hotkey,
            ErrorKind::Conflict,
            "ホットキー ctrl+alt+space を登録できない(確認用の見本)",
        )
    });
    Status {
        state,
        last_error,
        config_error: None,
        notice: (state == State::Idle).then_some(Notice::LeftOnClipboard),
        dictionary_words: 0,
    }
}

/// ログから、その状態の絵の場所(x、y、幅、高さ)を読む。
fn icon_rect(log_file: &PathBuf, state: State) -> Option<[f64; 4]> {
    let text = fs::read_to_string(log_file).ok()?;
    let marker = format!("icon state={} x=", state.as_str());
    let line = text.lines().rev().find(|line| line.contains(&marker))?;
    let mut values = [0.0; 4];
    for (slot, name) in values.iter_mut().zip(["x=", "y=", "w=", "h="]) {
        let rest = &line[line.find(&format!(" {}", name))? + name.len() + 1..];
        *slot = rest.split_whitespace().next()?.parse().ok()?;
    }
    Some(values)
}

fn capture(directory: &PathBuf, log_file: &PathBuf, state: State, scale: f64) {
    let Some([x, y, w, h]) = icon_rect(log_file, state) else {
        eprintln!("{} の絵の場所がログにない", state.as_str());
        return;
    };
    let _ = fs::create_dir_all(directory);
    let file = directory.join(format!("{}.png", state.as_str()));
    // 絵の左右に少し余白を付けて写す。
    let region = format!(
        "{},{},{},{}",
        x / scale - 6.0,
        y / scale,
        w / scale + 12.0,
        h / scale
    );
    let result = Command::new("/usr/sbin/screencapture")
        .args(["-x", "-R", &region])
        .arg(&file)
        .status();
    println!(
        "capture {} region={} result={:?}",
        file.display(),
        region,
        result
    );
}

fn main() {
    let options = options();
    let paths = match &options.root {
        Some(root) => Paths::under(root),
        None => Paths::from_env().expect("置き場所が決まらない"),
    };
    let _ = log::init(&paths.log_file());
    let log_file = paths.log_file();

    let (mut menubar, feed) = fluo_menubar::create_with_feed(&paths);
    let mut sink = menubar.status_sink();
    feed.sounds(!options.quiet);
    feed.cloud_keys(true, false);
    feed.cloud_usage(Duration::from_secs(12 * 60 + 5));

    thread::spawn(move || {
        let hold = Duration::from_secs_f64(options.seconds);
        let mut done: u64 = 0;
        loop {
            for state in [
                State::Idle,
                State::Recording,
                State::Processing,
                State::Error,
            ] {
                println!("state={}", state.as_str());
                sink.show(&status(state));
                done = (done + 400_000_000).min(2_600_000_000);
                feed.model_fetch(if done < 2_600_000_000 {
                    ModelFetch::Fetching {
                        done,
                        total: Some(2_600_000_000),
                    }
                } else {
                    ModelFetch::Ready
                });
                thread::sleep(hold);
                if let Some(directory) = &options.capture {
                    capture(directory, &log_file, state, options.scale);
                }
            }
            if options.once {
                std::process::exit(0);
            }
        }
    });

    menubar.run(&mut |event| {
        if let MenubarEvent::Change(change) = event {
            println!("change={:?}", change);
        }
    });
    println!("quit");
}
