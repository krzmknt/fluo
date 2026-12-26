//! 保存した音声。録音した発話を、処理(音声認識、整形、貼り付け)を終えるまでディスクに残す。
//!
//! - 置き場所はデータのディレクトリの `recordings/`。ディレクトリは利用者だけが開ける 0700、
//!   ファイルは利用者だけが読み書きできる 0600 にする。
//! - 1 回の録音を 1 つのディレクトリ(名前は録音を始めた時刻のミリ秒)に置く。録音中は
//!   一定の長さごとに `part-0001.wav` から順に書き足し、録音を終えたら音声全体を
//!   `audio.wav` に書いて区切りのファイルを消す。どれも 16 kHz・モノラル・16 ビットの WAV。
//! - 処理が失敗したら `failed` の印を置く。メニューバー表示が一覧に出すのは印のあるものだけ。
//!   常駐アプリの起動時には、印のないもの(録音か処理の途中で常駐アプリが落ちた)にも印を置く。
//! - 処理が成功したらディレクトリごと消す。印を置いてから保存期間が過ぎたものも消す。
//! - 中身は発話そのものなので、ログには長さと件数だけを書く。

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::Utterance;

/// 置き場所のディレクトリの名前。データのディレクトリに置く。
pub const SAVED_DIR_NAME: &str = "recordings";
/// 録音を終えた後の音声全体のファイルの名前。
const WHOLE: &str = "audio.wav";
/// 処理が失敗した印のファイルの名前。
const FAILED: &str = "failed";
/// WAV の頭の長さ。
const HEADER: u64 = 44;

/// 保存した音声の置き場所。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRecordings {
    dir: PathBuf,
}

/// 一覧の 1 件(処理が失敗して残っているもの)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedEntry {
    /// 録音を始めた時刻(1970 年からのミリ秒)。1 件ずつ違い、選ぶときの印にも使う。
    pub id: u64,
    /// 音声の長さ。
    pub duration: Duration,
}

impl SavedRecordings {
    /// `dir` を置き場所にする(データのディレクトリの `recordings/`)。
    pub fn new(dir: PathBuf) -> SavedRecordings {
        SavedRecordings { dir }
    }

    /// 置き場所のディレクトリ。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 新しい録音を始める。ディレクトリを利用者だけが開ける権限で作る。
    pub fn begin(&self, id: u64) -> io::Result<SavedRecording> {
        make_private_dir(&self.dir)?;
        let mut id = id;
        // 同じ時刻のものがあれば(続けて始めた)、ずらす。
        while self.dir.join(id.to_string()).exists() {
            id += 1;
        }
        let dir = self.dir.join(id.to_string());
        make_private_dir(&dir)?;
        Ok(SavedRecording { dir, id, parts: 0 })
    }

    /// 印を問わず、`id` の録音を開く。なければ `None`。
    pub fn open(&self, id: u64) -> Option<SavedRecording> {
        let dir = self.dir.join(id.to_string());
        if !dir.is_dir() {
            return None;
        }
        let parts = part_files(&dir).len() as u32;
        Some(SavedRecording { dir, id, parts })
    }

    /// 処理が失敗して残っているものを、新しい順に返す。
    pub fn list(&self) -> Vec<SavedEntry> {
        let mut entries: Vec<SavedEntry> = self
            .ids()
            .into_iter()
            .filter_map(|id| {
                let dir = self.dir.join(id.to_string());
                if !dir.join(FAILED).exists() {
                    return None;
                }
                let duration = audio_files(&dir)
                    .iter()
                    .map(|path| fs::metadata(path).map_or(0, |m| m.len().saturating_sub(HEADER)))
                    .sum::<u64>()
                    / 2;
                Some(SavedEntry {
                    id,
                    duration: Duration::from_millis(
                        duration * 1000 / u64::from(Utterance::SAMPLE_RATE),
                    ),
                })
            })
            .collect();
        entries.sort_by(|a, b| b.id.cmp(&a.id));
        entries
    }

