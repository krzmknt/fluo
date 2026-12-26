//! 層が返すエラー。

use std::fmt;

/// エラーの出どころ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Component {
    Record,
    Asr,
    Rules,
    Llm,
    Paste,
    Hotkey,
    Menubar,
    Config,
    Control,
}

impl Component {
    /// ログに書く名前。
    pub fn as_str(self) -> &'static str {
        match self {
            Component::Record => "record",
            Component::Asr => "asr",
            Component::Rules => "rules",
            Component::Llm => "llm",
            Component::Paste => "paste",
            Component::Hotkey => "hotkey",
            Component::Menubar => "menubar",
            Component::Config => "config",
            Component::Control => "control",
        }
    }
}

/// エラーの種類。制御部はこれを見て扱いを決める。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// 権限がない(マイク権限、アクセシビリティ権限)。
    PermissionDenied,
    /// 機器が使えない(マイクがない、抜かれた、替わった)。
    DeviceUnavailable,
    /// 用意なし(モデルのファイルが未取得、読み込み前、層が未実装)。
    NotReady,
    /// 通信できない。
    Network,
    /// 時間切れ。
    Timeout,
    /// API キーが無効。
    Unauthorized,
    /// 利用の上限に達した。
    RateLimited,
    /// 意味改変の検査で結果を捨てた。
    Rejected,
    /// 登録できない(ホットキーの組合せが他のアプリと重なった)。
    Conflict,
    /// 設定ファイルまたはユーザー辞書に誤りがある。
    InvalidConfig,
    /// 外からの合図で止めた(途中の音声認識)。
    Cancelled,
    /// 上のどれでもない失敗。
    Internal,
}

impl ErrorKind {
    /// ログに書く名前。
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorKind::PermissionDenied => "permission_denied",
            ErrorKind::DeviceUnavailable => "device_unavailable",
            ErrorKind::NotReady => "not_ready",
            ErrorKind::Network => "network",
            ErrorKind::Timeout => "timeout",
            ErrorKind::Unauthorized => "unauthorized",
            ErrorKind::RateLimited => "rate_limited",
            ErrorKind::Rejected => "rejected",
            ErrorKind::Conflict => "conflict",
            ErrorKind::InvalidConfig => "invalid_config",
            ErrorKind::Cancelled => "cancelled",
            ErrorKind::Internal => "internal",
        }
    }
}

/// 層が返すエラー。
///
/// `message` はメニューバー表示とログに出る。発話の内容、生テキスト、整形済みテキスト、
/// API キーを入れてはならない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerError {
    pub component: Component,
    pub kind: ErrorKind,
    pub message: String,
}

impl LayerError {
    pub fn new(component: Component, kind: ErrorKind, message: impl Into<String>) -> Self {
        LayerError {
            component,
            kind,
            message: message.into(),
        }
    }

    /// 空の実装が返すエラー。
    pub fn not_implemented(component: Component) -> Self {
        LayerError::new(
            component,
            ErrorKind::NotReady,
            "This layer is not implemented yet",
        )
    }
}

impl fmt::Display for LayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}): {}",
            self.component.as_str(),
            self.kind.as_str(),
            self.message
        )
    }
}

impl std::error::Error for LayerError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_shows_component_kind_and_message() {
        let error = LayerError::new(Component::Asr, ErrorKind::Timeout, "時間切れ");
        assert_eq!(error.to_string(), "asr (timeout): 時間切れ");
    }
}
