use std::collections::BTreeSet;

use super::*;

const RESPONSE_BYTES: usize = 87_444;

struct ReferenceSplit<'a> {
    pattern: &'a Pattern,
    states: Vec<State>,
    at_length: Vec<Option<usize>>,
    waiting: Vec<(usize, State)>,
}

impl<'a> ReferenceSplit<'a> {
    fn new(pattern: &'a Pattern) -> Self {
        let mut at_length = vec![None; pattern.value.len() + 1];
        at_length[0] = Some(0);
        Self {
            pattern,
            states: vec![State {
                kept: VecDeque::new(),
                gap: 0,
            }],
            at_length,
            waiting: Vec::new(),
        }
    }

    fn read(
        &mut self,
        at: usize,
        c: char,
        escape: Option<(usize, usize)>,
        spans: &mut Vec<(usize, usize)>,
        work: &mut usize,
    ) {
        let mut i = 0;
        while i < self.waiting.len() {
            *work += 1;
            if self.waiting[i].0 == at {
                let (_, state) = self.waiting.swap_remove(i);
                self.insert(state, work);
            } else {
                i += 1;
            }
        }
        let states = std::mem::take(&mut self.states);
        for state in &states {
            self.at_length[state.kept.len()] = None;
        }
        for mut state in states {
            *work += 1;
            if is_gap(c) {
                if let Some((bytes, chars)) = escape {
                    *work += state.kept.len();
                    self.waiting
                        .push((at + bytes, gapped(state.clone(), chars)));
                }
                state = gapped(state, 1);
            } else {
                let matched = self.pattern.next(state.kept.len(), c, work);
                state.gap = 0;
                state.kept.push_back(at);
                while state.kept.len() > matched {
                    *work += 1;
                    state.kept.pop_front();
                }
                if matched == self.pattern.value.len() {
                    spans.push((state.kept[0], at + c.len_utf8()));
                }
            }
            self.insert(state, work);
        }
    }

    fn insert(&mut self, state: State, work: &mut usize) {
        *work += 1;
        let length = state.kept.len();
        match self.at_length[length] {
            Some(i) if state.gap < self.states[i].gap => self.states[i] = state,
            Some(_) => {}
            None => {
                self.at_length[length] = Some(self.states.len());
                self.states.push(state);
            }
        }
    }
}

struct Reference {
    whole: Vec<Pattern>,
    split: Vec<Pattern>,
}

impl Reference {
    fn new(values: &[String]) -> Self {
        let whole = values
            .iter()
            .filter(|value| !value.is_empty())
            .map(|value| Pattern::new(value))
            .collect();
        let split = values
            .iter()
            .filter(|value| value.chars().count() >= SPLIT_MIN)
            .map(|value| value.chars().filter(|c| !is_gap(*c)).collect::<String>())
            .filter(|kept| !kept.is_empty())
            .map(|kept| Pattern::new(&kept))
            .collect();
        Self { whole, split }
    }

    fn hide(&self, text: &str, work: &mut usize) -> String {
        let mut whole: Vec<(&Pattern, usize)> = self.whole.iter().map(|p| (p, 0)).collect();
        let mut split: Vec<ReferenceSplit<'_>> =
            self.split.iter().map(ReferenceSplit::new).collect();
        let mut spans = Vec::new();
        for (at, c) in text.char_indices() {
            *work += 1;
            let end = at + c.len_utf8();
            for (pattern, matched) in &mut whole {
                *matched = pattern.next(*matched, c, work);
                if *matched == pattern.value.len() {
                    spans.push((end - pattern.bytes, end));
                }
            }
            let escape = if !split.is_empty() && is_gap(c) {
                escape(&text[at..], work)
            } else {
                None
            };
            for split in &mut split {
                split.read(at, c, escape, &mut spans, work);
            }
        }
        spans.sort_unstable();
        let mut hidden = String::with_capacity(text.len());
        let mut done = 0;
        for (start, end) in spans {
            if start >= done {
                hidden.push_str(&text[done..start]);
                hidden.push_str("***");
            }
            done = done.max(end);
        }
        hidden.push_str(&text[done..]);
        redact(&hidden)
    }
}

struct Both {
    hider: Hider,
    reference: Reference,
}

