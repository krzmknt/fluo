//! 設定で選べる音声認識モデルの一覧。モデルごとに、取得元の場所と検査値を持つ。
//!
//! 設定ファイルの `[asr] local_model` に書ける名前は次のとおり。
//!
//! - `large-v3-turbo`: Whisper large-v3-turbo。量子化は端末のメモリで決める
//!   (16 GB 以上は量子化なし、16 GB 未満は 5 ビット量子化)。
//! - `large-v3-turbo-full`: Whisper large-v3-turbo の量子化なし。
//! - `large-v3-turbo-q5`: Whisper large-v3-turbo の 5 ビット量子化。
//! - `kotoba-whisper-v2.0`: kotoba-whisper v2.0。量子化は端末のメモリで決める(同上)。
//! - `kotoba-whisper-v2.0-full`: kotoba-whisper v2.0 の量子化なし。
//! - `kotoba-whisper-v2.0-q5`: kotoba-whisper v2.0 の 5 ビット量子化。

use fluo_models::ModelFile;

/// 量子化なしを既定にする、端末のメモリの下限(バイト)。16 GB。
pub const FULL_PRECISION_MIN_MEMORY: u64 = 16 * 1024 * 1024 * 1024;

/// 音声認識モデル。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    /// 量子化まで決まった名前。
    pub id: &'static str,
    /// 置くときのファイルの名前。
    pub file_name: &'static str,
    /// 取得元の場所。配布元の版を固定して指す(検査値が変わらないように)。
    pub url: &'static str,
    /// 検査値(SHA-256)。配布元の一覧に載っている値。
    pub sha256: &'static str,
    /// ファイルの大きさ(バイト)。
    pub size: u64,
}

impl Model {
    /// 共通の取得の仕組みへ渡す形。
    pub fn file(&self) -> ModelFile {
        ModelFile {
            name: self.file_name.to_string(),
            url: self.url.to_string(),
            sha256: self.sha256.to_string(),
            size: Some(self.size),
        }
    }
}

pub const LARGE_V3_TURBO_FULL: Model = Model {
    id: "large-v3-turbo-full",
    file_name: "ggml-large-v3-turbo.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
    sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
    size: 1_624_555_275,
};

pub const LARGE_V3_TURBO_Q5: Model = Model {
    id: "large-v3-turbo-q5",
    file_name: "ggml-large-v3-turbo-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    size: 574_041_195,
};

pub const KOTOBA_V2_FULL: Model = Model {
    id: "kotoba-whisper-v2.0-full",
    file_name: "ggml-kotoba-whisper-v2.0.bin",
    url: "https://huggingface.co/kotoba-tech/kotoba-whisper-v2.0-ggml/resolve/e3a0cf6a62b95911703cfb97d819292e058f12c3/ggml-kotoba-whisper-v2.0.bin",
    sha256: "eff70a8a236e731abba774ba71e1f6d0fce53302137208c32207e694e0bf4546",
    size: 1_519_521_155,
};

pub const KOTOBA_V2_Q5: Model = Model {
    id: "kotoba-whisper-v2.0-q5",
    file_name: "ggml-kotoba-whisper-v2.0-q5_0.bin",
    url: "https://huggingface.co/kotoba-tech/kotoba-whisper-v2.0-ggml/resolve/e3a0cf6a62b95911703cfb97d819292e058f12c3/ggml-kotoba-whisper-v2.0-q5_0.bin",
    sha256: "4a3b92192b5d3578ff854a5876213e2e27af0c2d357492c2d14271e82c303658",
    size: 537_819_875,
};

/// 量子化まで決まった音声認識モデルの一覧。
pub const MODELS: [Model; 4] = [
    LARGE_V3_TURBO_FULL,
    LARGE_V3_TURBO_Q5,
    KOTOBA_V2_FULL,
    KOTOBA_V2_Q5,
];

/// 設定に書ける名前の一覧。
pub const NAMES: [&str; 6] = [
    "large-v3-turbo",
    "large-v3-turbo-full",
    "large-v3-turbo-q5",
    "kotoba-whisper-v2.0",
    "kotoba-whisper-v2.0-full",
    "kotoba-whisper-v2.0-q5",
];