    /// 常駐アプリの起動時に呼ぶ。印のないもの(録音か処理の途中で落ちた)に印を置く。
    /// 置いた数を返す。
    pub fn mark_unfinished(&self) -> usize {
        let mut marked = 0;
        for id in self.ids() {
            let dir = self.dir.join(id.to_string());
            if dir.join(FAILED).exists() {
                continue;
            }
            if audio_files(&dir).is_empty() {
                // 音声を書く前に落ちた。残すものがない。
                let _ = fs::remove_dir_all(&dir);
                continue;
            }
            if write_private(&dir.join(FAILED), b"").is_ok() {
                marked += 1;
            }
        }
        marked
    }

    /// 印を置いてから `keep` が過ぎたものを消す。消した数を返す。
    pub fn purge(&self, keep: Duration, now: SystemTime) -> usize {
        let mut removed = 0;
        for id in self.ids() {
            let dir = self.dir.join(id.to_string());
            let Ok(marked) = fs::metadata(dir.join(FAILED)).and_then(|m| m.modified()) else {
                continue;
            };
            if now.duration_since(marked).unwrap_or_default() >= keep
                && fs::remove_dir_all(&dir).is_ok()
            {
                removed += 1;
            }
        }
        removed
    }

    fn ids(&self) -> Vec<u64> {
        let Ok(read) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        read.filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .collect()
    }
}

/// 1 回の録音の保存。
#[derive(Debug)]
pub struct SavedRecording {
    dir: PathBuf,
    id: u64,
    parts: u32,
}

impl SavedRecording {
    /// 録音を始めた時刻(1970 年からのミリ秒)。
    pub fn id(&self) -> u64 {
        self.id
    }

    /// 録音中の区切りを 1 つ書き足す。
    pub fn append(&mut self, audio: &Utterance) -> io::Result<()> {
        if audio.samples().is_empty() {
            return Ok(());
        }
        let path = self.dir.join(format!("part-{:04}.wav", self.parts + 1));
        write_private(&path, &wav_bytes(audio.samples()))?;
        self.parts += 1;
        Ok(())
    }

    /// 録音を終えた後の音声全体を書き、区切りのファイルを消す。書き終えてから消すので、
    /// 途中で落ちても区切りか全体のどちらかが残る。
    pub fn save_whole(&mut self, audio: &Utterance) -> io::Result<()> {
        let temporary = self.dir.join("audio.wav.part");
        write_private(&temporary, &wav_bytes(audio.samples()))?;
        fs::rename(&temporary, self.dir.join(WHOLE))?;
        for part in part_files(&self.dir) {
            let _ = fs::remove_file(part);
        }
        self.parts = 0;
        Ok(())
    }

    /// 保存した音声を読む。全体があればそれを、なければ区切りをつないだものを返す。
    pub fn load(&self) -> io::Result<Utterance> {
        let mut samples = Vec::new();
        for path in audio_files(&self.dir) {
            let mut bytes = Vec::new();
            File::open(&path)?.read_to_end(&mut bytes)?;
            samples.extend(read_wav(&bytes)?);
        }
        Ok(Utterance::new(samples))
    }

    /// 処理が失敗した印を置く。すでにあれば、保存期間の起点を動かさない。
    pub fn mark_failed(&self) -> io::Result<()> {
        let path = self.dir.join(FAILED);
        if path.exists() {
            return Ok(());
        }
        write_private(&path, b"")
    }

    /// ディレクトリごと消す。
    pub fn remove(self) -> io::Result<()> {
        fs::remove_dir_all(&self.dir)
    }
}

/// 音声のファイル。全体があれば全体だけ、なければ区切りを順に。
fn audio_files(dir: &Path) -> Vec<PathBuf> {
    let whole = dir.join(WHOLE);
    if whole.is_file() {
        return vec![whole];
    }
    part_files(dir)
}

fn part_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut parts: Vec<PathBuf> = read
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let name = path.file_name()?.to_str()?;
            (name.starts_with("part-") && name.ends_with(".wav")).then_some(path)
        })
        .collect();
    parts.sort();
    parts
}

