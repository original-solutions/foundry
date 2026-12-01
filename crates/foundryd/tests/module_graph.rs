use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

const KNOWN_CYCLES: &[(&str, &str, &str)] = &[
    (
        "api",
        "factory",
        "the api serves the factory's routes, and the factory's worker calls run through them",
    ),
    (
        "api",
        "placement",
        "the api serves placement's routes, and placement makes and starts through the api",
    ),
    (
        "api",
        "schedule",
        "the api serves the schedule routes, and a schedule queues its task on the api's placements",
    ),
    (
        "coordinator",
        "factory",
        "the factory reads the coordinator, and the coordinator checks factory settings with the factory's rules",
    ),
    (
        "coordinator",
        "sync",
        "the coordinator sends over sync and a link hands settings to the coordinator",
    ),
    (
        "factory",
        "sessions",
        "the factory starts sessions, and sessions reads factory messages and result lines, as the P2 plan places sessions/factory.rs",
    ),
    (
        "factory",
        "sync",
        "the factory calls peers over sync, and sync reads a factory status's freshness",
    ),
    (
        "factory",
        "workspaces",
        "the factory makes checkouts, and a workspace clone asks the factory for the first login with a token",
    ),
    (
        "join",
        "sync",
        "a join links its new peer over sync and sync reads join's keys",
    ),
];

const API_IMPORTERS: &[(&str, &str)] = &[
    (
        "attention.rs",
        "answers its routes with the api's edit and carry responses",
    ),
    ("daemon.rs", "the daemon serves the api"),
    (
        "factory/fleet.rs",
        "worker calls run through the carried worker routes",
    ),
    (
        "factory/mod.rs",
        "the factory hands the api's handle to its fleet",
    ),
    (
        "placement.rs",
        "placement makes and starts through the api's create and start",
    ),
    (
        "schedule.rs",
        "a schedule queues its task on the api's placements",
    ),
];

const SECRETS_REACHES: &[&str] = &["base64", "home", "update"];

#[test]
fn the_known_two_module_cycles_are_the_only_ones() {
    let graph = production_graph();
    let found = two_cycles(&graph);
    let planned: BTreeSet<(String, String)> =
        KNOWN_CYCLES.iter().map(|(a, b, _)| ordered(a, b)).collect();
    let new: Vec<_> = found.difference(&planned).collect();
    let gone: Vec<_> = planned.difference(&found).collect();
    assert!(
        new.is_empty() && gone.is_empty(),
        "new cycles: {new:?}; cycles gone, drop them from KNOWN_CYCLES: {gone:?}"
    );
}

#[test]
fn only_the_listed_files_outside_the_api_import_it() {
    let found: BTreeSet<String> = production_files()
        .into_iter()
        .filter(|(_, file)| file.module != "api" && file.reaches.contains("api"))
        .map(|(path, _)| path)
        .collect();
    let listed: BTreeSet<String> = API_IMPORTERS.iter().map(|(p, _)| p.to_string()).collect();
    assert_eq!(found, listed);
}

#[test]
fn secrets_reaches_only_its_listed_modules() {
    let graph = production_graph();
    let found = graph.get("secrets").cloned().unwrap_or_default();
    let listed: BTreeSet<String> = SECRETS_REACHES.iter().map(|m| m.to_string()).collect();
    assert_eq!(found, listed);
}

#[test]
fn the_test_only_roots_are_read_from_lib_rs() {
    let roots = test_only_roots();
    for name in ["test_env", "test_log", "web_limits", "web_types"] {
        assert!(roots.contains(name), "{name} {roots:?}");
    }
    assert!(!roots.contains("api"), "{roots:?}");
}

#[test]
fn every_production_file_is_scanned_and_every_edge_names_a_module() {
    let files = production_files();
    let mut on_disk = Vec::new();
    collect_rust_files(&src(), &mut on_disk);
    let unscanned: BTreeSet<String> = on_disk
        .iter()
        .map(|path| relative(path))
        .filter(|path| !files.contains_key(path) && !outside_the_scan(path))
        .collect();
    assert!(unscanned.is_empty(), "never scanned: {unscanned:?}");
    for path in files.keys() {
        assert!(
            !outside_the_scan(path),
            "{path} is test-only and was scanned"
        );
    }
    let modules: BTreeSet<String> = files.values().map(|f| f.module.clone()).collect();
    for (path, file) in &files {
        for reach in &file.reaches {
            assert!(
                modules.contains(reach),
                "{path} reaches unknown module {reach}"
            );
        }
    }
}

