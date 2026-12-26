//! 設定。設定ファイルとユーザー辞書の読み込み、既定値、変更の検知と読み直し、書き戻し。
//!
//! - 置き場所: `fluo_core::Paths::config_file`(既定は `~/.config/fluo/config.toml`)と
//!   `fluo_core::Paths::dictionary_file`(既定は `~/.config/fluo/dictionary.toml`)。
//! - 書式: どちらも TOML。設定ファイルは [`DEFAULT_CONFIG_TEXT`]、ユーザー辞書は
//!   [`DEFAULT_DICTIONARY_TEXT`] の形。書いていない項目は既定値になる。
//!   知らない項目、型の違う値、使えない値があるファイルは、誤りのあるファイルとして扱う。
//! - ファイルがないときは既定値で動く(誤りにしない)。
//! - 誤りのあるファイルは読み込まず、直前の中身のまま動き、[`Update::errors`] で誤りを伝える。
//! - 変更の検知: [`watch`] が一定の間隔でファイルの中身を読み、前回と違えば読み直す。
//!
//! API キーは設定ファイルに書かせない(知らない項目として誤りになる)。

use std::fs;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use fluo_core::{
    Component, Config, DictionaryEntry, ErrorKind, HotkeyCombo, HotkeyMode, LayerError, Paths,
    Place, PreviewConfig, RecordConfig, SettingChange, Settings, UserDictionary,
};
use toml::{Table, Value};

/// 変更を確かめる間隔の既定値。
pub const WATCH_INTERVAL: Duration = Duration::from_millis(500);

/// 最初の起動のときに置く設定ファイル。すべて既定値である。
pub const DEFAULT_CONFIG_TEXT: &str = r#"# Fluo config file. Fluo reloads it when you save.
# While it has an error, Fluo keeps the previous settings and shows the error in the menu bar.

[hotkey]
# Key combination. Join modifiers (ctrl, alt, shift, cmd) with +. Use one of these forms:
# - Two or more modifiers only ("ctrl+alt"). Pressing another key while holding them is
#   treated as a different shortcut and cancels the recording (nothing is pasted).
# - One or more modifiers and one other key ("ctrl+alt+space").
# - A mouse button, optionally with modifier keys ("mouse4", "ctrl+mouse3"). mouse1 (left) and
#   mouse2 (right) need at least one modifier key.
# Choose "Set Hotkey…" in the menu bar to record a new hotkey instead of editing this line.
keys = "ctrl+alt"
# "hold" (record while pressed) or "toggle" (press to start, press again to stop).
# With a modifiers-only combination, toggle switches when you release the keys.
mode = "hold"

[record]
# Maximum recording length in seconds. When reached, Fluo processes what it has. 1 to 3600.
max_seconds = 300
# Keep the recorded audio on disk (readable only by you) until it is processed, so nothing is
# lost when processing fails. Fluo retries once by itself; failed recordings stay in the menu
# bar under "Saved Recordings" for keep_days days (1 to 365), then are deleted.
save_audio = true
keep_days = 7

[asr]
# Where speech recognition runs: "local" or "cloud".
place = "local"
# Speech recognition model for local runs.
local_model = "large-v3-turbo"
# Cloud provider and model for speech recognition. Set the API key with `fluo key set <provider>`.
cloud_provider = "groq"
cloud_model = "whisper-large-v3-turbo"

[rules]
# Words to add to, and remove from, the filler list that rule-based formatting removes.
fillers_add = []
fillers_remove = []

[llm]
# Where LLM formatting runs: "local" or "cloud".
place = "local"
# Language model for local runs.
local_model = "qwen3-4b"
# Cloud provider and language model.
cloud_provider = "anthropic"
cloud_model = "claude-haiku-5-5"

[sound]
# Play a sound when recording starts and stops.
enabled = true

[preview]
# Show a small live transcript at the bottom of the screen while recording. It is shown only when
# a local speech recognition model is on this Mac (also when speech recognition runs in the cloud).
# The text that is pasted is still the formatted text made after recording stops.
enabled = true
# How opaque the background of the live transcript is, in percent (0 to 100). 100 hides the window
# behind completely; lower lets it show through more. The text stays solid. You can also set it
# with the slider in the menu bar. Drag the window to one of nine places on the screen (corners,
# edges, center); Fluo keeps the place.
opacity = 40

[history]
# Keep the formatted text in History (menu bar > History) so you can copy it again. Fluo keeps the
# newest 50 for 7 days, only on this Mac, and never from password fields. Turning this off also
# clears the history.
enabled = true
"#;

/// 最初の起動のときに置くユーザー辞書。中身は空である。
pub const DEFAULT_DICTIONARY_TEXT: &str = r#"# Fluo user dictionary. Fluo reloads it when you save.
# Write one [[entry]] block per word, and repeat the block for each more word.
# word is the spelling to output; readings are its readings or common misrecognitions (optional).
# To use the examples below, remove the leading '# ' of their lines.
#
# [[entry]]
# word = "Fluo"
# readings = ["フルオ", "ふるお"]
#
# [[entry]]
# word = "whisper.cpp"
# readings = ["ウィスパーシーピーピー"]
#
# [[entry]]
# word = "Kubernetes"
"#;

