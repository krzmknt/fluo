//! 信号の処理。モノラルへのまとめ、標本化周波数の変換、無音の切り落とし。
//!
//! どれもマイクを使わない関数で、合成した信号でテストする。

use std::time::Duration;

use fluo_core::{Component, ErrorKind, LayerError, Recording, Utterance};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

/// 無音の切り落としの決まり。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrimOptions {
    /// これ未満の大きさ(区切りごとの実効値)を無音とみなす。-50 dBFS。
    pub threshold: f32,
    /// 大きさを測る区切りの長さ。
    pub frame: Duration,
    /// 声とみなすのに要る、無音でない区切りの連続の数。打鍵の音のような短い音を声としない。
    pub min_run: usize,
    /// 声の前後に残す長さ。語頭と語尾の弱い音を落とさないため。
    pub padding: Duration,
    /// 声の区間がこれ未満なら「発話なし」とする。
    pub min_speech: Duration,
}

impl Default for TrimOptions {
    fn default() -> Self {
        TrimOptions {
            threshold: 0.003_16,
            frame: Duration::from_millis(20),
            min_run: 3,
            padding: Duration::from_millis(200),
            min_speech: Duration::from_millis(150),
        }
    }
}

/// チャンネルが交互に並んだ標本を、チャンネルの平均でモノラルにして `out` へ足す。
/// 半端な標本(チャンネル数で割り切れない末尾)は捨てる。
pub fn downmix_into(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    match channels {
        0 => {}
        1 => out.extend_from_slice(interleaved),
        _ => out.extend(
            interleaved
                .chunks_exact(channels)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32),
        ),
    }
}

/// モノラルの標本を `from_rate` から 16 kHz へ変換する。
pub fn resample_to_16k(samples: &[f32], from_rate: u32) -> Result<Vec<f32>, LayerError> {
    let to_rate = Utterance::SAMPLE_RATE;
    if from_rate == to_rate || samples.is_empty() {
        return Ok(samples.to_vec());
    }
    if from_rate == 0 {
        return Err(internal("The microphone reported a sample rate of 0"));
    }
    let mut resampler = Fft::<f32>::new(
        from_rate as usize,
        to_rate as usize,
        1024,
        1,
        FixedSync::Both,
    )
    .map_err(|error| {
        internal(format!(
            "Could not set up sample rate conversion: {}",
            error
        ))
    })?;
    let input = InterleavedSlice::new(samples, 1, samples.len()).map_err(|error| {
        internal(format!(
            "Could not feed audio to sample rate conversion: {}",
            error
        ))
    })?;
    let output = resampler
        .process_all(&input, samples.len(), None)
        .map_err(|error| internal(format!("Sample rate conversion failed: {}", error)))?;
    Ok(output.take_data())
}

/// 16 kHz・モノラルの標本から前後の無音を切り落とす。
/// 全体が無音、または声の区間が短すぎるときは「発話なし」を返す。
pub fn trim_silence(samples: &[f32], options: &TrimOptions) -> Recording {
    let rate = Utterance::SAMPLE_RATE as f64;
    let frame_len = ((options.frame.as_secs_f64() * rate) as usize).max(1);
    let min_run = options.min_run.max(1);

    let voiced: Vec<bool> = samples
        .chunks(frame_len)
        .map(|frame| level(frame) >= options.threshold)
        .collect();

    // 無音でない区切りが min_run 個以上つづく所だけを声とし、最初の声の頭と最後の声の尾を取る。
    let mut first = None;
    let mut last = None;
    let mut run_start = 0;
    for index in 0..=voiced.len() {
        if index < voiced.len() && voiced[index] {
            continue;
        }
        if index - run_start >= min_run {
            first.get_or_insert(run_start);
            last = Some(index);
        }
        run_start = index + 1;
    }
    let (Some(first), Some(last)) = (first, last) else {
        return Recording::NoSpeech;
    };

    let speech_start = first * frame_len;
    let speech_end = (last * frame_len).min(samples.len());
    let min_speech = (options.min_speech.as_secs_f64() * rate) as usize;
    if speech_end - speech_start < min_speech {
        return Recording::NoSpeech;
    }

    let padding = (options.padding.as_secs_f64() * rate) as usize;
    let start = speech_start.saturating_sub(padding);
    let end = (speech_end + padding).min(samples.len());
    Recording::Speech(Utterance::new(samples[start..end].to_vec()))
}

