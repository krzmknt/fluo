//! whisper.cpp の C の関数を呼ぶ薄い結合。
//!
//! whisper.cpp は `vendor/whisper.cpp` のソースを `build.rs` が静的に組み込む。構造体を
//! 値渡しする関数は `native/shim.c` の包みを通して呼び、ここでは単純な引数の関数だけを呼ぶ。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

use fluo_core::log;

use crate::engine::{Engine, EngineLoader};
use crate::filter::Segment;

/// ログに書く出どころの名前。
const LOG: &str = "asr";

/// whisper.cpp の `struct whisper_context`。中身には触らない。
#[repr(C)]
struct RawContext {
    _private: [u8; 0],
}

/// ggml のログの重さ(`enum ggml_log_level`)。
const GGML_LOG_LEVEL_WARN: c_int = 3;
const GGML_LOG_LEVEL_ERROR: c_int = 4;

type LogCallback = extern "C" fn(level: c_int, text: *const c_char, user_data: *mut c_void);

extern "C" {
    // native/shim.c
    fn fluo_whisper_load(path: *const c_char) -> *mut RawContext;
    fn fluo_whisper_run(
        ctx: *mut RawContext,
        samples: *const f32,
        n_samples: c_int,
        prompt: *const c_char,
        n_threads: c_int,
        abort: *const AtomicBool,
        light: bool,
    ) -> c_int;

    fn fluo_whisper_segment_confidence(ctx: *mut RawContext, i_segment: c_int) -> f32;

    // whisper.h
    fn whisper_free(ctx: *mut RawContext);
    fn whisper_full_n_segments(ctx: *mut RawContext) -> c_int;
    fn whisper_full_get_segment_text(ctx: *mut RawContext, i_segment: c_int) -> *const c_char;
    fn whisper_full_get_segment_no_speech_prob(ctx: *mut RawContext, i_segment: c_int) -> f32;
    fn whisper_token_count(ctx: *mut RawContext, text: *const c_char) -> c_int;
    fn whisper_log_set(callback: Option<LogCallback>, user_data: *mut c_void);
    fn whisper_print_system_info() -> *const c_char;
}

/// whisper.cpp の細かいログ(読み込みの経過、使う GPU など)も標準エラーへ出すか。
static VERBOSE: AtomicBool = AtomicBool::new(false);

/// whisper.cpp の細かいログを標準エラーへ出すかを決める。確認のための道具が使う。
pub fn set_verbose(verbose: bool) {
    VERBOSE.store(verbose, Ordering::Relaxed);
}

/// whisper.cpp が組み込まれた形(使える命令など)を返す。
pub fn system_info() -> String {
    install_log_callback();
    // SAFETY: 引数はなく、静的な文字列へのポインタが返る。
    let info = unsafe { whisper_print_system_info() };
    if info.is_null() {
        return String::new();
    }
    // SAFETY: NUL で終わる文字列が返る。
    unsafe { CStr::from_ptr(info) }
        .to_string_lossy()
        .into_owned()
}

/// whisper.cpp のログの受け口。警告とエラーだけを Fluo のログへ書く。
/// whisper.cpp は、ここで受ける重さのログに発話の内容や生テキストを書かない
/// (書き起こしの表示は `native/shim.c` で止めてある)。
extern "C" fn on_log(level: c_int, text: *const c_char, _user_data: *mut c_void) {
    if text.is_null() {
        return;
    }
    // SAFETY: whisper.cpp は NUL で終わる文字列を渡す。
    let message = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let message = message.trim_end();
    if message.is_empty() {
        return;
    }
    if VERBOSE.load(Ordering::Relaxed) {
        eprintln!("whisper.cpp: {}", message);
    }
    match level {
        GGML_LOG_LEVEL_ERROR => log::error(LOG, &format!("whisper.cpp: {}", message)),
        GGML_LOG_LEVEL_WARN => log::warn(LOG, &format!("whisper.cpp: {}", message)),
        _ => {}
    }
}

/// whisper.cpp のログが標準エラーへ直接出ないようにする。whisper.cpp の関数を呼ぶ前に、
/// 必ずこれを呼ぶ。
fn install_log_callback() {
    static ONCE: Once = Once::new();
    // SAFETY: 受け口の関数はプログラムの終わりまで生きている。
    ONCE.call_once(|| unsafe { whisper_log_set(Some(on_log), std::ptr::null_mut()) });
}

