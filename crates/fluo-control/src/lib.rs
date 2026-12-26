//! 制御部。
//!
//! ホットキーの開始・終了の通知を受けて、録音、音声認識、規則整形、LLM 整形、貼り付けを
//! 順に呼び、状態をメニューバー表示へ伝える。
//!
//! # スレッド
//!
//! [`spawn`] が制御部のスレッドを 1 つ作る。録音、音声認識、整形、貼り付けの呼び出しは
//! すべてそのスレッドで行う。メインスレッドは [`Handle`] で通知を送るだけで、待たされない。
//!
//! # 状態の移り方
//!
//! - 待機で開始の通知 → 権限(マイク権限、アクセシビリティ権限)を確かめ、足りなければ
//!   録音を始めずにエラー。音声認識をローカル実行で行う設定で、音声認識モデルのファイルを
//!   取得しているあいだも、録音を始めずにエラー。どちらでもなければ録音を始めて録音中。
//!   始められなければエラー。
//! - 録音中に録音の上限の長さ(設定の `record.max_seconds`)が過ぎたら、終了の通知が
//!   届いたものとして処理中へ移る。
//! - 録音中で終了の通知 → 処理中。録音を止め、音声認識、規則整形、LLM 整形、貼り付けの順に
//!   呼び、終われば待機。
//! - 録音中で取り消しの通知 → 録音を捨てて待機。音声認識も貼り付けも呼ばず、エラーにもしない。
//! - 録音中の開始の通知、待機とエラーでの終了と取り消しの通知は捨てる。
//! - 処理中に届いた開始・終了の通知は捨てる(ためておいて後で録音を始めることはしない)。
//! - エラーは [`Options::error_display`] の時間だけ示し、待機へ戻る。エラーのあいだに
//!   開始の通知が届けば、待たずに録音を始める。
//!
//! # 失敗の扱い
//!
//! - 録音、音声認識、規則整形、貼り付けが失敗したら、その発話は捨て(貼り付けは呼ばない)、
//!   エラーを示して待機へ戻る。
//! - LLM 整形が失敗したら、規則整形までの結果を貼り付けてから、エラーを示して待機へ戻る。
//! - 実行場所がクラウド実行の層が失敗したら、その発話に限りローカル実行でやり直す。
//!   やり直しが成功しても、貼り付けの後にクラウド実行のエラーを示す。クラウド実行が
//!   「用意なし」(API キーが設定されていない)を返したときは、エラーを示さずにローカル実行を使う。
//! - 音声認識の実行場所がクラウド実行でも、API キーが設定されていなければ、音声認識の
//!   ローカル実行へは実行場所をローカル実行として設定を渡す(音声認識モデルの用意を始めさせる)。
//!   API キーの有無は、設定を渡すときと、開始の通知のたびに確かめる。
//! - 録音の開始から貼り付けまでの間に、入力を受けているアプリが替わっても、貼り付けは
//!   貼り付けの時点で入力を受けているアプリに対して行う(録音を始めたときのアプリを覚えない)。
//! - 録音の結果が「発話なし」、生テキストが空、規則整形の結果が空のときは、何も貼り付けず、
//!   エラーにもせず待機へ戻る。録音が [`Options::notice_after`] 以上の長さだったときは、
//!   その旨を知らせ([`Notice::NoSpeech`]、[`Notice::EmptyText`])としてメニューバー表示へ伝える
//!   (話したのに何も起きない理由が、利用者に分かるようにする)。途中経過の表示を出していたら、
//!   [`Preview::Nothing`] を送って震わせてから消させる(「発話なし」では「Processing」を出さない)。
//! - 取り消しの通知で録音を捨てたときは、知らせ([`Notice::Cancelled`])を伝える。
//!
//! # 設定
//!
//! 設定の変更は [`Handle::update_settings`] で受け取る。録音中と処理中に届いた変更は、
//! その発話が終わってから反映する。設定ファイルやユーザー辞書の誤りは状態を変えず、
//! [`fluo_core::Status::config_error`] で伝える。
//!
//! # 途中経過の表示
//!
//! 設定 `preview.enabled` がオンで、音声認識(ローカル実行)が途中の音声認識をできる
//! ([`Transcriber::partial_available`])とき、録音を始めると途中経過の表示を出す。
//! 音声認識がクラウド実行の設定でも、ローカル実行の音声認識モデルが端末にあれば出す。
//!
//! - 録音中は、録音を始めて 0.5 秒の後から、前の回が終わってからその回にかかった時間
//!   (0.25 秒以上 5 秒以下)だけあけて、書き起こす範囲の起点から今まで(上限 29 秒)の
//!   録音で途中の音声認識を回し、確定した途中経過と末尾を送る([`partial`])。起点から 18 秒
//!   以上たったら、その回の途中経過を確定に繰り入れて起点を進めるので、話し続けるあいだ
//!   途中経過は伸び続ける。途中の音声認識の失敗は捨てる。
//!   途中の音声認識は、録音を終えた後の音声認識より軽い設定(貪欲法)で回す。
//! - 途中の音声認識も制御部のスレッドで行う。終了と取り消しの通知は、[`Handle`] が送る前に
//!   中断の合図を立てるので、走っている回はすぐに止まり、制御部は今の流れへ進む。
//! - 録音を終えたら「処理中」を送り、貼り付け(または失敗)の後に消す。取り消しでは消す。
//! - 途中経過はログにもファイルにも書かない。ログには回数と時間だけを書く。
//! - 録音を終えた後の音声認識・整形・貼り付けは、途中経過と関わりなく今のとおり行う。
//!
//! # 履歴
//!
//! [`Handle::open_history`] で履歴のファイルを受け取り、設定 `history.enabled` がオンなら、
//! 貼り付けの層へ渡した整形済みテキストを、結果(貼り付けた、コピーした、クリップボードに
//! 残した、貼り付けに失敗した)とともに履歴に足し、メニューバー表示へ伝える。
//!
//! - 貼り付けの直前に、入力を受けている欄がパスワード欄かキー入力の保護がかかっているなら
//!   ([`Paster::protected_target`])、履歴に残さない。
//! - 履歴の中身はログに書かない(件数だけを書く)。
//! - 設定をオフにしたとき、全消去を受けたときは、履歴とそのファイルを消す。
//! - 履歴の 1 件を選ぶと([`Handle::copy_history`])、それをクリップボードに置き、待機中なら
//!   コピーの知らせを出す。

