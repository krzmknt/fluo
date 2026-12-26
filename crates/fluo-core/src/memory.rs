//! プロセスが使っているメモリを調べる。待機中のメモリが増え続けていないことを、ログで
//! 確かめられるようにするために使う。

/// プロセスのメモリの使用量(バイト)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessMemory {
    /// 物理メモリに載っている量。
    pub resident: u64,
    /// OS がこのプロセスのものとして数える量(GPU に置いた分、圧縮された分を含む)。
    /// アクティビティモニタの「メモリ」と同じ数え方である。
    pub footprint: u64,
}

/// このプロセスのメモリの使用量。調べられない OS では `None`。
#[cfg(target_os = "macos")]
pub fn process_memory() -> Option<ProcessMemory> {
    /// `proc_pid_rusage` の種別 0 の結果(`rusage_info_v0`)。
    #[repr(C)]
    #[derive(Default)]
    struct RusageInfoV0 {
        uuid: [u8; 16],
        user_time: u64,
        system_time: u64,
        pkg_idle_wkups: u64,
        interrupt_wkups: u64,
        pageins: u64,
        wired_size: u64,
        resident_size: u64,
        phys_footprint: u64,
        proc_start_abstime: u64,
        proc_exit_abstime: u64,
    }
    extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV0) -> i32;
    }
    let mut info = RusageInfoV0::default();
    // SAFETY: `info` は、種別 0 の結果が収まる大きさと並びの構造体である。
    let result = unsafe { proc_pid_rusage(std::process::id() as i32, 0, &mut info) };
    (result == 0).then_some(ProcessMemory {
        resident: info.resident_size,
        footprint: info.phys_footprint,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn process_memory() -> Option<ProcessMemory> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn reports_a_plausible_size() {
        let memory = process_memory().unwrap();
        assert!(memory.resident > 100_000);
        assert!(memory.footprint > 100_000);
    }
}
