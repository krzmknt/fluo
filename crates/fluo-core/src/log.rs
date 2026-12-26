//! 常駐アプリのログ。
//!
//! 置き場所は [`crate::Paths::log_file`](既定は `~/Library/Logs/fluo/fluo.log`)。
//! 1 件が 1 行で、空白で区切った「時刻(UTC、RFC 3339、ミリ秒まで)」「重さ(INFO、WARN、ERROR)」
//! 「出どころ」「本文」からなる。
//!
//! ```text
//! 2026-12-12T04:20:05.123Z INFO control state=recording
//! ```
//!
//! 発話の内容、生テキスト、整形済みテキスト、API キーは書かない。本文に入れてよいのは、
//! 状態、層の名前、エラーの種類、長さ、かかった時間などである。
//!
//! 起動時にファイルが 1 MB を超えていれば `fluo.log.1` へ移し、新しいファイルに書く
//! (古い `fluo.log.1` は消える)。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// これを超えたら起動時に移す大きさ(バイト)。
pub const ROTATE_BYTES: u64 = 1_000_000;

/// 重さ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
}

static LOG_FILE: Mutex<Option<File>> = Mutex::new(None);

/// ログのファイルを開く。以後の [`write`] はこのファイルに書く。
/// 呼ばなければ、ログはどこにも書かれない。
pub fn init(path: &Path) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    rotate_if_large(path)?;
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let mut guard = LOG_FILE.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(file);
    Ok(())
}

fn rotate_if_large(path: &Path) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.len() > ROTATE_BYTES => fs::rename(path, rotated_path(path)),
        _ => Ok(()),
    }
}

/// 移した先のファイル。
pub fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".1");
    PathBuf::from(name)
}

/// 1 件書く。書けなくても失敗を返さない(ログのために常駐アプリを止めない)。
pub fn write(level: Level, component: &str, message: &str) {
    let mut guard = LOG_FILE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(file) = guard.as_mut() {
        let line = format_line(SystemTime::now(), level, component, message);
        let _ = file.write_all(line.as_bytes());
    }
}

pub fn info(component: &str, message: &str) {
    write(Level::Info, component, message);
}

pub fn warn(component: &str, message: &str) {
    write(Level::Warn, component, message);
}

pub fn error(component: &str, message: &str) {
    write(Level::Error, component, message);
}

/// 1 行を作る。改行は空白に替え、末尾に改行を 1 つ付ける。
pub fn format_line(now: SystemTime, level: Level, component: &str, message: &str) -> String {
    let message: String = message
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    format!(
        "{} {} {} {}\n",
        format_time(now),
        level.as_str(),
        component,
        message
    )
}

/// 時刻を UTC の RFC 3339(ミリ秒まで)にする。
pub fn format_time(time: SystemTime) -> String {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_seconds = since_epoch.as_secs() as i64;
    let millis = since_epoch.subsec_millis();
    let days = total_seconds.div_euclid(86_400);
    let second_of_day = total_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        year,
        month,
        day,
        second_of_day / 3600,
        (second_of_day % 3600) / 60,
        second_of_day % 60,
        millis
    )
}

/// 1970-01-01 からの日数を、年月日にする。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn time_format() {
        assert_eq!(format_time(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_time(UNIX_EPOCH + Duration::from_millis(1_000_000_000_123)),
            "2001-09-09T01:46:40.123Z"
        );
        // うるう年の 2 月 29 日。
        assert_eq!(
            format_time(UNIX_EPOCH + Duration::from_secs(1_709_164_800)),
            "2024-02-29T00:00:00.000Z"
        );
    }

    #[test]
    fn line_format() {
        let line = format_line(
            UNIX_EPOCH,
            Level::Warn,
            "control",
            "state=error\nkind=timeout",
        );
        assert_eq!(
            line,
            "1970-01-01T00:00:00.000Z WARN control state=error kind=timeout\n"
        );
    }

    #[test]
    fn rotated_path_appends_suffix() {
        assert_eq!(
            rotated_path(Path::new("/tmp/fluo.log")),
            PathBuf::from("/tmp/fluo.log.1")
        );
    }
}
