//! 録音中の途中の音声認識の段取り。OS も層も使わない。
//!
//! - 確定した途中経過: 続けて 2 回の途中の音声認識で同じだった、先頭からの部分。
//!   末尾の句読点と空白は確定に含めない(次の回で続きの語がつくと変わりうるため)。
//! - 回す間隔: 最初の回は録音を始めて [`FIRST_AFTER`] の後。その後は、前の回が終わってから、
//!   その回にかかった時間だけあける(下限 [`MIN_GAP`]、上限 [`MAX_GAP`])。GPU を使う時間を
//!   録音中の半分ほどに抑えつつ、話してから途中経過に出るまでを短くする。
//! - 書き起こす範囲: 音声認識モデルは 1 回に 29 秒([`WINDOW`])までしか扱えない。そこで、
//!   書き起こす範囲の始まり(起点)から [`COMMIT_AFTER`] 以上たった時刻に始めた回の途中経過を
//!   丸ごと確定に繰り入れ、起点をその回を始めた時刻へ進める。次の回からは起点より後の録音だけを
//!   書き起こし、繰り入れた分の後ろにつなぐ。こうして、話し続けるあいだ途中経過が伸び続ける
//!   (起点で語が切れると、その語が崩れることがある。貼り付ける文には使わないので受け入れる)。

use std::time::{Duration, Instant};

/// 録音を始めてから最初の回までの間隔。
pub const FIRST_AFTER: Duration = Duration::from_millis(500);
/// 前の回が終わってから次の回までの、最も短い間隔。
pub const MIN_GAP: Duration = Duration::from_millis(250);
/// 間隔を広げるときの上限。
pub const MAX_GAP: Duration = Duration::from_secs(5);
/// 途中の音声認識に渡す録音の長さの上限(音声認識モデルが 1 回に扱える長さ)。
pub const WINDOW: Duration = Duration::from_secs(29);
/// 起点からこれ以上たって始めた回の途中経過を確定に繰り入れ、起点を進める。回の間隔が
/// 広がっても [`WINDOW`] を超えないように、余裕を持たせる。
pub const COMMIT_AFTER: Duration = Duration::from_secs(18);
/// 繰り入れた途中経過を持っておく文字数の上限(途中経過の表示に出せるのはずっと少ない)。
pub const KEEP_CHARS: usize = 2000;

/// 確定に含めない末尾の文字(句読点と空白)。
fn is_trailing_mark(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '。' | '、' | '，' | '．' | '.' | ',' | '!' | '?' | '！' | '？' | '・' | '…'
        )
}

/// 前の回の途中経過 `previous` と今の回の途中経過 `current` から、確定した途中経過と
/// 末尾(書き換わりうる部分)を分けて返す。2 つをつなぐと `current` になる。
pub fn split_fixed(previous: Option<&str>, current: &str) -> (String, String) {
    let Some(previous) = previous else {
        return (String::new(), current.to_string());
    };
    let mut end = 0;
    for ((index, a), b) in current.char_indices().zip(previous.chars()) {
        if a != b {
            break;
        }
        end = index + a.len_utf8();
    }
    let fixed = current[..end].trim_end_matches(is_trailing_mark);
    (fixed.to_string(), current[fixed.len()..].to_string())
}

/// 繰り入れた途中経過 `head` の後ろに `rest` をつなぐ。どちらも英数字で接するときだけ空白を挟む
/// (日本語は詰めてつなぐ)。
fn join(head: &str, rest: &str) -> String {
    match (head.chars().last(), rest.chars().next()) {
        (Some(a), Some(b)) if a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric() => {
            format!("{} {}", head, rest)
        }
        _ => format!("{}{}", head, rest),
    }
}

/// 末尾の `max` 文字だけを残す。
fn keep_last(text: String, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text;
    }
    text.chars().skip(count - max).collect()
}