/// 設定に書かれた名前から、音声認識モデルを決める。
/// `memory` は端末のメモリ(バイト)で、分からなければ `None`(量子化を名前で決めていない
/// ときは、5 ビット量子化にする)。
pub fn resolve(name: &str, memory: Option<u64>) -> Result<&'static Model, String> {
    let full = memory.map_or(false, |bytes| bytes >= FULL_PRECISION_MIN_MEMORY);
    let by_memory = |full_model: &'static Model, q5_model: &'static Model| {
        if full {
            full_model
        } else {
            q5_model
        }
    };
    match name {
        "large-v3-turbo" => Ok(by_memory(&LARGE_V3_TURBO_FULL, &LARGE_V3_TURBO_Q5)),
        "large-v3-turbo-full" => Ok(&LARGE_V3_TURBO_FULL),
        "large-v3-turbo-q5" => Ok(&LARGE_V3_TURBO_Q5),
        "kotoba-whisper-v2.0" => Ok(by_memory(&KOTOBA_V2_FULL, &KOTOBA_V2_Q5)),
        "kotoba-whisper-v2.0-full" => Ok(&KOTOBA_V2_FULL),
        "kotoba-whisper-v2.0-q5" => Ok(&KOTOBA_V2_Q5),
        other => Err(format!(
            "\"{}\" is not an available local speech recognition model. Available names: {}",
            other,
            NAMES.join(", ")
        )),
    }
}

/// 端末のメモリ(バイト)。分からなければ `None`。
pub fn physical_memory() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_int, c_void};
        extern "C" {
            fn sysctlbyname(
                name: *const c_char,
                oldp: *mut c_void,
                oldlenp: *mut usize,
                newp: *mut c_void,
                newlen: usize,
            ) -> c_int;
        }
        let mut value: u64 = 0;
        let mut length = std::mem::size_of::<u64>();
        // SAFETY: 名前は NUL で終わる。書き込み先は u64 で、長さもその大きさを渡している。
        let result = unsafe {
            sysctlbyname(
                b"hw.memsize\0".as_ptr() as *const c_char,
                &mut value as *mut u64 as *mut c_void,
                &mut length,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 && length == std::mem::size_of::<u64>() && value > 0 {
            return Some(value);
        }
        None
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    #[test]
    fn default_name_follows_memory() {
        assert_eq!(
            resolve("large-v3-turbo", Some(16 * GB)).unwrap(),
            &LARGE_V3_TURBO_FULL
        );
        assert_eq!(
            resolve("large-v3-turbo", Some(8 * GB)).unwrap(),
            &LARGE_V3_TURBO_Q5
        );
        assert_eq!(resolve("large-v3-turbo", None).unwrap(), &LARGE_V3_TURBO_Q5);
        assert_eq!(
            resolve("kotoba-whisper-v2.0", Some(32 * GB)).unwrap(),
            &KOTOBA_V2_FULL
        );
        assert_eq!(
            resolve("kotoba-whisper-v2.0", Some(8 * GB)).unwrap(),
            &KOTOBA_V2_Q5
        );
    }

    #[test]
    fn explicit_names_ignore_memory() {
        assert_eq!(
            resolve("large-v3-turbo-full", Some(8 * GB)).unwrap(),
            &LARGE_V3_TURBO_FULL
        );
        assert_eq!(
            resolve("large-v3-turbo-q5", Some(64 * GB)).unwrap(),
            &LARGE_V3_TURBO_Q5
        );
        assert_eq!(
            resolve("kotoba-whisper-v2.0-full", Some(8 * GB)).unwrap(),
            &KOTOBA_V2_FULL
        );
        assert_eq!(
            resolve("kotoba-whisper-v2.0-q5", Some(64 * GB)).unwrap(),
            &KOTOBA_V2_Q5
        );
    }

    #[test]
    fn every_name_resolves_and_all_four_models_are_selectable() {
        let mut seen = Vec::new();
        for name in NAMES {
            for memory in [Some(8 * GB), Some(16 * GB)] {
                let model = resolve(name, memory).unwrap();
                if !seen.contains(&model.id) {
                    seen.push(model.id);
                }
            }
        }
        seen.sort();
        let mut all: Vec<&str> = MODELS.iter().map(|m| m.id).collect();
        all.sort();
        assert_eq!(seen, all);
    }

    #[test]
    fn unknown_name_is_rejected_with_the_usable_names() {
        let error = resolve("whisper-small", Some(16 * GB)).unwrap_err();
        assert!(error.contains("whisper-small"));
        assert!(error.contains("kotoba-whisper-v2.0-q5"));
    }

    #[test]
    fn each_model_has_its_own_source_and_checksum() {
        for (index, model) in MODELS.iter().enumerate() {
            let file = model.file();
            assert!(file.url.starts_with("https://"));
            assert!(file.url.ends_with(model.file_name));
            assert_eq!(file.sha256.len(), 64);
            assert!(file.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert_eq!(file.size, Some(model.size));
            assert!(!file.name.contains('/'));
            for other in &MODELS[index + 1..] {
                assert_ne!(model.file_name, other.file_name);
                assert_ne!(model.sha256, other.sha256);
                assert_ne!(model.url, other.url);
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn physical_memory_is_known_on_macos() {
        assert!(physical_memory().unwrap() >= GB);
    }
}
