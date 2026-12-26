//! 音声認識モデルの推論の呼び口。実物は whisper.cpp(`whisper` モジュール)で、
//! テストでは代役に差し替える。

use std::path::Path;
use std::sync::atomic::AtomicBool;

use crate::filter::Segment;

/// 読み込んだ音声認識モデル。
pub trait Engine: Send {
    /// 音声(16 kHz、モノラル)を日本語として書き起こし、区間の並びを返す。
    /// 呼ぶ側は、発話を 30 秒に収まる長さに分けてから渡す。
    /// `prompt` は手がかりの文字列。失敗したら、理由の文を返す
    /// (発話の内容を入れてはならない)。`abort` が立ったら、なるべく早く止まって
    /// 失敗を返す。
    fn transcribe(
        &mut self,
        samples: &[f32],
        prompt: Option<&str>,
        abort: &AtomicBool,
    ) -> Result<Vec<Segment>, String>;

    /// 途中経過のために、軽い設定(速さを取り、語の取り違えが少し増えてよい)で書き起こす。
    /// 既定は [`Engine::transcribe`] と同じ。
    fn transcribe_light(
        &mut self,
        samples: &[f32],
        prompt: Option<&str>,
        abort: &AtomicBool,
    ) -> Result<Vec<Segment>, String> {
        self.transcribe(samples, prompt, abort)
    }

    /// 文字列が、この音声認識モデルで何トークンになるか。
    fn count_tokens(&self, text: &str) -> usize;
}

/// 音声認識モデルのファイルを読み込む口。
pub trait EngineLoader: Send + Sync {
    /// この環境で読み込みができるか。できなければ、理由の文を返す
    /// (ファイルを取得する前に確かめるために呼ぶ)。
    fn available(&self) -> Result<(), String> {
        Ok(())
    }

    /// ファイルを読み込む。読み込めなければ、理由の文を返す。
    fn load(&self, path: &Path) -> Result<Box<dyn Engine>, String>;
}
