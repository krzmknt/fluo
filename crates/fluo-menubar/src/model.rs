//! メニューバー表示が示す中身と、そこから項目の並びを作る規則。OS を使わない。

use std::time::Duration;

use fluo_core::{
    Config, ErrorKind, HistoryEntry, HistoryOutcome, HotkeyCombo, HotkeyMode, LayerError, Notice,
    Permission, Place, SavedEntry, SettingChange, State, Status,
};

/// 言語モデルの取得の進み具合。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelFetch {
    /// まだ何も知らされていない。項目を出さない。
    Unknown,
    /// 取得中。取得を終えたバイト数と、分かっていれば全体のバイト数。
    Fetching { done: u64, total: Option<u64> },
    /// 取得済み。
    Ready,
    /// 取得に失敗した。理由を添える。
    Failed(String),
}

/// 権限の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    pub microphone: Permission,
    pub accessibility: Permission,
}

impl Permissions {
    /// どちらも許可済みとして扱う。
    pub const GRANTED: Permissions = Permissions {
        microphone: Permission::Granted,
        accessibility: Permission::Granted,
    };
}

/// メニューバー表示が示す中身のすべて。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub status: Status,
    pub config: Config,
    pub permissions: Permissions,
    /// 音声認識のクラウド実行の事業者に、API キーが設定されているか。
    pub asr_key: bool,
    /// LLM 整形のクラウド実行の事業者に、API キーが設定されているか。
    pub llm_key: bool,
    pub model_fetch: ModelFetch,
    /// 音声認識モデルの取得の進み具合。
    pub asr_fetch: ModelFetch,
    /// 当月にクラウド実行へ送った発話の合計時間。
    pub cloud_usage: Duration,
    /// 録音の開始と終了を音で知らせるか。
    pub sounds: bool,
    /// ホットキーの登録を待っているか。
    pub recording_hotkey: bool,
    /// 直前のホットキーの登録が時間切れで終わったときの、理由の説明。次の登録を始めるまで出す。
    pub hotkey_setup_note: Option<String>,
    /// 履歴(新しいものが先頭)。
    pub history: Vec<HistoryEntry>,
    /// 処理が失敗して残っている、保存した音声(新しいものが先頭)。
    pub saved: Vec<SavedEntry>,
}

impl Default for Model {
    fn default() -> Self {
        Model {
            status: Status {
                state: State::Idle,
                last_error: None,
                config_error: None,
                notice: None,
                dictionary_words: 0,
            },
            config: Config::default(),
            permissions: Permissions::GRANTED,
            asr_key: false,
            llm_key: false,
            model_fetch: ModelFetch::Unknown,
            asr_fetch: ModelFetch::Unknown,
            cloud_usage: Duration::ZERO,
            sounds: true,
            recording_hotkey: false,
            hotkey_setup_note: None,
            history: Vec::new(),
            saved: Vec::new(),
        }
    }
}

/// ホットキーの登録が時間切れで終わったときの知らせ。`anything_read` は、組合せにならない
/// 入力(左クリックだけ、修飾キー 1 つだけなど)を読んだか。
pub fn hotkey_timeout_notification(anything_read: bool) -> Notification {
    let body = if anything_read {
        "Nothing usable was pressed in 30 seconds. A left or right click alone, a single modifier key, or a key without a modifier cannot be a hotkey."
    } else {
        "No key or mouse button was detected in 30 seconds. If Logi Options+ or another mouse app is running, it may be taking over that button: set the button back to its default in that app, or choose another button."
    };
    Notification {
        title: "Fluo: Hotkey not changed".to_string(),
        body: body.to_string(),
    }
}

/// 項目を選んだときに起きること。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 設定を替える。
    Change(SettingChange),
    /// マイク権限の案内を始める。
    GuideMicrophone,
    /// アクセシビリティ権限の案内を始める。
    GuideAccessibility,
    /// 設定ファイルを開く。
    OpenConfig,
    /// ユーザー辞書を開く。
    OpenDictionary,
    /// ホットキーの登録を始める。次に押された組合せを登録する。
    RecordHotkey,
    /// ホットキーの登録を取り消す。
    CancelHotkeyRecording,
    /// 履歴の 1 件(印は残した時刻)をクリップボードに置く。
    CopyHistory(u64),
    /// 履歴をすべて消す。
    ClearHistory,
    /// 処理が失敗して残っている、保存した音声の 1 件(印は録音を始めた時刻)をもう一度処理する。
    RetrySaved(u64),
    /// 常駐アプリを終える。
    Quit,
}

/// 履歴の 1 件の項目の名前の頭。後ろに印(残した時刻)を付ける。
const HISTORY_ENTRY_PREFIX: &str = "history-entry-";

/// 履歴の 1 件の項目の名前。
pub fn history_entry_id(at_ms: u64) -> String {
    format!("{}{}", HISTORY_ENTRY_PREFIX, at_ms)
}

/// 保存した音声の 1 件の項目の名前の頭。後ろに印(録音を始めた時刻)を付ける。
const SAVED_ENTRY_PREFIX: &str = "saved-recording-";

impl Action {
    /// OS の項目に付ける名前。印を持つ項目は印を付ける。
    pub fn menu_id(self) -> String {
        match self {
            Action::RetrySaved(id) => format!("{}{}", SAVED_ENTRY_PREFIX, id),
            Action::CopyHistory(at_ms) => history_entry_id(at_ms),
            other => other.id().to_string(),
        }
    }

