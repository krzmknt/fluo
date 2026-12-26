//! 計測の本体。評価セットの発話を指定した構成に通し、精度、遅延、メモリを csv に出す。
//!
//! 出すファイル(`--out` のディレクトリの中):
//!
//! - `utterances.csv`: 発話ごとの文字誤り率、残ったフィラー、整形の差、層ごとの時間、文字列。
//! - `candidates.csv`: 意味改変の候補。人が `altered` の列に 1(意味改変)か 0(違う)を書く。
//! - `latency.csv`: 10 秒前後と 60 秒前後の発話を繰り返し通した、1 回ごとの時間。
//! - `latency_summary.csv`: 発話ごと、長さごとの、中央値と最大。
//! - `memory.csv`: 待機中、音声認識中、LLM 整形中のメモリの使用量。
//! - `summary.csv`: 構成 1 つを 1 行にまとめたもの。`compare` がこれを並べる。

use std::path::{Path, PathBuf};
use std::time::Duration;

use fluo_core::Paths;

use crate::csv;
use crate::memory::{megabytes, Phase, Sampler};
use crate::metrics::{self, Errors, FillerCount};
use crate::pipeline::{self, Output, Pipeline, Setup};
use crate::script::{self, Entry, Kind};
use crate::wav;

/// 遅延を計る長さの目安(秒)。
pub const LATENCY_LENGTHS: [u32; 2] = [10, 60];

/// 遅延の計測で、同じ発話を通す回数の下限。
pub const MIN_LATENCY_ROUNDS: usize = 5;

/// 計測の指定。
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub setup: Setup,
    /// 台本のファイル。
    pub script: PathBuf,
    /// 評価用のユーザー辞書。
    pub dictionary: PathBuf,
    /// 録音した発話の置き場所。`<id>.wav` を読む。
    pub recordings: PathBuf,
    /// 結果を書くディレクトリ。
    pub out: PathBuf,
    /// 通す発話の id。`None` はすべて。
    pub ids: Option<Vec<String>>,
    /// 遅延の計測で、同じ発話を通す回数。
    pub latency_rounds: usize,
    /// 遅延の計測で、長さごとに使う発話の数の上限。`None` はすべて。
    pub latency_per_length: Option<usize>,
    /// 意味改変の候補にする、整形の差のしきい値。
    pub candidate_threshold: f64,
    /// モデルの用意を待つ時間の上限。
    pub prepare_timeout: Duration,
}

/// `summary.csv` の見出し。
pub const SUMMARY_HEADER: &[&str] = &[
    "name",
    "asr",
    "asr_model",
    "llm",
    "llm_model",
    "utterances",
    "missing",
    "errors",
    "cer",
    "cer_daily",
    "cer_technical",
    "edits",
    "reference_chars",
    "fillers_total",
    "fillers_left",
    "filler_residual_rate",
    "alteration_candidates",
    "alterations_confirmed",
    "alterations_unjudged",
    "latency10_runs",
    "latency10_total_median_ms",
    "latency10_total_max_ms",
    "latency10_asr_median_ms",
    "latency10_rules_median_ms",
    "latency10_llm_median_ms",
    "latency60_runs",
    "latency60_total_median_ms",
    "latency60_total_max_ms",
    "latency60_asr_median_ms",
    "latency60_rules_median_ms",
    "latency60_llm_median_ms",
    "memory_idle_mb",
    "memory_asr_before_llm_mb",
    "memory_asr_mb",
    "memory_llm_mb",
    "memory_idle_after_mb",
];

/// `candidates.csv` の見出し。
pub const CANDIDATES_HEADER: &[&str] = &[
    "id",
    "kind",
    "length",
    "format_distance",
    "numbers_differ",
    "formatted_reference",
    "formatted",
    "raw",
    "altered",
    "comment",
];

/// 発話 1 つの精度。
struct Measured<'a> {
    entry: &'a Entry,
    duration: f64,
    output: Output,
    cer: Errors,
    fillers: FillerCount,
    format: Errors,
    numbers_differ: bool,
}

