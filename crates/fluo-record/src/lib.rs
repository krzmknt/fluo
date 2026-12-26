//! 録音の層。
//!
//! 開始の指示で既定のマイクからの取り込みを始め、終了の指示で止めて、16 kHz・モノラルに
//! 変換し、前後の無音を切り落とした発話を返す。取り込んだ音声はメモリの中だけに置き、
//! ファイルに書かない。
//!
//! - マイクからの取り込みは cpal、標本化周波数の変換は rubato に任せる([`mic`]、[`signal`])。
//! - マイク権限が拒否のときは取り込みを始めず、エラーを返す。未確認のときは OS の確認の窓を
//!   出してエラーを返す(利用者が許可してから、もう一度ホットキーを押す)。
//! - 録音の上限の長さ([`RecorderOptions::max_duration`])に達したら、そこで取り込みをやめる。
//!   それより後の音声は捨て、終了の指示で上限までの発話を返す。
//! - マイクがない、録音中にマイクが抜かれた、録音中に既定のマイクが替わった、のどれも
//!   [`ErrorKind::DeviceUnavailable`] を返す。

mod mic;
mod signal;

use std::time::Duration;

use fluo_core::{
    Component, Config, ErrorKind, LayerError, Permission, Recorder, Recording, Utterance,
};

pub use signal::TrimOptions;

/// 録音の上限の長さの既定。
pub const DEFAULT_MAX_DURATION: Duration = Duration::from_secs(300);

/// 録音の層の決まり。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecorderOptions {
    /// 録音の上限の長さ。達したら、終了の指示が来たものとして取り込みをやめる。
    pub max_duration: Duration,
    /// 無音の切り落としの決まり。
    pub trim: TrimOptions,
}

impl Default for RecorderOptions {
    fn default() -> Self {
        RecorderOptions {
            max_duration: DEFAULT_MAX_DURATION,
            trim: TrimOptions::default(),
        }
    }
}

/// 録音の層を作る。常駐アプリが起動時に 1 回呼ぶ。決まりは既定のものになる。
pub fn create() -> Box<dyn Recorder> {
    create_with(RecorderOptions::default())
}

/// 決まりを指して録音の層を作る。
pub fn create_with(options: RecorderOptions) -> Box<dyn Recorder> {
    Box::new(MicRecorder::new(mic::SystemMicrophone, options))
}

/// マイク。実機([`mic::SystemMicrophone`])とテストの代役が満たす。
pub(crate) trait Microphone: Send {
    /// マイク権限の状態。
    fn permission(&self) -> Permission;

    /// OS にマイク権限の確認の窓を出させる。待たずに戻る。
    fn request_permission(&mut self);

    /// 既定のマイクからの取り込みを始める。`max_duration` より後の音声は捨てる。
    fn open(&mut self, max_duration: Duration) -> Result<Box<dyn Capture>, LayerError>;
}

/// 進行中の取り込み。捨てる(drop する)と取り込みが止まり、音声も捨てられる。
pub(crate) trait Capture: Send {
    /// 取り込みを止め、取り込んだ音声を返す。
    fn finish(self: Box<Self>) -> Result<Captured, LayerError>;

    /// 取り込みを続けたまま、そこまでに取り込んだ音声のうち末尾の `last` の長さを写して返す。
    fn peek(&self, last: Duration) -> Result<Captured, LayerError>;

    /// 取り込みを続けたまま、`from` 個目より後に取り込んだ音声を写して返す。取り込みの
    /// 失敗を覚えていても、そこまでの音声を返す(保存して失わないため)。
    fn since(&self, from: usize) -> Captured;
}

/// 取り込んだ音声。モノラルで、標本化周波数はマイクのもの。
pub(crate) struct Captured {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

/// マイクの知らせから標本を受け取る入れ物。チャンネルをモノラルにまとめ、
/// 録音の上限の長さを超えた分を捨てる。
pub(crate) struct CaptureBuffer {
    samples: Vec<f32>,
    channels: usize,
    limit: usize,
    failure: Option<LayerError>,
}

impl CaptureBuffer {
    pub fn new(sample_rate: u32, channels: usize, max_duration: Duration) -> Self {
        let limit = (max_duration.as_secs_f64() * f64::from(sample_rate)) as usize;
        // 取り込みの途中でメモリを取り直す回数を減らすため、30 秒分までを先に取る。
        let reserve = limit.min(sample_rate as usize * 30);
        CaptureBuffer {
            samples: Vec::with_capacity(reserve),
            channels,
            limit,
            failure: None,
        }
    }

