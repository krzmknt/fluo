//! 制御部がメニューバー表示へ伝える状態。

use crate::error::LayerError;

/// 常駐アプリの状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// 待機。
    Idle,
    /// 録音中。
    Recording,
    /// 処理中(音声認識、整形、貼り付け)。
    Processing,
    /// エラー。一定の時間の後、または次の開始の通知で待機へ戻る。
    Error,
}

impl State {
    /// ログに書く名前。
    pub fn as_str(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Recording => "recording",
            State::Processing => "processing",
            State::Error => "error",
        }
    }
}

/// エラーではないが利用者に知らせること。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// 貼り付けできず、整形済みテキストをクリップボードに残した。
    LeftOnClipboard,
    /// 入力を受けている入力欄がないので、整形済みテキストをクリップボードに残した。
    /// メニューバー表示はコピーの知らせを画面に短く出す。
    Copied,
    /// 録音したが「発話なし」だった(声が拾えていない)。何も貼り付けていない。
    NoSpeech,
    /// 声は拾えたが、音声認識または規則整形の結果が空だった。何も貼り付けていない。
    EmptyText,
    /// 取り消しの通知で録音を捨てた。何も貼り付けていない。
    Cancelled,
}

/// メニューバー表示へ伝える内容。状態が変わるたびに 1 回伝える。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// 直近のエラー。エラーなく発話の処理が終わるまで残る。
    pub last_error: Option<LayerError>,
    /// 設定ファイルまたはユーザー辞書の誤り。誤りが直るまで残る。
    /// このあいだ常駐アプリは直前の設定のまま動く。
    pub config_error: Option<LayerError>,
    /// 直近の発話についての知らせ。次の録音の開始で消える。
    pub notice: Option<Notice>,
    /// いま効いているユーザー辞書の語の数。例を `#` のまま残して空になっていることに
    /// 利用者が気づけるように、メニューバー表示に出す。
    pub dictionary_words: usize,
}
