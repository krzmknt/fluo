//! モデルのファイルを取得する共通の仕組み。音声認識と LLM 整形が使う。
//!
//! - 置き場所: 呼び出し側が渡すディレクトリ(常駐アプリでは `fluo_core::Paths::models_dir`)の
//!   直下に、[`ModelFile::name`] の名前で置く。取得の途中のファイルは同じ場所に
//!   `<名前>.part` で置く。
//! - 途中からの再開: `<名前>.part` があれば、その続きの位置から取得する。取得元が続きからの
//!   送り出しに応じなければ、最初から取り直す。
//! - 検査値の照合: 取得を終えたファイルの SHA-256 を [`ModelFile::sha256`] と比べる。
//!   合わなければファイルを消してエラーを返す。合ったものだけが `<名前>` に置かれる。
//! - 進み具合の通知: 取得したバイト数と全体のバイト数を、呼び出し側の関数へ渡す。
//!
//! [`Fetcher::fetch`] は終わるまで戻らない。メインスレッドや制御部のスレッドでは呼ばず、
//! 取得のためのスレッドで呼ぶ。

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// 取得するモデルのファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelFile {
    /// 置くときのファイルの名前。ディレクトリの区切りを含めない。
    pub name: String,
    /// 取得元の場所。
    pub url: String,
    /// 検査値。ファイル全体の SHA-256 を 16 進で書いたもの(64 文字)。
    pub sha256: String,
    /// ファイルの大きさ(バイト)。分かっていれば書く。途中で切れた取得を見分けるのに使う。
    pub size: Option<u64>,
}

/// 進み具合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// 取得を終えたバイト数。
    pub done: u64,
    /// 全体のバイト数。取得元が知らせず、[`ModelFile::size`] もないときは `None`。
    pub total: Option<u64>,
}

/// 取得の失敗。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// 通信できない、または途中で切れた。もう一度呼べば続きから再開する。
    Network(String),
    /// 取得元がエラーの番号を返した。
    Http(u16),
    /// 取得元が、頼んだ位置と違う位置から送ってきた。
    UnexpectedOffset { requested: u64, got: u64 },
    /// 取得が全体の大きさに届かずに終わった。もう一度呼べば続きから再開する。
    Incomplete { done: u64, expected: u64 },
    /// 検査値が合わない。取得したファイルは消した。
    ChecksumMismatch { expected: String, actual: String },
    /// 呼び出し側が止めた。もう一度呼べば続きから再開する。
    Cancelled,
    /// ファイルの読み書きに失敗した。
    Io(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::Network(message) => write!(f, "Network error: {}", message),
            FetchError::Http(code) => {
                write!(f, "The download server returned an error (HTTP {})", code)
            }
            FetchError::UnexpectedOffset { requested, got } => write!(
                f,
                "The download server resumed at the wrong offset (asked for {}, got {})",
                requested, got
            ),
            FetchError::Incomplete { done, expected } => write!(
                f,
                "The download ended early ({} / {} bytes)",
                done, expected
            ),
            FetchError::ChecksumMismatch { expected, actual } => write!(
                f,
                "Checksum mismatch (expected {}, got {})",
                expected, actual
            ),
            FetchError::Cancelled => write!(f, "Download cancelled"),
            FetchError::Io(message) => write!(f, "File read/write failed: {}", message),
        }
    }
}

impl std::error::Error for FetchError {}

fn io_error(error: io::Error) -> FetchError {
    FetchError::Io(error.to_string())
}

/// 取得元から届くデータ。
pub struct Download {
    /// `body` が始まる、ファイルの中の位置。続きからの送り出しに応じない取得元は 0 を返す。
    pub offset: u64,
    /// ファイル全体のバイト数。分からなければ `None`。
    pub total: Option<u64>,
    /// `offset` から後ろの中身。
    pub body: Box<dyn Read + Send>,
}

/// 取得元との通信。テストでは代役に差し替える。
pub trait Transport {
    /// `url` のファイルを、`offset` バイト目から後ろについて開く。
    fn open(&self, url: &str, offset: u64) -> Result<Download, FetchError>;
}

/// HTTP(S) で取得する [`Transport`]。
pub struct HttpTransport {
    agent: ureq::Agent,
}

impl HttpTransport {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(30))
            .timeout_read(Duration::from_secs(60))
            .build();
        HttpTransport { agent }
    }
}

impl Default for HttpTransport {
    fn default() -> Self {
        HttpTransport::new()
    }
}

