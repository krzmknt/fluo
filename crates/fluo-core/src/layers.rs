//! 制御部が各層を呼ぶ呼び口。
//!
//! 録音、音声認識、規則整形、LLM 整形、貼り付けは、制御部のスレッド(メインスレッドではない)
//! から呼ばれる。呼び出しは結果が出るまで戻らない。ホットキーとメニューバー表示だけが
//! メインスレッドの待ち受けの中で動く。
//!
//! どの呼び口も、失敗を [`LayerError`] で返し、常駐アプリを落とさない。

use crate::data::{FormattedText, RawText, Recording, UserDictionary, Utterance};
use crate::error::LayerError;
use crate::hotkey::{HotkeyCapture, HotkeyCombo, HotkeyMode};
use crate::preview::Abort;
use crate::settings::{Config, SettingChange};
use crate::status::Status;

/// 権限の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// 許可済み。
    Granted,
    /// 未確認(利用者がまだ答えていない)。
    Undetermined,
    /// 拒否、または未許可。
    Denied,
}

/// 実行場所。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// ローカル実行。
    Local,
    /// クラウド実行。
    Cloud,
}

impl Place {
    /// 設定ファイルの値から読む。
    pub fn parse(text: &str) -> Result<Place, String> {
        match text {
            "local" => Ok(Place::Local),
            "cloud" => Ok(Place::Cloud),
            other => Err(format!(
                "\"{}\" is not a valid place. Write \"local\" or \"cloud\"",
                other
            )),
        }
    }

    /// 設定ファイルに書く値。
    pub fn as_str(self) -> &'static str {
        match self {
            Place::Local => "local",
            Place::Cloud => "cloud",
        }
    }
}

/// 音声認識の層が、いま発話を受け取れるか。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    /// 受け取れる(用意をまだ始めていない場合と、読み込みの途中を含む)。
    Ready,
    /// モデルのファイルを取得している。取得を終えたバイト数と、分かっていれば全体のバイト数。
    Fetching { done: u64, total: Option<u64> },
    /// 使えない(クラウド実行で API キーが設定されていない)。
    Unavailable,
}

/// 録音の層。
pub trait Recorder: Send {
    /// 設定を受け取る。起動時と、設定が変わるたびに、制御部のスレッドから呼ばれる
    /// (録音中と処理中には呼ばれない)。次の録音から効く。
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        let _ = config;
        Ok(())
    }

    /// マイク権限の状態。
    fn permission(&self) -> Permission;

    /// マイクからの取り込みを始める。始められなければエラーを返す。
    fn start(&mut self) -> Result<(), LayerError>;

    /// 取り込みを止め、16 kHz・モノラルに変換し、前後の無音を切り落とした発話を返す。
    /// 全体が無音、または短すぎるときは [`Recording::NoSpeech`] を返す。
    fn stop(&mut self) -> Result<Recording, LayerError>;

    /// 録音中に、そこまでに取り込んだ音声のうち末尾の `last` の長さ(短ければ全部)を
    /// 16 kHz・モノラルに変換して返す。取り込みは止めず、無音も切り落とさない。
    /// 録音中でなければ `None` を返す。途中経過の表示のための途中の音声認識に使う。
    fn peek(&mut self, last: std::time::Duration) -> Result<Option<Utterance>, LayerError> {
        let _ = last;
        Ok(None)
    }

    /// 録音中に、前回この呼び出しで返した所より後に取り込んだ音声を、16 kHz・モノラルに
    /// 変換して返す(無音は切り落とさない)。録音を始めるたびに最初から数え直す。
    /// 取り込みの失敗(マイクが抜かれた、替わった)を覚えていても、そこまでの音声を返す。
    /// 録音中でない、または新しい音声がなければ `None` を返す。録音した音声をディスクへ
    /// 保存し続けるのに使う。
    fn take_new(&mut self) -> Result<Option<Utterance>, LayerError> {
        Ok(None)
    }

    /// 取り込みを止め、取り込んだ音声を捨てる。始めていなければ何もしない。
    fn cancel(&mut self);
}

