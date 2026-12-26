//! 実機のマイク。取り込みは cpal、マイク権限の状態は OS(AVFoundation)に問い合わせる。

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use fluo_core::{ErrorKind, LayerError, Permission};

use crate::{error, Capture, CaptureBuffer, Captured, Microphone};

/// 取り込みを始めるまでに待つ上限。
const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

/// 既定のマイク。
pub(crate) struct SystemMicrophone;

impl Microphone for SystemMicrophone {
    fn permission(&self) -> Permission {
        permission::status()
    }

    fn request_permission(&mut self) {
        permission::request();
    }

    fn open(&mut self, max_duration: Duration) -> Result<Box<dyn Capture>, LayerError> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| error(ErrorKind::DeviceUnavailable, "No microphone found"))?;
        let device_id = device.id().ok();
        let config = device
            .default_input_config()
            .map_err(|e| layer_error(&e, "Could not read the microphone format"))?
            .config();
        let sample_rate = config.sample_rate;
        let channels = usize::from(config.channels);

        let buffer = Arc::new(Mutex::new(CaptureBuffer::new(
            sample_rate,
            channels,
            max_duration,
        )));
        let data_buffer = buffer.clone();
        let error_buffer = buffer.clone();
        let stream = device
            .build_input_stream(
                config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| lock(&data_buffer).push(data),
                move |e: cpal::Error| {
                    if let Some(failure) = stream_failure(&e) {
                        lock(&error_buffer).fail(failure);
                    }
                },
                Some(OPEN_TIMEOUT),
            )
            .map_err(|e| layer_error(&e, "Could not set up audio capture from the microphone"))?;
        stream
            .play()
            .map_err(|e| layer_error(&e, "Could not start audio capture from the microphone"))?;

        Ok(Box::new(SystemCapture {
            stream,
            buffer,
            device_id,
            sample_rate,
        }))
    }
}

/// 既定のマイクからの進行中の取り込み。
struct SystemCapture {
    stream: cpal::Stream,
    buffer: Arc<Mutex<CaptureBuffer>>,
    /// 取り込みを始めたときの既定のマイク。
    device_id: Option<cpal::DeviceId>,
    sample_rate: u32,
}

impl Capture for SystemCapture {
    fn finish(self: Box<Self>) -> Result<Captured, LayerError> {
        let SystemCapture {
            stream,
            buffer,
            device_id,
            sample_rate,
        } = *self;
        drop(stream);

        // 録音中に cpal が知らせた失敗(マイクが抜かれた、など)を先に見る。
        let samples = lock(&buffer).take()?;

        // cpal は macOS で、取り込みを新しい既定のマイクへ移さず、替わったことも知らせない。
        // 始めたときの既定のマイクと比べて確かめる。
        match cpal::default_host().default_input_device() {
            None => Err(error(
                ErrorKind::DeviceUnavailable,
                "The microphone went away during recording",
            )),
            Some(device) if device.id().ok() != device_id => Err(error(
                ErrorKind::DeviceUnavailable,
                "The default microphone changed during recording. Speak again",
            )),
            Some(_) => Ok(Captured {
                samples,
                sample_rate,
            }),
        }
    }

    fn peek(&self, last: Duration) -> Result<Captured, LayerError> {
        let count = (last.as_secs_f64() * f64::from(self.sample_rate)) as usize;
        // 鍵を持つのは写すあいだだけにして、取り込みの知らせを待たせない。
        let samples = lock(&self.buffer).tail(count)?;
        Ok(Captured {
            samples,
            sample_rate: self.sample_rate,
        })
    }

    fn since(&self, from: usize) -> Captured {
        let samples = lock(&self.buffer).since(from);
        Captured {
            samples,
            sample_rate: self.sample_rate,
        }
    }
}

