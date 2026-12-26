//! whisper.cpp(`vendor/whisper.cpp`)を、Metal の推論を有効にして静的に組み込む。
//!
//! whisper.cpp の配布元は CMake でビルドするが、ここでは同じ内容を `cc` でコンパイルする
//! (ビルドに CMake を求めないため)。配布元の CMake の記述と対応する箇所は次のとおり。
//!
//! - `ggml/src/CMakeLists.txt`: ggml-base と ggml のソース、全体の定義
//! - `ggml/src/ggml-cpu/CMakeLists.txt`: CPU の実装(ARM、Accelerate)
//! - `ggml/src/ggml-metal/CMakeLists.txt`: Metal の実装と、シェーダーの埋め込み
//! - `ggml/src/ggml-blas/CMakeLists.txt`: Accelerate の BLAS
//! - `src/CMakeLists.txt`: whisper
//!
//! whisper.cpp を新しい版へ替えるときは、これらの CMake の記述のソースの一覧と見比べて、
//! 下の一覧を合わせる。
//!
//! 対象は macOS の Apple Silicon だけで、他の環境では何もコンパイルしない
//! (`src/lib.rs` が「用意なし」を返す実装に切り替わる)。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 組み込んだ whisper.cpp の版。
const WHISPER_VERSION: &str = "1.9.6";
/// ggml の版(`ggml/CMakeLists.txt` の GGML_VERSION_*)。
const GGML_VERSION: &str = "1.0.0";

/// ggml-base と ggml。
const GGML_C: &[&str] = &["ggml.c", "ggml-alloc.c", "ggml-quants.c"];
const GGML_CPP: &[&str] = &[
    "ggml.cpp",
    "ggml-backend.cpp",
    "ggml-backend-meta.cpp",
    "ggml-backend-dl.cpp",
    "ggml-backend-reg.cpp",
    "ggml-opt.cpp",
    "ggml-threading.cpp",
    "gguf.cpp",
];

/// CPU の実装。
const CPU_C: &[&str] = &[
    "ggml-cpu/ggml-cpu.c",
    "ggml-cpu/quants.c",
    "ggml-cpu/arch/arm/quants.c",
];
const CPU_CPP: &[&str] = &[
    "ggml-cpu/ggml-cpu.cpp",
    "ggml-cpu/repack.cpp",
    "ggml-cpu/hbm.cpp",
    "ggml-cpu/traits.cpp",
    "ggml-cpu/amx/amx.cpp",
    "ggml-cpu/amx/mmq.cpp",
    "ggml-cpu/tiled/tiled.cpp",
    "ggml-cpu/tiled/tiled-kernel.cpp",
    "ggml-cpu/binary-ops.cpp",
    "ggml-cpu/unary-ops.cpp",
    "ggml-cpu/vec.cpp",
    "ggml-cpu/ops.cpp",
    "ggml-cpu/arch/arm/repack.cpp",
];

/// Metal の実装。
const METAL_OBJC: &[&str] = &[
    "ggml-metal/ggml-metal-device.m",
    "ggml-metal/ggml-metal-context.m",
];
const METAL_CPP: &[&str] = &[
    "ggml-metal/ggml-metal.cpp",
    "ggml-metal/ggml-metal-device.cpp",
    "ggml-metal/ggml-metal-common.cpp",
    "ggml-metal/ggml-metal-fusion.cpp",
    "ggml-metal/ggml-metal-ops.cpp",
    "ggml-metal/ggml-metal-tuning.cpp",
];

/// Accelerate の BLAS。
const BLAS_CPP: &[&str] = &["ggml-blas/ggml-blas.cpp"];