    /// 項目の名前。OS の項目とこの値を結び付けるのに使う。
    pub fn id(self) -> &'static str {
        match self {
            Action::Change(SettingChange::HotkeyMode(HotkeyMode::Hold)) => "mode-hold",
            Action::Change(SettingChange::HotkeyMode(HotkeyMode::Toggle)) => "mode-toggle",
            Action::Change(SettingChange::AsrPlace(Place::Local)) => "asr-local",
            Action::Change(SettingChange::AsrPlace(Place::Cloud)) => "asr-cloud",
            Action::Change(SettingChange::LlmPlace(Place::Local)) => "llm-local",
            Action::Change(SettingChange::LlmPlace(Place::Cloud)) => "llm-cloud",
            // 項目にはしない(登録の結果は常駐アプリが書き戻す)。
            Action::Change(SettingChange::HotkeyKeys(_)) => "hotkey-keys",
            // 項目にはしない(スライダーの行が、離したときに直接伝える)。
            Action::Change(SettingChange::PreviewOpacity(_)) => "preview-opacity",
            Action::Change(SettingChange::HistoryEnabled(true)) => "history-on",
            Action::Change(SettingChange::HistoryEnabled(false)) => "history-off",
            // 項目の名前は [`history_entry_id`] で印を付けて作る。
            Action::CopyHistory(_) => "history-entry",
            Action::ClearHistory => "clear-history",
            // 項目の名前は [`Action::menu_id`] で印を付けて作る。
            Action::RetrySaved(_) => "saved-recording",
            Action::RecordHotkey => "record-hotkey",
            Action::CancelHotkeyRecording => "cancel-hotkey-recording",
            Action::GuideMicrophone => "guide-microphone",
            Action::GuideAccessibility => "guide-accessibility",
            Action::OpenConfig => "open-config",
            Action::OpenDictionary => "open-dictionary",
            Action::Quit => "quit",
        }
    }

    /// 項目の名前から引く。
    pub fn from_id(id: &str) -> Option<Action> {
        if let Some(mark) = id.strip_prefix(HISTORY_ENTRY_PREFIX) {
            return mark.parse().ok().map(Action::CopyHistory);
        }
        if let Some(mark) = id.strip_prefix(SAVED_ENTRY_PREFIX) {
            return mark.parse().ok().map(Action::RetrySaved);
        }
        ALL_ACTIONS.iter().copied().find(|action| action.id() == id)
    }
}

const ALL_ACTIONS: [Action; 16] = [
    Action::Change(SettingChange::HistoryEnabled(true)),
    Action::Change(SettingChange::HistoryEnabled(false)),
    Action::ClearHistory,
    Action::RecordHotkey,
    Action::CancelHotkeyRecording,
    Action::Change(SettingChange::HotkeyMode(HotkeyMode::Hold)),
    Action::Change(SettingChange::HotkeyMode(HotkeyMode::Toggle)),
    Action::Change(SettingChange::AsrPlace(Place::Local)),
    Action::Change(SettingChange::AsrPlace(Place::Cloud)),
    Action::Change(SettingChange::LlmPlace(Place::Local)),
    Action::Change(SettingChange::LlmPlace(Place::Cloud)),
    Action::GuideMicrophone,
    Action::GuideAccessibility,
    Action::OpenConfig,
    Action::OpenDictionary,
    Action::Quit,
];

/// 項目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// 読むだけの行。選べない。
    Label(String),
    /// 区切りの線。
    Separator,
    /// 選ぶと何かが起きる行。
    Button { action: Action, text: String },
    /// 印の付く行。`enabled` が偽なら選べない。
    Check {
        action: Action,
        text: String,
        checked: bool,
        enabled: bool,
    },
    /// 途中経過の表示の不透明度(パーセント)のスライダーの行。題と今の値(%)を添える。
    /// 動かしているあいだは見本を出し、離した値を設定に書き戻す。
    OpacitySlider { title: String, percent: u8 },
    /// 履歴の行。選ぶと下の一覧が開く。一覧には案内、1 件ずつの行(選ぶとクリップボードへ。
    /// 全文はツールチップ)、履歴に残すかの印の行、全消去の行が並ぶ。
    History { saving: bool, rows: Vec<HistoryRow> },
}

/// 履歴の 1 件の行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRow {
    /// 印(残した時刻)。
    pub at_ms: u64,
    /// 行に出す文(時刻と先頭の部分)。
    pub text: String,
    /// 全文。ツールチップに出す。
    pub full: String,
}

/// 履歴の行の題。
pub const HISTORY_TITLE: &str = "History";
/// 履歴の一覧の先頭の案内。
pub const HISTORY_HINT: &str = "Choose one to copy it, then press ⌘V to paste";
/// 履歴がないときの行。
pub const HISTORY_EMPTY: &str = "No history yet";
/// 履歴に残さない設定のときの行。
pub const HISTORY_OFF: &str = "History is off";
/// 履歴に残すかの印の行。
pub const HISTORY_SAVE: &str = "Save History";
/// 全消去の行。
pub const HISTORY_CLEAR: &str = "Clear History";

/// 履歴の行に出す先頭の部分の文字数。
const HISTORY_PREVIEW_CHARS: usize = 40;

