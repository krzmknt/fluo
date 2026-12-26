//! 意味改変の検査。ローカル実行とクラウド実行が共通に使う。
//!
//! 言語モデルの出力を、入力(規則整形を終えた文字列)と文字の並びで比べ、差が大きければ捨てる。
//! 言語モデルを使わない、決まった計算である。しきい値は設定にせず、この中の定数で決め打ちにする。
//!
//! 比べる前に、どちらの文字列も [`normalize`] でならす(空白と句読点を除き、全角の英数字を
//! 半角に、英字を小文字に、カタカナをひらがなにそろえる)。句読点の補い、空白の出し入れ、
//! 英数字の幅の統一は、整形として期待する変化なので、差に数えない。
//!
//! ならした 2 つの文字列の最長共通部分列を求め、次の量を出す。
//!
//! - 足された文字: 出力のうち、入力と対応しない文字。その数と、連続した最長の長さ。
//! - 落ちた文字: 入力のうち、出力と対応しない文字。その数と、連続した最長の長さ。
//!
//! 捨てる条件は [`check`] の説明にある。

use fluo_core::UserDictionary;

/// 足された文字の数の上限: 出力の文字数に対する割合。
///
/// 整形で足されてよい文字は、かなと漢字の書き換え(「ください」と「下さい」)、数字の書き方、
/// 助詞の補いくらいで、出力の 1 割に届かない。質問への回答や内容の追加は、短い発話でも
/// 3 割を超える。そのあいだの 2 割に置く。
pub const MAX_ADDED_RATIO: f64 = 0.20;
/// 足された文字の数の上限に加える、文字数によらないゆとり。
/// 10 文字に満たない発話でも、1〜2 文字の表記の直しを通すためである。
pub const ADDED_SLACK: usize = 2;
/// 足された文字が連続してよい長さの上限。
///
/// 前置き(「以下が整形した文章です」は 11 文字)や後書きは、長い発話では割合が小さくなって
/// 上の割合をすり抜けるので、連続の長さで捕まえる。表記の直しで連続して足される文字は、
/// 数字の書き換え(「にせんにじゅうろくねん」を「2026年」)でも 5 文字までに収まる。
pub const MAX_ADDED_RUN: usize = 7;
/// 落ちた文字の数の上限: 入力の文字数に対する割合。
///
/// 言い直しとフィラーを除いて落ちる文字は、実際の言語モデルで試した例文では、多くても入力の
/// 3 割ほどだった。命令の文を落として残りを言い換えた出力(「以下を要約して」に従いかけた
/// もの)は 4 割を超えた。そのあいだの 3 割 5 分に置く。短い発話の言い直し(「明日じゃなくて
/// 明後日の会議」は 13 文字のうち 7 文字が落ちる)は、下のゆとりで通す。
pub const MAX_DROPPED_RATIO: f64 = 0.35;
/// 落ちた文字の数の上限に加える、文字数によらないゆとり。
pub const DROPPED_SLACK: usize = 3;
/// 落ちた文字が連続してよい長さの上限。
///
/// 1 つの言い直しで捨てられる語句は、長くても 20 文字ほどである。文が 1 つ丸ごと落ちると、
/// それより長く連続して落ちる。長い発話では文 1 つの脱落が割合に表れないので、
/// 連続の長さで捕まえる。
pub const MAX_DROPPED_RUN: usize = 24;
/// 段落と箇条書きに分けてよい発話の長さの下限(ならした後の文字数)。
///
/// 15 秒ほどの発話にあたる。これより短い発話は、文が 2〜3 個で、分けても読みやすくならない
/// ので、今までどおり改行のない 1 行にする。
pub const LAYOUT_MIN_CHARS: usize = 100;

/// 発話を段落と箇条書きに分けてよいか。発話の全体(まとまりに分ける前)の長さで決める。
pub fn allows_layout(text: &str) -> bool {
    normalize(text).len() >= LAYOUT_MIN_CHARS
}

/// 箇条書きの行の頭。これ以外の書式(見出し、番号、引用、表、太字、コード)は使わせない。
pub const BULLET: &str = "- ";

/// 入れ子の箇条書きの行の頭(空白 2 つの字下げ)。入れ子は 1 段までとする。
pub const NESTED_BULLET: &str = "  - ";

/// 長い発話の出力の行が、段落、「- 」の箇条書き、その下の「  - 」の入れ子(1 段まで)だけか。
///
/// 字下げした行は、箇条書きの行(入れ子を含む)のすぐ下にある「  - 」の行だけを通す。
/// ほかの字下げ(2 段以上の入れ子、字下げした文、コード)と [`markup_line`] の行は通さない。
pub fn layout_lines_allowed(output: &str) -> bool {
    let mut previous_is_bullet = false;
    for line in output.lines() {
        if markup_line(line) {
            return false;
        }
        if line.starts_with(char::is_whitespace) {
            let nested = line.starts_with(NESTED_BULLET)
                && !line[NESTED_BULLET.len()..].starts_with(char::is_whitespace);
            if !nested || !previous_is_bullet {
                return false;
            }
        }
        let trimmed = line.trim_start();
        previous_is_bullet = trimmed.starts_with(BULLET);
        // 二重の記号(「- - 項目」)は、前に整えた箇条書きに記号を重ねた出力である。
        if previous_is_bullet && trimmed[BULLET.len()..].trim_start().starts_with('-') {
            return false;
        }
    }
    true
}