impl Measured<'_> {
    fn new(entry: &Entry, duration: f64, output: Output) -> Measured<'_> {
        Measured {
            entry,
            duration,
            cer: metrics::errors(&entry.asr_reference, &output.raw),
            fillers: metrics::fillers_left(
                &entry.fillers,
                &entry.formatted_reference,
                &output.formatted,
            ),
            format: metrics::errors(&entry.formatted_reference, &output.formatted),
            numbers_differ: metrics::numbers_differ(&entry.formatted_reference, &output.formatted),
            output,
        }
    }

    fn is_candidate(&self, threshold: f64) -> bool {
        self.output.error.is_some() || self.numbers_differ || self.format.rate() >= threshold
    }
}

/// 遅延の計測の 1 回分。
struct Round {
    id: String,
    length: u32,
    duration: f64,
    round: usize,
    output: Output,
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// 時間の並びの中央値と最大。
struct Spread {
    runs: usize,
    total: (Option<f64>, Option<f64>),
    asr: (Option<f64>, Option<f64>),
    rules: (Option<f64>, Option<f64>),
    llm: (Option<f64>, Option<f64>),
}

fn spread<'a>(rounds: impl Iterator<Item = &'a Round>) -> Spread {
    let outputs: Vec<&Output> = rounds
        .filter(|round| round.output.error.is_none())
        .map(|round| &round.output)
        .collect();
    let of = |pick: fn(&Output) -> Duration| {
        let values: Vec<f64> = outputs.iter().map(|output| ms(pick(output))).collect();
        (metrics::median(&values), metrics::maximum(&values))
    };
    Spread {
        runs: outputs.len(),
        total: of(|output| output.total),
        asr: of(|output| output.asr),
        rules: of(|output| output.rules),
        llm: of(|output| output.llm),
    }
}

/// 計測を行い、結果を書く。
pub fn run(options: &RunOptions) -> Result<(), String> {
    if options.latency_rounds < MIN_LATENCY_ROUNDS {
        return Err(format!(
            "遅延の計測は、同じ発話を {} 回以上通す(--latency-rounds)",
            MIN_LATENCY_ROUNDS
        ));
    }
    let entries = script::load(&options.script)?;
    let dictionary = pipeline::load_dictionary(&options.dictionary)?;
    if let Some(ids) = &options.ids {
        for id in ids {
            if !entries.iter().any(|entry| &entry.id == id) {
                return Err(format!("台本にない id: {}", id));
            }
        }
    }
    let selected: Vec<&Entry> = entries
        .iter()
        .filter(|entry| match &options.ids {
            Some(ids) => ids.contains(&entry.id),
            None => true,
        })
        .collect();
    let wav_path = |entry: &Entry| options.recordings.join(format!("{}.wav", entry.id));
    let present: Vec<&Entry> = selected
        .iter()
        .copied()
        .filter(|entry| wav_path(entry).is_file())
        .collect();
    let missing = selected.len() - present.len();
    if present.is_empty() {
        return Err(format!(
            "録音した発話がない: {}(<id>.wav を置く。置き場所は --recordings か FLUO_EVAL_RECORDINGS で指す)",
            options.recordings.display()
        ));
    }
    std::fs::create_dir_all(&options.out)
        .map_err(|error| format!("{}: {}", options.out.display(), error))?;

    let setup = &options.setup;
    eprintln!(
        "構成「{}」: 音声認識 {} {}、LLM 整形 {} {}",
        setup.name,
        setup.asr_label(),
        setup.asr_model_label(),
        setup.llm_label(),
        setup.llm_model_label()
    );
    eprintln!("発話: {} 件(録音のないもの {} 件)", present.len(), missing);

    let sampler = Sampler::start();
    let paths = Paths::from_env()?;
    let mut pipeline = Pipeline::prepare(setup, &paths, dictionary, options.prepare_timeout)?;
    sampler.rest(Phase::Idle, Duration::from_secs(1));

    // 精度。すべての発話を 1 回ずつ通す。
    let mut measured = Vec::with_capacity(present.len());
    for (index, entry) in present.iter().enumerate() {
        let utterance = wav::read(&wav_path(entry))?;
        let duration = utterance.duration().as_secs_f64();
        let output = pipeline.process(&utterance, entry, &sampler)?;
        eprintln!(
            "精度 {}/{} {}({:.1} 秒): {:.0} ms{}",
            index + 1,
            present.len(),
            entry.id,
            duration,
            ms(output.total),
            match &output.error {
                Some(error) => format!(" エラー {}", error),
                None => String::new(),
            }
        );
        measured.push(Measured::new(entry, duration, output));
    }

    // 遅延。10 秒前後と 60 秒前後の発話を、繰り返し通す。
    let mut rounds: Vec<Round> = Vec::new();
    for length in LATENCY_LENGTHS {
        let targets: Vec<&Entry> = present
            .iter()
            .copied()
            .filter(|entry| entry.length == length)
            .take(options.latency_per_length.unwrap_or(usize::MAX))
            .collect();
        for entry in targets {
            let utterance = wav::read(&wav_path(entry))?;
            let duration = utterance.duration().as_secs_f64();
            for round in 1..=options.latency_rounds {
                let output = pipeline.process(&utterance, entry, &sampler)?;
                rounds.push(Round {
                    id: entry.id.clone(),
                    length,
                    duration,
                    round,
                    output,
                });
            }
            let spread = spread(rounds.iter().filter(|round| round.id == entry.id));
            eprintln!(
                "遅延 {}({} 秒前後、{:.1} 秒)× {} 回: 中央値 {} ms、最大 {} ms",
                entry.id,
                length,
                duration,
                options.latency_rounds,
                csv::optional(spread.total.0, 0),
                csv::optional(spread.total.1, 0)
            );
        }
    }
    sampler.rest(Phase::IdleAfter, Duration::from_secs(1));

    write_utterances(&options.out.join("utterances.csv"), &measured)?;
    let candidates: Vec<&Measured> = {
        let mut list: Vec<&Measured> = measured
            .iter()
            .filter(|m| m.is_candidate(options.candidate_threshold))
            .collect();
        list.sort_by(|a, b| b.format.rate().total_cmp(&a.format.rate()));
        list
    };
    write_candidates(&options.out.join("candidates.csv"), &candidates)?;
    write_latency(&options.out, &rounds)?;
    write_memory(&options.out.join("memory.csv"), &sampler)?;
    let row = summary_row(
        options,
        &measured,
        missing,
        candidates.len(),
        &rounds,
        &sampler,
    );
    csv::write(
        &options.out.join("summary.csv"),
        SUMMARY_HEADER,
        &[row.clone()],
    )?;

    println!("結果: {}", options.out.display());
    for (name, value) in SUMMARY_HEADER.iter().zip(&row) {
        println!("  {:<28} {}", name, value);
    }
    Ok(())
}

