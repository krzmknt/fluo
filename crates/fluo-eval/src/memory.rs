//! メモリの計測。
//!
//! このプロセス(常駐アプリと同じ層を同じ設定で抱えている)の物理メモリの使用量を、
//! 短い間隔で読み、場面ごとの最大を覚える。物理メモリの使用量は、アクティビティモニタの
//! 「メモリ」と同じ値で、GPU に置いた分を含む。

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// 計測の場面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 数えない(用意の途中、規則整形、ファイルの読み書き)。
    Other = 0,
    /// 待機中(用意を終えた直後。発話をまだ通していない)。
    Idle = 1,
    /// 音声認識中のうち、LLM 整形を 1 回以上通した後(言語モデルを抱えたまま)。
    Asr = 2,
    /// LLM 整形中。
    Llm = 3,
    /// 待機中(発話を通し終えた後。読み込んだモデルを抱えたまま)。
    IdleAfter = 4,
    /// 音声認識中のうち、LLM 整形をまだ 1 回も通していないあいだ(言語モデルを読み込む前)。
    AsrBeforeLlm = 5,
}

const PHASES: usize = 6;

/// 読む間隔。
const INTERVAL: Duration = Duration::from_millis(20);

/// 場面ごとの最大を覚える計測。
pub struct Sampler {
    phase: Arc<AtomicUsize>,
    peaks: Arc<[AtomicU64; PHASES]>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Sampler {
    /// 計測のスレッドを始める。
    pub fn start() -> Sampler {
        let phase = Arc::new(AtomicUsize::new(Phase::Other as usize));
        let peaks: Arc<[AtomicU64; PHASES]> = Arc::new(Default::default());
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (phase, peaks, stop) = (phase.clone(), peaks.clone(), stop.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(bytes) = footprint() {
                        peaks[phase.load(Ordering::Relaxed)].fetch_max(bytes, Ordering::Relaxed);
                    }
                    thread::sleep(INTERVAL);
                }
            })
        };
        Sampler {
            phase,
            peaks,
            stop,
            thread: Some(thread),
        }
    }

    /// 場面を替える。替えた時点の値も、新しい場面に数える。
    pub fn enter(&self, phase: Phase) {
        self.phase.store(phase as usize, Ordering::Relaxed);
        if let Some(bytes) = footprint() {
            self.peaks[phase as usize].fetch_max(bytes, Ordering::Relaxed);
        }
    }

    /// 場面を `phase` にして `work` を行い、終わったら「数えない」に戻す。
    pub fn during<T>(&self, phase: Phase, work: impl FnOnce() -> T) -> T {
        self.enter(phase);
        let result = work();
        // 終わった時点の値も、その場面に数える。
        if let Some(bytes) = footprint() {
            self.peaks[phase as usize].fetch_max(bytes, Ordering::Relaxed);
        }
        self.phase.store(Phase::Other as usize, Ordering::Relaxed);
        result
    }

    /// 場面を `phase` にして、`duration` のあいだ何もせずに待つ。待機中の計測に使う。
    pub fn rest(&self, phase: Phase, duration: Duration) {
        self.during(phase, || thread::sleep(duration));
    }

    /// 場面の最大(バイト)。その場面を 1 回も通っていなければ `None`。
    pub fn peak(&self, phase: Phase) -> Option<u64> {
        match self.peaks[phase as usize].load(Ordering::Relaxed) {
            0 => None,
            bytes => Some(bytes),
        }
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// このプロセスの物理メモリの使用量(バイト)。
#[cfg(target_os = "macos")]
pub fn footprint() -> Option<u64> {
    use std::ffi::{c_int, c_void};
    extern "C" {
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    }
    // rusage_info_v2: 先頭の 16 バイトが識別子で、後ろに 64 ビットの値が並ぶ。
    // 並びは ri_user_time, ri_system_time, ri_pkg_idle_wkups, ri_interrupt_wkups, ri_pageins,
    // ri_wired_size, ri_resident_size, ri_phys_footprint, ...。
    const RUSAGE_INFO_V2: c_int = 2;
    let mut buffer = [0u64; 64];
    // SAFETY: 書き込み先は rusage_info_v2 より大きい。
    let status = unsafe {
        proc_pid_rusage(
            std::process::id() as c_int,
            RUSAGE_INFO_V2,
            buffer.as_mut_ptr() as *mut c_void,
        )
    };
    (status == 0).then_some(buffer[9])
}

#[cfg(not(target_os = "macos"))]
pub fn footprint() -> Option<u64> {
    None
}

/// バイトをメガバイト(10 の 6 乗バイト)にする。
pub fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn records_a_peak_per_phase() {
        let sampler = Sampler::start();
        assert_eq!(sampler.peak(Phase::Asr), None);
        sampler.rest(Phase::Idle, Duration::from_millis(60));
        // 64 MB を取って触る。音声認識中の最大は、待機中より 50 MB 以上大きくなる。
        let held = sampler.during(Phase::Asr, || {
            let block = vec![1u8; 64 * 1024 * 1024];
            thread::sleep(Duration::from_millis(60));
            block
        });
        let idle = sampler.peak(Phase::Idle).unwrap();
        let asr = sampler.peak(Phase::Asr).unwrap();
        assert!(asr >= idle + 50 * 1024 * 1024, "idle {} asr {}", idle, asr);
        assert_eq!(sampler.peak(Phase::Llm), None);
        assert!(held.iter().all(|byte| *byte == 1));
    }
}