impl Transport for HttpTransport {
    fn open(&self, url: &str, offset: u64) -> Result<Download, FetchError> {
        let mut request = self.agent.get(url);
        if offset > 0 {
            request = request.set("Range", &format!("bytes={}-", offset));
        }
        match request.call() {
            Ok(response) => {
                let status = response.status();
                let length = response
                    .header("Content-Length")
                    .and_then(|value| value.parse::<u64>().ok());
                let body: Box<dyn Read + Send> = Box::new(response.into_reader());
                if status == 206 {
                    Ok(Download {
                        offset,
                        total: length.map(|length| length + offset),
                        body,
                    })
                } else {
                    Ok(Download {
                        offset: 0,
                        total: length,
                        body,
                    })
                }
            }
            // 続きの位置がファイルの終わり以降だった。届く中身はない。
            Err(ureq::Error::Status(416, _)) => Ok(Download {
                offset,
                total: Some(offset),
                body: Box::new(io::empty()),
            }),
            Err(ureq::Error::Status(code, _)) => Err(FetchError::Http(code)),
            Err(error) => Err(FetchError::Network(error.to_string())),
        }
    }
}

/// モデルのファイルを取得して置く。
pub struct Fetcher<T: Transport> {
    dir: PathBuf,
    transport: T,
}

impl Fetcher<HttpTransport> {
    /// HTTP(S) で取得する。
    pub fn http(dir: impl Into<PathBuf>) -> Self {
        Fetcher::new(dir, HttpTransport::new())
    }
}

impl<T: Transport> Fetcher<T> {
    pub fn new(dir: impl Into<PathBuf>, transport: T) -> Self {
        Fetcher {
            dir: dir.into(),
            transport,
        }
    }

    /// 取得を終えたファイルの置き場所。
    pub fn path(&self, file: &ModelFile) -> PathBuf {
        self.dir.join(&file.name)
    }

    /// 取得の途中のファイルの置き場所。
    pub fn part_path(&self, file: &ModelFile) -> PathBuf {
        self.dir.join(format!("{}.part", file.name))
    }

    /// 取得を終えたファイルがあるか。検査値は取得のときに照合済みなので、ここでは見ない。
    pub fn is_ready(&self, file: &ModelFile) -> bool {
        self.path(file).is_file()
    }

    /// 置いてあるファイルの検査値を照合し直す。合えば `true`。ファイルがなければ `false`。
    pub fn verify(&self, file: &ModelFile) -> Result<bool, FetchError> {
        let path = self.path(file);
        if !path.is_file() {
            return Ok(false);
        }
        let mut hasher = Sha256::new();
        hash_file(&path, &mut hasher)?;
        Ok(hex(&hasher.finalize()).eq_ignore_ascii_case(&file.sha256))
    }

    /// 置いてあるファイルと、取得の途中のファイルを消す。
    pub fn remove(&self, file: &ModelFile) -> Result<(), FetchError> {
        for path in [self.path(file), self.part_path(file)] {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error(error)),
            }
        }
        Ok(())
    }

    /// ファイルを取得し、検査値を照合して、置き場所を返す。
    ///
    /// すでに取得を終えたファイルがあれば、通信せずにその場所を返す。
    /// `cancel` が `true` になると、次の区切りで [`FetchError::Cancelled`] を返す。
    /// 取得した分は残り、次の呼び出しが続きから再開する。
    pub fn fetch(
        &self,
        file: &ModelFile,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<PathBuf, FetchError> {
        let final_path = self.path(file);
        if final_path.is_file() {
            return Ok(final_path);
        }
        fs::create_dir_all(&self.dir).map_err(io_error)?;
        let part_path = self.part_path(file);
        let existing = fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);

        let mut hasher = Sha256::new();
        let mut done: u64;
        let already_complete = existing > 0 && file.size == Some(existing);
        if already_complete {
            // 前回、中身は取り終えたが照合の前に止まった。通信せずに照合へ進む。
            hash_file(&part_path, &mut hasher)?;
            done = existing;
            progress(Progress {
                done,
                total: Some(existing),
            });
        } else {
            let download = self.transport.open(&file.url, existing)?;
            let mut out = if download.offset == 0 {
                done = 0;
                File::create(&part_path).map_err(io_error)?
            } else if download.offset == existing {
                hash_file(&part_path, &mut hasher)?;
                done = existing;
                OpenOptions::new()
                    .append(true)
                    .open(&part_path)
                    .map_err(io_error)?
            } else {
                return Err(FetchError::UnexpectedOffset {
                    requested: existing,
                    got: download.offset,
                });
            };
            let total = download.total.or(file.size);
            progress(Progress { done, total });

            let mut body = download.body;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    let _ = out.flush();
                    return Err(FetchError::Cancelled);
                }
                let read = match body.read(&mut buffer) {
                    Ok(read) => read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) => {
                        let _ = out.flush();
                        return Err(FetchError::Network(error.to_string()));
                    }
                };
                if read == 0 {
                    break;
                }
                out.write_all(&buffer[..read]).map_err(io_error)?;
                hasher.update(&buffer[..read]);
                done += read as u64;
                progress(Progress { done, total });
            }
            out.sync_all().map_err(io_error)?;
        }

        if let Some(expected) = file.size {
            if done < expected {
                return Err(FetchError::Incomplete { done, expected });
            }
        }
        let actual = hex(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(&file.sha256) {
            let _ = fs::remove_file(&part_path);
            return Err(FetchError::ChecksumMismatch {
                expected: file.sha256.to_ascii_lowercase(),
                actual,
            });
        }
        fs::rename(&part_path, &final_path).map_err(io_error)?;
        Ok(final_path)
    }
}

