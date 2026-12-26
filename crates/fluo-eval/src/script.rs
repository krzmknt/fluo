//! 評価セットの台本。
//!
//! 台本のファイル(`eval/script.toml`)は、発話ごとに 1 つの文 `text` を持つ。文には次の
//! 3 つの印を書き込んであり、ここで 4 つの中身に読み分ける。
//!
//! - `{えー、}`: フィラー。
//! - `<3時、いや、>`: 言い直し(捨てる側の語句と言い直しの合図)。
//! - `[GitHub/ギットハブ]`: 専門用語の表記と読み。
//!
//! 読み分けた結果:
//!
//! - 話すとおりの文([`Entry::spoken`]): すべてを含む。専門用語は「GitHub(ギットハブ)」。
//! - 音声認識の正解([`Entry::asr_reference`]): すべてを含む。専門用語は表記だけ。
//! - 整形済みテキストの正解([`Entry::formatted_reference`]): フィラーと言い直しを除く。
//! - フィラーの一覧([`Entry::fillers`]): 出てきた順。同じ語が 2 回出れば 2 つ入る。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// 発話の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 日常の話し言葉。
    Daily,
    /// 専門用語入り。
    Technical,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Daily => "daily",
            Kind::Technical => "technical",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Daily => "日常の話し言葉",
            Kind::Technical => "専門用語入り",
        }
    }
}

/// 長さの目安(秒)として書ける値。
pub const LENGTHS: [u32; 4] = [5, 10, 30, 60];

/// 台本の 1 発話。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub kind: Kind,
    /// 長さの目安(秒)。
    pub length: u32,
    /// 話すとおりの文。
    pub spoken: String,
    /// 読み上げの機能に渡す文(専門用語を読みに替えたもの)。
    pub say: String,
    /// 音声認識の正解の文字列。
    pub asr_reference: String,
    /// 整形済みテキストの正解。
    pub formatted_reference: String,
    /// 含まれるフィラー。
    pub fillers: Vec<String>,
    /// 含まれる言い直しの数。
    pub restarts: usize,
}

/// 印つきの文を読み分けた結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    pub spoken: String,
    pub say: String,
    pub asr_reference: String,
    pub formatted_reference: String,
    pub fillers: Vec<String>,
    pub restarts: usize,
}

/// 印つきの文を読み分ける。
pub fn expand(text: &str) -> Result<Expanded, String> {
    let mut out = Expanded {
        spoken: String::new(),
        say: String::new(),
        asr_reference: String::new(),
        formatted_reference: String::new(),
        fillers: Vec::new(),
        restarts: 0,
    };
    let mut in_filler = false;
    let mut in_restart = false;
    let mut filler = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' if in_filler => return Err("フィラーの印 { が入れ子になっている".to_string()),
            '{' => {
                in_filler = true;
                filler.clear();
            }
            '}' if !in_filler => return Err("} に対応する { がない".to_string()),
            '}' => {
                in_filler = false;
                let word = filler
                    .trim_matches(|c: char| c.is_whitespace() || matches!(c, '、' | '。' | ','))
                    .to_string();
                if word.is_empty() {
                    return Err("フィラーの印 {} の中身が空である".to_string());
                }
                out.fillers.push(word);
            }
            '<' if in_restart => return Err("言い直しの印 < が入れ子になっている".to_string()),
            '<' if in_filler => return Err("フィラーの印の中に言い直しの印がある".to_string()),
            '<' => {
                in_restart = true;
                out.restarts += 1;
            }
            '>' if !in_restart => return Err("> に対応する < がない".to_string()),
            '>' => in_restart = false,
            '[' => {
                if in_filler {
                    return Err("フィラーの印の中に専門用語の印がある".to_string());
                }
                let mut body = String::new();
                loop {
                    match chars.next() {
                        Some(']') => break,
                        Some(c) => body.push(c),
                        None => return Err("[ に対応する ] がない".to_string()),
                    }
                }
                let (word, reading) = body
                    .rsplit_once('/')
                    .ok_or_else(|| format!("[{}] に読みがない([表記/読み] と書く)", body))?;
                if word.is_empty() || reading.is_empty() {
                    return Err(format!("[{}] の表記か読みが空である", body));
                }
                out.spoken.push_str(&format!("{}({})", word, reading));
                out.say.push_str(reading);
                out.asr_reference.push_str(word);
                if !in_restart {
                    out.formatted_reference.push_str(word);
                }
            }
            ']' => return Err("] に対応する [ がない".to_string()),
            c => {
                out.spoken.push(c);
                out.say.push(c);
                out.asr_reference.push(c);
                if in_filler {
                    filler.push(c);
                } else if !in_restart {
                    out.formatted_reference.push(c);
                }
            }
        }
    }
    if in_filler {
        return Err("{ に対応する } がない".to_string());
    }
    if in_restart {
        return Err("< に対応する > がない".to_string());
    }
    Ok(out)
}

