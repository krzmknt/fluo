//! 置き場所。
//!
//! - 設定ファイルとユーザー辞書: `~/.config/fluo/`
//! - モデルのファイル: `~/Library/Application Support/fluo/models/`
//! - ログ: `~/Library/Logs/fluo/fluo.log`
//!
//! 環境変数 `FLUO_CONFIG_DIR`、`FLUO_DATA_DIR`、`FLUO_LOG_DIR` で、それぞれのディレクトリを
//! 替えられる(テストと確認のため)。

use std::path::{Path, PathBuf};

/// 設定ファイルの名前。
pub const CONFIG_FILE_NAME: &str = "config.toml";
/// ユーザー辞書のファイルの名前。
pub const DICTIONARY_FILE_NAME: &str = "dictionary.toml";
/// ログのファイルの名前。
pub const LOG_FILE_NAME: &str = "fluo.log";

/// 常駐アプリが使うディレクトリ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    /// 設定ファイルとユーザー辞書を置くディレクトリ。
    pub config_dir: PathBuf,
    /// モデルのファイルなど、取得したデータを置くディレクトリ。
    pub data_dir: PathBuf,
    /// ログを置くディレクトリ。
    pub log_dir: PathBuf,
}

impl Paths {
    /// 環境変数とホームディレクトリから決める。
    pub fn from_env() -> Result<Paths, String> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Paths::resolve(
            home.as_deref(),
            std::env::var_os("FLUO_CONFIG_DIR").map(PathBuf::from),
            std::env::var_os("FLUO_DATA_DIR").map(PathBuf::from),
            std::env::var_os("FLUO_LOG_DIR").map(PathBuf::from),
        )
    }

    /// ホームディレクトリと、替えたいディレクトリ(あれば)から決める。
    pub fn resolve(
        home: Option<&Path>,
        config_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        log_dir: Option<PathBuf>,
    ) -> Result<Paths, String> {
        let under_home = |relative: &str| -> Result<PathBuf, String> {
            match home {
                Some(home) => Ok(home.join(relative)),
                None => Err("Could not find the home directory (HOME is not set)".to_string()),
            }
        };
        let config_dir = match config_dir {
            Some(dir) => dir,
            None => under_home(".config/fluo")?,
        };
        let data_dir = match data_dir {
            Some(dir) => dir,
            None => under_home("Library/Application Support/fluo")?,
        };
        let log_dir = match log_dir {
            Some(dir) => dir,
            None => under_home("Library/Logs/fluo")?,
        };
        Ok(Paths {
            config_dir,
            data_dir,
            log_dir,
        })
    }

    /// すべてを 1 つのディレクトリの下に置く。テスト用。
    pub fn under(root: &Path) -> Paths {
        Paths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            log_dir: root.join("logs"),
        }
    }

    /// 設定ファイル。
    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE_NAME)
    }

    /// ユーザー辞書。
    pub fn dictionary_file(&self) -> PathBuf {
        self.config_dir.join(DICTIONARY_FILE_NAME)
    }

    /// モデルのファイルを置くディレクトリ。
    pub fn models_dir(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    /// 履歴のファイル。
    pub fn history_file(&self) -> PathBuf {
        self.data_dir.join(crate::history::HISTORY_FILE_NAME)
    }

    /// ログのファイル。
    pub fn log_file(&self) -> PathBuf {
        self.log_dir.join(LOG_FILE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_under_home() {
        let paths = Paths::resolve(Some(Path::new("/Users/someone")), None, None, None).unwrap();
        assert_eq!(
            paths.config_file(),
            PathBuf::from("/Users/someone/.config/fluo/config.toml")
        );
        assert_eq!(
            paths.dictionary_file(),
            PathBuf::from("/Users/someone/.config/fluo/dictionary.toml")
        );
        assert_eq!(
            paths.models_dir(),
            PathBuf::from("/Users/someone/Library/Application Support/fluo/models")
        );
        assert_eq!(
            paths.log_file(),
            PathBuf::from("/Users/someone/Library/Logs/fluo/fluo.log")
        );
    }

    #[test]
    fn overrides_win() {
        let paths = Paths::resolve(
            Some(Path::new("/Users/someone")),
            Some(PathBuf::from("/tmp/c")),
            Some(PathBuf::from("/tmp/d")),
            Some(PathBuf::from("/tmp/l")),
        )
        .unwrap();
        assert_eq!(paths.config_dir, PathBuf::from("/tmp/c"));
        assert_eq!(paths.models_dir(), PathBuf::from("/tmp/d/models"));
        assert_eq!(paths.log_file(), PathBuf::from("/tmp/l/fluo.log"));
    }

    #[test]
    fn missing_home_is_an_error_only_when_needed() {
        assert!(Paths::resolve(None, None, None, None).is_err());
        let paths = Paths::resolve(
            None,
            Some(PathBuf::from("/tmp/c")),
            Some(PathBuf::from("/tmp/d")),
            Some(PathBuf::from("/tmp/l")),
        );
        assert!(paths.is_ok());
    }
}
