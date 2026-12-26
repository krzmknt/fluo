//! 評価セットの台本を読み、録音の補助と、精度・遅延・メモリの計測を行う道具。
//!
//! 常駐アプリとは別のパッケージで、層のパッケージを書き換えずに、その呼び口だけを使う。
//! 使い方は `fluo-eval --help`、数え方は [`metrics`] の先頭に書いてある。

mod csv;
mod memory;
mod metrics;
mod pipeline;
mod record;
mod run;
mod script;
mod synth;
mod wav;

use std::path::PathBuf;
use std::time::Duration;

use fluo_core::Paths;

use pipeline::{AsrChoice, LlmChoice, Setup};

const HELP: &str = "\
fluo-eval: 評価セットの台本と計測の道具

使い方:
  fluo-eval script [--csv <ファイル>]
      台本の数(種類、長さ、フィラー入り、言い直し入り)を出す。--csv を付けると、発話ごとの
      話すとおりの文、音声認識の正解、整形済みテキストの正解、フィラーの一覧を csv に書く。

  fluo-eval record [--redo <id,id,…>] [--from <id>]
      台本を 1 発話ずつ表示して録音し、置き場所の <id>.wav に保存する。
      録音済みの発話は飛ばすので、やめたところから続きになる。

  fluo-eval run --name <構成の名前> [--asr local|cloud|stub] [--asr-model <名前>]
               [--asr-provider <事業者>] [--llm off|local|cloud|stub] [--llm-model <名前>]
               [--out <ディレクトリ>] [--ids <id,id,…>] [--latency-rounds <回数>]
               [--latency-per-length <件数>] [--candidate-threshold <0〜1>]
      録音した発話を構成に通し、文字誤り率、フィラー残存率、意味改変の候補、遅延、メモリを
      csv に出す。--asr と --llm の既定は local(完全ローカル)。stub は代役。
      結果は --out(既定は target/eval/<構成の名前>)に書く。

  fluo-eval compare --out <ファイル> <結果のディレクトリ>…
      構成ごとの結果を 1 つの csv に並べる。意味改変の件数は、それぞれの candidates.csv の
      altered の列(人が 1 か 0 を書く)から数える。

  fluo-eval synth --out <ディレクトリ> [--per-group <件数>] [--ids <id,id,…>] [--voice <声>]
      道具の確認用に、macOS の読み上げの機能で台本の一部を合成する(評価の結果には使わない)。

どのコマンドにも付けられる指定:
  --script <ファイル>       台本(既定はリポジトリの eval/script.toml)
  --dictionary <ファイル>   評価用のユーザー辞書(既定はリポジトリの eval/dictionary.toml)
  --recordings <ディレクトリ>
      録音した発話の置き場所。既定は環境変数 FLUO_EVAL_RECORDINGS、それもなければ
      ~/Library/Application Support/fluo/eval/recordings。リポジトリの中には置かない。
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match dispatch(&args) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("fluo-eval: {}", message);
            1
        }
    };
    std::process::exit(code);
}

/// 引数の並び。`--名前 値` と、名前のない値に分ける。
struct Args {
    options: Vec<(String, String)>,
    positional: Vec<String>,
}

impl Args {
    fn parse(args: &[String], allowed: &[&str]) -> Result<Args, String> {
        let mut options = Vec::new();
        let mut positional = Vec::new();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if let Some(name) = arg.strip_prefix("--") {
                if !allowed.contains(&name) {
                    return Err(format!(
                        "知らない指定: --{}(fluo-eval --help で使い方を出す)",
                        name
                    ));
                }
                let value = iter
                    .next()
                    .ok_or_else(|| format!("--{} の後ろに値が要る", name))?;
                options.push((name.to_string(), value.clone()));
            } else {
                positional.push(arg.clone());
            }
        }
        Ok(Args {
            options,
            positional,
        })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        self.get(name).map(PathBuf::from)
    }

    fn list(&self, name: &str) -> Option<Vec<String>> {
        self.get(name).map(|value| {
            value
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect()
        })
    }

    fn number<T: std::str::FromStr>(&self, name: &str) -> Result<Option<T>, String> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value
                .parse()
                .map(Some)
                .map_err(|_| format!("--{} の値が読めない: {}", name, value)),
        }
    }

    fn script(&self) -> PathBuf {
        self.path("script")
            .unwrap_or_else(script::default_script_path)
    }

    fn dictionary(&self) -> PathBuf {
        self.path("dictionary")
            .unwrap_or_else(script::default_dictionary_path)
    }

    /// 録音した発話の置き場所。
    fn recordings(&self) -> Result<PathBuf, String> {
        if let Some(path) = self.path("recordings") {
            return Ok(path);
        }
        if let Some(path) = std::env::var_os("FLUO_EVAL_RECORDINGS").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(path));
        }
        Ok(Paths::from_env()?.data_dir.join("eval").join("recordings"))
    }
}