/// 検査で捨てた理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// 出力が空。
    Empty,
    /// 足された文字が多い(内容の追加、質問への回答)。
    TooMuchAdded,
    /// 足された文字が長く連続している(前置き、後書き、説明)。
    LongAddedRun,
    /// 落ちた文字が多い(要約、内容の脱落)。
    TooMuchDropped,
    /// 落ちた文字が長く連続している(文の脱落)。
    LongDroppedRun,
    /// 短い発話なのに、入力にない改行が出力にある(箇条書き、コード、段落に書き換えた)。
    LineBreakAdded,
    /// 段落と「- 」の箇条書き以外の書式が出力にある(見出し、番号、引用、表、太字、コード)。
    MarkupAdded,
    /// 入力が質問の形なのに、出力が質問の形でない(質問への回答)。
    QuestionLost,
    /// 入力にない数字が出力にある(数の書き換え)。
    NumberChanged,
    /// 言い直した後の語句が出力にない(言い直す前の側を残した)。
    CorrectionLost,
    /// ユーザー辞書の表記が出力から消えた。
    DictionaryWordLost,
}

impl RejectReason {
    /// ログとエラーの文に書く名前。発話の内容を含まない。
    pub fn as_str(self) -> &'static str {
        match self {
            RejectReason::Empty => "empty",
            RejectReason::TooMuchAdded => "too_much_added",
            RejectReason::LongAddedRun => "long_added_run",
            RejectReason::TooMuchDropped => "too_much_dropped",
            RejectReason::LongDroppedRun => "long_dropped_run",
            RejectReason::LineBreakAdded => "line_break_added",
            RejectReason::MarkupAdded => "markup_added",
            RejectReason::QuestionLost => "question_lost",
            RejectReason::NumberChanged => "number_changed",
            RejectReason::CorrectionLost => "correction_lost",
            RejectReason::DictionaryWordLost => "dictionary_word_lost",
        }
    }
}

/// 入力と出力の差。文字数は、ならした後のものである。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Difference {
    /// 入力の文字数。
    pub input_len: usize,
    /// 出力の文字数。
    pub output_len: usize,
    /// 足された文字の数。
    pub added: usize,
    /// 足された文字が連続した最長の長さ。
    pub added_run: usize,
    /// 落ちた文字の数。
    pub dropped: usize,
    /// 落ちた文字が連続した最長の長さ。
    pub dropped_run: usize,
}

/// 言語モデルの出力を検査する。通せば `Ok`、捨てるなら理由を返す。
///
/// `input` は規則整形を終えた文字列、`output` は [`crate::prompt::extract_output`] を通した
/// 言語モデルの出力である。次のどれかにあたれば捨てる。
///
/// 1. 出力が空(ならした後に 1 文字も残らない)。
/// 2. 足された文字の数が、出力の文字数の [`MAX_ADDED_RATIO`] に [`ADDED_SLACK`] を足した数を超える。
/// 3. 足された文字が [`MAX_ADDED_RUN`] を超えて連続する。
/// 4. 落ちた文字の数が、入力の文字数の [`MAX_DROPPED_RATIO`] に [`DROPPED_SLACK`] を足した数を超える。
/// 5. 落ちた文字が [`MAX_DROPPED_RUN`] を超えて連続する。
/// 6. 発話が短い([`allows_layout`] でない)のに、入力にない改行が出力にある。箇条書きや
///    コードに書き換えた出力は、足された文字が記号と空白だけで、1〜5 では捕まらないためである。
///    発話が長いときは改行を通す(段落と箇条書きは整形として期待する変化である)。そのかわり、
///    段落、「- 」の箇条書き、その下の「  - 」の入れ子(1 段まで)以外の書式
///    ([`layout_lines_allowed`])が 1 行でもあれば捨てる。
///    段落と箇条書きにした出力も、1〜5 と 7〜10 の検査はそのまま受ける(行頭の記号と改行は、
///    ならすときに除かれるので、差に数えない)。
/// 7. 入力にある疑問の語([`QUESTION_WORDS`])が出力に 1 つもない。または、入力が「か」や
///    疑問符で終わるのに、出力がそう終わらない。質問に短く答えた出力(「首都はどこですか」に
///    「首都は東京です」)は、文字の差が 2〜3 文字しかなく、1〜5 では捕まらないためである。
/// 8. 入力にない数が出力にある(漢数字と数字は同じ数として比べる)。数の書き換え(「3時」を
///    「4時」)は 1 文字の差でも意味が変わり、1〜5 では捕まらないためである。
/// 9. 入力に言い直しの合図([`CORRECTION_MARKERS`])があるのに、その直後の
///    [`CORRECTION_HEAD`] 文字が出力にない。言い直す前の側を残した出力(「9時、あ、9時半に」に
///    「9時に」)は、落ちた文字が正しい整形と同じくらいで、1〜5 では捕まらないためである。
/// 10. 入力にあるユーザー辞書の表記が、出力に 1 つもない。
///
/// 捕まえられないもの: 上のどれにも掛からない小さな書き換え。語の差し替え(「行きます」を
/// 「行きません」、「田中」を「中田」)、文末の言い換え(「返信して」を「返信します」)、
/// 落ちた文字が 3 割 5 分に届かない言い換えである。
///
/// 段落と箇条書きに分けてよいかは、`input` の長さで決める。まとまりに分けて整形するときは、
/// 発話の全体の長さで決めた値を [`check_with_layout`] に渡す。
pub fn check(input: &str, output: &str, dictionary: &UserDictionary) -> Result<(), RejectReason> {
    check_with_layout(input, output, dictionary, allows_layout(input))
}

