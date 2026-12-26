//! 途中経過の表示に見せる文字列と、動きの見え方を決める。OS を使わない。
//!
//! 行数に上限はなく、文字が増えるとウィンドウは必要なだけ高くなる。「…」で省略しない。
//! 画面の使える範囲の高さに入りきらないときだけ、先頭を落として最新の内容を残す(落とすのは
//! ウィンドウの操作の側で、文字の大きさを測って行う)。ここでは、測る前に、どの画面にも
//! 入りきらない分を文字数で落とす。

use fluo_core::Preview;

/// 測る前に残す文字数の上限。どの画面でも、使える範囲の高さに入る量より多めにとる
/// (途中経過は制御部が 2000 字までしか持たないので、ふつうは効かない)。
pub const MAX_CHARS: usize = 4000;

/// 録音中で、途中経過がまだないときの文。
pub const LISTENING: &str = "Listening…";
/// 録音を終えて、処理しているときの文(後ろに動く点を 3 つ添える)。
pub const PROCESSING: &str = "Processing";
/// コピーの知らせの文。入力欄がなく、整形済みテキストをクリップボードに残したときに、
/// 「Processing」と同じ場所へ出す。
pub const COPIED: &str = "Copied to clipboard — press ⌘V to paste";
/// コピーの知らせを出しておく時間(秒)。過ぎたら表示の側が消す。
pub const COPIED_SECONDS: f64 = 2.5;

/// ウィンドウに見せるもの。
#[derive(Clone, PartialEq, Eq)]
pub struct Content {
    /// 録音中か(録音中の印を出す)。偽なら処理中(処理中の印と動く点を出す)か、コピーの知らせ。
    pub recording: bool,
    /// コピーの知らせか(済みの印を出し、印も文字も動かさない)。
    pub copied: bool,
    /// 濃く出す部分。
    pub fixed: String,
    /// 薄く出す部分。
    pub tail: String,
}

impl std::fmt::Debug for Content {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Content(recording {}, copied {}, fixed {} chars, tail {} chars)",
            self.recording,
            self.copied,
            self.fixed.chars().count(),
            self.tail.chars().count()
        )
    }
}

/// 不透明度のスライダーを動かしているあいだに出す見本を出しておく時間(秒)。最後に動かしてから
/// この時間がたったら消す。
pub const SAMPLE_SECONDS: f64 = 1.5;

/// 不透明度のスライダーを動かしているあいだに出す見本。録音中と同じ見え方にする。
pub fn sample(percent: u8) -> Content {
    Content {
        recording: true,
        copied: false,
        fixed: format!("Preview Opacity {}%", percent),
        tail: " — this is how the live transcript looks".to_string(),
    }
}

/// 送られたものから、ウィンドウに見せるものを決める。隠すなら `None`。
pub fn content(preview: &Preview) -> Option<Content> {
    match preview {
        // 震わせるのは、いま見せているもの(ここでは決めない)。
        Preview::Hidden | Preview::Nothing => None,
        Preview::Processing => Some(Content {
            recording: false,
            copied: false,
            fixed: String::new(),
            tail: PROCESSING.to_string(),
        }),
        Preview::Copied => Some(Content {
            recording: false,
            copied: true,
            fixed: COPIED.to_string(),
            tail: String::new(),
        }),
        Preview::Recording { fixed, tail } if fixed.is_empty() && tail.is_empty() => {
            Some(Content {
                recording: true,
                copied: false,
                fixed: String::new(),
                tail: LISTENING.to_string(),
            })
        }
        Preview::Recording { fixed, tail } => {
            let (fixed, tail) = keep_last(fixed, tail, MAX_CHARS);
            Some(Content {
                recording: true,
                copied: false,
                fixed,
                tail,
            })
        }
    }
}

/// `fixed` と `tail` をつないだ文字列の末尾 `max` 文字だけを残す。「…」は付けない。
pub fn keep_last(fixed: &str, tail: &str, max: usize) -> (String, String) {
    let tail_count = tail.chars().count();
    let fixed_count = fixed.chars().count();
    if fixed_count + tail_count <= max {
        return (fixed.to_string(), tail.to_string());
    }
    if tail_count >= max {
        let tail: String = tail.chars().skip(tail_count - max).collect();
        return (String::new(), tail);
    }
    let keep = max - tail_count;
    let fixed: String = fixed.chars().skip(fixed_count - keep).collect();
    (fixed, tail.to_string())
}

/// 先頭から `drop` 文字を落とす(「…」は付けない)。画面の高さに収めるときに使う。
pub fn drop_head(fixed: &str, tail: &str, drop: usize) -> (String, String) {
    let total = fixed.chars().count() + tail.chars().count();
    keep_last(fixed, tail, total.saturating_sub(drop))
}

/// 録音中の印の濃さ(0〜1)。`seconds` は見せ始めてからの秒数。1.6 秒の周期でゆっくり脈打つ。
pub fn pulse(seconds: f64) -> f64 {
    let phase = (seconds / 1.6) * std::f64::consts::TAU;
    0.55 + 0.45 * (0.5 + 0.5 * phase.cos())
}

