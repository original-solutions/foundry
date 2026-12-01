use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const BASELINE: &str = "crates/foundryd/tests/comment_baseline.txt";
const WRITE_VAR: &str = "FOUNDRY_COMMENT_BASELINE";

#[test]
fn line_and_doc_comments_count_one_line_each() {
    assert_eq!(
        comment_lines("fn a() {} // x\n/// doc\n//! module\nfn b() {}\n"),
        3
    );
}

#[test]
fn a_block_comment_counts_every_line_it_spans() {
    assert_eq!(
        comment_lines("/* a\n   b */ fn a() {}\n/* /* nested */ still */\n"),
        3
    );
}

#[test]
fn slashes_inside_strings_and_chars_are_code() {
    let source = concat!(
        "let a = \"http://x\";\n",
        "let b = \"q\\\"// not\";\n",
        "let c = r#\"a // \"b\" \"#;\n",
        "let d = br\"//\";\n",
        "let e = '/'; let f = '\"'; let g = b'/'; let h = '\\'';\n",
        "let i = \"\\\\\";\n",
    );
    assert_eq!(comment_lines(source), 0);
}

#[test]
fn a_lifetime_does_not_open_a_char() {
    assert_eq!(
        comment_lines("fn f<'a>(x: &'a str) -> &'a str { x } // y\n"),
        1
    );
}

#[test]
fn a_safety_comment_and_its_continuation_are_allowed_above_unsafe_code() {
    let source = "    // SAFETY: a\n    // b\n    // c\n    unsafe {}\n";
    assert_eq!(comment_lines(source), 0);
    assert_eq!(comment_lines("// SAFETY: a\nlet x = unsafe { f() };\n"), 0);
    assert_eq!(comment_lines("// SAFETY: a\nunsafe {}\n\n// b\n"), 1);
    assert_eq!(comment_lines("// SAFETY: a\nunsafe { f() } // b\n"), 1);
}

#[test]
fn a_safety_comment_with_no_unsafe_code_after_it_counts() {
    let prose = format!("// SAFETY: a\n{}fn a() {{}}\n", "// b\n".repeat(10));
    assert_eq!(comment_lines(&prose), 11);
    assert_eq!(comment_lines("// SAFETY: a\nfn unsafe_free() {}\n"), 1);
    assert_eq!(comment_lines("// SAFETY: a\n\nunsafe {}\n"), 1);
    assert_eq!(comment_lines("fn a() {}\n// SAFETY: a\n"), 1);
    assert_eq!(comment_lines("// SAFETY: a\nlet s = \"unsafe\";\n"), 1);
    assert_eq!(comment_lines("// SAFETY: a\nlet s = r#\"unsafe\"#;\n"), 1);
    assert_eq!(comment_lines("// SAFETY: a\nf(); /* unsafe */\n"), 2);
}

#[test]
fn a_compile_fail_doctest_is_allowed_and_the_prose_around_it_counts() {
    let source = concat!(
        "/// Prose.\n",
        "///\n",
        "/// ```compile_fail,E0451\n",
        "/// let x = A { a: 1 };\n",
        "/// ```\n",
        "/// After.\n",
        "struct A;\n",
    );
    assert_eq!(comment_lines(source), 3);
    assert_eq!(comment_lines("/// ```\n/// a();\n/// ```\n"), 3);
    assert_eq!(comment_lines("// ```compile_fail\n// a\n// ```\n"), 3);
    assert_eq!(comment_lines("/// ```compile_fail\n//// a\n"), 1);
    assert_eq!(comment_lines("/// ```compile_fail\n/// a\n\n/// b\n"), 1);
}

#[test]
fn no_file_has_more_comments_than_its_baseline() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let counts = workspace_counts(&root);
    let baseline_path = root.join(BASELINE);
    let baseline = read_baseline(&baseline_path);

    if std::env::var(WRITE_VAR).as_deref() == Ok("write") {
        let text = lowered(&counts, &baseline).unwrap_or_else(|over| panic!("{}", gained(&over)));
        fs::write(&baseline_path, text).expect("the baseline is written");
        return;
    }

    let (over, under) = drift(&counts, &baseline);
    assert!(over.is_empty(), "{}", gained(&over));
    assert!(
        under.is_empty(),
        "These files lost comments. Lower the baseline with \
         `{WRITE_VAR}=write cargo test -p foundryd --test no_comments` and commit it:\n{}",
        under.join("\n")
    );
}