/// 音声認識の層。ローカル実行とクラウド実行が同じ呼び口を満たす。
pub trait Transcriber: Send {
    /// 設定を受け取る。起動時と、設定が変わるたびに、制御部のスレッドから呼ばれる
    /// (録音中と処理中には呼ばれない)。モデルの読み込みなど、時間のかかる用意はここで始める。
    /// 自分が使われない設定(実行場所が違う、API キーがない)のときは、何もせず `Ok` を返す。
    fn configure(&mut self, config: &Config) -> Result<(), LayerError>;

    /// いま発話を受け取れるか。制御部は開始の通知のたびに確かめる。ローカル実行の実装は、
    /// 音声認識モデルのファイルを取得しているあいだ [`Readiness::Fetching`] を返す。
    /// クラウド実行の実装は、API キーが設定されていないとき [`Readiness::Unavailable`] を返す。
    fn readiness(&self) -> Readiness {
        Readiness::Ready
    }

    /// 発話を生テキストにする。`hints` はユーザー辞書の表記で、手がかりとして使う。
    ///
    /// クラウド実行の実装は、API キーが設定されていないとき、通信せずに
    /// [`crate::ErrorKind::NotReady`] を返す。制御部はそれを見て、エラーを示さずに
    /// ローカル実行を使う。
    fn transcribe(
        &mut self,
        utterance: &Utterance,
        hints: &[String],
    ) -> Result<RawText, LayerError>;

    /// 途中の音声認識ができるか。ローカル実行の実装は、音声認識モデルを読み込んであるか、
    /// そのファイルが端末にあるときに真を返す(ファイルの取得は始めない)。
    /// 制御部は開始の通知のたびに確かめ、偽なら途中経過の表示を出さない。
    fn partial_available(&self) -> bool {
        false
    }

    /// 録音中の途中の音声認識。末尾の 29 秒以内だけを書き起こす。手がかりと決まり文句の
    /// 扱いは [`Transcriber::transcribe`] と同じ。`abort` が立ったら、なるべく早く止まって
    /// [`crate::ErrorKind::Cancelled`] を返す。音声認識モデルの読み込みを待たず、
    /// 使えなければ [`crate::ErrorKind::NotReady`] を返す。
    fn transcribe_partial(
        &mut self,
        utterance: &Utterance,
        hints: &[String],
        abort: &Abort,
    ) -> Result<RawText, LayerError> {
        let _ = (utterance, hints, abort);
        Err(LayerError::new(
            crate::Component::Asr,
            crate::ErrorKind::NotReady,
            "Partial speech recognition is not available",
        ))
    }
}

/// 規則整形。
pub trait RuleFormatter: Send {
    /// 設定を受け取る。呼ばれる時機は [`Transcriber::configure`] と同じ。
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        let _ = config;
        Ok(())
    }

    /// 生テキストからフィラーを除き、ユーザー辞書で置き換えた文字列を返す。
    fn format(
        &mut self,
        raw: &RawText,
        dictionary: &UserDictionary,
    ) -> Result<FormattedText, LayerError>;
}

/// LLM 整形。ローカル実行とクラウド実行が同じ呼び口を満たす。
pub trait LlmFormatter: Send {
    /// 設定を受け取る。呼ばれる時機と約束は [`Transcriber::configure`] と同じ。
    fn configure(&mut self, config: &Config) -> Result<(), LayerError>;