mod partial;
mod saving;

use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use fluo_core::log;
use fluo_core::{
    Abort, Component, ErrorKind, FormattedText, LayerError, LlmFormatter, Notice, PasteOutcome,
    Paster, Permission, Place, Preview, PreviewSink, RawText, Readiness, Recorder, Recording,
    RuleFormatter, Settings, State, Status, StatusSink, Transcriber, Trigger, TriggerSink,
    Utterance,
};
use fluo_core::{History, HistoryOutcome};

use crate::partial::Partials;
use crate::saving::Saving;

/// ログに書く出どころの名前。
const LOG: &str = "control";

/// 制御部が呼ぶ層。
pub struct Layers {
    /// 録音。
    pub recorder: Box<dyn Recorder>,
    /// 音声認識のローカル実行。
    pub asr_local: Box<dyn Transcriber>,
    /// 音声認識のクラウド実行。
    pub asr_cloud: Box<dyn Transcriber>,
    /// 規則整形。
    pub rules: Box<dyn RuleFormatter>,
    /// LLM 整形のローカル実行。
    pub llm_local: Box<dyn LlmFormatter>,
    /// LLM 整形のクラウド実行。
    pub llm_cloud: Box<dyn LlmFormatter>,
    /// 貼り付け。
    pub paster: Box<dyn Paster>,
    /// メニューバー表示への状態の送り口。
    pub status: Box<dyn StatusSink>,
    /// 途中経過の表示への送り口。
    pub preview: Box<dyn PreviewSink>,
}

/// 制御部の動きを決める値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// エラーを示してから待機へ戻るまでの時間。
    pub error_display: Duration,
    /// 録音がこの長さ以上だったのに貼り付けるものがなかったとき、知らせを伝える。
    /// これより短い録音(ホットキーに触れただけ)では、知らせない。
    pub notice_after: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            error_display: Duration::from_secs(3),
            notice_after: Duration::from_secs(1),
        }
    }
}

enum Message {
    Trigger(Trigger),
    Settings(Settings, Vec<LayerError>),
    Report(LayerError),
    OpenHistory(PathBuf),
    CopyHistory(u64),
    ClearHistory,
    OpenSaved(PathBuf),
    RetrySaved(u64),
    Shutdown,
}

/// 制御部の窓口。どのスレッドからでも使え、どの呼び出しもすぐに戻る。
#[derive(Clone)]
pub struct Handle {
    sender: Arc<Mutex<Sender<Message>>>,
    state: Arc<Mutex<State>>,
    /// 走っている途中の音声認識を止める合図。
    abort: Abort,
}

impl Handle {
    fn send(&self, message: Message) {
        let sender = self.sender.lock().unwrap_or_else(|e| e.into_inner());
        // 制御部のスレッドが終わった後の通知は捨てる。
        let _ = sender.send(message);
    }

    /// 読み直した設定を伝える。`errors` は、いま誤りのある設定ファイルやユーザー辞書の
    /// エラーで、誤りがなければ空にする。
    pub fn update_settings(&self, settings: Settings, errors: Vec<LayerError>) {
        self.send(Message::Settings(settings, errors));
    }

    /// 制御部の外で起きたエラー(ホットキーの登録の失敗など)を伝える。
    /// 待機中ならエラーを示して待機へ戻る。
    pub fn report(&self, error: LayerError) {
        self.send(Message::Report(error));
    }

    /// 履歴のファイルを渡す。制御部はそれを読み、以後そこへ書く。渡すまでの履歴はファイルに
    /// 書かない。
    pub fn open_history(&self, path: PathBuf) {
        self.send(Message::OpenHistory(path));
    }

    /// 履歴の 1 件(印は [`fluo_core::HistoryEntry::at_ms`])をクリップボードに置く。
    pub fn copy_history(&self, at_ms: u64) {
        self.send(Message::CopyHistory(at_ms));
    }

    /// 履歴をすべて消す。
    pub fn clear_history(&self) {
        self.send(Message::ClearHistory);
    }

