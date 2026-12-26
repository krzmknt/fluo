//! 規則整形の、入力と期待する出力の組の表。

use std::time::{Duration, Instant};

use fluo_core::{DictionaryEntry, RawText, UserDictionary};
use fluo_rules::{create, create_with, FillerList, DEFAULT_FILLERS};

fn entry(word: &str, readings: &[&str]) -> DictionaryEntry {
    DictionaryEntry {
        word: word.to_string(),
        readings: readings.iter().map(|r| r.to_string()).collect(),
    }
}

/// 表のテストで使うユーザー辞書。
fn dictionary() -> UserDictionary {
    UserDictionary {
        entries: vec![
            entry("Fluo", &["フルオ", "ふるお", "fluo"]),
            entry("Kubernetes", &["クバネティス", "クーベネティス"]),
            entry("API", &["えーぴーあい"]),
            entry("胡桃沢", &["くるみざわ"]),
            entry("Mica", &["マイカ"]),
            entry("あのーず", &[]),
        ],
    }
}

fn run(fillers: FillerList, dictionary: &UserDictionary, input: &str) -> String {
    create_with(fillers)
        .format(&RawText::new(input), dictionary)
        .unwrap()
        .into_string()
}

fn check(name: &str, dictionary: &UserDictionary, cases: &[(&str, &str)]) {
    let mut failures = Vec::new();
    for (input, expected) in cases {
        let actual = run(FillerList::default(), dictionary, input);
        if actual != *expected {
            failures.push(format!(
                "  入力: {:?}\n  期待: {:?}\n  実際: {:?}",
                input, expected, actual
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{}: {} 件が期待と違う\n{}",
        name,
        failures.len(),
        failures.join("\n\n")
    );
}

/// フィラーを除く例。
const REMOVES: &[(&str, &str)] = &[
    ("えー、今日は会議があります。", "今日は会議があります。"),
    (
        "えーと、明日の予定を確認します。",
        "明日の予定を確認します。",
    ),
    ("えっと、資料を送ります。", "資料を送ります。"),
    ("えーっと、少し待ってください。", "少し待ってください。"),
    ("えっとー、次の議題です。", "次の議題です。"),
    ("ええと、確認します。", "確認します。"),
    (
        "あのー、すみません、質問があります。",
        "すみません、質問があります。",
    ),
    ("あの、すみません。", "すみません。"),
    ("あのう、少しよろしいですか。", "少しよろしいですか。"),
    (
        "その、昨日の件ですが、確認しました。",
        "昨日の件ですが、確認しました。",
    ),
    ("そのー、予算の話です。", "予算の話です。"),
    ("まあ、それでいいと思います。", "それでいいと思います。"),
    ("ま、いいでしょう。", "いいでしょう。"),
    ("なんか、音が小さいです。", "音が小さいです。"),
    ("うーん、難しいですね。", "難しいですね。"),
    ("んー、どうしましょう。", "どうしましょう。"),
    ("あー、なるほど、わかりました。", "なるほど、わかりました。"),
    ("今日は、えー、会議があります。", "今日は、会議があります。"),
    ("今日はえーと、会議があります。", "今日は、会議があります。"),
    ("資料をあのー確認してください。", "資料を確認してください。"),
    ("えー、あのー、まあ、進めましょう。", "進めましょう。"),
    ("えーあのー会議を始めます。", "会議を始めます。"),
    ("まあ、その、難しいですね。", "難しいですね。"),
    ("今日は、あのー、えーと、晴れです。", "今日は、晴れです。"),
    (
        "会議は3時からです。えー、場所は第2会議室です。",
        "会議は3時からです。場所は第2会議室です。",
    ),
    ("はい。あの、それで大丈夫です。", "はい。それで大丈夫です。"),
    ("えー 今日は晴れです", "今日は晴れです"),
    (
        "それで、なんていうか、少し不安です。",
        "それで、少し不安です。",
    ),
    ("あのですね、納期が厳しいです。", "納期が厳しいです。"),
    ("えーとですね、来週に延期します。", "来週に延期します。"),
    ("報告は以上です、えー。", "報告は以上です。"),
    ("えー。", ""),
    ("えー、あのー、", ""),
];

/// フィラーと同じ形の語を残す例。入力がそのまま出力になる。
const KEEPS: &[&str] = &[
    "あの人は先生です。",
    "あの頃はよかった。",
    "あのね、明日は休みます。",
    "あのうえに置いてください。",
    "その本を取ってください。",
    "そのまま進めてください。",
    "そのうち終わります。",
    "その他の項目は省略します。",
    "そのとおりです。",
    "まあまあの出来です。",
    "まあ大丈夫でしょう。",
    "まあね、そういうこともある。",
    "それはまあ、そうですね。",
    "なんか変だ。",
    "なんかあったら連絡してください。",
    "なんかいも確認しました。",
    "何かあったら言ってください。",
    "えーっ、本当ですか。",
    "えー！すごい。",
    "ねえー、聞いて。",
    "いえーい、やった。",
    "はえーな、もう着いたのか。",
    "えーん、と泣いた。",
    "あーあ、やってしまった。",
    "あーん、と口を開けた。",
    "うーんと悩んだ末に決めた。",
    "「えー」と言った。",
    "えーぴーあいを呼びます。",
    "ええ、そうです。",
    "こう、手を動かします。",
    "カレーとコーヒーを注文しました。",
    "エーアイの話をします。",
];

/// ユーザー辞書の置換。表のテストで使うユーザー辞書で確かめる。
const DICTIONARY: &[(&str, &str)] = &[
    ("フルオを起動します。", "Fluoを起動します。"),
    ("ふるおを起動します。", "Fluoを起動します。"),
    ("fluo is running", "Fluo is running"),
    ("FLUO を使う", "Fluo を使う"),
    ("superfluous text", "superfluous text"),
    ("Fluoを起動します。", "Fluoを起動します。"),
    (
        "クバネティスの設定を変えます。",
        "Kubernetesの設定を変えます。",
    ),
    ("えーぴーあいを呼びます。", "APIを呼びます。"),
    ("くるみざわさんに連絡します。", "胡桃沢さんに連絡します。"),
    ("マイカにタスクを書く。", "Micaにタスクを書く。"),
    ("あのーずのライブに行く。", "あのーずのライブに行く。"),
    (
        "えー、フルオとクーベネティスを使います。",
        "FluoとKubernetesを使います。",
    ),
    ("フルオは、フルオは速い。", "Fluoは速い。"),
];

/// 利用者が書くとおりのユーザー辞書(英字の表記に英字の読みを付けていない)。
fn user_dictionary() -> UserDictionary {
    UserDictionary {
        entries: vec![
            entry("Fluo", &["フルオ", "ふるお"]),
            entry("Mica", &["マイカ"]),
            entry("whisper.cpp", &["ウィスパーシーピーピー"]),
            entry("Claude Code", &["クロードコード"]),
            entry("Kubernetes", &[]),
            entry("胡桃沢", &["くるみざわ"]),
        ],
    }
}

/// 音声認識が返しうる表記ゆれ。登録の表記に直す。
const VARIANTS: &[(&str, &str)] = &[
    ("フルオを起動します。", "Fluoを起動します。"),
    ("ふるおを起動します。", "Fluoを起動します。"),
    // 平仮名の読みは片仮名にも当てる。片仮名の読みは平仮名には当てない(「まいかい」を壊さない)。
    ("マイカに書く。", "Micaに書く。"),
    ("クルミザワさんに連絡します。", "胡桃沢さんに連絡します。"),
    ("まいかいの会議", "まいかいの会議"),
    // 半角の片仮名と全角の英数字。
    ("ﾌﾙｵを起動します。", "Fluoを起動します。"),
    ("Ｆｌｕｏを起動します。", "Fluoを起動します。"),
    // 英字の大文字と小文字。英字の語の途中にはかけない。
    ("fluo を起動します。", "Fluo を起動します。"),
    ("FLUO を起動します。", "Fluo を起動します。"),
    ("kubernetes の設定", "Kubernetes の設定"),
    ("superfluous text", "superfluous text"),
    ("claude code で書く", "Claude Code で書く"),
    ("Whisper.CPP を使う", "whisper.cpp を使う"),
    // 語の中の空白。
    ("フル オを起動します。", "Fluoを起動します。"),
    ("クロード コードで書く。", "Claude Codeで書く。"),
    ("Claude  Code で書く", "Claude Code で書く"),
    // 片仮名の読みは、長い片仮名の語の一部にはかけない。
    ("フルオートで撮る。", "フルオートで撮る。"),
    ("フル オーダーで作る。", "フル オーダーで作る。"),
    ("マイカーで行く。", "マイカーで行く。"),
    ("ジャマイカに行く。", "ジャマイカに行く。"),
    // 登録の表記そのもの。
    ("Fluoを起動します。", "Fluoを起動します。"),
];

#[test]
fn absorbs_variants_of_dictionary_words() {
    check("ユーザー辞書の表記ゆれ", &user_dictionary(), VARIANTS);
}

/// 続けて重複した語。
const REPEATS: &[(&str, &str)] = &[
    ("これは、これは大事な点です。", "これは大事な点です。"),
    ("これは、これは、大事な点です。", "これは、大事な点です。"),
    ("私が、私が担当します。", "私が担当します。"),
    ("はい、はい、わかりました。", "はい、わかりました。"),
    ("資料を、えー、資料を送ります。", "資料を送ります。"),
    ("そして そして 次に進みます", "そして 次に進みます"),
    ("明日は、明日は、明日は休みです。", "明日は休みです。"),
    // 重複に見えても、1 つにすると意味が変わりうるものは残す。
    ("これはこれは、ようこそ。", "これはこれは、ようこそ。"),
    ("東京、東京都の順に書く。", "東京、東京都の順に書く。"),
    ("1、1、9に電話する。", "1、1、9に電話する。"),
    ("ゼロ、ゼロ、ナナです。", "ゼロ、ゼロ、ナナです。"),
];

/// 何も変えない例と、読点や空白の重なりを整える例。
const PLAIN: &[(&str, &str)] = &[
    ("今日は会議があります。", "今日は会議があります。"),
    (
        "明日の10時に、駅前で会いましょう。",
        "明日の10時に、駅前で会いましょう。",
    ),
    ("売上は前年比120%でした。", "売上は前年比120%でした。"),
    (
        "第一に品質、第二に速度です。",
        "第一に品質、第二に速度です。",
    ),
    ("Rust で書いたツールです。", "Rust で書いたツールです。"),
    ("Hello, world.", "Hello, world."),
    ("はい。", "はい。"),
    ("", ""),
    ("  今日は晴れです。 \n", "今日は晴れです。"),
    ("今日は、、晴れです。", "今日は、晴れです。"),
    ("えー、、今日は晴れです。", "今日は晴れです。"),
    ("今日は  晴れです", "今日は 晴れです"),
];

#[test]
fn removes_fillers() {
    check("フィラーを除く例", &UserDictionary::default(), REMOVES);
}

#[test]
fn keeps_words_shaped_like_fillers() {
    let cases: Vec<(&str, &str)> = KEEPS.iter().map(|text| (*text, *text)).collect();
    check(
        "フィラーと同じ形の語を残す例",
        &UserDictionary::default(),
        &cases,
    );
}

#[test]
fn replaces_with_user_dictionary() {
    check("ユーザー辞書の置換", &dictionary(), DICTIONARY);
}

#[test]
fn collapses_repeated_words() {
    check("続けて重複した語", &dictionary(), REPEATS);
}

#[test]
fn leaves_plain_text_and_tidies_punctuation() {
    check("何も変えない例", &UserDictionary::default(), PLAIN);
}

#[test]
fn table_is_large_enough() {
    let total = REMOVES.len() + KEEPS.len() + DICTIONARY.len() + REPEATS.len() + PLAIN.len();
    assert!(total >= 60, "表は {} 件しかない", total);
    assert!(KEEPS.len() >= 20, "残す例は {} 件しかない", KEEPS.len());
}

#[test]
fn works_with_empty_filler_list_and_empty_dictionary() {
    let empty = UserDictionary::default();
    assert_eq!(
        run(FillerList::empty(), &empty, "えー、あの、フルオです。"),
        "えー、あの、フルオです。"
    );
    // フィラーの一覧が空でも、ユーザー辞書の置換と重複の整理は働く。
    assert_eq!(
        run(
            FillerList::empty(),
            &dictionary(),
            "えー、これは、これはフルオです。"
        ),
        "えー、これはFluoです。"
    );
}

#[test]
fn filler_list_can_be_changed() {
    let empty = UserDictionary::default();
    let fillers = FillerList::customized(&["ていうか".to_string()], &["まあ".to_string()]);
    assert_eq!(
        run(
            fillers.clone(),
            &empty,
            "ていうか、まあ、えー、明日にします。"
        ),
        "まあ、明日にします。"
    );
    // 足した語も、読点で区切られていなければ残す。
    assert_eq!(
        run(fillers, &empty, "ていうか明日にします。"),
        "ていうか明日にします。"
    );
    // 既定の一覧は変わらない。
    assert_eq!(
        run(
            FillerList::default(),
            &empty,
            "ていうか、まあ、明日にします。"
        ),
        "ていうか、明日にします。"
    );
    assert_eq!(FillerList::default().words().len(), DEFAULT_FILLERS.len());
}

#[test]
fn dictionary_can_change_between_calls() {
    let mut rules = create();
    let raw = RawText::new("えー、フルオを使います。");
    let first = rules.format(&raw, &UserDictionary::default()).unwrap();
    assert_eq!(first.as_str(), "フルオを使います。");
    let second = rules.format(&raw, &dictionary()).unwrap();
    assert_eq!(second.as_str(), "Fluoを使います。");
    let changed = UserDictionary {
        entries: vec![entry("FLUO", &["フルオ"]), entry("空", &[""])],
    };
    let third = rules.format(&raw, &changed).unwrap();
    assert_eq!(third.as_str(), "FLUOを使います。");
}

/// 60 秒の発話にあたる、約 350 文字の生テキスト。
fn long_raw_text() -> String {
    let unit = "えー、今日はですね、あのー、フルオの進み具合を、まあ、報告します。\
                これは、これは大事な点ですが、あの人が言うには、なんか変だということで、\
                えーと、クバネティスの設定をそのまま使うのは、まあまあ危ないそうです。";
    let mut text = String::new();
    while text.chars().count() < 350 {
        text.push_str(unit);
    }
    text
}

#[test]
fn same_input_gives_same_output() {
    let text = long_raw_text();
    let first = run(FillerList::default(), &dictionary(), &text);
    for _ in 0..5 {
        assert_eq!(run(FillerList::default(), &dictionary(), &text), first);
    }
    assert!(first.starts_with(
        "今日はですね、Fluoの進み具合を、報告します。\
         これは大事な点ですが、あの人が言うには、なんか変だということで、\
         Kubernetesの設定をそのまま使うのは、まあまあ危ないそうです。"
    ));
}

#[test]
fn finishes_within_ten_milliseconds() {
    let text = long_raw_text();
    assert!(text.chars().count() >= 350);
    // ユーザー辞書が大きくても条件を満たすことを確かめる。
    let mut dictionary = dictionary();
    for i in 0..200 {
        dictionary.entries.push(DictionaryEntry {
            word: format!("用語{}", i),
            readings: vec![format!("ようご{}", i), format!("ヨウゴ{}", i)],
        });
    }
    let mut rules = create();
    let raw = RawText::new(text);
    // 他の処理に邪魔された回を除くため、複数回のうち最も速い回で確かめる。
    let fastest = (0..10)
        .map(|_| {
            let started = Instant::now();
            rules.format(&raw, &dictionary).unwrap();
            started.elapsed()
        })
        .min()
        .unwrap();
    println!("規則整形の処理時間: {:?}", fastest);
    assert!(
        fastest < Duration::from_millis(10),
        "規則整形に {:?} かかった",
        fastest
    );
}
