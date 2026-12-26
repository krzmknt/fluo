//! 規則整形。
//!
//! 生テキストに、モデルを使わない決まった置換だけを、次の順に行う。
//!
//! 1. ユーザー辞書の読みや誤った表記を、登録された表記へ置き換える。
//! 2. フィラーの一覧にある語を除く。
//! 3. 続けて重複した語を 1 つにする。
//! 4. 除いた跡の読点や空白の重なりを整える。
//!
//! フィラーと同じ形でも文の一部でありうる語は残す。迷う場合は残す側に倒す
//! (残ったフィラーと言い直しの除去は LLM 整形の役目である)。
//! 同じ入力には必ず同じ出力を返す。正規表現のライブラリは使わず、文字の並びを直接調べる。

use fluo_core::{Config, FormattedText, LayerError, RawText, RuleFormatter, UserDictionary};

/// 既定のフィラーの一覧。
///
/// 伸ばす音(ー)か詰まる音(っ)を含む語は「強いフィラー」として文の途中でも除く。
/// それ以外の語は「弱いフィラー」で、前が文頭か区切り、後ろが読点のときだけ除く。
pub const DEFAULT_FILLERS: &[&str] = &[
    // 強いフィラー
    "えー",
    "えーと",
    "えーとー",
    "えーっと",
    "えっと",
    "えっとー",
    "ええっと",
    "えーとですね",
    "えーっとですね",
    "えっとですね",
    "あー",
    "あのー",
    "あのーですね",
    "そのー",
    "うーん",
    "んー",
    "まー",
    // 弱いフィラー
    "あの",
    "あのう",
    "あのですね",
    "その",
    "そのう",
    "そのですね",
    "まあ",
    "ま",
    "なんか",
    "ええと",
    "えと",
    "なんていうか",
    "なんというか",
    "何ていうか",
    "何というか",
];

/// フィラーの一覧。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillerList {
    words: Vec<String>,
}

impl Default for FillerList {
    /// 既定の一覧。
    fn default() -> Self {
        FillerList::new(DEFAULT_FILLERS.iter().map(|word| word.to_string()))
    }
}

impl FillerList {
    /// 与えた語だけの一覧。空の語と重なった語は捨てる。
    pub fn new(words: impl IntoIterator<Item = String>) -> Self {
        let mut list = Vec::new();
        for word in words {
            let word = word.trim().to_string();
            if !word.is_empty() && !list.contains(&word) {
                list.push(word);
            }
        }
        FillerList { words: list }
    }

    /// 空の一覧。フィラーを除かない。
    pub fn empty() -> Self {
        FillerList { words: Vec::new() }
    }

    /// 既定の一覧から `remove` の語を外し、`add` の語を足した一覧。
    pub fn customized(add: &[String], remove: &[String]) -> Self {
        let kept = DEFAULT_FILLERS
            .iter()
            .map(|word| word.to_string())
            .filter(|word| !remove.iter().any(|r| r.trim() == word));
        FillerList::new(kept.chain(add.iter().cloned()))
    }

    /// 一覧の語。
    pub fn words(&self) -> &[String] {
        &self.words
    }
}

/// 規則整形を作る。常駐アプリが起動時に 1 回呼ぶ。フィラーの一覧は既定のものを使う。
pub fn create() -> Box<dyn RuleFormatter> {
    create_with(FillerList::default())
}

/// フィラーの一覧を指定して規則整形を作る。
pub fn create_with(fillers: FillerList) -> Box<dyn RuleFormatter> {
    Box::new(Rules::new(&fillers))
}

/// 一覧の 1 語。
struct Filler {
    chars: Vec<char>,
    /// 強いフィラーか(伸ばす音か詰まる音を含む)。
    strong: bool,
}

struct Rules {
    /// 作るときに受け取った一覧。設定の「足す語」「外す語」は、これに対して効く。
    base: FillerList,
    /// 長い順。同じ位置では長い語を先に試す。
    fillers: Vec<Filler>,
}