    /// 保存した音声の置き場所(データのディレクトリの `recordings/`)を渡す。渡すまでは
    /// 録音した音声を保存せず、失敗したときのやり直しもしない。
    pub fn open_saved(&self, dir: PathBuf) {
        self.send(Message::OpenSaved(dir));
    }

    /// 処理が失敗して残っている、保存した音声(印は [`fluo_core::SavedEntry::id`])を
    /// もう一度処理する。待機とエラーのときだけ受ける。
    pub fn retry_saved(&self, id: u64) {
        self.send(Message::RetrySaved(id));
    }

    /// 制御部のスレッドを終わらせる。録音中なら録音を捨てる。
    pub fn shutdown(&self) {
        self.abort.raise();
        self.send(Message::Shutdown);
    }
}

impl TriggerSink for Handle {
    fn trigger(&self, trigger: Trigger) {
        // 走っている途中の音声認識を先に止め、制御部がすぐにこの通知を受け取れるようにする。
        if matches!(trigger, Trigger::Stop | Trigger::Cancel) {
            self.abort.raise();
        }
        self.send(Message::Trigger(trigger));
    }

    fn state(&self) -> State {
        *self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// 制御部のスレッドを作って動かす。
///
/// `settings` は起動時の設定、`config_errors` は起動時に誤りのあった設定ファイルや
/// ユーザー辞書のエラー。返す [`JoinHandle`] は、[`Handle::shutdown`] の後にスレッドの
/// 終わりを待つのに使う。
pub fn spawn(
    layers: Layers,
    settings: Settings,
    config_errors: Vec<LayerError>,
    options: Options,
) -> io::Result<(Handle, JoinHandle<()>)> {
    let (sender, receiver) = mpsc::channel();
    let state = Arc::new(Mutex::new(State::Idle));
    let abort = Abort::new();
    let control = Control {
        abort: abort.clone(),
        partials: None,
        copied_shown: false,
        history: History::in_memory(),
        saving: Saving::default(),
        layers,
        settings,
        options,
        state: State::Idle,
        last_error: None,
        config_error: merge_errors(config_errors),
        notice: None,
        error_until: None,
        recording_until: None,
        recording_since: None,
        asr_place: Place::Local,
        pending: None,
        mirror: Arc::clone(&state),
    };
    let thread = thread::Builder::new()
        .name("fluo-control".to_string())
        .spawn(move || control.run(receiver))?;
    let handle = Handle {
        sender: Arc::new(Mutex::new(sender)),
        state,
        abort,
    };
    Ok((handle, thread))
}

struct Control {
    layers: Layers,
    settings: Settings,
    options: Options,
    state: State,
    last_error: Option<LayerError>,
    config_error: Option<LayerError>,
    notice: Option<Notice>,
    /// エラーを示し終える時刻。状態がエラーのあいだだけ値を持つ。
    error_until: Option<Instant>,
    /// 録音の上限の長さに達する時刻。状態が録音中のあいだだけ値を持つ。
    recording_until: Option<Instant>,
    /// 録音を始めた時刻。
    recording_since: Option<Instant>,
    /// 音声認識のローカル実行へ伝えてある実行場所。設定がクラウド実行でも、API キーが
    /// 設定されていなければローカル実行になる。
    asr_place: Place,
    /// 録音中に届いた設定の変更。
    pending: Option<(Settings, Vec<LayerError>)>,
    /// [`Handle::state`] が読む、状態の写し。
    mirror: Arc<Mutex<State>>,
    /// 走っている途中の音声認識を止める合図。[`Handle`] と共有する。
    abort: Abort,
    /// 途中経過の表示を出している録音の、途中の音声認識の段取り。
    partials: Option<Partials>,
    /// 途中経過の表示の場所へコピーの知らせを送ってある(次の録音で消す)。
    copied_shown: bool,
    /// 履歴。
    history: History,
    /// 録音した音声の保存。
    saving: Saving,
}

fn trigger_name(trigger: Trigger) -> &'static str {
    match trigger {
        Trigger::Start => "start",
        Trigger::Stop => "stop",
        Trigger::Cancel => "cancel",
    }
}

/// 設定ファイルとユーザー辞書の誤りを 1 つにまとめる。両方に誤りがあるとき、ユーザー辞書の
/// 誤りが設定ファイルの誤りに隠れないように、内容を「 / 」でつなぐ。
fn merge_errors(errors: Vec<LayerError>) -> Option<LayerError> {
    let mut errors = errors.into_iter();
    let mut merged = errors.next()?;
    for error in errors {
        merged.message = format!("{} / {}", merged.message, error.message);
    }
    Some(merged)
}

#[cfg(test)]
mod merge_tests {
    use super::*;
    use fluo_core::{Component, ErrorKind};