fn outside_the_scan(path: &str) -> bool {
    let root = path.split('/').next().unwrap().trim_end_matches(".rs");
    matches!(path, "lib.rs" | "main.rs")
        || test_only_roots().contains(root)
        || path.ends_with("tests.rs")
        || path.split('/').any(|part| part == "tests")
}

fn test_only_roots() -> BTreeSet<String> {
    let code = code_only(&fs::read_to_string(src().join("lib.rs")).unwrap());
    let kept: BTreeSet<String> = declared_modules(&code).into_iter().collect();
    let all: BTreeSet<String> = declared_modules(&code.replace("#[cfg(test)]", ""))
        .into_iter()
        .collect();
    all.difference(&kept).cloned().collect()
}

fn collect_rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rust_files(&path, files);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
}

fn relative(path: &Path) -> String {
    path.strip_prefix(src())
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn paths_in_comments_and_strings_are_not_reaches() {
    let source = concat!(
        "/// See [`crate::api`].\n",
        "// crate::sync\n",
        "/* crate::join /* crate::store */ crate::update */\n",
        "let a = \"crate::secrets\";\n",
        "let b = r#\"crate::usage \"x\" \"#;\n",
        "let c = b\"crate::daemon\";\n",
        "let d = '\"'; fn f<'a>(x: &'a str) {}\n",
        "let e = '\\''; let f = b'\\''; let g = crate::sync::lock;\n",
        "use crate::factory::Thing;\n",
    );
    assert_eq!(
        reaches_of(source, &["placement"]),
        set(&["factory", "sync"])
    );
    assert_eq!(
        reaches_of(
            "macro_rules! m { () => { $crate::join::x() } }\n",
            &["placement"]
        ),
        set(&["join"])
    );
}

#[test]
fn grouped_split_and_relative_paths_are_reaches() {
    let grouped = "use crate::{\n    api::{self, Api},\n    sync::lock,\n};\nlet x = crate ::\n  store::open();\n";
    assert_eq!(
        reaches_of(grouped, &["placement"]),
        set(&["api", "store", "sync"])
    );
    let relative = "use super::super::super::gateway::Health;\nuse super::super::Peer;\n";
    assert_eq!(
        reaches_of(relative, &["factory", "runs", "start"]),
        set(&["gateway"])
    );
    assert_eq!(
        reaches_of("use super::Item;\n", &["factory", "runs"]),
        set(&[])
    );
}

#[test]
fn a_relative_path_above_the_crate_fails() {
    let result = std::panic::catch_unwind(|| reaches_of("use super::super::x;\n", &["placement"]));
    assert!(result.is_err());
}

#[test]
fn what_the_scan_cannot_follow_fails() {
    for source in [
        "include!(\"more.rs\");\n",
        "#[path = \"elsewhere.rs\"]\nmod here;\n",
        "#[macro_use]\nmod macros;\n",
        "#![macro_use]\n",
        "#[macro_export]\nmacro_rules! m { () => {} }\n",
        "use crate as root;\n",
        "extern crate self as root;\n",
        "use crate::{self as root};\n",
        "use super::{self as root};\n",
        "use crate::*;\n",
        "use crate::{sync, *};\n",
        "use super::*;\n",
        "fn f() { crate::$m::x() }\n",
    ] {
        let result = std::panic::catch_unwind(|| reaches_of(source, &["placement"]));
        assert!(result.is_err(), "{source}");
    }
    let followed = concat!(
        "pub(crate) fn a() {}\n",
        "pub(in crate::placement) fn b() {}\n",
        "fn c(path: &[u8]) -> u8 { path[0] }\n",
        "fn d(map: &M, path: &str) -> u8 { map[path] }\n",
        "use crate::{self, sync};\n",
        "let e = include_str!(\"x.json\");\n",
        "extern crate serde;\n",
        "#[cfg(test)]\nuse super::*;\n",
    );
    let result = std::panic::catch_unwind(|| reaches_of(followed, &["placement"]));
    assert!(result.is_ok(), "{followed}");
}

#[test]
fn a_path_named_in_an_attribute_string_is_a_reach() {
    let source = concat!(
        "#[serde(with = \"crate::usage::wire\", rename = \"x::y z\")]\n",
        "struct S;\n",
        "#[serde(default = r\"crate::sync::none\")]\n",
        "struct T;\n",
        "#[doc = \"crate::join\"]\n",
        "#[deprecated(note = \"use crate::api::x instead\")]\n",
        "fn f() { let a = \"crate::store\"; let b = v[0]; }\n",
    );
    assert_eq!(
        reaches_of(source, &["placement"]),
        set(&["join", "sync", "usage"])
    );
}

#[test]
fn test_only_items_are_not_reaches() {
    let source = concat!(
        "use crate::store::Store;\n",
        "#[cfg(test)]\n",
        "mod tests {\n    use crate::api::Api;\n    fn f() { let s = \"}\"; }\n}\n",
        "#[cfg(test)]\n#[allow(dead_code)]\nfn helper() -> u8 { crate::join::x() }\n",
        "#[cfg(test)]\nuse crate::sync::lock;\n",
        "#[cfg(any(target_os = \"macos\", test))]\nuse crate::usage::Row;\n",
        "fn last() { crate::terminals::tail() }\n",
    );
    assert_eq!(
        reaches_of(source, &["placement"]),
        set(&["store", "terminals", "usage"])
    );
}

#[test]
fn a_test_only_field_hides_only_itself() {
    let source = concat!(
        "struct S {\n    #[cfg(test)]\n    home: crate::join::Home,\n    next: crate::api::Api,\n}\n",
        "fn f() -> S {\n    S {\n        #[cfg(test)]\n        home: crate::join::home(),\n        next: crate::sync::x(),\n    }\n}\n",
        "struct T {\n    a: u8,\n    #[cfg(test)]\n    last: crate::join::Home\n}\nfn g() { crate::store::open() }\n",
    );
    assert_eq!(
        reaches_of(source, &["placement"]),
        set(&["api", "store", "sync"])
    );
}

#[test]
fn a_test_only_module_declaration_is_not_followed() {
    let source = "pub mod a;\n#[cfg(test)]\nmod b;\n#[cfg(test)]\nmod c {\n    mod d;\n}\nmod e;\n";
    assert_eq!(declared_modules(&code_only(source)), vec!["a", "e"]);
}

struct File {
    module: String,
    reaches: BTreeSet<String>,
}

fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn production_files() -> BTreeMap<String, File> {
    let root = src();
    let mut files = BTreeMap::new();
    let lib = code_only(&fs::read_to_string(root.join("lib.rs")).unwrap());
    refuse_what_the_scan_cannot_follow(&tokens(&strip_test_items(&lib)), &["lib.rs"]);
    for name in declared_modules(&lib) {
        walk(&root, &root, &[name], &mut files);
    }
    assert!(!files.is_empty(), "no production file was scanned");
    files
}

fn walk(root: &Path, dir: &Path, path: &[String], files: &mut BTreeMap<String, File>) {
    let name = path.last().unwrap();
    let flat = dir.join(format!("{name}.rs"));
    let nested = dir.join(name).join("mod.rs");
    let file = if flat.is_file() {
        flat
    } else if nested.is_file() {
        nested
    } else {
        panic!(
            "module {} has no file under {}",
            path.join("::"),
            dir.display()
        );
    };
    let source = fs::read_to_string(&file).unwrap();
    let code = code_only(&source);
    let relative = file
        .strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let module_path: Vec<&str> = path.iter().map(String::as_str).collect();
    let reaches = reaches_in(&strip_test_items(&code), &module_path);
    files.insert(
        relative,
        File {
            module: path[0].clone(),
            reaches,
        },
    );
    for child in declared_modules(&code) {
        let mut next = path.to_vec();
        next.push(child);
        walk(root, &dir.join(name), &next, files);
    }
}

fn production_graph() -> BTreeMap<String, BTreeSet<String>> {
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in production_files().into_values() {
        graph
            .entry(file.module.clone())
            .or_default()
            .extend(file.reaches.into_iter().filter(|m| *m != file.module));
    }
    graph
}

fn two_cycles(graph: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<(String, String)> {
    let mut cycles = BTreeSet::new();
    for (a, reaches) in graph {
        for b in reaches {
            if graph.get(b).is_some_and(|back| back.contains(a)) {
                cycles.insert(ordered(a, b));
            }
        }
    }
    cycles
}

fn ordered(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_owned(), b.to_owned())
    } else {
        (b.to_owned(), a.to_owned())
    }
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

fn reaches_of(source: &str, module_path: &[&str]) -> BTreeSet<String> {
    let code = strip_test_items(&code_only(source));
    reaches_in(&code, module_path)
        .into_iter()
        .filter(|m| m != module_path[0])
        .collect()
}

fn code_only(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut attribute = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if rest.starts_with(b"/*") {
            let mut depth = 0;
            while i < bytes.len() {
                if bytes[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    if bytes[i] == b'\n' {
                        out.push(b'\n');
                    }
                    i += 1;
                }
            }
        } else if let Some(end) = raw_string_end(bytes, i) {
            let open = i + rest.iter().position(|b| *b == b'"').unwrap() + 1;
            let close = open
                + bytes[open..end]
                    .iter()
                    .rposition(|b| *b == b'"')
                    .unwrap_or(0);
            string_out(&mut out, &bytes[open..close.max(open)], attribute > 0);
            out.extend(bytes[i..end].iter().filter(|b| **b == b'\n'));
            i = end;
        } else if bytes[i] == b'"' || (rest.starts_with(b"b\"") && !ident_before(bytes, i)) {
            i += if bytes[i] == b'b' { 2 } else { 1 };
            let open = i;
            let mut lines = 0;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'\n' {
                    lines += 1;
                }
                i += 1;
            }
            string_out(&mut out, &bytes[open..i.min(bytes.len())], attribute > 0);
            out.extend(std::iter::repeat_n(b'\n', lines));
            i += 1;
        } else if bytes[i] == b'\'' {
            i = skip_char(bytes, i);
            out.extend_from_slice(b"' '");
        } else {
            match bytes[i] {
                b'[' if attribute > 0 => attribute += 1,
                b'[' if opens_attribute(&out) => attribute = 1,
                b']' if attribute > 0 => attribute -= 1,
                _ => {}
            }
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn opens_attribute(out: &[u8]) -> bool {
    let mut before = out.iter().rev().filter(|b| !b.is_ascii_whitespace());
    match before.next() {
        Some(b'#') => true,
        Some(b'!') => before.next() == Some(&b'#'),
        _ => false,
    }
}

fn string_out(out: &mut Vec<u8>, content: &[u8], in_attribute: bool) {
    let path = content.windows(2).any(|w| w == b"::")
        && content
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'$'));
    if in_attribute && path {
        out.push(b' ');
        out.extend_from_slice(content);
        out.push(b' ');
    } else {
        out.extend_from_slice(b"\"\"");
    }
}