#[test]
fn drift_names_each_file_over_or_under_its_baseline_once() {
    let map = |pairs: &[(&str, usize)]| -> BTreeMap<String, usize> {
        pairs.iter().map(|(p, n)| (p.to_string(), *n)).collect()
    };
    let counts = map(&[
        ("grew.rs", 3),
        ("new.rs", 1),
        ("same.rs", 2),
        ("shrank.rs", 1),
    ]);
    let baseline = map(&[
        ("gone.rs", 4),
        ("grew.rs", 2),
        ("same.rs", 2),
        ("shrank.rs", 5),
    ]);

    let (over, under) = drift(&counts, &baseline);

    assert_eq!(
        over,
        [
            "  grew.rs: 3 comment lines, baseline 2",
            "  new.rs: 1 comment lines, baseline 0",
        ]
    );
    assert_eq!(
        under,
        [
            "  gone.rs: 0 comment lines, baseline 4",
            "  shrank.rs: 1 comment lines, baseline 5",
        ]
    );
}

#[test]
fn writing_the_baseline_lowers_it_and_never_raises_it() {
    let map = |pairs: &[(&str, usize)]| -> BTreeMap<String, usize> {
        pairs.iter().map(|(p, n)| (p.to_string(), *n)).collect()
    };
    let baseline = map(&[("gone.rs", 4), ("same.rs", 2), ("shrank.rs", 5)]);

    assert_eq!(
        lowered(&map(&[("same.rs", 2), ("shrank.rs", 1)]), &baseline),
        Ok("same.rs 2\nshrank.rs 1\n".to_string())
    );
    assert_eq!(
        lowered(&map(&[("same.rs", 3), ("shrank.rs", 1)]), &baseline),
        Err(vec!["  same.rs: 3 comment lines, baseline 2".to_string()])
    );
    assert_eq!(
        lowered(&map(&[("new.rs", 1)]), &baseline),
        Err(vec!["  new.rs: 1 comment lines, baseline 0".to_string()])
    );
}

fn lowered(
    counts: &BTreeMap<String, usize>,
    baseline: &BTreeMap<String, usize>,
) -> Result<String, Vec<String>> {
    let (over, _) = drift(counts, baseline);
    if !over.is_empty() {
        return Err(over);
    }
    Ok(counts
        .iter()
        .map(|(path, count)| format!("{path} {count}\n"))
        .collect())
}

fn gained(over: &[String]) -> String {
    format!(
        "Foundry code carries no comments (docs/adr/0001-no-code-comments.md). \
         Delete the comments these files gained:\n{}",
        over.join("\n")
    )
}

fn drift(
    counts: &BTreeMap<String, usize>,
    baseline: &BTreeMap<String, usize>,
) -> (Vec<String>, Vec<String>) {
    let mut over = Vec::new();
    let mut under = Vec::new();
    let paths: BTreeSet<&String> = counts.keys().chain(baseline.keys()).collect();
    for path in paths {
        let now = counts.get(path).copied().unwrap_or(0);
        let allowed = baseline.get(path).copied().unwrap_or(0);
        let line = format!("  {path}: {now} comment lines, baseline {allowed}");
        if now > allowed {
            over.push(line);
        } else if now < allowed {
            under.push(line);
        }
    }
    (over, under)
}