    #[test]
    fn merges_config_and_dictionary_errors() {
        let error =
            |message: &str| LayerError::new(Component::Config, ErrorKind::InvalidConfig, message);
        assert_eq!(merge_errors(Vec::new()), None);
        assert_eq!(merge_errors(vec![error("a")]), Some(error("a")));
        assert_eq!(
            merge_errors(vec![error("config.toml: x"), error("dictionary.toml: y")]),
            Some(error("config.toml: x / dictionary.toml: y"))
        );
    }
}

fn describe(error: &LayerError) -> String {
    format!(
        "component={} kind={} message={}",
        error.component.as_str(),
        error.kind.as_str(),
        error.message
    )
}

impl Control {
    fn run(mut self, receiver: Receiver<Message>) {
        log::info(LOG, "started");
        let configure_error = self.configure_layers();
        self.layers.status.settings_changed(&self.settings.config);
        if let Some(error) = &self.config_error {
            log::error(LOG, &format!("config error {}", describe(error)));
        }
        match configure_error {
            Some(error) => self.note_error(error),
            None => self.publish(),
        }

        loop {
            let deadline = match self.state {
                State::Recording => match (&self.partials, self.recording_until) {
                    (Some(partials), Some(until)) => Some(partials.next_at.min(until)),
                    (Some(partials), None) => Some(partials.next_at),
                    (None, until) => until,
                },
                _ => self.error_until,
            };
            // 録音中は、区切りのファイルを書き足す時刻にも目を覚ます。
            let deadline = self
                .saving
                .deadline(self.state == State::Recording, deadline);
            let message = match deadline {
                Some(deadline) => {
                    let now = Instant::now();
                    let timed_out = now >= deadline
                        || match receiver.recv_timeout(deadline - now) {
                            Ok(message) => {
                                if !self.handle(message, &receiver) {
                                    break;
                                }
                                continue;
                            }
                            Err(RecvTimeoutError::Timeout) => true,
                            Err(RecvTimeoutError::Disconnected) => break,
                        };
                    if timed_out {
                        let limit_reached = self
                            .recording_until
                            .is_some_and(|until| Instant::now() >= until);
                        if self.state == State::Recording
                            && !limit_reached
                            && self.saving.flush_due(Instant::now())
                        {
                            self.flush_saved();
                        } else if self.state == State::Recording && !limit_reached {
                            self.run_partial();
                        } else if self.state == State::Recording {
                            log::info(LOG, "recording limit reached");
                            if !self.stop_and_process(&receiver) {
                                break;
                            }
                        } else {
                            self.leave_error();
                        }
                    }
                    continue;
                }
                None => match receiver.recv() {
                    Ok(message) => message,
                    Err(_) => break,
                },
            };
            if !self.handle(message, &receiver) {
                break;
            }
        }

        // 録音中に終わるときも、そこまでの音声は残す(次の起動で失敗したものとして一覧に出る)。
        if self.state == State::Recording {
            self.flush_saved();
        }
        self.layers.recorder.cancel();
        if self.end_partials() {
            self.layers.preview.show(&Preview::Hidden);
        }
        log::info(LOG, "stopped");
    }

    /// 途中の音声認識を 1 回回し、途中経過の表示を替える。失敗は捨てる。
    fn run_partial(&mut self) {
        let Some(span) = self.partials.as_ref().map(|p| p.span(Instant::now())) else {
            return;
        };
        let started = Instant::now();
        let result = match self.layers.recorder.peek(span) {
            Ok(Some(audio)) => {
                let hints = self.settings.dictionary.words();
                self.layers
                    .asr_local
                    .transcribe_partial(&audio, &hints, &self.abort)
                    .ok()
                    .map(RawText::into_string)
            }
            Ok(None) | Err(_) => None,
        };
        let now = Instant::now();
        let shown = match &mut self.partials {
            Some(partials) => partials.finish(result, now - started, now),
            None => None,
        };
        if let Some((fixed, tail)) = shown {
            self.layers
                .preview
                .show(&Preview::Recording { fixed, tail });
        }
    }

    /// 途中経過の表示を出す録音を始める。
    fn begin_partials(&mut self, now: Instant) {
        self.abort.clear();
        self.partials = None;
        let copied_shown = std::mem::take(&mut self.copied_shown);
        if !self.settings.config.preview.enabled || !self.layers.asr_local.partial_available() {
            // 前の発話のコピーの知らせが残っていれば消す(出すときは録音中の表示が置き換える)。
            if copied_shown {
                self.layers.preview.show(&Preview::Hidden);
            }
            return;
        }
        self.partials = Some(Partials::new(now));
        self.layers.preview.show(&Preview::Recording {
            fixed: String::new(),
            tail: String::new(),
        });
    }

    /// 途中の音声認識の段取りを終え、回数と時間をログに書く(途中経過は書かない)。
    /// 途中経過の表示を出していたら `true` を返す。
    fn end_partials(&mut self) -> bool {
        let Some(partials) = self.partials.take() else {
            return false;
        };
        let mean = partials
            .total
            .checked_div(partials.runs.max(1))
            .unwrap_or_default();
        log::info(
            LOG,
            &format!(
                "partials runs={} dropped={} mean_ms={} max_ms={}",
                partials.runs,
                partials.dropped,
                mean.as_millis(),
                partials.longest.as_millis()
            ),
        );
        true
    }

