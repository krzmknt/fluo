//! 道具の確認のために、macOS の読み上げの機能で台本の一部を合成する。
//!
//! 合成した音声は、人の声の代わりにはならない。計測の道具が通しで動くことを確かめるために
//! だけ使い、ここで出た値を評価の結果にしない。

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::script::{Entry, Kind, LENGTHS};

/// 合成の指定。
#[derive(Debug, Clone)]
pub struct SynthOptions {
    /// 合成した発話を書くディレクトリ。
    pub out: PathBuf,
    /// 合成する発話の id。`None` は、種類と長さの組ごとに先頭から `per_group` 件。
    pub ids: Option<Vec<String>>,
    /// 種類と長さの組ごとの件数。
    pub per_group: usize,
    /// 読み上げの声。
    pub voice: String,
}

/// 合成する発話を選ぶ。
pub fn select<'a>(entries: &'a [Entry], options: &SynthOptions) -> Result<Vec<&'a Entry>, String> {
    if let Some(ids) = &options.ids {
        return ids
            .iter()
            .map(|id| {
                entries
                    .iter()
                    .find(|entry| &entry.id == id)
                    .ok_or_else(|| format!("台本にない id: {}", id))
            })
            .collect();
    }
    let mut selected = Vec::new();
    for kind in [Kind::Daily, Kind::Technical] {
        for length in LENGTHS {
            selected.extend(
                entries
                    .iter()
                    .filter(|entry| entry.kind == kind && entry.length == length)
                    .take(options.per_group),
            );
        }
    }
    Ok(selected)
}

/// 選んだ発話を合成して、`<id>.wav` に書く。
pub fn run(entries: &[Entry], options: &SynthOptions) -> Result<(), String> {
    std::fs::create_dir_all(&options.out)
        .map_err(|error| format!("{}: {}", options.out.display(), error))?;
    let selected = select(entries, options)?;
    for entry in &selected {
        let aiff = options.out.join(format!("{}.aiff", entry.id));
        let wav = options.out.join(format!("{}.wav", entry.id));
        command(
            Command::new("/usr/bin/say")
                .arg("-v")
                .arg(&options.voice)
                .arg("-o")
                .arg(&aiff)
                .arg(&entry.say),
        )?;
        command(
            Command::new("/usr/bin/afconvert")
                .args(["-f", "WAVE", "-d", "LEI16@16000", "-c", "1"])
                .arg(&aiff)
                .arg(&wav),
        )?;
        let _ = std::fs::remove_file(&aiff);
        let seconds = crate::wav::read(&wav)?.duration().as_secs_f64();
        println!("{}({} 秒前後): {:.1} 秒", entry.id, entry.length, seconds);
    }
    println!(
        "合成した発話 {} 件: {}",
        selected.len(),
        display(&options.out)
    );
    Ok(())
}

fn display(path: &Path) -> String {
    path.display().to_string()
}

fn command(command: &mut Command) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|e| format!("{:?} を動かせない: {}", command.get_program(), e))?;
    if !output.status.success() {
        return Err(format!(
            "{:?} が失敗した: {}",
            command.get_program(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script;

    #[test]
    fn default_selection_covers_every_kind_and_length() {
        let entries = script::load(&script::default_script_path()).unwrap();
        let options = SynthOptions {
            out: PathBuf::from("unused"),
            ids: None,
            per_group: 2,
            voice: "Kyoko".to_string(),
        };
        let selected = select(&entries, &options).unwrap();
        assert_eq!(selected.len(), 16);
        for length in LENGTHS {
            assert_eq!(selected.iter().filter(|e| e.length == length).count(), 4);
        }
        let by_id = SynthOptions {
            ids: Some(vec!["t043".to_string()]),
            ..options
        };
        assert_eq!(select(&entries, &by_id).unwrap()[0].id, "t043");
    }
}