fn check_keys(table: &Table, place: &str, allowed: &[&str]) -> Result<(), String> {
    for key in table.keys() {
        if !allowed.contains(&key.as_str()) {
            let name = if place.is_empty() {
                key.clone()
            } else {
                format!("{}.{}", place, key)
            };
            return Err(format!("{} is not a known setting", name));
        }
    }
    Ok(())
}

fn get_table<'a>(root: &'a Table, name: &str) -> Result<Option<&'a Table>, String> {
    match root.get(name) {
        None => Ok(None),
        Some(Value::Table(table)) => Ok(Some(table)),
        Some(other) => Err(format!(
            "{} must be a table ([{}]), not {}",
            name,
            name,
            other.type_str()
        )),
    }
}

fn get_str<'a>(table: &'a Table, place: &str, key: &str) -> Result<Option<&'a str>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.as_str())),
        Some(other) => Err(format!(
            "{}.{} must be a string, not {}",
            place,
            key,
            other.type_str()
        )),
    }
}

fn get_name(table: &Table, place: &str, key: &str) -> Result<Option<String>, String> {
    match get_str(table, place, key)? {
        None => Ok(None),
        Some(text) if text.trim().is_empty() => Err(format!("{}.{} is empty", place, key)),
        Some(text) => Ok(Some(text.trim().to_string())),
    }
}

fn get_bool(table: &Table, place: &str, key: &str) -> Result<Option<bool>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(Value::Boolean(value)) => Ok(Some(*value)),
        Some(other) => Err(format!(
            "{}.{} must be true or false, not {}",
            place,
            key,
            other.type_str()
        )),
    }
}

fn get_place(table: &Table, place: &str, key: &str) -> Result<Option<Place>, String> {
    match get_str(table, place, key)? {
        None => Ok(None),
        Some(text) => Place::parse(text)
            .map(Some)
            .map_err(|message| format!("{}.{}: {}", place, key, message)),
    }
}

fn get_words(table: &Table, place: &str, key: &str) -> Result<Option<Vec<String>>, String> {
    let wrong = || format!("{}.{} must be an array of strings", place, key);
    match table.get(key) {
        None => Ok(None),
        Some(Value::Array(values)) => {
            let mut words = Vec::new();
            for value in values {
                match value {
                    Value::String(text) if !text.trim().is_empty() => {
                        words.push(text.trim().to_string())
                    }
                    Value::String(_) => {
                        return Err(format!("{}.{} contains an empty string", place, key))
                    }
                    _ => return Err(wrong()),
                }
            }
            Ok(Some(words))
        }
        Some(_) => Err(wrong()),
    }
}