fn write_utterances(path: &Path, measured: &[Measured]) -> Result<(), String> {
    let header = [
        "id",
        "kind",
        "length",
        "duration_s",
        "cer",
        "edits",
        "reference_chars",
        "fillers_total",
        "fillers_left",
        "format_distance",
        "numbers_differ",
        "asr_ms",
        "rules_ms",
        "llm_ms",
        "llm_load_ms",
        "total_ms",
        "note",
        "error",
        "raw",
        "formatted",
    ];
    let rows: Vec<Vec<String>> = measured
        .iter()
        .map(|m| {
            vec![
                m.entry.id.clone(),
                m.entry.kind.as_str().to_string(),
                m.entry.length.to_string(),
                csv::number(m.duration, 2),
                csv::number(m.cer.rate(), 4),
                m.cer.edits.to_string(),
                m.cer.reference_chars.to_string(),
                m.fillers.total.to_string(),
                m.fillers.left.to_string(),
                csv::number(m.format.rate(), 4),
                u8::from(m.numbers_differ).to_string(),
                csv::number(ms(m.output.asr), 1),
                csv::number(ms(m.output.rules), 2),
                csv::number(ms(m.output.llm), 1),
                csv::optional(m.output.llm_load.map(ms), 1),
                csv::number(ms(m.output.total), 1),
                m.output.note.clone(),
                m.output.error.clone().unwrap_or_default(),
                m.output.raw.clone(),
                m.output.formatted.clone(),
            ]
        })
        .collect();
    csv::write(path, &header, &rows)
}

fn write_candidates(path: &Path, candidates: &[&Measured]) -> Result<(), String> {
    let rows: Vec<Vec<String>> = candidates
        .iter()
        .map(|m| {
            vec![
                m.entry.id.clone(),
                m.entry.kind.as_str().to_string(),
                m.entry.length.to_string(),
                csv::number(m.format.rate(), 4),
                u8::from(m.numbers_differ).to_string(),
                m.entry.formatted_reference.clone(),
                m.output.formatted.clone(),
                m.output.raw.clone(),
                String::new(),
                String::new(),
            ]
        })
        .collect();
    csv::write(path, CANDIDATES_HEADER, &rows)
}