/// 残した時刻を、利用者の時刻で「12/15 14:05」の形にする。
pub fn history_time_label(at_ms: u64) -> String {
    #[cfg(unix)]
    {
        let seconds = (at_ms / 1000) as libc::time_t;
        // SAFETY: tm は呼び出しのあいだだけ使う、ゼロで埋めた構造体である。
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        let ok = unsafe { !libc::localtime_r(&seconds, &mut tm).is_null() };
        if ok {
            return format!(
                "{}/{} {:02}:{:02}",
                tm.tm_mon + 1,
                tm.tm_mday,
                tm.tm_hour,
                tm.tm_min
            );
        }
    }
    let minutes = at_ms / 60_000;
    format!("{:02}:{:02} UTC", minutes / 60 % 24, minutes % 60)
}

/// 履歴の 1 件の行の文。時刻、先頭の部分、貼り付けられなかったときはその旨。
pub fn history_row_text(entry: &HistoryEntry) -> String {
    let single_line = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut preview: String = single_line.chars().take(HISTORY_PREVIEW_CHARS).collect();
    if single_line.chars().count() > HISTORY_PREVIEW_CHARS {
        preview.push('…');
    }
    let mark = match entry.outcome {
        HistoryOutcome::Pasted => "",
        HistoryOutcome::Copied | HistoryOutcome::LeftOnClipboard => " (not pasted)",
        HistoryOutcome::Failed => " (paste failed)",
    };
    format!("{}  {}{}", history_time_label(entry.at_ms), preview, mark)
}

impl Item {
    /// スライダーの値だけを除いて同じか。値だけが違うなら、並びを作り直さずに値を合わせる
    /// (開いている一覧を閉じないように)。
    pub fn same_except_slider(a: &[Item], b: &[Item]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|pair| match pair {
                (Item::OpacitySlider { title: x, .. }, Item::OpacitySlider { title: y, .. }) => {
                    x == y
                }
                (x, y) => x == y,
            })
    }

    /// 並びの中のスライダーの値。
    pub fn slider_percent(items: &[Item]) -> Option<u8> {
        items.iter().find_map(|item| match item {
            Item::OpacitySlider { percent, .. } => Some(*percent),
            _ => None,
        })
    }
}

/// 不透明度のスライダーの行の題。
pub const OPACITY_TITLE: &str = "Preview Opacity";

/// 状態の名前。
pub fn state_label(state: State) -> &'static str {
    match state {
        State::Idle => "Idle",
        State::Recording => "Recording",
        State::Processing => "Processing",
        State::Error => "Error",
    }
}

/// 行に収まる長さに切る。
fn shorten(text: &str) -> String {
    const LIMIT: usize = 80;
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= LIMIT {
        return single_line;
    }
    let mut cut: String = single_line.chars().take(LIMIT - 1).collect();
    cut.push('…');
    cut
}

fn error_text(error: &LayerError) -> String {
    shorten(&error.message)
}

/// 直近の発話についての知らせの行。
fn notice_label(notice: Notice) -> &'static str {
    match notice {
        Notice::LeftOnClipboard => "Could not paste. The formatted text is on the clipboard",
        Notice::Copied => "Last recording: no text field. The formatted text is on the clipboard",
        Notice::NoSpeech => "Last recording: no speech detected. Nothing was pasted",
        Notice::EmptyText => "Last recording: no words recognized. Nothing was pasted",
        Notice::Cancelled => {
            "Last recording: cancelled (another key was pressed with the hotkey). Nothing was pasted"
        }
    }
}

/// 合計時間を「12 分 5 秒」の形にする。
pub fn duration_label(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60);
    if hours > 0 {
        format!("{} h {} min", hours, minutes)
    } else if minutes > 0 {
        format!("{} min {} s", minutes, rest)
    } else {
        format!("{} s", rest)
    }
}

/// バイト数を「1.2 GB」の形にする。
fn size_label(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let bytes = bytes as f64;
    if bytes >= GB {
        format!("{:.1} GB", bytes / GB)
    } else {
        format!("{:.0} MB", bytes / MB)
    }
}

fn model_fetch_label(name: &str, fetch: &ModelFetch) -> Option<String> {
    let text = match fetch {
        ModelFetch::Unknown => return None,
        ModelFetch::Fetching {
            done,
            total: Some(total),
        } if *total > 0 => {
            let percent = (*done).min(*total) * 100 / *total;
            format!(
                "downloading {}% ({} / {})",
                percent,
                size_label(*done),
                size_label(*total)
            )
        }
        ModelFetch::Fetching { done, .. } => format!("downloading ({})", size_label(*done)),
        ModelFetch::Ready => "downloaded".to_string(),
        ModelFetch::Failed(reason) => format!("download failed ({})", shorten(reason)),
    };
    Some(format!("{}: {}", name, text))
}

/// 保存した音声の一覧に出す件数の上限。
const SAVED_ROWS: usize = 5;

/// 処理が失敗して残っている、保存した音声の行。ないときは何も出さない。
fn saved_items(saved: &[SavedEntry]) -> Vec<Item> {
    if saved.is_empty() {
        return Vec::new();
    }
    let mut items = vec![Item::Label(format!(
        "Saved recordings not processed ({}). Choose one to process it again:",
        saved.len()
    ))];
    for entry in saved.iter().take(SAVED_ROWS) {
        items.push(Item::Button {
            action: Action::RetrySaved(entry.id),
            text: format!(
                "Process Again: {} ({})",
                history_time_label(entry.id),
                duration_label(entry.duration)
            ),
        });
    }
    items
}