#[test]
fn every_adr_names_files_and_symbols_that_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut gone = Vec::new();
    let mut named = 0;
    for entry in fs::read_dir(root.join("docs/adr")).expect("docs/adr is readable") {
        let adr = entry.expect("the entry is readable").path();
        let text = fs::read_to_string(&adr).expect("an ADR is UTF-8");
        let Some((_, code)) = text.split_once("\n## Code\n") else {
            continue;
        };
        let adr = adr.file_name().unwrap_or_default().to_string_lossy();
        let code = code.split("\n## ").next().unwrap_or_default();
        for item in code.lines().filter_map(|line| line.strip_prefix("- `")) {
            let (file, symbols) = item.split_once('`').unwrap_or((item, ""));
            named += 1;
            let Ok(source) = fs::read_to_string(root.join(file)) else {
                gone.push(format!("  {adr}: {file}"));
                continue;
            };
            for symbol in symbols.split('`').skip(1).step_by(2) {
                if !holds(&source, symbol) {
                    gone.push(format!("  {adr}: {file}: {symbol}"));
                }
            }
        }
    }
    assert!(named > 200, "the ADRs' Code lists are read");
    assert!(
        gone.is_empty(),
        "These ADRs name code that is gone. Point them at where the decision lives now:\n{}",
        gone.join("\n")
    );
}

#[test]
fn a_symbol_is_held_by_the_code_words_of_every_part_of_its_path() {
    let source = concat!(
        "impl SharedSettings { fn factory_seen() {} }\n",
        "fn other() { let url = \"/api\"; }\n",
        "// RunId\n",
        ":root[data-theme=\"light\"] {}\n",
    );
    assert!(holds(source, "SharedSettings::factory_seen"));
    assert!(holds(source, "factory_seen()"));
    assert!(holds(source, ":root[data-theme=\"light\"]"));
    assert!(!holds(source, ":root[data-theme=\"dark\"]"));
    assert!(!holds(source, "RunId::factory_seen"));
    assert!(!holds(source, "api"));
    assert!(!holds(source, "RunId"));
    assert!(!holds(source, "seen"));
}

fn holds(source: &str, symbol: &str) -> bool {
    let path: Vec<&str> = symbol
        .trim_end_matches("()")
        .split(['.', ':'])
        .filter(|part| !part.is_empty())
        .collect();
    let named = |part: &&str| part.chars().all(|c| c == '_' || c.is_ascii_alphanumeric());
    if path.is_empty() || !path.iter().all(named) {
        return source.contains(symbol);
    }
    let words = lex(source).words;
    path.iter().all(|part| words.contains(part))
}

fn read_baseline(path: &Path) -> BTreeMap<String, usize> {
    let text = fs::read_to_string(path).expect("the comment baseline exists");
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (file, count) = line.rsplit_once(' ').expect("a line is `<path> <count>`");
            (
                file.to_string(),
                count.parse().expect("the count is a number"),
            )
        })
        .collect()
}

fn workspace_counts(root: &Path) -> BTreeMap<String, usize> {
    let mut files = Vec::new();
    collect_rust_files(&root.join("crates"), &mut files);
    files
        .into_iter()
        .filter_map(|file| {
            let source = fs::read_to_string(&file).expect("a source file is UTF-8");
            let count = comment_lines(&source);
            let relative = file.strip_prefix(root).expect("the file is under the root");
            let name = relative.to_string_lossy().replace('\\', "/");
            (count > 0).then_some((name, count))
        })
        .collect()
}

fn collect_rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("the directory is readable") {
        let path = entry.expect("the entry is readable").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if name != "target" && !name.starts_with('.') {
                collect_rust_files(&path, files);
            }
        } else if name.ends_with(".rs") {
            files.push(path);
        }
    }
}