    /// 規則整形を終えた文字列から言い直しと残ったフィラーを除き、整えた文字列を返す。
    ///
    /// 言語モデルの用意がないときは [`crate::ErrorKind::NotReady`]、意味改変の検査で
    /// 結果を捨てたときは [`crate::ErrorKind::Rejected`] を返す。制御部はどのエラーでも
    /// 規則整形までの結果を貼り付ける。クラウド実行の実装は、API キーが設定されていない
    /// とき、通信せずに [`crate::ErrorKind::NotReady`] を返す。
    fn format(
        &mut self,
        text: &FormattedText,
        dictionary: &UserDictionary,
    ) -> Result<FormattedText, LayerError>;

    /// 直前の [`LlmFormatter::format`] が文字列を返したが、その一部(長い発話のまとまりの
    /// いくつか、またはすべて)を言語モデルで整えられなかったときの理由。取り出すと消える。
    /// 制御部は、貼り付けた後にこれを直近のエラーとして示す(利用者が、整形されなかったことと
    /// その理由に気づけるように)。
    fn take_warning(&mut self) -> Option<LayerError> {
        None
    }
}

/// 貼り付けの結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteOutcome {
    /// 貼り付けた。クリップボードは元の中身に戻した。
    Pasted,
    /// 貼り付けできず、整形済みテキストをクリップボードに残した。
    LeftOnClipboard,
    /// 入力を受けている入力欄がないので、貼り付けのキー操作を送らず、整形済みテキストを
    /// クリップボードに残した(元の中身には戻さない)。
    Copied,
}

/// 貼り付けの層。
pub trait Paster: Send {
    /// アクセシビリティ権限の状態。
    fn permission(&self) -> Permission;

    /// 整形済みテキストを、いま入力を受けているアプリのカーソル位置へ挿入する。
    fn paste(&mut self, text: &FormattedText) -> Result<PasteOutcome, LayerError>;

    /// いま入力を受けている欄が、中身を残してはいけない欄(パスワード欄、キー入力の保護が
    /// かかっている欄)か。制御部は貼り付けの直前に確かめ、真なら履歴に残さない。
    fn protected_target(&mut self) -> bool {
        false
    }

    /// 文字列をクリップボードに置く(元の中身には戻さず、一時的な中身の目印も付けない)。
    /// 履歴から選んだ整形済みテキストを利用者が貼り付けられるようにするのに使う。
    fn copy_text(&mut self, text: &str) -> Result<(), LayerError> {
        let _ = text;
        Err(LayerError::new(
            crate::Component::Paste,
            crate::ErrorKind::NotReady,
            "Copying to the clipboard is not available",
        ))
    }
}

/// メニューバー表示への状態の送り口。制御部のスレッドから呼ばれるので、
/// 実装はメインスレッドの待ち受けへ伝言を送るだけにする。
pub trait StatusSink: Send {
    /// 状態を伝える。起動時に 1 回と、状態、直近のエラー、知らせが変わるたびに呼ばれる。
    fn show(&mut self, status: &Status);

    /// いま効いている設定を伝える。起動時に 1 回と、設定が読み直されるたびに呼ばれる。
    fn settings_changed(&mut self, config: &Config);

    /// ホットキーの登録を待っているかを伝える。登録が終わった(組合せが押された、取り消した)
    /// ときに偽で呼ばれる。
    fn hotkey_capture(&mut self, _capturing: bool) {}

    /// ホットキーの登録が時間切れで終わったことを伝える。`anything_read` は、組合せに
    /// ならない入力を読んだか([`crate::HotkeyCapture::TimedOut`])。`hotkey_capture(false)` の
    /// 前に呼ばれる。
    fn hotkey_capture_timed_out(&mut self, _anything_read: bool) {}

    /// 履歴を伝える(新しいものが先頭)。起動時に 1 回と、履歴が変わるたびに呼ばれる。
    fn history_changed(&mut self, _entries: &[crate::HistoryEntry]) {}

    /// 処理が失敗して残っている、保存した音声の一覧を伝える(新しいものが先頭)。
    /// 置き場所を受け取ったときと、一覧が変わるたびに呼ばれる。
    fn saved_changed(&mut self, _entries: &[crate::SavedEntry]) {}
}