fn write_latency(out: &Path, rounds: &[Round]) -> Result<(), String> {
    let header = [
        "id",
        "length",
        "duration_s",
        "round",
        "asr_ms",
        "rules_ms",
        "llm_ms",
        "total_ms",
        "error",
    ];
    let rows: Vec<Vec<String>> = rounds
        .iter()
        .map(|round| {
            vec![
                round.id.clone(),
                round.length.to_string(),
                csv::number(round.duration, 2),
                round.round.to_string(),
                csv::number(ms(round.output.asr), 1),
                csv::number(ms(round.output.rules), 2),
                csv::number(ms(round.output.llm), 1),
                csv::number(ms(round.output.total), 1),
                round.output.error.clone().unwrap_or_default(),
            ]
        })
        .collect();
    csv::write(&out.join("latency.csv"), &header, &rows)?;

    let header = [
        "scope",
        "length",
        "duration_s",
        "runs",
        "total_median_ms",
        "total_max_ms",
        "asr_median_ms",
        "asr_max_ms",
        "rules_median_ms",
        "rules_max_ms",
        "llm_median_ms",
        "llm_max_ms",
    ];
    let line = |scope: &str, length: u32, duration: Option<f64>, spread: &Spread| {
        vec![
            scope.to_string(),
            length.to_string(),
            csv::optional(duration, 2),
            spread.runs.to_string(),
            csv::optional(spread.total.0, 1),
            csv::optional(spread.total.1, 1),
            csv::optional(spread.asr.0, 1),
            csv::optional(spread.asr.1, 1),
            csv::optional(spread.rules.0, 2),
            csv::optional(spread.rules.1, 2),
            csv::optional(spread.llm.0, 1),
            csv::optional(spread.llm.1, 1),
        ]
    };
    let mut rows = Vec::new();
    for length in LATENCY_LENGTHS {
        let of_length: Vec<&Round> = rounds.iter().filter(|r| r.length == length).collect();
        let mut ids: Vec<&str> = Vec::new();
        for round in &of_length {
            if !ids.contains(&round.id.as_str()) {
                ids.push(&round.id);
            }
        }
        for id in ids {
            let of_id: Vec<&Round> = of_length.iter().copied().filter(|r| r.id == id).collect();
            let duration = of_id.first().map(|round| round.duration);
            rows.push(line(id, length, duration, &spread(of_id.into_iter())));
        }
        if !of_length.is_empty() {
            rows.push(line("all", length, None, &spread(of_length.into_iter())));
        }
    }
    csv::write(&out.join("latency_summary.csv"), &header, &rows)
}

fn write_memory(path: &Path, sampler: &Sampler) -> Result<(), String> {
    let rows: Vec<Vec<String>> = memory_peaks(sampler)
        .iter()
        .map(|(name, description, peak)| {
            vec![
                name.to_string(),
                csv::optional(*peak, 1),
                description.to_string(),
            ]
        })
        .collect();
    csv::write(path, &["phase", "peak_mb", "description"], &rows)
}

/// 場面ごとのメモリの使用量の最大(名前、説明、メガバイト)。並びは `summary.csv` の列と同じ。
fn memory_peaks(sampler: &Sampler) -> [(&'static str, &'static str, Option<f64>); 5] {
    let peak = |phase: Phase| sampler.peak(phase).map(megabytes);
    let asr_before = peak(Phase::AsrBeforeLlm);
    let asr = match (asr_before, peak(Phase::Asr)) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    [
        (
            "idle",
            "待機中(用意を終えた直後。言語モデルは読み込む前)",
            peak(Phase::Idle),
        ),
        (
            "asr_before_llm",
            "音声認識中の最大(言語モデルを読み込む前)",
            asr_before,
        ),
        (
            "asr",
            "音声認識中の最大(言語モデルを抱えたままの分を含む)",
            asr,
        ),
        ("llm", "LLM 整形中の最大", peak(Phase::Llm)),
        (
            "idle_after",
            "待機中(発話を通した後。モデルを抱えたまま)",
            peak(Phase::IdleAfter),
        ),
    ]
}