impl RuleFormatter for Rules {
    /// 設定の「足す語」「外す語」で、フィラーの一覧を作り直す。
    fn configure(&mut self, config: &Config) -> Result<(), LayerError> {
        let remove = &config.rules.fillers_remove;
        let kept = self
            .base
            .words()
            .iter()
            .filter(|word| !remove.contains(word))
            .cloned();
        let list = FillerList::new(kept.chain(config.rules.fillers_add.iter().cloned()));
        self.fillers = Rules::build(&list);
        Ok(())
    }

    fn format(
        &mut self,
        raw: &RawText,
        dictionary: &UserDictionary,
    ) -> Result<FormattedText, LayerError> {
        Ok(FormattedText::new(
            self.format_text(raw.as_str(), dictionary),
        ))
    }
}

impl Rules {
    fn new(list: &FillerList) -> Self {
        Rules {
            base: list.clone(),
            fillers: Rules::build(list),
        }
    }

    fn build(list: &FillerList) -> Vec<Filler> {
        let mut fillers: Vec<Filler> = list
            .words()
            .iter()
            .map(|word| {
                let chars: Vec<char> = word.chars().collect();
                let strong = chars.iter().any(|c| matches!(c, 'ー' | 'っ'));
                Filler { chars, strong }
            })
            .collect();
        fillers.sort_by(|a, b| {
            b.chars
                .len()
                .cmp(&a.chars.len())
                .then(a.chars.cmp(&b.chars))
        });
        fillers
    }

    fn format_text(&self, raw: &str, dictionary: &UserDictionary) -> String {
        let (chars, protected) = apply_dictionary(raw.trim(), dictionary);
        let chars = self.remove_fillers(&chars, &protected);
        let chars = collapse_repeats(&chars);
        let chars = punctuate(&chars);
        tidy(&chars)
    }

    /// `at` から始まる、一覧でいちばん長い語。ユーザー辞書が置いた文字にはかからない。
    fn longest_filler_at(&self, chars: &[char], protected: &[bool], at: usize) -> Option<&Filler> {
        self.fillers.iter().find(|filler| {
            chars[at..].starts_with(&filler.chars)
                && !protected[at..at + filler.chars.len()].iter().any(|p| *p)
        })
    }

    fn remove_fillers(&self, chars: &[char], protected: &[bool]) -> Vec<char> {
        let mut out: Vec<char> = Vec::with_capacity(chars.len());
        let mut at = 0;
        while at < chars.len() {
            let left = out.last().copied();
            let removed = self
                .longest_filler_at(chars, protected, at)
                .filter(|filler| self.is_removable(filler, chars, protected, at, left));
            let Some(filler) = removed else {
                out.push(chars[at]);
                at += 1;
                continue;
            };
            at += filler.chars.len();
            // 前が文頭か区切りなら、後ろの空白と読点 1 つも一緒に除く。
            // 前が文の途中なら、後ろの読点は間として残す。
            if left.is_none_or(is_delimiter) {
                at = skip_spaces(chars, at);
                if at < chars.len() && is_comma(chars[at]) {
                    at = skip_spaces(chars, at + 1);
                }
            }
        }
        out
    }

    fn is_removable(
        &self,
        filler: &Filler,
        chars: &[char],
        protected: &[bool],
        at: usize,
        left: Option<char>,
    ) -> bool {
        let end = at + filler.chars.len();
        let right = chars.get(end).copied();
        // かぎ括弧などで囲まれた語は、引用として残す。
        if left.is_some_and(is_opening_bracket) || right.is_some_and(is_closing_bracket) {
            return false;
        }
        if filler.strong {
            strong_left_ok(filler, left) && self.strong_right_ok(filler, chars, protected, end)
        } else {
            left.is_none_or(is_delimiter) && right.is_some_and(is_comma)
        }
    }

