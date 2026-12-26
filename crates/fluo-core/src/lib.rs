//! 共通の部分。
//!
//! 制御部が各層を呼ぶ呼び口([`layers`])、受け渡すデータ([`data`])、
//! エラー([`error`])、状態([`status`])、ホットキーの組合せと通知([`hotkey`])、
//! 設定の中身([`settings`])、置き場所([`paths`])、ログ([`log`])を持つ。
//! 層のパッケージはここだけに依存し、互いには依存しない。

pub mod data;
pub mod error;
pub mod history;
pub mod hotkey;
pub mod layers;
pub mod log;
pub mod memory;
pub mod paths;
pub mod preview;
pub mod saved;
pub mod settings;
pub mod status;

pub use data::{DictionaryEntry, FormattedText, RawText, Recording, UserDictionary, Utterance};
pub use error::{Component, ErrorKind, LayerError};
pub use history::{History, HistoryEntry, HistoryOutcome};
pub use hotkey::{HotkeyCapture, HotkeyCombo, HotkeyMode, Trigger, TriggerSink};
pub use layers::{
    HotkeyLayer, LlmFormatter, MenubarEvent, MenubarLayer, PasteOutcome, Paster, Permission, Place,
    Readiness, Recorder, RuleFormatter, StatusSink, Transcriber,
};
pub use paths::Paths;
pub use preview::{Abort, NoPreview, Preview, PreviewSink};
pub use saved::{SavedEntry, SavedRecording, SavedRecordings};
pub use settings::{
    AsrConfig, Config, HistoryConfig, HotkeyConfig, LlmConfig, PreviewConfig, RecordConfig,
    RulesConfig, SettingChange, Settings, SoundConfig,
};
pub use status::{Notice, State, Status};