/// 読み込んだ音声認識モデル。
struct Context {
    raw: NonNull<RawContext>,
    n_threads: c_int,
}

// SAFETY: whisper_context は、同時に 2 つのスレッドから使わなければ、スレッドをまたいで
// 渡してよい。`Context` は `&mut self` でしか推論を呼ばない。
unsafe impl Send for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: fluo_whisper_load が返したポインタで、ここでだけ解放する。
        unsafe { whisper_free(self.raw.as_ptr()) };
    }
}

impl Context {
    /// 書き起こす。`light` なら途中経過のための軽い設定(`native/shim.c`)。
    fn run(
        &mut self,
        samples: &[f32],
        prompt: Option<&str>,
        abort: &AtomicBool,
        light: bool,
    ) -> Result<Vec<Segment>, String> {
        let n_samples =
            c_int::try_from(samples.len()).map_err(|_| "The recording is too long".to_string())?;
        let prompt =
            match prompt {
                Some(text) => Some(CString::new(text).map_err(|_| {
                    "The prompt contains a character that cannot be used".to_string()
                })?),
                None => None,
            };
        let prompt_ptr = prompt.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());

        // SAFETY: ctx は生きている。samples は n_samples 個の f32 を指す。prompt は NULL か、
        // 呼び出しのあいだ生きている NUL で終わる文字列。abort は呼び出しのあいだ生きていて、
        // AtomicBool は bool と同じ並びを持つ(C の側は読むだけ)。
        let status = unsafe {
            fluo_whisper_run(
                self.raw.as_ptr(),
                samples.as_ptr(),
                n_samples,
                prompt_ptr,
                self.n_threads,
                abort as *const AtomicBool,
                light,
            )
        };
        if abort.load(Ordering::SeqCst) {
            return Err("Stopped by request".to_string());
        }
        if status != 0 {
            return Err(format!("Inference failed (whisper.cpp code {})", status));
        }

        // SAFETY: ctx は生きている。区間の番号は 0 以上、区間の数より小さい。
        let count = unsafe { whisper_full_n_segments(self.raw.as_ptr()) };
        let mut segments = Vec::with_capacity(count.max(0) as usize);
        for index in 0..count {
            // SAFETY: 同上。返る文字列は、次の推論まで生きている。
            let text = unsafe { whisper_full_get_segment_text(self.raw.as_ptr(), index) };
            if text.is_null() {
                continue;
            }
            // SAFETY: NUL で終わる文字列。
            let text = unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned();
            // SAFETY: 同上。
            let no_speech_prob =
                unsafe { whisper_full_get_segment_no_speech_prob(self.raw.as_ptr(), index) };
            // SAFETY: 同上。
            let confidence = unsafe { fluo_whisper_segment_confidence(self.raw.as_ptr(), index) };
            segments.push(Segment {
                text,
                no_speech_prob,
                confidence,
            });
        }
        Ok(segments)
    }
}

impl Engine for Context {
    fn transcribe(
        &mut self,
        samples: &[f32],
        prompt: Option<&str>,
        abort: &AtomicBool,
    ) -> Result<Vec<Segment>, String> {
        self.run(samples, prompt, abort, false)
    }

    fn transcribe_light(
        &mut self,
        samples: &[f32],
        prompt: Option<&str>,
        abort: &AtomicBool,
    ) -> Result<Vec<Segment>, String> {
        self.run(samples, prompt, abort, true)
    }

    fn count_tokens(&self, text: &str) -> usize {
        let Ok(text) = CString::new(text) else {
            return usize::MAX;
        };
        // SAFETY: ctx は生きている。text は NUL で終わる文字列。
        let count = unsafe { whisper_token_count(self.raw.as_ptr(), text.as_ptr()) };
        count.max(0) as usize
    }
}

/// whisper.cpp で音声認識モデルのファイルを読み込む。
pub struct WhisperLoader;

impl EngineLoader for WhisperLoader {
    fn load(&self, path: &Path) -> Result<Box<dyn Engine>, String> {
        install_log_callback();
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| "The file path contains a character that cannot be used".to_string())?;
        // SAFETY: NUL で終わる文字列を渡す。読み込めなければ NULL が返る。
        let raw = unsafe { fluo_whisper_load(c_path.as_ptr()) };
        let raw =
            NonNull::new(raw).ok_or_else(|| "whisper.cpp could not load the file".to_string())?;
        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(4) as c_int;
        Ok(Box::new(Context { raw, n_threads }))
    }
}