    /// 強いフィラーの後ろが、語の続きでないか。
    fn strong_right_ok(
        &self,
        filler: &Filler,
        chars: &[char],
        protected: &[bool],
        end: usize,
    ) -> bool {
        let Some(&next) = chars.get(end) else {
            return true;
        };
        // 「えー!」「えー?」は驚きや問い返しとして残す。
        if matches!(next, '!' | '?' | '！' | '？') {
            return false;
        }
        if is_delimiter(next) {
            return true;
        }
        // 「えーっ」「あーん」「うーんと」のように、別の語へ続く形は残す。
        if matches!(next, 'ー' | '〜' | 'っ' | 'ッ' | 'ん' | 'と') {
            return false;
        }
        // 別の強いフィラーが続くなら、まとめて除ける(「えーあのー」)。
        if let Some(following) = self.longest_filler_at(chars, protected, end) {
            if following.strong
                && following.chars != filler.chars
                && self.strong_right_ok(following, chars, protected, end + following.chars.len())
            {
                return true;
            }
        }
        // 「あーあ」「まーまー」。
        if next == filler.chars[0] {
            return false;
        }
        if filler.chars.last() == Some(&'ー') {
            // 「えーい」のように母音へ続く形と、「えーぴーあい」のように
            // 伸ばす音が並ぶ形(文字の読み上げ)は残す。
            if is_bare_vowel(next) {
                return false;
            }
            if is_hiragana(next) && chars.get(end + 1) == Some(&'ー') {
                return false;
            }
        }
        true
    }
}

/// 強いフィラーの前が、語の途中でないか。
fn strong_left_ok(filler: &Filler, left: Option<char>) -> bool {
    let Some(left) = left else {
        return true;
    };
    if is_delimiter(left) {
        return true;
    }
    // 伸ばす音、詰まる音、片仮名の続きは別の語である(「カレー」「イエー」)。
    if matches!(left, 'ー' | '〜' | 'っ') || is_katakana(left) {
        return false;
    }
    if is_hiragana(left) {
        // 2 文字の語(「えー」「あー」)は、前が平仮名なら語の一部かもしれないので残す
        // (「ねえー」「はえー」)。
        if filler.chars.len() <= 2 {
            return false;
        }
        let first = filler.chars[0];
        if first == 'ん' {
            return false;
        }
        // 前の文字の母音を伸ばした形は残す(「ねえーと」)。
        if is_bare_vowel(first) && vowel_of(left) == Some(first) {
            return false;
        }
        if first == 'え' && left == 'い' {
            return false;
        }
    }
    true
}