    /// 通知を 1 つ処理する。制御部を終わらせるときは `false` を返す。
    fn handle(&mut self, message: Message, receiver: &Receiver<Message>) -> bool {
        if let Message::Trigger(trigger) = &message {
            log::info(
                LOG,
                &format!(
                    "trigger={} state={}",
                    trigger_name(*trigger),
                    self.state.as_str()
                ),
            );
        }
        match message {
            Message::Trigger(Trigger::Start) => match self.state {
                State::Idle | State::Error => self.start_recording(),
                State::Recording | State::Processing => {
                    log::info(
                        LOG,
                        &format!("ignored trigger=start state={}", self.state.as_str()),
                    );
                }
            },
            Message::Trigger(Trigger::Stop) => {
                if self.state == State::Recording {
                    return self.stop_and_process(receiver);
                } else {
                    log::info(
                        LOG,
                        &format!("ignored trigger=stop state={}", self.state.as_str()),
                    );
                }
            }
            Message::Trigger(Trigger::Cancel) => {
                if self.state == State::Recording {
                    self.cancel_recording();
                } else {
                    log::info(
                        LOG,
                        &format!("ignored trigger=cancel state={}", self.state.as_str()),
                    );
                }
            }
            Message::Settings(settings, errors) => {
                if self.state == State::Recording {
                    self.pending = Some((settings, errors));
                } else {
                    self.apply_settings(settings, errors);
                }
            }
            Message::Report(error) => self.note_error(error),
            Message::OpenHistory(path) => self.open_history(path),
            Message::CopyHistory(at_ms) => self.copy_history(at_ms),
            Message::ClearHistory => {
                self.history.clear();
                self.publish_history();
            }
            Message::OpenSaved(dir) => self.open_saved(dir),
            Message::RetrySaved(id) => return self.retry_saved(id, receiver),
            Message::Shutdown => return false,
        }
        true
    }