fn summary_row(
    options: &RunOptions,
    measured: &[Measured],
    missing: usize,
    candidates: usize,
    rounds: &[Round],
    sampler: &Sampler,
) -> Vec<String> {
    let setup = &options.setup;
    let cer_of = |kind: Option<Kind>| {
        let (mut edits, mut chars) = (0, 0);
        for m in measured
            .iter()
            .filter(|m| kind.is_none_or(|k| m.entry.kind == k))
        {
            edits += m.cer.edits;
            chars += m.cer.reference_chars;
        }
        (edits, chars)
    };
    let (edits, chars) = cer_of(None);
    let rate_of = |(edits, chars): (usize, usize)| {
        if chars == 0 {
            String::new()
        } else {
            csv::number(metrics::rate(edits, chars), 4)
        }
    };
    let fillers_total: usize = measured.iter().map(|m| m.fillers.total).sum();
    let fillers_left: usize = measured.iter().map(|m| m.fillers.left).sum();
    let errors = measured.iter().filter(|m| m.output.error.is_some()).count();

    let mut row = vec![
        setup.name.clone(),
        setup.asr_label().to_string(),
        setup.asr_model_label(),
        setup.llm_label().to_string(),
        setup.llm_model_label(),
        measured.len().to_string(),
        missing.to_string(),
        errors.to_string(),
        rate_of((edits, chars)),
        rate_of(cer_of(Some(Kind::Daily))),
        rate_of(cer_of(Some(Kind::Technical))),
        edits.to_string(),
        chars.to_string(),
        fillers_total.to_string(),
        fillers_left.to_string(),
        if fillers_total == 0 {
            String::new()
        } else {
            csv::number(metrics::rate(fillers_left, fillers_total), 4)
        },
        candidates.to_string(),
        // 意味改変の件数は人が確定する。確定した数は compare が candidates.csv から数え直す。
        "0".to_string(),
        candidates.to_string(),
    ];
    for length in LATENCY_LENGTHS {
        let spread = spread(rounds.iter().filter(|round| round.length == length));
        row.push(spread.runs.to_string());
        row.push(csv::optional(spread.total.0, 1));
        row.push(csv::optional(spread.total.1, 1));
        row.push(csv::optional(spread.asr.0, 1));
        row.push(csv::optional(spread.rules.0, 2));
        row.push(csv::optional(spread.llm.0, 1));
    }
    for (_, _, peak) in memory_peaks(sampler) {
        row.push(csv::optional(peak, 1));
    }
    row
}

