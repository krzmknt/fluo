//! 録音の補助。台本を 1 発話ずつ表示し、録音の層で録音して、発話ごとのファイルに保存する。
//!
//! - 保存先は、録音した発話の置き場所の `<id>.wav`(16 kHz、モノラル、16 ビット)。
//! - 途中からの再開: すでにファイルのある発話は飛ばす。やめたところから続きになる。
//! - 録り直し: 録った直後に `r` で録り直す。後からは `--redo <id>` で指した発話だけを録り直す。
//! - 録音の層をそのまま使うので、常駐アプリと同じく、前後の無音は切り落とされる。

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use fluo_core::{Permission, Recorder, Recording};

use crate::script::Entry;
use crate::wav;

/// 録音の補助の指定。
#[derive(Debug, Clone)]
pub struct RecordOptions {
    /// 録音した発話の置き場所。
    pub recordings: PathBuf,
    /// 録り直す発話の id。ファイルがあっても録る。
    pub redo: Vec<String>,
    /// この id から始める。それより前の発話は飛ばす。
    pub from: Option<String>,
}

/// これから録る発話を、台本の順に選ぶ。
pub fn pending<'a>(
    entries: &'a [Entry],
    options: &RecordOptions,
) -> Result<Vec<&'a Entry>, String> {
    for id in options.redo.iter().chain(options.from.iter()) {
        if !entries.iter().any(|entry| &entry.id == id) {
            return Err(format!("台本にない id: {}", id));
        }
    }
    let start = match &options.from {
        Some(id) => entries
            .iter()
            .position(|entry| &entry.id == id)
            .unwrap_or(0),
        None => 0,
    };
    Ok(entries[start..]
        .iter()
        .filter(|entry| {
            options.redo.contains(&entry.id) || !file_of(&options.recordings, entry).is_file()
        })
        .collect())
}

/// 発話のファイルの場所。
pub fn file_of(recordings: &Path, entry: &Entry) -> PathBuf {
    recordings.join(format!("{}.wav", entry.id))
}

/// 録った直後の答え。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Next,
    Redo,
    Play,
    Quit,
}

fn read_line(input: &mut dyn BufRead) -> Option<String> {
    let mut line = String::new();
    match input.read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line.trim().to_lowercase()),
    }
}

/// 台本を 1 発話ずつ表示して録音する。
pub fn run(entries: &[Entry], options: &RecordOptions) -> Result<(), String> {
    std::fs::create_dir_all(&options.recordings)
        .map_err(|error| format!("{}: {}", options.recordings.display(), error))?;
    let todo = pending(entries, options)?;
    let done = entries
        .iter()
        .filter(|entry| file_of(&options.recordings, entry).is_file())
        .count();
    println!("録音した発話の置き場所: {}", options.recordings.display());
    println!(
        "台本 {} 発話のうち、録音済み {}、これから録る {}。",
        entries.len(),
        done,
        todo.len()
    );
    if todo.is_empty() {
        println!("録る発話がない。録り直すときは --redo <id> を付ける。");
        return Ok(());
    }

    let mut recorder = fluo_record::create();
    wait_for_permission(recorder.as_mut())?;
    println!();
    println!(
        "表示された文を、ふだん話す速さで、書いてあるとおりに読む(「えー」や言い直しも読む)。"
    );
    println!("かっこの中は読み方で、声に出すのは 1 回だけ(「GitHub(ギットハブ)」は「ギットハブ」と読む)。");

    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    for (index, entry) in todo.iter().enumerate() {
        println!();
        println!(
            "──── {}/{}  {}({}、{} 秒前後)────",
            index + 1,
            todo.len(),
            entry.id,
            entry.kind.label(),
            entry.length
        );
        println!();
        println!("{}", entry.spoken);
        println!();
        loop {
            print!("Enter で録音を始める(s: この発話を飛ばす、q: やめる)> ");
            let _ = std::io::stdout().flush();
            match read_line(&mut input).as_deref() {
                None | Some("q") => return finish(entries, options),
                Some("s") => break,
                Some(_) => {}
            }
            if let Err(error) = recorder.start() {
                println!("録音を始められない: {}", error);
                continue;
            }
            let started = Instant::now();
            print!("● 録音中。読み終えたら Enter > ");
            let _ = std::io::stdout().flush();
            let line = read_line(&mut input);
            let recording = recorder.stop();
            if line.is_none() {
                return finish(entries, options);
            }
            let utterance = match recording {
                Ok(Recording::Speech(utterance)) => utterance,
                Ok(Recording::NoSpeech) => {
                    println!("声が入っていない(発話なし)。マイクを確かめて、もう一度録る。");
                    continue;
                }
                Err(error) => {
                    println!("録音に失敗した: {}。もう一度録る。", error);
                    continue;
                }
            };
            let path = file_of(&options.recordings, entry);
            wav::write(&path, &utterance)?;
            println!(
                "保存した: {}(発話 {:.1} 秒、録音 {:.1} 秒)",
                path.display(),
                utterance.duration().as_secs_f64(),
                started.elapsed().as_secs_f64()
            );
            match ask_after(&mut input, &path) {
                Answer::Next => break,
                Answer::Redo => continue,
                Answer::Quit => return finish(entries, options),
                Answer::Play => unreachable!("再生は ask_after の中で済ませる"),
            }
        }
    }
    finish(entries, options)
}

