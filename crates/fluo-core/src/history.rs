//! 履歴。貼り付けた(またはクリップボードに残した、貼り付けに失敗した)整形済みテキストを、
//! 新しいものから残す。
//!
//! - 置き場所はデータのディレクトリの `history.txt`(利用者だけが読み書きできる 0600)。
//! - 件数の上限は [`MAX_ENTRIES`]、保存期間は [`RETENTION`]。超えたもの、過ぎたものは
//!   足すとき、読み込むとき、[`History::prune`] のときに消す。
//! - 中身は発話そのものなので、ログには件数だけを書き、文字列は書かない。
//!
//! ファイルは 1 行 1 件で、`時刻(ミリ秒)<TAB>結果<TAB>文字列` とする。文字列の `\`、
//! 改行、復帰、TAB は `\\`、`\n`、`\r`、`\t` にする。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::log;

/// ログに書く出どころの名前。
const LOG: &str = "history";

/// 履歴のファイルの名前。データのディレクトリに置く。
pub const HISTORY_FILE_NAME: &str = "history.txt";

/// 残す件数の上限。
pub const MAX_ENTRIES: usize = 50;

/// 残す期間。過ぎたものは消す。
pub const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// その整形済みテキストがどうなったか。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOutcome {
    /// 貼り付けた。
    Pasted,
    /// 入力欄がないので、貼り付けずにクリップボードに残した。
    Copied,
    /// 貼り付けできず、クリップボードに残した。
    LeftOnClipboard,
    /// 貼り付けの処理に失敗した。
    Failed,
}

impl HistoryOutcome {
    fn as_str(self) -> &'static str {
        match self {
            HistoryOutcome::Pasted => "pasted",
            HistoryOutcome::Copied => "copied",
            HistoryOutcome::LeftOnClipboard => "clipboard",
            HistoryOutcome::Failed => "failed",
        }
    }

    fn parse(text: &str) -> Option<HistoryOutcome> {
        match text {
            "pasted" => Some(HistoryOutcome::Pasted),
            "copied" => Some(HistoryOutcome::Copied),
            "clipboard" => Some(HistoryOutcome::LeftOnClipboard),
            "failed" => Some(HistoryOutcome::Failed),
            _ => None,
        }
    }
}

/// 履歴の 1 件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// 残した時刻(1970 年からのミリ秒)。1 件ずつ違う値で、項目を選ぶときの印にも使う。
    pub at_ms: u64,
    pub outcome: HistoryOutcome,
    /// 整形済みテキスト。
    pub text: String,
}

/// いまの時刻(1970 年からのミリ秒)。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

fn parse_line(line: &str) -> Option<HistoryEntry> {
    let mut parts = line.splitn(3, '\t');
    let at_ms = parts.next()?.parse().ok()?;
    let outcome = HistoryOutcome::parse(parts.next()?)?;
    let text = unescape(parts.next()?);
    Some(HistoryEntry {
        at_ms,
        outcome,
        text,
    })
}

/// 履歴。新しいものが先頭。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct History {
    /// 書き込むファイル。`None` ならファイルに書かない(テスト用)。
    path: Option<PathBuf>,
    entries: Vec<HistoryEntry>,
}

impl History {
    /// ファイルに書かない履歴。
    pub fn in_memory() -> History {
        History::default()
    }