impl Both {
    fn new(values: &[String]) -> Self {
        Self {
            hider: Hider::from_values(values),
            reference: Reference::new(values),
        }
    }

    fn hide(&self, text: &str) -> String {
        let hidden = self.hider.hide(text);
        assert_eq!(hidden, self.reference.hide(text, &mut 0), "{text:?}");
        hidden
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % limit
    }

    fn pick<'a, T: ?Sized>(&mut self, from: &[&'a T]) -> &'a T {
        from[self.below(from.len())]
    }

    fn base64(&mut self, length: usize) -> String {
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        (0..length)
            .map(|_| char::from(ALPHABET[self.below(64)]))
            .collect()
    }

    fn hex(&mut self, length: usize) -> String {
        (0..length)
            .map(|_| char::from(b"0123456789abcdef"[self.below(16)]))
            .collect()
    }
}

fn app(seed: u64) -> String {
    let mut random = Random(seed);
    let mut body = format!("MIIEpAIBAAKCAQEA{}", random.base64(48));
    for _ in 1..23 {
        body.push('\n');
        body.push_str(&random.base64(64));
    }
    body.push('\n');
    body.push_str(&random.base64(38));
    format!(
        "{}\n-----BEGIN RSA PRIVATE KEY-----\n{body}==\n-----END RSA PRIVATE KEY-----",
        597_000 + seed
    )
}

fn tokens() -> Vec<String> {
    (0..5)
        .map(|seed| format!("ghp_{}", Random(100 + seed).hex(36)))
        .collect()
}

fn machine_values() -> Vec<String> {
    let mut values = Vec::new();
    for seed in 1..=3 {
        let held = app(seed);
        assert_eq!(held.lines().count(), 1 + 1 + 24 + 1);
        values.extend(hidden_forms("github-app:acme", held));
    }
    values.extend(tokens());
    values
}