/// 録った直後に、次へ進むか、録り直すか、聞き直すかを尋ねる。
fn ask_after(input: &mut dyn BufRead, path: &Path) -> Answer {
    loop {
        print!("Enter で次へ(r: 録り直す、p: 聞き直す、q: やめる)> ");
        let _ = std::io::stdout().flush();
        let answer = match read_line(input).as_deref() {
            None | Some("q") => Answer::Quit,
            Some("r") => Answer::Redo,
            Some("p") => Answer::Play,
            Some(_) => Answer::Next,
        };
        if answer != Answer::Play {
            return answer;
        }
        if let Err(error) = Command::new("/usr/bin/afplay").arg(path).status() {
            println!("再生できない: {}", error);
        }
    }
}

fn finish(entries: &[Entry], options: &RecordOptions) -> Result<(), String> {
    let recorded = entries
        .iter()
        .filter(|entry| file_of(&options.recordings, entry).is_file())
        .count();
    println!();
    println!(
        "録音済み {}/{}。続きは、同じコマンドをもう一度動かす。",
        recorded,
        entries.len()
    );
    Ok(())
}

/// マイク権限が未確認なら、OS の確認の窓を出して答えを待つ。
fn wait_for_permission(recorder: &mut dyn Recorder) -> Result<(), String> {
    if recorder.permission() == Permission::Undetermined {
        println!("マイク権限の確認の窓が出る。許可する。");
        // 録音の層が OS の確認の窓を出し、エラーを返す。
        if recorder.start().is_ok() {
            recorder.cancel();
        }
        let asked = Instant::now();
        while recorder.permission() == Permission::Undetermined
            && asked.elapsed() < Duration::from_secs(120)
        {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    match recorder.permission() {
        Permission::Granted => Ok(()),
        _ => Err(
            "マイク権限がない。システム設定の「プライバシーとセキュリティ」の「マイク」で、このコマンドを動かしているアプリ(ターミナルなど)を許可する"
                .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script;
    use fluo_core::Utterance;

    fn entries() -> Vec<Entry> {
        let one = |id: &str| {
            format!(
                "[[utterance]]\nid = \"{}\"\nkind = \"daily\"\nlength = 5\ntext = \"あ\"\n",
                id
            )
        };
        script::parse(&["a1", "a2", "a3", "a4"].map(one).concat()).unwrap()
    }

    fn ids(list: &[&Entry]) -> Vec<String> {
        list.iter().map(|entry| entry.id.clone()).collect()
    }

    #[test]
    fn resumes_after_the_recorded_utterances() {
        let dir = tempfile::tempdir().unwrap();
        let entries = entries();
        let mut options = RecordOptions {
            recordings: dir.path().to_path_buf(),
            redo: Vec::new(),
            from: None,
        };
        assert_eq!(
            ids(&pending(&entries, &options).unwrap()),
            ["a1", "a2", "a3", "a4"]
        );

        // a1 と a3 を録り終えた。続きは a2 と a4。
        for index in [0, 2] {
            let path = file_of(&options.recordings, &entries[index]);
            wav::write(&path, &Utterance::new(vec![0.1; 160])).unwrap();
        }
        assert_eq!(ids(&pending(&entries, &options).unwrap()), ["a2", "a4"]);

        // 録り直しに指した発話は、ファイルがあっても録る。
        options.redo = vec!["a1".to_string()];
        assert_eq!(
            ids(&pending(&entries, &options).unwrap()),
            ["a1", "a2", "a4"]
        );

        // 途中の id から始める。
        options.from = Some("a3".to_string());
        assert_eq!(ids(&pending(&entries, &options).unwrap()), ["a4"]);

        options.redo = vec!["zz".to_string()];
        assert!(pending(&entries, &options).is_err());
    }
}