/// 設定ファイルの中身を読む。書いていない項目は既定値になる。
pub fn parse_config(text: &str) -> Result<Config, String> {
    let root: Table = toml::from_str(text).map_err(|error| syntax_error(text, &error))?;
    check_keys(
        &root,
        "",
        &[
            "hotkey", "record", "asr", "rules", "llm", "sound", "preview", "history",
        ],
    )?;
    let mut config = Config::default();

    if let Some(table) = get_table(&root, "history")? {
        check_keys(table, "history", &["enabled"])?;
        if let Some(enabled) = get_bool(table, "history", "enabled")? {
            config.history.enabled = enabled;
        }
    }

    if let Some(table) = get_table(&root, "record")? {
        check_keys(table, "record", &["max_seconds", "save_audio", "keep_days"])?;
        if let Some(save) = get_bool(table, "record", "save_audio")? {
            config.record.save_audio = save;
        }
        match table.get("keep_days") {
            None => {}
            Some(Value::Integer(days))
                if (1..=i64::from(RecordConfig::KEEP_DAYS_LIMIT)).contains(days) =>
            {
                config.record.keep_days = *days as u32;
            }
            Some(_) => {
                return Err(format!(
                    "record.keep_days must be an integer from 1 to {}",
                    RecordConfig::KEEP_DAYS_LIMIT
                ))
            }
        }
        match table.get("max_seconds") {
            None => {}
            Some(Value::Integer(seconds))
                if (1..=i64::from(RecordConfig::MAX_SECONDS_LIMIT)).contains(seconds) =>
            {
                config.record.max_seconds = *seconds as u32;
            }
            Some(_) => {
                return Err(format!(
                    "record.max_seconds must be an integer from 1 to {}",
                    RecordConfig::MAX_SECONDS_LIMIT
                ))
            }
        }
    }

    if let Some(table) = get_table(&root, "rules")? {
        check_keys(table, "rules", &["fillers_add", "fillers_remove"])?;
        if let Some(words) = get_words(table, "rules", "fillers_add")? {
            config.rules.fillers_add = words;
        }
        if let Some(words) = get_words(table, "rules", "fillers_remove")? {
            config.rules.fillers_remove = words;
        }
    }

    if let Some(table) = get_table(&root, "sound")? {
        check_keys(table, "sound", &["enabled"])?;
        if let Some(enabled) = get_bool(table, "sound", "enabled")? {
            config.sound.enabled = enabled;
        }
    }

    if let Some(table) = get_table(&root, "preview")? {
        check_keys(table, "preview", &["enabled", "opacity"])?;
        if let Some(enabled) = get_bool(table, "preview", "enabled")? {
            config.preview.enabled = enabled;
        }
        match table.get("opacity") {
            None => {}
            Some(Value::Integer(percent))
                if (i64::from(PreviewConfig::OPACITY_MIN)..=100).contains(percent) =>
            {
                config.preview.opacity = *percent as u8;
            }
            Some(_) => {
                return Err(format!(
                    "preview.opacity must be an integer from {} to 100",
                    PreviewConfig::OPACITY_MIN
                ))
            }
        }
    }

    if let Some(table) = get_table(&root, "hotkey")? {
        check_keys(table, "hotkey", &["keys", "mode"])?;
        if let Some(text) = get_str(table, "hotkey", "keys")? {
            config.hotkey.combo =
                HotkeyCombo::parse(text).map_err(|message| format!("hotkey.keys: {}", message))?;
        }
        if let Some(text) = get_str(table, "hotkey", "mode")? {
            config.hotkey.mode =
                HotkeyMode::parse(text).map_err(|message| format!("hotkey.mode: {}", message))?;
        }
    }

    if let Some(table) = get_table(&root, "asr")? {
        check_keys(
            table,
            "asr",
            &["place", "local_model", "cloud_provider", "cloud_model"],
        )?;
        if let Some(place) = get_place(table, "asr", "place")? {
            config.asr.place = place;
        }
        if let Some(name) = get_name(table, "asr", "local_model")? {
            config.asr.local_model = name;
        }
        if let Some(name) = get_name(table, "asr", "cloud_provider")? {
            config.asr.cloud_provider = name;
        }
        if let Some(name) = get_name(table, "asr", "cloud_model")? {
            config.asr.cloud_model = name;
        }
    }

    if let Some(table) = get_table(&root, "llm")? {
        check_keys(
            table,
            "llm",
            &[
                // 以前の版が書いた LLM 整形のオン・オフ。LLM 整形は常に行うので、値は読まない。
                "enabled",
                "place",
                "local_model",
                "cloud_provider",
                "cloud_model",
            ],
        )?;
        if let Some(place) = get_place(table, "llm", "place")? {
            config.llm.place = place;
        }
        if let Some(name) = get_name(table, "llm", "local_model")? {
            config.llm.local_model = name;
        }
        if let Some(name) = get_name(table, "llm", "cloud_provider")? {
            config.llm.cloud_provider = name;
        }
        if let Some(name) = get_name(table, "llm", "cloud_model")? {
            config.llm.cloud_model = name;
        }
    }

    Ok(config)
}

/// TOML の書式の誤りを、メニューバー表示の 1 行に収まる短い文(「line 3: …」)にする。
fn syntax_error(text: &str, error: &toml::de::Error) -> String {
    let message = error.message().trim().replace('\n', " ");
    match error.span() {
        Some(span) => {
            let line = text[..span.start.min(text.len())].matches('\n').count() + 1;
            format!("line {}: {}", line, message)
        }
        None => message,
    }
}

/// ユーザー辞書の中身を読む。
pub fn parse_dictionary(text: &str) -> Result<UserDictionary, String> {
    let root: Table = toml::from_str(text).map_err(|error| syntax_error(text, &error))?;
    check_keys(&root, "", &["entry"])?;
    let mut dictionary = UserDictionary::default();
    let items = match root.get("entry") {
        None => return Ok(dictionary),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("entry must be written as [[entry]]".to_string()),
    };
    for (index, item) in items.iter().enumerate() {
        let place = format!("entry #{}", index + 1);
        let table = match item {
            Value::Table(table) => table,
            _ => return Err(format!("{} must be written as [[entry]]", place)),
        };
        check_keys(table, &place, &["word", "readings"])?;
        let word = match get_str(table, &place, "word")? {
            Some(text) if !text.trim().is_empty() => text.trim().to_string(),
            Some(_) => return Err(format!("{}: word is empty", place)),
            None => return Err(format!("{}: word is missing", place)),
        };
        let mut readings = Vec::new();
        match table.get("readings") {
            None => {}
            Some(Value::Array(values)) => {
                for value in values {
                    match value {
                        Value::String(text) if !text.trim().is_empty() => {
                            readings.push(text.trim().to_string())
                        }
                        Value::String(_) => {
                            return Err(format!("{}: readings contains an empty string", place))
                        }
                        _ => {
                            return Err(format!("{}: readings must be an array of strings", place))
                        }
                    }
                }
            }
            Some(_) => return Err(format!("{}: readings must be an array of strings", place)),
        }
        dictionary.entries.push(DictionaryEntry { word, readings });
    }
    Ok(dictionary)
}

/// ファイルを読んだ結果。`Ok(None)` はファイルがないこと、`Err` は読めないことを表す。
type Seen = Result<Option<String>, String>;

