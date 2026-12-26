//! csv の読み書き。値にコンマ、引用符、改行があれば引用符で囲む。

use std::path::Path;

/// 1 行を csv の形にする(行末の改行は付けない)。
pub fn line(fields: &[String]) -> String {
    fields
        .iter()
        .map(|field| {
            if field.contains([',', '"', '\n', '\r']) {
                format!("\"{}\"", field.replace('"', "\"\""))
            } else {
                field.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// 見出しと行を csv のファイルに書く。
pub fn write(path: &Path, header: &[&str], rows: &[Vec<String>]) -> Result<(), String> {
    let mut text = String::new();
    text.push_str(&header.join(","));
    text.push('\n');
    for row in rows {
        text.push_str(&line(row));
        text.push('\n');
    }
    std::fs::write(path, text).map_err(|error| format!("{}: {}", path.display(), error))
}

/// csv の中身を行の並びにする。
pub fn parse(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// csv のファイルを読む。1 行目は見出し。
pub fn read(path: &Path) -> Result<Vec<Vec<String>>, String> {
    std::fs::read_to_string(path)
        .map(|text| parse(&text))
        .map_err(|error| format!("{}: {}", path.display(), error))
}

/// 小数を csv に書く形にする。
pub fn number(value: f64, digits: usize) -> String {
    format!("{:.*}", digits, value)
}

/// あれば小数を、なければ空を書く。
pub fn optional(value: Option<f64>, digits: usize) -> String {
    value.map(|value| number(value, digits)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_only_when_needed_and_reads_back() {
        let row = vec![
            "d001".to_string(),
            "a,b".to_string(),
            "言った「\"はい\"」".to_string(),
            "1 行目\n2 行目".to_string(),
            String::new(),
        ];
        let text = format!("id,a,b,c,d\n{}\n", line(&row));
        assert!(text.contains("d001,\"a,b\",\"言った「\"\"はい\"\"」\","));
        let rows = parse(&text);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1], row);
    }
}