/// ユーザー辞書の読みや誤った表記を、登録された表記へ置き換える。
///
/// 返す 2 つ目の並びは、その文字がユーザー辞書の表記の一部かどうか。
/// 表記の一部になった文字は、フィラーとして除かない。
///
/// 音声認識が返す表記ゆれを吸収するため、登録された表記と読みは次の違いを無視して探す。
/// - 英字の大文字と小文字(「fluo」「FLUO」も「Fluo」へ)。
/// - 全角の英数字と記号、半角の片仮名(「Ｆｌｕｏ」「ﾌﾙｵ」)。
/// - 平仮名の読みと片仮名の文字(読み「くるみざわ」は「クルミザワ」にも当たる)。片仮名の読みは
///   平仮名の文字には当てない(「マイカ」で「まいかい」を壊さないため)。
/// - 英数字どうし以外の文字の間の空白(「フル オ」「クロード コード」)。読みや表記に書いた
///   空白は、1 つ以上の空白か、空白なしに当たる。
///
/// 英数字で始まる(終わる)ものは英数字の語の途中にはかけない(「superfluous」の中の「fluo」)。
/// 片仮名で始まるものは前が片仮名か「ー」なら、片仮名で終わるものは後ろが「ー」か小さい片仮名
/// なら当てない(「ジャマイカ」「マイカー」「フルオート」)。
fn apply_dictionary(text: &str, dictionary: &UserDictionary) -> (Vec<char>, Vec<bool>) {
    struct Pattern<'a> {
        from: Vec<char>,
        to: &'a str,
    }

    let original: Vec<char> = text.chars().collect();
    let (chars, spans) = fold_for_match(&original);
    let mut patterns: Vec<Pattern> = Vec::new();
    for entry in &dictionary.entries {
        let word = entry.word.trim();
        if word.is_empty() {
            continue;
        }
        // 登録された表記そのものも、表記ゆれを直すためと、フィラーの除去から守るために探す。
        for from in std::iter::once(word).chain(entry.readings.iter().map(|r| r.trim())) {
            let from: Vec<char> = from.chars().collect();
            let (from, _) = fold_for_match(&from);
            if from.iter().any(|c| !c.is_whitespace()) {
                patterns.push(Pattern { from, to: word });
            }
        }
    }
    // 長い読みを先に試す。同じ長さなら登録順(安定な並べ替え)。
    patterns.sort_by_key(|pattern| std::cmp::Reverse(pattern.from.len()));

    let mut out = Vec::with_capacity(original.len());
    let mut protected = Vec::with_capacity(original.len());
    let mut at = 0;
    while at < chars.len() {
        let found = patterns
            .iter()
            .find_map(|pattern| match_at(&chars, at, &pattern.from).map(|end| (pattern, end)));
        match found {
            Some((pattern, end)) => {
                for c in pattern.to.chars() {
                    out.push(c);
                    protected.push(true);
                }
                at = end;
            }
            None => {
                for c in &original[spans[at]..spans[at + 1]] {
                    out.push(*c);
                    protected.push(false);
                }
                at += 1;
            }
        }
    }
    (out, protected)
}

/// 照合のために、全角の英数字と記号を半角に、半角の片仮名を全角に直した並びを作る。
///
/// 返す 2 つ目の並びは、直した文字ごとの元の位置(最後に元の長さを足してある)。
/// 半角の片仮名と濁点・半濁点の 2 文字は 1 文字になる。
fn fold_for_match(chars: &[char]) -> (Vec<char>, Vec<usize>) {
    let mut out = Vec::with_capacity(chars.len());
    let mut spans = Vec::with_capacity(chars.len() + 1);
    let mut at = 0;
    while at < chars.len() {
        spans.push(at);
        let c = chars[at];
        if ('\u{FF01}'..='\u{FF5E}').contains(&c) {
            out.push(char::from_u32(c as u32 - 0xFF01 + 0x21).unwrap_or(c));
            at += 1;
        } else if c == '\u{3000}' {
            out.push(' ');
            at += 1;
        } else if let Some(kana) = halfwidth_katakana(c) {
            match chars
                .get(at + 1)
                .and_then(|mark| with_sound_mark(kana, *mark))
            {
                Some(voiced) => {
                    out.push(voiced);
                    at += 2;
                }
                None => {
                    out.push(kana);
                    at += 1;
                }
            }
        } else {
            out.push(c);
            at += 1;
        }
    }
    spans.push(chars.len());
    (out, spans)
}

/// 半角の片仮名と記号(U+FF61〜U+FF9F)を全角にする。
fn halfwidth_katakana(c: char) -> Option<char> {
    const TABLE: &str = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン゛゜";
    let index = (c as u32).checked_sub(0xFF61)?;
    TABLE.chars().nth(index as usize)
}