fn read_file(path: &Path) -> Seen {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn invalid(path: &Path, message: &str) -> LayerError {
    LayerError::new(
        Component::Config,
        ErrorKind::InvalidConfig,
        format!("{}: {}", file_name(path), message),
    )
}

/// 読み直した結果。設定の変更の検知が制御部へ伝える。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// いま効いている設定。誤りのあるファイルの分は、直前の中身のままである。
    pub settings: Settings,
    /// いま誤りのあるファイルごとのエラー。誤りがなければ空。
    pub errors: Vec<LayerError>,
}

/// 設定ファイルとユーザー辞書を読み、いま効いている中身を持つ。
#[derive(Debug)]
pub struct Store {
    paths: Paths,
    settings: Settings,
    config_seen: Option<Seen>,
    dictionary_seen: Option<Seen>,
    config_error: Option<LayerError>,
    dictionary_error: Option<LayerError>,
}

impl Store {
    /// 置き場所のファイルを読む。ファイルがなければ既定値、誤りがあれば既定値のまま
    /// [`Store::errors`] に誤りを持つ。
    pub fn load(paths: &Paths) -> Store {
        let mut store = Store {
            paths: paths.clone(),
            settings: Settings::default(),
            config_seen: None,
            dictionary_seen: None,
            config_error: None,
            dictionary_error: None,
        };
        store.refresh();
        store
    }

    /// いま効いている設定。
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// いま誤りのあるファイルごとのエラー。
    pub fn errors(&self) -> Vec<LayerError> {
        self.config_error
            .iter()
            .chain(self.dictionary_error.iter())
            .cloned()
            .collect()
    }

    /// いまの中身を [`Update`] にする。
    pub fn update(&self) -> Update {
        Update {
            settings: self.settings.clone(),
            errors: self.errors(),
        }
    }

    /// ファイルを読み、前回と中身が違えば読み直す。どちらかのファイルが変わっていれば
    /// `true` を返す(誤りのある中身に変わったときも `true`)。
    pub fn refresh(&mut self) -> bool {
        let mut changed = false;

        let path = self.paths.config_file();
        let seen = read_file(&path);
        if self.config_seen.as_ref() != Some(&seen) {
            changed = true;
            match &seen {
                Ok(None) => {
                    self.settings.config = Config::default();
                    self.config_error = None;
                }
                Ok(Some(text)) => match parse_config(text) {
                    Ok(config) => {
                        self.settings.config = config;
                        self.config_error = None;
                    }
                    Err(message) => self.config_error = Some(invalid(&path, &message)),
                },
                Err(message) => self.config_error = Some(invalid(&path, message)),
            }
            self.config_seen = Some(seen);
        }

        let path = self.paths.dictionary_file();
        let seen = read_file(&path);
        if self.dictionary_seen.as_ref() != Some(&seen) {
            changed = true;
            match &seen {
                Ok(None) => {
                    self.settings.dictionary = UserDictionary::default();
                    self.dictionary_error = None;
                }
                Ok(Some(text)) => match parse_dictionary(text) {
                    Ok(dictionary) => {
                        self.settings.dictionary = dictionary;
                        self.dictionary_error = None;
                    }
                    Err(message) => self.dictionary_error = Some(invalid(&path, &message)),
                },
                Err(message) => self.dictionary_error = Some(invalid(&path, message)),
            }
            self.dictionary_seen = Some(seen);
        }

        changed
    }
}

/// 設定ファイルとユーザー辞書がなければ、既定の中身で置く。あるファイルには触れない。
pub fn ensure_files(paths: &Paths) -> io::Result<()> {
    fs::create_dir_all(&paths.config_dir)?;
    let config_file = paths.config_file();
    if !config_file.exists() {
        fs::write(&config_file, DEFAULT_CONFIG_TEXT)?;
    }
    let dictionary_file = paths.dictionary_file();
    if !dictionary_file.exists() {
        fs::write(&dictionary_file, DEFAULT_DICTIONARY_TEXT)?;
    }
    Ok(())
}

/// 変更の検知を動かしているスレッド。手放すと止まる。
pub struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// 止めて、スレッドの終わりを待つ。
    pub fn stop(self) {}
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 変更の検知を始める。`interval` ごとにファイルを確かめ、変わっていれば読み直して
/// `on_update` を呼ぶ。`on_update` は検知のスレッドから呼ばれる。
pub fn watch(
    mut store: Store,
    interval: Duration,
    mut on_update: impl FnMut(Update) + Send + 'static,
) -> Watcher {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_in_thread = Arc::clone(&stop);
    let thread = thread::Builder::new()
        .name("fluo-config".to_string())
        .spawn(move || {
            while !stop_in_thread.load(Ordering::Relaxed) {
                if store.refresh() {
                    on_update(store.update());
                }
                thread::sleep(interval);
            }
        })
        .ok();
    Watcher { stop, thread }
}