fn make_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    set_mode(dir, 0o700)
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    // 常駐アプリが落ちても、書いた所までは残す。
    file.sync_all()?;
    set_mode(path, 0o600)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

/// 16 kHz・モノラル・16 ビットの WAV にする。
fn wav_bytes(samples: &[f32]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let rate = Utterance::SAMPLE_RATE;
    let mut out = Vec::with_capacity(HEADER as usize + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // モノラル
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// [`wav_bytes`] が書いた WAV を読む。
fn read_wav(bytes: &[u8]) -> io::Result<Vec<f32>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "not a saved recording");
    if bytes.len() < HEADER as usize || &bytes[0..4] != b"RIFF" || &bytes[36..40] != b"data" {
        return Err(invalid());
    }
    // 書きかけで落ちたときは、頭の長さより実際の長さを信じる。
    let body = &bytes[HEADER as usize..];
    Ok(body
        .chunks_exact(2)
        .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / f32::from(i16::MAX))
        .collect())
}

/// いまの時刻(1970 年からのミリ秒)。
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seconds: f32) -> Utterance {
        let count = (seconds * Utterance::SAMPLE_RATE as f32) as usize;
        Utterance::new(
            (0..count)
                .map(|i| ((i as f32) * 0.01).sin() * 0.5)
                .collect(),
        )
    }

    #[test]
    fn parts_then_whole_then_remove() {
        let root = tempfile::tempdir().unwrap();
        let store = SavedRecordings::new(root.path().join(SAVED_DIR_NAME));
        let mut saved = store.begin(1000).unwrap();
        saved.append(&tone(1.0)).unwrap();
        saved.append(&tone(0.5)).unwrap();
        assert_eq!(saved.load().unwrap().samples().len(), 24_000);
        // 印がなければ一覧に出ない。
        assert!(store.list().is_empty());

        saved.save_whole(&tone(2.0)).unwrap();
        let loaded = saved.load().unwrap();
        assert_eq!(loaded.samples().len(), 32_000);
        assert!((loaded.samples()[100] - tone(2.0).samples()[100]).abs() < 0.001);

        saved.mark_failed().unwrap();
        assert_eq!(
            store.list(),
            vec![SavedEntry {
                id: 1000,
                duration: Duration::from_secs(2)
            }]
        );
        store.open(1000).unwrap().remove().unwrap();
        assert!(store.list().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let store = SavedRecordings::new(root.path().join(SAVED_DIR_NAME));
        let mut saved = store.begin(1).unwrap();
        saved.append(&tone(0.1)).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(store.dir()), 0o700);
        assert_eq!(mode(&store.dir().join("1")), 0o700);
        assert_eq!(mode(&store.dir().join("1").join("part-0001.wav")), 0o600);
    }

    #[test]
    fn unfinished_ones_are_marked_at_start_and_purged_later() {
        let root = tempfile::tempdir().unwrap();
        let store = SavedRecordings::new(root.path().join(SAVED_DIR_NAME));
        // 録音の途中で落ちた。
        let mut crashed = store.begin(5).unwrap();
        crashed.append(&tone(1.0)).unwrap();
        // 何も書く前に落ちた。
        store.begin(6).unwrap();
        assert_eq!(store.mark_unfinished(), 1);
        assert_eq!(store.list().len(), 1);
        assert!(store.open(6).is_none());
        assert_eq!(store.list()[0].duration, Duration::from_secs(1));

        let now = SystemTime::now();
        assert_eq!(store.purge(Duration::from_secs(3600), now), 0);
        assert_eq!(
            store.purge(Duration::from_secs(3600), now + Duration::from_secs(3601)),
            1
        );
        assert!(store.list().is_empty());
    }

    #[test]
    fn same_start_time_gets_another_directory() {
        let root = tempfile::tempdir().unwrap();
        let store = SavedRecordings::new(root.path().join(SAVED_DIR_NAME));
        let first = store.begin(9).unwrap();
        let second = store.begin(9).unwrap();
        assert_ne!(first.id(), second.id());
    }
}