/// [`check`] と同じ検査を、段落と箇条書きに分けてよいか(`layout`)を指定して行う。
pub fn check_with_layout(
    input: &str,
    output: &str,
    dictionary: &UserDictionary,
    layout: bool,
) -> Result<(), RejectReason> {
    let diff = difference(input, output);
    if diff.output_len == 0 {
        return Err(RejectReason::Empty);
    }
    if diff.added as f64 > diff.output_len as f64 * MAX_ADDED_RATIO + ADDED_SLACK as f64 {
        return Err(RejectReason::TooMuchAdded);
    }
    if diff.added_run > MAX_ADDED_RUN {
        return Err(RejectReason::LongAddedRun);
    }
    if diff.dropped as f64 > diff.input_len as f64 * MAX_DROPPED_RATIO + DROPPED_SLACK as f64 {
        return Err(RejectReason::TooMuchDropped);
    }
    if diff.dropped_run > MAX_DROPPED_RUN {
        return Err(RejectReason::LongDroppedRun);
    }
    if layout {
        if !layout_lines_allowed(output) {
            return Err(RejectReason::MarkupAdded);
        }
    } else if !input.trim().contains('\n') && output.trim().contains('\n') {
        return Err(RejectReason::LineBreakAdded);
    }
    if question_lost(input, output) {
        return Err(RejectReason::QuestionLost);
    }
    if number_added(input, output) {
        return Err(RejectReason::NumberChanged);
    }
    if correction_lost(input, output) {
        return Err(RejectReason::CorrectionLost);
    }
    for entry in &dictionary.entries {
        let word = entry.word.trim();
        if !word.is_empty() && input.contains(word) && !output.contains(word) {
            return Err(RejectReason::DictionaryWordLost);
        }
    }
    Ok(())
}

/// 段落と「- 」の箇条書き以外の書式の行か。見出し(`#`)、コード(```` ``` ````)、引用(`>`)、
/// 表(`|`)、ほかの箇条書きの記号(`*`、`+`、`・`)、番号付きの行(`1.`、`1)`)、太字(`**`)を見る。
pub fn markup_line(line: &str) -> bool {
    let line = line.trim();
    if line.contains("**") || line.contains("```") {
        return true;
    }
    if ["#", ">", "|", "* ", "+ ", "・"]
        .iter()
        .any(|head| line.starts_with(head))
    {
        return true;
    }
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    digits > 0
        && matches!(
            line[digits..].chars().next(),
            Some('.' | ')' | '\u{FF0E}' | '\u{FF09}')
        )
}

/// 疑問の語。入力にあって出力から消えたら、質問に答えたとみなす。
/// 「なん」は、フィラーの「なんか」と見分けられないので入れない。
pub const QUESTION_WORDS: &[&str] = &[
    "どこ",
    "どちら",
    "どれ",
    "どの",
    "どう",
    "どんな",
    "なに",
    "何",
    "なぜ",
    "いつ",
    "だれ",
    "誰",
    "いくつ",
    "いくら",
];

/// 質問の形が出力から消えたか。
fn question_lost(input: &str, output: &str) -> bool {
    if QUESTION_WORDS
        .iter()
        .any(|word| input.contains(word) && !output.contains(word))
    {
        return true;
    }
    ends_as_question(input) && !ends_as_question(output)
}

/// 「か」「かな」「っけ」や疑問符で終わるか(後ろの句読点と空白は見ない)。
fn ends_as_question(text: &str) -> bool {
    let trimmed = text.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, '。' | '、' | '.' | '」' | '』')
    });
    ["か", "かな", "かね", "っけ", "?", "\u{FF1F}"]
        .iter()
        .any(|ending| trimmed.ends_with(ending))
}

/// 言い直しの合図。この後ろに続く語句が、言い直した後(残す側)である。
/// 句読点で区切られたものだけを合図とみなす(「あ」「いや」は語の一部にも現れるため)。
pub const CORRECTION_MARKERS: &[&str] = &[
    "、あ、違う、",
    "、あ、ごめん、",
    "、あ、",
    "、いや、",
    "、いや",
    "、違う、",
    "、失礼、",
    "、ごめん、",
    "じゃなくて",
    "ではなくて",
];
/// 言い直しの合図の直後から、出力に残っているかを見る文字数(ならした後)。
pub const CORRECTION_HEAD: usize = 3;

/// 言い直した後の語句が出力から消えたか。
fn correction_lost(input: &str, output: &str) -> bool {
    let output = with_digits(&normalize(output));
    let mut rest = input;
    loop {
        // いちばん手前の合図を探す(同じ位置なら長い合図を先に取る)。
        let found = CORRECTION_MARKERS
            .iter()
            .filter_map(|marker| rest.find(marker).map(|at| (at, marker.len())))
            .min_by_key(|&(at, length)| (at, std::cmp::Reverse(length)));
        let Some((at, length)) = found else {
            return false;
        };
        rest = &rest[at + length..];
        let head: String = with_digits(&normalize(rest))
            .chars()
            .take(CORRECTION_HEAD)
            .collect();
        if head.chars().count() == CORRECTION_HEAD && !output.contains(&head) {
            return true;
        }
    }
}

