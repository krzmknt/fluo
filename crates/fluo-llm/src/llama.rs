//! llama.cpp による推論。Apple Silicon の GPU(Metal)に全層を載せる。

use std::num::NonZeroU32;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;

use crate::catalog::{ChatFormat, ModelSpec};
use crate::engine::{Engine, EngineError, EngineLoader};
use crate::prompt::FormatRequest;

/// 言語モデルが一度に扱うトークンの数。整形プロンプトと例(約 600)に、入力と出力を足して収まる
/// 大きさにする。これに収まらない入力は、整形を省く。
const CONTEXT_TOKENS: u32 = 4096;
/// 1 回の計算に渡すトークンの数の上限。
const BATCH_TOKENS: usize = 1024;
/// 出力のトークンの数の上限: 入力のトークンの数に対する倍率と、それに足す数。
/// 整形は入力より長くならないので、これを超えたら打ち切る(意味改変の検査が捨てる)。
const OUTPUT_RATIO: f64 = 1.3;
const OUTPUT_SLACK: usize = 24;

/// llama.cpp の初期化。プロセスで 1 回だけ行う。llama.cpp 自身の出力は捨てる
/// (標準エラーへ出させない。ログには Fluo が書く)。
fn backend() -> Result<&'static LlamaBackend, String> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            // 初期化の途中の出力(GPU の情報)も捨てるよう、初期化の前に止める。
            llama_cpp_2::send_logs_to_tracing(
                llama_cpp_2::LogOptions::default().with_logs_enabled(false),
            );
            let mut backend = LlamaBackend::init().map_err(|error| error.to_string())?;
            backend.void_logs();
            Ok(backend)
        })
        .as_ref()
        .map_err(|error| error.clone())
}

/// llama.cpp で読み込む。
pub struct LlamaLoader;

impl EngineLoader for LlamaLoader {
    fn load(&self, path: &Path, spec: &ModelSpec) -> Result<Box<dyn Engine>, String> {
        let backend = backend()?;
        // 全層を GPU に載せる(層の数より大きい値を渡すと、全層になる)。
        let params = LlamaModelParams::default().with_n_gpu_layers(999);
        let model = LlamaModel::load_from_file(backend, path, &params)
            .map_err(|error| format!("Could not load the language model: {}", error))?;
        let model = Box::new(model);
        // SAFETY: `model` は Box の中にあり、`LlamaEngine` が持つあいだ場所が変わらない。
        // `context` は `model` より先に手放す(構造体の並びの順に手放される)。
        let model_ref: &'static LlamaModel = unsafe { &*(model.as_ref() as *const LlamaModel) };
        let context_params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(CONTEXT_TOKENS))
            .with_n_batch(BATCH_TOKENS as u32);
        let context = model_ref
            .new_context(backend, context_params)
            .map_err(|error| format!("Could not create the language model context: {}", error))?;
        Ok(Box::new(LlamaEngine {
            context,
            cached: Vec::new(),
            chat_format: spec.chat_format,
            model,
        }))
    }
}

struct LlamaEngine {
    /// 計算の場。`model` を参照するので、`model` より前に置く(先に手放される)。
    context: LlamaContext<'static>,
    /// 計算の場に残っているトークンの並び。次の呼び出しと頭が同じ部分は、計算し直さない
    /// (整形プロンプトと例は毎回同じなので、2 回目からは入力の分だけを計算する)。
    cached: Vec<LlamaToken>,
    chat_format: ChatFormat,
    model: Box<LlamaModel>,
}

impl LlamaEngine {
    fn forget(&mut self) {
        self.cached.clear();
        self.context.clear_kv_cache();
    }

    fn run(&mut self, request: &FormatRequest, deadline: Instant) -> Result<String, EngineError> {
        let failed = |message: String| EngineError::Failed(message);
        let vocab = self.model.vocab();
        let prompt = self.chat_format.render(request);
        let tokens = vocab.tokenize(prompt.as_bytes(), true, true);
        let input_tokens = vocab.tokenize(request.user.as_bytes(), false, false).len();
        let max_output = (input_tokens as f64 * OUTPUT_RATIO) as usize + OUTPUT_SLACK;
        if tokens.is_empty() {
            return Err(failed("The formatting prompt is empty".to_string()));
        }
        if tokens.len() + max_output > CONTEXT_TOKENS as usize {
            return Err(EngineError::TooLong);
        }

        // 前回と頭が同じ部分を残し、その後ろを消す。最後の 1 トークンは必ず計算する。
        let mut keep = self
            .cached
            .iter()
            .zip(&tokens)
            .take_while(|(a, b)| a == b)
            .count()
            .min(tokens.len() - 1);
        if keep > 0 {
            let removed = self
                .context
                .clear_kv_cache_seq(Some(0), Some(keep as u32), None)
                .unwrap_or(false);
            if !removed {
                keep = 0;
            }
        }
        if keep == 0 {
            self.context.clear_kv_cache();
        }
        self.cached.clear();

        let mut batch = LlamaBatch::new(BATCH_TOKENS, 1);
        let mut position = keep;
        while position < tokens.len() {
            if Instant::now() >= deadline {
                return Err(EngineError::Timeout);
            }
            let end = (position + BATCH_TOKENS).min(tokens.len());
            batch.clear();
            for (index, token) in tokens[position..end].iter().enumerate() {
                let at = position + index;
                batch
                    .add(*token, at as i32, &[0], at + 1 == tokens.len())
                    .map_err(|error| failed(error.to_string()))?;
            }
            self.context
                .decode(&mut batch)
                .map_err(|error| failed(error.to_string()))?;
            position = end;
        }
        // ここまでの計算は、次の呼び出しで使える。
        self.cached = tokens.clone();

        // 毎回同じ結果になるよう、最も確からしいトークンを選ぶ。
        let mut sampler = LlamaSampler::greedy();
        let mut output: Vec<u8> = Vec::new();
        let mut produced = 0;
        loop {
            let token = sampler.sample(&self.context, batch.n_tokens() - 1);
            if vocab.is_eog(token) || produced >= max_output {
                break;
            }
            output.extend_from_slice(&vocab.token_to_piece(token, false, None));
            produced += 1;
            if Instant::now() >= deadline {
                return Err(EngineError::Timeout);
            }
            batch.clear();
            batch
                .add(token, position as i32, &[0], true)
                .map_err(|error| failed(error.to_string()))?;
            self.context
                .decode(&mut batch)
                .map_err(|error| failed(error.to_string()))?;
            position += 1;
        }
        Ok(String::from_utf8_lossy(&output).into_owned())
    }
}

impl Engine for LlamaEngine {
    fn generate(
        &mut self,
        request: &FormatRequest,
        deadline: Instant,
    ) -> Result<String, EngineError> {
        let result = self.run(request, deadline);
        if matches!(result, Err(EngineError::Failed(_))) {
            // 計算の場に何が残っているか分からないので、次は最初から計算する。
            self.forget();
        }
        result
    }
}
