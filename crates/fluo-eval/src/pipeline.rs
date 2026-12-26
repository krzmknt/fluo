//! 指定した構成で、発話を音声認識、規則整形、LLM 整形に通す。
//!
//! 層の呼び方は制御部と同じである。ユーザー辞書の表記を手がかりとして音声認識へ渡し、
//! 生テキストを規則整形に通し、LLM 整形がオンならその結果を LLM 整形に通す。LLM 整形が
//! 失敗したときは、規則整形までの結果を使う。貼り付けは行わない。

use std::path::Path;
use std::time::{Duration, Instant};

use fluo_asr::{LocalTranscriber, Preparation};
use fluo_core::{
    Config, ErrorKind, LlmFormatter, Paths, Place, RawText, RuleFormatter, Transcriber,
    UserDictionary, Utterance,
};
use fluo_llm::{ChunkOutcome, LocalLlm};

use crate::memory::{Phase, Sampler};
use crate::script::Entry;

/// 音声認識の選び方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsrChoice {
    /// ローカル実行。
    Local,
    /// クラウド実行。
    Cloud,
    /// 代役。台本の音声認識の正解を、そのまま生テキストとして返す。
    Stub,
}

/// LLM 整形の選び方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmChoice {
    /// オフ。
    Off,
    /// ローカル実行。
    Local,
    /// クラウド実行。
    Cloud,
    /// 代役。規則整形までの文字列を、そのまま返す。
    Stub,
}

/// 構成。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    /// 結果に書く構成の名前。
    pub name: String,
    pub asr: AsrChoice,
    /// 音声認識モデルの名前。`None` は設定の既定。
    pub asr_model: Option<String>,
    /// 音声認識のクラウド実行の事業者。`None` は設定の既定。
    pub asr_provider: Option<String>,
    pub llm: LlmChoice,
    /// 言語モデルの名前。`None` は設定の既定。
    pub llm_model: Option<String>,
}

impl Setup {
    /// 層へ渡す設定。
    pub fn config(&self) -> Config {
        let mut config = Config::default();
        match self.asr {
            AsrChoice::Cloud => {
                config.asr.place = Place::Cloud;
                if let Some(provider) = &self.asr_provider {
                    config.asr.cloud_provider = provider.clone();
                }
                if let Some(model) = &self.asr_model {
                    config.asr.cloud_model = model.clone();
                }
            }
            AsrChoice::Local | AsrChoice::Stub => {
                if let Some(model) = &self.asr_model {
                    config.asr.local_model = model.clone();
                }
            }
        }
        match self.llm {
            LlmChoice::Off | LlmChoice::Stub => {}
            LlmChoice::Local => {
                if let Some(model) = &self.llm_model {
                    config.llm.local_model = model.clone();
                }
            }
            LlmChoice::Cloud => {
                config.llm.place = Place::Cloud;
                if let Some(model) = &self.llm_model {
                    config.llm.cloud_model = model.clone();
                }
            }
        }
        config
    }

    /// 結果に書く、音声認識の実行場所。
    pub fn asr_label(&self) -> &'static str {
        match self.asr {
            AsrChoice::Local => "local",
            AsrChoice::Cloud => "cloud",
            AsrChoice::Stub => "stub",
        }
    }

    /// 結果に書く、音声認識モデルの名前。
    pub fn asr_model_label(&self) -> String {
        let config = self.config();
        match self.asr {
            AsrChoice::Local => config.asr.local_model,
            AsrChoice::Cloud => format!("{}/{}", config.asr.cloud_provider, config.asr.cloud_model),
            AsrChoice::Stub => String::new(),
        }
    }

    /// 結果に書く、LLM 整形のオン・オフと実行場所。
    pub fn llm_label(&self) -> &'static str {
        match self.llm {
            LlmChoice::Off => "off",
            LlmChoice::Local => "local",
            LlmChoice::Cloud => "cloud",
            LlmChoice::Stub => "stub",
        }
    }

    /// 結果に書く、言語モデルの名前。
    pub fn llm_model_label(&self) -> String {
        let config = self.config();
        match self.llm {
            LlmChoice::Local => config.llm.local_model,
            LlmChoice::Cloud => format!("{}/{}", config.llm.cloud_provider, config.llm.cloud_model),
            LlmChoice::Off | LlmChoice::Stub => String::new(),
        }
    }
}