/// 実行ファイルに埋め込む Metal のシェーダー(`ggml-metal/kernels/<名前>.metal`)。
const METAL_KERNELS: &[&str] = &[
    "fa_aux",
    "fa_f16",
    "fa_f32",
    "fa_q4_0",
    "fa_q4_1",
    "fa_q5_0",
    "fa_q5_1",
    "fa_q8_0",
    "fa_tensor",
    "fa_vec_f16",
    "fa_vec_f32",
    "fa_vec_q4_0",
    "fa_vec_q4_1",
    "fa_vec_q5_0",
    "fa_vec_q5_1",
    "fa_vec_q8_0",
    "mul_mv",
    "mul_mv_mma",
    "mul_mm",
    "quantize",
    "softmax",
    "norm",
    "unary",
    "binbcast",
    "reduce",
    "tri",
    "ssm",
    "wkv",
    "gated_delta_net",
    "solve_tri",
    "rope",
    "conv",
    "upscale",
    "argsort",
    "pool",
    "misc",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=native/shim.c");
    println!("cargo:rerun-if-changed=vendor/whisper.cpp");
    println!("cargo:rustc-check-cfg=cfg(fluo_whisper)");

    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if os != "macos" || arch != "aarch64" {
        println!(
            "cargo:warning=fluo-asr: 対象は macOS の Apple Silicon だけ。whisper.cpp を組み込まない"
        );
        return;
    }
    println!("cargo:rustc-cfg=fluo_whisper");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let root = manifest.join("vendor/whisper.cpp");
    let ggml = root.join("ggml/src");

    // ggml-version.h(配布元は CMake が ggml-version.h.in から作る)。
    let generated = out.join("generated");
    fs::create_dir_all(&generated).unwrap();
    let version_header = fs::read_to_string(ggml.join("ggml-version.h.in"))
        .unwrap()
        .replace("@GGML_VERSION@", GGML_VERSION)
        .replace(
            "@GGML_BUILD_COMMIT@",
            &format!("whisper.cpp-{}", WHISPER_VERSION),
        );
    write_if_changed(&generated.join("ggml-version.h"), &version_header);

    let embed_asm = embed_metal_kernels(&ggml, &out.join("metal"));

    let configure = |build: &mut cc::Build| {
        build
            .include(root.join("include"))
            .include(root.join("src"))
            .include(root.join("ggml/include"))
            .include(&ggml)
            .include(ggml.join("ggml-cpu"))
            .include(&generated)
            // デバッグ用のビルドでも最適化する(最適化なしの推論は遅すぎて使えない)。
            .opt_level(3)
            .debug(false)
            .warnings(false)
            .flag("-mcpu=apple-m1")
            // 初期値のない大域の変数も、外へ見せない対象にできる形でコンパイルする。
            .flag("-fno-common")
            .define("NDEBUG", None)
            .define("_XOPEN_SOURCE", "600")
            .define("_DARWIN_C_SOURCE", None)
            .define("GGML_SCHED_MAX_COPIES", "4")
            .define("GGML_USE_CPU", None)
            .define("GGML_USE_CPU_REPACK", None)
            .define("GGML_USE_METAL", None)
            .define("GGML_USE_BLAS", None)
            .define("GGML_USE_ACCELERATE", None)
            .define("GGML_BLAS_USE_ACCELERATE", None)
            .define("ACCELERATE_NEW_LAPACK", None)
            .define("ACCELERATE_LAPACK_ILP64", None)
            .define("GGML_METAL_NDEBUG", None)
            .define("GGML_METAL_EMBED_LIBRARY", "1")
            .define(
                "WHISPER_VERSION",
                format!("\"{}\"", WHISPER_VERSION).as_str(),
            );
    };

    // C と Objective-C、埋め込むシェーダー、C の関数の薄い包み。
    let mut c = cc::Build::new();
    configure(&mut c);
    c.std("c11");
    for file in GGML_C.iter().chain(CPU_C).chain(METAL_OBJC) {
        c.file(ggml.join(file));
    }
    for file in &embed_asm {
        c.file(file);
    }
    c.file(manifest.join("native/shim.c"));
    let mut objects = c.compile_intermediates();

    // C++。
    let mut cpp = cc::Build::new();
    configure(&mut cpp);
    cpp.cpp(true).std("c++17");
    for file in GGML_CPP
        .iter()
        .chain(CPU_CPP)
        .chain(METAL_CPP)
        .chain(BLAS_CPP)
    {
        cpp.file(ggml.join(file));
    }
    cpp.file(root.join("src/whisper.cpp"));
    cpp.file(root.join("src/aneforge/whisper-aneforge.cpp"));
    objects.extend(cpp.compile_intermediates());

    // すべてを 1 つのオブジェクトにまとめ、Rust から呼ぶ関数だけを外へ見せる。
    // whisper.cpp が含む ggml の関数は、LLM 整形が組み込む llama.cpp にも(別の版が)あるので、
    // 外へ見せたままにすると、1 つの実行ファイルの中で名前がぶつかる。
    let exports = out.join("exported-symbols.txt");
    let export_list: String = EXPORTED_SYMBOLS
        .iter()
        .map(|symbol| format!("_{}\n", symbol))
        .collect();
    write_if_changed(&exports, &export_list);
    let combined = out.join("fluo_whisper_combined.o");
    let status = Command::new("ld")
        .arg("-r")
        .args(["-arch", "arm64"])
        .arg("-exported_symbols_list")
        .arg(&exports)
        .arg("-o")
        .arg(&combined)
        .args(&objects)
        .status()
        .expect("ld を動かせない(Xcode のコマンドラインツールが要る)");
    assert!(status.success(), "ld -r が失敗した");

    // 外へ見えている名前が、上の一覧(と Objective-C のクラス)だけであることを確かめる。
    let listed = Command::new("nm")
        .args(["-g", "-U", "-j"])
        .arg(&combined)
        .output()
        .expect("nm を動かせない(Xcode のコマンドラインツールが要る)");
    assert!(listed.status.success(), "nm が失敗した");
    let unexpected: Vec<String> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !name.starts_with("_OBJC_"))
        .filter(|name| {
            !EXPORTED_SYMBOLS
                .iter()
                .any(|symbol| name.strip_prefix('_') == Some(symbol))
        })
        .map(str::to_string)
        .collect();
    assert!(
        unexpected.is_empty(),
        "組み込んだ whisper.cpp の外へ見えている名前がある: {:?}",
        &unexpected[..unexpected.len().min(20)]
    );

    cc::Build::new().object(&combined).compile("fluo_whisper");

    println!("cargo:rustc-link-lib=c++");
    for framework in ["Accelerate", "Foundation", "Metal", "MetalKit"] {
        println!("cargo:rustc-link-lib=framework={}", framework);
    }
}

