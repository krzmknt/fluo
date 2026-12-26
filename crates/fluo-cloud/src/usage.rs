//! クラウド実行へ送った発話の長さの、月ごとの記録。
//!
//! 置き場所は `<データのディレクトリ>/cloud-usage.json`(既定は
//! `~/Library/Application Support/fluo/cloud-usage.json`)。中身は月(利用者の時刻での
//! `YYYY-MM`)ごとの合計の長さ(ミリ秒)だけで、発話の内容、生テキスト、事業者の名前は残さない。
//!
//! ```json
//! {"months":{"2026-12":{"milliseconds":754000}}}
//! ```

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use fluo_core::Paths;
use serde_json::{json, Map, Value};

/// 記録のファイルの名前。
pub const USAGE_FILE_NAME: &str = "cloud-usage.json";

/// 月ごとの記録。
#[derive(Debug, Clone)]
pub(crate) struct UsageLog {
    path: PathBuf,
}

impl UsageLog {
    pub fn new(paths: &Paths) -> UsageLog {
        UsageLog {
            path: paths.data_dir.join(USAGE_FILE_NAME),
        }
    }

    /// 当月に、発話の長さを足す。
    pub fn add(&self, length: Duration) -> io::Result<()> {
        self.add_to(&current_month(), length)
    }

    /// 当月の合計。記録がなければ 0。
    pub fn current_total(&self) -> Duration {
        self.total_of(&current_month())
    }

    pub fn add_to(&self, month: &str, length: Duration) -> io::Result<()> {
        let mut months = self.read();
        let total = milliseconds(&months, month).saturating_add(length.as_millis() as u64);
        months.insert(month.to_string(), json!({ "milliseconds": total }));
        let text = json!({ "months": months }).to_string();
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        // 書きかけを残さないよう、別の名前で書いてから置き換える。
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".new");
        fs::write(&temporary, text)?;
        fs::rename(&temporary, &self.path)
    }

    pub fn total_of(&self, month: &str) -> Duration {
        Duration::from_millis(milliseconds(&self.read(), month))
    }

    /// 月ごとの記録を読む。ファイルがない、または読めない形なら空。
    fn read(&self) -> Map<String, Value> {
        fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|value| value.get("months")?.as_object().cloned())
            .unwrap_or_default()
    }
}

fn milliseconds(months: &Map<String, Value>, month: &str) -> u64 {
    months
        .get(month)
        .and_then(|entry| entry.get("milliseconds"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// 当月。利用者の時刻(端末に設定された時間帯)での `YYYY-MM`。
pub(crate) fn current_month() -> String {
    // SAFETY: time は引数が null なら時刻を返すだけで、localtime_r は渡した領域にだけ書く。
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    format!("{:04}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_up_per_month() {
        let dir = tempfile::tempdir().unwrap();
        let log = UsageLog::new(&Paths::under(dir.path()));
        assert_eq!(log.total_of("2026-12"), Duration::ZERO);
        log.add_to("2026-11", Duration::from_secs(60)).unwrap();
        log.add_to("2026-12", Duration::from_millis(10_500))
            .unwrap();
        log.add_to("2026-12", Duration::from_millis(4_250)).unwrap();
        assert_eq!(log.total_of("2026-12"), Duration::from_millis(14_750));
        assert_eq!(log.total_of("2026-11"), Duration::from_secs(60));
        assert_eq!(log.total_of("2027-01"), Duration::ZERO);

        // 別に作り直しても、同じファイルから読む。
        let again = UsageLog::new(&Paths::under(dir.path()));
        assert_eq!(again.total_of("2026-12"), Duration::from_millis(14_750));
    }

    #[test]
    fn the_file_holds_only_months_and_lengths() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let log = UsageLog::new(&paths);
        log.add_to("2026-12", Duration::from_secs(10)).unwrap();
        let text = fs::read_to_string(paths.data_dir.join(USAGE_FILE_NAME)).unwrap();
        assert_eq!(text, r#"{"months":{"2026-12":{"milliseconds":10000}}}"#);
    }

    #[test]
    fn a_broken_file_counts_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        fs::create_dir_all(&paths.data_dir).unwrap();
        fs::write(paths.data_dir.join(USAGE_FILE_NAME), "こわれた").unwrap();
        let log = UsageLog::new(&paths);
        assert_eq!(log.total_of("2026-12"), Duration::ZERO);
        log.add_to("2026-12", Duration::from_secs(1)).unwrap();
        assert_eq!(log.total_of("2026-12"), Duration::from_secs(1));
    }

    #[test]
    fn current_month_has_the_expected_form() {
        let month = current_month();
        let (year, number) = month.split_once('-').unwrap();
        assert_eq!(year.len(), 4);
        assert!((1..=12).contains(&number.parse::<u32>().unwrap()));
        assert_eq!(number.len(), 2);

        let dir = tempfile::tempdir().unwrap();
        let log = UsageLog::new(&Paths::under(dir.path()));
        log.add(Duration::from_secs(3)).unwrap();
        assert_eq!(log.current_total(), Duration::from_secs(3));
    }
}