/// 全角の片仮名に、後ろの濁点か半濁点を合わせた 1 文字。合わせられなければ `None`。
fn with_sound_mark(kana: char, mark: char) -> Option<char> {
    const VOICED: [(char, char); 21] = [
        ('カ', 'ガ'),
        ('キ', 'ギ'),
        ('ク', 'グ'),
        ('ケ', 'ゲ'),
        ('コ', 'ゴ'),
        ('サ', 'ザ'),
        ('シ', 'ジ'),
        ('ス', 'ズ'),
        ('セ', 'ゼ'),
        ('ソ', 'ゾ'),
        ('タ', 'ダ'),
        ('チ', 'ヂ'),
        ('ツ', 'ヅ'),
        ('テ', 'デ'),
        ('ト', 'ド'),
        ('ハ', 'バ'),
        ('ヒ', 'ビ'),
        ('フ', 'ブ'),
        ('ヘ', 'ベ'),
        ('ホ', 'ボ'),
        ('ウ', 'ヴ'),
    ];
    const SEMI_VOICED: [(char, char); 5] = [
        ('ハ', 'パ'),
        ('ヒ', 'ピ'),
        ('フ', 'プ'),
        ('ヘ', 'ペ'),
        ('ホ', 'ポ'),
    ];
    let table: &[(char, char)] = match mark {
        '\u{FF9E}' | '゛' => &VOICED,
        '\u{FF9F}' | '゜' => &SEMI_VOICED,
        _ => return None,
    };
    table
        .iter()
        .find(|(from, _)| *from == kana)
        .map(|(_, to)| *to)
}

/// 照合で同じとみなす文字か。`p` は読みや表記の文字、`t` は文字列の文字(どちらも
/// [`fold_for_match`] を通したもの)。
fn same_char(p: char, t: char) -> bool {
    if p.is_ascii() {
        return p.eq_ignore_ascii_case(&t);
    }
    // 平仮名の読みは片仮名にも当てる。
    p == t || (is_hiragana(p) && char::from_u32(p as u32 + 0x60) == Some(t))
}

