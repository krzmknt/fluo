//! メニューバー表示の層。
//!
//! 状態(待機、録音中、処理中、エラー)をメニューバーの絵の違いで示し、設定への入口になる
//! 項目を持つ。メインスレッドの待ち受けを持ち、常駐アプリはこの待ち受けの中でホットキーの層も回す。
//! メニューバーへの表示は tray-icon に任せる。
//!
//! - [`model`]: 示す中身と、項目の並びを作る規則。OS を使わない。
//! - [`icons`]: 状態ごとの絵。SVG から作る。
//! - `core`: 待ち受けが 1 回まわるたびに行うこと。OS の操作は代役に替えられる。
//! - `macos`: OS の操作。
//!
//! 制御部が伝えないこと(API キーの有無、言語モデルの取得の進み具合、当月にクラウド実行へ
//! 送った発話の合計時間、音のオン・オフ)は、[`create_with_feed`] が返す [`Feed`] で受け取る。

mod core;
pub mod icons;
#[cfg(target_os = "macos")]
mod macos;
pub mod model;

use std::sync::mpsc;

use fluo_core::{MenubarLayer, Paths};

pub use crate::core::{Feed, GUIDE_MARKER_NAME};
pub use crate::model::ModelFetch;

/// メニューバー表示の層を作る。常駐アプリが起動時に、メインスレッドで 1 回呼ぶ。
/// `paths` は、設定ファイルとユーザー辞書を開く項目のために受け取る。
pub fn create(paths: &Paths) -> Box<dyn MenubarLayer> {
    create_with_feed(paths).0
}

/// [`create`] と同じ層と、制御部が伝えないことを伝える口を作る。
pub fn create_with_feed(paths: &Paths) -> (Box<dyn MenubarLayer>, Feed) {
    let (sender, receiver) = mpsc::channel();
    let feed = Feed(sender.clone());
    let files = core::Files {
        config: paths.config_file(),
        dictionary: paths.dictionary_file(),
        guide_marker: paths.data_dir.join(GUIDE_MARKER_NAME),
    };
    #[cfg(target_os = "macos")]
    let layer: Box<dyn MenubarLayer> = Box::new(macos::MacMenubar::new(sender, receiver, files));
    #[cfg(not(target_os = "macos"))]
    let layer: Box<dyn MenubarLayer> = Box::new(headless::Headless::new(sender, receiver, files));
    (layer, feed)
}

/// macOS でない OS では、何も表示せずに待ち受けだけを回す。
#[cfg(not(target_os = "macos"))]
mod headless {
    use std::sync::mpsc::{Receiver, Sender};
    use std::thread;
    use std::time::Duration;

    use fluo_core::{MenubarEvent, MenubarLayer, StatusSink};

    use crate::core::{Files, Message, Sink};

    pub(crate) struct Headless {
        sender: Sender<Message>,
        _receiver: Receiver<Message>,
    }

    impl Headless {
        pub(crate) fn new(sender: Sender<Message>, receiver: Receiver<Message>, _: Files) -> Self {
            Headless {
                sender,
                _receiver: receiver,
            }
        }
    }

    impl MenubarLayer for Headless {
        fn status_sink(&self) -> Box<dyn StatusSink> {
            Box::new(Sink(self.sender.clone()))
        }

        fn run(&mut self, on_event: &mut dyn FnMut(MenubarEvent)) {
            loop {
                on_event(MenubarEvent::Tick);
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fluo_core::{Config, State, Status};
    use std::path::Path;
    use std::time::Duration;

    #[test]
    fn the_sink_and_the_feed_accept_everything_before_the_loop_runs() {
        let (menubar, feed) = create_with_feed(&Paths::under(Path::new("/tmp/fluo-test")));
        let mut sink = menubar.status_sink();
        sink.settings_changed(&Config::default());
        sink.show(&Status {
            state: State::Idle,
            last_error: None,
            config_error: None,
            notice: None,
            dictionary_words: 0,
        });
        feed.cloud_keys(true, false);
        feed.model_fetch(ModelFetch::Ready);
        feed.cloud_usage(Duration::from_secs(1));
        feed.sounds(false);
    }
}
