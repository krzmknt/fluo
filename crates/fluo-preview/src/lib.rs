//! 途中経過の表示の層。
//!
//! 録音中に、画面の下端の中央(動かしたらその位置)へ半透明の小さなウィンドウを出し、
//! 途中経過を見せる。確定した途中経過は濃く、書き換わりうる末尾は薄く出す。行数が増えると
//! 高くなり、高さの上限を超えた分は先頭を落として末尾を見せる。録音中は印が脈打ち、録音を
//! 終えたら「Processing」と流れる点を出し、制御部が消すまで残す。入力欄がなく整形済みテキストを
//! クリップボードに残したときは、同じ場所にコピーの知らせを出し、[`text::COPIED_SECONDS`] 秒で
//! 自分で消す(途中経過の表示がオフでも出す)。話し声がなく何も貼り付けなかったときは、
//! 出している表示を左右に [`text::SHAKE_SECONDS`] 秒震わせてから自分で消す(出していなければ
//! 何もしない)。
//!
//! - 制御部のスレッドからは [`create`] が返す送り口([`PreviewSink`])で送るだけにする。
//!   ウィンドウの操作は、メインスレッドの待ち受けが 1 回まわるたびに [`PreviewWindow::pump`]
//!   で行う。
//! - ウィンドウは入力の受け先を奪わない(前面に出ても、入力先のアプリが入力を受け続ける)。
//!   マウスの操作は表示のどこでも受け(どこを掴んでドラッグしても動く。表示の上のクリックは
//!   下のアプリへ通らない)。画面の共有と録画に写さない。全画面のアプリの上と、
//!   どの操作スペースにも出る。
//! - 不透明度は設定(`preview.opacity`)で替える。動かした位置は次回も使う。
//! - 途中経過はログにもファイルにも書かない(位置のファイルには割合 2 つだけを書く)。
//!
//! - [`text`]: 見せる文字列の切り詰めと、印の動き。OS を使わない。
//! - [`place`]: 位置と大きさの上限、動かした位置の読み書き。OS を使わない。
//! - `macos`: ウィンドウの操作。

#[cfg(target_os = "macos")]
mod macos;
pub mod place;
pub mod text;

use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use fluo_core::{Preview, PreviewSink};

/// 制御部のスレッドからの送り口。メインスレッドの待ち受けへ伝言を送るだけにする。
struct Sink(Sender<Preview>);

impl PreviewSink for Sink {
    fn show(&mut self, preview: &Preview) {
        // 待ち受けが終わった後の伝言は捨てる。
        let _ = self.0.send(preview.clone());
    }
}

/// ウィンドウの操作。実機([`macos`])と、表示を持たない OS の代役が満たす。
pub(crate) trait Surface {
    /// 見せるものを替える。
    fn show(&mut self, content: &text::Content);
    /// 隠す。
    fn hide(&mut self);
    /// いま見せているものを、その場で左右に短く震わせ始める([`text::SHAKE_SECONDS`] 秒)。
    /// 消すのは呼び出し側([`Surface::hide`])。
    fn shake(&mut self);
    /// 不透明度(パーセント)を替える。
    fn set_opacity(&mut self, percent: u8);
    /// メインスレッドの待ち受けが 1 回まわるたびに呼ぶ。印を動かし、ドラッグと
    /// 画面の大きさの変化に合わせて位置を直す。
    fn tick(&mut self);
}

/// メインスレッドの側。ウィンドウを持つ。
pub struct PreviewWindow {
    receiver: Receiver<Preview>,
    surface: Box<dyn Surface>,
    /// いま見せているもの。
    current: Preview,
    /// コピーの知らせを消す時刻。
    copied_until: Option<Instant>,
    /// 何も貼り付けなかったときの震えを終えて消す時刻。
    shake_until: Option<Instant>,
    /// 不透明度の見本を消す時刻。
    sample_until: Option<Instant>,
}

impl PreviewWindow {
    /// 届いた伝言を片づけ、最後のものに合わせてウィンドウを替える。メインスレッドの待ち受けが
    /// 1 回まわるたびに、メインスレッドから呼ぶ。
    pub fn pump(&mut self) {
        self.pump_at(Instant::now());
    }

