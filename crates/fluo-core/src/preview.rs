//! 途中経過の表示へ送る中身と、走っている音声認識を外から止める合図。
//!
//! 途中経過は発話の内容そのものなので、`Debug` で中身を出さない(長さだけを出す)。
//! ログにもファイルにも書かない。

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 途中経過の表示に出すもの。
#[derive(Clone, PartialEq, Eq)]
pub enum Preview {
    /// 出さない(消す)。
    Hidden,
    /// 録音中。`fixed` は確定した途中経過(濃く出す)、`tail` は書き換わりうる末尾(薄く出す)。
    /// どちらも空なら、録音中の印だけを出す。
    Recording { fixed: String, tail: String },
    /// 録音を終えて、音声認識から貼り付けまでを行っている。
    Processing,
    /// 入力欄がなく、整形済みテキストをクリップボードに残した(コピーの知らせ)。表示の側が
    /// 短時間で消す。途中経過の表示がオフでも送る。
    Copied,
    /// 話し声がなく(または言葉を聞き取れず)何も貼り付けなかった。表示の側が、いま出している
    /// ものを左右に短く震わせてから消す。何も出していなければ何もしない。
    Nothing,
}

impl fmt::Debug for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Preview::Hidden => write!(f, "Hidden"),
            Preview::Recording { fixed, tail } => write!(
                f,
                "Recording(fixed {} chars, tail {} chars)",
                fixed.chars().count(),
                tail.chars().count()
            ),
            Preview::Processing => write!(f, "Processing"),
            Preview::Copied => write!(f, "Copied"),
            Preview::Nothing => write!(f, "Nothing"),
        }
    }
}

/// 途中経過の表示への送り口。制御部のスレッドから呼ばれるので、実装はメインスレッドの
/// 待ち受けへ伝言を送るだけにする。
pub trait PreviewSink: Send {
    /// 出すものを替える。
    fn show(&mut self, preview: &Preview);
}

/// 何も出さない送り口。途中経過の表示を持たない組み立て(確認の道具、テスト)で使う。
pub struct NoPreview;

impl PreviewSink for NoPreview {
    fn show(&mut self, _preview: &Preview) {}
}

/// 走っている音声認識を外から止める合図。複製したものはどれも同じ合図を指す。
/// どのスレッドからでも立てられる。
#[derive(Clone, Default)]
pub struct Abort(Arc<AtomicBool>);

impl Abort {
    pub fn new() -> Self {
        Abort::default()
    }

    /// 合図を立てる。走っている音声認識は、なるべく早く止まってエラーを返す。
    pub fn raise(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// 合図を下ろす。
    pub fn clear(&self) {
        self.0.store(false, Ordering::SeqCst);
    }

    /// 合図が立っているか。
    pub fn is_raised(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// 合図そのもの。C の関数へ渡すのに使う。
    pub fn flag(&self) -> &AtomicBool {
        &self.0
    }
}

impl fmt::Debug for Abort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Abort({})", self.is_raised())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abort_is_shared_by_clones() {
        let abort = Abort::new();
        let other = abort.clone();
        assert!(!abort.is_raised());
        other.raise();
        assert!(abort.is_raised());
        abort.clear();
        assert!(!other.is_raised());
    }

    #[test]
    fn debug_does_not_show_the_text() {
        let preview = Preview::Recording {
            fixed: "秘密の話".to_string(),
            tail: "です".to_string(),
        };
        let text = format!("{:?}", preview);
        assert!(!text.contains("秘密"));
        assert!(text.contains("4 chars"));
    }
}