/// メニューバー表示の層がメインスレッドの待ち受けから知らせること。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenubarEvent {
    /// 待ち受けが 1 回まわった。50 ミリ秒以内の間隔で届く。
    Tick,
    /// 利用者が項目で設定を替えた。受け取った側が設定ファイルに書き戻す。
    Change(SettingChange),
    /// 利用者が不透明度のスライダーを動かしている(パーセント)。受け取った側は途中経過の表示の
    /// 見本を出してすぐ反映する。設定ファイルへは、離したときに [`MenubarEvent::Change`] で書き戻す。
    PreviewOpacitySample(u8),
    /// 利用者がホットキーの登録を始めた。次に押された組合せを登録する。
    StartHotkeyCapture,
    /// 利用者がホットキーの登録を取り消した。
    CancelHotkeyCapture,
    /// 利用者が履歴の 1 件を選んだ(印は [`crate::HistoryEntry::at_ms`])。
    /// 受け取った側がクリップボードに置く。
    CopyHistory(u64),
    /// 利用者が履歴の全消去を選んだ。
    ClearHistory,
    /// 利用者が、処理が失敗して残っている保存した音声の 1 件を選んだ(印は
    /// [`crate::SavedEntry::id`])。受け取った側が制御部にもう一度処理させる。
    RetrySaved(u64),
}

/// メニューバー表示の層。メインスレッドの待ち受けを持つ。
pub trait MenubarLayer {
    /// 制御部のスレッドから状態を送る口を作る。
    fn status_sink(&self) -> Box<dyn StatusSink>;

    /// メインスレッドの待ち受けを回す。利用者が終了の項目を選ぶまで戻らない。
    /// 待ち受けが 1 回まわるたび、また利用者が項目で設定を替えるたびに `on_event` を呼ぶ。
    fn run(&mut self, on_event: &mut dyn FnMut(MenubarEvent));
}

/// ホットキーの層。メインスレッドの待ち受けの中から呼ばれる。
///
/// 押した・離したの通知を、押下式かトグル式かに従って開始・終了・取り消しの通知に変え、
/// 作るときに受け取った [`crate::TriggerSink`] へ送る。
pub trait HotkeyLayer {
    /// 組合せを OS に登録する。登録済みの組合せがあれば外してから登録する。
    /// 他のアプリの組合せと重なったときは [`crate::ErrorKind::Conflict`] を返す。
    /// 修飾キーだけの組合せは OS に登録せず、[`HotkeyLayer::pump`] のたびに修飾キーの
    /// 状態を読んで見張る(重なりで失敗することはない)。
    fn register(&mut self, combo: &HotkeyCombo, mode: HotkeyMode) -> Result<(), LayerError>;

    /// 登録を外す。
    fn unregister(&mut self);

    /// 待ち受けが 1 回まわるたびに呼ばれる。届いている押した・離したの通知を処理する。
    /// 登録を待っているあいだは、押された組合せを読む。
    fn pump(&mut self);

    /// ホットキーの登録を始める。いまの組合せの登録を外し、次に押された組合せ(修飾キーだけ、
    /// 修飾キーと通常のキー、マウスのボタン)を待つ。結果は [`HotkeyLayer::take_capture`] で受け取る。
    fn start_capture(&mut self) {}

    /// 登録を待つのをやめる。組合せの登録は呼んだ側がし直す。
    fn cancel_capture(&mut self) {}

    /// 登録の結果が出ていれば受け取る。受け取った後は、呼んだ側が組合せを登録し直す。
    fn take_capture(&mut self) -> Option<HotkeyCapture> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_round_trip() {
        assert_eq!(Place::parse("local").unwrap(), Place::Local);
        assert_eq!(Place::parse("cloud").unwrap(), Place::Cloud);
        assert!(Place::parse("remote").is_err());
        assert_eq!(Place::Cloud.as_str(), "cloud");
    }
}