fn odd_values() -> Vec<String> {
    [
        "hunter2",
        "pa ss",
        "\nlead",
        "abcabcabd",
        "abcabcabcabcabcabd",
        "abcabcabcabcabcabcabd",
        "cabdabcabcabcabcXY",
        "aaaaaaaaaaaaaaaa",
        "aaaaaaaaaaaaaaaab",
        "aaaaaaaabcdefghi",
        "aaaaaaaabcdefghi",
        "aaaa aaaabcdefghi",
        "abababababababab",
        "clé-privée-été-où-ça",
        "été",
        "日本語日本語日本語日本語日本語日本",
        "🔑🔑key🔑🔑key🔑🔑key🔑🔑",
        "]a\\]a\\]a\\]a\\]a\\]a\\",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn response() -> String {
    let mut random = Random(7);
    let mut text = String::from("{\"runs\":[");
    while text.len() < RESPONSE_BYTES {
        let state = random.pick(&["Building", "PrOpen", "Merged", "Gate", "Queued"]);
        let area = random.pick(&["Settings", "Kanban", "MIIE pool", "GitHub Apps", "Vims"]);
        text.push_str(&format!(
            "{{\"id\":\"{}-{}\",\"issue\":{},\"title\":\"fix: {area} shows the run\'s state\",\
             \"state\":\"{state}\",\"head\":\"{}\",\"at\":17{},\
             \"url\":\"https://github.com/acme/widgets/pull/{}\",\"note\":null}},",
            random.hex(8),
            random.hex(12),
            random.below(3000),
            random.hex(40),
            random.below(1_000_000_000),
            random.below(3000),
        ));
    }
    text.push_str("{}]}");
    text
}

fn separated(value: &str, every: usize, by: &str) -> String {
    let mut text = String::new();
    for (i, c) in value.chars().enumerate() {
        if i > 0 && i % every == 0 {
            text.push_str(by);
        }
        text.push(c);
    }
    text
}

const GAPS: [&str; 16] = [
    " ",
    "\n",
    "\r\n",
    "\n    ",
    "\t",
    "\u{0}",
    "\u{85}",
    "\u{200b}",
    "\u{feff}",
    "\u{202a}\u{2066}",
    "\u{1b}[0m",
    "\u{1b}[1;32m\n\u{1b}[0m",
    "\u{9b}31m",
    "\u{1b}]8;;a\u{7}",
    "\u{1b}]a\u{1b}\\",
    "\u{1b}(B",
];

#[test]
fn a_response_without_secrets_costs_a_bounded_number_of_steps_for_each_character() {
    let values = machine_values();
    let distinct: BTreeSet<&String> = values.iter().collect();
    let split = distinct
        .iter()
        .filter(|value| value.chars().count() >= SPLIT_MIN)
        .count();
    assert!(distinct.len() + split >= 90, "{} values", distinct.len());
    let hider = Hider::from_values(&values);
    let text = response();
    let chars = text.chars().count();

    let mut reference_work = 0;
    let expected = Reference::new(&values).hide(&text, &mut reference_work);
    assert!(
        reference_work > 180 * chars,
        "{reference_work} steps for {chars} characters"
    );

    let mut work = 0;
    let hidden = hide_with_patterns(&text, false, &hider.whole, &hider.split, &mut work);
    assert_eq!(hidden, text);
    assert_eq!(redact(&hidden), expected);
    assert!(work <= 20 * chars, "{work} steps for {chars} characters");
}

#[test]
fn a_held_value_named_twice_costs_no_more_than_once() {
    let once = machine_values();
    let twice = [once.clone(), once.clone()].concat();
    let text = &response()[..8 * 1024];
    let steps = |values: &[String]| {
        let hider = Hider::from_values(values);
        let mut work = 0;
        hide_with_patterns(text, false, &hider.whole, &hider.split, &mut work);
        work
    };
    assert_eq!(steps(&twice), steps(&once));
}

#[test]
fn a_whole_value_at_the_start_middle_and_end_is_hidden_as_the_reference_hides_it() {
    let machine = Both::new(&machine_values());
    let odd = Both::new(&odd_values());
    let response = response();
    let (before, after) = (&response[..100], &response[100..200]);
    let app = hidden_forms("github-app:acme", app(2));
    let machine_cases = app
        .into_iter()
        .chain(tokens())
        .map(|value| (&machine, value));
    let odd_cases = odd_values().into_iter().map(|value| (&odd, value));
    for (both, value) in machine_cases.chain(odd_cases) {
        let hidden = both.hide(&format!("{value}{before}{value}{after}{value}"));
        assert_eq!(hidden.matches("***").count(), 3, "{hidden:?}");
        assert!(hidden.starts_with("***"), "{hidden:?}");
        assert!(hidden.ends_with("***"), "{hidden:?}");
        assert_eq!(both.hide(&value), "***");
    }
}

#[test]
fn a_value_split_by_gaps_is_hidden_as_the_reference_hides_it() {
    let mut values = tokens();
    values.extend(odd_values());
    let app = hidden_forms("github-app:acme", app(1));
    let line = app.iter().find(|form| form.len() == PEM_LINE).unwrap();
    let long: Vec<String> = values[4..]
        .iter()
        .chain([line])
        .filter(|value| value.chars().count() >= SPLIT_MIN)
        .cloned()
        .collect();
    values.extend(app.clone());
    let both = Both::new(&values);
    for value in long {
        let kept: String = value.chars().filter(|c| !is_gap(*c)).collect();
        for gap in GAPS {
            for every in [1, 7] {
                let text = format!("a{}b", separated(&kept, every, gap));
                assert!(both.hide(&text).contains("***"), "{text:?}");
            }
        }
    }
    for value in &app {
        for gap in ["\n", "\u{1b}[0m\r\n"] {
            assert!(both.hide(&separated(value, 80, gap)).contains("***"));
        }
    }
    for short in ["hunter2", "été"] {
        let text = separated(short, 2, " ");
        assert_eq!(both.hide(&text), text);
    }
}

#[test]
fn a_value_begun_inside_an_escape_still_open_starts_where_the_reference_starts_it() {
    for first in ["a", "m"] {
        let value = format!("{}z", first.repeat(15));
        let both = Both::new(std::slice::from_ref(&value));
        let text = format!("\u{1b}{first}\u{9d}{first}\u{1b}\\{}z", first.repeat(14));
        assert_eq!(both.hide(&text), format!("\u{1b}{first}\u{9d}***"));
    }
}

#[test]
fn an_escape_read_both_ways_is_hidden_as_the_reference_hides_it() {
    let both = Both::new(&odd_values());
    let spelled = |value: &str, by: &str| -> String {
        value
            .chars()
            .flat_map(|c| [by, &c.to_string()].concat().chars().collect::<Vec<_>>())
            .collect()
    };
    for value in [
        "aaaaaaaaaaaaaaaab",
        "abababababababab",
        "cabdabcabcabcabcXY",
    ] {
        for by in ["\u{1b}", "\u{9b}", "\u{1b}[", "\u{9d}"] {
            both.hide(&spelled(value, by));
            both.hide(&format!("{}{value}", spelled(value, by)));
        }
        assert!(both.hide(&spelled(value, "\u{1b}")).contains("***"));
    }
    let control = format!("<aaaaaaaa\u{9d}a\u{7}{}bcdefghi>", " ".repeat(31));
    assert_eq!(both.hide(&control), "<a***>");
    for start in ["\u{1b}]a", "\u{9d}]a\\", "\u{1b}]]a"] {
        both.hide(&format!("{start}\u{1b}\\]a\\]a\\]a\\]a\\]a\\]a\\"));
        both.hide(&format!("{start}\u{7}{}", "a".repeat(20)));
    }
}

#[test]
fn overlapping_and_restarted_matches_are_hidden_as_the_reference_hides_them() {
    let both = Both::new(&odd_values());
    for (text, hidden) in [
        ("abcabcabcabcabcabcabd", "***"),
        ("abcabcabcabd", "abc***"),
        ("xabcabcabcabcabcabcabcabdx", "xabc***x"),
        ("hunterhunter2", "hunter***"),
        ("hunthunter22", "hunt***2"),
        ("étété", "***"),
        ("éété", "é***"),
        ("aaaaaaaaaaaaaaaaaaaab", "***"),
        ("cabdabcabcabcabcXabcabcabd", "cabdabcabcabcabcX***"),
        ("pa pa ss", "pa ***"),
    ] {
        assert_eq!(both.hide(text), hidden, "{text:?}");
    }
}

#[test]
fn a_gap_longer_than_the_most_is_shown_as_the_reference_shows_it() {
    let both = Both::new(&odd_values());
    for (head, tail) in [
        ("aaaaaaaa", "bcdefghi"),
        ("a", "aaaaaaabcdefghi"),
        ("clé-privée", "-été-où-ça"),
        ("日", "本語日本語日本語日本語日本語日本"),
    ] {
        for unit in [" ", "\u{200b}", "\u{0}"] {
            let near = format!("<{head}{}{tail}>", unit.repeat(GAP_MAX));
            assert_eq!(both.hide(&near), "<***>", "{near:?}");
            let far = format!("<{head}{}{tail}>", unit.repeat(GAP_MAX + 1));
            assert!(!both.hide(&far).starts_with("<***>"), "{far:?}");
            both.hide(&format!("{far}{near}"));
        }
        let escapes = "\u{1b}[0m".repeat(9);
        both.hide(&format!("<{head}{escapes}{tail}>"));
    }
}

#[test]
fn texts_made_from_pieces_of_the_values_are_hidden_as_the_reference_hides_them() {
    let values = odd_values();
    let both = Both::new(&values);
    let mut random = Random(2409);
    let breaks = [
        " ",
        "\n",
        "\u{1b}",
        "\u{9d}",
        "\u{9b}",
        "\u{7}",
        "\\",
        "]",
        "[",
        "a",
        "b",
        "é",
        "\u{200b}",
        "\u{1b}\\",
        "\u{1b}]",
        "\u{1b}[0m",
        "日",
    ];
    let mut hidden = 0;
    for _ in 0..1500 {
        let mut text = String::new();
        let rate = 1 + random.below(24);
        for _ in 0..1 + random.below(4) {
            let value: Vec<char> = values[random.below(values.len())].chars().collect();
            let from = random.below(value.len()) * random.below(2);
            for c in &value[from..] {
                while random.below(rate + 1) == 0 {
                    text.push_str(random.pick(&breaks));
                }
                if random.below(40) > 0 {
                    text.push(*c);
                }
            }
        }
        hidden += usize::from(both.hide(&text).contains("***"));
    }
    assert!((300..1500).contains(&hidden), "{hidden} texts hide a value");
}