fn ident_before(bytes: &[u8], i: usize) -> bool {
    i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
}

fn raw_string_end(bytes: &[u8], i: usize) -> Option<usize> {
    if ident_before(bytes, i) {
        return None;
    }
    let mut j = i;
    if bytes.get(j) == Some(&b'b') {
        j += 1;
    }
    if bytes.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let hashes = bytes[j..].iter().take_while(|b| **b == b'#').count();
    j += hashes;
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    let mut close = vec![b'"'];
    close.extend(std::iter::repeat_n(b'#', hashes));
    while j < bytes.len() {
        if bytes[j..].starts_with(&close) {
            return Some(j + close.len());
        }
        j += 1;
    }
    Some(bytes.len())
}

fn skip_char(bytes: &[u8], i: usize) -> usize {
    if bytes.get(i + 1) == Some(&b'\\') {
        let mut j = i + 3;
        while j < bytes.len() && bytes[j] != b'\'' {
            j += 1;
        }
        return j + 1;
    }
    let ch_len = match bytes.get(i + 1) {
        Some(b) if *b >= 0xF0 => 4,
        Some(b) if *b >= 0xE0 => 3,
        Some(b) if *b >= 0xC0 => 2,
        _ => 1,
    };
    if bytes.get(i + 1 + ch_len) == Some(&b'\'') {
        i + 2 + ch_len
    } else {
        i + 1
    }
}

