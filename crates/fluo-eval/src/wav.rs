//! 発話のファイル。16 kHz、モノラル、16 ビットの WAV。

use std::path::Path;

use fluo_core::Utterance;

/// 発話を WAV ファイルに書く。書きかけのファイルが残らないよう、別の名前に書いてから置き換える。
pub fn write(path: &Path, utterance: &Utterance) -> Result<(), String> {
    let samples = utterance.samples();
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // モノラル
    bytes.extend_from_slice(&Utterance::SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(Utterance::SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    let temporary = path.with_extension("wav.part");
    std::fs::write(&temporary, &bytes)
        .and_then(|()| std::fs::rename(&temporary, path))
        .map_err(|error| format!("{}: {}", path.display(), error))
}

/// WAV ファイルを発話として読む。
pub fn read(path: &Path) -> Result<Utterance, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let bad = |what: &str| format!("{}: {}", path.display(), what);
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(bad("WAV ファイルでない"));
    }
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);

    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut position = 12;
    while position + 8 <= bytes.len() {
        let id = &bytes[position..position + 4];
        let size = u32_at(position + 4) as usize;
        let body = position + 8;
        let end = body.saturating_add(size).min(bytes.len());
        if id == b"fmt " && size >= 16 && body + 16 <= bytes.len() {
            format = Some((
                u16_at(body),
                u16_at(body + 2),
                u32_at(body + 4),
                u16_at(body + 14),
            ));
        } else if id == b"data" {
            let (kind, channels, rate, bits) = format.ok_or_else(|| bad("fmt がない"))?;
            if kind != 1 || channels != 1 || rate != Utterance::SAMPLE_RATE || bits != 16 {
                return Err(bad(&format!(
                    "16 kHz・モノラル・16 ビットでない(形式 {}、{} チャンネル、{} Hz、{} ビット)",
                    kind, channels, rate, bits
                )));
            }
            return Ok(Utterance::new(
                bytes[body..end]
                    .chunks_exact(2)
                    .map(|pair| f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0)
                    .collect(),
            ));
        }
        position = body.saturating_add(size).saturating_add(size & 1);
    }
    Err(bad("data がない"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let samples: Vec<f32> = (0..1600).map(|i| ((i as f32) * 0.05).sin() * 0.5).collect();
        write(&path, &Utterance::new(samples.clone())).unwrap();
        let back = read(&path).unwrap();
        assert_eq!(back.samples().len(), samples.len());
        for (a, b) in samples.iter().zip(back.samples()) {
            assert!((a - b).abs() < 1.0 / 16_000.0);
        }
        assert!(!path.with_extension("wav.part").exists());
    }

    #[test]
    fn rejects_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        std::fs::write(&path, b"not a wav file").unwrap();
        assert!(read(&path).is_err());
        assert!(read(&dir.path().join("missing.wav")).is_err());
    }
}
