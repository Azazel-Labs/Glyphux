use super::*;

const UNICODE: LineBreaking = LineBreaking {
    strictness: Strictness::Strict,
    words: WordBreaking::Normal,
    chinese_or_japanese: false,
};

/// `text` with a `|` wherever a line may end in it.
fn broken(text: &str, rules: LineBreaking) -> String {
    let mut out = String::new();
    let mut from = 0;
    for (at, _) in Breaks::new(text, Some(|_| rules)) {
        out.push_str(&text[from..at]);
        out.push(if at < text.len() { '|' } else { '.' });
        from = at;
    }
    assert_eq!(from, text.len());
    out.pop();
    out
}

fn strict(text: &str) -> String {
    broken(text, UNICODE)
}

#[test]
fn unicodes_own_cases_all_pass() {
    let cases = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/line-break-cases.txt");
    let cases = std::fs::read_to_string(cases).unwrap();
    let (mut count, mut wrong) = (0, Vec::new());
    for case in cases.lines().filter(|l| !l.starts_with('#')) {
        let (mut text, mut want) = (String::new(), Vec::new());
        for word in case.split_whitespace() {
            if word == "/" {
                want.push(text.len());
            } else {
                text.push(char::from_u32(u32::from_str_radix(word, 16).unwrap()).unwrap());
            }
        }
        want.push(text.len());
        let plain = Breaks::new(&text, None::<fn(usize) -> LineBreaking>).map(|(at, _)| at);
        let ruled = Breaks::new(&text, Some(|_| UNICODE)).map(|(at, _)| at);
        if !plain.eq(want.iter().copied()) || !ruled.eq(want.iter().copied()) {
            wrong.push(case);
        }
        count += 1;
    }
    assert!(wrong.is_empty(), "{} of {count} wrong: {wrong:#?}", wrong.len());
    assert!(count > 19_000);
}

#[test]
fn lines_must_end_after_line_breaks_and_at_the_end() {
    let breaks: Vec<_> = Breaks::new("a b\r\nc", None::<fn(usize) -> LineBreaking>).collect();
    assert_eq!(breaks, [(2, Break::May), (5, Break::Must), (6, Break::Must)]);
    assert_eq!(Breaks::new("", None::<fn(usize) -> LineBreaking>).count(), 0);
    assert!(line_breaks("a b\r\nc", UNICODE).eq([(2, false), (5, false), (6, false)]));
}

#[test]
fn everyday_text() {
    assert_eq!(
        strict("Hello world, it's 3/4 of 1,250.50!"),
        "Hello |world, |it's |3/4 |of |1,250.50!"
    );
    assert_eq!(
        strict("well-known e-mail -5 --flag"),
        "well-|known |e-|mail |-5 |--|flag"
    );
    assert_eq!(
        strict("(see $10 (now) \u{201c}here\u{201d})"),
        "(see |$10 |(now) |\u{201c}here\u{201d})"
    );
    assert_eq!(strict("https://example.com/a/b"), "https://|example.com/|a/|b");
    assert_eq!(
        strict("no\u{a0}break a\u{200b}b a\u{2060}b"),
        "no\u{a0}break |a\u{200b}|b |a\u{2060}b"
    );
    assert_eq!(strict("日本語。「はい」と"), "日|本|語。|「は|い」|と");
    // Flags and families stay whole.
    assert_eq!(strict("🇫🇷🇩🇪👩\u{200d}👧👍🏽"), "🇫🇷|🇩🇪|👩\u{200d}👧|👍🏽");
}

#[test]
fn keep_all_keeps_letters_of_any_script_together() {
    let keep = |text| {
        broken(
            text,
            LineBreaking {
                words: WordBreaking::KeepAll,
                ..UNICODE
            },
        )
    };
    assert_eq!(strict("한국어 단어"), "한|국|어 |단|어");
    assert_eq!(keep("한국어 단어"), "한국어 |단어");
    assert_eq!(
        keep("그는 \"왕복 표(일반석)는 1,250원입니다.\"라고"),
        "그는 |\"왕복 |표(일반석)는 |1,250원입니다.\"라고"
    );
    // Punctuation and spaces still let lines end, as do hyphens in words.
    assert_eq!(keep("字字、字字　字字"), "字字、|字字　|字字");
    assert_eq!(keep("中文english中文，中文"), "中文english中文，|中文");
    assert_eq!(keep("AB-CD 佐々木ォ"), "AB-|CD |佐々木ォ");
}

