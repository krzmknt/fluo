//! ローカル実行で選べる言語モデルの一覧。
//!
//! 設定ファイルの `llm.local_model` に書ける名前と、そのモデルのファイルの取得元、検査値、
//! 会話の形を持つ。取得元は Hugging Face で、どれもログインなしで取得できる。取得元の場所は
//! 版(コミット)を固定してあり、検査値と大きさは取得元の記載と照合してある
//! (`cargo run -p fluo-llm --example check_catalog` で照合し直せる)。
//!
//! Gemma 3 4B は入れていない。独自の利用規約(Gemma Terms of Use)が、アプリが利用者の端末へ
//! 自動で取得する形を明示しておらず、配布にあたる場合は規約の写しと利用制限を利用者へ
//! 渡す義務があるためである。

use fluo_models::ModelFile;

use crate::prompt::FormatRequest;

/// 仮の既定の言語モデルの名前。Apache 2.0 で、配布元(Qwen)自身が GGUF を公開している。
/// どれを既定にするかは、評価セットでの計測で決める。
pub const DEFAULT_MODEL: &str = "qwen3-4b";

/// 会話の形(言語モデルごとに決まっている、発言の区切り方)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatFormat {
    /// `<|im_start|>役割 … <|im_end|>`。Qwen3、Qwen3.5。
    /// 考えの過程を出さないよう、言語モデルの発言の頭に空の `<think>` を置く。
    ChatMlNoThink,
    /// `<|system|> … <|end|><|user|> … <|end|><|assistant|>`。Phi-4-mini。
    Phi,
    /// `<|turn>役割 … <turn|>`。Gemma 4。
    Gemma4,
}

impl ChatFormat {
    /// 言語モデルへ渡す文字列を組み立てる。言語モデルの発言の頭で終わる。
    pub fn render(self, request: &FormatRequest) -> String {
        let mut out = String::new();
        match self {
            ChatFormat::ChatMlNoThink => {
                out.push_str(&format!(
                    "<|im_start|>system\n{}<|im_end|>\n",
                    request.system
                ));
                for (user, assistant) in &request.examples {
                    out.push_str(&format!("<|im_start|>user\n{}<|im_end|>\n", user));
                    out.push_str(&format!("<|im_start|>assistant\n{}<|im_end|>\n", assistant));
                }
                out.push_str(&format!("<|im_start|>user\n{}<|im_end|>\n", request.user));
                out.push_str("<|im_start|>assistant\n<think>\n\n</think>\n\n");
            }
            ChatFormat::Phi => {
                out.push_str(&format!("<|system|>{}<|end|>", request.system));
                for (user, assistant) in &request.examples {
                    out.push_str(&format!("<|user|>{}<|end|>", user));
                    out.push_str(&format!("<|assistant|>{}<|end|>", assistant));
                }
                out.push_str(&format!("<|user|>{}<|end|>", request.user));
                out.push_str("<|assistant|>");
            }
            ChatFormat::Gemma4 => {
                out.push_str(&format!("<|turn>system\n{}<turn|>\n", request.system));
                for (user, assistant) in &request.examples {
                    out.push_str(&format!("<|turn>user\n{}<turn|>\n", user));
                    out.push_str(&format!("<|turn>model\n{}<turn|>\n", assistant));
                }
                out.push_str(&format!("<|turn>user\n{}<turn|>\n", request.user));
                out.push_str("<|turn>model\n");
            }
        }
        out
    }
}

/// 選べる言語モデルの 1 つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSpec {
    /// 設定ファイルに書く名前。
    pub name: &'static str,
    /// 人に見せる名前。
    pub title: &'static str,
    /// ライセンス。
    pub license: &'static str,
    /// 取得元の説明(誰が公開しているファイルか)。
    pub source: &'static str,
    /// 会話の形。
    pub chat_format: ChatFormat,
    /// 置くときのファイルの名前。
    pub file_name: &'static str,
    /// 取得元の場所。
    pub url: &'static str,
    /// 検査値(SHA-256)。
    pub sha256: &'static str,
    /// ファイルの大きさ(バイト)。
    pub size: u64,
}

impl ModelSpec {
    /// 共通の取得の仕組みへ渡す形にする。
    pub fn model_file(&self) -> ModelFile {
        ModelFile {
            name: self.file_name.to_string(),
            url: self.url.to_string(),
            sha256: self.sha256.to_string(),
            size: Some(self.size),
        }
    }
}