fn comment_lines(source: &str) -> usize {
    let starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let line_of = |offset: usize| starts.partition_point(|&s| s <= offset) - 1;
    let own_line = |offset: usize| source[starts[line_of(offset)]..offset].trim().is_empty();

    let tokens = lex(source);
    let unsafe_lines: BTreeSet<usize> = tokens
        .unsafe_keywords
        .iter()
        .map(|&at| line_of(at))
        .collect();
    let unguarded = |run: Option<SafetyRun>| {
        run.filter(|run| !unsafe_lines.contains(&(run.last + 1)))
            .map(|run| run.first..=run.last)
            .into_iter()
            .flatten()
    };

    let mut lines = BTreeSet::new();
    let mut safety: Option<SafetyRun> = None;
    let mut doctest: Option<usize> = None;
    for comment in tokens.comments {
        let first = line_of(comment.start);
        let last = line_of(comment.end.saturating_sub(1).max(comment.start));
        let text = &source[comment.start..comment.end];
        let doc = text
            .strip_prefix("///")
            .or_else(|| text.strip_prefix("//!"));
        if let Some(doc) = doc.filter(|doc| !doc.starts_with('/')) {
            let fence = doc.trim_start().starts_with("```");
            let open = doctest.is_some_and(|line| line + 1 == first);
            if open || (fence && doc.contains("compile_fail")) {
                doctest = (!open || !fence).then_some(first);
                continue;
            }
        }
        if let Some(body) = text.strip_prefix("//") {
            let plain = !body.starts_with(['/', '!']);
            let continues =
                safety.is_some_and(|run| run.last + 1 == first) && own_line(comment.start);
            if plain && continues {
                safety = safety.map(|run| SafetyRun { last: first, ..run });
                continue;
            }
            if plain && body.trim_start().starts_with("SAFETY:") {
                lines.extend(unguarded(safety.take()));
                safety = Some(SafetyRun { first, last: first });
                continue;
            }
        }
        lines.extend(unguarded(safety.take()));
        lines.extend(first..=last);
    }
    lines.extend(unguarded(safety));
    lines.len()
}

#[derive(Clone, Copy)]
struct SafetyRun {
    first: usize,
    last: usize,
}

struct Span {
    start: usize,
    end: usize,
}

struct Tokens<'a> {
    comments: Vec<Span>,
    unsafe_keywords: Vec<usize>,
    words: BTreeSet<&'a str>,
}

fn lex(source: &str) -> Tokens<'_> {
    let bytes = source.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    let mut found = Vec::new();
    let mut unsafe_keywords = Vec::new();
    let mut words = BTreeSet::new();
    let mut i = 0;
    while i < bytes.len() {
        match (at(i), at(i + 1)) {
            (b'/', b'/') => {
                let end = source[i..].find('\n').map_or(bytes.len(), |n| i + n);
                found.push(Span { start: i, end });
                i = end;
            }
            (b'/', b'*') => {
                let start = i;
                let mut depth = 0;
                while i < bytes.len() {
                    match (at(i), at(i + 1)) {
                        (b'/', b'*') => {
                            depth += 1;
                            i += 2;
                        }
                        (b'*', b'/') => {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => i += 1,
                    }
                }
                found.push(Span { start, end: i });
            }
            (b'"', _) => i = skip_string(bytes, i + 1),
            (b'\'', _) => i = skip_char_or_lifetime(source, i),
            (c, _) if c == b'_' || c.is_ascii_alphabetic() => {
                let start = i;
                while at(i) == b'_' || at(i).is_ascii_alphanumeric() {
                    i += 1;
                }
                let word = &source[start..i];
                words.insert(word);
                match word {
                    "r" | "br" | "cr" => i = skip_raw_string(bytes, i),
                    "unsafe" => unsafe_keywords.push(start),
                    _ => {}
                }
            }
            _ => i += 1,
        }
    }
    Tokens {
        comments: found,
        unsafe_keywords,
        words,
    }
}

fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    i
}

fn skip_raw_string(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while bytes.get(i) == Some(&b'#') {
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return start;
    }
    let hashes = i - start;
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' && bytes[i + 1..].iter().take_while(|&&b| b == b'#').count() >= hashes {
            return i + 1 + hashes;
        }
        i += 1;
    }
    i
}

fn skip_char_or_lifetime(source: &str, i: usize) -> usize {
    let rest = &source[i + 1..];
    if let Some(escaped) = rest.strip_prefix('\\') {
        let after = escaped.get(1..).unwrap_or("");
        return i + 3 + after.find('\'').map_or(after.len(), |n| n + 1);
    }
    match rest.chars().next() {
        Some(c) if rest[c.len_utf8()..].starts_with('\'') => i + 1 + c.len_utf8() + 1,
        _ => i + 1,
    }
}