    fn pump_at(&mut self, now: Instant) {
        if let Some(latest) = self.receiver.try_iter().last() {
            if latest == Preview::Nothing {
                // 何も貼り付けなかった。いま出しているものを震わせてから消す。何も出して
                // いなければ何もしない(途中経過の表示がオフのとき)。
                if self.current != Preview::Hidden && self.current != Preview::Nothing {
                    self.surface.shake();
                    self.shake_until = Some(now + Duration::from_secs_f64(text::SHAKE_SECONDS));
                    self.copied_until = None;
                    self.sample_until = None;
                    self.current = Preview::Nothing;
                }
            } else if latest != self.current || latest == Preview::Copied {
                // コピーの知らせは、続けて届いても出し直して時間を延ばす。
                match text::content(&latest) {
                    Some(content) => self.surface.show(&content),
                    None => self.surface.hide(),
                }
                self.copied_until = (latest == Preview::Copied)
                    .then(|| now + Duration::from_secs_f64(text::COPIED_SECONDS));
                self.sample_until = None;
                self.shake_until = None;
                self.current = latest;
            }
        }
        if self.shake_until.is_some_and(|until| now >= until) {
            self.shake_until = None;
            self.surface.hide();
            self.current = Preview::Hidden;
        }
        if self.copied_until.is_some_and(|until| now >= until) {
            self.copied_until = None;
            self.surface.hide();
            self.current = Preview::Hidden;
        }
        if self.sample_until.is_some_and(|until| now >= until) {
            self.sample_until = None;
            if self.current == Preview::Hidden {
                self.surface.hide();
            }
        }
        self.surface.tick();
    }

    /// 背景の不透明度(パーセント)を替える。起動時と設定を読み直したときに、メインスレッドから呼ぶ。
    pub fn set_opacity(&mut self, percent: u8) {
        self.surface.set_opacity(percent);
    }

    /// 不透明度のスライダーを動かしているあいだに呼ぶ。背景の不透明度をすぐ替え、何も出して
    /// いなければ見本を出す(最後に呼んでから [`text::SAMPLE_SECONDS`] 秒で消す)。
    pub fn sample_opacity(&mut self, percent: u8) {
        self.sample_opacity_at(percent, Instant::now());
    }

    fn sample_opacity_at(&mut self, percent: u8, now: Instant) {
        self.surface.set_opacity(percent);
        if self.current == Preview::Hidden {
            self.surface.show(&text::sample(percent));
            self.sample_until = Some(now + Duration::from_secs_f64(text::SAMPLE_SECONDS));
        }
    }
}

/// 途中経過の表示の層を作る。常駐アプリが起動時に、メインスレッドで 1 回呼ぶ。
/// ウィンドウは最初に見せるときに作る。動かした位置は `data_dir` の下の
/// [`place::FILE_NAME`] に覚える。
pub fn create(data_dir: &Path) -> (PreviewWindow, Box<dyn PreviewSink>) {
    #[cfg(target_os = "macos")]
    let surface: Box<dyn Surface> =
        Box::new(macos::MacSurface::new(data_dir.join(place::FILE_NAME)));
    #[cfg(not(target_os = "macos"))]
    let surface: Box<dyn Surface> = {
        let _ = data_dir;
        Box::new(Nothing)
    };
    create_with(surface)
}

fn create_with(surface: Box<dyn Surface>) -> (PreviewWindow, Box<dyn PreviewSink>) {
    let (sender, receiver) = mpsc::channel();
    let window = PreviewWindow {
        receiver,
        surface,
        current: Preview::Hidden,
        copied_until: None,
        shake_until: None,
        sample_until: None,
    };
    (window, Box::new(Sink(sender)))
}

/// 表示を持たない OS の代役。
#[cfg(not(target_os = "macos"))]
struct Nothing;