/// Rust(`src/whisper.rs`)から呼ぶ関数。これ以外は、組み込んだ whisper.cpp の外へ見せない。
const EXPORTED_SYMBOLS: &[&str] = &[
    "fluo_whisper_load",
    "fluo_whisper_run",
    "fluo_whisper_segment_confidence",
    "whisper_free",
    "whisper_full_n_segments",
    "whisper_full_get_segment_text",
    "whisper_full_get_segment_no_speech_prob",
    "whisper_token_count",
    "whisper_log_set",
    "whisper_print_system_info",
];

/// Metal のシェーダーを 1 つずつ、取り込むヘッダーを展開した形にして、実行ファイルに埋め込む
/// アセンブリのファイルを作る(配布元の `ggml-metal/CMakeLists.txt` の
/// GGML_METAL_EMBED_LIBRARY と同じ手順)。作ったアセンブリのファイルの一覧を返す。
fn embed_metal_kernels(ggml: &Path, out: &Path) -> Vec<PathBuf> {
    fs::create_dir_all(out).unwrap();
    let kernels = ggml.join("ggml-metal/kernels");
    let read = |path: PathBuf| -> String {
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {}", path.display(), e))
    };
    let common_h = read(kernels.join("common.h"));
    let dequantize_h = read(kernels.join("dequantize.h"));
    let quantize_h = read(kernels.join("quantize.h"));
    let fa_common = read(kernels.join("fa_common.metal"));
    let fa_vec_common = read(kernels.join("fa_vec_common.metal"));
    let ggml_common = read(ggml.join("ggml-common.h"));
    let metal_impl = read(ggml.join("ggml-metal/ggml-metal-impl.h"));

    const INTERNAL: &[&str] = &[
        "#include \"common.h\"",
        "#include \"dequantize.h\"",
        "#include \"quantize.h\"",
        "#include \"fa_common.metal\"",
        "#include \"fa_vec_common.metal\"",
        "#pragma once",
    ];

    let mut asm_files = Vec::new();
    for kind in METAL_KERNELS {
        let source = read(kernels.join(format!("{}.metal", kind)));

        // 1. 共通のヘッダーと、このシェーダーが取り込むヘッダーを前につなぐ。
        let mut joined = common_h.clone();
        for (include, text) in [
            ("#include \"dequantize.h\"", &dequantize_h),
            ("#include \"quantize.h\"", &quantize_h),
            ("#include \"fa_common.metal\"", &fa_common),
            ("#include \"fa_vec_common.metal\"", &fa_vec_common),
        ] {
            if source.lines().any(|line| line.contains(include)) {
                push_text(&mut joined, text);
            }
        }
        push_text(&mut joined, &source);

        // 2〜4. つないだヘッダーの取り込みの行を消し、ggml-common.h と ggml-metal-impl.h を
        // 取り込みの行の位置に展開する。
        let mut embedded = String::with_capacity(joined.len() + ggml_common.len());
        for line in joined.lines() {
            if INTERNAL.iter().any(|pattern| line.contains(pattern)) {
                continue;
            }
            if line.contains("__embed_ggml-common.h__") {
                push_text(&mut embedded, &ggml_common);
            } else if line.contains("#include \"ggml-metal-impl.h\"") {
                push_text(&mut embedded, &metal_impl);
            } else {
                embedded.push_str(line);
                embedded.push('\n');
            }
        }
        let embed_path = out.join(format!("ggml-metal-embed-{}.metal", kind));
        write_if_changed(&embed_path, &embedded);

        // 5. 始まりと終わりの記号を付けて取り込むアセンブリ。
        let symbol = kind.replace('-', "_");
        let asm = format!(
            ".section __DATA,__ggml_metallib\n\
             .globl _ggml_metallib_{symbol}_start\n\
             _ggml_metallib_{symbol}_start:\n\
             .incbin \"{path}\"\n\
             .globl _ggml_metallib_{symbol}_end\n\
             _ggml_metallib_{symbol}_end:\n",
            symbol = symbol,
            path = embed_path.display()
        );
        let asm_path = out.join(format!("ggml-metal-embed-{}.s", kind));
        write_if_changed(&asm_path, &asm);
        asm_files.push(asm_path);
    }
    asm_files
}

fn push_text(target: &mut String, text: &str) {
    target.push_str(text);
    if !text.ends_with('\n') {
        target.push('\n');
    }
}

fn write_if_changed(path: &Path, contents: &str) {
    if fs::read_to_string(path)
        .map(|old| old == contents)
        .unwrap_or(false)
    {
        return;
    }
    fs::write(path, contents).unwrap();
}