enum Asr {
    Local(LocalTranscriber),
    Cloud(Box<dyn Transcriber>),
    Stub,
}

enum Llm {
    Off,
    Local(LocalLlm),
    Cloud(Box<dyn LlmFormatter>),
    Stub,
}

/// 発話 1 つを通した結果。
#[derive(Debug, Clone, Default)]
pub struct Output {
    /// 生テキスト。
    pub raw: String,
    /// 規則整形までの文字列。
    pub ruled: String,
    /// 整形済みテキスト(貼り付けの直前の文字列)。
    pub formatted: String,
    pub asr: Duration,
    pub rules: Duration,
    pub llm: Duration,
    /// 音声認識の始まりから、貼り付けの直前まで。
    pub total: Duration,
    /// LLM 整形にかかった時間のうち、言語モデルの読み込みの分。読み込み済みなら `None`。
    pub llm_load: Option<Duration>,
    /// LLM 整形のまとまりごとの扱いなど。
    pub note: String,
    /// 層が返したエラー(発話の内容は入らない)。
    pub error: Option<String>,
}

/// 構成どおりに用意した層。
pub struct Pipeline {
    asr: Asr,
    rules: Box<dyn RuleFormatter>,
    llm: Llm,
    dictionary: UserDictionary,
    hints: Vec<String>,
    /// LLM 整形(ローカル実行かクラウド実行)を 1 回以上通したか。
    llm_used: bool,
}

