//! Fluo の常駐アプリ。
//!
//! 引数なしで起動すると常駐する。メインスレッドはメニューバー表示の待ち受けに明け渡し、
//! 録音、音声認識、整形、貼り付けは制御部のスレッドで動かす。

mod app;

use fluo_core::{log, Paths};

const HELP: &str = "\
fluo: voice input that formats your speech and pastes it

Usage:
  fluo              Start the menu bar app
  fluo paths        Show where the config file, user dictionary, model files and logs are
  fluo key <…>      Manage cloud API keys (set <provider>, remove <provider>, list)
  fluo --version    Show the version
  fluo --help       Show this help
";

fn main() {
    std::process::exit(run());
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => run_resident(),
        Some("paths") => print_paths(),
        Some("key") => fluo_cloud::run_key_command(&args[1..]),
        Some("--version") | Some("-V") => {
            println!("fluo {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("--help") | Some("-h") => {
            print!("{}", HELP);
            0
        }
        Some(other) => {
            eprintln!("fluo: unknown argument \"{}\"\n", other);
            eprint!("{}", HELP);
            2
        }
    }
}

fn resolve_paths() -> Result<Paths, i32> {
    Paths::from_env().map_err(|message| {
        eprintln!("fluo: {}", message);
        1
    })
}

fn print_paths() -> i32 {
    let paths = match resolve_paths() {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    println!("config     {}", paths.config_file().display());
    println!("dictionary {}", paths.dictionary_file().display());
    println!("models     {}", paths.models_dir().display());
    println!("log        {}", paths.log_file().display());
    0
}

fn run_resident() -> i32 {
    let paths = match resolve_paths() {
        Ok(paths) => paths,
        Err(code) => return code,
    };
    if let Err(error) = log::init(&paths.log_file()) {
        // ログが書けなくても常駐アプリは動かす。
        eprintln!(
            "fluo: could not open the log file {}: {}",
            paths.log_file().display(),
            error
        );
    }
    // 常駐アプリを同時に 2 つ起動させない。
    let _lock = match app::lock_single_instance(&paths) {
        Ok(lock) => Some(lock),
        Err(app::LockError::AlreadyRunning) => {
            log::info("app", "already running, exiting");
            eprintln!("fluo: Fluo is already running");
            // ログイン時の起動の仕組みが起動し直しを繰り返さないよう、成功として終わる。
            return 0;
        }
        Err(app::LockError::Io(error)) => {
            // 印を置けなくても常駐アプリは動かす。
            log::warn(
                "app",
                &format!("could not take the instance lock: {}", error),
            );
            None
        }
    };

    let memory = fluo_asr::catalog::physical_memory();
    log::info(
        "app",
        &format!(
            "started version={} memory_gb={}",
            env!("CARGO_PKG_VERSION"),
            memory.map_or("unknown".to_string(), |bytes| (bytes >> 30).to_string()),
        ),
    );

    let (asr_local, asr_monitor) = fluo_asr::create_with_monitor(&paths);
    let (llm_local, llm_monitor) = fluo_llm::create_with_monitor(&paths);
    let (menubar, feed) = fluo_menubar::create_with_feed(&paths);
    let parts = app::Parts {
        recorder: fluo_record::create(),
        asr_local,
        asr_cloud: fluo_cloud::create_transcriber(&paths),
        rules: fluo_rules::create(),
        llm_local,
        llm_cloud: fluo_cloud::create_formatter(&paths),
        paster: fluo_paste::create(),
        menubar,
        make_hotkey: Box::new(fluo_hotkey::create),
        feeder: Some(app::Feeder {
            feed,
            asr: asr_monitor,
            llm: llm_monitor,
        }),
        preview: Some(fluo_preview::create(&paths.data_dir)),
    };
    let result = app::run(
        &paths,
        parts,
        fluo_control::Options::default(),
        fluo_config::WATCH_INTERVAL,
    );
    match result {
        Ok(()) => {
            log::info("app", "stopped");
            0
        }
        Err(message) => {
            log::error("app", &format!("failed message={}", message));
            eprintln!("fluo: {}", message);
            1
        }
    }
}