/// メニューバー表示の項目で替えた設定を、設定ファイルに書き戻す。
///
/// ほかの項目、注釈、並びはそのまま残す。設定ファイルがなければ作る。
/// いまの設定ファイルに誤りがあるときは書かずにエラーを返す。
pub fn apply_change(paths: &Paths, change: SettingChange) -> Result<(), LayerError> {
    let path = paths.config_file();
    let text = match read_file(&path) {
        Ok(Some(text)) => text,
        Ok(None) => String::new(),
        Err(message) => return Err(invalid(&path, &message)),
    };
    parse_config(&text).map_err(|message| invalid(&path, &message))?;

    let mut document = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| invalid(&path, &error.to_string()))?;
    let (section, key, value) = match change {
        SettingChange::HotkeyMode(mode) => ("hotkey", "mode", toml_edit::value(mode.as_str())),
        SettingChange::HotkeyKeys(combo) => ("hotkey", "keys", toml_edit::value(combo.to_string())),
        SettingChange::AsrPlace(place) => ("asr", "place", toml_edit::value(place.as_str())),
        SettingChange::LlmPlace(place) => ("llm", "place", toml_edit::value(place.as_str())),
        SettingChange::PreviewOpacity(percent) => {
            ("preview", "opacity", toml_edit::value(i64::from(percent)))
        }
        SettingChange::HistoryEnabled(enabled) => ("history", "enabled", toml_edit::value(enabled)),
    };
    if !document.contains_key(section) {
        document[section] = toml_edit::table();
    }
    document[section][key] = value;
    let new_text = document.to_string();
    parse_config(&new_text).map_err(|message| invalid(&path, &message))?;

    let io_error = |error: io::Error| {
        LayerError::new(
            Component::Config,
            ErrorKind::Internal,
            format!("Could not write {}: {}", file_name(&path), error),
        )
    };
    fs::create_dir_all(&paths.config_dir).map_err(io_error)?;
    let temporary = paths.config_dir.join(".config.toml.tmp");
    fs::write(&temporary, new_text).map_err(io_error)?;
    fs::rename(&temporary, &path).map_err(io_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn temp_paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        fs::create_dir_all(&paths.config_dir).unwrap();
        (dir, paths)
    }

    #[test]
    fn old_llm_enabled_is_accepted_and_ignored() {
        // 以前の版の設定ファイルに残る LLM 整形のオン・オフは、誤りにせず読み飛ばす。
        for text in [
            "[llm]\nenabled = false\n",
            "[llm]\nenabled = true\n",
            "[llm]\nenabled = \"yes\"\n",
        ] {
            assert_eq!(parse_config(text).unwrap(), Config::default(), "{}", text);
        }
        let config = parse_config("[llm]\nenabled = false\nplace = \"cloud\"\n").unwrap();
        assert_eq!(config.llm.place, Place::Cloud);
    }

    #[test]
    fn reads_record_rules_and_sound() {
        let config = parse_config(
            "[record]\nmax_seconds = 60\n[rules]\nfillers_add = [\"ですね\"]\nfillers_remove = [\"まあ\", \"その\"]\n[sound]\nenabled = false\n",
        )
        .unwrap();
        assert_eq!(config.record.max_seconds, 60);
        assert!(config.record.save_audio);
        assert_eq!(config.record.keep_days, 7);
        let saving = parse_config("[record]\nsave_audio = false\nkeep_days = 30\n").unwrap();
        assert!(!saving.record.save_audio);
        assert_eq!(saving.record.keep_days, 30);
        for wrong in [
            "[record]\nkeep_days = 0\n",
            "[record]\nkeep_days = 366\n",
            "[record]\nsave_audio = 1\n",
        ] {
            assert!(parse_config(wrong).is_err(), "誤りにならない: {}", wrong);
        }
        assert_eq!(config.rules.fillers_add, vec!["ですね".to_string()]);
        assert_eq!(
            config.rules.fillers_remove,
            vec!["まあ".to_string(), "その".to_string()]
        );
        assert!(!config.sound.enabled);
        assert!(config.preview.enabled);
        assert!(
            !parse_config("[preview]\nenabled = false\n")
                .unwrap()
                .preview
                .enabled
        );

        assert_eq!(config.preview.opacity, PreviewConfig::OPACITY_DEFAULT);
        assert_eq!(
            parse_config("[preview]\nopacity = 75\n")
                .unwrap()
                .preview
                .opacity,
            75
        );

        for wrong in [
            "[preview]\nenabled = \"no\"\n",
            "[preview]\nopacity = -1\n",
            "[preview]\nopacity = 101\n",
            "[preview]\nopacity = 0.5\n",
            "[preview]\nlines = 2\n",
            "[record]\nmax_seconds = 0\n",
            "[record]\nmax_seconds = 3601\n",
            "[record]\nmax_seconds = \"60\"\n",
            "[rules]\nfillers_add = \"えー\"\n",
            "[rules]\nfillers_remove = [1]\n",
            "[rules]\nfillers_add = [\"\"]\n",
            "[sound]\nenabled = 1\n",
            "[sound]\nvolume = 1\n",
        ] {
            assert!(parse_config(wrong).is_err(), "誤りにならない: {}", wrong);
        }
    }

    #[test]
    fn empty_text_gives_defaults() {
        assert_eq!(parse_config("").unwrap(), Config::default());
        assert_eq!(parse_dictionary("").unwrap(), UserDictionary::default());
    }

    #[test]
    fn default_texts_give_defaults() {
        assert_eq!(
            parse_config(DEFAULT_CONFIG_TEXT).unwrap(),
            Config::default()
        );
        assert_eq!(
            parse_dictionary(DEFAULT_DICTIONARY_TEXT).unwrap(),
            UserDictionary::default()
        );
    }

    #[test]
    fn reads_every_item() {
        let config = parse_config(
            r#"
            [hotkey]
            keys = "cmd+shift+f5"
            mode = "toggle"

            [asr]
            place = "cloud"
            local_model = "kotoba-v2.0-q5"
            cloud_provider = "openai"
            cloud_model = "gpt-4o-mini-transcribe"

            [llm]
            place = "cloud"
            local_model = "gemma-3-4b"
            cloud_provider = "anthropic"
            cloud_model = "claude-haiku-5-5"
            "#,
        )
        .unwrap();
        assert_eq!(config.hotkey.combo.to_string(), "shift+cmd+f5");
        assert_eq!(config.hotkey.mode, HotkeyMode::Toggle);
        assert_eq!(config.asr.place, Place::Cloud);
        assert_eq!(config.asr.local_model, "kotoba-v2.0-q5");
        assert_eq!(config.asr.cloud_provider, "openai");
        assert_eq!(config.asr.cloud_model, "gpt-4o-mini-transcribe");
        assert_eq!(config.llm.place, Place::Cloud);
        assert_eq!(config.llm.local_model, "gemma-3-4b");
    }

    #[test]
    fn missing_items_keep_defaults() {
        let config = parse_config("[llm]\nplace = \"cloud\"\n").unwrap();
        assert_eq!(config.llm.place, Place::Cloud);
        assert_eq!(config.hotkey, Config::default().hotkey);
        assert_eq!(config.asr, Config::default().asr);
        assert_eq!(config.llm.local_model, Config::default().llm.local_model);
    }

    #[test]
    fn rejects_invalid_config() {
        let cases = [
            "[hotkey",
            "[hotkey]\nmode = \"push\"\n",
            "[hotkey]\nkeys = \"space\"\n",
            "[hotkey]\nkeys = \"ctrl\"\n",
            "[hotkey]\nkeys = 3\n",
            "[asr]\nplace = \"remote\"\n",
            "[asr]\nlocal_model = \"\"\n",
            "[llm]\napi_key = \"secret\"\n",
            "[unknown]\nvalue = 1\n",
            "hotkey = \"ctrl+alt+space\"\n",
        ];
        for case in cases {
            assert!(
                parse_config(case).is_err(),
                "誤りとして扱われない: {}",
                case
            );
        }
    }

    #[test]
    fn uncommented_default_dictionary_gives_three_entries() {
        let text: String = DEFAULT_DICTIONARY_TEXT
            .lines()
            .filter(|line| {
                line.starts_with("# [[")
                    || line.starts_with("# word =")
                    || line.starts_with("# readings =")
            })
            .map(|line| format!("{}\n", &line[2..]))
            .collect();
        let dictionary = parse_dictionary(&text).unwrap();
        assert_eq!(dictionary.entries.len(), 3);
        assert_eq!(dictionary.entries[2].word, "Kubernetes");
        assert!(dictionary.entries[2].readings.is_empty());
    }

    #[test]
    fn reads_dictionary() {
        let dictionary = parse_dictionary(
            r#"
            [[entry]]
            word = "Fluo"
            readings = ["フルオ", "ふるお"]

            [[entry]]
            word = "whisper.cpp"
            "#,
        )
        .unwrap();
        assert_eq!(
            dictionary.entries,
            vec![
                DictionaryEntry {
                    word: "Fluo".to_string(),
                    readings: vec!["フルオ".to_string(), "ふるお".to_string()],
                },
                DictionaryEntry {
                    word: "whisper.cpp".to_string(),
                    readings: vec![],
                },
            ]
        );
    }

    #[test]
    fn rejects_invalid_dictionary() {
        let cases = [
            "[[entry]]\nreadings = [\"フルオ\"]\n",
            "[[entry]]\nword = \"\"\n",
            "[[entry]]\nword = \"Fluo\"\nreadings = \"フルオ\"\n",
            "[[entry]]\nword = \"Fluo\"\nreadings = [1]\n",
            "[[entry]]\nword = \"Fluo\"\nnote = \"x\"\n",
            "entry = 1\n",
            "[[words]]\nword = \"Fluo\"\n",
        ];
        for case in cases {
            assert!(
                parse_dictionary(case).is_err(),
                "誤りとして扱われない: {}",
                case
            );
        }
    }

    #[test]
    fn dictionary_syntax_errors_are_one_line_with_the_line_number() {
        // 閉じていない引用符、かっこを付け忘れた読み、半角の引用符の代わりの全角の引用符。
        for (case, line) in [
            ("[[entry]]\nword = \"Fluo\nreadings = []\n", 2),
            (
                "[[entry]]\nword = \"Fluo\"\nreadings = \"フルオ\", \"ふるお\"\n",
                3,
            ),
            ("[[entry]]\nword = “Fluo”\n", 2),
        ] {
            let message = parse_dictionary(case).unwrap_err();
            assert!(!message.contains('\n'), "{}", message);
            assert!(
                message.starts_with(&format!("line {}: ", line)),
                "{}",
                message
            );
        }
    }

    #[test]
    fn missing_files_give_defaults_without_errors() {
        let (_dir, paths) = temp_paths();
        let store = Store::load(&paths);
        assert_eq!(store.settings(), &Settings::default());
        assert!(store.errors().is_empty());
    }

    #[test]
    fn invalid_config_file_keeps_previous_settings_and_reports_error() {
        let (_dir, paths) = temp_paths();
        fs::write(paths.config_file(), "[hotkey]\nmode = \"toggle\"\n").unwrap();
        let mut store = Store::load(&paths);
        assert_eq!(store.settings().config.hotkey.mode, HotkeyMode::Toggle);
        assert!(store.errors().is_empty());
        assert!(!store.refresh());

        // 誤りのある設定ファイルに書き換える。
        fs::write(
            paths.config_file(),
            "[hotkey]\nmode = \"push\"\n[llm]\nplace = \"cloud\"\n",
        )
        .unwrap();
        assert!(store.refresh());

        // 直前の設定のまま。誤りのあるファイルの、正しい項目も読み込まない。
        assert_eq!(store.settings().config.hotkey.mode, HotkeyMode::Toggle);
        assert_eq!(store.settings().config.llm.place, Place::Local);
        let update = store.update();
        assert_eq!(update.errors.len(), 1);
        assert_eq!(update.errors[0].component, Component::Config);
        assert_eq!(update.errors[0].kind, ErrorKind::InvalidConfig);
        assert!(update.errors[0].message.starts_with("config.toml: "));
        assert!(!store.refresh());

        // 直すと読み込まれ、エラーが消える。
        fs::write(paths.config_file(), "[llm]\nplace = \"cloud\"\n").unwrap();
        assert!(store.refresh());
        assert!(store.errors().is_empty());
        assert_eq!(store.settings().config.hotkey.mode, HotkeyMode::Hold);
        assert_eq!(store.settings().config.llm.place, Place::Cloud);
    }

    #[test]
    fn invalid_config_file_at_start_gives_defaults_and_error() {
        let (_dir, paths) = temp_paths();
        fs::write(paths.config_file(), "not toml at all [").unwrap();
        let store = Store::load(&paths);
        assert_eq!(store.settings(), &Settings::default());
        assert_eq!(store.errors().len(), 1);
    }

    #[test]
    fn invalid_dictionary_keeps_previous_dictionary_and_config_still_reloads() {
        let (_dir, paths) = temp_paths();
        fs::write(paths.dictionary_file(), "[[entry]]\nword = \"Fluo\"\n").unwrap();
        let mut store = Store::load(&paths);
        assert_eq!(
            store.settings().dictionary.words(),
            vec!["Fluo".to_string()]
        );

        fs::write(paths.dictionary_file(), "[[entry]]\nword = 1\n").unwrap();
        fs::write(paths.config_file(), "[llm]\nplace = \"cloud\"\n").unwrap();
        assert!(store.refresh());

        assert_eq!(
            store.settings().dictionary.words(),
            vec!["Fluo".to_string()]
        );
        assert_eq!(store.settings().config.llm.place, Place::Cloud);
        let errors = store.errors();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.starts_with("dictionary.toml: "));
    }

    #[test]
    fn removing_the_file_returns_to_defaults() {
        let (_dir, paths) = temp_paths();
        fs::write(paths.config_file(), "[llm]\nplace = \"cloud\"\n").unwrap();
        let mut store = Store::load(&paths);
        assert_eq!(store.settings().config.llm.place, Place::Cloud);
        fs::remove_file(paths.config_file()).unwrap();
        assert!(store.refresh());
        assert_eq!(store.settings().config, Config::default());
    }

    #[test]
    fn watch_reports_changes_and_errors() {
        let (_dir, paths) = temp_paths();
        let store = Store::load(&paths);
        let (sender, receiver) = mpsc::channel();
        let watcher = watch(store, Duration::from_millis(10), move |update| {
            let _ = sender.send(update);
        });
        let wait = Duration::from_secs(10);
        // 書きかけの中身を検知させないよう、別の名前で書いてから置き換える。
        let replace = |text: &str| {
            let temporary = paths.config_dir.join("config.toml.new");
            fs::write(&temporary, text).unwrap();
            fs::rename(&temporary, paths.config_file()).unwrap();
        };

        replace("[hotkey]\nmode = \"toggle\"\n");
        let update = receiver.recv_timeout(wait).unwrap();
        assert_eq!(update.settings.config.hotkey.mode, HotkeyMode::Toggle);
        assert!(update.errors.is_empty());

        replace("[hotkey]\nmode = \"push\"\n");
        let update = receiver.recv_timeout(wait).unwrap();
        assert_eq!(update.settings.config.hotkey.mode, HotkeyMode::Toggle);
        assert_eq!(update.errors.len(), 1);

        watcher.stop();
    }

    #[test]
    fn ensure_files_writes_defaults_once() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        ensure_files(&paths).unwrap();
        assert_eq!(
            fs::read_to_string(paths.config_file()).unwrap(),
            DEFAULT_CONFIG_TEXT
        );
        fs::write(paths.config_file(), "[llm]\nenabled = false\n").unwrap();
        ensure_files(&paths).unwrap();
        assert_eq!(
            fs::read_to_string(paths.config_file()).unwrap(),
            "[llm]\nenabled = false\n"
        );
        assert!(Store::load(&paths).errors().is_empty());
    }

    #[test]
    fn apply_change_keeps_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        ensure_files(&paths).unwrap();

        apply_change(&paths, SettingChange::HotkeyMode(HotkeyMode::Toggle)).unwrap();
        apply_change(&paths, SettingChange::AsrPlace(Place::Cloud)).unwrap();
        apply_change(&paths, SettingChange::LlmPlace(Place::Cloud)).unwrap();

        let text = fs::read_to_string(paths.config_file()).unwrap();
        assert!(text.starts_with(DEFAULT_CONFIG_TEXT.lines().next().unwrap()));
        assert!(text.contains("keys = \"ctrl+alt\""));
        let config = parse_config(&text).unwrap();
        assert_eq!(config.hotkey.mode, HotkeyMode::Toggle);
        assert_eq!(config.asr.place, Place::Cloud);
        assert_eq!(config.llm.place, Place::Cloud);
        assert_eq!(config.asr.local_model, Config::default().asr.local_model);
    }

    #[test]
    fn apply_change_writes_a_recorded_hotkey_and_keeps_the_comments() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        ensure_files(&paths).unwrap();
        for keys in ["ctrl+mouse4", "mouse5", "ctrl+shift+f5", "alt+cmd"] {
            let combo = HotkeyCombo::parse(keys).unwrap();
            apply_change(&paths, SettingChange::HotkeyKeys(combo)).unwrap();
            let text = fs::read_to_string(paths.config_file()).unwrap();
            assert!(text.contains(&format!("keys = \"{}\"", keys)), "{}", text);
            assert!(text.contains("Set Hotkey"), "the comment is gone: {}", text);
            assert_eq!(parse_config(&text).unwrap().hotkey.combo, combo);
        }
    }

    #[test]
    fn apply_change_writes_the_preview_opacity() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        ensure_files(&paths).unwrap();
        apply_change(&paths, SettingChange::PreviewOpacity(80)).unwrap();
        let text = fs::read_to_string(paths.config_file()).unwrap();
        assert!(text.contains("opacity = 80"), "{}", text);
        assert_eq!(parse_config(&text).unwrap().preview.opacity, 80);

        // 設定ファイルに [preview] がなくても書ける。
        fs::write(paths.config_file(), "[hotkey]\nmode = \"toggle\"\n").unwrap();
        apply_change(&paths, SettingChange::PreviewOpacity(20)).unwrap();
        let text = fs::read_to_string(paths.config_file()).unwrap();
        assert_eq!(parse_config(&text).unwrap().preview.opacity, 20);
        assert_eq!(parse_config(&text).unwrap().hotkey.mode, HotkeyMode::Toggle);
    }

    #[test]
    fn history_is_on_by_default_and_can_be_turned_off_from_the_menu() {
        assert!(parse_config(DEFAULT_CONFIG_TEXT).unwrap().history.enabled);
        assert!(parse_config("[history]\nenabled = \"no\"\n").is_err());
        assert!(parse_config("[history]\nlimit = 3\n").is_err());
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        ensure_files(&paths).unwrap();
        apply_change(&paths, SettingChange::HistoryEnabled(false)).unwrap();
        let text = fs::read_to_string(paths.config_file()).unwrap();
        assert!(!parse_config(&text).unwrap().history.enabled);
        assert!(text.contains("Turning this off also"), "{}", text);
    }

    #[test]
    fn apply_change_creates_the_file_and_refuses_an_invalid_one() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        apply_change(&paths, SettingChange::LlmPlace(Place::Cloud)).unwrap();
        let text = fs::read_to_string(paths.config_file()).unwrap();
        assert_eq!(parse_config(&text).unwrap().llm.place, Place::Cloud);

        fs::write(paths.config_file(), "[hotkey]\nmode = \"push\"\n").unwrap();
        let error = apply_change(&paths, SettingChange::LlmPlace(Place::Local)).unwrap_err();
        assert_eq!(error.kind, ErrorKind::InvalidConfig);
        assert_eq!(
            fs::read_to_string(paths.config_file()).unwrap(),
            "[hotkey]\nmode = \"push\"\n"
        );
    }
}