/// 選べる言語モデルの一覧。どれも 4 ビット量子化の GGUF である。
pub const MODELS: &[ModelSpec] = &[
    ModelSpec {
        name: "qwen3-4b",
        title: "Qwen3 4B",
        license: "Apache-2.0",
        source: "Qwen(配布元)が公開する GGUF",
        chat_format: ChatFormat::ChatMlNoThink,
        file_name: "Qwen3-4B-Q4_K_M.gguf",
        url: "https://huggingface.co/Qwen/Qwen3-4B-GGUF/resolve/bc640142c66e1fdd12af0bd68f40445458f3869b/Qwen3-4B-Q4_K_M.gguf",
        sha256: "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
        size: 2_497_280_256,
    },
    ModelSpec {
        name: "qwen3.5-4b",
        title: "Qwen3.5 4B",
        license: "Apache-2.0",
        source: "Unsloth が変換して公開する GGUF(配布元の Qwen は GGUF を公開していない)",
        chat_format: ChatFormat::ChatMlNoThink,
        file_name: "Qwen3.5-4B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-Q4_K_M.gguf",
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        size: 2_740_937_888,
    },
    ModelSpec {
        name: "phi-4-mini",
        title: "Phi-4-mini",
        license: "MIT",
        source: "Unsloth が変換して公開する GGUF(配布元の Microsoft は GGUF を公開していない)",
        chat_format: ChatFormat::Phi,
        file_name: "Phi-4-mini-instruct-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Phi-4-mini-instruct-GGUF/resolve/78eb92a46fc37e6b524df991ed9aca9bc6aa7b80/Phi-4-mini-instruct-Q4_K_M.gguf",
        sha256: "88c00229914083cd112853aab84ed51b87bdf6b9ce42f532d8c85c7c63b1730a",
        size: 2_491_874_272,
    },
    ModelSpec {
        name: "gemma-4-e4b",
        title: "Gemma 4 E4B",
        license: "Apache-2.0",
        source: "Google(配布元)が公開する GGUF",
        chat_format: ChatFormat::Gemma4,
        file_name: "gemma-4-E4B_q4_0-it.gguf",
        url: "https://huggingface.co/google/gemma-4-E4B-it-qat-q4_0-gguf/resolve/4b4a2c1d584be7264f87aac328a1bc739ce81b6c/gemma-4-E4B_q4_0-it.gguf",
        sha256: "676c35070db6dbe52f93e9c864ee0fba4eddea94b9c875d9cb10daff453fbaee",
        size: 5_154_941_280,
    },
];

/// 名前から言語モデルを探す。
pub fn find(name: &str) -> Option<&'static ModelSpec> {
    MODELS.iter().find(|model| model.name == name)
}

/// 選べる名前を「、」でつないだもの。エラーの文に使う。
pub fn names() -> String {
    MODELS
        .iter()
        .map(|model| model.name)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompt::build_request;
    use fluo_core::{Config, UserDictionary};

    #[test]
    fn the_default_model_is_listed_and_permissively_licensed() {
        let model = find(DEFAULT_MODEL).unwrap();
        assert!(matches!(model.license, "Apache-2.0" | "MIT"));
        // 設定の既定値(共通の部分が持つ)と同じ名前である。
        assert_eq!(Config::default().llm.local_model, DEFAULT_MODEL);
    }

    #[test]
    fn entries_are_well_formed() {
        for model in MODELS {
            assert!(model.url.starts_with("https://huggingface.co/"));
            assert!(model.url.ends_with(model.file_name), "{}", model.name);
            assert!(
                !model.url.contains("/resolve/main/"),
                "版を固定する: {}",
                model.name
            );
            assert_eq!(model.sha256.len(), 64);
            assert!(model.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(!model.file_name.contains('/'));
            assert!(model.size > 1_000_000_000);
            assert_eq!(model.model_file().size, Some(model.size));
        }
        let mut names: Vec<_> = MODELS.iter().map(|model| model.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), MODELS.len());
        assert!(find("gemma-3-4b").is_none());
        assert!(find("no-such-model").is_none());
    }

    #[test]
    fn chat_formats_end_at_the_model_turn() {
        let request = build_request("今日は晴れです", &UserDictionary::default());
        let chatml = ChatFormat::ChatMlNoThink.render(&request);
        assert!(chatml.starts_with("<|im_start|>system\n"));
        assert!(chatml.ends_with(
            "<|im_start|>user\n<発話>\n今日は晴れです\n</発話><|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n"
        ));
        let phi = ChatFormat::Phi.render(&request);
        assert!(phi.starts_with("<|system|>"));
        assert!(phi.ends_with("<|user|><発話>\n今日は晴れです\n</発話><|end|><|assistant|>"));
        let gemma = ChatFormat::Gemma4.render(&request);
        assert!(gemma.starts_with("<|turn>system\n"));
        assert!(
            gemma.ends_with("<|turn>user\n<発話>\n今日は晴れです\n</発話><turn|>\n<|turn>model\n")
        );
        for rendered in [&chatml, &phi, &gemma] {
            assert_eq!(
                rendered.matches("<発話>\n").count(),
                request.examples.len() + 1
            );
        }
    }
}