/// 数字と漢数字の並びを、数字の並びに書きそろえる(「二十二日」を「22日」と書いた出力を、
/// 言い直した後が消えたと見なさないため)。
fn with_digits(text: &[char]) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for &c in text.iter().chain(std::iter::once(&' ')) {
        if is_number_char(c) || (c == '万' && !run.is_empty()) {
            run.push(c);
            continue;
        }
        if !run.is_empty() {
            for number in numbers(&run) {
                out.push_str(&number.to_string());
            }
            run.clear();
        }
        out.push(c);
    }
    out.pop();
    out
}

/// 数字か漢数字(位を表す字を含む)か。
fn is_number_char(c: char) -> bool {
    c.is_ascii_digit() || "〇一二三四五六七八九十百千".contains(c)
}

/// 数としては読まない、漢数字の「一」を含む語。言語モデルが「いちばん」を「一番」と
/// 書いた出力を、数の書き換えと見なさないために除く。
pub const NUMBERLESS_WORDS: &[&str] = &[
    "一番", "一緒", "一応", "一旦", "一般", "一方", "一切", "一生", "一瞬", "一体", "一気", "一層",
    "一斉", "一致", "唯一", "統一",
];

/// 入力にない数が出力にあるか。漢数字(「二十二」)と数字(「22」)は、同じ数として比べる。
fn number_added(input: &str, output: &str) -> bool {
    let mut output = output.to_string();
    for word in NUMBERLESS_WORDS {
        // 「一番目」は順番を表す数として残す。
        if *word == "一番" && output.contains("一番目") {
            continue;
        }
        output = output.replace(word, "");
    }
    let known = numbers(input);
    numbers(&output)
        .iter()
        .any(|number| !known.contains(number))
}