    /// ファイルから読む。ないとき、読めないときは空にする。保存期間を過ぎたものは除く。
    pub fn open(path: PathBuf, now_ms: u64) -> History {
        let mut entries: Vec<HistoryEntry> = match fs::read_to_string(&path) {
            Ok(text) => text.lines().filter_map(parse_line).collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                log::warn(
                    LOG,
                    &format!("could not read the history: {}", error.kind()),
                );
                Vec::new()
            }
        };
        entries.sort_by(|a, b| b.at_ms.cmp(&a.at_ms));
        let mut history = History {
            path: Some(path),
            entries,
        };
        history.prune(now_ms);
        history
    }

    /// 新しいものから並べた履歴。
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// 印(残した時刻)から 1 件を引く。
    pub fn get(&self, at_ms: u64) -> Option<&HistoryEntry> {
        self.entries.iter().find(|entry| entry.at_ms == at_ms)
    }

    /// 1 件を先頭に足し、上限と保存期間を当てて書き込む。空の文字列は足さない。
    pub fn add(&mut self, text: &str, outcome: HistoryOutcome, now_ms: u64) {
        if text.trim().is_empty() {
            return;
        }
        // 印が重ならないようにする。
        let at_ms = match self.entries.first() {
            Some(newest) if newest.at_ms >= now_ms => newest.at_ms + 1,
            _ => now_ms,
        };
        self.entries.insert(
            0,
            HistoryEntry {
                at_ms,
                outcome,
                text: text.to_string(),
            },
        );
        self.cut(now_ms);
        self.save();
        log::info(LOG, &format!("added count={}", self.entries.len()));
    }

    /// 保存期間を過ぎたものと上限を超えたものを消す。消したものがあれば書き込み、真を返す。
    pub fn prune(&mut self, now_ms: u64) -> bool {
        let before = self.entries.len();
        self.cut(now_ms);
        let changed = self.entries.len() != before;
        if changed {
            self.save();
            log::info(LOG, &format!("pruned count={}", self.entries.len()));
        }
        changed
    }

    /// すべて消し、ファイルも消す。
    pub fn clear(&mut self) {
        self.entries.clear();
        if let Some(path) = &self.path {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => log::warn(
                    LOG,
                    &format!("could not remove the history: {}", error.kind()),
                ),
            }
        }
        log::info(LOG, "cleared");
    }

    fn cut(&mut self, now_ms: u64) {
        let oldest = now_ms.saturating_sub(RETENTION.as_millis() as u64);
        self.entries.retain(|entry| entry.at_ms >= oldest);
        self.entries.truncate(MAX_ENTRIES);
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if let Err(error) = write_private(path, &self.to_text()) {
            log::warn(
                LOG,
                &format!("could not write the history: {}", error.kind()),
            );
        }
    }

    fn to_text(&self) -> String {
        let mut text = String::new();
        for entry in &self.entries {
            text.push_str(&format!(
                "{}\t{}\t{}\n",
                entry.at_ms,
                entry.outcome.as_str(),
                escape(&entry.text)
            ));
        }
        text
    }
}

/// 利用者だけが読み書きできるファイル(0600)として、置き換えで書く。
fn write_private(path: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("txt.tmp");
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&temp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60 * 1000;

    #[test]
    fn newest_first_and_round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HISTORY_FILE_NAME);
        let mut history = History::open(path.clone(), 1_000);
        history.add(
            "first\nline two\twith tab \\ end",
            HistoryOutcome::Pasted,
            1_000,
        );
        history.add("second", HistoryOutcome::Failed, 2_000);
        history.add("   ", HistoryOutcome::Pasted, 3_000);
        assert_eq!(history.entries().len(), 2);
        assert_eq!(history.entries()[0].text, "second");

        let again = History::open(path.clone(), 3_000);
        assert_eq!(again.entries(), history.entries());
        assert_eq!(
            again.get(1_000).unwrap().text,
            "first\nline two\twith tab \\ end"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn keeps_the_limit_and_the_retention() {
        let mut history = History::in_memory();
        for i in 0..(MAX_ENTRIES as u64 + 5) {
            history.add(&format!("t{}", i), HistoryOutcome::Pasted, 10 * DAY + i);
        }
        assert_eq!(history.entries().len(), MAX_ENTRIES);
        assert_eq!(history.entries()[0].text, format!("t{}", MAX_ENTRIES + 4));
        assert!(!history.prune(10 * DAY + 100));
        assert!(history.prune(18 * DAY));
        assert!(history.entries().is_empty());
    }

    #[test]
    fn same_time_gets_distinct_marks() {
        let mut history = History::in_memory();
        history.add("a", HistoryOutcome::Copied, 5);
        history.add("b", HistoryOutcome::Copied, 5);
        assert_eq!(history.entries()[0].at_ms, 6);
        assert_eq!(history.get(5).unwrap().text, "a");
    }

    #[test]
    fn clear_removes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HISTORY_FILE_NAME);
        let mut history = History::open(path.clone(), 0);
        history.add("x", HistoryOutcome::LeftOnClipboard, 1);
        assert!(path.exists());
        history.clear();
        assert!(!path.exists());
        assert!(History::open(path, 2).entries().is_empty());
    }
}
