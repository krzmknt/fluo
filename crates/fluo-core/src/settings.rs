//! 設定の中身。
//!
//! 設定ファイルとユーザー辞書を読んでこの形にするのは設定のパッケージ(`fluo-config`)で、
//! 層はこの形だけを受け取る。

use crate::data::UserDictionary;
use crate::hotkey::{HotkeyCombo, HotkeyMode};
use crate::layers::Place;

/// ホットキーの設定。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HotkeyConfig {
    /// 組合せ。既定は Control と Option(修飾キーだけ)。
    pub combo: HotkeyCombo,
    /// 押下式かトグル式か。既定は押下式。
    pub mode: HotkeyMode,
}

/// 音声認識の設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsrConfig {
    /// 実行場所。既定はローカル実行。
    pub place: Place,
    /// ローカル実行で使う音声認識モデルの名前。使える名前は音声認識の層が決める。
    pub local_model: String,
    /// クラウド実行の事業者の名前。使える名前はクラウド実行のパッケージが決める。
    pub cloud_provider: String,
    /// クラウド実行で使う音声認識モデルの名前。
    pub cloud_model: String,
}

impl Default for AsrConfig {
    fn default() -> Self {
        AsrConfig {
            place: Place::Local,
            local_model: "large-v3-turbo".to_string(),
            cloud_provider: "groq".to_string(),
            cloud_model: "whisper-large-v3-turbo".to_string(),
        }
    }
}

/// LLM 整形の設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmConfig {
    /// 実行場所。既定はローカル実行。
    pub place: Place,
    /// ローカル実行で使う言語モデルの名前。使える名前は LLM 整形の層が決める。
    pub local_model: String,
    /// クラウド実行の事業者の名前。
    pub cloud_provider: String,
    /// クラウド実行で使う言語モデルの名前。
    pub cloud_model: String,
}

impl Default for LlmConfig {
    fn default() -> Self {
        LlmConfig {
            place: Place::Local,
            local_model: "qwen3-4b".to_string(),
            cloud_provider: "anthropic".to_string(),
            cloud_model: "claude-haiku-5-5".to_string(),
        }
    }
}

/// 録音の設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordConfig {
    /// 録音の上限の長さ(秒)。既定は 300 秒。
    pub max_seconds: u32,
    /// 録音した音声を、処理を終えるまでディスクに保存するか。既定はオン。
    pub save_audio: bool,
    /// 処理が失敗した音声を残す日数。既定は 7 日。
    pub keep_days: u32,
}

impl RecordConfig {
    /// 録音の上限の長さの既定(秒)。
    pub const DEFAULT_MAX_SECONDS: u32 = 300;
    /// 設定ファイルに書ける録音の上限の長さの最大(秒)。
    pub const MAX_SECONDS_LIMIT: u32 = 3600;
    /// 処理が失敗した音声を残す日数の既定。
    pub const DEFAULT_KEEP_DAYS: u32 = 7;
    /// 設定ファイルに書ける、残す日数の最大。
    pub const KEEP_DAYS_LIMIT: u32 = 365;
}

impl Default for RecordConfig {
    fn default() -> Self {
        RecordConfig {
            max_seconds: RecordConfig::DEFAULT_MAX_SECONDS,
            save_audio: true,
            keep_days: RecordConfig::DEFAULT_KEEP_DAYS,
        }
    }
}

/// 規則整形の設定。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RulesConfig {
    /// フィラーの一覧に足す語。
    pub fillers_add: Vec<String>,
    /// フィラーの一覧から外す語。
    pub fillers_remove: Vec<String>,
}

/// 音の設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundConfig {
    /// 録音の開始と終了を音で知らせるか。既定はオン。
    pub enabled: bool,
}

impl Default for SoundConfig {
    fn default() -> Self {
        SoundConfig { enabled: true }
    }
}

/// 途中経過の表示の設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewConfig {
    /// 録音中に途中経過の表示を出すか。既定はオン。
    pub enabled: bool,
    /// 途中経過の表示の背景の不透明度(パーセント)。0 から 100 まで。値がそのまま背景の
    /// 不透明度になり、100 は裏がまったく見えない。文字と印は薄めない。
    /// 既定は [`PreviewConfig::OPACITY_DEFAULT`](かなり薄め)。
    pub opacity: u8,
}

impl PreviewConfig {
    /// 不透明度の下限(パーセント)。
    pub const OPACITY_MIN: u8 = 0;
    /// 不透明度の既定(パーセント)。
    pub const OPACITY_DEFAULT: u8 = 40;
}

impl Default for PreviewConfig {
    fn default() -> Self {
        PreviewConfig {
            enabled: true,
            opacity: PreviewConfig::OPACITY_DEFAULT,
        }
    }
}

/// 履歴の設定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryConfig {
    /// 整形済みテキストを履歴に残すか。既定はオン。オフにすると、残してある履歴も消す。
    pub enabled: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        HistoryConfig { enabled: true }
    }
}

/// 設定ファイルの中身。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Config {
    pub hotkey: HotkeyConfig,
    pub record: RecordConfig,
    pub asr: AsrConfig,
    pub rules: RulesConfig,
    pub llm: LlmConfig,
    pub sound: SoundConfig,
    pub preview: PreviewConfig,
    pub history: HistoryConfig,
}

/// 設定ファイルとユーザー辞書を合わせたもの。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Settings {
    pub config: Config,
    pub dictionary: UserDictionary,
}

/// メニューバー表示の項目で替える設定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingChange {
    /// 押下式かトグル式か。
    HotkeyMode(HotkeyMode),
    /// ホットキーの組合せ(メニューバー表示から登録したもの)。
    HotkeyKeys(HotkeyCombo),
    /// 音声認識の実行場所。
    AsrPlace(Place),
    /// LLM 整形の実行場所。
    LlmPlace(Place),
    /// 途中経過の表示の不透明度(パーセント)。
    PreviewOpacity(u8),
    /// 履歴に残すか。
    HistoryEnabled(bool),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let config = Config::default();
        assert_eq!(config.hotkey.combo.to_string(), "ctrl+alt");
        assert_eq!(config.hotkey.mode, HotkeyMode::Hold);
        assert_eq!(config.asr.place, Place::Local);
        assert_eq!(config.llm.place, Place::Local);
        assert!(config.preview.enabled);
        assert_eq!(config.preview.opacity, 40);
        assert!(Settings::default().dictionary.entries.is_empty());
    }
}