    /// チャンネルが交互に並んだ標本を受け取る。上限を超えた分は捨てる。
    pub fn push(&mut self, interleaved: &[f32]) {
        if self.is_full() {
            return;
        }
        signal::downmix_into(interleaved, self.channels, &mut self.samples);
        self.samples.truncate(self.limit);
    }

    /// 録音の上限の長さに達したか。
    pub fn is_full(&self) -> bool {
        self.samples.len() >= self.limit
    }

    /// 取り込んだ標本の末尾 `count` 個(足りなければ全部)の写し。失敗を覚えていれば、
    /// それを返す(覚えた失敗は残す)。
    pub fn tail(&self, count: usize) -> Result<Vec<f32>, LayerError> {
        if let Some(error) = &self.failure {
            return Err(error.clone());
        }
        let start = self.samples.len().saturating_sub(count);
        Ok(self.samples[start..].to_vec())
    }

    /// `from` 個目より後の標本の写し。失敗を覚えていても返す。
    pub fn since(&self, from: usize) -> Vec<f32> {
        self.samples.get(from..).map_or_else(Vec::new, <[f32]>::to_vec)
    }

    /// 取り込みの失敗を覚える。最初の 1 件だけを残す。
    pub fn fail(&mut self, error: LayerError) {
        self.failure.get_or_insert(error);
    }

    /// 取り込んだ標本を取り出す。失敗を覚えていれば、標本を捨ててそれを返す。
    pub fn take(&mut self) -> Result<Vec<f32>, LayerError> {
        let samples = std::mem::take(&mut self.samples);
        match self.failure.take() {
            Some(error) => Err(error),
            None => Ok(samples),
        }
    }
}

/// 録音の層の実装。
struct MicRecorder<M: Microphone> {
    microphone: M,
    options: RecorderOptions,
    capture: Option<Box<dyn Capture>>,
    /// [`Recorder::take_new`] で返し終えた標本の数(マイクの標本化周波数で)。
    taken: usize,
}

impl<M: Microphone> MicRecorder<M> {
    fn new(microphone: M, options: RecorderOptions) -> Self {
        MicRecorder {
            microphone,
            options,
            capture: None,
            taken: 0,
        }
    }
}

impl<M: Microphone> Recorder for MicRecorder<M> {
    /// 録音の上限の長さを、設定の値に替える。次の録音から効く。
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        self.options.max_duration = Duration::from_secs(u64::from(config.record.max_seconds));
        Ok(())
    }

    fn permission(&self) -> Permission {
        self.microphone.permission()
    }

    fn start(&mut self) -> Result<(), LayerError> {
        // 前の取り込みが残っていれば捨てる。
        self.capture = None;
        self.taken = 0;
        match self.microphone.permission() {
            Permission::Granted => {}
            Permission::Denied => {
                return Err(error(
                    ErrorKind::PermissionDenied,
                    "Microphone access is not allowed. Allow it in System Settings > Privacy & Security > Microphone",
                ));
            }
            Permission::Undetermined => {
                self.microphone.request_permission();
                return Err(error(
                    ErrorKind::PermissionDenied,
                    "Asked for microphone access. Allow it, then press the hotkey again",
                ));
            }
        }
        self.capture = Some(self.microphone.open(self.options.max_duration)?);
        Ok(())
    }

    fn stop(&mut self) -> Result<Recording, LayerError> {
        let capture = self
            .capture
            .take()
            .ok_or_else(|| error(ErrorKind::Internal, "Recording has not started"))?;
        let captured = capture.finish()?;
        let samples = signal::resample_to_16k(&captured.samples, captured.sample_rate)?;
        let recording = signal::trim_silence(&samples, &self.options.trim);
        // 「発話なし」の理由(マイクが無音、声が小さい)を後から読めるように、大きさを書く。
        // 音声そのものは書かない。
        let peak = samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
        let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32;
        fluo_core::log::info(
            Component::Record.as_str(),
            &format!(
                "captured ms={} rate={} peak={:.4} rms={:.4} threshold={:.4} speech={}",
                samples.len() as u64 * 1000 / u64::from(fluo_core::Utterance::SAMPLE_RATE),
                captured.sample_rate,
                peak,
                power.sqrt(),
                self.options.trim.threshold,
                matches!(recording, Recording::Speech(_))
            ),
        );
        Ok(recording)
    }