const COMMON: [&str; 3] = ["script", "dictionary", "recordings"];

fn allowed(extra: &[&'static str]) -> Vec<&'static str> {
    COMMON
        .iter()
        .copied()
        .chain(extra.iter().copied())
        .collect()
}

fn dispatch(args: &[String]) -> Result<(), String> {
    let (command, rest) = match args.split_first() {
        Some((command, rest)) => (command.as_str(), rest),
        None => {
            print!("{}", HELP);
            return Ok(());
        }
    };
    match command {
        "--help" | "-h" | "help" => {
            print!("{}", HELP);
            Ok(())
        }
        "script" => {
            let args = Args::parse(rest, &allowed(&["csv"]))?;
            show_script(&args)
        }
        "record" => {
            let args = Args::parse(rest, &allowed(&["redo", "from"]))?;
            let entries = script::load(&args.script())?;
            record::run(
                &entries,
                &record::RecordOptions {
                    recordings: args.recordings()?,
                    redo: args.list("redo").unwrap_or_default(),
                    from: args.get("from").map(str::to_string),
                },
            )
        }
        "run" => {
            let args = Args::parse(
                rest,
                &allowed(&[
                    "name",
                    "asr",
                    "asr-model",
                    "asr-provider",
                    "llm",
                    "llm-model",
                    "out",
                    "ids",
                    "latency-rounds",
                    "latency-per-length",
                    "candidate-threshold",
                    "prepare-timeout",
                ]),
            )?;
            run::run(&run_options(&args)?)
        }
        "compare" => {
            let args = Args::parse(rest, &["out"])?;
            let out = args
                .path("out")
                .ok_or_else(|| "--out <ファイル> が要る".to_string())?;
            let directories: Vec<PathBuf> = args.positional.iter().map(PathBuf::from).collect();
            run::compare(&directories, &out)
        }
        "synth" => {
            let args = Args::parse(rest, &allowed(&["out", "per-group", "ids", "voice"]))?;
            let entries = script::load(&args.script())?;
            synth::run(
                &entries,
                &synth::SynthOptions {
                    out: args
                        .path("out")
                        .ok_or_else(|| "--out <ディレクトリ> が要る".to_string())?,
                    ids: args.list("ids"),
                    per_group: args.number("per-group")?.unwrap_or(2),
                    voice: args.get("voice").unwrap_or("Kyoko").to_string(),
                },
            )
        }
        other => Err(format!(
            "\"{}\" は知らないコマンドである(fluo-eval --help で使い方を出す)",
            other
        )),
    }
}

fn run_options(args: &Args) -> Result<run::RunOptions, String> {
    let name = args
        .get("name")
        .ok_or_else(|| "--name <構成の名前> が要る".to_string())?
        .to_string();
    if name.is_empty() || name.contains(['/', '\\']) {
        return Err("--name は、ディレクトリの名前に使える文字で書く".to_string());
    }
    let asr = match args.get("asr").unwrap_or("local") {
        "local" => AsrChoice::Local,
        "cloud" => AsrChoice::Cloud,
        "stub" => AsrChoice::Stub,
        other => return Err(format!("--asr は local、cloud、stub のどれか: {}", other)),
    };
    let llm = match args.get("llm").unwrap_or("local") {
        "off" => LlmChoice::Off,
        "local" => LlmChoice::Local,
        "cloud" => LlmChoice::Cloud,
        "stub" => LlmChoice::Stub,
        other => {
            return Err(format!(
                "--llm は off、local、cloud、stub のどれか: {}",
                other
            ))
        }
    };
    let threshold = args
        .number::<f64>("candidate-threshold")?
        .unwrap_or(metrics::DEFAULT_CANDIDATE_THRESHOLD);
    if !(0.0..=1.0).contains(&threshold) {
        return Err("--candidate-threshold は 0 から 1 のあいだで書く".to_string());
    }
    Ok(run::RunOptions {
        out: args
            .path("out")
            .unwrap_or_else(|| PathBuf::from("target/eval").join(&name)),
        setup: Setup {
            name,
            asr,
            asr_model: args.get("asr-model").map(str::to_string),
            asr_provider: args.get("asr-provider").map(str::to_string),
            llm,
            llm_model: args.get("llm-model").map(str::to_string),
        },
        script: args.script(),
        dictionary: args.dictionary(),
        recordings: args.recordings()?,
        ids: args.list("ids"),
        latency_rounds: args
            .number("latency-rounds")?
            .unwrap_or(run::MIN_LATENCY_ROUNDS),
        latency_per_length: args.number("latency-per-length")?,
        candidate_threshold: threshold,
        prepare_timeout: Duration::from_secs(args.number("prepare-timeout")?.unwrap_or(3600)),
    })
}

fn show_script(args: &Args) -> Result<(), String> {
    let path = args.script();
    let entries = script::load(&path)?;
    let dictionary = pipeline::load_dictionary(&args.dictionary())?;
    let stats = script::stats(&entries);
    println!("台本: {}", path.display());
    println!(
        "発話 {}(日常の話し言葉 {}、専門用語入り {})",
        stats.total, stats.daily, stats.technical
    );
    for (length, count) in script::LENGTHS.iter().zip(stats.by_length) {
        println!("  {:>2} 秒前後: {}", length, count);
    }
    println!(
        "フィラー入り {}、言い直し入り {}",
        stats.with_fillers, stats.with_restarts
    );
    println!(
        "文字数の合計 {}(1 秒に 6 文字で読むと約 {} 分)",
        stats.chars,
        stats.chars / 6 / 60
    );
    println!("評価用のユーザー辞書: {} 語", dictionary.entries.len());
    if let Some(out) = args.path("csv") {
        let header = [
            "id",
            "kind",
            "length",
            "spoken",
            "asr_reference",
            "formatted_reference",
            "fillers",
            "restarts",
        ];
        let rows: Vec<Vec<String>> = entries
            .iter()
            .map(|entry| {
                vec![
                    entry.id.clone(),
                    entry.kind.as_str().to_string(),
                    entry.length.to_string(),
                    entry.spoken.clone(),
                    entry.asr_reference.clone(),
                    entry.formatted_reference.clone(),
                    entry.fillers.join(" "),
                    entry.restarts.to_string(),
                ]
            })
            .collect();
        csv::write(&out, &header, &rows)?;
        println!("csv: {}", out.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn run_options_default_to_fully_local() {
        let args = Args::parse(
            &strings(&["--name", "local", "--recordings", "/tmp/r"]),
            &allowed(&["name"]),
        )
        .unwrap();
        let options = run_options(&args).unwrap();
        assert_eq!(options.setup.asr, AsrChoice::Local);
        assert_eq!(options.setup.llm, LlmChoice::Local);
        assert_eq!(options.out, PathBuf::from("target/eval/local"));
        assert_eq!(options.recordings, PathBuf::from("/tmp/r"));
        assert_eq!(options.latency_rounds, 5);
    }

    #[test]
    fn bad_arguments_are_errors() {
        assert!(Args::parse(&strings(&["--nope", "1"]), &["name"]).is_err());
        assert!(Args::parse(&strings(&["--name"]), &["name"]).is_err());
        let args = Args::parse(
            &strings(&["--name", "x", "--asr", "remote", "--recordings", "/tmp/r"]),
            &allowed(&["name", "asr"]),
        )
        .unwrap();
        assert!(run_options(&args).is_err());
        assert!(dispatch(&strings(&["unknown"])).is_err());
    }
}
