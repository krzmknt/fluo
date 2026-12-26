//! 言語モデルの推論の呼び口。実際の推論(llama.cpp)と、テストの代役が満たす。

use std::path::Path;
use std::time::Instant;

use crate::catalog::ModelSpec;
use crate::prompt::FormatRequest;

/// 推論の失敗。発話の内容を含めない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// 時間の上限までに終わらなかった。
    Timeout,
    /// 入力が長すぎて、言語モデルが一度に扱える長さに収まらない。
    TooLong,
    /// そのほかの失敗。
    Failed(String),
}

/// 読み込んだ言語モデル。手放すと、使っていたメモリを返す。
pub trait Engine: Send {
    /// 言語モデルに文字列を作らせる。`deadline` を過ぎたら [`EngineError::Timeout`] を返す。
    fn generate(
        &mut self,
        request: &FormatRequest,
        deadline: Instant,
    ) -> Result<String, EngineError>;
}

/// 言語モデルを読み込むもの。
pub trait EngineLoader: Send + Sync {
    /// モデルのファイルを読み込む。失敗の文には、発話の内容を含めない。
    fn load(&self, path: &Path, spec: &ModelSpec) -> Result<Box<dyn Engine>, String>;
}

/// 推論を組み込まずにビルドしたとき(`llama` の機能を外したとき)の読み込み。必ず失敗する。
pub struct NoEngineLoader;

impl EngineLoader for NoEngineLoader {
    fn load(&self, _path: &Path, _spec: &ModelSpec) -> Result<Box<dyn Engine>, String> {
        Err("This build does not include language model inference (llama.cpp)".to_string())
    }
}