/// 台本のファイルの中身を読む。
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let root: toml::Table = toml::from_str(text).map_err(|error| error.to_string())?;
    let items = match root.get("utterance") {
        Some(toml::Value::Array(items)) => items,
        _ => return Err("[[utterance]] がない".to_string()),
    };
    let mut entries = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let place = format!("utterance の {} 件目", index + 1);
        let table = item
            .as_table()
            .ok_or_else(|| format!("{} は [[utterance]] の形で書く", place))?;
        let text_of = |key: &str| -> Result<&str, String> {
            table
                .get(key)
                .and_then(toml::Value::as_str)
                .ok_or_else(|| format!("{} に {} がない", place, key))
        };
        let id = text_of("id")?.to_string();
        if !seen.insert(id.clone()) {
            return Err(format!("id \"{}\" が 2 回ある", id));
        }
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(format!("{} の id は英数字で書く", place));
        }
        let kind = match text_of("kind")? {
            "daily" => Kind::Daily,
            "technical" => Kind::Technical,
            other => return Err(format!("{} の kind \"{}\" は使えない", id, other)),
        };
        let length = table
            .get("length")
            .and_then(toml::Value::as_integer)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| LENGTHS.contains(value))
            .ok_or_else(|| format!("{} の length は 5、10、30、60 のどれかを書く", id))?;
        let expanded = expand(text_of("text")?).map_err(|error| format!("{}: {}", id, error))?;
        entries.push(Entry {
            id,
            kind,
            length,
            spoken: expanded.spoken,
            say: expanded.say,
            asr_reference: expanded.asr_reference,
            formatted_reference: expanded.formatted_reference,
            fillers: expanded.fillers,
            restarts: expanded.restarts,
        });
    }
    Ok(entries)
}

/// 台本のファイルを読む。
pub fn load(path: &Path) -> Result<Vec<Entry>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {}", path.display(), error))?;
    parse(&text).map_err(|error| format!("{}: {}", path.display(), error))
}

/// リポジトリの中の、台本の既定の場所。
pub fn default_script_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/script.toml")
}

/// リポジトリの中の、評価用のユーザー辞書の既定の場所。
pub fn default_dictionary_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../eval/dictionary.toml")
}

/// 台本の数え上げ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stats {
    pub total: usize,
    pub daily: usize,
    pub technical: usize,
    /// 長さの目安ごとの数。並びは [`LENGTHS`] と同じ。
    pub by_length: [usize; 4],
    pub with_fillers: usize,
    pub with_restarts: usize,
    /// 話すとおりの文の文字数(読みを除く)の合計。
    pub chars: usize,
}