    fn peek(&mut self, last: Duration) -> Result<Option<Utterance>, LayerError> {
        let Some(capture) = &self.capture else {
            return Ok(None);
        };
        let captured = capture.peek(last)?;
        let samples = signal::resample_to_16k(&captured.samples, captured.sample_rate)?;
        // 変換の前後で長さが少しずれるので、16 kHz での長さに切りそろえる。
        let limit = (last.as_secs_f64() * f64::from(Utterance::SAMPLE_RATE)) as usize;
        let start = samples.len().saturating_sub(limit);
        Ok(Some(Utterance::new(samples[start..].to_vec())))
    }

    fn take_new(&mut self) -> Result<Option<Utterance>, LayerError> {
        let Some(capture) = &self.capture else {
            return Ok(None);
        };
        let captured = capture.since(self.taken);
        if captured.samples.is_empty() {
            return Ok(None);
        }
        self.taken += captured.samples.len();
        let samples = signal::resample_to_16k(&captured.samples, captured.sample_rate)?;
        Ok(Some(Utterance::new(samples)))
    }

    fn cancel(&mut self) {
        self.capture = None;
    }
}

pub(crate) fn error(kind: ErrorKind, message: impl Into<String>) -> LayerError {
    LayerError::new(Component::Record, kind, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::tests::sine;
    use std::sync::{Arc, Mutex};

    /// 代役のマイクに起きたこと。
    #[derive(Default)]
    struct Seen {
        requests: usize,
        opens: Vec<Duration>,
        dropped: usize,
    }

    /// 代役のマイク。決めた権限の状態と、決めた取り込みの結果を返す。
    struct FakeMicrophone {
        permission: Permission,
        open_error: Option<LayerError>,
        result: Script,
        seen: Arc<Mutex<Seen>>,
    }

    /// 代役のマイクが次の取り込みで返すもの(標本と標本化周波数、または失敗)。
    type Script = Arc<Mutex<Option<Result<(Vec<f32>, u32), LayerError>>>>;

    struct FakeCapture {
        result: Result<(Vec<f32>, u32), LayerError>,
        seen: Arc<Mutex<Seen>>,
    }

    impl Microphone for FakeMicrophone {
        fn permission(&self) -> Permission {
            self.permission
        }

        fn request_permission(&mut self) {
            self.seen.lock().unwrap().requests += 1;
        }

        fn open(&mut self, max_duration: Duration) -> Result<Box<dyn Capture>, LayerError> {
            self.seen.lock().unwrap().opens.push(max_duration);
            if let Some(error) = self.open_error.clone() {
                return Err(error);
            }
            let result = self
                .result
                .lock()
                .unwrap()
                .take()
                .unwrap_or_else(|| Ok((Vec::new(), 48_000)));
            Ok(Box::new(FakeCapture {
                result,
                seen: self.seen.clone(),
            }))
        }
    }

    impl Capture for FakeCapture {
        fn finish(self: Box<Self>) -> Result<Captured, LayerError> {
            self.result.clone().map(|(samples, sample_rate)| Captured {
                samples,
                sample_rate,
            })
        }

        fn peek(&self, last: Duration) -> Result<Captured, LayerError> {
            self.result.clone().map(|(samples, sample_rate)| {
                let count = (last.as_secs_f64() * f64::from(sample_rate)) as usize;
                let start = samples.len().saturating_sub(count);
                Captured {
                    samples: samples[start..].to_vec(),
                    sample_rate,
                }
            })
        }

        fn since(&self, from: usize) -> Captured {
            let (samples, sample_rate) = match &self.result {
                Ok((samples, rate)) => (samples.get(from..).unwrap_or_default().to_vec(), *rate),
                Err(_) => (Vec::new(), 48_000),
            };
            Captured {
                samples,
                sample_rate,
            }
        }
    }

    impl Drop for FakeCapture {
        fn drop(&mut self) {
            self.seen.lock().unwrap().dropped += 1;
        }
    }

    fn recorder(permission: Permission) -> (MicRecorder<FakeMicrophone>, Script, Arc<Mutex<Seen>>) {
        let result: Script = Arc::default();
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let microphone = FakeMicrophone {
            permission,
            open_error: None,
            result: result.clone(),
            seen: seen.clone(),
        };
        (
            MicRecorder::new(microphone, RecorderOptions::default()),
            result,
            seen,
        )
    }

    #[test]
    fn default_limit_is_five_minutes() {
        assert_eq!(
            RecorderOptions::default().max_duration,
            Duration::from_secs(300)
        );
    }

    #[test]
    fn records_and_returns_utterance_at_16k() {
        let (mut recorder, script, seen) = recorder(Permission::Granted);
        // 48 kHz で、無音 1 秒、音 2 秒、無音 1 秒。
        let mut samples = vec![0.0; 48_000];
        samples.extend(sine(300.0, 48_000, 2.0, 0.3));
        samples.extend(vec![0.0; 48_000]);
        *script.lock().unwrap() = Some(Ok((samples, 48_000)));

        assert_eq!(recorder.permission(), Permission::Granted);
        recorder.start().unwrap();
        let Recording::Speech(utterance) = recorder.stop().unwrap() else {
            panic!("発話なしが返った");
        };
        // 音の 2 秒と、前後に残す 0.2 秒ずつ。16 kHz での長さ。
        let length = utterance.samples().len() as i64;
        assert!((length - 38_400).abs() <= 960, "長さ {}", length);
        assert_eq!(seen.lock().unwrap().opens, vec![DEFAULT_MAX_DURATION]);
    }

    #[test]
    fn limit_from_options_reaches_the_microphone() {
        let (mut recorder, _, seen) = recorder(Permission::Granted);
        recorder.options.max_duration = Duration::from_secs(7);
        recorder.start().unwrap();
        assert_eq!(seen.lock().unwrap().opens, vec![Duration::from_secs(7)]);
    }

    #[test]
    fn limit_from_the_settings_applies_from_the_next_recording() {
        let (mut recorder, _, seen) = recorder(Permission::Granted);
        let mut config = fluo_core::Config::default();
        config.record.max_seconds = 12;
        recorder.configure(&config).unwrap();
        recorder.start().unwrap();
        assert_eq!(seen.lock().unwrap().opens, vec![Duration::from_secs(12)]);
    }

    #[test]
    fn silence_and_empty_capture_are_no_speech() {
        let (mut recorder, script, _) = recorder(Permission::Granted);
        *script.lock().unwrap() = Some(Ok((vec![0.0; 96_000], 48_000)));
        recorder.start().unwrap();
        assert_eq!(recorder.stop().unwrap(), Recording::NoSpeech);

        *script.lock().unwrap() = Some(Ok((Vec::new(), 44_100)));
        recorder.start().unwrap();
        assert_eq!(recorder.stop().unwrap(), Recording::NoSpeech);
    }

    #[test]
    fn denied_permission_does_not_start() {
        let (mut recorder, _, seen) = recorder(Permission::Denied);
        assert_eq!(recorder.permission(), Permission::Denied);
        let error = recorder.start().unwrap_err();
        assert_eq!(error.component, Component::Record);
        assert_eq!(error.kind, ErrorKind::PermissionDenied);
        assert!(seen.lock().unwrap().opens.is_empty());
        assert_eq!(seen.lock().unwrap().requests, 0);
        // 始まっていないので、終了の指示はエラーになる。
        assert_eq!(recorder.stop().unwrap_err().kind, ErrorKind::Internal);
    }

    #[test]
    fn undetermined_permission_asks_and_does_not_start() {
        let (mut recorder, _, seen) = recorder(Permission::Undetermined);
        let error = recorder.start().unwrap_err();
        assert_eq!(error.kind, ErrorKind::PermissionDenied);
        assert_eq!(seen.lock().unwrap().requests, 1);
        assert!(seen.lock().unwrap().opens.is_empty());
    }

    #[test]
    fn missing_microphone_is_an_error() {
        let (mut recorder, _, _) = recorder(Permission::Granted);
        recorder.microphone.open_error =
            Some(error(ErrorKind::DeviceUnavailable, "No microphone found"));
        assert_eq!(
            recorder.start().unwrap_err().kind,
            ErrorKind::DeviceUnavailable
        );
        assert_eq!(recorder.stop().unwrap_err().kind, ErrorKind::Internal);
    }

    #[test]
    fn failure_during_capture_is_returned_and_next_recording_works() {
        let (mut recorder, script, _) = recorder(Permission::Granted);
        *script.lock().unwrap() = Some(Err(error(
            ErrorKind::DeviceUnavailable,
            "The microphone was disconnected during recording",
        )));
        recorder.start().unwrap();
        assert_eq!(
            recorder.stop().unwrap_err().kind,
            ErrorKind::DeviceUnavailable
        );

        *script.lock().unwrap() = Some(Ok((sine(300.0, 16_000, 1.0, 0.3), 16_000)));
        recorder.start().unwrap();
        assert!(matches!(recorder.stop().unwrap(), Recording::Speech(_)));
    }

    #[test]
    fn cancel_drops_the_capture() {
        let (mut recorder, _, seen) = recorder(Permission::Granted);
        recorder.cancel();
        assert_eq!(seen.lock().unwrap().dropped, 0);
        recorder.start().unwrap();
        recorder.cancel();
        assert_eq!(seen.lock().unwrap().dropped, 1);
        assert_eq!(recorder.stop().unwrap_err().kind, ErrorKind::Internal);
    }

    #[test]
    fn buffer_downmixes_and_stops_at_the_limit() {
        // 1000 Hz・2 チャンネルで上限 10 ミリ秒、つまり 10 標本まで。
        let mut buffer = CaptureBuffer::new(1000, 2, Duration::from_millis(10));
        buffer.push(&[1.0, 0.0, 0.5, 0.5, 0.0, 0.0, 0.2, 0.4]);
        assert!(!buffer.is_full());
        buffer.push(&[0.1; 16]);
        assert!(buffer.is_full());
        buffer.push(&[0.9; 16]);
        let samples = buffer.take().unwrap();
        assert_eq!(samples.len(), 10);
        assert_eq!(&samples[..2], &[0.5, 0.5]);
        assert!(samples.iter().all(|s| *s < 0.6));
    }

    #[test]
    fn peek_returns_the_tail_at_16k_and_keeps_recording() {
        let (mut recorder, script, seen) = recorder(Permission::Granted);
        // 録音中でなければ何も返さない。
        assert!(recorder.peek(Duration::from_secs(29)).unwrap().is_none());

        // 48 kHz で 3 秒の音。無音は切り落とさない。
        let mut samples = vec![0.0; 48_000];
        samples.extend(sine(300.0, 48_000, 2.0, 0.3));
        *script.lock().unwrap() = Some(Ok((samples, 48_000)));
        recorder.start().unwrap();

        let all = recorder.peek(Duration::from_secs(29)).unwrap().unwrap();
        let length = all.samples().len() as i64;
        assert!((length - 48_000).abs() <= 960, "長さ {}", length);

        let tail = recorder.peek(Duration::from_secs(1)).unwrap().unwrap();
        assert!(tail.samples().len() <= 16_000);
        assert!(
            tail.samples().len() >= 15_000,
            "長さ {}",
            tail.samples().len()
        );

        // 取り込みは続いていて、終了の指示で発話が返る。
        assert_eq!(seen.lock().unwrap().dropped, 0);
        assert!(matches!(recorder.stop().unwrap(), Recording::Speech(_)));
    }

    #[test]
    fn take_new_returns_each_part_once_at_16k() {
        let (mut recorder, script, _seen) = recorder(Permission::Granted);
        assert!(recorder.take_new().unwrap().is_none());
        *script.lock().unwrap() = Some(Ok((sine(300.0, 48_000, 2.0, 0.3), 48_000)));
        recorder.start().unwrap();
        let first = recorder.take_new().unwrap().unwrap();
        let length = first.samples().len() as i64;
        assert!((length - 32_000).abs() <= 960, "長さ {}", length);
        // 返した所より後がなければ何も返さない。
        assert!(recorder.take_new().unwrap().is_none());
    }

    #[test]
    fn buffer_since_returns_samples_even_after_a_failure() {
        let mut buffer = CaptureBuffer::new(1000, 1, Duration::from_secs(1));
        buffer.push(&[0.1, 0.2, 0.3]);
        buffer.fail(error(ErrorKind::DeviceUnavailable, "抜かれた"));
        assert_eq!(buffer.since(1), vec![0.2, 0.3]);
        assert!(buffer.since(5).is_empty());
    }

    #[test]
    fn buffer_tail_copies_without_taking() {
        let mut buffer = CaptureBuffer::new(1000, 1, Duration::from_secs(1));
        buffer.push(&[0.1, 0.2, 0.3]);
        assert_eq!(buffer.tail(2).unwrap(), vec![0.2, 0.3]);
        assert_eq!(buffer.tail(10).unwrap(), vec![0.1, 0.2, 0.3]);
        assert_eq!(buffer.take().unwrap().len(), 3);
        buffer.fail(error(ErrorKind::DeviceUnavailable, "抜かれた"));
        assert!(buffer.tail(1).is_err());
    }

    #[test]
    fn buffer_returns_the_first_failure() {
        let mut buffer = CaptureBuffer::new(1000, 1, Duration::from_secs(1));
        buffer.push(&[0.1, 0.2]);
        buffer.fail(error(ErrorKind::DeviceUnavailable, "1 件目"));
        buffer.fail(error(ErrorKind::Internal, "2 件目"));
        assert_eq!(buffer.take().unwrap_err().message, "1 件目");
        assert!(buffer.take().unwrap().is_empty());
    }
}