fn place_items(
    layer: &str,
    place: Place,
    has_key: bool,
    change: fn(Place) -> SettingChange,
) -> [Item; 2] {
    let cloud_text = if has_key {
        format!("{}: Cloud", layer)
    } else {
        format!("{}: Cloud (API key not set)", layer)
    };
    [
        Item::Check {
            action: Action::Change(change(Place::Local)),
            text: format!("{}: Local", layer),
            // API キーがなければ、設定がクラウド実行でもローカル実行で動く。
            checked: place == Place::Local || !has_key,
            enabled: true,
        },
        Item::Check {
            action: Action::Change(change(Place::Cloud)),
            text: cloud_text,
            checked: place == Place::Cloud && has_key,
            enabled: has_key,
        },
    ]
}

/// 組合せを、項目に出す形(`Control+Option+Space`、`Mouse Button 4`)にする。
pub fn hotkey_label(combo: &HotkeyCombo) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (on, name) in [
        (combo.ctrl, "Control"),
        (combo.alt, "Option"),
        (combo.shift, "Shift"),
        (combo.cmd, "Command"),
    ] {
        if on {
            parts.push(name.to_string());
        }
    }
    if !combo.key.is_empty() {
        let key = match combo.key {
            "space" => "Space".to_string(),
            "tab" => "Tab".to_string(),
            "return" => "Return".to_string(),
            "escape" => "Esc".to_string(),
            "delete" => "Delete".to_string(),
            "up" => "↑".to_string(),
            "down" => "↓".to_string(),
            "left" => "←".to_string(),
            "right" => "→".to_string(),
            other => other.to_uppercase(),
        };
        parts.push(key);
    }
    match combo.button {
        Some(1) => parts.push("Left Click".to_string()),
        Some(2) => parts.push("Right Click".to_string()),
        Some(3) => parts.push("Middle Button".to_string()),
        Some(n) => parts.push(format!("Mouse Button {}", n)),
        None => {}
    }
    parts.join("+")
}

/// ユーザー辞書を開く項目の文言。いま効いている語の数を添える(例を `#` のまま残して
/// 空になっていることに気づけるように)。
fn dictionary_label(words: usize) -> String {
    match words {
        0 => "Open User Dictionary (no words)".to_string(),
        1 => "Open User Dictionary (1 word)".to_string(),
        n => format!("Open User Dictionary ({} words)", n),
    }
}

/// 項目の並びを作る。
pub fn items(model: &Model) -> Vec<Item> {
    let mut items = vec![Item::Label(format!(
        "Fluo: {}",
        state_label(model.status.state)
    ))];

    // 知らせること: 直近のエラー、設定の誤り、知らせ、足りない権限。
    if let Some(error) = &model.status.last_error {
        items.push(Item::Label(format!("Last error: {}", error_text(error))));
    }
    if let Some(error) = &model.status.config_error {
        items.push(Item::Label(format!("Config error: {}", error_text(error))));
    }
    if let Some(notice) = model.status.notice {
        items.push(Item::Label(notice_label(notice).to_string()));
    }
    if model.permissions.microphone != Permission::Granted {
        items.push(Item::Button {
            action: Action::GuideMicrophone,
            text: "Allow Microphone Access…".to_string(),
        });
    }
    if model.permissions.accessibility != Permission::Granted {
        items.push(Item::Button {
            action: Action::GuideAccessibility,
            text: "Allow Accessibility Access…".to_string(),
        });
    }
    items.extend(saved_items(&model.saved));

    // 履歴。
    items.push(Item::Separator);
    let saving = model.config.history.enabled;
    items.push(Item::History {
        saving,
        rows: model
            .history
            .iter()
            .map(|entry| HistoryRow {
                at_ms: entry.at_ms,
                text: history_row_text(entry),
                full: entry.text.clone(),
            })
            .collect(),
    });

    // よく替える設定。
    items.push(Item::Separator);
    if model.recording_hotkey {
        items.push(Item::Label(
            "Press the new hotkey or mouse button… (Esc to cancel)".to_string(),
        ));
        items.push(Item::Button {
            action: Action::CancelHotkeyRecording,
            text: "Cancel Hotkey Setup".to_string(),
        });
    } else {
        items.push(Item::Button {
            action: Action::RecordHotkey,
            text: format!(
                "Set Hotkey… (now: {})",
                hotkey_label(&model.config.hotkey.combo)
            ),
        });
        if let Some(note) = &model.hotkey_setup_note {
            items.push(Item::Label(note.clone()));
        }
    }
    for (mode, text) in [
        (HotkeyMode::Hold, "Hotkey: Hold (record while pressed)"),
        (
            HotkeyMode::Toggle,
            "Hotkey: Toggle (press to start and stop)",
        ),
    ] {
        items.push(Item::Check {
            action: Action::Change(SettingChange::HotkeyMode(mode)),
            text: text.to_string(),
            checked: model.config.hotkey.mode == mode,
            enabled: true,
        });
    }
    items.push(Item::Separator);
    items.extend(place_items(
        "Speech recognition",
        model.config.asr.place,
        model.asr_key,
        SettingChange::AsrPlace,
    ));
    items.extend(place_items(
        "LLM formatting",
        model.config.llm.place,
        model.llm_key,
        SettingChange::LlmPlace,
    ));

    // 途中経過の表示の不透明度。スライダー 1 行で、今の値(%)を添える。
    items.push(Item::Separator);
    items.push(Item::OpacitySlider {
        title: OPACITY_TITLE.to_string(),
        percent: model.config.preview.opacity,
    });

    // 進み具合と利用の量。
    items.push(Item::Separator);
    if let Some(text) = model_fetch_label("Speech model", &model.asr_fetch) {
        items.push(Item::Label(text));
    }
    if let Some(text) = model_fetch_label("Language model", &model.model_fetch) {
        items.push(Item::Label(text));
    }
    items.push(Item::Label(format!(
        "Audio sent to the cloud this month: {}",
        duration_label(model.cloud_usage)
    )));

    // ファイルと終了。
    items.push(Item::Separator);
    items.push(Item::Button {
        action: Action::OpenConfig,
        text: "Open Config File".to_string(),
    });
    items.push(Item::Button {
        action: Action::OpenDictionary,
        text: dictionary_label(model.status.dictionary_words),
    });
    items.push(Item::Separator);
    items.push(Item::Button {
        action: Action::Quit,
        text: "Quit Fluo".to_string(),
    });
    items
}