/// 構成ごとの結果(`summary.csv`)を 1 つの csv に並べる。
///
/// 意味改変の件数は、それぞれの `candidates.csv` の `altered` の列から数え直す
/// (1 は意味改変、空は未確定、それ以外は意味改変でない)。
pub fn compare(directories: &[PathBuf], out: &Path) -> Result<(), String> {
    if directories.is_empty() {
        return Err("並べる結果のディレクトリがない".to_string());
    }
    let column = |name: &str| SUMMARY_HEADER.iter().position(|header| *header == name);
    let mut rows = Vec::new();
    for directory in directories {
        let summary_path = directory.join("summary.csv");
        let summary = csv::read(&summary_path)?;
        let (header, row) = match summary.as_slice() {
            [header, row, ..] => (header, row),
            _ => return Err(format!("{}: 行がない", summary_path.display())),
        };
        // 見出しの名前で値を拾う(古い結果に列が足りなくても並べられる)。
        let mut out_row: Vec<String> = SUMMARY_HEADER
            .iter()
            .map(|name| {
                header
                    .iter()
                    .position(|h| h == name)
                    .and_then(|index| row.get(index).cloned())
                    .unwrap_or_default()
            })
            .collect();
        let candidates_path = directory.join("candidates.csv");
        if candidates_path.is_file() {
            let candidates = csv::read(&candidates_path)?;
            let altered = candidates
                .first()
                .and_then(|header| header.iter().position(|h| h == "altered"))
                .ok_or_else(|| format!("{}: altered の列がない", candidates_path.display()))?;
            let values: Vec<&str> = candidates[1..]
                .iter()
                .map(|row| row.get(altered).map(|v| v.trim()).unwrap_or(""))
                .collect();
            let confirmed = values.iter().filter(|value| **value == "1").count();
            let unjudged = values.iter().filter(|value| value.is_empty()).count();
            if let (Some(c), Some(u)) = (
                column("alterations_confirmed"),
                column("alterations_unjudged"),
            ) {
                out_row[c] = confirmed.to_string();
                out_row[u] = unjudged.to_string();
            }
        }
        rows.push(out_row);
    }
    csv::write(out, SUMMARY_HEADER, &rows)?;
    println!("並べた結果: {}", out.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{AsrChoice, LlmChoice};
    use fluo_core::Utterance;

    fn options(root: &Path) -> RunOptions {
        RunOptions {
            setup: Setup {
                name: "stub".to_string(),
                asr: AsrChoice::Stub,
                asr_model: None,
                asr_provider: None,
                llm: LlmChoice::Stub,
                llm_model: None,
            },
            script: script::default_script_path(),
            dictionary: script::default_dictionary_path(),
            recordings: root.join("recordings"),
            out: root.join("out"),
            ids: None,
            latency_rounds: 5,
            latency_per_length: None,
            candidate_threshold: metrics::DEFAULT_CANDIDATE_THRESHOLD,
            prepare_timeout: Duration::from_secs(5),
        }
    }

    fn column(rows: &[Vec<String>], name: &str) -> usize {
        rows[0].iter().position(|h| h == name).unwrap()
    }

    /// 代役の層で、道具の全体が通り、csv が出る。モデルも通信も使わない。
    #[test]
    fn runs_end_to_end_with_stub_layers() {
        let dir = tempfile::tempdir().unwrap();
        let options = options(dir.path());
        std::fs::create_dir_all(&options.recordings).unwrap();
        // d002: フィラー入りの 5 秒前後。d005: 言い直し入り。d016: 10 秒前後。d043: 60 秒前後。
        for id in ["d002", "d005", "d016", "d043"] {
            let path = options.recordings.join(format!("{}.wav", id));
            wav::write(&path, &Utterance::new(vec![0.1; 8_000])).unwrap();
        }
        run(&options).unwrap();

        let summary = csv::read(&options.out.join("summary.csv")).unwrap();
        assert_eq!(summary.len(), 2);
        assert_eq!(summary[0], SUMMARY_HEADER);
        let value = |name: &str| summary[1][column(&summary, name)].clone();
        assert_eq!(value("utterances"), "4");
        assert_eq!(value("missing"), "96");
        // 代役の音声認識は正解をそのまま返すので、文字誤り率は 0。
        assert_eq!(value("cer"), "0.0000");
        // 遅延は 10 秒前後と 60 秒前後の発話を 5 回ずつ。
        assert_eq!(value("latency10_runs"), "5");
        assert_eq!(value("latency60_runs"), "5");
        assert!(!value("latency10_total_median_ms").is_empty());
        assert!(!value("memory_idle_mb").is_empty());
        assert!(!value("memory_asr_mb").is_empty());

        // LLM 整形が代役(素通し)なので、言い直しが残る d005 は意味改変の候補に入る。
        let candidates = csv::read(&options.out.join("candidates.csv")).unwrap();
        assert_eq!(candidates[0], CANDIDATES_HEADER);
        assert!(candidates[1..].iter().any(|row| row[0] == "d005"));

        let utterances = csv::read(&options.out.join("utterances.csv")).unwrap();
        assert_eq!(utterances.len(), 5);
        let latency = csv::read(&options.out.join("latency.csv")).unwrap();
        assert_eq!(latency.len(), 11);
        let latency_summary = csv::read(&options.out.join("latency_summary.csv")).unwrap();
        // 発話ごとの行と、長さごとの行。
        assert_eq!(latency_summary.len(), 5);
        assert!(options.out.join("memory.csv").is_file());

        // 人が candidates.csv に答えを書いたあと、並べると件数が数え直される。
        let mut judged = candidates.clone();
        let altered = column(&candidates, "altered");
        judged[1][altered] = "1".to_string();
        let header: Vec<&str> = judged[0].iter().map(String::as_str).collect();
        csv::write(&options.out.join("candidates.csv"), &header, &judged[1..]).unwrap();
        let compared = dir.path().join("compare.csv");
        compare(&[options.out.clone(), options.out.clone()], &compared).unwrap();
        let rows = csv::read(&compared).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1][column(&rows, "alterations_confirmed")], "1");
        assert_eq!(
            rows[1][column(&rows, "alterations_unjudged")],
            (candidates.len() - 2).to_string()
        );
    }

    #[test]
    fn fewer_than_five_rounds_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut options = options(dir.path());
        options.latency_rounds = 4;
        assert!(run(&options).is_err());
    }

    #[test]
    fn no_recordings_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(run(&options(dir.path())).is_err());
    }
}