#[cfg(not(target_os = "macos"))]
impl Surface for Nothing {
    fn show(&mut self, _content: &text::Content) {}
    fn hide(&mut self) {}
    fn shake(&mut self) {}
    fn set_opacity(&mut self, _percent: u8) {}
    fn tick(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// 代役のウィンドウ。操作を記録する。
    struct Recorded(Arc<Mutex<Vec<Option<text::Content>>>>);

    impl Surface for Recorded {
        fn show(&mut self, content: &text::Content) {
            self.0.lock().unwrap().push(Some(content.clone()));
        }
        fn hide(&mut self) {
            self.0.lock().unwrap().push(None);
        }
        fn shake(&mut self) {
            self.0.lock().unwrap().push(Some(shaken()));
        }
        fn set_opacity(&mut self, _percent: u8) {}
        fn tick(&mut self) {}
    }

    /// 震わせたことを記録に残す印。
    fn shaken() -> text::Content {
        text::Content {
            recording: false,
            copied: false,
            fixed: "(shake)".to_string(),
            tail: String::new(),
        }
    }

    #[test]
    fn nothing_shakes_what_is_shown_then_hides_by_itself() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (mut window, mut sink) = create_with(Box::new(Recorded(seen.clone())));
        let start = Instant::now();
        let shaking = Duration::from_secs_f64(text::SHAKE_SECONDS);

        sink.show(&Preview::Recording {
            fixed: "あ".to_string(),
            tail: String::new(),
        });
        window.pump_at(start);
        sink.show(&Preview::Nothing);
        window.pump_at(start);
        window.pump_at(start + shaking - Duration::from_millis(25));
        window.pump_at(start + shaking);
        window.pump_at(start + shaking * 2);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].as_ref().unwrap().fixed, "あ");
        assert_eq!(seen[1], Some(shaken()));
        assert!(seen[2].is_none());
    }

    #[test]
    fn nothing_does_nothing_when_nothing_is_shown() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (mut window, mut sink) = create_with(Box::new(Recorded(seen.clone())));
        let start = Instant::now();

        sink.show(&Preview::Nothing);
        window.pump_at(start);
        window.pump_at(start + Duration::from_secs(10));

        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn next_recording_stops_the_shake() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (mut window, mut sink) = create_with(Box::new(Recorded(seen.clone())));
        let start = Instant::now();
        let recording = Preview::Recording {
            fixed: String::new(),
            tail: String::new(),
        };

        sink.show(&recording);
        window.pump_at(start);
        sink.show(&Preview::Nothing);
        window.pump_at(start);
        sink.show(&recording);
        window.pump_at(start + Duration::from_millis(100));
        // 録音中の表示を、震えの時間切れで消さない。
        window.pump_at(start + Duration::from_secs(10));

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[1], Some(shaken()));
        assert!(seen[2].as_ref().unwrap().recording);
    }

    #[test]
    fn pump_applies_only_the_latest_change() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (mut window, mut sink) = create_with(Box::new(Recorded(seen.clone())));

        window.pump();
        assert!(seen.lock().unwrap().is_empty());

        sink.show(&Preview::Recording {
            fixed: String::new(),
            tail: "あ".to_string(),
        });
        sink.show(&Preview::Recording {
            fixed: "あ".to_string(),
            tail: "い".to_string(),
        });
        window.pump();
        // 同じものは送り直さない。
        sink.show(&Preview::Recording {
            fixed: "あ".to_string(),
            tail: "い".to_string(),
        });
        window.pump();
        sink.show(&Preview::Processing);
        sink.show(&Preview::Hidden);
        window.pump();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0].as_ref().unwrap().fixed, "あ".to_string());
        assert!(seen[1].is_none());
    }

    #[test]
    fn copied_replaces_processing_and_hides_by_itself() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (mut window, mut sink) = create_with(Box::new(Recorded(seen.clone())));
        let start = Instant::now();

        sink.show(&Preview::Processing);
        window.pump_at(start);
        sink.show(&Preview::Copied);
        window.pump_at(start);
        let shown = Duration::from_secs_f64(text::COPIED_SECONDS);
        window.pump_at(start + shown - Duration::from_millis(25));
        window.pump_at(start + shown);
        window.pump_at(start + shown * 2);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 3);
        assert!(!seen[0].as_ref().unwrap().copied);
        assert_eq!(seen[1].as_ref().unwrap().fixed, text::COPIED);
        assert!(seen[2].is_none());
    }

    #[test]
    fn the_opacity_sample_shows_while_sliding_and_hides_by_itself() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (mut window, mut sink) = create_with(Box::new(Recorded(seen.clone())));
        let start = Instant::now();
        let shown = Duration::from_secs_f64(text::SAMPLE_SECONDS);

        window.sample_opacity_at(60, start);
        window.sample_opacity_at(80, start + Duration::from_millis(500));
        window.pump_at(start + shown);
        window.pump_at(start + Duration::from_millis(500) + shown);
        // 録音中は見本で置き換えず、時間切れでも消さない。
        sink.show(&Preview::Recording {
            fixed: "あ".to_string(),
            tail: String::new(),
        });
        window.pump_at(start + shown * 3);
        window.sample_opacity_at(30, start + shown * 3);
        window.pump_at(start + shown * 6);

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[0].as_ref().unwrap().fixed, "Preview Opacity 60%");
        assert_eq!(seen[1].as_ref().unwrap().fixed, "Preview Opacity 80%");
        assert!(seen[2].is_none());
        assert_eq!(seen[3].as_ref().unwrap().fixed, "あ");
    }

    #[test]
    fn next_recording_replaces_the_copied_notice() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (mut window, mut sink) = create_with(Box::new(Recorded(seen.clone())));
        let start = Instant::now();

        sink.show(&Preview::Copied);
        window.pump_at(start);
        sink.show(&Preview::Recording {
            fixed: String::new(),
            tail: String::new(),
        });
        window.pump_at(start + Duration::from_millis(500));
        // 録音中の表示を、コピーの知らせの時間切れで消さない。
        window.pump_at(start + Duration::from_secs(10));

        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[1].as_ref().unwrap().recording);
    }
}
