//! 音声認識の層(ローカル実行)。
//!
//! whisper.cpp を組み込み、Apple Silicon の GPU(Metal)で音声認識モデルの推論を行って、
//! 発話から生テキストを返す。言語は日本語に固定する。
//!
//! - 音声認識モデルの一覧と、設定に書ける名前: [`catalog`]
//! - 音声認識モデルのファイルの取得と読み込み、発話の書き起こし: [`LocalTranscriber`]
//! - ユーザー辞書の語を手がかりにする処理: `prompt`
//! - 無音や雑音に対して出がちな決まり文句の扱い: [`filter`]
//! - whisper.cpp の C の関数を呼ぶ薄い結合: `whisper`(`build.rs`、`native/shim.c`、
//!   `vendor/whisper.cpp`)
//!
//! 音声認識モデルのファイルは `fluo_models::Fetcher` で `paths.models_dir()` へ取得する。

pub mod catalog;
mod chunk;
mod engine;
pub mod filter;
mod local;
mod prompt;
#[cfg(fluo_whisper)]
mod whisper;

#[cfg(test)]
mod tests;

use fluo_core::{Paths, Transcriber};

pub use local::{LocalTranscriber, Monitor, Preparation};

/// 音声認識の層(ローカル実行)を作る。常駐アプリが起動時に 1 回呼ぶ。
/// ここでは時間のかかる用意をしない(用意は `configure` で始める)。
pub fn create(paths: &Paths) -> Box<dyn Transcriber> {
    create_with_monitor(paths).0
}

/// [`create`] と同じ層と、用意の進み具合をほかのスレッドから読む口を作る。
pub fn create_with_monitor(paths: &Paths) -> (Box<dyn Transcriber>, Monitor) {
    let transcriber = LocalTranscriber::new(paths);
    let monitor = transcriber.monitor();
    (Box::new(transcriber), monitor)
}

/// whisper.cpp の細かいログ(読み込みの経過、推論に使う GPU など)を標準エラーへ出すかを
/// 決める。確認のための道具が使う。常駐アプリは呼ばない。
pub fn set_verbose(verbose: bool) {
    #[cfg(fluo_whisper)]
    whisper::set_verbose(verbose);
    #[cfg(not(fluo_whisper))]
    let _ = verbose;
}

/// 組み込んだ whisper.cpp の形(使える命令など)。組み込んでいない環境では空の文字列。
pub fn system_info() -> String {
    #[cfg(fluo_whisper)]
    {
        whisper::system_info()
    }
    #[cfg(not(fluo_whisper))]
    {
        String::new()
    }
}