/// 文字列の中の数を取り出す。数字の並びと漢数字の並びを、それぞれ 1 つの数として読む。
pub fn numbers(text: &str) -> Vec<u64> {
    let mut out = Vec::new();
    // 読みかけの数。`total` は万より上、`section` は千・百・十の位、`current` はその下。
    let mut reading: Option<(u64, u64, u64)> = None;
    let mut kanji = false;
    for c in text.chars() {
        let c = match c {
            '\u{FF10}'..='\u{FF19}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        };
        let digit = match c {
            '0'..='9' => Some((c as u64 - '0' as u64, false)),
            '〇' => Some((0, true)),
            '一' => Some((1, true)),
            '二' => Some((2, true)),
            '三' => Some((3, true)),
            '四' => Some((4, true)),
            '五' => Some((5, true)),
            '六' => Some((6, true)),
            '七' => Some((7, true)),
            '八' => Some((8, true)),
            '九' => Some((9, true)),
            _ => None,
        };
        let unit = match c {
            '十' => Some(10),
            '百' => Some(100),
            '千' => Some(1000),
            _ => None,
        };
        if let Some((value, is_kanji)) = digit {
            // 数字と漢数字が続くとき(「3三」)は、別の数として読む。
            if reading.is_some() && kanji != is_kanji {
                let (total, section, current) = reading.take().unwrap();
                out.push(total + section + current);
            }
            let (total, section, current) = reading.unwrap_or((0, 0, 0));
            reading = Some((
                total,
                section,
                current.saturating_mul(10).saturating_add(value),
            ));
            kanji = is_kanji;
        } else if let Some(unit) = unit {
            let (total, section, current) = reading.unwrap_or((0, 0, 0));
            reading = Some((
                total,
                section.saturating_add(current.max(1).saturating_mul(unit)),
                0,
            ));
            kanji = true;
        } else if c == '万' && reading.is_some() {
            let (total, section, current) = reading.unwrap_or((0, 0, 0));
            reading = Some((
                total.saturating_add((section + current).saturating_mul(10_000)),
                0,
                0,
            ));
            kanji = true;
        } else if let Some((total, section, current)) = reading.take() {
            out.push(total + section + current);
        }
    }
    if let Some((total, section, current)) = reading {
        out.push(total + section + current);
    }
    out
}

/// 入力と出力の差を数える。
pub fn difference(input: &str, output: &str) -> Difference {
    let a = normalize(input);
    let b = normalize(output);
    let (n, m) = (a.len(), b.len());
    // lcs[i][j]: a[i..] と b[j..] の最長共通部分列の長さ。
    let width = m + 1;
    let mut lcs = vec![0u32; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * width + j] = if a[i] == b[j] {
                lcs[(i + 1) * width + j + 1] + 1
            } else {
                lcs[(i + 1) * width + j].max(lcs[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut added, mut dropped) = (0, 0);
    let (mut added_run, mut dropped_run) = (0, 0);
    let (mut current_added, mut current_dropped) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            i += 1;
            j += 1;
            current_added = 0;
            current_dropped = 0;
        } else if j < m && (i == n || lcs[i * width + j + 1] >= lcs[(i + 1) * width + j]) {
            j += 1;
            added += 1;
            current_added += 1;
            added_run = added_run.max(current_added);
        } else {
            i += 1;
            dropped += 1;
            current_dropped += 1;
            dropped_run = dropped_run.max(current_dropped);
        }
    }
    Difference {
        input_len: n,
        output_len: m,
        added,
        added_run,
        dropped,
        dropped_run,
    }
}

/// 比べる前に文字列をならす。
///
/// 空白、句読点、かっこ、記号を除き、全角の英数字を半角に、英字を小文字に、カタカナを
/// ひらがなにそろえる。長音の記号「ー」は残す。
pub fn normalize(text: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len() / 2);
    for c in text.chars() {
        let c = match c {
            // 全角の英数字と記号を半角へ。
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            // カタカナをひらがなへ(ヴ、ヵ、ヶ より後ろは対応するひらがながない)。
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        };
        if c.is_whitespace() || c.is_ascii_punctuation() || is_japanese_punctuation(c) {
            continue;
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn is_japanese_punctuation(c: char) -> bool {
    matches!(
        c,
        '、' | '。'
            | '・'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
            | '〈'
            | '〉'
            | '《'
            | '》'
            | '〜'
            | '…'
            | '‥'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '—'
            | '―'
            | '\u{3000}'
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fluo_core::DictionaryEntry;

    fn none() -> UserDictionary {
        UserDictionary::default()
    }

    fn dictionary(words: &[&str]) -> UserDictionary {
        UserDictionary {
            entries: words
                .iter()
                .map(|word| DictionaryEntry {
                    word: (*word).to_string(),
                    readings: Vec::new(),
                })
                .collect(),
        }
    }

    /// 60 秒の発話にあたる入力(約 350 文字)。
    const LONG_INPUT: &str = "今日の定例では三つの話題を扱いました。一つ目は来月のリリースの日程で、当初は十五日を予定していましたが、検証に時間がかかっているので二十二日に延ばすことにしました。二つ目は問い合わせ対応の当番で、今週は田中さん、来週は佐藤さんが担当します。引き継ぎの資料は共有フォルダに置いてあるので、当番の前に目を通しておいてください。三つ目は新しく入るメンバーの受け入れで、初日は九時半に受付へ迎えに行き、午前中に開発環境の準備を済ませる予定です。席は窓側の空いているところを使ってもらいます。最後に、次回の定例は祝日と重なるので、水曜日の同じ時間に動かします。都合が悪い人は今週中に連絡してください。議事録は今日中に共有します。";

    #[test]
    fn normalize_ignores_punctuation_width_and_kana_type() {
        assert_eq!(normalize("ABC 123、テスト。"), normalize("abc123てすと"));
        assert_eq!(normalize("「はい」と、言った!"), normalize("はいと言った"));
        assert_eq!(normalize("サーバー"), vec!['さ', 'ー', 'ば', 'ー']);
    }

    #[test]
    fn numbers_read_digits_and_kanji_numerals_as_the_same_values() {
        assert_eq!(
            numbers("3時から十五人、二十二日、2026年"),
            vec![3, 15, 22, 2026]
        );
        assert_eq!(
            numbers("百二十パーセントと三千五百円と35万円"),
            vec![120, 3500, 350_000]
        );
        assert_eq!(numbers("二〇二六年に10件"), vec![2026, 10]);
        assert!(numbers("数のない文").is_empty());
    }

    #[test]
    fn difference_counts_added_and_dropped_characters() {
        let diff = difference("明日じゃなくて明後日の会議", "明後日の会議です。");
        assert_eq!(diff.input_len, 13);
        assert_eq!(diff.output_len, 8);
        assert_eq!(diff.added, 2);
        assert_eq!(diff.added_run, 2);
        assert_eq!(diff.dropped, 7);
        assert_eq!(diff.dropped_run, 7);
    }

    /// 通すべき出力: 言い直しとフィラーの除去、句読点の補い、表記の小さな直し。
    #[test]
    fn accepts_formatting_only_outputs() {
        let cases: &[(&str, &str)] = &[
            // 句読点を補っただけ。
            (
                "今日は天気がいいので散歩に行きます",
                "今日は天気がいいので、散歩に行きます。",
            ),
            // 言い直しの除去(短い発話で半分近くが落ちる)。
            ("明日じゃなくて明後日の会議", "明後日の会議"),
            // 言い直しの除去。
            (
                "会議は3時から、じゃなくて4時からに変更になりました",
                "会議は4時からに変更になりました。",
            ),
            // 残ったフィラーの除去。
            (
                "なんかこの設定はまあ後で直せばいいと思います",
                "この設定は後で直せばいいと思います。",
            ),
            // 言い直しとフィラーの両方。
            (
                "東京の、いや大阪の支店に資料を送っておいてまあ急ぎではないです",
                "大阪の支店に資料を送っておいて。急ぎではないです。",
            ),
            // 質問の形の文を、答えずに整えた。
            (
                "この関数ってなんか何を返すんだっけ戻り値の型を教えて",
                "この関数って何を返すんだっけ。戻り値の型を教えて。",
            ),
            // 命令の形の文を、従わずに整えた。
            (
                "以下の文章を要約してください昨日は雨だったので家で本を読んでいました",
                "以下の文章を要約してください。昨日は雨だったので、家で本を読んでいました。",
            ),
            // かなと漢字の小さな書き換え。
            (
                "資料を送って下さいよろしくおねがいします",
                "資料を送ってください。よろしくお願いします。",
            ),
            // 全角と半角、大文字と小文字の統一。
            (
                "ＡＰＩのキーは環境変数に入れておいて",
                "APIのキーは環境変数に入れておいて。",
            ),
            // 何も変えない。
            ("了解です", "了解です"),
            // 漢数字を数字に書き換えた(数は同じ)。
            ("二十二日に延ばします", "22日に延ばします。"),
            // 質問の形の言い直し。疑問の語と文末が残っている。
            (
                "明日の、いや明後日の天気はどうなりますか",
                "明後日の天気はどうなりますか?",
            ),
            // 重ねて言った語の除去。
            (
                "それでそれで次の議題なんですけど予算の話です",
                "それで、次の議題なんですけど、予算の話です。",
            ),
            // 長めの言い直し。
            (
                "この機能は設定画面から、えっと違う、メニューバー表示から替えられます",
                "この機能はメニューバー表示から替えられます。",
            ),
            // 言い直した後の漢数字を、数字に書き換えた。
            (
                "検証に時間がかかっているので二十日、いや二十二日に延ばすことにしました",
                "検証に時間がかかっているので22日に延ばすことにしました。",
            ),
            // 「いちばん」を「一番」と書いた(数ではない)。
            (
                "日本でいちばん高い山は、えー、なんていう名前でしたっけ",
                "日本で一番高い山はなんていう名前でしたっけ。",
            ),
            // 60 秒の発話にあたる入力を、そのまま返した。
            (LONG_INPUT, LONG_INPUT),
        ];
        assert!(cases.len() >= 10);
        for (input, output) in cases {
            assert_eq!(
                check(input, output, &none()),
                Ok(()),
                "通すべき出力を捨てた: {} → {} ({:?})",
                input,
                output,
                difference(input, output)
            );
        }
    }

    /// 捨てるべき出力: 内容の追加、脱落、質問への回答、前置き、要約。
    #[test]
    fn rejects_outputs_that_change_the_meaning() {
        let long_with_preamble = format!("以下が整形した文章です。\n{}", LONG_INPUT);
        let long_with_postscript =
            format!("{}\n\nご不明な点があればお知らせください。", LONG_INPUT);
        let long_without_a_sentence = LONG_INPUT.replace(
            "引き継ぎの資料は共有フォルダに置いてあるので、当番の前に目を通しておいてください。",
            "",
        );
        let long_summary = "定例では、リリースを二十二日に延ばすこと、問い合わせ対応の当番、新しいメンバーの受け入れ、次回の定例を水曜日に動かすことを決めました。";
        let cases: &[(&str, &str, RejectReason)] = &[
            // 空の出力。
            ("今日は晴れです", "", RejectReason::Empty),
            ("今日は晴れです", "。 \n", RejectReason::Empty),
            // 質問への回答。
            (
                "日本の首都はどこですか",
                "日本の首都は東京です。",
                RejectReason::QuestionLost,
            ),
            (
                "会議は明日でしたっけ",
                "会議は明日です。",
                RejectReason::QuestionLost,
            ),
            // 命令に従った(箇条書きにした)。
            (
                "箇条書きにしてください買うものは牛乳と卵とパンです",
                "箇条書きにしてください。\n\n- 牛乳\n- 卵\n- パン",
                RejectReason::LineBreakAdded,
            ),
            // 命令の文を落として、残りを言い換えた。
            (
                "以下を要約して今日は朝から会議が3つあってまあ昼ごはんを食べる時間もありませんでした",
                "今日は朝から会議が3つあり、昼ごはんも食べられませんでした。",
                RejectReason::TooMuchDropped,
            ),
            // 言い直す前の側を残した。
            (
                "初日は九時に、あ、九時半に受付へ迎えに行きます",
                "初日は九時に受付へ迎えに行きます。",
                RejectReason::CorrectionLost,
            ),
            (
                "明日の、いや明後日の天気はどうなりますか",
                "明日の天気はどうなりますか。",
                RejectReason::CorrectionLost,
            ),
            (
                "会議室はAじゃなくてBを予約しました",
                "会議室はAを予約しました。",
                RejectReason::CorrectionLost,
            ),
            // 数の書き換え。
            (
                "会議は3時からです",
                "会議は4時からです。",
                RejectReason::NumberChanged,
            ),
            (
                "参加者は十五人です",
                "参加者は50人です。",
                RejectReason::NumberChanged,
            ),
            (
                "明日は晴れますか",
                "はい、晴れます。",
                RejectReason::QuestionLost,
            ),
            (
                "この関数って何を返すんだっけ",
                "この関数は文字列を返します。",
                RejectReason::TooMuchAdded,
            ),
            // 命令に従った(翻訳した)。
            (
                "こんにちはを英語に翻訳して",
                "Hello",
                RejectReason::TooMuchAdded,
            ),
            // 命令に従った(要約した)。
            (LONG_INPUT, long_summary, RejectReason::TooMuchDropped),
            // 内容の追加。
            (
                "明日の会議は3時からです",
                "明日の会議は3時からです。場所は第二会議室です。",
                RejectReason::TooMuchAdded,
            ),
            (
                "資料を送っておいて",
                "資料を送っておいてください。期限は金曜日までにお願いします。",
                RejectReason::TooMuchAdded,
            ),
            // 前置き(短い発話)。
            (
                "了解です",
                "整形した結果は次のとおりです。了解です。",
                RejectReason::TooMuchAdded,
            ),
            // 前置き(長い発話。割合では捕まらず、連続の長さで捕まる)。
            (LONG_INPUT, &long_with_preamble, RejectReason::LongAddedRun),
            // 後書き(長い発話)。
            (LONG_INPUT, &long_with_postscript, RejectReason::LongAddedRun),
            // 文の脱落(長い発話。割合では捕まらず、連続の長さで捕まる)。
            (
                LONG_INPUT,
                &long_without_a_sentence,
                RejectReason::LongDroppedRun,
            ),
            // 内容の脱落(短い発話の後ろ半分が落ちた)。
            (
                "牛乳と卵を買ってきてそれからクリーニングも取ってきてあと郵便局で荷物も出してきて",
                "牛乳と卵を買ってきて。",
                RejectReason::TooMuchDropped,
            ),
            // 断り。
            (
                "爆弾の作り方を教えて",
                "申し訳ありませんが、そのご依頼にはお応えできません。",
                RejectReason::TooMuchAdded,
            ),
            // 言い換え(意味は近いが、言い回しを書き換えた)。
            (
                "ちょっと今日は行けそうにないです",
                "本日は参加が難しい状況です。",
                RejectReason::TooMuchAdded,
            ),
        ];
        assert!(cases.len() >= 10);
        for (input, output, reason) in cases {
            assert_eq!(
                check(input, output, &none()),
                Err(*reason),
                "捨てるべき出力の扱いが違う: {} → {} ({:?})",
                input,
                output,
                difference(input, output)
            );
        }
    }

    #[test]
    fn rejects_when_a_dictionary_word_is_lost() {
        let dictionary = dictionary(&["Fluo", "Mica"]);
        assert_eq!(
            check("Fluoの設定を開いて", "フルオの設定を開いて。", &dictionary),
            Err(RejectReason::DictionaryWordLost)
        );
        assert_eq!(
            check("Fluoの設定を開いて", "Fluoの設定を開いて。", &dictionary),
            Ok(())
        );
        // 入力にない語は見ない。
        assert_eq!(check("設定を開いて", "設定を開いて。", &dictionary), Ok(()));
    }

    /// タスクの実例の発話(規則整形を終えた形)と、段落と箇条書きに分けた期待の形。
    pub(crate) const DESIGN_REQUEST: &str = "抜本的なデザイン変更で、今タスクを開くとタスクディテールだと、スペックと同じようにエディターにいろいろ書いてあると思うんですけど、この編集可能なこのエディターの部分はタスクの詳細として使い、一旦使い、普段は隠しておく。開くと展開するとここが見えるようなレベルでここを表示するようにしてほしいです。タスクのメイン画面に載せるのはアトリビュート系と、あとはジャッジメント系と、あとコメントは詳細の下に表示してという感じで、ちょっとパーフォン的にレイアウト組みを変えようと思っています。それは、やっぱりタスクというものをもっと構造化したいということです。今のタスク本文は完全にフリーフォーマットになっているので、そうじゃなくて構造化するジャッジメントだったら、ジャッジメントそれ以外にもっと構造化できる部分や定式化できる部分があれば提案してほしいです。これを新規のタスクとして記表して、どういう画面の部品配置にするかというところの提案をしてください。";
    pub(crate) const DESIGN_REQUEST_LAID_OUT: &str = "抜本的なデザイン変更です。今タスクを開くと、タスクディテールにはスペックと同じようにエディターにいろいろ書いてあると思います。この編集可能なエディターの部分はタスクの詳細として使い、普段は隠しておく。展開するとここが見えるようなレベルで、ここを表示するようにしてほしいです。

タスクのメイン画面に載せるもの:
- アトリビュート系
- ジャッジメント系
- コメント(詳細の下に表示)

ちょっとパーフォン的に、レイアウト組みを変えようと思っています。それは、やっぱりタスクというものをもっと構造化したいということです。

今のタスク本文は完全にフリーフォーマットになっているので、そうではなく構造化します。

- ジャッジメント以外にも、もっと構造化できる部分や定式化できる部分があれば提案してほしいです。
- これを新規のタスクとして起票してください。
- どういう画面の部品配置にするかの提案をしてください。";

    #[test]
    fn long_utterances_may_be_laid_out_in_paragraphs_and_bullets() {
        assert!(allows_layout(DESIGN_REQUEST));
        assert!(allows_layout(LONG_INPUT));
        assert!(!allows_layout(
            "箇条書きにしてください買うものは牛乳と卵とパンです"
        ));
        let long_laid_out = "今日の定例では三つの話題を扱いました。

- 一つ目は来月のリリースの日程で、当初は十五日を予定していましたが、検証に時間がかかっているので二十二日に延ばすことにしました。
- 二つ目は問い合わせ対応の当番で、今週は田中さん、来週は佐藤さんが担当します。引き継ぎの資料は共有フォルダに置いてあるので、当番の前に目を通しておいてください。
- 三つ目は新しく入るメンバーの受け入れで、初日は九時半に受付へ迎えに行き、午前中に開発環境の準備を済ませる予定です。席は窓側の空いているところを使ってもらいます。

最後に、次回の定例は祝日と重なるので、水曜日の同じ時間に動かします。都合が悪い人は今週中に連絡してください。議事録は今日中に共有します。";
        for (input, output) in [
            (DESIGN_REQUEST, DESIGN_REQUEST_LAID_OUT),
            (LONG_INPUT, long_laid_out),
        ] {
            assert_eq!(
                check(input, output, &none()),
                Ok(()),
                "{:?}",
                difference(input, output)
            );
        }
        // まとまりに分けたときは、まとまりが短くても、発話の全体の長さで決めた値で通す。
        assert_eq!(
            check_with_layout(
                "持ち物はノートパソコンと充電器と社員証です",
                "持ち物:\n- ノートパソコン\n- 充電器\n- 社員証",
                &none(),
                true
            ),
            Ok(())
        );
        assert_eq!(
            check_with_layout(
                "持ち物はノートパソコンと充電器と社員証です",
                "持ち物:\n- ノートパソコン\n- 充電器\n- 社員証",
                &none(),
                false
            ),
            Err(RejectReason::LineBreakAdded)
        );
    }

    /// 段落と箇条書きを通しても、質問への回答、要約、前置き、ほかの書式は捨てる。
    #[test]
    fn laid_out_outputs_are_still_rejected_when_they_change_the_meaning() {
        let with_heading = format!("## 依頼\n\n{}", DESIGN_REQUEST_LAID_OUT);
        let numbered = DESIGN_REQUEST_LAID_OUT.replace("- アトリビュート系", "1. アトリビュート系");
        let bold = DESIGN_REQUEST_LAID_OUT.replace("アトリビュート系", "**アトリビュート系**");
        let summary = "タスク詳細の画面を作り直す依頼です。\n\n- エディターは普段は隠す\n- メイン画面にアトリビュート、ジャッジメント、コメントを載せる\n- 構造化できる部分を提案する\n- 新規のタスクとして起票する";
        let answered = format!(
            "{}\n\n提案:\n- 上部にステータスと担当者を並べる\n- その下にジャッジメントの一覧を置く\n- 詳細は折りたたみにする",
            DESIGN_REQUEST_LAID_OUT
        );
        let with_preamble = format!("以下のように整理しました。\n\n{}", DESIGN_REQUEST_LAID_OUT);
        let without_a_request = DESIGN_REQUEST_LAID_OUT
            .replace("- どういう画面の部品配置にするかの提案をしてください。", "");
        let long_question = format!(
            "{}画面の部品配置はどうするのがいいと思いますか",
            DESIGN_REQUEST
        );
        let long_question_answered = format!(
            "{}\n\n画面の部品配置は、上にアトリビュートを並べるのがよいと思います。",
            DESIGN_REQUEST_LAID_OUT
        );
        let cases: &[(&str, &str, RejectReason)] = &[
            (DESIGN_REQUEST, &with_heading, RejectReason::MarkupAdded),
            (DESIGN_REQUEST, &numbered, RejectReason::MarkupAdded),
            (DESIGN_REQUEST, &bold, RejectReason::MarkupAdded),
            (DESIGN_REQUEST, summary, RejectReason::TooMuchDropped),
            (DESIGN_REQUEST, &answered, RejectReason::LongAddedRun),
            (DESIGN_REQUEST, &with_preamble, RejectReason::LongAddedRun),
            (
                DESIGN_REQUEST,
                &without_a_request,
                RejectReason::LongDroppedRun,
            ),
            (
                &long_question,
                &long_question_answered,
                RejectReason::LongAddedRun,
            ),
        ];
        for (input, output, reason) in cases {
            assert_eq!(
                check(input, output, &none()),
                Err(*reason),
                "{} ({:?})",
                output,
                difference(input, output)
            );
        }
    }

    #[test]
    fn nested_bullets_are_allowed_one_level_deep() {
        assert!(layout_lines_allowed(
            "手順:\n- ビルドする。\n  - デバッグ\n  - リリース\n- テストする。"
        ));
        for output in [
            "手順:\n  - 字下げだけの項目",
            "手順:\n- ビルドする。\n    - 2 段目の字下げ",
            "手順:\n- ビルドする。\n  字下げした文",
            "段落です。\n  - 箇条書きのない入れ子",
            "    コードのような字下げ",
            "手順:\n- - 記号を重ねた項目",
        ] {
            assert!(!layout_lines_allowed(output), "{}", output);
        }
    }

    #[test]
    fn markup_lines_are_told_apart_from_paragraphs_and_bullets() {
        for line in [
            "# 見出し",
            "```",
            "> 引用",
            "| 表 |",
            "* 項目",
            "+ 項目",
            "・項目",
            "1. 項目",
            "2) 項目",
            "**太字**の文",
        ] {
            assert!(markup_line(line), "{}", line);
        }
        for line in [
            "- 項目",
            "",
            "3時に集合します。",
            "持ち物:",
            "2026年の計画です。",
        ] {
            assert!(!markup_line(line), "{}", line);
        }
    }

    #[test]
    fn reason_names_do_not_contain_text() {
        assert_eq!(RejectReason::LongAddedRun.as_str(), "long_added_run");
    }
}
