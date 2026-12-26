//! 長い発話を、音声認識モデルが 1 回で読める長さ(30 秒)に収まるように分ける。
//!
//! 音声認識モデルは 30 秒までの音声を 1 回で読む。それより長い発話を whisper.cpp に任せると、
//! 蒸留した音声認識モデル(kotoba-whisper)では後ろの区間が抜け落ちることがあるので、
//! ここで分けてから 1 つずつ書き起こす。語の途中で切らないように、声の小さいところで分ける。

use std::ops::Range;

use fluo_core::Utterance;

const RATE: usize = Utterance::SAMPLE_RATE as usize;

/// これ以下の長さの発話は分けない(標本数)。29 秒。
pub const MAX_PIECE: usize = 29 * RATE;
/// 分ける位置を探し始める、区切りの先頭からの長さ(標本数)。15 秒。
const SEARCH_FROM: usize = 15 * RATE;
/// 分ける位置を探し終える、区切りの先頭からの長さ(標本数)。28 秒。
const SEARCH_TO: usize = 28 * RATE;
/// 声の大きさを測る窓の長さ(標本数)。0.3 秒。
const WINDOW: usize = RATE * 3 / 10;
/// 窓をずらす幅(標本数)。0.05 秒。
const HOP: usize = RATE / 20;

/// 発話を分ける位置を決める。返す範囲をつなぐと、発話の全体になる。
pub fn split(samples: &[f32]) -> Vec<Range<usize>> {
    let mut pieces = Vec::new();
    let mut start = 0;
    while samples.len() - start > MAX_PIECE {
        let cut = quietest(samples, start + SEARCH_FROM, start + SEARCH_TO);
        pieces.push(start..cut);
        start = cut;
    }
    if start < samples.len() || pieces.is_empty() {
        pieces.push(start..samples.len());
    }
    pieces
}

/// `from` から `to` のあいだで、声がいちばん小さい窓の中央の位置を返す。
fn quietest(samples: &[f32], from: usize, to: usize) -> usize {
    let mut best_position = from + (to - from) / 2;
    let mut best_energy = f64::INFINITY;
    let mut position = from;
    while position + WINDOW <= to {
        let energy: f64 = samples[position..position + WINDOW]
            .iter()
            .map(|&sample| f64::from(sample) * f64::from(sample))
            .sum();
        if energy < best_energy {
            best_energy = energy;
            best_position = position + WINDOW / 2;
        }
        position += HOP;
    }
    best_position
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 声の代わりの、大きさのある波。
    fn voiced(seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE as f64) as usize)
            .map(|i| ((i as f32) * 0.05).sin() * 0.3)
            .collect()
    }

    fn silent(seconds: f64) -> Vec<f32> {
        vec![0.0; (seconds * RATE as f64) as usize]
    }

    fn assert_covers(pieces: &[Range<usize>], length: usize) {
        assert_eq!(pieces.first().unwrap().start, 0);
        assert_eq!(pieces.last().unwrap().end, length);
        for pair in pieces.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
        for piece in pieces {
            assert!(piece.len() <= MAX_PIECE, "長さ {}", piece.len());
        }
    }

    #[test]
    fn short_utterances_are_not_split() {
        assert_eq!(split(&voiced(10.0)), vec![0..10 * RATE]);
        assert_eq!(split(&voiced(29.0)), vec![0..29 * RATE]);
        assert_eq!(split(&[]), vec![0..0]);
    }

    #[test]
    fn splits_at_a_pause() {
        // 20 秒の声、0.5 秒の間、25 秒の声。
        let mut samples = voiced(20.0);
        samples.extend(silent(0.5));
        samples.extend(voiced(25.0));

        let pieces = split(&samples);

        assert_eq!(pieces.len(), 2);
        assert_covers(&pieces, samples.len());
        let cut = pieces[0].end;
        assert!(
            cut >= 20 * RATE && cut <= 20 * RATE + RATE / 2,
            "分けた位置 {} 秒",
            cut as f64 / RATE as f64
        );
    }

    #[test]
    fn splits_a_long_utterance_without_pauses_into_bounded_pieces() {
        let samples = voiced(100.0);
        let pieces = split(&samples);
        assert!(pieces.len() >= 4);
        assert_covers(&pieces, samples.len());
        for piece in &pieces[..pieces.len() - 1] {
            assert!(piece.len() >= SEARCH_FROM);
        }
    }

    #[test]
    fn a_five_minute_utterance_is_covered() {
        let mut samples = Vec::new();
        for _ in 0..40 {
            samples.extend(voiced(7.0));
            samples.extend(silent(0.5));
        }
        let pieces = split(&samples);
        assert_covers(&pieces, samples.len());
    }
}