/// 1 回にかかった時間から、次の回までの間隔を決める(かかった時間と同じ、下限と上限つき)。
pub fn next_gap(elapsed: Duration) -> Duration {
    elapsed.clamp(MIN_GAP, MAX_GAP)
}

/// 1 回の録音のあいだの、途中の音声認識の段取り。
#[derive(Debug)]
pub struct Partials {
    /// 次の回を始めてよい時刻。
    pub next_at: Instant,
    /// 書き起こす範囲の始まり(起点)。録音の、この時刻より後だけを書き起こす。
    base: Instant,
    /// 起点より前の録音の途中経過(確定に繰り入れたもの)。発話の内容なので、ログに書かない。
    committed: String,
    /// 前の回の途中経過(起点より後の分)。発話の内容なので、ログに書かない。
    previous: Option<String>,
    /// 途中経過の表示へ最後に送ったもの。
    shown: (String, String),
    /// 回した数、失敗して捨てた数、かかった時間の合計と最大(ログに書く)。
    pub runs: u32,
    pub dropped: u32,
    pub total: Duration,
    pub longest: Duration,
}

impl Partials {
    /// 録音を始めた時刻 `now` から段取りを始める。最初の回は [`FIRST_AFTER`] の後。
    pub fn new(now: Instant) -> Self {
        Partials {
            next_at: now + FIRST_AFTER,
            base: now,
            committed: String::new(),
            previous: None,
            shown: (String::new(), String::new()),
            runs: 0,
            dropped: 0,
            total: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    /// 時刻 `now` に始める回で書き起こす、録音の末尾の長さ(起点から今まで、上限 [`WINDOW`])。
    pub fn span(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.base).min(WINDOW)
    }

    /// 1 回が終わった。`result` は途中経過(失敗なら `None`)、`elapsed` はかかった時間、
    /// `now` は終わった時刻。表示を替えるべきなら、確定した途中経過と末尾を返す。
    pub fn finish(
        &mut self,
        result: Option<String>,
        elapsed: Duration,
        now: Instant,
    ) -> Option<(String, String)> {
        self.runs += 1;
        self.total += elapsed;
        self.longest = self.longest.max(elapsed);
        self.next_at = now + next_gap(elapsed);
        let Some(current) = result else {
            self.dropped += 1;
            return None;
        };
        let current = current.trim().to_string();
        let (fixed, tail) = split_fixed(self.previous.as_deref(), &current);
        let split = (join(&self.committed, &fixed), tail);
        // 起点から十分たって始めた回なら、その途中経過を確定に繰り入れ、起点を進める。
        let started = now.checked_sub(elapsed).unwrap_or(now);
        if started.saturating_duration_since(self.base) >= COMMIT_AFTER {
            self.committed = keep_last(join(&self.committed, &current), KEEP_CHARS);
            self.base = started;
            self.previous = None;
        } else {
            self.previous = Some(current);
        }
        if split == self.shown {
            return None;
        }
        self.shown = split.clone();
        Some(split)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_result_is_all_tail() {
        assert_eq!(
            split_fixed(None, "明日の会議"),
            (String::new(), "明日の会議".to_string())
        );
    }

    #[test]
    fn the_common_head_is_fixed_without_trailing_marks() {
        assert_eq!(
            split_fixed(Some("明日の会議は、"), "明日の会議は、15 時から"),
            ("明日の会議は".to_string(), "、15 時から".to_string())
        );
        assert_eq!(
            split_fixed(Some("明日の怪奇"), "明日の会議です"),
            ("明日の".to_string(), "会議です".to_string())
        );
        assert_eq!(
            split_fixed(Some("全然違う"), "明日"),
            (String::new(), "明日".to_string())
        );
        // 同じなら全体が確定(末尾の句読点は除く)。
        assert_eq!(
            split_fixed(Some("はい。"), "はい。"),
            ("はい".to_string(), "。".to_string())
        );
    }

    #[test]
    fn the_gap_follows_the_time_a_run_took() {
        assert_eq!(next_gap(Duration::from_millis(100)), MIN_GAP);
        assert_eq!(next_gap(MIN_GAP), MIN_GAP);
        assert_eq!(
            next_gap(Duration::from_millis(400)),
            Duration::from_millis(400)
        );
        assert_eq!(
            next_gap(Duration::from_millis(1500)),
            Duration::from_millis(1500)
        );
        assert_eq!(next_gap(Duration::from_secs(8)), MAX_GAP);
    }

    #[test]
    fn partials_report_only_changes_and_count_drops() {
        let start = Instant::now();
        let mut partials = Partials::new(start);
        assert_eq!(partials.next_at, start + FIRST_AFTER);

        let shown = partials.finish(
            Some("明日の".to_string()),
            Duration::from_millis(200),
            start,
        );
        assert_eq!(shown, Some((String::new(), "明日の".to_string())));
        assert_eq!(partials.next_at, start + MIN_GAP);

        let shown = partials.finish(
            Some("明日の会議".to_string()),
            Duration::from_millis(200),
            start,
        );
        assert_eq!(shown, Some(("明日の".to_string(), "会議".to_string())));

        // 失敗は捨て、表示を替えない。前の回の途中経過も替えない。
        assert_eq!(
            partials.finish(None, Duration::from_millis(1500), start),
            None
        );
        assert_eq!(partials.next_at, start + Duration::from_millis(1500));

        let shown = partials.finish(
            Some("明日の会議".to_string()),
            Duration::from_millis(200),
            start,
        );
        assert_eq!(shown, Some(("明日の会議".to_string(), String::new())));
        assert_eq!(
            partials.finish(
                Some("明日の会議".to_string()),
                Duration::from_millis(200),
                start
            ),
            None
        );
        assert_eq!((partials.runs, partials.dropped), (5, 1));
        assert_eq!(partials.longest, Duration::from_millis(1500));
    }

    #[test]
    fn long_speech_keeps_growing_past_the_window() {
        // 話し続けると、29 秒を超えた分も途中経過の先頭に残り、途中経過が伸び続ける。
        let start = Instant::now();
        let mut partials = Partials::new(start);
        let run = Duration::from_millis(500);
        let at = |seconds: u64| start + Duration::from_secs(seconds) + run;

        assert_eq!(
            partials.span(start + Duration::from_secs(10)),
            Duration::from_secs(10)
        );
        partials.finish(Some("一つ目の話".to_string()), run, at(10));
        // 起点から 18 秒以上たって始めた回の途中経過を繰り入れ、起点を進める。
        let shown = partials.finish(Some("一つ目の話です。".to_string()), run, at(20));
        assert_eq!(
            shown,
            Some(("一つ目の話".to_string(), "です。".to_string()))
        );
        assert_eq!(partials.span(at(22)), at(22) - (at(20) - run));
        // 次の回は起点より後の録音だけで、繰り入れた分の後ろにつなぐ。
        let shown = partials.finish(Some("二つ目".to_string()), run, at(25));
        assert_eq!(
            shown,
            Some(("一つ目の話です。".to_string(), "二つ目".to_string()))
        );
        let shown = partials.finish(Some("二つ目の話".to_string()), run, at(30));
        assert_eq!(
            shown,
            Some(("一つ目の話です。二つ目".to_string(), "の話".to_string()))
        );
        // 録音がどれほど長くても、1 回に渡す長さは上限を超えない。
        assert_eq!(partials.span(start + Duration::from_secs(600)), WINDOW);
    }

    #[test]
    fn english_is_joined_with_a_space() {
        assert_eq!(join("see you", "tomorrow"), "see you tomorrow");
        assert_eq!(join("会議は", "三時"), "会議は三時");
        assert_eq!(join("", "三時"), "三時");
        assert_eq!(keep_last("あいうえお".to_string(), 3), "うえお");
    }
}