fn strip_test_items(code: &str) -> String {
    const MARK: &str = "#[cfg(test)]";
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(at) = rest.find(MARK) {
        out.push_str(&rest[..at]);
        let item = &rest[at + MARK.len()..];
        let end = item_end(item);
        out.extend(item[..end].chars().filter(|c| *c == '\n'));
        rest = &item[end..];
    }
    out.push_str(rest);
    out
}

fn item_end(item: &str) -> usize {
    let bytes = item.as_bytes();
    let mut depth = 0usize;
    for (i, b) in bytes.iter().enumerate() {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth == 0 => return i,
            b'}' if depth == 1 => return i + 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' | b',' if depth == 0 => return i + 1,
            _ => {}
        }
    }
    bytes.len()
}

fn declared_modules(code: &str) -> Vec<String> {
    let code = strip_test_items(code);
    let tokens = tokens(&code);
    let mut names = Vec::new();
    let mut depth = 0usize;
    for (k, token) in tokens.iter().enumerate() {
        match token.as_str() {
            "{" => depth += 1,
            "}" => depth = depth.saturating_sub(1),
            "mod" if depth == 0 => {
                if let (Some(name), Some(";")) =
                    (tokens.get(k + 1), tokens.get(k + 2).map(String::as_str))
                {
                    names.push(name.clone());
                }
            }
            _ => {}
        }
    }
    names
}

