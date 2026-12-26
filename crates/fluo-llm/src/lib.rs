//! LLM 整形(ローカル実行)と、クラウド実行でも共通に使う部分。
//!
//! 共通に使う部分(パッケージの外から呼ぶ):
//!
//! - [`prompt`] は、整形プロンプトと、言語モデルとの入出力の形。
//! - [`check`] は、意味改変の検査。
//! - [`split`] は、長い発話を文の切れ目で分ける。
//!
//! ローカル実行:
//!
//! - [`catalog`] は、選べる言語モデルの一覧(取得元、検査値、会話の形)。
//! - [`local`] は、層の本体。取得、読み込みと手放し、時間の上限。
//! - `llama` は、llama.cpp による推論(`llama` の機能。既定で入る)。
//!
//! 実行ファイルは [`create`] を起動時に 1 回呼ぶ。

pub mod catalog;
pub mod check;
pub mod engine;
#[cfg(feature = "llama")]
mod llama;
pub mod local;
pub mod prompt;
pub mod split;

use std::sync::Arc;

use fluo_core::{LlmFormatter, Paths};

pub use check::{check, RejectReason};
pub use local::{ChunkOutcome, ChunkResult, Fetch, FormatReport, LocalLlm, Monitor};
pub use prompt::{build_request, extract_output, FormatRequest};

/// LLM 整形(ローカル実行)を作る。常駐アプリが起動時に 1 回呼ぶ。
/// ここでは時間のかかる用意をしない(言語モデルのファイルの取得は `configure` で始め、
/// 読み込みは最初の整形のときに行う)。
pub fn create(paths: &Paths) -> Box<dyn LlmFormatter> {
    Box::new(create_local(paths))
}

/// [`create`] と同じ層と、取得の進み具合をほかのスレッドから読む口を作る。
pub fn create_with_monitor(paths: &Paths) -> (Box<dyn LlmFormatter>, Monitor) {
    let llm = create_local(paths);
    let monitor = llm.monitor();
    (Box::new(llm), monitor)
}

/// [`create`] と同じものを、まとまりごとの結果も取れる形で作る。計測に使う。
pub fn create_local(paths: &Paths) -> LocalLlm {
    #[cfg(feature = "llama")]
    let loader: Arc<dyn engine::EngineLoader> = Arc::new(llama::LlamaLoader);
    #[cfg(not(feature = "llama"))]
    let loader: Arc<dyn engine::EngineLoader> = Arc::new(engine::NoEngineLoader);
    LocalLlm::new(paths.models_dir(), loader)
}

#[cfg(test)]
mod tests;