impl Pipeline {
    /// 層を作り、設定を渡し、モデルの用意が終わるまで待つ。
    /// モデルのファイルがなければ、常駐アプリと同じ場所へ取得する。
    pub fn prepare(
        setup: &Setup,
        paths: &Paths,
        dictionary: UserDictionary,
        timeout: Duration,
    ) -> Result<Pipeline, String> {
        let config = setup.config();
        let deadline = Instant::now() + timeout;

        // LLM 整形の取得を先に始める(音声認識モデルの用意と並べて進む)。
        let llm = match setup.llm {
            LlmChoice::Off => Llm::Off,
            LlmChoice::Stub => Llm::Stub,
            LlmChoice::Local => {
                let mut local = fluo_llm::create_local(paths);
                local.configure(&config).map_err(|e| e.to_string())?;
                Llm::Local(local)
            }
            LlmChoice::Cloud => {
                let mut cloud = fluo_cloud::create_formatter(paths);
                cloud.configure(&config).map_err(|e| e.to_string())?;
                Llm::Cloud(cloud)
            }
        };

        let asr = match setup.asr {
            AsrChoice::Stub => Asr::Stub,
            AsrChoice::Cloud => {
                let mut cloud = fluo_cloud::create_transcriber(paths);
                cloud.configure(&config).map_err(|e| e.to_string())?;
                Asr::Cloud(cloud)
            }
            AsrChoice::Local => {
                let mut local = LocalTranscriber::new(paths);
                local.configure(&config).map_err(|e| e.to_string())?;
                let mut last = u64::MAX;
                loop {
                    match local.wait_until_prepared(Duration::from_millis(500)) {
                        Preparation::Ready => break,
                        Preparation::Failed(error) => return Err(error.to_string()),
                        Preparation::Fetching {
                            done,
                            total: Some(total),
                        } if total > 0 => {
                            let tenth = done * 10 / total;
                            if tenth != last {
                                eprintln!(
                                    "音声認識モデルのファイルを取得している: {}%",
                                    tenth * 10
                                );
                                last = tenth;
                            }
                        }
                        _ => {}
                    }
                    if Instant::now() >= deadline {
                        return Err("音声認識モデルの用意が時間内に終わらない".to_string());
                    }
                }
                Asr::Local(local)
            }
        };

        if let Llm::Local(local) = &llm {
            let mut told = false;
            while !local.is_ready() {
                if !told {
                    eprintln!("言語モデルのファイルの用意を待っている(なければ取得する)");
                    told = true;
                }
                if Instant::now() >= deadline {
                    return Err("言語モデルのファイルの用意が時間内に終わらない".to_string());
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }

        Ok(Pipeline {
            asr,
            rules: fluo_rules::create(),
            llm,
            hints: dictionary.words(),
            dictionary,
            llm_used: false,
        })
    }

    /// 発話 1 つを通す。層が「用意なし」を返したときは、続けても同じなので `Err` を返す。
    pub fn process(
        &mut self,
        utterance: &Utterance,
        entry: &Entry,
        sampler: &Sampler,
    ) -> Result<Output, String> {
        let mut output = Output::default();
        let started = Instant::now();

        // 音声認識。
        let hints = &self.hints;
        let asr = &mut self.asr;
        let phase = if self.llm_used {
            Phase::Asr
        } else {
            Phase::AsrBeforeLlm
        };
        let result = sampler.during(phase, || match asr {
            Asr::Local(local) => local.transcribe(utterance, hints),
            Asr::Cloud(cloud) => cloud.transcribe(utterance, hints),
            Asr::Stub => Ok(RawText::new(entry.asr_reference.clone())),
        });
        output.asr = started.elapsed();
        let raw = match result {
            Ok(raw) => raw,
            Err(error) if error.kind == ErrorKind::NotReady => {
                return Err(format!("音声認識の用意がない: {}", error));
            }
            Err(error) => {
                output.total = started.elapsed();
                output.error = Some(error.to_string());
                return Ok(output);
            }
        };
        output.raw = raw.as_str().to_string();
        if raw.is_blank() {
            // 制御部は、生テキストが空なら何も貼り付けない。
            output.total = started.elapsed();
            output.note = "blank_raw".to_string();
            return Ok(output);
        }

        // 規則整形。
        let rules_started = Instant::now();
        let ruled = self.rules.format(&raw, &self.dictionary);
        output.rules = rules_started.elapsed();
        let ruled = match ruled {
            Ok(ruled) => ruled,
            Err(error) => {
                output.total = started.elapsed();
                output.error = Some(error.to_string());
                return Ok(output);
            }
        };
        output.ruled = ruled.as_str().to_string();
        output.formatted = output.ruled.clone();
        if ruled.is_blank() {
            output.total = started.elapsed();
            output.note = "blank_ruled".to_string();
            return Ok(output);
        }

        // LLM 整形。失敗したときは、規則整形までの結果を使う。
        let llm_started = Instant::now();
        let dictionary = &self.dictionary;
        match &mut self.llm {
            Llm::Off | Llm::Stub => {}
            Llm::Local(local) => {
                let report = sampler.during(Phase::Llm, || {
                    local.format_report(ruled.as_str(), dictionary)
                });
                match report {
                    Ok(report) => {
                        let text = report.text();
                        if !text.trim().is_empty() {
                            output.formatted = text;
                        }
                        output.llm_load = report.load;
                        output.note = chunk_note(&report.chunks);
                    }
                    Err(error) if error.kind == ErrorKind::NotReady => {
                        return Err(format!("LLM 整形の用意がない: {}", error));
                    }
                    Err(error) => output.note = format!("llm_error={}", error.kind.as_str()),
                }
            }
            Llm::Cloud(cloud) => {
                let result = sampler.during(Phase::Llm, || cloud.format(&ruled, dictionary));
                match result {
                    Ok(text) if !text.is_blank() => output.formatted = text.into_string(),
                    Ok(_) => output.note = "llm_blank".to_string(),
                    Err(error) if error.kind == ErrorKind::NotReady => {
                        return Err(format!("LLM 整形の用意がない: {}", error));
                    }
                    Err(error) => output.note = format!("llm_error={}", error.kind.as_str()),
                }
            }
        }
        if !matches!(self.llm, Llm::Off | Llm::Stub) {
            self.llm_used = true;
            output.llm = llm_started.elapsed();
        }
        output.total = started.elapsed();
        Ok(output)
    }
}

/// まとまりごとの扱いを数えて、短い文字列にする。
fn chunk_note(chunks: &[fluo_llm::ChunkResult]) -> String {
    let count = |matches: fn(&ChunkOutcome) -> bool| {
        chunks
            .iter()
            .filter(|chunk| matches(&chunk.outcome))
            .count()
    };
    let mut note = format!(
        "chunks={} formatted={} rejected={} timed_out={} failed={}",
        chunks.len(),
        count(|o| matches!(o, ChunkOutcome::Formatted)),
        count(|o| matches!(o, ChunkOutcome::Rejected(_))),
        count(|o| matches!(o, ChunkOutcome::TimedOut)),
        count(|o| matches!(o, ChunkOutcome::Failed)),
    );
    for chunk in chunks {
        if let ChunkOutcome::Rejected(reason) = chunk.outcome {
            note.push_str(&format!(" reason={}", reason.as_str()));
        }
    }
    note
}

/// 評価用のユーザー辞書を読む。
pub fn load_dictionary(path: &Path) -> Result<UserDictionary, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {}", path.display(), error))?;
    fluo_config::parse_dictionary(&text).map_err(|error| format!("{}: {}", path.display(), error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script;

    fn setup(asr: AsrChoice, llm: LlmChoice) -> Setup {
        Setup {
            name: "test".to_string(),
            asr,
            asr_model: None,
            asr_provider: None,
            llm,
            llm_model: None,
        }
    }

    #[test]
    fn config_follows_the_setup() {
        let config = setup(AsrChoice::Local, LlmChoice::Off).config();
        assert_eq!(config.asr.place, Place::Local);

        let mut cloud = setup(AsrChoice::Cloud, LlmChoice::Cloud);
        cloud.asr_provider = Some("openai".to_string());
        cloud.asr_model = Some("gpt-transcribe".to_string());
        let config = cloud.config();
        assert_eq!(config.asr.place, Place::Cloud);
        assert_eq!(config.asr.cloud_provider, "openai");
        assert_eq!(config.asr.cloud_model, "gpt-transcribe");
        assert_eq!(config.llm.place, Place::Cloud);
        assert_eq!(cloud.asr_model_label(), "openai/gpt-transcribe");

        let mut local = setup(AsrChoice::Local, LlmChoice::Local);
        local.llm_model = Some("other".to_string());
        assert_eq!(local.config().llm.local_model, "other");
        assert_eq!(local.llm_model_label(), "other");
    }

    /// 代役の音声認識と、本物の規則整形を通す。モデルも通信も使わない。
    #[test]
    fn stub_layers_run_the_rules() {
        let paths = Paths::under(tempfile::tempdir().unwrap().path());
        let mut pipeline = Pipeline::prepare(
            &setup(AsrChoice::Stub, LlmChoice::Stub),
            &paths,
            UserDictionary::default(),
            Duration::from_secs(1),
        )
        .unwrap();
        let entries = script::parse(
            "[[utterance]]\nid = \"a\"\nkind = \"daily\"\nlength = 5\ntext = \"{えーっと、}明日は晴れです。\"\n",
        )
        .unwrap();
        let sampler = Sampler::start();
        let output = pipeline
            .process(&Utterance::new(vec![0.0; 16_000]), &entries[0], &sampler)
            .unwrap();
        assert_eq!(output.raw, "えーっと、明日は晴れです。");
        assert_eq!(output.formatted, "明日は晴れです。");
        assert!(output.error.is_none());
        assert_eq!(output.llm, Duration::ZERO);
    }
}