fn tokens(code: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = code.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c.is_alphanumeric() || c == '_' || c == '$' {
            let mut end = at + c.len_utf8();
            while let Some(&(next, d)) = chars.peek() {
                if d.is_alphanumeric() || d == '_' {
                    end = next + d.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            out.push(code[at..end].to_owned());
        } else if c == ':' && chars.peek().is_some_and(|&(_, d)| d == ':') {
            chars.next();
            out.push("::".to_owned());
        } else if !c.is_whitespace() {
            out.push(c.to_string());
        }
    }
    out
}

fn reaches_in(code: &str, module_path: &[&str]) -> BTreeSet<String> {
    let tokens = tokens(code);
    refuse_what_the_scan_cannot_follow(&tokens, module_path);
    let mut reaches = BTreeSet::new();
    let mut k = 0;
    while k < tokens.len() {
        let token = tokens[k].as_str();
        let starts_path = k == 0 || tokens[k - 1] != "::";
        if (token == "crate" || token == "$crate")
            && starts_path
            && tokens.get(k + 1).map(String::as_str) == Some("::")
        {
            collect_heads(&tokens, k + 2, &mut reaches);
            k += 2;
            continue;
        }
        if token == "super" && starts_path && tokens.get(k + 1).map(String::as_str) == Some("::") {
            let mut ups = 0;
            let mut j = k;
            while tokens.get(j).map(String::as_str) == Some("super")
                && tokens.get(j + 1).map(String::as_str) == Some("::")
            {
                ups += 1;
                j += 2;
            }
            assert!(
                ups <= module_path.len(),
                "a relative path climbs above the crate in {}",
                module_path.join("::")
            );
            if ups == module_path.len() {
                collect_heads(&tokens, j, &mut reaches);
            } else {
                reaches.insert(module_path[0].to_owned());
            }
            k = j;
            continue;
        }
        k += 1;
    }
    reaches
}

fn refuse_what_the_scan_cannot_follow(tokens: &[String], module_path: &[&str]) {
    let at = |k: usize| tokens.get(k).map(String::as_str).unwrap_or("");
    let attribute = |k: usize| {
        at(k.wrapping_sub(1)) == "["
            && (at(k.wrapping_sub(2)) == "#"
                || (at(k.wrapping_sub(2)) == "!" && at(k.wrapping_sub(3)) == "#"))
    };
    for k in 0..tokens.len() {
        let refused = match at(k) {
            "include" => at(k + 1) == "!",
            "path" | "macro_use" | "macro_export" => attribute(k),
            "crate" | "super" => matches!(at(k + 1), "as" | "self"),
            _ => false,
        };
        assert!(
            !refused,
            "{} uses `{} {}`, which hides code or paths from the scan",
            module_path.join("::"),
            at(k),
            at(k + 1)
        );
    }
}

fn collect_heads(tokens: &[String], at: usize, reaches: &mut BTreeSet<String>) {
    let mut head = |k: usize| {
        let name = tokens[k].as_str();
        assert!(
            name.chars().all(|c| c.is_alphanumeric() || c == '_')
                && !(name == "self" && tokens.get(k + 1).is_some_and(|t| t == "as")),
            "a glob or alias of the crate root hides what it reaches: `{name}`"
        );
        if name != "self" {
            reaches.insert(name.to_owned());
        }
    };
    if tokens.get(at).map(String::as_str) != Some("{") {
        if at < tokens.len() {
            head(at);
        }
        return;
    }
    let mut depth = 0usize;
    let mut expect = true;
    for (k, token) in tokens.iter().enumerate().skip(at) {
        match token.as_str() {
            "{" => {
                depth += 1;
                expect = depth == 1;
            }
            "}" => {
                depth -= 1;
                if depth == 0 {
                    return;
                }
            }
            "," if depth == 1 => expect = true,
            _ if expect && depth == 1 => {
                head(k);
                expect = false;
            }
            _ => {}
        }
    }
}