/// 区切りの大きさ。平均を引いた実効値(マイクの直流のずれを音とみなさないため)。
fn level(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let count = frame.len() as f32;
    let mean = frame.iter().sum::<f32>() / count;
    let power = frame.iter().map(|s| (s - mean) * (s - mean)).sum::<f32>() / count;
    power.sqrt()
}

fn internal(message: impl Into<String>) -> LayerError {
    LayerError::new(Component::Record, ErrorKind::Internal, message)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::f32::consts::TAU;

    /// 正弦波。
    pub(crate) fn sine(freq: f32, rate: u32, seconds: f32, amplitude: f32) -> Vec<f32> {
        let count = (rate as f32 * seconds) as usize;
        (0..count)
            .map(|n| amplitude * (TAU * freq * n as f32 / rate as f32).sin())
            .collect()
    }

    /// ある周波数の成分の振幅(標本の列全体で測る)。
    fn amplitude_at(samples: &[f32], freq: f32, rate: u32) -> f32 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (n, sample) in samples.iter().enumerate() {
            let phase = f64::from(TAU) * f64::from(freq) * n as f64 / f64::from(rate);
            re += f64::from(*sample) * phase.cos();
            im += f64::from(*sample) * phase.sin();
        }
        (2.0 * (re * re + im * im).sqrt() / samples.len() as f64) as f32
    }

    fn speech(recording: Recording) -> Utterance {
        match recording {
            Recording::Speech(utterance) => utterance,
            Recording::NoSpeech => panic!("発話なしが返った"),
        }
    }

    #[test]
    fn downmix_averages_channels() {
        let mut out = vec![9.0];
        downmix_into(&[1.0, 0.0, 0.5, -0.5, 0.2, 0.4, 0.7], 2, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], 9.0);
        assert!((out[1] - 0.5).abs() < 1e-6);
        assert!(out[2].abs() < 1e-6);
        assert!((out[3] - 0.3).abs() < 1e-6);
    }

    #[test]
    fn downmix_keeps_mono_and_ignores_zero_channels() {
        let mut out = Vec::new();
        downmix_into(&[0.1, 0.2], 1, &mut out);
        downmix_into(&[0.3, 0.4], 0, &mut out);
        assert_eq!(out, vec![0.1, 0.2]);
    }

    #[test]
    fn stereo_48k_becomes_mono_16k() {
        // 左だけに 440 Hz を置いた 2 チャンネル、48 kHz、2 秒。
        let left = sine(440.0, 48_000, 2.0, 0.8);
        let interleaved: Vec<f32> = left.iter().flat_map(|s| [*s, 0.0]).collect();
        let mut mono = Vec::new();
        downmix_into(&interleaved, 2, &mut mono);
        assert_eq!(mono.len(), 96_000);

        let out = resample_to_16k(&mono, 48_000).unwrap();
        assert!((out.len() as i64 - 32_000).abs() <= 2, "長さ {}", out.len());
        // 440 Hz が、左右の平均の振幅 0.4 で残る。
        let amplitude = amplitude_at(&out[1600..30_400], 440.0, 16_000);
        assert!((amplitude - 0.4).abs() < 0.02, "振幅 {}", amplitude);
        // ほかの周波数には移っていない。
        assert!(amplitude_at(&out[1600..30_400], 1320.0, 16_000) < 0.01);
    }

    #[test]
    fn rate_44100_becomes_16k() {
        let input = sine(1000.0, 44_100, 1.0, 0.5);
        let out = resample_to_16k(&input, 44_100).unwrap();
        assert!((out.len() as i64 - 16_000).abs() <= 2, "長さ {}", out.len());
        let amplitude = amplitude_at(&out[1600..14_400], 1000.0, 16_000);
        assert!((amplitude - 0.5).abs() < 0.02, "振幅 {}", amplitude);
    }

    #[test]
    fn tone_above_new_nyquist_is_removed() {
        // 12 kHz は 16 kHz では表せない。折り返し(4 kHz)として残ってはならない。
        let input = sine(12_000.0, 48_000, 1.0, 0.8);
        let out = resample_to_16k(&input, 48_000).unwrap();
        let body = &out[1600..14_400];
        assert!(amplitude_at(body, 4000.0, 16_000) < 0.01);
        assert!(level(body) < 0.01);
    }

    #[test]
    fn rate_16k_is_passed_through() {
        let input = sine(300.0, 16_000, 0.5, 0.5);
        assert_eq!(resample_to_16k(&input, 16_000).unwrap(), input);
        assert!(resample_to_16k(&[], 48_000).unwrap().is_empty());
    }

    #[test]
    fn leading_and_trailing_silence_is_trimmed() {
        // 無音 1 秒、声の代わりの音 1 秒、無音 1.5 秒。
        let mut input = vec![0.0; 16_000];
        input.extend(sine(300.0, 16_000, 1.0, 0.3));
        input.extend(vec![0.0; 24_000]);

        let options = TrimOptions::default();
        let utterance = speech(trim_silence(&input, &options));
        // 音の 1 秒と、前後に残す 0.2 秒ずつ。区切り(20 ミリ秒)の分だけずれうる。
        let expected = 16_000 + 2 * 3200;
        let length = utterance.samples().len() as i64;
        assert!((length - expected).abs() <= 2 * 320, "長さ {}", length);
        // 切り出した先頭は無音、0.2 秒あとは音。
        assert!(level(&utterance.samples()[..2880]) < 0.001);
        assert!(level(&utterance.samples()[3520..6400]) > 0.1);
    }

    #[test]
    fn padding_does_not_run_past_the_ends() {
        let input = sine(300.0, 16_000, 0.5, 0.3);
        let utterance = speech(trim_silence(&input, &TrimOptions::default()));
        assert_eq!(utterance.samples().len(), input.len());
    }

    #[test]
    fn silence_is_no_speech() {
        let options = TrimOptions::default();
        assert_eq!(trim_silence(&[], &options), Recording::NoSpeech);
        assert_eq!(
            trim_silence(&vec![0.0; 32_000], &options),
            Recording::NoSpeech
        );
        // しきいより小さい音(-66 dBFS)と、直流のずれだけの入力も無音とする。
        let quiet = sine(300.0, 16_000, 2.0, 0.0007);
        assert_eq!(trim_silence(&quiet, &options), Recording::NoSpeech);
        assert_eq!(
            trim_silence(&vec![0.2; 32_000], &options),
            Recording::NoSpeech
        );
    }

    #[test]
    fn too_short_sound_is_no_speech() {
        let options = TrimOptions::default();
        // 40 ミリ秒の音(打鍵の音の長さ)。
        let mut click = vec![0.0; 8000];
        click.extend(sine(1000.0, 16_000, 0.04, 0.5));
        click.extend(vec![0.0; 8000]);
        assert_eq!(trim_silence(&click, &options), Recording::NoSpeech);
        // 100 ミリ秒の音。声とみなす連続はあるが、短すぎる。
        let mut short = vec![0.0; 8000];
        short.extend(sine(300.0, 16_000, 0.1, 0.5));
        short.extend(vec![0.0; 8000]);
        assert_eq!(trim_silence(&short, &options), Recording::NoSpeech);
    }

    #[test]
    fn click_before_speech_is_cut_off() {
        // 打鍵の音(40 ミリ秒)、無音 1 秒、音 1 秒。
        let mut input = sine(1000.0, 16_000, 0.04, 0.5);
        input.extend(vec![0.0; 16_000]);
        input.extend(sine(300.0, 16_000, 1.0, 0.3));
        let utterance = speech(trim_silence(&input, &TrimOptions::default()));
        let length = utterance.samples().len() as i64;
        assert!(
            (length - (16_000 + 3200)).abs() <= 2 * 320,
            "長さ {}",
            length
        );
    }

    #[test]
    fn pause_inside_speech_is_kept() {
        let mut input = sine(300.0, 16_000, 0.5, 0.3);
        input.extend(vec![0.0; 16_000]);
        input.extend(sine(300.0, 16_000, 0.5, 0.3));
        let utterance = speech(trim_silence(&input, &TrimOptions::default()));
        assert_eq!(utterance.samples().len(), input.len());
    }
}