/// `chars` の `at` から `from` が当たれば、当たった範囲の終わりを返す。
fn match_at(chars: &[char], at: usize, from: &[char]) -> Option<usize> {
    let skip_spaces = |mut i: usize| {
        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        i
    };
    if chars.get(at)?.is_whitespace() {
        return None;
    }
    let mut i = at;
    let mut previous: Option<char> = None;
    let mut first: Option<char> = None;
    let mut last: Option<char> = None;
    for &p in from {
        if p.is_whitespace() {
            // 書いた空白は、1 つ以上の空白か空白なしに当たる。
            i = skip_spaces(i);
            continue;
        }
        // 英数字どうしの間でなければ、文字列の中の空白を飛ばす。
        if previous.is_some_and(|prev| !(prev.is_ascii_alphanumeric() && p.is_ascii_alphanumeric()))
        {
            i = skip_spaces(i);
        }
        let t = *chars.get(i)?;
        if !same_char(p, t) {
            return None;
        }
        first.get_or_insert(t);
        last = Some(t);
        previous = Some(p);
        i += 1;
    }
    let (first, last) = (first?, last?);
    let before = at.checked_sub(1).map(|j| chars[j]);
    let after = chars.get(i).copied();
    if first.is_ascii_alphanumeric() && before.is_some_and(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if last.is_ascii_alphanumeric() && after.is_some_and(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if is_katakana(first) && before.is_some_and(|c| is_katakana(c) || c == 'ー') {
        return None;
    }
    if is_katakana(last) && after.is_some_and(|c| c == 'ー' || "ァィゥェォャュョッヮ".contains(c))
    {
        return None;
    }
    Some(i)
}

/// 続けて重複した語を 1 つにする。
///
/// 区切りから区切りまでを 1 つの語句として、読点か空白をはさんで並んだ 2 つを比べる。
/// - 同じ語句が並ぶとき(「はい、はい」)。平仮名を含む 2 文字以上の語句に限る
///   (「1、1、9」「ゼロ、ゼロ」のような数字や名前の並びは残す)。
/// - 前の語句が「は」「が」「を」で終わり、後ろの語句がそれで始まるとき(「これは、これは大事」)。
fn collapse_repeats(chars: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(chars.len());
    let mut at = 0;
    while at < chars.len() {
        if is_delimiter(chars[at]) {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let end = segment_end(chars, at);
        let next = separator_end(chars, end);
        let segment = &chars[at..end];
        if let Some(next) = next {
            let following = &chars[next..segment_end(chars, next)];
            let repeated = segment.len() >= 2
                && ((segment == following && segment.iter().any(|c| is_hiragana(*c)))
                    || (following.starts_with(segment)
                        && matches!(segment[segment.len() - 1], 'は' | 'が' | 'を')));
            if repeated {
                at = next;
                continue;
            }
        }
        out.extend_from_slice(segment);
        at = end;
    }
    out
}

/// `at` から始まる語句の終わり(次の区切りの位置)。
fn segment_end(chars: &[char], at: usize) -> usize {
    let mut end = at;
    while end < chars.len() && !is_delimiter(chars[end]) {
        end += 1;
    }
    end
}

/// `at` から読点と空白だけが続き、その先に語句があるなら、その語句の始まり。
fn separator_end(chars: &[char], at: usize) -> Option<usize> {
    let mut end = at;
    while end < chars.len() && (is_comma(chars[end]) || is_space(chars[end])) {
        end += 1;
    }
    (end > at && end < chars.len() && !is_delimiter(chars[end])).then_some(end)
}

/// 句点のない長い文に、句読点を補う文字数の下限。これより短い文は今のまま(10 秒ほどの発話)。
pub const PUNCTUATE_MIN_CHARS: usize = 60;

/// 文の終わりの言い方。後ろに句点を補う。長いものを先に試す。
const SENTENCE_ENDINGS: &[(&str, char)] = &[
    ("ませんか", '\u{FF1F}'),
    ("ですか", '\u{FF1F}'),
    ("ますか", '\u{FF1F}'),
    ("ですよね", '。'),
    ("ますよね", '。'),
    ("ください", '。'),
    ("ました", '。'),
    ("でした", '。'),
    ("ません", '。'),
    ("ですね", '。'),
    ("ますね", '。'),
    ("です", '。'),
    ("ます", '。'),
];

/// 文をつなぐ言い方。後ろに読点を補う。
const CLAUSE_ENDINGS: &[&str] = &["けれども", "けれど", "ですが", "ますが", "けど", "ので"];

/// 文の終わりやつなぎの言い方の後ろにこれが続くなら、言い方はまだ途中である
/// (「ですが」「ますので」「ですから」「ましたけど」「たいんです」など)。
fn continues_phrase(c: char) -> bool {
    matches!(
        c,
        'が' | 'け'
            | 'ね'
            | 'よ'
            | 'か'
            | 'し'
            | 'の'
            | 'と'
            | 'な'
            | 'も'
            | 'わ'
            | 'ん'
            | 'ら'
            | 'す'
            | 'ま'
            | 'で'
            | 'っ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ー'
            | '〜'
    ) || is_comma(c)
        || is_sentence_end(c)
        || is_closing_bracket(c)
}

fn is_sentence_end(c: char) -> bool {
    matches!(c, '。' | '．' | '.' | '!' | '?' | '！' | '？' | '\n')
}

/// 句点のない長い文([`PUNCTUATE_MIN_CHARS`] 文字以上)に、句読点を補う。
///
/// 音声認識が句読点を付けないと、長い発話が句点も読点もない一続きの文字列になり、
/// 言語モデルが使えないときはそのまま貼り付けられる。文の終わりの言い方(「です」「ます」
/// 「ください」など)の後ろに句点か疑問符を、つなぎの言い方(「けど」「ので」など)の後ろに
/// 読点を補う。文字を除いたり置き換えたりはしない。短い文は今のまま残す(言語モデルが補う)。
fn punctuate(chars: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(chars.len() + chars.len() / 10);
    let mut start = 0;
    while start < chars.len() {
        let mut end = start;
        while end < chars.len() && !is_sentence_end(chars[end]) {
            end += 1;
        }
        let sentence = &chars[start..end];
        let visible = sentence.iter().filter(|c| !c.is_whitespace()).count();
        if visible >= PUNCTUATE_MIN_CHARS {
            punctuate_sentence(sentence, &mut out);
        } else {
            out.extend_from_slice(sentence);
        }
        if end < chars.len() {
            out.push(chars[end]);
        }
        start = end + 1;
    }
    out
}

fn punctuate_sentence(sentence: &[char], out: &mut Vec<char>) {
    for (index, &c) in sentence.iter().enumerate() {
        out.push(c);
        let next = sentence[index + 1..]
            .iter()
            .copied()
            .find(|c| !is_space(*c));
        if next.is_some_and(continues_phrase) {
            continue;
        }
        let before = &sentence[..=index];
        let ends_with = |phrase: &str| {
            let phrase: Vec<char> = phrase.chars().collect();
            before.ends_with(&phrase)
        };
        if let Some(&(phrase, mark)) = SENTENCE_ENDINGS
            .iter()
            .find(|(phrase, _)| ends_with(phrase))
        {
            // 「ますます」は副詞である。
            if !ends_with(&phrase.repeat(2)) {
                out.push(mark);
            }
        } else if next.is_some() && CLAUSE_ENDINGS.iter().any(|phrase| ends_with(phrase)) {
            out.push('、');
        }
    }
}

/// 読点や空白の重なりを整える。
fn tidy(chars: &[char]) -> String {
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    for &c in chars {
        let last_visible = out.iter().rev().copied().find(|c| !c.is_whitespace());
        match c {
            '、' | '，' => {
                // 文頭の読点と、読点や句点に続く読点は除く。
                if !matches!(last_visible, None | Some('、' | '，' | '。')) {
                    out.push(c);
                }
            }
            '。' => {
                // 句点の前の読点は除く。文頭の句点と、重なった句点も除く。
                if matches!(last_visible, Some('、' | '，')) {
                    while out.last().is_some_and(|c| c.is_whitespace()) {
                        out.pop();
                    }
                    out.pop();
                    out.push(c);
                } else if !matches!(last_visible, None | Some('。')) {
                    out.push(c);
                }
            }
            ' ' | '\u{3000}' => {
                if out.last() != Some(&c) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    let text: String = out.into_iter().collect();
    text.trim()
        .trim_end_matches(['、', '，'])
        .trim_end()
        .to_string()
}

fn skip_spaces(chars: &[char], mut at: usize) -> usize {
    while at < chars.len() && is_space(chars[at]) {
        at += 1;
    }
    at
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\u{3000}' | '\t')
}

fn is_comma(c: char) -> bool {
    matches!(c, '、' | '，' | ',')
}

fn is_opening_bracket(c: char) -> bool {
    matches!(c, '「' | '『' | '（' | '(' | '【' | '[' | '"' | '“')
}

fn is_closing_bracket(c: char) -> bool {
    matches!(c, '」' | '』' | '）' | ')' | '】' | ']' | '"' | '”')
}

/// 語句の区切り(空白、句読点、括弧)。
fn is_delimiter(c: char) -> bool {
    c.is_whitespace()
        || is_comma(c)
        || is_opening_bracket(c)
        || is_closing_bracket(c)
        || matches!(
            c,
            '。' | '．'
                | '.'
                | '!'
                | '?'
                | '！'
                | '？'
                | '…'
                | '‥'
                | '・'
                | ':'
                | ';'
                | '：'
                | '；'
        )
}

fn is_hiragana(c: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&c)
}

fn is_katakana(c: char) -> bool {
    ('\u{30A1}'..='\u{30FA}').contains(&c)
}

fn is_bare_vowel(c: char) -> bool {
    matches!(c, 'あ' | 'い' | 'う' | 'え' | 'お')
}

/// 平仮名の母音。
fn vowel_of(c: char) -> Option<char> {
    const ROWS: [(char, &str); 5] = [
        ('あ', "あぁかがさざただなはばぱまやゃらわ"),
        ('い', "いぃきぎしじちぢにひびぴみり"),
        ('う', "うぅくぐすずつづぬふぶぷむゆゅる"),
        ('え', "えぇけげせぜてでねへべぺめれ"),
        ('お', "おぉこごそぞとどのほぼぽもよょろを"),
    ];
    ROWS.iter()
        .find(|(_, row)| row.contains(c))
        .map(|(vowel, _)| *vowel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules_text(raw: &str) -> String {
        create()
            .format(&RawText::new(raw), &UserDictionary::default())
            .unwrap()
            .as_str()
            .to_string()
    }

    #[test]
    fn long_text_without_punctuation_gets_punctuation() {
        let raw = "これはちょっと相談なんですけど基本的にプロジェクトのリポジトリのルートでマイカサーブとかやってマイカ起動すると思うんですけどそうじゃなくてどこからでも起動できるようにしたいんですよねこの三つについて案を出してもらえますかあとこれは急ぎではないので来週くらいまでに方針がまとまればいいです";
        assert_eq!(
            rules_text(raw),
            "これはちょっと相談なんですけど、基本的にプロジェクトのリポジトリのルートでマイカサーブとかやってマイカ起動すると思うんですけど、そうじゃなくてどこからでも起動できるようにしたいんですよね。この三つについて案を出してもらえますか\u{FF1F}あとこれは急ぎではないので、来週くらいまでに方針がまとまればいいです。"
        );
    }

    #[test]
    fn short_or_punctuated_text_is_not_punctuated() {
        // 短い文は、言語モデルに任せる。
        assert_eq!(
            rules_text("明日は会議ですけど資料はまだです"),
            "明日は会議ですけど資料はまだです"
        );
        // 句点の後ろの短い文には補わない。
        let raw = format!("{}です。短いですけど", "あ".repeat(70));
        assert_eq!(rules_text(&raw), raw);
        // 言い方の途中(「ますます」「ですから」「ませんでしたので」)には補わない。
        let raw = format!(
            "{}ますます良くなるのですから問題ありませんでしたので続けます",
            "い".repeat(50)
        );
        assert_eq!(
            rules_text(&raw),
            format!(
                "{}ますます良くなるのですから問題ありませんでしたので、続けます。",
                "い".repeat(50)
            )
        );
    }

    #[test]
    fn default_list_has_no_empty_or_repeated_word() {
        assert_eq!(FillerList::default().words().len(), DEFAULT_FILLERS.len());
    }

    #[test]
    fn customized_list_adds_and_removes_words() {
        let list = FillerList::customized(
            &["ていうか".to_string(), " ".to_string(), "えー".to_string()],
            &["まあ".to_string(), "ない語".to_string()],
        );
        assert!(list.words().contains(&"ていうか".to_string()));
        assert!(!list.words().contains(&"まあ".to_string()));
        assert_eq!(list.words().len(), DEFAULT_FILLERS.len());
    }

    #[test]
    fn settings_add_and_remove_fillers_and_can_be_undone() {
        let mut rules = create();
        let dictionary = UserDictionary::default();
        let raw = RawText::new("えー、明日はほらー会議です");
        let before = rules.format(&raw, &dictionary).unwrap();
        assert_eq!(before.as_str(), "明日はほらー会議です");

        let mut config = Config::default();
        config.rules.fillers_add = vec!["ほらー".to_string()];
        config.rules.fillers_remove = vec!["えー".to_string()];
        rules.configure(&config).unwrap();
        let after = rules.format(&raw, &dictionary).unwrap();
        assert!(after.as_str().starts_with("えー"));
        assert!(!after.as_str().contains("ほらー"));

        // 設定を戻すと、既定の一覧に戻る。
        rules.configure(&Config::default()).unwrap();
        assert_eq!(rules.format(&raw, &dictionary).unwrap(), before);
    }

    #[test]
    fn vowels() {
        assert_eq!(vowel_of('ね'), Some('え'));
        assert_eq!(vowel_of('を'), Some('お'));
        assert_eq!(vowel_of('ん'), None);
    }
}