/// 取り込みの知らせの中で落ちても、入れ物を使い続ける。
fn lock(buffer: &Mutex<CaptureBuffer>) -> MutexGuard<'_, CaptureBuffer> {
    buffer
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 録音中に cpal が知らせたことを、発話を捨てるべき失敗に直す。音切れなど、
/// 取り込みが続くものは `None`。
fn stream_failure(e: &cpal::Error) -> Option<LayerError> {
    match e.kind() {
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied => None,
        cpal::ErrorKind::DeviceNotAvailable => Some(error(
            ErrorKind::DeviceUnavailable,
            "The microphone was disconnected during recording",
        )),
        cpal::ErrorKind::DeviceChanged | cpal::ErrorKind::StreamInvalidated => Some(error(
            ErrorKind::DeviceUnavailable,
            "The microphone changed during recording. Speak again",
        )),
        _ => Some(layer_error(
            e,
            "Audio capture from the microphone stopped during recording",
        )),
    }
}

/// cpal のエラーを層のエラーに直す。
fn layer_error(e: &cpal::Error, what: &str) -> LayerError {
    let kind = match e.kind() {
        cpal::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
        cpal::ErrorKind::DeviceNotAvailable
        | cpal::ErrorKind::DeviceBusy
        | cpal::ErrorKind::DeviceChanged
        | cpal::ErrorKind::StreamInvalidated
        | cpal::ErrorKind::HostUnavailable
        | cpal::ErrorKind::UnsupportedConfig
        | cpal::ErrorKind::UnsupportedOperation => ErrorKind::DeviceUnavailable,
        _ => ErrorKind::Internal,
    };
    error(kind, format!("{}: {}", what, e))
}

#[cfg(target_os = "macos")]
mod permission {
    use block2::RcBlock;
    use fluo_core::Permission;
    use objc2::runtime::Bool;
    use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};

    pub fn status() -> Permission {
        // SAFETY: OS が持つ定数を読むだけである。
        let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
            return Permission::Undetermined;
        };
        // SAFETY: 音声の種別を渡しており、例外が出る種別ではない。
        let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) };
        if status == AVAuthorizationStatus::Authorized {
            Permission::Granted
        } else if status == AVAuthorizationStatus::NotDetermined {
            Permission::Undetermined
        } else {
            // 拒否と、端末の管理者による制限。
            Permission::Denied
        }
    }

    pub fn request() {
        // SAFETY: OS が持つ定数を読むだけである。
        let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
            return;
        };
        // 答えは待たない。次に開始の指示が来たとき、状態を読み直す。
        let handler = RcBlock::new(|_granted: Bool| {});
        // SAFETY: 音声の種別と、何も捕まえない処理を渡している。
        unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &handler) };
    }
}

#[cfg(not(target_os = "macos"))]
mod permission {
    use fluo_core::Permission;

    pub fn status() -> Permission {
        Permission::Granted
    }

    pub fn request() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_errors_map_to_layer_errors() {
        let unplugged = cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable);
        assert_eq!(
            stream_failure(&unplugged).unwrap().kind,
            ErrorKind::DeviceUnavailable
        );
        let changed = cpal::Error::new(cpal::ErrorKind::DeviceChanged);
        assert_eq!(
            stream_failure(&changed).unwrap().kind,
            ErrorKind::DeviceUnavailable
        );
        // 音切れでは発話を捨てない。
        assert!(stream_failure(&cpal::Error::new(cpal::ErrorKind::Xrun)).is_none());
        let other = cpal::Error::new(cpal::ErrorKind::BackendError);
        assert_eq!(stream_failure(&other).unwrap().kind, ErrorKind::Internal);
    }

    #[test]
    fn open_errors_map_to_layer_errors() {
        let denied = cpal::Error::new(cpal::ErrorKind::PermissionDenied);
        assert_eq!(layer_error(&denied, "x").kind, ErrorKind::PermissionDenied);
        let busy = cpal::Error::new(cpal::ErrorKind::DeviceBusy);
        assert_eq!(layer_error(&busy, "x").kind, ErrorKind::DeviceUnavailable);
    }
}