/// 録音の開始と終了を知らせる音。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Start,
    End,
}

/// 通知で知らせること。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub body: String,
}

/// 状態が `before` から `after` に変わったときに鳴らす音。
pub fn sound_for(before: State, after: State) -> Option<Sound> {
    match (before, after) {
        (State::Recording, State::Recording) => None,
        (_, State::Recording) => Some(Sound::Start),
        (State::Recording, _) => Some(Sound::End),
        _ => None,
    }
}

/// 状態が `before` から `after` に変わったときに出す通知。
/// ホットキーの登録に失敗したとき、権限が足りずに録音を始めなかったとき、ほかのエラーを
/// 示し始めたとき、貼り付けできずクリップボードに残したときに出す。
/// 取り消しと、貼り付けるものがなかったとき(「発話なし」、言葉を聞き取れなかった)では
/// 出さない(前者は他のショートカットを押すたびに出るため、後者は途中経過の表示で知らせるため)。
pub fn notifications_for(before: &Status, after: &Status) -> Vec<Notification> {
    let mut notifications = Vec::new();
    if let Some(error) = &after.last_error {
        let is_new = before.last_error.as_ref() != Some(error);
        // ほかのエラー。エラーの絵は数秒で待機に戻るので、理由を通知でも知らせる。
        let shown_now = after.state == State::Error && (before.state != State::Error || is_new);
        if shown_now
            && !matches!(
                error.kind,
                ErrorKind::Conflict | ErrorKind::PermissionDenied
            )
        {
            notifications.push(Notification {
                title: "Fluo: Error".to_string(),
                body: error_text(error),
            });
        }
        if is_new && error.kind == ErrorKind::Conflict {
            notifications.push(Notification {
                title: "Fluo: Could not register the hotkey".to_string(),
                body: error_text(error),
            });
        }
        // 権限が足りずに録音を始めなかった。足りない権限だけを書いた文で案内する。
        if is_new && error.kind == ErrorKind::PermissionDenied {
            notifications.push(Notification {
                title: "Fluo: Permission needed".to_string(),
                body: error_text(error),
            });
        }
    }
    if after.notice == Some(Notice::LeftOnClipboard) && before.notice != after.notice {
        notifications.push(Notification {
            title: "Fluo: Could not paste".to_string(),
            body: "The formatted text is on the clipboard. Press Command-V to paste it".to_string(),
        });
    }
    // 話し声がなかったとき(「発話なし」、言葉を聞き取れなかった)は通知しない。途中経過の
    // 表示を震わせて知らせ、メニューの直近の結果の行に残す。
    notifications
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluo_core::{Component, PreviewConfig};

    fn find_check(items: &[Item], wanted: Action) -> (bool, bool, String) {
        items
            .iter()
            .find_map(|item| match item {
                Item::Check {
                    action,
                    text,
                    checked,
                    enabled,
                } if *action == wanted => Some((*checked, *enabled, text.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{:?} の項目がない", wanted))
    }

    fn labels(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Label(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    fn has_button(items: &[Item], wanted: Action) -> bool {
        items
            .iter()
            .any(|item| matches!(item, Item::Button { action, .. } if *action == wanted))
    }

    #[test]
    fn dictionary_item_shows_the_number_of_words() {
        let text = |model: &Model| {
            items(model)
                .into_iter()
                .find_map(|item| match item {
                    Item::Button {
                        action: Action::OpenDictionary,
                        text,
                    } => Some(text),
                    _ => None,
                })
                .unwrap()
        };
        let mut model = Model::default();
        assert_eq!(text(&model), "Open User Dictionary (no words)");
        model.status.dictionary_words = 1;
        assert_eq!(text(&model), "Open User Dictionary (1 word)");
        model.status.dictionary_words = 3;
        assert_eq!(text(&model), "Open User Dictionary (3 words)");
    }

    #[test]
    fn action_ids_round_trip() {
        let mut seen = std::collections::HashSet::new();
        for action in ALL_ACTIONS {
            assert!(seen.insert(action.id()));
            assert_eq!(Action::from_id(action.id()), Some(action));
        }
        assert_eq!(Action::from_id("nothing"), None);
        assert_eq!(
            Action::from_id(&history_entry_id(1_765_000_000_123)),
            Some(Action::CopyHistory(1_765_000_000_123))
        );
        assert_eq!(Action::from_id("history-entry-x"), None);
    }

    #[test]
    fn saved_recordings_are_listed_and_can_be_chosen() {
        let mut model = Model::default();
        assert!(!items(&model)
            .iter()
            .any(|item| matches!(item, Item::Button { action: Action::RetrySaved(_), .. })));
        model.saved = (0..7)
            .map(|i| SavedEntry {
                id: 1_765_000_000_000 - i,
                duration: Duration::from_secs(125),
            })
            .collect();
        let rows: Vec<(Action, String)> = items(&model)
            .into_iter()
            .filter_map(|item| match item {
                Item::Button { action: action @ Action::RetrySaved(_), text } => Some((action, text)),
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].0, Action::RetrySaved(1_765_000_000_000));
        assert!(rows[0].1.ends_with("(2 min 5 s)"), "{}", rows[0].1);
        let id = rows[0].0.menu_id();
        assert_eq!(Action::from_id(&id), Some(rows[0].0));
    }

    #[test]
    fn history_rows_show_the_start_and_keep_the_full_text() {
        let long = "あ".repeat(60);
        let mut model = Model::default();
        model.history = vec![
            HistoryEntry {
                at_ms: 2,
                outcome: HistoryOutcome::Failed,
                text: "短い\n文".to_string(),
            },
            HistoryEntry {
                at_ms: 1,
                outcome: HistoryOutcome::Pasted,
                text: long.clone(),
            },
        ];
        let rows = items(&model)
            .into_iter()
            .find_map(|item| match item {
                Item::History { saving, rows } => {
                    assert!(saving);
                    Some(rows)
                }
                _ => None,
            })
            .expect("履歴の行がない");
        assert_eq!(rows.len(), 2);
        assert!(rows[0].text.ends_with("短い 文 (paste failed)"), "{}", rows[0].text);
        assert!(rows[1].text.ends_with(&format!("{}…", "あ".repeat(40))));
        assert_eq!(rows[1].full, long);
        assert_eq!(rows[1].at_ms, 1);
    }

    #[test]
    fn default_model_shows_the_defaults() {
        let items = items(&Model::default());
        assert_eq!(items[0], Item::Label("Fluo: Idle".to_string()));
        // LLM 整形の項目は実行場所の 2 つだけで、オン・オフの項目はない。
        let llm_actions: Vec<Action> = items
            .iter()
            .filter_map(|item| match item {
                Item::Check { action, text, .. } if text.starts_with("LLM") => Some(*action),
                _ => None,
            })
            .collect();
        assert_eq!(
            llm_actions,
            vec![
                Action::Change(SettingChange::LlmPlace(Place::Local)),
                Action::Change(SettingChange::LlmPlace(Place::Cloud)),
            ]
        );
        let (hold, _, _) = find_check(
            &items,
            Action::Change(SettingChange::HotkeyMode(HotkeyMode::Hold)),
        );
        let (toggle, _, _) = find_check(
            &items,
            Action::Change(SettingChange::HotkeyMode(HotkeyMode::Toggle)),
        );
        assert!(hold && !toggle);
        assert!(has_button(&items, Action::OpenConfig));
        assert!(has_button(&items, Action::OpenDictionary));
        assert_eq!(
            items.last(),
            Some(&Item::Button {
                action: Action::Quit,
                text: "Quit Fluo".to_string()
            })
        );
        // 許可済みの権限は案内しない。エラーも知らせもない。
        assert!(!has_button(&items, Action::GuideMicrophone));
        assert!(!has_button(&items, Action::GuideAccessibility));
        assert_eq!(
            labels(&items),
            vec!["Fluo: Idle", "Audio sent to the cloud this month: 0 s"]
        );
    }

    #[test]
    fn preview_opacity_is_one_slider_with_the_current_value() {
        let mut model = Model::default();
        let before = items(&model);
        let sliders = before
            .iter()
            .filter(|item| matches!(item, Item::OpacitySlider { .. }))
            .count();
        assert_eq!(sliders, 1);
        assert_eq!(
            Item::slider_percent(&before),
            Some(PreviewConfig::OPACITY_DEFAULT)
        );
        assert!(!labels(&before).iter().any(|text| text.contains("Opacity")));

        // 設定ファイルで書いた値もそのまま出す。値だけが違う並びは作り直さない。
        model.config.preview.opacity = 75;
        let after = items(&model);
        assert_eq!(Item::slider_percent(&after), Some(75));
        assert!(Item::same_except_slider(&before, &after));
        assert_ne!(before, after);
        model.config.hotkey.mode = HotkeyMode::Toggle;
        assert!(!Item::same_except_slider(&after, &items(&model)));
    }

    #[test]
    fn settings_change_the_checks() {
        let mut model = Model::default();
        model.config.hotkey.mode = HotkeyMode::Toggle;
        let items = items(&model);
        let (toggle, _, _) = find_check(
            &items,
            Action::Change(SettingChange::HotkeyMode(HotkeyMode::Toggle)),
        );
        assert!(toggle);
    }

    #[test]
    fn cloud_cannot_be_chosen_without_an_api_key() {
        let mut model = Model::default();
        model.llm_key = true;
        model.config.llm.place = Place::Cloud;
        // 音声認識は、設定がクラウド実行でも API キーがない。
        model.config.asr.place = Place::Cloud;
        let items = items(&model);

        let (checked, enabled, text) = find_check(
            &items,
            Action::Change(SettingChange::AsrPlace(Place::Cloud)),
        );
        assert!(!checked && !enabled);
        assert_eq!(text, "Speech recognition: Cloud (API key not set)");
        let (local, _, _) = find_check(
            &items,
            Action::Change(SettingChange::AsrPlace(Place::Local)),
        );
        assert!(local);

        let (checked, enabled, text) = find_check(
            &items,
            Action::Change(SettingChange::LlmPlace(Place::Cloud)),
        );
        assert!(checked && enabled);
        assert_eq!(text, "LLM formatting: Cloud");
        let (local, _, _) = find_check(
            &items,
            Action::Change(SettingChange::LlmPlace(Place::Local)),
        );
        assert!(!local);
    }

    #[test]
    fn only_missing_permissions_are_guided() {
        let mut model = Model::default();
        model.permissions.accessibility = Permission::Denied;
        let items_now = items(&model);
        assert!(has_button(&items_now, Action::GuideAccessibility));
        assert!(!has_button(&items_now, Action::GuideMicrophone));

        model.permissions.accessibility = Permission::Granted;
        model.permissions.microphone = Permission::Undetermined;
        let items_now = items(&model);
        assert!(!has_button(&items_now, Action::GuideAccessibility));
        assert!(has_button(&items_now, Action::GuideMicrophone));
    }

    #[test]
    fn errors_notice_progress_and_usage_are_shown() {
        let mut model = Model::default();
        model.status.state = State::Error;
        model.status.last_error = Some(LayerError::new(
            Component::Record,
            ErrorKind::DeviceUnavailable,
            "マイクが\n見つからない",
        ));
        model.status.config_error = Some(LayerError::new(
            Component::Config,
            ErrorKind::InvalidConfig,
            "x".repeat(200),
        ));
        model.status.notice = Some(Notice::LeftOnClipboard);
        model.model_fetch = ModelFetch::Fetching {
            done: 1_100_000_000,
            total: Some(2_600_000_000),
        };
        model.cloud_usage = Duration::from_secs(12 * 60 + 5);
        let labels = labels(&items(&model));
        assert_eq!(labels[0], "Fluo: Error");
        assert_eq!(labels[1], "Last error: マイクが 見つからない");
        assert!(labels[2].starts_with("Config error: xxx"));
        assert!(labels[2].ends_with('…'));
        assert!(labels[2].chars().count() < 100);
        assert_eq!(
            labels[3],
            "Could not paste. The formatted text is on the clipboard"
        );
        assert_eq!(
            labels[4],
            "Language model: downloading 42% (1.1 GB / 2.6 GB)"
        );
        assert_eq!(labels[5], "Audio sent to the cloud this month: 12 min 5 s");
    }

    #[test]
    fn model_fetch_labels() {
        assert_eq!(model_fetch_label("言語モデル", &ModelFetch::Unknown), None);
        assert_eq!(
            model_fetch_label("言語モデル", &ModelFetch::Ready).unwrap(),
            "言語モデル: downloaded"
        );
        assert_eq!(
            model_fetch_label(
                "言語モデル",
                &ModelFetch::Fetching {
                    done: 5_000_000,
                    total: None
                }
            )
            .unwrap(),
            "言語モデル: downloading (5 MB)"
        );
        assert_eq!(
            model_fetch_label(
                "言語モデル",
                &ModelFetch::Failed("通信に失敗した".to_string())
            )
            .unwrap(),
            "言語モデル: download failed (通信に失敗した)"
        );
    }

    #[test]
    fn duration_labels() {
        assert_eq!(duration_label(Duration::ZERO), "0 s");
        assert_eq!(duration_label(Duration::from_secs(59)), "59 s");
        assert_eq!(duration_label(Duration::from_secs(60)), "1 min 0 s");
        assert_eq!(
            duration_label(Duration::from_secs(3 * 3600 + 125)),
            "3 h 2 min"
        );
    }

    #[test]
    fn sounds_mark_the_start_and_the_end_of_recording() {
        assert_eq!(sound_for(State::Idle, State::Recording), Some(Sound::Start));
        assert_eq!(
            sound_for(State::Error, State::Recording),
            Some(Sound::Start)
        );
        assert_eq!(
            sound_for(State::Recording, State::Processing),
            Some(Sound::End)
        );
        assert_eq!(sound_for(State::Recording, State::Error), Some(Sound::End));
        assert_eq!(sound_for(State::Recording, State::Recording), None);
        assert_eq!(sound_for(State::Processing, State::Idle), None);
        assert_eq!(sound_for(State::Idle, State::Error), None);
    }

    fn status(state: State) -> Status {
        Status {
            state,
            last_error: None,
            config_error: None,
            notice: None,
            dictionary_words: 0,
        }
    }

    #[test]
    fn notifies_a_failed_hotkey_registration_once() {
        let before = status(State::Idle);
        let mut after = status(State::Error);
        after.last_error = Some(LayerError::new(
            Component::Hotkey,
            ErrorKind::Conflict,
            "ホットキー ctrl+alt+space を登録できない",
        ));
        let notifications = notifications_for(&before, &after);
        assert_eq!(notifications.len(), 1);
        assert_eq!(
            notifications[0].title,
            "Fluo: Could not register the hotkey"
        );
        assert_eq!(
            notifications[0].body,
            "ホットキー ctrl+alt+space を登録できない"
        );

        // 同じエラーが残ったまま待機へ戻っても、もう出さない。
        let mut later = after.clone();
        later.state = State::Idle;
        assert!(notifications_for(&after, &later).is_empty());
    }

    #[test]
    fn notifies_a_missing_permission_once() {
        let before = status(State::Idle);
        let mut after = status(State::Error);
        after.last_error = Some(LayerError::new(
            Component::Record,
            ErrorKind::PermissionDenied,
            "マイク権限が足りないので、録音を始めなかった",
        ));
        let notifications = notifications_for(&before, &after);
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].title, "Fluo: Permission needed");
        assert_eq!(
            notifications[0].body,
            "マイク権限が足りないので、録音を始めなかった"
        );

        let mut later = after.clone();
        later.state = State::Idle;
        assert!(notifications_for(&after, &later).is_empty());
    }

    #[test]
    fn shows_the_fetch_of_both_models() {
        let model = Model {
            asr_fetch: ModelFetch::Fetching {
                done: 500_000_000,
                total: Some(1_000_000_000),
            },
            model_fetch: ModelFetch::Ready,
            ..Model::default()
        };
        let shown = labels(&items(&model));
        assert!(shown.contains(&"Speech model: downloading 50% (500 MB / 1.0 GB)".to_string()));
        assert!(shown.contains(&"Language model: downloaded".to_string()));

        // 伝えられていないあいだは、項目を出さない。
        let shown = labels(&items(&Model::default()));
        assert!(!shown.iter().any(|label| label.contains("Speech model")));
    }

    #[test]
    fn other_errors_are_notified_each_time_they_are_shown() {
        let before = status(State::Processing);
        let mut after = status(State::Error);
        after.last_error = Some(LayerError::new(
            Component::Asr,
            ErrorKind::Timeout,
            "時間切れ",
        ));
        let notifications = notifications_for(&before, &after);
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].title, "Fluo: Error");
        assert_eq!(notifications[0].body, "時間切れ");

        // 待機へ戻るときは出さない。同じエラーでも、次に示し始めたときは出す。
        let mut idle = after.clone();
        idle.state = State::Idle;
        assert!(notifications_for(&after, &idle).is_empty());
        assert!(notifications_for(&after, &after).is_empty());
        assert_eq!(notifications_for(&idle, &after).len(), 1);
    }

    #[test]
    fn tells_why_nothing_was_pasted_in_the_menu_without_a_notification() {
        let before = status(State::Processing);
        for (notice, label) in [
            (Notice::NoSpeech, "no speech"),
            (Notice::EmptyText, "no words recognized"),
            (Notice::Cancelled, "cancelled"),
        ] {
            let mut after = status(State::Idle);
            after.notice = Some(notice);
            let model = Model {
                status: after.clone(),
                ..Model::default()
            };
            let shown = labels(&items(&model));
            assert!(shown[1].contains(label), "{:?}: {}", notice, shown[1]);
            assert!(
                notifications_for(&before, &after).is_empty(),
                "{:?}",
                notice
            );
            assert!(notifications_for(&after, &after).is_empty());
        }
    }

    #[test]
    fn notifies_text_left_on_the_clipboard_once() {
        let before = status(State::Processing);
        let mut after = status(State::Idle);
        after.notice = Some(Notice::LeftOnClipboard);
        let notifications = notifications_for(&before, &after);
        assert_eq!(notifications.len(), 1);
        assert_eq!(notifications[0].title, "Fluo: Could not paste");
        assert!(notifications_for(&after, &after).is_empty());
    }

    #[test]
    fn copied_is_a_notice_line_without_a_notification() {
        let before = status(State::Processing);
        let mut after = status(State::Idle);
        after.notice = Some(Notice::Copied);
        assert!(notifications_for(&before, &after).is_empty());
        let model = Model {
            status: after.clone(),
            ..Model::default()
        };
        let shown = labels(&items(&model));
        assert!(shown[1].contains("no text field"), "{}", shown[1]);
    }

    #[test]
    fn hotkey_labels() {
        for (keys, label) in [
            ("ctrl+alt", "Control+Option"),
            ("shift+cmd+f5", "Shift+Command+F5"),
            ("ctrl+alt+space", "Control+Option+Space"),
            ("mouse4", "Mouse Button 4"),
            ("ctrl+mouse3", "Control+Middle Button"),
            ("cmd+mouse1", "Command+Left Click"),
        ] {
            assert_eq!(hotkey_label(&HotkeyCombo::parse(keys).unwrap()), label);
        }
    }

    #[test]
    fn the_hotkey_setup_item_shows_the_combo_and_turns_into_a_cancel_item() {
        let mut model = Model::default();
        let shown = items(&model);
        assert!(shown.contains(&Item::Button {
            action: Action::RecordHotkey,
            text: "Set Hotkey… (now: Control+Option)".to_string(),
        }));
        assert!(!has_button(&shown, Action::CancelHotkeyRecording));

        model.recording_hotkey = true;
        let shown = items(&model);
        assert!(!has_button(&shown, Action::RecordHotkey));
        assert!(has_button(&shown, Action::CancelHotkeyRecording));
        assert!(labels(&shown)
            .iter()
            .any(|label| label.starts_with("Press the new hotkey")));
    }

    #[test]
    fn a_timed_out_hotkey_setup_explains_why() {
        let nothing = hotkey_timeout_notification(false);
        assert!(nothing
            .body
            .starts_with("No key or mouse button was detected"));
        assert!(nothing.body.contains("Logi Options+"));
        let unusable = hotkey_timeout_notification(true);
        assert!(unusable.body.contains("left or right click alone"));

        let mut model = Model::default();
        model.hotkey_setup_note = Some(nothing.body.clone());
        assert!(labels(&items(&model)).contains(&nothing.body));
    }
}
