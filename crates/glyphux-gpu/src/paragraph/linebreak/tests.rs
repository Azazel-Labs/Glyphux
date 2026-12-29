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
        \u{301}\u{301}\u{2060}\u{a0}\u{fffc}\u{b4}\u{2026}、。・“”«»\"$%€אב🇫🇷👍🏽🏽\u{1b05}\u{1bc0}\u{1bf3}\u{25cc}\u{1f8ff}\u{85}กาไทยๆ้ລາວខ្មែរမြန်"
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

#[cfg(feature = "words")]
mod words {
    use super::*;
    /// The first article of the Universal Declaration of Human Rights, in part, in each script whose words are found: they are
    /// the ones ICU4X finds.
    const ARTICLE: [&str; 4] = [
        "มนุษย์|ทั้งหลาย|เกิด|มา|มี|อิสระ|และ|เสมอ|ภาค|กัน|ใน|เกียรติศักดิ์|และ|สิทธิ |ต่าง|มี|เหตุผล|และ|มโน|ธรรม |และ|ควร|ปฏิบัติ|ต่อ|กัน|ด้วย|\
     เจตนารมณ์|แห่ง|ภราดรภาพ",
        "ມະນຸດ|ທຸກ|ຄົນ|ເກີດ|ມາ|ມີ|ກຽດ|ສັກສີ, |ສິດທິ, |ເສລີ|ພາບ |ແລະ |ຄວາມ|ສະເໝີ|ພາບ|ເທົ່າ|ທຽມ|ກັນ.",
        "មនុស្ស|ទាំងអស់ |កើត|មក|មាន|សេរីភាព |និង|សមភាព |ក្នុង|ផ្នែក|សេចក្ដីថ្លៃថ្នូរ|និង|សិទ្ធិ។",
        "လူ|တိုင်း|သည် |တူ|ညီ |လွတ်လပ်|သော |ဂုဏ်သိက္ခာ|ဖြင့် |လည်း|ကောင်း၊ |တူ|ညီ|လွတ်လပ်|သော |အခွင့်အရေး|များ|ဖြင့် |လည်း|ကောင်း၊ |မွေး|ဖွား|\
     လာ|သူ|များ |ဖြစ်သည်။",
    ];

    #[test]
    fn scripts_without_spaces_break_between_their_words() {
        // Those of ICU4X's own tests, but for the last three.
        let others = [
            "ภาษา|ไทย|ภาษา|ไทย",
            "မြန်|မာ|ဘာသာ|စကား",
            "မြန်မာစာ|မြန်မာစာ|မြန်မာ|စာ",
            "ភាសា|ខ្មែរ|ភាសាខ្មែរ|ភាសាខ្មែរ",
            "អស់ |នឹង |មាន",
            "ພາສາ|ລາວ|ພາສາ|ລາວ|ພາສາ|ລາວ",
            "ภาษา|ไทย|龟|山|岛",
            "こ|ん|に|ち|は|世|界|ภาษา|ไทย",
            "ไทย!",
            "ไทย, |ไทย",
            "“ไทย”",
            "ไทย-|ไทย",
            "ไทย\u{200b}|ไทย",
            "ไทย\u{a0}ไทย",
            "ก\u{2060}รุ\u{2060}ง",
            "ไทยabc",
            "ปี๒๕๖๘ |๒๕๖๘ปี",
            "ภาษา|ไทยລາວ",
            "ไ",
            "\u{e49}\u{e49}ก",
        ];
        for want in ARTICLE.into_iter().chain(others) {
            let text = want.replace('|', "");
            assert_eq!(strict(&text), want);
            let plain = Breaks::new(&text, None::<fn(usize) -> LineBreaking>);
            assert!(plain.eq(Breaks::new(&text, Some(|_| UNICODE))), "{text}");
            // As CSS has it, `keep-all` changes nothing about these words.
            let keep = LineBreaking {
                words: WordBreaking::KeepAll,
                ..UNICODE
            };
            if text.chars().all(|c| is_letter(c) || c == ' ') {
                assert_eq!(broken(&text, keep), want);
            }
        }
        let all = LineBreaking {
            words: WordBreaking::BreakAll,
            ..UNICODE
        };
        assert_eq!(broken("ภาษา", all), "ภ|า|ษ|า");
    }

    #[test]
    fn a_syllable_never_breaks_whatever_a_network_says() {
        // Where ICU4X does break.
        for text in ["ផ្សេងៗនៅក្នុង", "នីមួយៗ"] {
            assert!(!strict(text).contains("|ៗ"), "{}", strict(text));
        }
        assert_eq!(strict("ໂມຣົກໂກ"), "ໂມ|ຣົກ|ໂກ");
        // Letters in any order: no line starts with a mark, or with what ends a syllable, or ends with what starts one.
        let mut seed = 7u32;
        for (first, count) in [(0xe01, 78), (0xe81, 95), (0x1780, 94), (0x1000, 160)] {
            for _ in 0..200 {
                let mut random = || {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    char::from_u32(first + (seed >> 8) % count).unwrap()
                };
                let text: String = (0..40).map(|_| random()).filter(|&c| is_letter(c)).collect();
                for (at, _) in line_breaks(&text, UNICODE).filter(|&(at, _)| at < text.len()) {
                    let (a, b) = (
                        text[..at].chars().next_back().unwrap(),
                        text[at..].chars().next().unwrap(),
                    );
                    assert!(class(b) & CLASS != CM, "{text:?} at {at}");
                    assert!(!"เแโใไເແໂໃໄ\u{1039}\u{17d2}".contains(a), "{text:?} at {at}");
                    assert!(!"ะาำๅๆະາຳຽໆៗ".contains(b), "{text:?} at {at}");
                }
            }
        }
    }

    #[test]
    fn a_long_text_without_spaces_is_read_in_parts() {
        for article in ARTICLE {
            // Without its spaces and punctuation, and longer than a network reads at once.
            let words: String = article.chars().filter(|&c| is_letter(c)).collect();
            let times = 10_000 / words.len();
            let text = words.repeat(times);
            let all: Vec<_> = line_breaks(&text, UNICODE).map(|(at, _)| at).collect();
            // Every repetition breaks as the ones beside it, but around where a part ends.
            let each = |n: usize| -> Vec<_> {
                let of = n * words.len()..(n + 1) * words.len();
                all.iter()
                    .filter(|at| of.contains(at))
                    .map(|at| at - of.start)
                    .collect()
            };
            let odd = (2..times - 1).filter(|&n| each(n) != each(1)).count();
            assert!(odd <= 6, "{odd} of {times} times {words}");
        }
    }

    #[test]
    fn text_broken_again_from_a_word_on_breaks_at_the_same_words() {
        for article in ARTICLE {
            let text = article.replace('|', "");
            let all: Vec<_> = line_breaks(&text, UNICODE).map(|(at, _)| at).collect();
            for &from in &all[..all.len() - 1] {
                let rest = Breaks::new(&text[from..], None::<fn(usize) -> LineBreaking>).after(&text[..from]);
                let rest: Vec<_> = rest.map(|(at, _)| from + at).collect();
                assert_eq!(
                    rest,
                    all[all.iter().position(|&at| at == from).unwrap() + 1..],
                    "{text}"
                );
            }
        }
    }
}
