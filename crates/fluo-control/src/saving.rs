//! 録音した音声の保存と、保存した音声からのやり直し。
//!
//! - [`crate::Handle::open_saved`] で置き場所を受け取ると、起動前に録音か処理の途中で
//!   止まったものに失敗の印を置き、保存期間(設定 `record.keep_days`)を過ぎたものを消して、
//!   失敗して残っているものの一覧をメニューバー表示へ伝える。受け取るまでは保存しない
//!   (やり直しもしない)。
//! - 設定 `record.save_audio` がオンなら、録音中は [`FLUSH_INTERVAL`] ごとに、それまでの
//!   音声を区切りのファイルとして書き足す。止めたら、音声認識に入る前に残りを書き足し、
//!   音声全体を書く。オフならディスクに書かず、やり直しにはメモリの中の発話を使う。
//! - 処理が失敗したら、保存した音声から自動で 1 回やり直す。それでも失敗したら失敗の印を
//!   置いて残し、エラーの文に「メニューバー表示からやり直せる」と添える。
//! - 処理が終わったら(貼り付けた、または貼り付けるものがなかった)、保存した音声を消す。
//! - 取り消しの通知では、保存した音声も消す。
//! - ログには長さと件数だけを書き、音声の中身や書き起こしは書かない。

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant, SystemTime};

use fluo_core::log;
use fluo_core::saved::now_ms;
use fluo_core::{
    LayerError, Notice, Preview, SavedRecording, SavedRecordings, State, Utterance,
};

use crate::{describe, Control, Message, LOG};

/// 録音中に区切りのファイルを書き足す間隔。
pub(crate) const FLUSH_INTERVAL: Duration = Duration::from_secs(60);

/// 保存の段取り。
#[derive(Default)]
pub(crate) struct Saving {
    /// 置き場所。受け取るまでは `None` で、保存もやり直しもしない。
    store: Option<SavedRecordings>,
    /// いまの録音の保存。
    current: Option<SavedRecording>,
    /// ディスクに書かない(書けなかった)ときの、やり直し用の発話。
    memory: Option<Utterance>,
    /// 次に区切りのファイルを書き足す時刻。録音中で保存しているときだけ値を持つ。
    pub(crate) next_flush: Option<Instant>,
}

impl Saving {
    /// 区切りを書き足す時刻を入れた、待ち受けの期限。
    pub(crate) fn deadline(&self, recording: bool, other: Option<Instant>) -> Option<Instant> {
        match (recording.then_some(self.next_flush).flatten(), other) {
            (Some(flush), Some(other)) => Some(flush.min(other)),
            (flush, other) => flush.or(other),
        }
    }

    /// 区切りを書き足す時刻になったか。
    pub(crate) fn flush_due(&self, now: Instant) -> bool {
        self.next_flush.is_some_and(|at| now >= at)
    }
}

/// 失敗して残した発話のエラーに添える文。
const KEPT: &str = "Saved the recording; retry it from the menu bar.";

impl Control {
    /// 置き場所を受け取る。
    pub(crate) fn open_saved(&mut self, dir: PathBuf) {
        let store = SavedRecordings::new(dir);
        let marked = store.mark_unfinished();
        let purged = store.purge(self.keep_for(), SystemTime::now());
        log::info(
            LOG,
            &format!("saved recordings opened unfinished={} purged={}", marked, purged),
        );
        self.saving.store = Some(store);
        self.publish_saved();
    }

    fn keep_for(&self) -> Duration {
        Duration::from_secs(u64::from(self.settings.config.record.keep_days) * 24 * 60 * 60)
    }

    /// 失敗して残っているものの一覧を、メニューバー表示へ伝える。
    pub(crate) fn publish_saved(&mut self) {
        let entries = match &self.saving.store {
            Some(store) => store.list(),
            None => Vec::new(),
        };
        self.layers.status.saved_changed(&entries);
    }

    /// 録音を始めたときに呼ぶ。保存する設定なら、この録音の保存を始める。
    pub(crate) fn begin_saving(&mut self) {
        self.saving.current = None;
        self.saving.memory = None;
        self.saving.next_flush = None;
        let Some(store) = &self.saving.store else {
            return;
        };
        if !self.settings.config.record.save_audio {
            return;
        }
        let purged = store.purge(self.keep_for(), SystemTime::now());
        match store.begin(now_ms()) {
            Ok(saved) => {
                self.saving.current = Some(saved);
                self.saving.next_flush = Some(Instant::now() + FLUSH_INTERVAL);
            }
            Err(error) => log::warn(LOG, &format!("could not start saving: {}", error)),
        }
        if purged > 0 {
            self.publish_saved();
        }
    }

    /// それまでの音声を区切りのファイルとして書き足す。保存していなければ何もしない。
    pub(crate) fn flush_saved(&mut self) {
        let Some(saved) = &mut self.saving.current else {
            return;
        };
        self.saving.next_flush = Some(Instant::now() + FLUSH_INTERVAL);
        match self.layers.recorder.take_new() {
            Ok(Some(audio)) => match saved.append(&audio) {
                Ok(()) => log::info(
                    LOG,
                    &format!("saved part ms={}", audio.duration().as_millis()),
                ),
                Err(error) => log::warn(LOG, &format!("could not save a part: {}", error)),
            },
            Ok(None) => {}
            Err(error) => log::warn(LOG, &format!("could not take audio {}", describe(&error))),
        }
    }