#[test]
fn break_all_parts_letters_but_not_punctuation() {
    let rules = LineBreaking {
        words: WordBreaking::BreakAll,
        ..UNICODE
    };
    let all = |text| broken(text, rules);
    assert_eq!(all("ab cd... e/f"), "a|b |c|d... |e/|f");
    assert_eq!(all("a\u{a0}b フォ 12"), "a\u{a0}b |フ|ォ |1|2");
    assert_eq!(all("e\u{301}a"), "e\u{301}|a");
    // Only where a cluster ends, which is for the one who shapes the text to say.
    let kinds: Vec<_> = Breaks::new("ab字", Some(|_| rules)).map(|(_, kind)| kind).collect();
    assert_eq!(kinds, [Break::Letters, Break::May, Break::Must]);
}

#[test]
fn how_strict_says_what_starts_a_line_of_japanese() {
    let rules = |strictness, chinese_or_japanese| LineBreaking {
        strictness,
        chinese_or_japanese,
        ..UNICODE
    };
    // Whether a line may start with `c`, after an ideograph and before another.
    let starts = |c: char, rules| broken(&format!("文{c}字"), rules).starts_with("文|");
    let check = |chars: &str, strict: [bool; 2], normal: [bool; 2], loose: [bool; 2]| {
        for c in chars.chars() {
            for (strictness, want) in [
                (Strictness::Strict, strict),
                (Strictness::Normal, normal),
                (Strictness::Loose, loose),
            ] {
                let got = [false, true].map(|cj| starts(c, rules(strictness, cj)));
                assert_eq!(
                    got,
                    want,
                    "U+{:04X} {strictness:?}, in other text and in Japanese",
                    u32::from(c)
                );
            }
        }
    };
    let (never, always, japanese) = ([false; 2], [true; 2], [false, true]);
    // Small kana and the prolonged sound mark, iteration marks, leaders, hyphens.
    check("ぁぃっゃァヮヶーㇰｧｰ", never, never, always);
    check("々〻ゝゞヽヾ", never, never, always);
    check("\u{2025}\u{2026}", never, never, always);
    check("\u{2010}\u{2013}", never, never, always);
    check("〜゠", never, japanese, japanese);
    check("・：；･‼⁇⁈⁉！？", never, never, japanese);
    check("°‰′″℃％￠", never, never, japanese);
    check("、。」）", never, never, never);

    let ends = |c: char, rules| broken(&format!("文{c}字"), rules).ends_with("|字");
    for c in "€№＄￡￥".chars() {
        assert!(!ends(c, rules(Strictness::Strict, true)) && !ends(c, rules(Strictness::Loose, false)));
        assert!(ends(c, rules(Strictness::Loose, true)));
    }
    // Text in letters keeps its hyphens and ellipses.
    let text = "wait\u{2026} well\u{2013}known";
    assert_eq!(broken(text, rules(Strictness::Loose, true)), strict(text));
}

#[test]
fn each_part_of_a_text_breaks_its_own_way() {
    let text = "字字字字";
    let keep = |at| LineBreaking {
        words: if at < 6 {
            WordBreaking::KeepAll
        } else {
            WordBreaking::Normal
        },
        ..UNICODE
    };
    let breaks: Vec<_> = Breaks::new(text, Some(keep)).map(|(at, _)| at).collect();
    assert_eq!(breaks, [6, 9, 12]);
}

#[test]
fn the_quick_way_over_plain_text_changes_nothing() {
    // One or two characters of each class, the usual ones more often.
    let some: Vec<char> = "\u{1100}\u{1161}\u{11a8}aaaZ字字かァ々가각각   \t\n\r5.,:;/()（）[]!?-\u{2010}\u{2013}\u{2014}\u{200b}\u{200d}\u{200d}\
        \u{301}\u{301}\u{2060}\u{a0}\u{fffc}\u{b4}\u{2026}、。・“”«»\"$%€אב🇫🇷👍🏽🏽\u{1b05}\u{1bc0}\u{1bf3}\u{25cc}\u{1f8ff}\u{85}"
        .chars()
        .collect();
    let mut seed = 1u32;
    let mut random = |below: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % below
    };
    for _ in 0..20_000 {
        let text: String = (0..random(24)).map(|_| some[random(some.len())]).collect();
        let quick = Breaks::new(&text, None::<fn(usize) -> LineBreaking>);
        assert!(quick.eq(Breaks::new(&text, Some(|_| UNICODE))), "{text:?}");
    }
}