/// 処理中の 3 つの点の濃さ(0〜1)。`seconds` は見せ始めてからの秒数。濃い点が 1.2 秒で
/// 左から右へ流れる。
pub fn wave(seconds: f64) -> [f64; 3] {
    let mut alphas = [0.0; 3];
    for (index, alpha) in alphas.iter_mut().enumerate() {
        let phase = (seconds / 1.2 - index as f64 * 0.18) * std::f64::consts::TAU;
        *alpha = 0.2 + 0.8 * (0.5 + 0.5 * phase.cos()).powi(2);
    }
    alphas
}

/// 何も貼り付けなかったときに、表示を左右に震わせる時間(秒)。過ぎたら表示の側が消す。
pub const SHAKE_SECONDS: f64 = 0.45;

/// 震えの幅(ポイント)。
const SHAKE_POINTS: f64 = 8.0;
/// 震えの回数(左右 1 往復を 1 回とする)。
const SHAKE_TIMES: f64 = 3.0;

/// 震わせているあいだの、元の位置からの左右のずれ(ポイント、右が正)。`seconds` は震わせ
/// 始めてからの秒数。[`SHAKE_SECONDS`] のあいだに左右へ 3 回揺れ、だんだん小さくなって 0 に戻る。
pub fn shake_offset(seconds: f64) -> f64 {
    if !(0.0..SHAKE_SECONDS).contains(&seconds) {
        return 0.0;
    }
    let progress = seconds / SHAKE_SECONDS;
    let swing = (progress * SHAKE_TIMES * std::f64::consts::TAU).sin();
    (SHAKE_POINTS * (1.0 - progress) * swing).round()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shake_swings_both_ways_and_settles() {
        let offsets: Vec<f64> = (0..45).map(|i| shake_offset(i as f64 * 0.01)).collect();
        assert!(offsets.iter().any(|x| *x > 3.0) && offsets.iter().any(|x| *x < -3.0));
        assert!(offsets.iter().all(|x| x.abs() <= SHAKE_POINTS));
        assert_eq!(shake_offset(0.0), 0.0);
        assert_eq!(shake_offset(SHAKE_SECONDS), 0.0);
        assert_eq!(shake_offset(-1.0), 0.0);
    }

    #[test]
    fn short_text_is_kept_whole() {
        assert_eq!(
            keep_last("明日の", "会議", 10),
            ("明日の".to_string(), "会議".to_string())
        );
    }

    #[test]
    fn long_text_keeps_the_end() {
        assert_eq!(
            keep_last("あいうえおかきくけこ", "さしす", 6),
            ("くけこ".to_string(), "さしす".to_string())
        );
        assert_eq!(
            keep_last("あい", "うえおかき", 3),
            (String::new(), "おかき".to_string())
        );
    }

    #[test]
    fn drop_head_drops_from_the_start() {
        assert_eq!(
            drop_head("あいうえ", "お", 0),
            ("あいうえ".to_string(), "お".to_string())
        );
        assert_eq!(
            drop_head("あいうえ", "お", 2),
            ("うえ".to_string(), "お".to_string())
        );
    }

    #[test]
    fn states_map_to_contents() {
        assert_eq!(content(&Preview::Hidden), None);
        let processing = content(&Preview::Processing).unwrap();
        assert!(!processing.recording);
        assert_eq!(processing.tail, PROCESSING);
        assert!(!processing.copied);
        let copied = content(&Preview::Copied).unwrap();
        assert!(copied.copied && !copied.recording);
        assert_eq!(copied.fixed, COPIED);
        let listening = content(&Preview::Recording {
            fixed: String::new(),
            tail: String::new(),
        })
        .unwrap();
        assert!(listening.recording);
        assert_eq!(listening.tail, LISTENING);
        let partial = content(&Preview::Recording {
            fixed: "明日の".to_string(),
            tail: "会議".to_string(),
        })
        .unwrap();
        assert_eq!(partial.fixed, "明日の");
        assert_eq!(partial.tail, "会議");
    }

    #[test]
    fn the_marks_keep_moving() {
        // 録音中の印の濃さは時間とともに変わり、消えきらない。
        let samples: Vec<f64> = (0..32).map(|i| pulse(i as f64 * 0.05)).collect();
        assert!(samples.iter().all(|a| (0.5..=1.0).contains(a)));
        assert!(samples.iter().any(|a| *a > 0.95) && samples.iter().any(|a| *a < 0.6));
        // 処理中の点は、いちばん濃い点が時間とともに移る。
        let brightest = |t: f64| {
            let w = wave(t);
            (0..3).max_by(|a, b| w[*a].total_cmp(&w[*b])).unwrap()
        };
        let seen: std::collections::BTreeSet<usize> =
            (0..24).map(|i| brightest(i as f64 * 0.05)).collect();
        assert!(seen.len() >= 2);
        assert!(wave(0.3).iter().all(|a| (0.2..=1.0).contains(a)));
    }
}