fn hash_file(path: &Path, hasher: &mut Sha256) -> Result<(), FetchError> {
    let mut file = File::open(path).map_err(io_error)?;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(io_error(error)),
        };
        if read == 0 {
            return Ok(());
        }
        hasher.update(&buffer[..read]);
    }
}

/// バイトの並びを 16 進(小文字)にする。
pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{:02x}", byte));
    }
    text
}

/// バイトの並びの SHA-256 を 16 進(小文字)で返す。
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 取得元の代役。
    struct FakeTransport {
        data: Vec<u8>,
        /// 続きからの送り出しに応じるか。
        supports_range: bool,
        /// 次の 1 回の取得で、このバイト数を送った後に切る。
        fail_after: Mutex<Option<usize>>,
        /// 頼まれた位置の記録。
        offsets: Mutex<Vec<u64>>,
    }

    impl FakeTransport {
        fn new(data: &[u8]) -> Self {
            FakeTransport {
                data: data.to_vec(),
                supports_range: true,
                fail_after: Mutex::new(None),
                offsets: Mutex::new(Vec::new()),
            }
        }

        fn offsets(&self) -> Vec<u64> {
            self.offsets.lock().unwrap().clone()
        }
    }

    impl Transport for &FakeTransport {
        fn open(&self, _url: &str, offset: u64) -> Result<Download, FetchError> {
            self.offsets.lock().unwrap().push(offset);
            let start = if self.supports_range {
                (offset as usize).min(self.data.len())
            } else {
                0
            };
            let fail_after = self.fail_after.lock().unwrap().take();
            Ok(Download {
                offset: start as u64,
                total: Some(self.data.len() as u64),
                body: Box::new(FlakyReader {
                    data: self.data[start..].to_vec(),
                    position: 0,
                    fail_after,
                }),
            })
        }
    }

    /// 少しずつ送り、決めたバイト数で切れる読み口。
    struct FlakyReader {
        data: Vec<u8>,
        position: usize,
        fail_after: Option<usize>,
    }

    impl Read for FlakyReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let mut limit = self.data.len();
            if let Some(fail_after) = self.fail_after {
                if self.position >= fail_after {
                    return Err(io::Error::new(io::ErrorKind::Other, "切断"));
                }
                limit = limit.min(fail_after);
            }
            let count = buffer.len().min(7).min(limit - self.position);
            buffer[..count].copy_from_slice(&self.data[self.position..self.position + count]);
            self.position += count;
            Ok(count)
        }
    }

    fn sample_data() -> Vec<u8> {
        (0..100u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn model_file(data: &[u8]) -> ModelFile {
        ModelFile {
            name: "model.bin".to_string(),
            url: "https://example.invalid/model.bin".to_string(),
            sha256: sha256_hex(data),
            size: Some(data.len() as u64),
        }
    }

    fn no_progress() -> impl FnMut(Progress) {
        |_| {}
    }

    #[test]
    fn sha256_matches_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn fetches_and_reports_progress() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();

        let path = fetcher
            .fetch(&file, &cancel, &mut |p: Progress| seen.push(p))
            .unwrap();

        assert_eq!(path, dir.path().join("model.bin"));
        assert_eq!(fs::read(&path).unwrap(), data);
        assert!(!fetcher.part_path(&file).exists());
        assert!(fetcher.is_ready(&file));
        assert!(fetcher.verify(&file).unwrap());
        assert_eq!(seen.first().unwrap().done, 0);
        assert_eq!(
            *seen.last().unwrap(),
            Progress {
                done: 100,
                total: Some(100)
            }
        );
        assert!(seen.windows(2).all(|pair| pair[0].done <= pair[1].done));
    }

    #[test]
    fn resumes_after_the_connection_drops() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        *transport.fail_after.lock().unwrap() = Some(40);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);

        let first = fetcher.fetch(&file, &cancel, &mut no_progress());
        assert!(matches!(first, Err(FetchError::Network(_))));
        assert!(!fetcher.is_ready(&file));
        assert_eq!(fs::read(fetcher.part_path(&file)).unwrap(), &data[..40]);

        let mut seen = Vec::new();
        let path = fetcher
            .fetch(&file, &cancel, &mut |p: Progress| seen.push(p))
            .unwrap();

        // 2 回目は、取得済みの 40 バイトの続きから頼んでいる。
        assert_eq!(transport.offsets(), vec![0, 40]);
        assert_eq!(seen.first().unwrap().done, 40);
        assert_eq!(fs::read(&path).unwrap(), data);
        assert!(!fetcher.part_path(&file).exists());
    }

    #[test]
    fn resumes_after_being_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);

        let first = fetcher.fetch(&file, &cancel, &mut |p: Progress| {
            if p.done >= 30 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert_eq!(first, Err(FetchError::Cancelled));
        let kept = fs::metadata(fetcher.part_path(&file)).unwrap().len();
        assert!(kept >= 30 && kept < 100, "残ったバイト数: {}", kept);
        assert!(!fetcher.is_ready(&file));

        cancel.store(false, Ordering::Relaxed);
        let path = fetcher.fetch(&file, &cancel, &mut no_progress()).unwrap();

        assert_eq!(transport.offsets(), vec![0, kept]);
        assert_eq!(fs::read(&path).unwrap(), data);
    }

    #[test]
    fn restarts_when_the_source_ignores_the_offset() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let mut transport = FakeTransport::new(&data);
        transport.supports_range = false;
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);
        fs::write(fetcher.part_path(&file), &data[..25]).unwrap();

        let path = fetcher.fetch(&file, &cancel, &mut no_progress()).unwrap();

        assert_eq!(transport.offsets(), vec![25]);
        assert_eq!(fs::read(&path).unwrap(), data);
    }

    #[test]
    fn rejects_a_file_whose_checksum_differs() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let mut file = model_file(&data);
        file.sha256 = sha256_hex(b"other contents");
        let cancel = AtomicBool::new(false);

        let result = fetcher.fetch(&file, &cancel, &mut no_progress());

        assert!(matches!(result, Err(FetchError::ChecksumMismatch { .. })));
        assert!(!fetcher.path(&file).exists());
        assert!(!fetcher.part_path(&file).exists());
        assert!(!fetcher.is_ready(&file));
    }

    #[test]
    fn rejects_a_resumed_file_whose_first_part_was_altered() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);
        fs::write(fetcher.part_path(&file), vec![0xFFu8; 25]).unwrap();

        let result = fetcher.fetch(&file, &cancel, &mut no_progress());

        assert!(matches!(result, Err(FetchError::ChecksumMismatch { .. })));
        assert!(!fetcher.path(&file).exists());
        assert!(!fetcher.part_path(&file).exists());

        // 消した後は、最初から取り直して成功する。
        let path = fetcher.fetch(&file, &cancel, &mut no_progress()).unwrap();
        assert_eq!(transport.offsets(), vec![25, 0]);
        assert_eq!(fs::read(&path).unwrap(), data);
    }

    #[test]
    fn verifies_without_network_when_the_part_is_already_complete() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);
        fs::write(fetcher.part_path(&file), &data).unwrap();

        let path = fetcher.fetch(&file, &cancel, &mut no_progress()).unwrap();

        assert!(transport.offsets().is_empty());
        assert_eq!(fs::read(&path).unwrap(), data);
    }

    #[test]
    fn does_not_fetch_again_when_the_file_is_ready() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);

        fetcher.fetch(&file, &cancel, &mut no_progress()).unwrap();
        fetcher.fetch(&file, &cancel, &mut no_progress()).unwrap();

        assert_eq!(transport.offsets(), vec![0]);
    }

    #[test]
    fn reports_a_short_download_as_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data[..60]);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        let cancel = AtomicBool::new(false);

        let result = fetcher.fetch(&file, &cancel, &mut no_progress());

        assert_eq!(
            result,
            Err(FetchError::Incomplete {
                done: 60,
                expected: 100
            })
        );
        // 取得した分は残り、次の呼び出しが続きから再開できる。
        assert_eq!(fs::metadata(fetcher.part_path(&file)).unwrap().len(), 60);
    }

    #[test]
    fn verify_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let data = sample_data();
        let transport = FakeTransport::new(&data);
        let fetcher = Fetcher::new(dir.path(), &transport);
        let file = model_file(&data);
        assert!(!fetcher.verify(&file).unwrap());

        fs::write(fetcher.path(&file), b"broken").unwrap();
        assert!(!fetcher.verify(&file).unwrap());

        fetcher.remove(&file).unwrap();
        assert!(!fetcher.is_ready(&file));
        fetcher.remove(&file).unwrap();
    }
}