    /// 録音を終えて貼り付けまでを行い、そのあいだに届いた通知を片づける。
    /// 制御部を終わらせるときは `false` を返す。
    fn stop_and_process(&mut self, receiver: &Receiver<Message>) -> bool {
        self.recording_until = None;
        self.process();
        // 処理中に届いた開始・終了の通知は捨てる。ほかの通知は順に処理する。
        let queued: Vec<Message> = receiver.try_iter().collect();
        for message in queued {
            match message {
                Message::Trigger(_) => {
                    log::info(LOG, "ignored trigger state=processing");
                }
                other => {
                    if !self.handle(other, receiver) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// 履歴のファイルを読む。履歴がオフの設定なら、残っているファイルを消す。
    fn open_history(&mut self, path: PathBuf) {
        self.history = History::open(path, fluo_core::history::now_ms());
        if !self.settings.config.history.enabled {
            self.history.clear();
        }
        self.publish_history();
    }

    /// 履歴をメニューバー表示へ伝える。
    fn publish_history(&mut self) {
        self.layers.status.history_changed(self.history.entries());
    }

    /// 貼り付けの層へ渡した整形済みテキストを履歴に足す(履歴がオンのときだけ)。
    fn remember(&mut self, text: &FormattedText, outcome: HistoryOutcome, protected: bool) {
        if !self.settings.config.history.enabled {
            return;
        }
        if protected {
            log::info(LOG, "history skipped: protected field");
            return;
        }
        self.history
            .add(text.as_str(), outcome, fluo_core::history::now_ms());
        self.publish_history();
    }

    /// 履歴の 1 件をクリップボードに置く。待機中ならコピーの知らせを出す。
    fn copy_history(&mut self, at_ms: u64) {
        let Some(text) = self.history.get(at_ms).map(|entry| entry.text.clone()) else {
            log::info(LOG, "history entry not found");
            return;
        };
        match self.layers.paster.copy_text(&text) {
            Ok(()) => {
                log::info(LOG, "history copied to clipboard");
                if matches!(self.state, State::Idle | State::Error) {
                    self.layers.preview.show(&Preview::Copied);
                    self.copied_shown = true;
                }
            }
            Err(error) => self.note_error(error),
        }
    }

    /// 状態と直近のエラーと知らせを、メニューバー表示へ伝える。
    fn publish(&mut self) {
        *self.mirror.lock().unwrap_or_else(|e| e.into_inner()) = self.state;
        let status = Status {
            state: self.state,
            last_error: self.last_error.clone(),
            config_error: self.config_error.clone(),
            notice: self.notice,
            dictionary_words: self.settings.dictionary.entries.len(),
        };
        self.layers.status.show(&status);
    }

    fn set_state(&mut self, state: State) {
        if self.state != state {
            log::info(LOG, &format!("state={}", state.as_str()));
        }
        self.state = state;
        self.publish();
    }

    fn enter_error(&mut self) {
        self.error_until = Some(Instant::now() + self.options.error_display);
        self.set_state(State::Error);
    }

    fn leave_error(&mut self) {
        self.error_until = None;
        self.set_state(State::Idle);
    }

    /// 発話を捨てる失敗。エラーを示し、後で待機へ戻る。
    fn fail(&mut self, error: LayerError) {
        log::error(LOG, &format!("failed {}", describe(&error)));
        self.last_error = Some(error);
        self.enter_error();
    }

    /// 発話の処理の外で起きたエラー。待機中ならエラーを示す。録音は止めない。
    fn note_error(&mut self, error: LayerError) {
        log::error(LOG, &format!("reported {}", describe(&error)));
        self.last_error = Some(error);
        match self.state {
            State::Idle | State::Error => self.enter_error(),
            State::Recording | State::Processing => self.publish(),
        }
    }

    /// 音声認識と LLM 整形の、ローカル実行とクラウド実行のそれぞれへ設定を渡す。
    /// 最初のエラーを返す。
    fn configure_layers(&mut self) -> Option<LayerError> {
        let config = self.settings.config.clone();
        let recorder = self.layers.recorder.configure(&config);
        // クラウド実行を先に済ませ、API キーの有無から、ローカル実行へ伝える実行場所を決める。
        let asr_cloud = self.layers.asr_cloud.configure(&config);
        self.asr_place = self.effective_asr_place();
        let results = [
            recorder,
            asr_cloud,
            self.configure_asr_local(),
            self.layers.rules.configure(&config),
            self.layers.llm_local.configure(&config),
            self.layers.llm_cloud.configure(&config),
        ];
        let mut first = None;
        for result in results {
            if let Err(error) = result {
                log::error(LOG, &format!("configure failed {}", describe(&error)));
                if first.is_none() {
                    first = Some(error);
                }
            }
        }
        first
    }

    fn apply_settings(&mut self, settings: Settings, errors: Vec<LayerError>) {
        let config_changed = settings.config != self.settings.config;
        let history_turned_off =
            self.settings.config.history.enabled && !settings.config.history.enabled;
        if history_turned_off {
            self.history.clear();
            self.publish_history();
        }
        self.settings = settings;
        self.config_error = merge_errors(errors);
        match &self.config_error {
            Some(error) => log::error(LOG, &format!("config error {}", describe(error))),
            None => log::info(LOG, "settings reloaded"),
        }
        let mut configure_error = None;
        if config_changed {
            configure_error = self.configure_layers();
            self.layers.status.settings_changed(&self.settings.config);
        }
        match configure_error {
            Some(error) => self.note_error(error),
            None => self.publish(),
        }
    }

    /// 音声認識を実際に行う実行場所。API キーが設定されていなければ、必ずローカル実行になる。
    fn effective_asr_place(&self) -> Place {
        if self.settings.config.asr.place == Place::Cloud
            && self.layers.asr_cloud.readiness() != Readiness::Unavailable
        {
            Place::Cloud
        } else {
            Place::Local
        }
    }

    /// 音声認識のローカル実行へ、実行場所を [`Control::asr_place`] にした設定を渡す。
    fn configure_asr_local(&mut self) -> Result<(), LayerError> {
        let mut config = self.settings.config.clone();
        config.asr.place = self.asr_place;
        self.layers.asr_local.configure(&config)
    }

    /// 足りない権限があれば、それだけを案内するエラーを返す。
    /// マイク権限が未確認なら、録音の層に OS の確認の窓を出させる。
    fn missing_permissions(&mut self) -> Option<LayerError> {
        let microphone = self.layers.recorder.permission();
        let accessibility = self.layers.paster.permission();
        let no_microphone = microphone != Permission::Granted;
        let no_accessibility = accessibility != Permission::Granted;
        if !no_microphone && !no_accessibility {
            return None;
        }
        if microphone == Permission::Undetermined {
            // 録音の層は、未確認のとき確認の窓を出して、取り込みを始めずにエラーを返す。
            if self.layers.recorder.start().is_ok() {
                self.layers.recorder.cancel();
            }
        }
        let (component, message) = match (no_microphone, no_accessibility) {
            (true, true) => (
                Component::Control,
                "Did not start recording: Microphone and Accessibility access are needed. Allow them from the menu bar",
            ),
            (true, false) => (
                Component::Record,
                "Did not start recording: Microphone access is needed. Choose \"Allow Microphone Access…\" in the menu bar",
            ),
            _ => (
                Component::Paste,
                "Did not start recording: Accessibility access is needed. Choose \"Allow Accessibility Access…\" in the menu bar",
            ),
        };
        Some(LayerError::new(
            component,
            ErrorKind::PermissionDenied,
            message,
        ))
    }

    /// 音声認識をローカル実行で行うのに、音声認識モデルのファイルを取得している途中なら、
    /// その旨のエラーを返す。
    fn asr_not_fetched(&mut self) -> Option<LayerError> {
        // API キーが置かれた、消されたときは、ローカル実行へ伝える実行場所を替える。
        let place = self.effective_asr_place();
        if place != self.asr_place {
            self.asr_place = place;
            if let Err(error) = self.configure_asr_local() {
                log::error(LOG, &format!("configure failed {}", describe(&error)));
            }
        }
        if place != Place::Local {
            return None;
        }
        match self.layers.asr_local.readiness() {
            Readiness::Fetching { done, total } => {
                let progress = match total {
                    Some(total) if total > 0 => format!("{}%", done.min(total) * 100 / total),
                    _ => format!("{} MB", done / 1_000_000),
                };
                Some(LayerError::new(
                    Component::Asr,
                    ErrorKind::NotReady,
                    format!(
                        "Downloading the speech recognition model ({}). Recording is unavailable until it finishes",
                        progress
                    ),
                ))
            }
            Readiness::Ready | Readiness::Unavailable => None,
        }
    }

    fn start_recording(&mut self) {
        self.error_until = None;
        self.notice = None;
        // 保存期間を過ぎた履歴を消す。
        if self.history.prune(fluo_core::history::now_ms()) {
            self.publish_history();
        }
        // 権限は、開始の通知のたびに確かめる。
        if let Some(error) = self.missing_permissions() {
            self.fail(error);
            return;
        }
        if let Some(error) = self.asr_not_fetched() {
            self.fail(error);
            return;
        }
        match self.layers.recorder.start() {
            Ok(()) => {
                let limit = Duration::from_secs(u64::from(self.settings.config.record.max_seconds));
                let now = Instant::now();
                self.recording_until = Some(now + limit);
                self.recording_since = Some(now);
                self.set_state(State::Recording);
                self.begin_saving();
                self.begin_partials(now);
            }
            Err(error) => self.fail(error),
        }
    }

    /// 録音を捨てて待機へ戻る。音声認識も貼り付けも呼ばず、エラーにもしない。
    fn cancel_recording(&mut self) {
        self.recording_until = None;
        self.layers.recorder.cancel();
        self.discard_saved();
        if self.end_partials() {
            self.layers.preview.show(&Preview::Hidden);
        }
        log::info(LOG, "recording cancelled");
        self.notice = Some(Notice::Cancelled);
        self.set_state(State::Idle);
        if let Some((settings, errors)) = self.pending.take() {
            self.apply_settings(settings, errors);
        }
    }

    /// 録音を止め、貼り付けまでを行い、待機(失敗があればエラー)へ移る。
    fn process(&mut self) {
        let previewing = self.end_partials();
        self.set_state(State::Processing);
        let started = Instant::now();
        let mut recovered = None;
        // 「Processing」は、話し声があると分かってから出す(pipeline の中)。
        let result = self.pipeline(previewing, &mut recovered);
        // 失敗したら、保存した音声から 1 回やり直す。終われば保存した音声を消し、
        // 失敗したままなら残す。
        let result = self.settle_saved(result, previewing, &mut recovered);
        if matches!(result, Ok(true)) && self.notice == Some(Notice::Copied) {
            // 入力欄がなかった。「Processing」の場所をコピーの知らせに替える(途中経過の表示が
            // オフでも同じ場所に出す)。表示の側が短時間で消す。
            self.layers.preview.show(&Preview::Copied);
            self.copied_shown = true;
        } else if previewing
            && matches!(result, Ok(false))
            && matches!(self.notice, Some(Notice::NoSpeech | Notice::EmptyText))
        {
            // 話し声がなかった(言葉を聞き取れなかった)。通知は出さず、途中経過の表示を
            // 左右に短く震わせてから消す。表示の側が消す。
            self.layers.preview.show(&Preview::Nothing);
        } else if previewing {
            self.layers.preview.show(&Preview::Hidden);
        }
        let elapsed = started.elapsed().as_millis();
        match result {
            Err(error) => {
                log::info(LOG, &format!("utterance dropped total_ms={}", elapsed));
                self.fail(error);
            }
            Ok(completed) => {
                log::info(
                    LOG,
                    &format!("utterance done pasted={} total_ms={}", completed, elapsed),
                );
                match recovered {
                    // 貼り付けまで進んだが、途中の層が失敗していた。
                    Some(error) => self.fail(error),
                    None => {
                        if completed {
                            self.last_error = None;
                        }
                        self.set_state(State::Idle);
                    }
                }
            }
        }
        if let Some((settings, errors)) = self.pending.take() {
            self.apply_settings(settings, errors);
        }
    }

    /// 録音の終了から貼り付けまで。貼り付けまで進めば `true`、貼り付けるものがなければ
    /// `false` を返す。途中の層が失敗したが貼り付けまで進めたとき、そのエラーを
    /// `recovered` に入れる。
    /// `previewing` なら、話し声があると分かったところで途中経過の表示に「Processing」を出す。
    fn pipeline(
        &mut self,
        previewing: bool,
        recovered: &mut Option<LayerError>,
    ) -> Result<bool, LayerError> {
        // ホットキーに触れただけの短い録音では、貼り付けるものがなくても知らせない。
        let held = self
            .recording_since
            .take()
            .map_or(Duration::ZERO, |since| since.elapsed());
        let tell = held >= self.options.notice_after;
        // 止める前に、最後の区切りまでを保存する(止めるときにマイクの不調が分かっても、
        // そこまでの音声は残る)。
        self.flush_saved();
        let utterance = match self.layers.recorder.stop()? {
            Recording::Speech(utterance) => utterance,
            Recording::NoSpeech => {
                log::info(LOG, &format!("no speech held_ms={}", held.as_millis()));
                self.discard_saved();
                if tell {
                    self.notice = Some(Notice::NoSpeech);
                }
                return Ok(false);
            }
        };
        // 音声認識に入る前に、発話の全体を保存し終える。
        self.save_whole(&utterance);
        self.after_recording(&utterance, previewing, tell, recovered)
    }

    /// 録音を終えた後の音声認識から貼り付けまで。保存した音声からのやり直しでも使う。
    /// 返す値と `recovered` は [`Control::pipeline`] と同じ。`tell` なら、貼り付けるものが
    /// なかったときに知らせる。
    fn after_recording(
        &mut self,
        utterance: &Utterance,
        previewing: bool,
        tell: bool,
        recovered: &mut Option<LayerError>,
    ) -> Result<bool, LayerError> {
        if previewing {
            self.layers.preview.show(&Preview::Processing);
        }
        log::info(
            LOG,
            &format!("recorded duration_ms={}", utterance.duration().as_millis()),
        );

        let step = Instant::now();
        let hints = self.settings.dictionary.words();
        let raw = self.transcribe(&utterance, &hints, recovered)?;
        log::info(
            LOG,
            &format!(
                "transcribed chars={} ms={}",
                raw.as_str().chars().count(),
                step.elapsed().as_millis()
            ),
        );
        if raw.is_blank() {
            log::info(LOG, "empty raw text");
            if tell {
                self.notice = Some(Notice::EmptyText);
            }
            return Ok(false);
        }

        let ruled = self.layers.rules.format(&raw, &self.settings.dictionary)?;
        if ruled.is_blank() {
            log::info(LOG, "empty text after rules");
            if tell {
                self.notice = Some(Notice::EmptyText);
            }
            return Ok(false);
        }

        let step = Instant::now();
        let result = self.llm_format(&ruled, recovered);
        log::info(
            LOG,
            &format!(
                "llm ok={} ms={}",
                result.is_ok(),
                step.elapsed().as_millis()
            ),
        );
        let text = match result {
            Ok(text) if !text.is_blank() => text,
            Ok(_) => ruled,
            Err(error) => {
                // LLM 整形の失敗では、規則整形までの結果を貼り付ける。
                *recovered = Some(error);
                ruled
            }
        };

        // パスワード欄などでは履歴に残さない。見るのは貼り付けの前(入力の受け先が替わらないうち)。
        let protected = self.layers.paster.protected_target();
        let pasted = self.layers.paster.paste(&text);
        let outcome = match &pasted {
            Ok(PasteOutcome::Pasted) => HistoryOutcome::Pasted,
            Ok(PasteOutcome::Copied) => HistoryOutcome::Copied,
            Ok(PasteOutcome::LeftOnClipboard) => HistoryOutcome::LeftOnClipboard,
            Err(_) => HistoryOutcome::Failed,
        };
        self.remember(&text, outcome, protected);
        match pasted? {
            PasteOutcome::Pasted => {}
            PasteOutcome::LeftOnClipboard => {
                log::warn(LOG, "left on clipboard");
                self.notice = Some(Notice::LeftOnClipboard);
            }
            PasteOutcome::Copied => {
                log::info(LOG, "no text field; copied to clipboard");
                self.notice = Some(Notice::Copied);
            }
        }
        Ok(true)
    }

    fn transcribe(
        &mut self,
        utterance: &Utterance,
        hints: &[String],
        recovered: &mut Option<LayerError>,
    ) -> Result<RawText, LayerError> {
        let mut cloud_error = None;
        if self.settings.config.asr.place == Place::Cloud {
            match self.layers.asr_cloud.transcribe(utterance, hints) {
                Ok(raw) => return Ok(raw),
                Err(error) if error.kind == ErrorKind::NotReady => {
                    log::info(LOG, "asr cloud not ready, using local");
                }
                Err(error) => {
                    log::warn(LOG, &format!("asr cloud failed {}", describe(&error)));
                    cloud_error = Some(error);
                }
            }
        }
        match self.layers.asr_local.transcribe(utterance, hints) {
            Ok(raw) => {
                if let Some(error) = cloud_error {
                    *recovered = Some(error);
                }
                Ok(raw)
            }
            Err(local_error) => {
                log::warn(LOG, &format!("asr local failed {}", describe(&local_error)));
                // クラウド実行が失敗していたなら、そちらが元の原因である。
                Err(cloud_error.unwrap_or(local_error))
            }
        }
    }

    fn llm_format(
        &mut self,
        text: &FormattedText,
        recovered: &mut Option<LayerError>,
    ) -> Result<FormattedText, LayerError> {
        let mut cloud_error = None;
        if self.settings.config.llm.place == Place::Cloud {
            match self
                .layers
                .llm_cloud
                .format(text, &self.settings.dictionary)
            {
                Ok(formatted) => {
                    if let Some(warning) = self.layers.llm_cloud.take_warning() {
                        log::warn(LOG, &format!("llm cloud partial {}", describe(&warning)));
                        *recovered = Some(warning);
                    }
                    return Ok(formatted);
                }
                Err(error) if error.kind == ErrorKind::NotReady => {
                    log::info(LOG, "llm cloud not ready, using local");
                }
                Err(error) => {
                    log::warn(LOG, &format!("llm cloud failed {}", describe(&error)));
                    cloud_error = Some(error);
                }
            }
        }
        match self
            .layers
            .llm_local
            .format(text, &self.settings.dictionary)
        {
            Ok(formatted) => {
                // 一部のまとまりを整えられなかったときも、利用者に理由を示す。
                if let Some(warning) = self.layers.llm_local.take_warning() {
                    log::warn(LOG, &format!("llm local partial {}", describe(&warning)));
                    *recovered = Some(warning);
                }
                if let Some(error) = cloud_error {
                    *recovered = Some(error);
                }
                Ok(formatted)
            }
            Err(local_error) => {
                log::warn(LOG, &format!("llm local failed {}", describe(&local_error)));
                Err(cloud_error.unwrap_or(local_error))
            }
        }
    }
}