pub fn stats(entries: &[Entry]) -> Stats {
    let mut by_length = [0; 4];
    for entry in entries {
        if let Some(index) = LENGTHS.iter().position(|length| *length == entry.length) {
            by_length[index] += 1;
        }
    }
    Stats {
        total: entries.len(),
        daily: entries.iter().filter(|e| e.kind == Kind::Daily).count(),
        technical: entries.iter().filter(|e| e.kind == Kind::Technical).count(),
        by_length,
        with_fillers: entries.iter().filter(|e| !e.fillers.is_empty()).count(),
        with_restarts: entries.iter().filter(|e| e.restarts > 0).count(),
        chars: entries
            .iter()
            .map(|e| e.asr_reference.chars().count())
            .sum(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_the_three_marks() {
        let expanded =
            expand("{えー、}会議は<3時、いや、>4時から[GitHub/ギットハブ]で行います。").unwrap();
        assert_eq!(
            expanded.spoken,
            "えー、会議は3時、いや、4時からGitHub(ギットハブ)で行います。"
        );
        assert_eq!(
            expanded.say,
            "えー、会議は3時、いや、4時からギットハブで行います。"
        );
        assert_eq!(
            expanded.asr_reference,
            "えー、会議は3時、いや、4時からGitHubで行います。"
        );
        assert_eq!(
            expanded.formatted_reference,
            "会議は4時からGitHubで行います。"
        );
        assert_eq!(expanded.fillers, vec!["えー".to_string()]);
        assert_eq!(expanded.restarts, 1);
    }

    #[test]
    fn a_term_inside_a_restart_is_dropped_from_the_formatted_reference() {
        let expanded = expand("<[Jest/ジェスト]、じゃなくて、>[Vitest/ヴィテスト]で書く").unwrap();
        assert_eq!(expanded.asr_reference, "Jest、じゃなくて、Vitestで書く");
        assert_eq!(expanded.formatted_reference, "Vitestで書く");
    }

    #[test]
    fn a_slash_in_a_term_stays_in_the_term() {
        let expanded = expand("[CI/CD/シーアイシーディー]").unwrap();
        assert_eq!(expanded.asr_reference, "CI/CD");
        assert_eq!(expanded.say, "シーアイシーディー");
    }

    #[test]
    fn broken_marks_are_errors() {
        for text in [
            "{えー",
            "えー}",
            "<3時",
            "3時>",
            "[GitHub]",
            "[GitHub/ギット",
            "{}",
            "{<a>}",
        ] {
            assert!(expand(text).is_err(), "{}", text);
        }
    }

    #[test]
    fn rejects_duplicate_ids_and_unknown_lengths() {
        let one = "[[utterance]]\nid = \"a\"\nkind = \"daily\"\nlength = 5\ntext = \"あ\"\n";
        assert_eq!(parse(one).unwrap().len(), 1);
        assert!(parse(&format!("{}{}", one, one)).is_err());
        assert!(parse(&one.replace("length = 5", "length = 7")).is_err());
        assert!(parse(&one.replace("daily", "other")).is_err());
    }

    /// リポジトリの台本が、決めた数と割合を満たす。
    #[test]
    fn the_script_in_the_repository_meets_the_requirements() {
        let entries = load(&default_script_path()).unwrap();
        let stats = stats(&entries);
        assert_eq!(stats.total, 100);
        assert_eq!(stats.daily, 50);
        assert_eq!(stats.technical, 50);
        // 5、10、30、60 秒前後のすべてがあり、10 秒前後と 60 秒前後は各 10 以上。
        assert!(stats.by_length.iter().all(|count| *count > 0));
        assert!(stats.by_length[1] >= 10, "10 秒前後 {}", stats.by_length[1]);
        assert!(stats.by_length[3] >= 10, "60 秒前後 {}", stats.by_length[3]);
        // フィラーは半数以上、言い直しは 3 割以上。
        assert!(
            stats.with_fillers >= 50,
            "フィラー入り {}",
            stats.with_fillers
        );
        assert!(
            stats.with_restarts >= 30,
            "言い直し入り {}",
            stats.with_restarts
        );

        let mut out_of_range = Vec::new();
        for entry in &entries {
            // 長さの目安と文字数が大きく外れない(1 秒に 5〜9 文字ほどで話すとして)。
            let chars = entry.asr_reference.chars().count() as u32;
            let (low, high) = match entry.length {
                5 => (15, 50),
                10 => (40, 100),
                30 => (130, 280),
                _ => (300, 520),
            };
            if !(low..=high).contains(&chars) {
                out_of_range.push(format!(
                    "{}: {} 秒前後に対して {} 文字",
                    entry.id, entry.length, chars
                ));
            }
            // 整形済みテキストの正解に、フィラーと言い直しの印の跡が残らない。
            assert!(!entry.formatted_reference.contains("、、"), "{}", entry.id);
            assert!(!entry.formatted_reference.starts_with('、'), "{}", entry.id);
            // 専門用語入りの発話には、専門用語の印が 1 つ以上ある(言い直しと数字だけの発話を除く)。
            if entry.kind == Kind::Technical && !["t005", "t013"].contains(&entry.id.as_str()) {
                assert!(entry.spoken.contains('('), "{}", entry.id);
            }
        }
        assert!(out_of_range.is_empty(), "{}", out_of_range.join("\n"));
    }

    /// 評価用のユーザー辞書が読めて、登録した表記がどれも台本に出る。
    #[test]
    fn the_dictionary_in_the_repository_matches_the_script() {
        let text = std::fs::read_to_string(default_dictionary_path()).unwrap();
        let dictionary = fluo_config::parse_dictionary(&text).unwrap();
        assert!(dictionary.entries.len() >= 30);
        let entries = load(&default_script_path()).unwrap();
        let all: String = entries.iter().map(|e| e.asr_reference.as_str()).collect();
        for entry in &dictionary.entries {
            assert!(all.contains(&entry.word), "台本にない語: {}", entry.word);
        }
    }
}