    /// 録音を終えた後の発話全体を、音声認識に入る前に保存する。
    pub(crate) fn save_whole(&mut self, utterance: &Utterance) {
        self.saving.next_flush = None;
        if self.saving.store.is_none() {
            return;
        }
        if let Some(saved) = &mut self.saving.current {
            match saved.save_whole(utterance) {
                Ok(()) => {
                    log::info(
                        LOG,
                        &format!("saved whole ms={}", utterance.duration().as_millis()),
                    );
                    return;
                }
                Err(error) => log::warn(LOG, &format!("could not save the whole: {}", error)),
            }
        }
        // ディスクに書かない設定、または書けなかった。やり直しはメモリの中の発話で行う。
        self.saving.memory = Some(utterance.clone());
    }

    /// 保存した音声を消す(取り消した、発話がなかった)。
    pub(crate) fn discard_saved(&mut self) {
        self.saving.next_flush = None;
        self.saving.memory = None;
        if let Some(saved) = self.saving.current.take() {
            if let Err(error) = saved.remove() {
                log::warn(LOG, &format!("could not remove a saved recording: {}", error));
            }
        }
    }

    /// 処理を終えたときに呼ぶ。失敗していれば保存した音声から 1 回やり直し、その結果で
    /// 保存した音声を消すか、失敗の印を置いて残す。最後の結果を返す。
    pub(crate) fn settle_saved(
        &mut self,
        result: Result<bool, LayerError>,
        previewing: bool,
        recovered: &mut Option<LayerError>,
    ) -> Result<bool, LayerError> {
        self.saving.next_flush = None;
        if self.saving.store.is_none() {
            return result;
        }
        let result = match result {
            Err(error) => {
                let audio = self
                    .saving
                    .current
                    .as_ref()
                    .and_then(|saved| saved.load().ok())
                    .filter(|audio| !audio.samples().is_empty())
                    .or_else(|| self.saving.memory.take());
                match audio {
                    Some(audio) => {
                        log::warn(
                            LOG,
                            &format!(
                                "retrying from saved audio ms={} first {}",
                                audio.duration().as_millis(),
                                describe(&error)
                            ),
                        );
                        *recovered = None;
                        self.after_recording(&audio, previewing, true, recovered)
                    }
                    None => Err(error),
                }
            }
            ok => ok,
        };
        self.saving.memory = None;
        let Some(saved) = self.saving.current.take() else {
            return result;
        };
        match result {
            Ok(done) => {
                if let Err(error) = saved.remove() {
                    log::warn(LOG, &format!("could not remove a saved recording: {}", error));
                }
                Ok(done)
            }
            Err(error) => {
                let kept = saved.mark_failed().is_ok();
                log::warn(LOG, &format!("kept saved recording kept={}", kept));
                self.publish_saved();
                Err(if kept { with_kept(error) } else { error })
            }
        }
    }

    /// メニューバー表示で選ばれた、保存した音声をもう一度処理する。待機とエラーのときだけ
    /// 受け、処理中に届いた開始・終了の通知は捨てる。制御部を終わらせるときは `false` を返す。
    pub(crate) fn retry_saved(&mut self, id: u64, receiver: &Receiver<Message>) -> bool {
        if !matches!(self.state, State::Idle | State::Error) {
            log::info(
                LOG,
                &format!("ignored retry state={}", self.state.as_str()),
            );
            return true;
        }
        let Some(saved) = self.saving.store.as_ref().and_then(|store| store.open(id)) else {
            log::info(LOG, "saved recording not found");
            self.publish_saved();
            return true;
        };
        let audio = match saved.load() {
            Ok(audio) => audio,
            Err(error) => {
                log::warn(LOG, &format!("could not read a saved recording: {}", error));
                self.fail(LayerError::new(
                    fluo_core::Component::Control,
                    fluo_core::ErrorKind::Internal,
                    format!("Could not read the saved recording: {}", error),
                ));
                return true;
            }
        };
        log::info(
            LOG,
            &format!("retry saved ms={}", audio.duration().as_millis()),
        );
        self.error_until = None;
        self.notice = None;
        self.set_state(State::Processing);
        let mut recovered = None;
        let result = self.after_recording(&audio, false, true, &mut recovered);
        if matches!(result, Ok(true)) && self.notice == Some(Notice::Copied) {
            self.layers.preview.show(&Preview::Copied);
            self.copied_shown = true;
        }
        match result {
            Ok(done) => {
                if let Err(error) = saved.remove() {
                    log::warn(LOG, &format!("could not remove a saved recording: {}", error));
                }
                self.publish_saved();
                match recovered {
                    Some(error) => self.fail(error),
                    None => {
                        if done {
                            self.last_error = None;
                        }
                        self.set_state(State::Idle);
                    }
                }
            }
            Err(error) => {
                let _ = saved.mark_failed();
                self.publish_saved();
                self.fail(with_kept(error));
            }
        }
        // 処理中に届いた開始・終了・取り消しの通知は捨てる。ほかの通知は順に処理する。
        let queued: Vec<Message> = receiver.try_iter().collect();
        for message in queued {
            match message {
                Message::Trigger(_) => log::info(LOG, "ignored trigger state=processing"),
                other => {
                    if !self.handle(other, receiver) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

fn with_kept(mut error: LayerError) -> LayerError {
    error.message = format!("{} {}", KEPT, error.message);
    error
}
