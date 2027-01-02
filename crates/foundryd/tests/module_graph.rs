use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

mod lex;

use lex::{Kind, lex};

const API_IMPORTERS: &[(&str, &str)] = &[
    ("daemon.rs", "the daemon serves the api"),
    (
        "daemon/listen.rs",
        "binds through api::bind and api::allowed and lists the machine through api::machine_names::Listing",
    ),
];

const SECRETS_REACHES: &[&str] = &[
    "base64",
    "file_stamp",
    "home",
    "lock",
    "private_folder",
    "removal",
    "update",
];

const RAISE_REACHES: &[&str] = &[];

const GITHUB_HTTP_REACHES: &[&str] = &[];

const WALL_REACHES: &[&str] = &[];

const GITHUB_TOKEN_READERS: &[(&str, &str)] = &[
    (
        "git_auth.rs",
        "reads a login's token and decides whether it is usable",
    ),
    ("secrets.rs", "holds the tokens and defines github_token"),
];

#[test]
fn no_module_imports_in_a_cycle() {
    let graph = production_graph();
    assert!(graph.len() > 1, "no modules were scanned");
    let found = components(&graph);
    assert!(
        found.is_empty(),
        "these modules import each other in a cycle: {found:?}; move what the lower one needs into it or a leaf module, or hand it over through a port"
    );
}

#[test]
fn components_are_the_strongly_connected_groups_of_two_or_more() {
    let edges = [
        ("a", "b"),
        ("b", "c"),
        ("c", "a"),
        ("c", "d"),
        ("d", "e"),
        ("e", "d"),
        ("f", "a"),
    ];
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (from, to) in edges {
        graph
            .entry(from.to_owned())
            .or_default()
            .insert(to.to_owned());
    }
    graph.entry("g".to_owned()).or_default();
    assert_eq!(
        components(&graph),
        BTreeSet::from([set(&["a", "b", "c"]), set(&["d", "e"])])
    );
}

const CUT_EDGES: &[(&str, &str, &str)] = &[
    (
        "daemon",
        "service",
        "the daemon moves the service's launchd log aside at start on macOS, and both make the data directory through home, so the service never names the daemon",
    ),
    (
        "api",
        "factory",
        "the api serves the factory's routes and fills its Carrier port and room Asker, so a run's worker calls and room asks reach the api without the factory naming it",
    ),
    (
        "sessions",
        "accounts",
        "accounts says which Claude sign-ins are removed or live here, and the login check lives in claude_auth, so accounts signs in without naming sessions",
    ),
    (
        "sessions",
        "gateway",
        "the gateway owns where its URL comes from, and sessions read it there, so the gateway reads its URL without naming sessions",
    ),
    (
        "sessions",
        "workspaces",
        "sessions are tidy's Running port, so tidy asks which sessions run and settles them without naming sessions",
    ),
    (
        "workspaces",
        "machine",
        "tidy hands its archive refusals to the machine sample through machine's Refusals port, so machine samples without naming the workspaces",
    ),
    (
        "api",
        "attention",
        "the api serves the attention routes and answers attention's typed refusals, so attention decides without naming the api",
    ),
    (
        "api",
        "placement",
        "the api serves the placement routes and is placement's Makes port, so placement makes and starts without naming the api",
    ),
    (
        "api",
        "schedule",
        "the api serves the schedule routes, and a schedule is handed the placement queue, not the api",
    ),
    (
        "coordinator",
        "accounts",
        "the coordinator is accounts' Orders port and says which of its refusals pass, so a sign-in keeps the shared account order without naming the coordinator",
    ),
    (
        "coordinator",
        "factory",
        "the coordinator checks factory settings with the factory's rules, and the factory asks who acts and for room on Vims through its ActingCoordinator port",
    ),
    (
        "coordinator",
        "lessons",
        "the coordinator is lessons' Edits port and says which of its refusals a lesson waits out, so the queue adds a lesson without naming the coordinator",
    ),
    (
        "coordinator",
        "lister",
        "the coordinator is the lister's Listing port, so the lister lists a joined machine without naming the coordinator",
    ),
    (
        "coordinator",
        "schedule",
        "the coordinator is schedule's Fires port, so the firing loop asks who acts and records a slot without naming the coordinator",
    ),
    (
        "coordinator",
        "sync",
        "the coordinator sends over sync, and a link hands settings, edits and answers to sync's Coordinates port",
    ),
    (
        "factory",
        "sessions",
        "the factory starts sessions, and sessions owns what a session is sent and the result line its last message ends on, so sessions never name the factory",
    ),
    (
        "factory",
        "skills",
        "the factory's Vims host unpacks the skills tar with an exec of its own, so skills builds the tar without naming the factory",
    ),
    (
        "join",
        "sync",
        "join serves the keyed peer route over sync's links, and sync never reads join's keys",
    ),
];

#[test]
fn each_cut_cycle_keeps_only_its_one_direction() {
    let graph = production_graph();
    for (kept_from, kept_to, why) in CUT_EDGES {
        let reaches = |from: &str, to: &str| graph.get(from).is_some_and(|r| r.contains(to));
        assert!(
            reaches(kept_from, kept_to),
            "{kept_from} -> {kept_to}: {why}"
        );
        assert!(
            !reaches(kept_to, kept_from),
            "{kept_to} -> {kept_from}: {why}"
        );
    }
}

const UNREACHED: &[(&str, &str, &str)] = &[
    (
        "github_sign_in",
        "accounts",
        "a GitHub sign-in is no AI account: both hold a terminal through sign_in_terminal, so neither names the other",
    ),
    (
        "accounts",
        "github_sign_in",
        "a GitHub sign-in is no AI account: both hold a terminal through sign_in_terminal, so neither names the other",
    ),
    (
        "sign_in_terminal",
        "accounts",
        "sign_in_terminal holds a sign-in of any kind, so it never names one that uses it",
    ),
    (
        "factory",
        "accounts",
        "whether a program is missing is asked of process, so the factory never names the accounts of this machine",
    ),
    (
        "service",
        "sessions",
        "the service passes Claude Code's config directory variable through by claude_auth's name for it, so the service never names sessions",
    ),
    (
        "coordinator",
        "join",
        "a removed machine is read from the shared settings themselves, so the coordinator never names the join route",
    ),
    (
        "gateway",
        "attention",
        "the gateway raises its item through raise's Source port, so it never names what decides the list",
    ),
    (
        "placement",
        "attention",
        "placement raises its item through raise's Source port, so it never names what decides the list",
    ),
    (
        "sessions",
        "coordinator",
        "a session reads the wall clock from wall, the seam it shares with the coordinator, so sessions never name the coordinator",
    ),
    (
        "skills",
        "attention",
        "skills raise their items through raise's Source port, so they never name what decides the list",
    ),
];

#[test]
fn each_listed_module_never_names_the_module_it_must_not_reach() {
    let graph = production_graph();
    for (from, to, why) in UNREACHED {
        assert!(graph.contains_key(*from), "{from} is not a module");
        assert!(graph.contains_key(*to), "{to} is not a module");
        assert!(
            !graph.get(*from).is_some_and(|r| r.contains(*to)),
            "{from} -> {to}: {why}"
        );
    }
}

const ROUTE_FREE: &[&str] = &["attention"];

const HTTP_NAMES: &[&str] = &["axum", "CARRIED"];

#[test]
fn the_route_free_modules_name_no_http() {
    let files = production_files();
    for module in ROUTE_FREE {
        let paths: Vec<&String> = files
            .iter()
            .filter(|(_, file)| file.module == *module)
            .map(|(path, _)| path)
            .collect();
        assert!(!paths.is_empty(), "{module} has no production file");
        for path in paths {
            for name in HTTP_NAMES {
                assert!(
                    !names(path, name),
                    "{path} names {name}: its routes are served by the api"
                );
            }
        }
    }
}

#[test]
fn only_the_listed_files_outside_the_api_import_it() {
    let found: BTreeSet<String> = production_files()
        .iter()
        .filter(|(_, file)| file.module != "api" && file.reaches.contains("api"))
        .map(|(path, _)| path.clone())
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
fn the_raise_port_reaches_no_other_module() {
    let graph = production_graph();
    assert!(graph.contains_key("raise"), "raise is not a module");
    let found = graph.get("raise").cloned().unwrap_or_default();
    let listed: BTreeSet<String> = RAISE_REACHES.iter().map(|m| m.to_string()).collect();
    assert_eq!(found, listed);
}

#[test]
fn the_wall_clock_reaches_no_other_module() {
    let graph = production_graph();
    assert!(graph.contains_key("wall"), "wall is not a module");
    let found = graph.get("wall").cloned().unwrap_or_default();
    let listed: BTreeSet<String> = WALL_REACHES.iter().map(|m| m.to_string()).collect();
    assert_eq!(found, listed);
}

#[test]
fn githubs_rest_transport_reaches_no_other_module() {
    let graph = production_graph();
    assert!(
        graph.contains_key("github_http"),
        "github_http is not a module"
    );
    let found = graph.get("github_http").cloned().unwrap_or_default();
    let listed: BTreeSet<String> = GITHUB_HTTP_REACHES.iter().map(|m| m.to_string()).collect();
    assert_eq!(found, listed);
}

#[test]
fn only_git_auth_reads_a_github_token_from_the_store() {
    let found = files_that_name("github_token");
    let listed: BTreeSet<String> = GITHUB_TOKEN_READERS
        .iter()
        .map(|(p, _)| p.to_string())
        .collect();
    assert_eq!(found, listed);
}

mod exec_owner {
    use super::*;

    const OWNER: &str = "factory/vims/mod.rs";

    pub(super) fn builds_an_exec(code: &str) -> Vec<String> {
        let tokens = tokens(&strip_test_items(code));
        let mut found = Vec::new();
        for (k, token) in tokens.iter().enumerate() {
            let before = k.checked_sub(1).map(|b| tokens[b].as_str());
            let returned = before == Some(">") && k >= 2 && tokens[k - 2] == "-";
            let after = tokens.get(k + 1).map(String::as_str);
            let after_that = tokens.get(k + 2).map(String::as_str);
            match token.as_str() {
                "Exec"
                    if after == Some("{")
                        && !returned
                        && !matches!(before, Some("struct" | "impl" | "for")) =>
                {
                    found.push("an Exec literal".to_owned())
                }
                "argv" | "stdin" if before == Some(".") && after != Some("(") => {
                    found.push(format!("the {token} field"))
                }
                "argv" | "stdin" if after == Some(":") && after_that != Some("&") => {
                    found.push(format!("the {token} field"))
                }
                _ => {}
            }
        }
        found
    }

    #[test]
    fn only_the_vims_module_builds_an_exec_or_touches_its_argv_and_stdin() {
        let files = production_paths();
        assert!(files.contains(OWNER));
        let mut found = BTreeMap::new();
        for path in files.iter().filter(|path| *path != OWNER) {
            let source = source_of(path);
            if !source_names(&source, "Exec") {
                continue;
            }
            let hits = builds_an_exec(&code_only(&source));
            if !hits.is_empty() {
                found.insert(path.clone(), hits);
            }
        }
        assert!(
            found.is_empty(),
            "build each exec with Exec::script, Exec::script_with_stdin or Exec::shell, so the stdin's length always travels with it: {found:?}"
        );
        assert!(
            !builds_an_exec(&code_only(&fs::read_to_string(src().join(OWNER)).unwrap())).is_empty()
        );
    }

    #[test]
    fn every_shape_of_building_an_exec_is_seen() {
        let seen = |source: &str| !builds_an_exec(&code_only(source)).is_empty();
        for source in [
            "fn f() -> Exec { Exec { cwd: None, argv: vec![], stdin: tar } }",
            "fn f(e: Exec) -> Exec { Exec { no_wait: false, ..e } }",
            "let e = vims::Exec{ argv };",
            "let e = match x { A => Exec { no_wait: false, ..e }, B => e };",
            "let e = match x { _ => Exec { argv, stdin, cwd, timeout_seconds, no_wait } };",
            "fn f(mut e: Exec) { e.stdin = body; }",
            "fn f(mut e: Exec) { e.argv.push(len); }",
            "fn f(e: &Exec) -> usize { e . stdin.len() }",
            "let e = Exec { stdin, ..Exec::shell(\"true\") };",
        ] {
            assert!(seen(source), "{source}");
        }
        for source in [
            "fn f() -> Exec { Exec::script(SCRIPT, \"name\", args) }",
            "fn f(call: &Call) { call.argv(); child.stdin(Stdio::piped()); }",
            "fn f(stdin: &[u8], argv: &[&str]) {}",
            "let s = \"Exec { argv: x }\";",
            "// Exec { stdin: x }\nfn g() {}",
            "#[cfg(test)]\nmod tests {\n    fn f() -> Exec { Exec { stdin: vec![], ..x } }\n}\n",
        ] {
            assert!(!seen(source), "{source}");
        }
    }
}

mod machine_name_owner {
    use super::*;

    const FALLBACKS: &[&str] = &["map_or_else", "unwrap_or_else", "unwrap_or", "map_or"];

    const FINDS: &[&str] = &["find", "find_map", "filter", "position"];

    pub(super) fn names_a_machine_by_hand(code: &str) -> usize {
        let tokens = tokens(&strip_test_items(code));
        tokens
            .iter()
            .enumerate()
            .filter(|(k, token)| {
                let window = statement_from(&tokens, *k);
                let has = |name: &str| window.iter().any(|t| t == name);
                *token == "machines"
                    && FINDS.iter().any(|f| has(f))
                    && has("name")
                    && has("to_string")
                    && FALLBACKS.iter().any(|f| has(f))
            })
            .count()
    }

    fn statement_from(tokens: &[String], start: usize) -> &[String] {
        let mut depth = 0usize;
        for (k, token) in tokens.iter().enumerate().skip(start) {
            match token.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" if depth == 0 => return &tokens[start..k],
                ")" | "]" | "}" => depth -= 1,
                ";" | "," if depth == 0 => return &tokens[start..k],
                _ => {}
            }
        }
        &tokens[start..]
    }

    #[test]
    fn a_machine_name_else_its_id_is_read_only_through_the_shared_settings() {
        let files = production_paths();
        assert!(!files.is_empty());
        let found = counted_in_sources(|source| {
            if source.contains("machines") {
                names_a_machine_by_hand(&code_only(source))
            } else {
                0
            }
        });
        assert!(
            found.is_empty(),
            "name a machine with SharedSettings::machine_name: {found:?}"
        );
    }

    #[test]
    fn every_hand_spelling_of_the_machine_name_is_seen() {
        let seen = |source: &str| names_a_machine_by_hand(&code_only(source)) > 0;
        for source in [
            "fn f() { settings.machines.iter().find(|m| m.id == machine).map_or_else(|| machine.to_string(), |m| m.name.clone()) }",
            "fn f() { let machine = settings\n.machines\n.iter()\n.find(|m| m.id == w.owner)\n.map_or_else(|| w.owner.to_string(), |m| m.name.clone()); }",
            "fn f() { match target { Target::Machine(id) => machines.iter().find(|machine| machine.id == id).map_or_else(|| id.to_string(), |machine| machine.name.clone()), } }",
            "fn f() { held.machines.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or_else(|| id.to_string()) }",
            "fn f() { s.machines.iter().find(|m| m.id == id).map_or(id.to_string(), |m| m.name.clone()) }",
            "fn f() { let n = settings.machines.iter().filter(|machine| machine.id == run.target.machine_of_the_run_that_is_long).next().map(|machine| machine.name.clone()).unwrap_or_else(|| run.target.machine_of_the_run_that_is_long.to_string()); }",
            "fn f() { let n = s.machines.iter().find(|m| m.id == id).map(|m| m.name.clone()).unwrap_or(id.to_string()); let x = 1; }",
        ] {
            assert!(seen(source), "{source}");
        }
        for source in [
            "fn f() { settings.machine_name(machine) }",
            "fn f() { settings.machines.iter().find(|m| m.id == id).map(|m| m.name.clone()) }",
            "fn f() { let m = settings.machines.iter().find(|m| m.id == id); let n = id.to_string().unwrap_or(name); }",
            "fn f() { let a = \"machines.iter().find().map_or_else(|| x.to_string(), |m| m.name)\"; }",
            "#[cfg(test)]\nmod tests {\n    fn f() { s.machines.iter().find(|m| m.id == id).map_or_else(|| id.to_string(), |m| m.name.clone()) }\n}\n",
        ] {
            assert!(!seen(source), "{source}");
        }
    }
}

fn names(path: &str, name: &str) -> bool {
    source_names(&source_of(path), name)
}

fn source_names(source: &str, name: &str) -> bool {
    code_tokens_if_holding(source, name)
        .iter()
        .any(|token| token == name)
}

#[test]
fn a_name_in_test_code_comments_or_strings_is_not_a_read() {
    let source = concat!(
        "/// [`crate::secrets::github_token`]\n",
        "let a = \"github_token\";\n",
        "#[cfg(test)]\nmod tests {\n    fn f() { github_token(s, l); }\n}\n",
    );
    let read = |code: &str| {
        tokens(&strip_test_items(&code_only(code)))
            .iter()
            .any(|token| token == "github_token")
    };
    assert!(!read(source));
    assert!(read("let t = secrets::github_token(s, l);\n"));
    assert!(read("use crate::secrets::{github_token as read};\n"));
}

#[test]
fn the_test_only_roots_are_read_from_lib_rs() {
    let roots = test_only_roots();
    for name in [
        "test_env",
        "test_log",
        "web_gate_steps",
        "web_limits",
        "web_types",
    ] {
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
    for (path, file) in files {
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
        || an_out_of_line_test(path)
}

fn an_out_of_line_test(path: &str) -> bool {
    path.ends_with("tests.rs") || path.split('/').any(|part| part == "tests")
}

fn binary_only_files() -> BTreeSet<String> {
    path_attributes(&fs::read_to_string(src().join("main.rs")).unwrap())
}

fn path_attributes(source: &str) -> BTreeSet<String> {
    lex(source)
        .into_iter()
        .filter(|span| span.kind == Kind::Str)
        .filter(|span| {
            let before: String = source[..span.start]
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            before.ends_with("#[path=")
        })
        .map(|span| string_content(&source[span.start..span.end]).to_string())
        .collect()
}

#[test]
fn a_file_main_rs_names_with_a_path_attribute_is_scanned_under_its_folders_module() {
    let source = concat!(
        "#[path = \"workspaces/review.rs\"]\n",
        "mod review;\n",
        "// #[path = \"in_a_comment.rs\"]\n",
        "#[doc = \"not_a_path.rs\"]\n",
        "fn f() { let s = \"a_string.rs\"; }\n",
    );
    assert_eq!(path_attributes(source), set(&["workspaces/review.rs"]));
    let files = production_files();
    let review = &files["workspaces/review.rs"];
    assert_eq!(review.module, "workspaces");
    assert!(review.reaches.contains("process"), "{:?}", review.reaches);
    assert!(!outside_the_scan("workspaces/review.rs"));
}

#[test]
fn a_binary_file_reaches_the_library_through_its_crate_name() {
    let code = |source: &str| strip_test_items(&code_only(source));
    let source = concat!(
        "use foundryd::secrets::github_token;\n",
        "use foundryd::{api, clock::Clock};\n",
        "fn f() { let s = \"foundryd::join\"; other::foundryd::sync(); }\n",
        "#[cfg(test)]\nmod tests {\n    use foundryd::store::Store;\n}\n",
    );
    assert_eq!(
        binary_reaches(&code(source), "workspaces"),
        set(&["api", "clock", "secrets"])
    );
    for source in ["use crate::review::x;\n", "use super::x;\n"] {
        let result = std::panic::catch_unwind(|| binary_reaches(&code(source), "workspaces"));
        assert!(result.is_err(), "{source}");
    }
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
fn c_strings_and_raw_c_strings_hide_what_they_hold() {
    let source = concat!(
        "let a = cr#\"x \" y\"#; crate::store::open();\n",
        "let b = cr#\"q \" crate::api \"#;\n",
        "let c = c\"crate::join\";\n",
    );
    assert_eq!(reaches_of(source, &["placement"]), set(&["store"]));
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

fn source_of(path: &str) -> String {
    fs::read_to_string(src().join(path)).unwrap()
}

static PRODUCTION_PATHS: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
    let root = src();
    let mut paths = BTreeSet::new();
    for name in declared_modules(&code_only(&source_of("lib.rs"))) {
        walk_paths(&root, &root, &[name], &mut paths);
    }
    for path in binary_only_files() {
        assert!(paths.insert(path.clone()), "{path} is scanned twice");
    }
    assert!(!paths.is_empty(), "no production file was scanned");
    paths
});

fn production_paths() -> &'static BTreeSet<String> {
    &PRODUCTION_PATHS
}

fn walk_paths(root: &Path, dir: &Path, path: &[String], paths: &mut BTreeSet<String>) {
    let file = module_file(dir, path);
    let source = fs::read_to_string(&file).unwrap();
    paths.insert(under(root, &file));
    if !may_declare_a_module(&source) {
        return;
    }
    for child in declared_modules(&code_only(&source)) {
        let mut next = path.to_vec();
        next.push(child);
        walk_paths(root, &dir.join(path.last().unwrap()), &next, paths);
    }
}

fn may_declare_a_module(source: &str) -> bool {
    source.match_indices("mod").any(|(at, word)| {
        let rest = &source[at + word.len()..];
        let name = rest.trim_start();
        let end = name
            .trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$'))
            .trim_start();
        name.starts_with('/') || (name.len() < rest.len() && end.starts_with([';', '/']))
    })
}

static PRODUCTION_FILES: LazyLock<BTreeMap<String, File>> = LazyLock::new(|| {
    let root = src();
    let mut files = BTreeMap::new();
    let lib = code_only(&fs::read_to_string(root.join("lib.rs")).unwrap());
    refuse_what_the_scan_cannot_follow(&tokens(&strip_test_items(&lib)), &["lib.rs"]);
    for name in declared_modules(&lib) {
        walk(&root, &root, &[name], &mut files);
    }
    for path in binary_only_files() {
        let module = path.split('/').next().unwrap().trim_end_matches(".rs");
        let source = fs::read_to_string(root.join(&path)).unwrap();
        let reaches = binary_reaches(&strip_test_items(&code_only(&source)), module);
        let file = File {
            module: module.to_owned(),
            reaches,
        };
        assert!(
            files.insert(path.clone(), file).is_none(),
            "{path} is scanned twice"
        );
    }
    assert!(!files.is_empty(), "no production file was scanned");
    files
});

fn production_files() -> &'static BTreeMap<String, File> {
    &PRODUCTION_FILES
}

fn module_file(dir: &Path, path: &[String]) -> PathBuf {
    let name = path.last().unwrap();
    let flat = dir.join(format!("{name}.rs"));
    let nested = dir.join(name).join("mod.rs");
    if flat.is_file() {
        flat
    } else if nested.is_file() {
        nested
    } else {
        panic!(
            "module {} has no file under {}",
            path.join("::"),
            dir.display()
        );
    }
}

fn under(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn walk(root: &Path, dir: &Path, path: &[String], files: &mut BTreeMap<String, File>) {
    let file = module_file(dir, path);
    let source = fs::read_to_string(&file).unwrap();
    let code = code_only(&source);
    let module_path: Vec<&str> = path.iter().map(String::as_str).collect();
    let reaches = reaches_in(&strip_test_items(&code), &module_path);
    files.insert(
        under(root, &file),
        File {
            module: path[0].clone(),
            reaches,
        },
    );
    for child in declared_modules(&code) {
        let mut next = path.to_vec();
        next.push(child);
        walk(root, &dir.join(path.last().unwrap()), &next, files);
    }
}

fn production_graph() -> BTreeMap<String, BTreeSet<String>> {
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for file in production_files().values() {
        graph
            .entry(file.module.clone())
            .or_default()
            .extend(file.reaches.iter().filter(|m| **m != file.module).cloned());
    }
    graph
}

fn components(graph: &BTreeMap<String, BTreeSet<String>>) -> BTreeSet<BTreeSet<String>> {
    let reach: BTreeMap<&str, BTreeSet<&str>> = graph
        .keys()
        .map(|module| (module.as_str(), reachable(graph, module)))
        .collect();
    graph
        .keys()
        .map(|a| {
            reach[a.as_str()]
                .iter()
                .filter(|b| reach.get(*b).is_some_and(|back| back.contains(a.as_str())))
                .map(|b| b.to_string())
                .collect::<BTreeSet<String>>()
        })
        .filter(|component| component.len() >= 2)
        .collect()
}

fn reachable<'a>(graph: &'a BTreeMap<String, BTreeSet<String>>, from: &str) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    let mut next: Vec<&str> = graph
        .get(from)
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    while let Some(module) = next.pop() {
        if seen.insert(module) {
            next.extend(graph.get(module).into_iter().flatten().map(String::as_str));
        }
    }
    seen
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
    let mut out = String::with_capacity(source.len());
    let mut attribute = 0usize;
    let mut at = 0;
    for span in lex(source).into_iter().filter(|s| s.kind != Kind::Word) {
        code_out(&mut out, &source[at..span.start], &mut attribute);
        let text = &source[span.start..span.end];
        match span.kind {
            Kind::Str => string_out(&mut out, string_content(text), attribute > 0),
            Kind::Char => out.push_str("' '"),
            Kind::Comment | Kind::Word => {}
        }
        out.extend(text.chars().filter(|c| *c == '\n'));
        at = span.end;
    }
    code_out(&mut out, &source[at..], &mut attribute);
    out
}

fn code_out(out: &mut String, code: &str, attribute: &mut usize) {
    for c in code.chars() {
        match c {
            '[' if *attribute > 0 => *attribute += 1,
            '[' if opens_attribute(out.as_bytes()) => *attribute = 1,
            ']' if *attribute > 0 => *attribute -= 1,
            _ => {}
        }
        out.push(c);
    }
}

fn string_content(text: &str) -> &str {
    match (text.find('"'), text.rfind('"')) {
        (Some(open), Some(close)) if close > open => &text[open + 1..close],
        _ => "",
    }
}

fn opens_attribute(out: &[u8]) -> bool {
    let mut before = out.iter().rev().filter(|b| !b.is_ascii_whitespace());
    match before.next() {
        Some(b'#') => true,
        Some(b'!') => before.next() == Some(&b'#'),
        _ => false,
    }
}

fn string_out(out: &mut String, content: &str, in_attribute: bool) {
    let path = content.contains("::")
        && content
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '$'));
    if in_attribute && path {
        out.push(' ');
        out.push_str(content);
        out.push(' ');
    } else {
        out.push_str("\"\"");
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

fn code_tokens(source: &str) -> Vec<String> {
    tokens(&strip_test_items(&code_only(source)))
}

fn code_tokens_if_holding(source: &str, literal: &str) -> Vec<String> {
    if source.contains(literal) {
        code_tokens(source)
    } else {
        Vec::new()
    }
}

static TOKENS_PER_FILE: LazyLock<BTreeMap<String, Vec<String>>> = LazyLock::new(|| {
    production_paths()
        .iter()
        .map(|path| (path.clone(), code_tokens(&source_of(path))))
        .collect()
});

fn count(tokens: &[String], shape: &[&str]) -> usize {
    tokens
        .windows(shape.len())
        .filter(|found| found.iter().zip(shape).all(|(token, want)| token == want))
        .count()
}

fn counted(measure: impl Fn(&[String]) -> usize) -> BTreeMap<String, usize> {
    TOKENS_PER_FILE
        .iter()
        .map(|(path, tokens)| (path.clone(), measure(tokens)))
        .filter(|(_, n)| *n > 0)
        .collect()
}

fn pinned(files: &[(&str, usize)]) -> BTreeMap<String, usize> {
    files
        .iter()
        .map(|(path, n)| (path.to_string(), *n))
        .collect()
}

fn files_that_name(name: &str) -> BTreeSet<String> {
    production_paths()
        .iter()
        .filter(|path| names(path, name))
        .cloned()
        .collect()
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

fn binary_reaches(code: &str, module: &str) -> BTreeSet<String> {
    let tokens = tokens(code);
    refuse_what_the_scan_cannot_follow(&tokens, &[module]);
    let mut reaches = BTreeSet::new();
    for k in 0..tokens.len() {
        let starts_path = k == 0 || tokens[k - 1] != "::";
        let path = starts_path && tokens.get(k + 1).map(String::as_str) == Some("::");
        match tokens[k].as_str() {
            "foundryd" if path => collect_heads(&tokens, k + 2, &mut reaches),
            "crate" | "$crate" | "super" => assert!(
                !path,
                "{module} names the binary's own root, which the scan cannot place"
            ),
            _ => {}
        }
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

mod one_rule_owners {
    use super::*;

    const ENDED: [&str; 2] = ["Finished", "Failed"];

    const NOT_ENDED: [&str; 6] = [
        "Starting",
        "Working",
        "WaitingForYou",
        "Idle",
        "Stuck",
        "Unreachable",
    ];

    fn without_paths_to(tokens: &[String], names: &[&str], owner: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(tokens.len());
        for token in tokens {
            let mut name = token.clone();
            if names.contains(&token.as_str()) && out.last().is_some_and(|t| t == "::") {
                if out.get(out.len().wrapping_sub(2)).map(String::as_str) != Some(owner) {
                    name = format!("{token}::other");
                }
                while out.last().is_some_and(|t| t == "::") {
                    out.pop();
                    out.pop();
                }
            }
            out.push(name);
        }
        out
    }

    fn other_ended(name: &str) -> Option<&'static str> {
        match name {
            "Finished" => Some("Failed"),
            "Failed" => Some("Finished"),
            _ => None,
        }
    }

    const NEAR: usize = 12;

    fn ended_copies(tokens: &[String]) -> usize {
        if !tokens.iter().any(|t| t == "SessionState") {
            return 0;
        }
        let every: Vec<&str> = ENDED.iter().chain(&NOT_ENDED).copied().collect();
        let t = without_paths_to(tokens, &every, "SessionState");
        let at = |k: usize| t.get(k).map(String::as_str);
        let listed = |sep: usize, member: usize| {
            matches!(at(sep), Some("|" | ",")) && at(member).is_some_and(|m| NOT_ENDED.contains(&m))
        };
        let mut found = 0;
        let mut k = 0;
        while k < t.len() {
            let Some(other) = other_ended(&t[k]) else {
                k += 1;
                continue;
            };
            let window = &t[k + 1..t.len().min(k + 1 + NEAR)];
            let stop = window
                .iter()
                .position(|s| matches!(s.as_str(), ";" | "{" | "}"))
                .unwrap_or(window.len());
            let Some(offset) = window[..stop].iter().position(|s| s == other) else {
                k += 1;
                continue;
            };
            let j = k + 1 + offset;
            let between = &t[k + 1..j];
            let arms = between.windows(2).any(|w| w[0] == "=" && w[1] == ">");
            let wider = listed(k.wrapping_sub(1), k.wrapping_sub(2)) || listed(j + 1, j + 2);
            let mut after = j + 1;
            while at(after) == Some(")") {
                after += 1;
            }
            let arm =
                at(after) == Some("if") || (at(after) == Some("=") && at(after + 1) == Some(">"));
            if !(arms || wider || arm) {
                found += 1;
            }
            k = j + 1;
        }
        found
    }

    #[test]
    fn only_session_state_decides_that_a_session_has_ended() {
        let found = counted_in_sources(|source| {
            ended_copies(&code_tokens_if_holding(source, "SessionState"))
        });
        assert!(
            found.is_empty(),
            "decide an ended session with SessionState::is_ended: {found:?}"
        );
    }

    #[test]
    fn each_known_spelling_of_the_ended_rule_is_a_copy() {
        let count = |code: &str| {
            let code = format!("use foundry_proto::state::SessionState;\n{code}");
            ended_copies(&tokens(&strip_test_items(&code_only(&code))))
        };
        for copy in [
            "let ended = matches!(r.body.state, SessionState::Finished | SessionState::Failed);",
            "if matches!(state, Failed | Finished) {}",
            "matches!(f.state(id), Some(foundry_proto::state::SessionState::Finished | SessionState::Failed))",
            "let e = s == SessionState::Finished || s == SessionState::Failed;",
            "let e = self.session.state == Failed || self.session.state == Finished;",
            "fn is_final(state: SessionState) -> bool {\n    matches!(state, SessionState::Finished | SessionState::Failed)\n}",
            "let open = s != SessionState::Finished && s != SessionState::Failed;",
            "let e = matches!(s, Some(Finished) | Some(Failed));",
            "let e = (s == Finished) || (s == Failed);",
            "let e = s == Some(SessionState::Finished) || s == Some(SessionState::Failed);",
            "let e = [SessionState::Finished, SessionState::Failed].contains(&s);",
            "const ENDED: &[SessionState] = &[SessionState::Failed, SessionState::Finished];",
            "if matches!(previous.state, Failed | Finished) || previous.failure.is_some() {}",
        ] {
            assert_eq!(count(copy), 1, "{copy}");
        }
        for other in [
            "match s { SessionState::Finished | SessionState::Failed => {} _ => {} }",
            "matches!(s, SessionState::Idle | SessionState::Finished | SessionState::Failed)",
            "matches!(s, SessionState::Finished | SessionState::Failed | SessionState::Stuck)",
            "let e = s.is_ended();",
            "let f = s == SessionState::Finished || t == Something::Else;",
            "match s { Some(SessionState::Finished | SessionState::Failed) => {} _ => {} }",
            "match s { Finished | Failed if late => {} _ => {} }",
            "match s { SessionState::Finished => \"finished\", SessionState::Failed => \"failed\", _ => \"\" }",
            "matches!(s, Stuck | Failed | Finished)",
            "use SessionState::{Failed, Finished, Idle};",
            "const ALL: [SessionState; 3] = [Idle, Finished, Failed];",
            "Some(OpState::Running | OpState::Failed | OpState::Finished) => false,",
            "let e = matches!(op, OpState::Finished | OpState::Failed);",
            "#[cfg(test)]\nfn f() { matches!(s, Finished | Failed); }\n",
            "// matches!(s, Finished | Failed)\nlet a = \"Finished | Failed)\";\n",
        ] {
            assert_eq!(count(other), 0, "{other}");
        }
        for elsewhere in [
            "enum OpState { Running, Finished, Failed, Cancelled }",
            "if matches!(state, Failed | Finished) {}",
        ] {
            let found = ended_copies(&tokens(&strip_test_items(&code_only(elsewhere))));
            assert_eq!(found, 0, "{elsewhere}");
        }
    }

    const LABEL_TEXT: &[(&str, usize, &str)] = &[
        (
            "factory/lifecycle/approval.rs",
            1,
            "a fixed refusal sentence that opens with factory:ready in prose; prose naming a label mid-sentence is out of this rule",
        ),
        (
            "factory/lifecycle/state.rs",
            8,
            "State::PREFIX and State::label, the one table of the seven labels",
        ),
    ];

    fn strings_where(literal: &str, wanted: impl Fn(&str) -> bool) -> BTreeMap<String, usize> {
        counted_in_sources(|source| strings_holding(source, literal, &wanted))
    }

    fn is_label(text: &str) -> bool {
        text.strip_prefix("factory:")
            .is_some_and(|rest| rest.chars().next().is_none_or(is_label_char))
    }

    fn is_label_char(c: char) -> bool {
        c.is_ascii_lowercase() || c == '-' || c == '{'
    }

    #[test]
    fn only_the_factory_state_writes_a_factory_label() {
        let found = strings_where("factory:", is_label);
        let owner: BTreeMap<String, usize> = LABEL_TEXT
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            found, owner,
            "name a factory label through State::label, State::name or State::PREFIX"
        );
    }

    #[test]
    fn only_run_progress_names_a_factory_workspace() {
        let found = strings_where("fac/", |text| text.starts_with("fac/"));
        let owner = BTreeMap::from([("factory/runs/progress.rs".to_owned(), 1)]);
        assert_eq!(
            found, owner,
            "name a factory workspace through runs::progress::build_name"
        );
    }

    #[test]
    fn production_strings_skip_tests_and_comments_but_see_raw_and_split_strings() {
        let source = concat!(
            "const A: &str = \"factory:ready\";\n",
            "// \"factory:stuck\"\n",
            "let b = r#\"factory:building\"#;\n",
            "let c = format!(\n    \"{}\",\n    \"factory:pr-open\"\n);\n",
            "let d = \"factory: no token\";\n",
            "let e = name.strip_prefix(\"factory:\");\n",
            "let f = \"factory:stuck\n  more\";\n",
            "let g = format!(\"factory:{}\", name);\n",
            "#[cfg(test)]\nmod tests {\n    const E: &str = \"factory:triage\";\n}\n",
        );
        let labels: Vec<String> = production_strings(source)
            .into_iter()
            .filter(|s| is_label(s))
            .collect();
        assert_eq!(
            labels,
            [
                "factory:ready",
                "factory:building",
                "factory:pr-open",
                "factory:",
                "factory:stuck\n  more",
                "factory:{}"
            ]
        );
    }

    #[test]
    fn each_pending_file_exists() {
        for (path, _, _) in LABEL_TEXT {
            assert!(src().join(path).is_file(), "{path}");
        }
    }
}

fn production_strings(source: &str) -> Vec<String> {
    let mut code = String::with_capacity(source.len());
    let mut held = Vec::new();
    let mut at = 0;
    for span in lex(source).into_iter().filter(|s| s.kind != Kind::Word) {
        code.push_str(&source[at..span.start]);
        let text = &source[span.start..span.end];
        match span.kind {
            Kind::Str => {
                code.push_str(&format!(" __str_{}__ ", held.len()));
                held.push(string_content(text).to_owned());
            }
            Kind::Char => code.push_str("' '"),
            Kind::Comment | Kind::Word => {}
        }
        code.extend(text.chars().filter(|c| *c == '\n'));
        at = span.end;
    }
    code.push_str(&source[at..]);
    tokens(&strip_test_items(&code))
        .iter()
        .filter_map(|token| {
            token
                .strip_prefix("__str_")?
                .strip_suffix("__")?
                .parse()
                .ok()
        })
        .map(|i: usize| held[i].clone())
        .collect()
}

fn strings_holding(source: &str, literal: &str, wanted: impl Fn(&str) -> bool) -> usize {
    if !source.contains(literal) {
        return 0;
    }
    production_strings(source)
        .iter()
        .filter(|text| text.contains(literal) && wanted(text))
        .count()
}

fn files_with_string(needle: &str) -> BTreeSet<String> {
    counted_in_sources(|source| strings_holding(source, needle, |_| true))
        .into_keys()
        .collect()
}

fn strings_per_file(wanted: impl Fn(&str) -> bool) -> BTreeMap<String, usize> {
    counted_in_sources(|source| {
        production_strings(source)
            .iter()
            .filter(|text| wanted(text))
            .count()
    })
}

fn counted_in_sources(measure: impl Fn(&str) -> usize) -> BTreeMap<String, usize> {
    production_paths()
        .iter()
        .map(|path| (path.clone(), measure(&source_of(path))))
        .filter(|(_, n)| *n > 0)
        .collect()
}

mod scan_cost {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn production_paths_are_the_keys_of_production_files() {
        let keys: BTreeSet<String> = production_files().keys().cloned().collect();
        assert_eq!(*production_paths(), keys);
    }

    #[test]
    fn a_file_is_lexed_for_submodules_only_when_it_may_declare_one() {
        for source in [
            "mod a;\n",
            "pub(crate) mod a;\n",
            "mod\n    a\n;\n",
            "mod /* why */ a;\n",
            "mod// why\na;\n",
            "mod a // why\n;\n",
            "mod tests {}\nmod a;\n",
        ] {
            assert_eq!(declared_modules(&code_only(source)), ["a"], "{source}");
            assert!(may_declare_a_module(source), "{source}");
        }
        for source in [
            "",
            "fn f() { let model = module; }\n",
            "#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
            "mod inline { fn f() {} }\n",
        ] {
            assert!(declared_modules(&code_only(source)).is_empty(), "{source}");
            assert!(!may_declare_a_module(source), "{source}");
        }
    }

    const EVERY_KIND: &str = concat!(
        "const A: &str = \"plain needle\";\n",
        "let b = r#\"raw \"needle\" text\"#;\n",
        "let c = \"first needle\n  second line\";\n",
        "// \"needle in a line comment\"\n",
        "/* \"needle in a\n block comment\" */ let d = \"after needle\";\n",
        "#[cfg(test)]\nmod tests {\n    const E: &str = \"needle in a test\";\n}\n",
        "#[cfg(test)]\nconst F: &str = \"needle in a test item\"; const G: &str = \"needle last\";\n",
    );

    #[test]
    fn production_strings_reads_every_kind_of_string_once_and_no_test_or_comment() {
        assert_eq!(
            production_strings(EVERY_KIND),
            [
                "plain needle",
                "raw \"needle\" text",
                "first needle\n  second line",
                "after needle",
                "needle last",
            ]
        );
    }

    #[test]
    fn five_thousand_strings_are_read_in_under_a_second() {
        let literals = 5_000;
        let mut source = String::new();
        for n in 0..literals {
            source.push_str(&match n % 4 {
                0 => format!("const S{n}: &str = \"text {n}\";\n"),
                1 => format!("const S{n}: &str = r#\"text {n}\"#;\n"),
                2 => format!("// \"comment {n}\"\nconst S{n}: &str = \"text\n{n}\";\n"),
                _ => format!(
                    "#[cfg(test)]\nconst T{n}: &str = \"test\";\nconst S{n}: &str = \"text {n}\";\n"
                ),
            });
        }
        let started = Instant::now();
        let found = production_strings(&source);
        let took = started.elapsed();
        assert_eq!(found.len(), literals);
        assert!(found.iter().all(|text| text.starts_with("text")));
        assert!(took < Duration::from_secs(1), "{took:?}");
    }

    #[test]
    fn the_name_filter_keeps_raw_identifiers_and_drops_comments_strings_and_tests() {
        for source in [
            "fn f() { needle(); }\n",
            "fn f() { r#needle(); }\n",
            "#[serde(with = \"crate::needle\")]\nstruct A;\n",
        ] {
            assert!(source_names(source, "needle"), "{source}");
        }
        for source in [
            "",
            "fn f() { other(); }\n",
            "fn f() { needles(); }\n",
            "// needle()\nfn f() {}\n",
            "/* needle() */ fn f() {}\n",
            "fn f() { g(\"needle\"); }\n",
            "#[cfg(test)]\nmod tests {\n    fn f() { needle(); }\n}\n",
        ] {
            assert!(!source_names(source, "needle"), "{source}");
        }
    }

    #[test]
    fn the_string_filter_keeps_raw_strings_and_drops_comments_code_and_tests() {
        let holding = |source: &str| strings_holding(source, "needle", |_| true);
        assert_eq!(holding(EVERY_KIND), 5);
        for source in [
            "const A: &str = \"a needle here\";\n",
            "const A: &str = r#\"needle\"#;\n",
            "const A: &str = r#\"say \"needle\"\"#;\n",
        ] {
            assert_eq!(holding(source), 1, "{source}");
        }
        for source in [
            "",
            "const A: &str = \"other\";\n",
            "// \"needle\"\nconst A: &str = \"other\";\n",
            "/* r#\"needle\"# */\n",
            "fn needle() -> &'static str { \"other\" }\n",
            "#[cfg(test)]\nmod tests {\n    const A: &str = \"needle\";\n}\n",
        ] {
            assert_eq!(holding(source), 0, "{source}");
        }
        assert_eq!(
            strings_holding(EVERY_KIND, "needle", |text| text.starts_with("needle")),
            1
        );
    }
}

mod session_credentials {
    use super::*;

    const GATEWAY_KEY_NAMERS: &[(&str, &str)] = &[
        (
            "daemon.rs",
            "reads the key once at start to say whether it is used",
        ),
        (
            "factory/held.rs",
            "reports whether the key is set, never its value",
        ),
        (
            "gateway.rs",
            "stored_gateway reads the key each start uses, a session's and a review terminal's",
        ),
        ("secrets.rs", "holds the key and defines GATEWAY"),
        (
            "sessions/mod.rs",
            "given_or_write fills an older session's given file",
        ),
    ];

    const BASE_URL_NAMERS: &[(&str, &str)] = &[
        (
            "gateway.rs",
            "Gateway::env and issued_env give a child the gateway's URL",
        ),
        (
            "sessions/claude.rs",
            "the key route reads an issued-key session's URL back from the settings file",
        ),
    ];

    const AUTH_TOKEN_NAMERS: &[(&str, &str)] = &[
        (
            "api/review_round.rs",
            "MODEL_KEY_VAR hides the review round's key in the stderr tail",
        ),
        (
            "gateway.rs",
            "Gateway::env gives a child the gateway's key, and issued_env an issued key or none",
        ),
        (
            "sessions/claude.rs",
            "the given file and the inherited credentials name the variable",
        ),
    ];

    #[test]
    fn only_gateway_env_gives_a_child_the_gateway() {
        assert_eq!(
            files_with_string("ANTHROPIC_BASE_URL"),
            listed(BASE_URL_NAMERS)
        );
        assert_eq!(
            files_with_string("ANTHROPIC_AUTH_TOKEN"),
            listed(AUTH_TOKEN_NAMERS)
        );
    }

    const REVIEW_TOKEN_NAMERS: &[(&str, &str)] = &[
        (
            "factory/github/gh.rs",
            "gh runs with the variable removed from its environment",
        ),
        (
            "git_auth.rs",
            "helpers_off_env blanks the variable a terminal could inherit",
        ),
        (
            "github_sign_in.rs",
            "gh's sign-in runs with the variable removed, since gh refuses to sign in while it is set",
        ),
        (
            "workspaces/mod.rs",
            "REVIEW_TOKEN_VAR names the review terminal's token, which create sets and the review round reads",
        ),
    ];

    #[test]
    fn only_review_token_var_names_the_review_terminals_token() {
        assert_eq!(
            files_with_string("GITHUB_TOKEN"),
            listed(REVIEW_TOKEN_NAMERS)
        );
        assert!(names("workspaces/review.rs", "REVIEW_TOKEN_VAR"));
        assert!(names("workspaces/create.rs", "REVIEW_TOKEN_VAR"));
    }

    fn listed(pins: &[(&str, &str)]) -> BTreeSet<String> {
        pins.iter().map(|(path, _)| path.to_string()).collect()
    }

    #[test]
    fn only_the_listed_files_name_the_gateway_key() {
        let found = files_that_name("GATEWAY");
        assert_eq!(found, listed(GATEWAY_KEY_NAMERS));
        let named: BTreeSet<String> =
            counted_in_sources(|source| strings_holding(source, "gateway", |s| s == "gateway"))
                .into_keys()
                .collect();
        assert_eq!(named, set(&["secrets.rs"]));
    }

    #[test]
    fn production_strings_hold_code_strings_only() {
        let strings = production_strings(concat!(
            "const A: &str = \"ANTHROPIC_BASE_URL\";\n",
            "fn f() { env.push((\"GITHUB_TOKEN\".into(), t)); let r = r#\"raw \"x\" GH\"#; }\n",
            "// \"in a comment\"\n",
            "/// \"in a doc\"\n",
            "#[cfg(test)]\nmod tests {\n    const B: &str = \"in a test\";\n}\n",
            "fn last() -> char { let _ = '\"'; \"after\".len() as u8 as char }\n",
        ));
        assert_eq!(
            strings,
            vec![
                "ANTHROPIC_BASE_URL".to_string(),
                "GITHUB_TOKEN".to_string(),
                "raw \"x\" GH".to_string(),
                "after".to_string(),
            ]
        );
    }
}

mod one_owner_round {
    use super::*;

    #[test]
    fn only_git_auth_names_the_allowed_git_transports() {
        for needle in ["ALLOW_PROTOCOL", "https:file"] {
            assert_eq!(
                files_with_string(needle),
                set(&["git_auth.rs"]),
                "{needle}: widen a git call's transports through git_auth::allow_local_remote, and read them through git_auth::allowed_protocols"
            );
        }
    }

    #[test]
    fn only_the_vims_answer_reads_a_workspace_id_by_its_shape() {
        assert_eq!(
            files_with_string("wsp_"),
            set(&["factory/vims/answer.rs"]),
            "ask Operation::is_workspace whether a Vims entry is a workspace"
        );
    }

    const HOOK_NAMES: [&str; 9] = [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "Notification",
        "Stop",
        "StopFailure",
        "SessionEnd",
        "PermissionRequest",
    ];

    const IDLE_NOTICE: [&str; 2] = ["idle_prompt", "Claude is waiting for your input"];

    const HOOK_NAME_SPELLERS: &[(&str, usize, &str)] = &[
        (
            "factory/vims/relay/hook.rs",
            7,
            "the Python hook a Vims host runs reads each event by name; it runs on the host, outside the binary",
        ),
        (
            "factory/vims/relay/scripts.rs",
            10,
            "the Python journal_state copy a Vims host runs; it has no StopFailure branch where Hook::from_payload has one, a question on the round's PR",
        ),
        (
            "sessions/state.rs",
            11,
            "Hook's one table of event names, IDLE_KIND and IDLE_MESSAGE",
        ),
    ];

    fn spellings(text: &str, needles: &[&str]) -> usize {
        needles
            .iter()
            .map(|needle| {
                usize::from(text == *needle)
                    + ["\"", "'"]
                        .iter()
                        .map(|quote| text.matches(&format!("{quote}{needle}{quote}")).count())
                        .sum::<usize>()
            })
            .sum()
    }

    #[test]
    fn only_the_session_state_spells_a_hook_event_or_the_idle_notice() {
        let needles: Vec<&str> = HOOK_NAMES.iter().chain(&IDLE_NOTICE).copied().collect();
        let found = counted_in_sources(|source| {
            if !needles.iter().any(|needle| source.contains(needle)) {
                return 0;
            }
            production_strings(source)
                .iter()
                .map(|text| spellings(text, &needles))
                .sum()
        });
        let pinned: BTreeMap<String, usize> = HOOK_NAME_SPELLERS
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            found, pinned,
            "name a Claude Code hook event through Hook::from_name and Hook::name in sessions/state.rs"
        );
    }

    #[test]
    fn a_hook_event_is_spelled_whole_or_quoted_inside_a_script() {
        assert_eq!(spellings("Stop", &HOOK_NAMES), 1);
        assert_eq!(spellings("    elif hook == \"Stop\":\n", &HOOK_NAMES), 1);
        assert_eq!(
            spellings(
                "elif hook in (\"PreToolUse\", \"PostToolUse\"):",
                &HOOK_NAMES
            ),
            2
        );
        assert_eq!(spellings("if name == 'StopFailure':", &HOOK_NAMES), 1);
        assert_eq!(spellings("Stopped", &HOOK_NAMES), 0);
        assert_eq!(spellings("the session's Stop hook", &HOOK_NAMES), 0);
    }
}

mod git_auth_owners {
    use super::*;

    #[test]
    fn only_git_auth_pins_a_git_call_to_one_repo() {
        for needle in ["GIT_DIR", "GIT_COMMON_DIR"] {
            assert_eq!(
                files_with_string(needle),
                set(&["git_auth.rs"]),
                "{needle}: point a git call at one repository with git_auth::in_repo"
            );
        }
    }

    const GH_TOKEN_SPELLERS: &[(&str, usize, &str)] = &[
        (
            "factory/messages.rs",
            2,
            "the factory brief's sentences tell the agent Foundry set the variable and never to set it",
        ),
        ("git_auth.rs", 1, "GH_TOKEN_VAR"),
    ];

    #[test]
    fn only_git_auth_names_the_gh_token_variable() {
        let found = counted_in_sources(|source| strings_holding(source, "GH_TOKEN", |_| true));
        let pinned: BTreeMap<String, usize> = GH_TOKEN_SPELLERS
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            found, pinned,
            "name the variable gh reads its token from with git_auth::GH_TOKEN_VAR"
        );
    }

    #[test]
    fn only_git_auth_names_the_gh_prompt_settings() {
        for needle in ["GH_PROMPT_DISABLED", "GH_NO_UPDATE_NOTIFIER"] {
            assert_eq!(
                files_with_string(needle),
                set(&["git_auth.rs"]),
                "{needle}: keep a gh call from prompting with git_auth::gh_without_prompts"
            );
        }
    }

    #[test]
    fn only_the_factory_builds_an_issues_github_page() {
        let found: BTreeSet<String> = counted_in_sources(|source| {
            strings_holding(source, "/issues/", |text| {
                text.contains("github.com/") || text.contains("GITHUB_WEB")
            })
        })
        .into_keys()
        .collect();
        assert_eq!(
            found,
            set(&["factory/mod.rs"]),
            "build an issue's GitHub page with factory::issue_url"
        );
    }
}

mod vims_codes {
    use super::*;

    const REFUSAL_CODES: [&str; 10] = [
        "IDEMPOTENCY_KEY_REUSED",
        "PRECONDITION_FAILED",
        "NOT_FOUND",
        "UNAUTHORIZED",
        "UNAUTHENTICATED",
        "FORBIDDEN",
        "PERMISSION_DENIED",
        "INVALID_ARGUMENT",
        "BAD_REQUEST",
        "VALIDATION_FAILED",
    ];

    const CODE_SPELLERS: &[(&str, usize, &str)] = &[
        (
            "factory/vims/fake.rs",
            2,
            "the fake plays Vims, so it answers with Vims's codes and never reads one",
        ),
        (
            "factory/vims/mod.rs",
            10,
            "REFUSALS, PRECONDITION_FAILED and NOT_FOUND",
        ),
    ];

    #[test]
    fn only_the_vims_module_spells_a_code_vims_refuses_with() {
        let holds_a_code = |text: &str| REFUSAL_CODES.iter().any(|code| text.contains(code));
        let found = counted_in_sources(|source| {
            if !holds_a_code(source) {
                return 0;
            }
            production_strings(source)
                .iter()
                .filter(|text| holds_a_code(text))
                .count()
        });
        let pinned: BTreeMap<String, usize> = CODE_SPELLERS
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            found, pinned,
            "ask Refusal::is_not_found or VimsError::is_not_found, or compare with the code's constant in factory::vims"
        );
    }
}

mod worktree_branch {
    use super::*;

    #[test]
    fn only_the_workspaces_git_edge_reads_which_branch_a_worktree_is_on() {
        assert_eq!(
            files_with_string("symbolic-full-name"),
            set(&["workspaces/git.rs"]),
            "ask Inner::on_branch or Inner::at_head whether a worktree is on its branch"
        );
    }
}

mod github_web {
    use super::*;

    #[test]
    fn only_git_auth_spells_githubs_web_origin() {
        assert_eq!(
            files_with_string("https://github.com"),
            set(&["git_auth.rs"]),
            "name GitHub's web origin with git_auth::GITHUB_WEB, ask git_auth::github_page whether a link points at GitHub, and build a clone URL with git_auth::clone_url"
        );
    }

    const ORIGIN_READERS: &[(&str, &str)] = &[
        (
            "api/factory/settings.rs",
            "the turn-on refusal names the origin a factory's repo URL must start with",
        ),
        (
            "sessions/result_line.rs",
            "a pull request URL is the origin, owner, name and number",
        ),
        ("factory/mod.rs", "github_repo, pull_url and issue_url"),
        ("git_auth.rs", "GITHUB_WEB, github_page and clone_url"),
        (
            "sessions/factory.rs",
            "a URL rewrite of the origin would answer github.com before the askpass",
        ),
        (
            "skills/hub.rs",
            "the factory-build install command clones from the origin through git_auth::github_web",
        ),
    ];

    #[test]
    fn only_the_listed_files_read_githubs_web_origin() {
        let mut found = files_with_string("GITHUB_WEB");
        found.extend(files_that_name("GITHUB_WEB"));
        found.extend(files_that_name("github_web"));
        let listed: BTreeSet<String> = ORIGIN_READERS
            .iter()
            .map(|(path, _)| path.to_string())
            .collect();
        assert_eq!(
            found, listed,
            "ask git_auth::github_page, or build the URL with factory::pull_url, factory::issue_url or git_auth::clone_url"
        );
    }
}

mod claude_config {
    use super::*;

    #[test]
    fn only_the_claude_edge_names_claude_codes_config_dir_variable() {
        assert_eq!(
            files_with_string("CLAUDE_CONFIG_DIR"),
            set(&["claude_auth.rs"]),
            "name the variable with claude_auth::CONFIG_DIR_VAR"
        );
    }
}

mod wall_clock_owner {
    use super::*;

    const EPOCH_READERS: &[(&str, usize, &str)] = &[
        (
            "api/projects.rs",
            2,
            "a settings branch is named for the second it was made",
        ),
        (
            "api/shares.rs",
            2,
            "a shared file's made time is its own modified time in milliseconds, None before 1970, not the clock",
        ),
        (
            "file_stamp.rs",
            1,
            "a file stamp settles in whole seconds against its mtime and ctime",
        ),
        (
            "usage.rs",
            2,
            "unix_now is the usage window's clock in whole seconds",
        ),
        (
            "wall.rs",
            2,
            "system_ms, this machine's wall clock in epoch milliseconds",
        ),
    ];

    fn epoch_counts(tokens: &[String]) -> usize {
        tokens.iter().filter(|t| *t == "UNIX_EPOCH").count()
    }

    #[test]
    fn only_wall_reads_the_wall_clock_as_epoch_milliseconds() {
        let found = counted_in_sources(|source| {
            epoch_counts(&code_tokens_if_holding(source, "UNIX_EPOCH"))
        });
        let pinned: BTreeMap<String, usize> = EPOCH_READERS
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            found, pinned,
            "read this machine's wall clock with wall::system_ms or wall::SystemWall"
        );
    }

    #[test]
    fn only_wall_defines_the_system_wall_clock() {
        let found: BTreeSet<String> = counted_in_sources(|source| {
            count(
                &code_tokens_if_holding(source, "SystemWall"),
                &["struct", "SystemWall"],
            ) + count(
                &code_tokens_if_holding(source, "system_ms"),
                &["fn", "system_ms"],
            )
        })
        .into_keys()
        .collect();
        assert_eq!(found, set(&["wall.rs"]));
    }

    #[test]
    fn an_epoch_read_is_counted_in_code_and_not_in_strings_or_tests() {
        let source = "use std::time::{SystemTime, UNIX_EPOCH};\nfn a() { let _ = \"UNIX_EPOCH\"; }\n#[cfg(test)]\nmod tests {\n    fn b() { std::time::UNIX_EPOCH; }\n}\n";
        assert_eq!(
            epoch_counts(&tokens(&strip_test_items(&code_only(source)))),
            1
        );
        assert_eq!(
            epoch_counts(&tokens(&code_only(
                "fn c() { SystemTime::now().duration_since(std::time::UNIX_EPOCH) }"
            ))),
            1
        );
    }
}

mod lesson_rollout_owner {
    use super::*;

    #[test]
    fn the_lesson_rollout_phrase_has_one_home_in_production_code() {
        assert_eq!(
            files_with_string("cannot add a lesson while"),
            set(&["coordinator/edit_rules.rs"]),
            "the rollout refusal's words are LESSON_ROLLOUT, and no production file but the edit rules spells them; older builds send the same words, so the coordinator sorts a refusal by that constant"
        );
    }
}

mod gateway_credential_owner {
    use super::*;

    const OWNER: &str = "gateway.rs";

    const RULE: &[(&str, &str)] = &[
        ("struct", "Gateway"),
        ("struct", "Missing"),
        ("fn", "gateway"),
        ("fn", "stored_gateway"),
        ("fn", "gateway_key"),
    ];

    fn defines(code: &str) -> BTreeSet<String> {
        let tokens = tokens(&strip_test_items(code));
        tokens
            .windows(2)
            .filter(|pair| {
                RULE.iter()
                    .any(|(kind, name)| pair[0] == *kind && pair[1] == *name)
            })
            .map(|pair| format!("{} {}", pair[0], pair[1]))
            .collect()
    }

    #[test]
    fn the_gateway_a_child_is_given_is_decided_only_in_the_gateway() {
        let mut found = BTreeMap::new();
        for path in production_paths() {
            let source = source_of(path);
            if !RULE.iter().any(|(_, name)| source.contains(name)) {
                continue;
            }
            let defined = defines(&code_only(&source));
            if !defined.is_empty() {
                found.insert(path.clone(), defined);
            }
        }
        let all: BTreeSet<String> = RULE
            .iter()
            .map(|(kind, name)| format!("{kind} {name}"))
            .collect();
        assert_eq!(
            found,
            BTreeMap::from([(OWNER.to_owned(), all)]),
            "the URL and key a session or review round is given, and why a half-set gateway refuses, live in gateway.rs"
        );
    }

    #[test]
    fn a_definition_is_seen_and_a_call_or_test_is_not() {
        let seen = |source: &str| defines(&code_only(source));
        assert_eq!(
            seen("pub(crate) fn stored_gateway(url: Option<String>) {}"),
            set(&["fn stored_gateway"])
        );
        assert_eq!(
            seen("#[derive(Clone)]\npub struct Gateway {\n    pub key: String,\n}\n"),
            set(&["struct Gateway"])
        );
        assert!(seen("fn f() { crate::gateway::stored_gateway(None, None); }").is_empty());
        assert!(seen("// fn gateway_key(k: String) {}\nfn g() {}").is_empty());
        assert!(seen("#[cfg(test)]\nmod tests {\n    struct Missing;\n}\n").is_empty());
    }
}

mod claude_login_owner {
    use super::*;

    const RULE: &[(&str, &str, &str)] = &[
        ("claude_auth.rs", "const", "CONFIG_DIR_VAR"),
        ("claude_auth.rs", "fn", "default_location"),
        ("claude_auth.rs", "enum", "LoggedOut"),
        ("claude_auth.rs", "fn", "logged_in"),
        ("claude_auth.rs", "fn", "logged_in_within"),
        ("accounts.rs", "fn", "removed_claude"),
        ("accounts.rs", "fn", "live_here"),
    ];

    fn defines(code: &str) -> BTreeSet<String> {
        let tokens = tokens(&strip_test_items(code));
        tokens
            .windows(2)
            .filter(|pair| {
                RULE.iter()
                    .any(|(_, kind, name)| pair[0] == *kind && pair[1] == *name)
            })
            .map(|pair| format!("{} {}", pair[0], pair[1]))
            .collect()
    }

    #[test]
    fn claude_codes_login_check_lives_in_claude_auth_and_the_account_rules_in_accounts() {
        let mut found: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for path in production_paths() {
            let source = source_of(path);
            if !RULE.iter().any(|(_, _, name)| source.contains(name)) {
                continue;
            }
            let defined = defines(&code_only(&source));
            if !defined.is_empty() {
                found.insert(path.clone(), defined);
            }
        }
        let mut owners: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (owner, kind, name) in RULE {
            owners
                .entry(owner.to_string())
                .or_default()
                .insert(format!("{kind} {name}"));
        }
        assert_eq!(
            found, owners,
            "the `claude auth status` check and the variable naming its folder live in claude_auth.rs, and which Claude sign-ins count here lives in accounts.rs"
        );
    }

    #[test]
    fn a_definition_is_seen_and_a_call_or_test_is_not() {
        let seen = |source: &str| defines(&code_only(source));
        assert_eq!(
            seen("pub(crate) async fn logged_in(claude: &[String]) {}"),
            set(&["fn logged_in"])
        );
        assert_eq!(
            seen("#[derive(Clone, Copy)]\npub enum LoggedOut {\n    NotLoggedIn,\n}\n"),
            set(&["enum LoggedOut"])
        );
        assert_eq!(
            seen("pub const CONFIG_DIR_VAR: &str = \"X\";"),
            set(&["const CONFIG_DIR_VAR"])
        );
        assert!(seen("fn f() { crate::claude_auth::logged_in(&[], None); }").is_empty());
        assert!(seen("#[cfg(test)]\nmod tests {\n    fn default_location() {}\n}\n").is_empty());
    }
}

mod fence_owner {
    use super::*;

    const OWNER: &str = "factory/text.rs";

    const MEASURES: &[&str] = &["repeat", "repeat_n", "split", "rsplit", "take_while"];

    fn is_mark(text: &str) -> bool {
        !text.is_empty() && (text.chars().all(|c| c == '`') || text.chars().all(|c| c == '~'))
    }

    fn marked_tokens(source: &str) -> Vec<String> {
        let mut code = String::with_capacity(source.len());
        let mut at = 0;
        for span in lex(source).into_iter().filter(|s| s.kind != Kind::Word) {
            code.push_str(&source[at..span.start]);
            let text = &source[span.start..span.end];
            let mark = match span.kind {
                Kind::Str => is_mark(string_content(text)),
                Kind::Char => is_mark(text.trim_start_matches('b').trim_matches('\'')),
                Kind::Comment | Kind::Word => false,
            };
            code.push_str(if mark { " __mark__ " } else { " " });
            at = span.end;
        }
        code.push_str(&source[at..]);
        tokens(&strip_test_items(&code))
    }

    fn builds_a_fence(source: &str) -> usize {
        let measured = marked_tokens(source)
            .split(|token| matches!(token.as_str(), ";" | "{" | "}"))
            .filter(|statement| {
                statement.iter().any(|token| token == "__mark__")
                    && statement.iter().any(|t| MEASURES.contains(&t.as_str()))
            })
            .count();
        let spelled = production_strings(source)
            .iter()
            .filter(|text| text.contains("~~~") || fixed_backtick_fence(text))
            .count();
        measured + spelled
    }

    fn fixed_backtick_fence(text: &str) -> bool {
        text.replace("{{", "")
            .replace("}}", "")
            .split("```")
            .skip(1)
            .step_by(2)
            .any(|inside| inside.contains('{'))
    }

    #[test]
    fn only_the_factory_text_builds_a_fence_or_a_code_span() {
        let found: BTreeSet<String> = counted_in_sources(builds_a_fence).into_keys().collect();
        assert_eq!(
            found,
            set(&[OWNER]),
            "fence text with unverified_block, data_block, code_block or code_span in {OWNER}, so nothing in it can close its fence"
        );
    }

    #[test]
    fn every_hand_built_fence_is_seen() {
        for source in [
            "fn f(text: &str) -> usize { text.split(|c| c != '~').map(str::len).max().unwrap_or(0) }",
            "fn f() { let fence = \"~\".repeat(SHORTEST_FENCE.max(longest_tilde_run(&text) + 1)); }",
            "fn f() { let ticks = \"`\".repeat(longest + 1); }",
            "fn f() { let ticks = \"```\".repeat(2); }",
            "fn f() { let fence: String = std::iter::repeat_n('~', 4).collect(); }",
            "fn f() { let run = line.chars().take_while(|c| *c == '`').count(); }",
            "fn f() { let run = line.bytes().take_while(|c| *c == b'~').count(); }",
            "fn f() { format!(\"~~~~ unverified\\n{text}\\n~~~~\") }",
            "fn f() { format!(\"```text\\n{text}\\n```\") }",
            "fn f() { format!(\"```\\n{}\\n```\", text) }",
        ] {
            assert!(builds_a_fence(source) > 0, "{source}");
        }
        for source in [
            "fn f() { format!(\"`{name}`\") }",
            "fn f(s: &str) -> bool { s.starts_with('~') }",
            "fn f() { format!(\"```json\\n{{}}\\n```\\n{LIMIT}\") }",
            "fn f() { data_block(\"data\", text) }",
            "// \"~\".repeat(4)\nfn f() {}",
            "#[cfg(test)]\nmod tests {\n    fn f() { \"~\".repeat(4); }\n}\n",
        ] {
            assert_eq!(builds_a_fence(source), 0, "{source}");
        }
    }
}

mod session_wrote_owner {
    use super::*;

    const OWNER: &str = "factory/receipt.rs";

    const CALLERS: &[(&str, &str)] = &[
        ("factory/runs/directing/drafter.rs", "the director session"),
        ("factory/runs/gating.rs", "the gate and review sessions"),
        (
            "factory/runs/release_managing.rs",
            "the Release Manager session",
        ),
        ("factory/runs/ruling.rs", "the arbiter session"),
    ];

    const RULE: &str = "read_only_session_wrote";
    const JOB_RULE: &str = "read_only_job_wrote";

    const HEAD_ALWAYS_READ: &[&str] = &["factory/runs/gating.rs"];

    const OTHER_STATUSES: &[(&str, &str)] = &[(
        "factory/ledger/steps.rs",
        "the words of a run's step, not a worktree's paths",
    )];

    const SEPARATE_CHECKS: &[(&str, usize, &str)] = &[(
        "api/council_review.rs",
        1,
        "the council compares each turn with its own snapshot, not with the start commit",
    )];

    fn leaves_paths_out(text: &str) -> bool {
        text.split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"'))
            .any(|word| word.starts_with(":!") || word.starts_with(":^"))
            || text
                .split(":(")
                .skip(1)
                .filter_map(|rest| rest.split_once(')'))
                .any(|(magic, _)| magic.split(',').any(|word| word == "exclude"))
    }

    fn judges_a_worktree_itself(source: &str) -> bool {
        let tokens = tokens(&strip_test_items(&code_only(source)));
        let at = |k: usize| tokens.get(k).map_or("", String::as_str);
        (0..tokens.len()).any(|k| {
            let listed = at(k) == "status"
                && at(k + 1) == "."
                && matches!(
                    at(k + 2),
                    "iter" | "into_iter" | "is_empty" | "len" | "first" | "contains"
                );
            let read = at(k) == "read" && at(k + 1) == ".";
            let set = at(k + 3) == "=" && at(k + 4) != "=";
            let paths = read && at(k + 2) == "status" && at(k + 3) != ")" && !set;
            let head = read
                && at(k + 2) == "head"
                && at(k + 3) == "."
                && matches!(at(k + 4), "eq_ignore_ascii_case" | "is_empty");
            listed || paths || head
        })
    }

    #[test]
    fn only_the_receipt_decides_whether_a_read_only_session_wrote() {
        let mut found = files_that_name(RULE);
        found.extend(files_that_name(JOB_RULE));
        let listed: BTreeSet<String> = CALLERS
            .iter()
            .map(|(path, _)| path.to_string())
            .chain([OWNER.to_owned()])
            .collect();
        assert_eq!(found, listed);
        let mut takes_no_head: BTreeSet<String> = set(HEAD_ALWAYS_READ);
        takes_no_head.insert(OWNER.to_owned());
        assert_eq!(
            files_that_name(RULE),
            takes_no_head,
            "a job whose read may have no head asks receipt::{JOB_RULE}"
        );
        let judges: BTreeSet<String> = production_paths()
            .iter()
            .filter(|path| *path != OWNER)
            .filter(|path| judges_a_worktree_itself(&source_of(path)))
            .cloned()
            .collect();
        let exempt: BTreeSet<String> = OTHER_STATUSES.iter().map(|(p, _)| p.to_string()).collect();
        assert_eq!(
            judges, exempt,
            "ask receipt::{RULE} whether a read-only session wrote"
        );
    }

    #[test]
    fn only_the_council_leaves_paths_out_of_its_own_git_status() {
        let listed: BTreeMap<String, usize> = SEPARATE_CHECKS
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            strings_per_file(leaves_paths_out),
            listed,
            "ask receipt::{RULE} whether a read-only session wrote, rather than leave .factory out of a git status by hand"
        );
    }

    #[test]
    fn each_way_to_leave_paths_out_is_seen() {
        for text in [
            ":(exclude).factory",
            ":(top,exclude).factory",
            ":!.factory",
            ":^.factory",
            "git status --porcelain -- . ':(exclude).factory'",
            "git status --porcelain -- . ':!.factory'",
        ] {
            assert!(leaves_paths_out(text), "{text}");
        }
        for text in [".factory", ":(top).factory", "exclude: (a)", "[^a-z:!]"] {
            assert!(!leaves_paths_out(text), "{text}");
        }
    }

    #[test]
    fn a_status_judged_by_hand_is_seen() {
        for source in [
            "fn f() { let s: Vec<StatusPath> = read\n.status\n.iter()\n.map(path).collect(); }",
            "fn f() { committed || !read.status.is_empty() }",
            "fn f() { for path in read.status.into_iter() {} }",
            "fn f() { for path in &read.status {} }",
            "fn f() { let paths = &read.status; }",
            "fn f() { !read.head.eq_ignore_ascii_case(&req.sha) }",
            "fn f() { let head = (!read.head.is_empty()).then_some(read.head.as_str()); }",
        ] {
            assert!(judges_a_worktree_itself(source), "{source}");
        }
        for source in [
            "fn f() { receipt::read_only_session_wrote(at, head, &read.status) }",
            "#[cfg(test)]\nmod tests {\n    fn f() { read.status.iter(); }\n}\n",
        ] {
            assert!(!judges_a_worktree_itself(source), "{source}");
        }
    }
}

mod hidden_answer_owner {
    use super::*;

    const OWNER: &str = "api/hidden.rs";

    const HIDES_ONE_TEXT: &[(&str, usize, &str)] = &[(
        "api/factory.rs",
        2,
        "View::hide, and View::ledger_hide, which hides what is stored and not an answer",
    )];

    const REFUSAL: &str = "hidden, is not shown";

    fn takes_a_hider(source: &str) -> bool {
        let tokens = tokens(&strip_test_items(&code_only(source)));
        tokens.iter().enumerate().any(|(k, token)| {
            let before = k.checked_sub(1).map_or("", |b| tokens[b].as_str());
            let path = k.checked_sub(2).map_or("", |b| tokens[b].as_str());
            let called = tokens.get(k + 1).is_some_and(|next| next == "(");
            match token.as_str() {
                "from_secrets" => true,
                "hider" => called && (before == "." || before == "::" && path != "hidden"),
                _ => false,
            }
        })
    }

    fn hides_one_text(source: &str) -> usize {
        let tokens = tokens(&strip_test_items(&code_only(source)));
        (0..tokens.len())
            .filter(|k| matches!(tokens[*k].as_str(), "hide_known" | "hiding"))
            .filter(|k| *k < 2 || tokens[k - 1] != "::" || tokens[k - 2] != "hidden")
            .count()
    }

    #[test]
    fn an_api_answer_is_hidden_or_refused_only_through_the_hidden_module() {
        let api: Vec<String> = production_paths()
            .iter()
            .filter(|path| path.starts_with("api/"))
            .cloned()
            .collect();
        assert!(api.len() > 1, "no api files were scanned");
        let one_text: BTreeMap<String, usize> = api
            .iter()
            .filter(|path| *path != OWNER)
            .map(|path| {
                let source = fs::read_to_string(src().join(path)).unwrap();
                (path.clone(), hides_one_text(&source))
            })
            .filter(|(_, n)| *n > 0)
            .collect();
        let listed: BTreeMap<String, usize> = HIDES_ONE_TEXT
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            one_text, listed,
            "secrets::hide_known and secrets::hiding answer their own words when the store cannot be read, so an answer is hidden through {OWNER}"
        );
        let found: BTreeSet<String> = api
            .into_iter()
            .filter(|path| takes_a_hider(&fs::read_to_string(src().join(path)).unwrap()))
            .collect();
        assert_eq!(
            found,
            set(&[OWNER]),
            "hide an answer with hidden::answer, hidden::shown or hidden::hide_known"
        );
        assert_eq!(
            files_with_string(REFUSAL),
            set(&[OWNER]),
            "refuse an answer whose secrets cannot be hidden with hidden::not_shown"
        );
    }

    #[test]
    fn each_way_to_a_hider_is_seen() {
        for source in [
            "fn f() { match Hider::from_secrets(&*secrets) { Ok(h) => h, Err(_) => return } }",
            "fn f() { secrets::Hider::from_secrets(secrets).map_err(|error| error) }",
            "fn f() { let hider = served\n.secrets\n.hider()\n.unwrap(); }",
            "fn f() { Secrets::hider(&*secrets); }",
        ] {
            assert!(takes_a_hider(source), "{source}");
        }
        for source in [
            "fn f() { let hider = hidden::hider(secrets)?; }",
            "fn hide_steps(steps: Vec<DirectorStep>, hider: &Hider) {}",
            "#[cfg(test)]\nmod tests {\n    fn f() { secrets.hider().unwrap(); }\n}\n",
        ] {
            assert!(!takes_a_hider(source), "{source}");
        }
        for source in [
            "fn f() { hide_strings(&mut v, &|t| secrets::hide_known(t, &*secrets)); }",
            "use crate::secrets::{Secrets, hide_known};",
            "fn f() { let hide = secrets::hiding(served.secrets.clone()); }",
            "use crate::secrets::{Secrets, hiding};",
        ] {
            assert_eq!(hides_one_text(source), 1, "{source}");
        }
        assert_eq!(
            hides_one_text("fn f() { hidden::hide_known(&mut value, &**secrets) }"),
            0
        );
    }
}

mod one_word_owner {
    use super::*;

    #[test]
    fn what_claude_code_takes_as_one_word_is_decided_once() {
        assert_eq!(
            strings_per_file(|text| text.contains("is one word that does not start with")),
            BTreeMap::from([("api/factory.rs".to_owned(), 1)]),
            "check an option's value with api::factory::one_word, and word its refusal with one_word_rule"
        );
        let defined: BTreeSet<String> = counted_in_sources(|source| {
            count(
                &code_tokens_if_holding(source, "one_word"),
                &["fn", "one_word"],
            )
        })
        .into_keys()
        .collect();
        assert_eq!(defined, set(&["api/factory.rs"]));
    }
}

mod shared_rules {
    use super::*;

    fn defined(code: &str, name: &str) -> usize {
        code_tokens_if_holding(code, name)
            .windows(2)
            .filter(|pair| matches!(pair[0].as_str(), "fn" | "const") && pair[1] == name)
            .count()
    }

    #[test]
    fn a_definition_counts_and_a_call_a_comment_or_a_test_does_not() {
        assert_eq!(
            defined("pub(crate) fn conflict(m: String) {}", "conflict"),
            1
        );
        assert_eq!(defined("const PLAIN: [&str; 1] = [\"a\"];", "PLAIN"), 1);
        assert_eq!(defined("fn conflict() {}\nfn conflict() {}", "conflict"), 2);
        assert_eq!(
            defined("fn f() { conflict(\"fn conflict\"); }", "conflict"),
            0
        );
        assert_eq!(defined("// fn conflict() {}\nfn g() {}", "conflict"), 0);
        assert_eq!(
            defined(
                "#[cfg(test)]\nmod tests {\n    fn conflict() {}\n}\n",
                "conflict"
            ),
            0
        );
    }

    #[test]
    fn only_git_auth_isolates_a_git_call_on_a_worktree_a_session_can_write() {
        for needle in ["GIT_OPTIONAL_LOCKS", "GIT_NO_LAZY_FETCH"] {
            assert_eq!(
                files_with_string(needle),
                set(&["git_auth.rs"]),
                "{needle}: start the call with git_auth::isolated"
            );
        }
        assert_eq!(
            files_that_name("env_clear"),
            set(&["git_auth.rs"]),
            "a call that drops the daemon's environment is git_auth::isolated"
        );
        for needle in ["ext-diff", "textconv"] {
            assert_eq!(
                files_with_string(needle),
                set(&["git_auth.rs"]),
                "{needle}: pass git_auth::PLAIN_DIFF, so a diff runs no command the repository's config names"
            );
        }
    }

    #[test]
    fn only_carry_answers_a_call_that_names_another_machine() {
        assert_eq!(
            files_that_name("MISDIRECTED_REQUEST"),
            set(&["api/carry.rs"]),
            "answer it with carry::misdirected"
        );
        assert_eq!(
            files_with_string("is not carried on"),
            set(&["api/carry.rs"]),
            "answer it with carry::misdirected"
        );
    }

    fn definers(name: &str) -> BTreeMap<String, usize> {
        counted_in_sources(|source| defined(source, name))
    }

    fn once_in(owner: &str) -> BTreeMap<String, usize> {
        BTreeMap::from([(owner.to_owned(), 1)])
    }

    #[test]
    fn the_api_builds_a_conflict_in_one_place() {
        let in_api = |name: &str| -> BTreeMap<String, usize> {
            definers(name)
                .into_iter()
                .filter(|(path, _)| path.starts_with("api/"))
                .collect()
        };
        assert_eq!(in_api("conflict"), once_in("api/actions.rs"));
        assert_eq!(in_api("unprocessable"), once_in("api/actions.rs"));
        let inline: BTreeSet<String> = production_paths()
            .iter()
            .filter(|path| {
                code_tokens_if_holding(&source_of(path), "CONFLICT")
                    .windows(5)
                    .any(|t| t.concat() == "Rejected(StatusCode::CONFLICT")
            })
            .cloned()
            .collect();
        assert_eq!(
            inline,
            set(&["api/actions.rs"]),
            "build a conflict with actions::conflict"
        );
    }

    #[test]
    fn a_rulings_words_and_a_run_names_numbers_are_read_in_one_place() {
        let found: BTreeSet<String> = counted_in_sources(|source| {
            count(
                &code_tokens_if_holding(source, "Verdict"),
                &["[", "Verdict", "::"],
            )
        })
        .into_keys()
        .collect();
        assert_eq!(
            found,
            set(&["factory/arbiter.rs"]),
            "read a ruling's word with arbiter::Verdict::from_word"
        );
        assert_eq!(definers("digits"), once_in("factory/text.rs"));
        for path in [
            "api/arbiter.rs",
            "api/director.rs",
            "factory/arbiter.rs",
            "factory/director.rs",
        ] {
            assert!(
                !names(path, "is_ascii_digit"),
                "{path}: read a whole number with factory::text::digits"
            );
        }
    }

    #[test]
    fn one_place_says_an_issue_is_postponed_and_who_sent_the_directors_answer() {
        assert_eq!(definers("postponed"), once_in("factory/pass.rs"));
        let compares: BTreeSet<String> = production_paths()
            .iter()
            .filter(|path| {
                code_tokens_if_holding(&source_of(path), "POSTPONED")
                    .windows(3)
                    .any(|t| t[0] == "eq_ignore_ascii_case" && t[2] == "POSTPONED")
            })
            .cloned()
            .collect();
        assert_eq!(
            compares,
            set(&["factory/pass.rs"]),
            "ask pass::postponed whether an issue is parked"
        );
        for (needle, owner, use_this) in [
            (
                "labelled postponed",
                "factory/pass.rs",
                "pass::POSTPONED_WAIT",
            ),
            (
                "No person sent this",
                "factory/director.rs",
                "director::Sent::line",
            ),
            (
                "ent by a person from",
                "factory/director.rs",
                "director::Sent::line",
            ),
        ] {
            assert_eq!(files_with_string(needle), set(&[owner]), "use {use_this}");
        }
    }
}

mod session_file_owners {
    use super::*;

    fn files_with(shape: &[&str]) -> BTreeMap<String, usize> {
        TOKENS_PER_FILE
            .iter()
            .map(|(path, tokens)| (path.clone(), count(tokens, shape)))
            .filter(|(_, n)| *n > 0)
            .collect()
    }

    fn is_head_line(text: &str) -> bool {
        text == "head " || text.starts_with("head {")
    }

    #[test]
    fn only_the_session_job_reads_and_writes_a_jobs_first_lines() {
        assert_eq!(
            strings_per_file(is_head_line)
                .into_keys()
                .collect::<BTreeSet<_>>(),
            set(&["api/session_job.rs"]),
            "write a job's result with session_job::first_lines or head_line, and read it with names_head or json_result"
        );
    }

    #[test]
    fn no_job_reads_its_run_line_or_puts_its_result_in_place_by_hand() {
        assert_eq!(
            strings_per_file(|text| text == "run ")
                .into_keys()
                .filter(|path| path.starts_with("api/"))
                .collect::<BTreeSet<_>>(),
            set(&["api/arbiter.rs", "api/session_job.rs"]),
            "read a result with session_job::json_result; the arbiter also takes a result with no run line"
        );
        let jobs: Vec<String> = files_that_name("RESULT_WRITING")
            .into_iter()
            .filter(|path| path != "api/session_job.rs")
            .collect();
        assert!(jobs.len() >= 3, "{jobs:?}");
        let readers = [
            "api/factory.rs",
            "api/factory/worker.rs",
            "api/review_round.rs",
            "api/session_job.rs",
            "workspaces/review.rs",
        ];
        for path in readers {
            for shape in [["fs", "::", "read"], ["fs", "::", "read_to_string"]] {
                assert!(
                    !files_with(&shape).contains_key(path),
                    "{path}: read a worktree's file with plain_file::read_plain or plain_file::plain_file"
                );
            }
        }
        for path in jobs {
            for name in ["read_to_string", "rename"] {
                assert!(
                    !names(&path, name),
                    "{path}: {name}: use session_job::holds_result or session_job::put_result"
                );
            }
            assert!(
                !files_with(&["fs", "::", "read"]).contains_key(&path),
                "{path}: fs::read: use session_job::holds_result"
            );
        }
    }

    #[test]
    fn only_the_session_job_says_how_a_look_at_a_session_ends() {
        let in_api = |shape: &[&str]| -> BTreeMap<String, usize> {
            files_with(shape)
                .into_iter()
                .filter(|(path, _)| path.starts_with("api/"))
                .collect()
        };
        let one_match_in_the_council = BTreeMap::from([
            ("api/council_review.rs".to_owned(), 1),
            ("api/session_job.rs".to_owned(), 1),
        ]);
        assert_eq!(
            in_api(&["Look", "::", "Gone"]),
            one_match_in_the_council,
            "look at a session with session_job::look_at"
        );
        assert_eq!(
            in_api(&["Look", "::", "Running"])
                .into_keys()
                .collect::<BTreeSet<_>>(),
            set(&["api/council_review.rs", "api/session_job.rs"]),
            "wait for a session with session_job::watch; the council waits for three seats at once"
        );
    }

    #[test]
    fn only_link_walk_follows_a_path_one_link_at_a_time() {
        assert_eq!(
            files_that_name("read_link"),
            set(&[
                "link_walk.rs",
                "sessions/claude.rs",
                "skills/hub.rs",
                "update.rs"
            ]),
            "follow it with link_walk::walk; the other files read one link that Foundry made"
        );
    }

    #[test]
    fn only_plain_file_opens_a_worktrees_file_without_following_a_link() {
        let namers = files_that_name("O_NOFOLLOW");
        assert_eq!(
            namers,
            set(&["plain_file.rs", "workspaces/writable.rs"]),
            "read it with plain_file::plain_file; writable.rs only opens folders it is about to delete"
        );
        assert!(
            !names("workspaces/writable.rs", "read_to_end"),
            "writable.rs reads no file"
        );
    }

    #[test]
    fn only_private_folder_makes_a_folder_closed_to_other_users() {
        for name in ["DirBuilder", "DirBuilderExt"] {
            let namers = files_that_name(name);
            assert_eq!(
                namers,
                set(&["private_folder.rs"]),
                "{name}: make the folder with private_folder"
            );
        }
        let closed = files_that_name("0o700");
        assert_eq!(
            closed,
            set(&["git_auth.rs", "private_folder.rs"]),
            "close a folder with private_folder; git_auth.rs makes the askpass script, a file"
        );
    }

    #[test]
    fn no_file_steps_to_a_character_boundary_by_hand() {
        let steps = files_that_name("is_char_boundary");
        assert_eq!(
            steps,
            BTreeSet::new(),
            "cut with str::floor_char_boundary or str::ceil_char_boundary, or keep a tail with tail::tail_bytes"
        );
    }

    #[test]
    fn each_shape_is_seen_in_code_and_not_in_strings_or_tests() {
        let gone = ["Look", "::", "Gone"];
        assert_eq!(
            count(&code_tokens("fn f() -> Look { Look::Gone }"), &gone),
            1
        );
        assert_eq!(
            count(&code_tokens("fn f() -> Look { Look\n    :: Gone }"), &gone),
            1
        );
        assert_eq!(count(&code_tokens("fn f() { \"Look::Gone\"; }"), &gone), 0);
        assert_eq!(
            count(
                &code_tokens("#[cfg(test)]\nmod tests {\n    fn f() { Look::Gone; }\n}\n"),
                &gone
            ),
            0
        );
        for text in ["head ", "head {head}\nrun {run}\n", "head {}\n{json}\n"] {
            assert!(is_head_line(text), "{text:?}");
        }
        for text in ["head", "headers {name}", "the head {head}"] {
            assert!(!is_head_line(text), "{text:?}");
        }
    }
}

mod rules_shared_by_modules {
    use super::*;

    fn held(tokens: &[String], shape: &[&str]) -> bool {
        tokens.windows(shape.len()).any(|found| found == shape)
    }

    fn strings_of_each_file() -> BTreeMap<String, Vec<String>> {
        production_paths()
            .iter()
            .map(|path| (path.clone(), production_strings(&source_of(path))))
            .collect()
    }

    const JOB_FAILURE: &str = "factory/job_failure.rs";

    const CODES_WITH_A_SECOND_MEANING: &[(&str, &str, &str)] = &[
        (
            "timed-out",
            "session_keys.rs",
            "the issuer's answer took too long, as a log line says it",
        ),
        (
            "comment-refused",
            "factory/ledger/steps.rs",
            "the ledger step for a comment GitHub refused",
        ),
    ];

    fn spells_a_job_failure(text: &str, code: &str) -> bool {
        text == code || text.contains(&format!("failed {code}"))
    }

    fn codes() -> Vec<String> {
        let owner = fs::read_to_string(src().join(JOB_FAILURE)).unwrap();
        let codes: Vec<String> = production_strings(&owner)
            .into_iter()
            .filter(|text| text.contains('-'))
            .collect();
        assert_eq!(codes.len(), 6, "{codes:?}");
        codes
    }

    #[test]
    fn only_job_failure_spells_the_code_a_job_failed_with() {
        let strings = strings_of_each_file();
        for code in codes() {
            let mut spellers = set(&[JOB_FAILURE]);
            spellers.extend(
                CODES_WITH_A_SECOND_MEANING
                    .iter()
                    .filter(|(text, ..)| *text == code)
                    .map(|(_, path, _)| (*path).to_owned()),
            );
            assert_eq!(
                strings
                    .iter()
                    .filter(|(_, texts)| texts.iter().any(|t| spells_a_job_failure(t, &code)))
                    .map(|(path, _)| path.clone())
                    .collect::<BTreeSet<_>>(),
                spellers,
                "{code}: write and read it with factory::job_failure::JobFailure"
            );
        }
    }

    #[test]
    fn a_code_alone_or_on_a_failed_line_is_a_spelling() {
        for text in ["timed-out", "failed timed-out\n", "{}failed timed-out\n"] {
            assert!(spells_a_job_failure(text, "timed-out"), "{text:?}");
        }
        for text in ["timed out", "checks-timed-out", "a timed-out call"] {
            assert!(!spells_a_job_failure(text, "timed-out"), "{text:?}");
        }
    }

    #[test]
    fn how_long_a_machine_is_away_before_it_is_given_up_on_is_judged_in_one_place_each() {
        for (limit, namers, call) in [
            (
                "MACHINE_GONE_AFTER",
                &["factory/gate.rs"][..],
                "gate::is_gone, and gate::GONE_MINUTES for the words",
            ),
            (
                "UNREACHABLE_FOR",
                &["factory/runs/progress.rs", "factory/runs/resume.rs"],
                "progress::is_lost; resume.rs gives a failing turn the same limit",
            ),
        ] {
            assert_eq!(files_that_name(limit), set(namers), "{limit}: ask {call}");
        }
        let resume = fs::read_to_string(src().join("factory/runs/resume.rs")).unwrap();
        assert_eq!(
            count(&code_tokens(&resume), &["UNREACHABLE_FOR"]),
            2,
            "resume.rs imports the limit and sets TURN_FAILING_FOR to it, and asks progress::is_lost for the rest"
        );
    }

    #[test]
    fn bytes_are_written_as_hex_and_read_back_only_by_the_wire_types() {
        let strings = strings_of_each_file();
        let spellers = |wanted: fn(&str) -> bool| -> BTreeMap<String, usize> {
            strings
                .iter()
                .map(|(path, texts)| (path.clone(), texts.iter().filter(|t| wanted(t)).count()))
                .filter(|(_, n)| *n > 0)
                .collect()
        };
        let tokens = &*TOKENS_PER_FILE;
        let files_with = |shape: &[&str]| -> BTreeSet<String> {
            tokens
                .iter()
                .filter(|(_, tokens)| held(tokens, shape))
                .map(|(path, _)| path.clone())
                .collect()
        };
        assert_eq!(
            spellers(|text| text.contains(":02x}")),
            BTreeMap::from([("redraw.rs".to_owned(), 2)]),
            "write bytes with foundry_proto::hex::encode; redraw.rs writes a terminal's colours"
        );
        assert_eq!(
            spellers(|text| text == "0123456789abcdef"),
            BTreeMap::new(),
            "write bytes with foundry_proto::hex::encode"
        );
        assert_eq!(
            files_with(&["from_str_radix"]),
            set(&["service.rs", "workspaces/writable.rs"]),
            "read bytes with foundry_proto::hex::decode; service.rs reads one escaped character and writable.rs a file mode"
        );
        assert_eq!(
            files_with(&["fn", "hex"]),
            set(&["join.rs"]),
            "use foundry_proto::hex; join.rs's hex is the text of a public key"
        );
        for name in ["unhex", "hex_nibble", "nibble"] {
            assert_eq!(
                files_with(&["fn", name]),
                BTreeSet::new(),
                "{name}: use foundry_proto::hex"
            );
        }
    }

    #[test]
    fn in_the_wire_types_only_hex_rs_writes_bytes_as_hex() {
        let root = src().join("../../foundry-proto/src");
        let mut files = Vec::new();
        collect_rust_files(&root, &mut files);
        let writers: BTreeSet<String> = files
            .iter()
            .map(|path| {
                (
                    path,
                    path.strip_prefix(&root).unwrap().display().to_string(),
                )
            })
            .filter(|(_, name)| !an_out_of_line_test(name))
            .filter(|(path, _)| {
                production_strings(&fs::read_to_string(path).unwrap())
                    .iter()
                    .any(|text| text.contains(":02x}") || text == "0123456789abcdef")
            })
            .map(|(_, name)| name)
            .collect();
        assert_eq!(
            writers,
            set(&["hex.rs"]),
            "write bytes with crate::hex::encode"
        );
    }

    const CUT_BEFORE: usize = 14;
    const CUT_AFTER: usize = 26;

    fn cuts_a_repos_owner(source: &str) -> usize {
        let tokens = code_tokens_if_holding(source, "split_once");
        tokens
            .iter()
            .enumerate()
            .filter(|(at, token)| {
                *token == "split_once"
                    && tokens[at.saturating_sub(CUT_BEFORE)..tokens.len().min(at + CUT_AFTER)]
                        .windows(5)
                        .any(|found| found == ["(", "owner", ",", "_", ")"])
            })
            .count()
    }

    #[test]
    fn a_repos_owner_is_cut_from_its_name_in_one_place() {
        let cutters = counted_in_sources(cuts_a_repos_owner);
        assert_eq!(
            cutters,
            BTreeMap::from([
                ("factory/github/app.rs".to_owned(), 1),
                ("factory/mod.rs".to_owned(), 1),
            ]),
            "ask factory::repo_owner, or RunId::parts for a run; app.rs reaches no repo with no slash"
        );
    }

    #[test]
    fn each_way_to_cut_a_repos_owner_is_seen() {
        for source in [
            "fn f() { repo.split_once('/').map_or(repo, |(owner, _)| owner) }",
            "fn f() { repo.split_once('/').map(|(owner, _)| owner) }",
            "fn f() { w.repo.split_once('/').map_or(w.repo.as_str(), |(owner, _)| owner) }",
            "fn f() { let Some((owner, _)) = w.repo.split_once('/') else { return }; }",
        ] {
            assert_eq!(cuts_a_repos_owner(source), 1, "{source}");
        }
        for source in [
            "fn f() { repo.split_once('/').map(|(owner, name)| owner) }",
            "fn f() { machines.get(id).map(|(owner, _)| owner) }",
        ] {
            assert_eq!(cuts_a_repos_owner(source), 0, "{source}");
        }
    }

    #[test]
    fn only_plain_file_says_a_read_met_nothing_or_a_link() {
        assert_eq!(
            &files_that_name("ELOOP") | &files_that_name("FilesystemLoop"),
            set(&["plain_file.rs"]),
            "ask plain_file::is_missing_or_a_link"
        );
    }
}

mod rules_still_copied_after_161 {
    use super::*;

    const LOCK: &str = "lock.rs";

    const OTHER_POISON: &[(&str, usize, &str)] = &[(
        "session_keys.rs",
        1,
        "a wait on a Condvar, which gives the guard back",
    )];

    const OTHER_INTO_INNER: &[(&str, usize, &str)] = &[
        ("join.rs", 1, "a try_lock, which may also find it held"),
        ("skills/deliver.rs", 2, "the bytes of a tar builder"),
    ];

    const TRIES: &[(&str, usize, &str)] = &[
        (
            "factory/vims/relay/terminal.rs",
            1,
            "a viewer's renewal, skipped when the lock is held or poisoned",
        ),
        (
            "join.rs",
            1,
            "a save, which may be held, and takes a poisoned lock",
        ),
    ];

    fn takes_a_result_by_hand(tokens: &[String]) -> usize {
        ["unwrap", "expect", "unwrap_or_else", "ok", "map_err"]
            .iter()
            .map(|taker| count(tokens, &[".", "lock", "(", ")", ".", taker]))
            .sum::<usize>()
            + count(tokens, &[".", "lock", "(", ")", "{"])
    }

    #[test]
    fn only_lock_rs_takes_a_lock_a_panic_poisoned() {
        assert_eq!(
            counted(takes_a_result_by_hand),
            pinned(&[(LOCK, 1)]),
            "take a mutex with crate::lock::lock"
        );
        let mut poison = pinned(&[(LOCK, 1)]);
        poison.extend(OTHER_POISON.iter().map(|(p, n, _)| (p.to_string(), *n)));
        assert_eq!(
            counted(|tokens| count(tokens, &["PoisonError", "::", "into_inner"])),
            poison,
            "take a mutex with crate::lock::lock"
        );
        let inner = OTHER_INTO_INNER
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            counted(|tokens| count(tokens, &[".", "into_inner", "("])),
            inner,
            "take a mutex with crate::lock::lock"
        );
    }

    #[test]
    fn only_the_listed_files_try_a_lock_that_may_be_held() {
        let listed = TRIES
            .iter()
            .map(|(path, n, _)| (path.to_string(), *n))
            .collect();
        assert_eq!(
            counted(|tokens| count(tokens, &["try_lock"])),
            listed,
            "say here and in decision 164 what a poisoned lock means to a new try_lock"
        );
    }

    #[test]
    fn each_way_to_take_a_lock_by_hand_is_seen() {
        for source in [
            "fn f() { self.store\n.lock()\n.unwrap_or_else(PoisonError::into_inner) }",
            "fn f() { state.lock().unwrap_or_else(|e| e.into_inner()) }",
            "fn f() { state.lock().unwrap() }",
            "fn f() { state.lock().expect(\"held\") }",
            "fn f() { match state.lock() { Ok(held) => held, Err(p) => p.into_inner() } }",
        ] {
            assert_eq!(takes_a_result_by_hand(&code_tokens(source)), 1, "{source}");
        }
        for source in [
            "fn f() { lock(&self.store).settings() }",
            "fn f() { self.lock().settings() }",
            "#[cfg(test)]\nmod tests {\n    fn f() { state.lock().unwrap(); }\n}\n",
        ] {
            assert_eq!(takes_a_result_by_hand(&code_tokens(source)), 0, "{source}");
        }
    }

    fn judges_the_placeholder(tokens: &[String]) -> usize {
        let is_path =
            |token: &str| token == "::" || token.starts_with(|c: char| c.is_alphanumeric());
        let compares =
            |pair: &[String]| matches!(pair, [a, b] if b == "=" && matches!(a.as_str(), "=" | "!"));
        tokens
            .iter()
            .enumerate()
            .filter(|(_, token)| *token == "HIDDEN_UNREADABLE")
            .filter(|(at, _)| {
                let path = tokens[..*at]
                    .iter()
                    .rev()
                    .take_while(|t| is_path(t))
                    .count();
                let from = *at - path;
                compares(&tokens[from.saturating_sub(2)..from])
                    || tokens.get(at + 1..at + 3).is_some_and(compares)
            })
            .count()
    }

    #[test]
    fn only_the_secret_store_says_whether_a_text_was_read_to_be_hidden() {
        assert_eq!(
            counted(judges_the_placeholder),
            pinned(&[("secrets.rs", 2)]),
            "ask secrets::if_read whether the store was read"
        );
        assert_eq!(
            counted(|tokens| count(tokens, &["HIDDEN_UNREADABLE"]))
                .into_keys()
                .collect::<BTreeSet<_>>(),
            set(&[
                "api/factory.rs",
                "api/hidden.rs",
                "secrets.rs",
                "sessions/turns.rs",
            ]),
            "ask secrets::if_read whether the store was read; the others only show the placeholder"
        );
    }

    #[test]
    fn each_way_to_judge_the_placeholder_is_seen() {
        for source in [
            "fn f() { if hidden == crate::secrets::HIDDEN_UNREADABLE && text != hidden {} }",
            "fn f() { hidden != HIDDEN_UNREADABLE }",
            "fn f() { HIDDEN_UNREADABLE == hidden }",
            "fn f() { secrets::HIDDEN_UNREADABLE != hidden }",
        ] {
            assert_eq!(judges_the_placeholder(&code_tokens(source)), 1, "{source}");
        }
        for source in [
            "fn f() { return crate::secrets::HIDDEN_UNREADABLE.to_owned(); }",
            "pub const HIDDEN_UNREADABLE: &str = \"x\";",
            "fn f() { *text = secrets::HIDDEN_UNREADABLE.to_owned(); }",
        ] {
            assert_eq!(judges_the_placeholder(&code_tokens(source)), 0, "{source}");
        }
    }

    fn reads_a_machine_id(tokens: &[String]) -> usize {
        count(
            tokens,
            &[".", "ok", "(", ")", ".", "map", "(", "MachineId", ")"],
        ) + count(tokens, &["MachineId", "(", "Uuid", "::", "parse_str"])
            + count(
                tokens,
                &["MachineId", "(", "uuid", "::", "Uuid", "::", "parse_str"],
            )
    }

    #[test]
    fn the_factory_reads_a_machine_id_from_its_ledger_in_one_place() {
        let readers: BTreeMap<String, usize> = counted(reads_a_machine_id)
            .into_iter()
            .filter(|(path, _)| path.starts_with("factory/"))
            .collect();
        assert_eq!(
            readers,
            pinned(&[
                ("factory/ledger/steps.rs", 1),
                ("factory/runs/progress.rs", 1)
            ]),
            "ask runs::progress::parse_machine; steps.rs takes only an id written as the ledger writes it"
        );
    }

    #[test]
    fn each_way_to_read_a_machine_id_is_seen() {
        for source in [
            "fn f() { uuid::Uuid::parse_str(text).ok().map(MachineId) }",
            "fn f() { uuid::Uuid::parse_str(&req.machine)\n.ok()\n.map(MachineId) }",
            "fn f() { MachineId(Uuid::parse_str(text).ok()?) }",
            "fn f() { MachineId(uuid::Uuid::parse_str(text).ok()?) }",
        ] {
            assert_eq!(reads_a_machine_id(&code_tokens(source)), 1, "{source}");
        }
        for source in [
            "fn f() { parse_machine(&req.machine) }",
            "fn f() { uuid::Uuid::parse_str(text).ok().map(SessionId) }",
        ] {
            assert_eq!(reads_a_machine_id(&code_tokens(source)), 0, "{source}");
        }
    }
}

mod rules_still_copied_after_164 {
    use super::*;

    fn followed_by(tokens: &[String], starts: &[&str], within: usize, wanted: &str) -> usize {
        tokens
            .iter()
            .enumerate()
            .filter(|(_, token)| starts.contains(&token.as_str()))
            .filter(|(at, _)| {
                tokens[at + 1..]
                    .iter()
                    .take(within)
                    .take_while(|token| *token != "fn")
                    .any(|token| token == wanted)
            })
            .count()
    }

    fn forgives_a_missing_target(tokens: &[String]) -> usize {
        followed_by(
            tokens,
            &["remove_file", "remove_dir_all", "remove_dir"],
            60,
            "NotFound",
        )
    }

    #[test]
    fn only_removal_says_that_what_was_not_there_is_gone() {
        assert_eq!(
            counted(forgives_a_missing_target),
            pinned(&[("session_keys.rs", 1)]),
            "ask removal::gone; session_keys.rs syncs the folder only when it removed a file"
        );
    }

    #[test]
    fn each_way_to_forgive_a_missing_target_is_seen() {
        for source in [
            "fn f() { match fs::remove_file(path) { Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()), other => other } }",
            "fn f() { if let Err(e) = tokio::fs::remove_dir_all(&dir).await && e.kind() != std::io::ErrorKind::NotFound { warn(e); } }",
            "fn f() { match fs::remove_dir(path) { Err(e) if e.kind() != NotFound => Err(e), _ => Ok(()) } }",
        ] {
            assert_eq!(
                forgives_a_missing_target(&code_tokens(source)),
                1,
                "{source}"
            );
        }
        for source in [
            "fn f() { gone(fs::remove_file(path)) }",
            "fn f() { let _ = fs::remove_file(path); }\nfn g() { e.kind() == NotFound }",
        ] {
            assert_eq!(
                forgives_a_missing_target(&code_tokens(source)),
                0,
                "{source}"
            );
        }
    }

    #[test]
    fn only_the_api_error_answers_a_settings_edit_that_was_not_made() {
        assert_eq!(
            counted(|tokens| count(tokens, &["edit_status", "("])),
            pinned(&[
                ("api/attention.rs", 1),
                ("api/error.rs", 2),
                ("api/factory.rs", 1),
            ]),
            "turn a CoordinatorError into an ApiError with `?` or into(); factory.rs adds the field and the runs, and attention.rs maps its own Refusal kinds to a status"
        );
    }

    pub(super) fn finds_by_id(tokens: &[String], list: &str) -> usize {
        let tokens: Vec<String> = tokens
            .iter()
            .filter(|token| *token != "{")
            .cloned()
            .collect();
        tokens
            .windows(14)
            .filter(|found| {
                let [
                    named,
                    dot,
                    iter,
                    open,
                    close,
                    dot2,
                    find,
                    open2,
                    bar,
                    x,
                    bar2,
                    y,
                    dot3,
                    id,
                ] = found
                else {
                    return false;
                };
                named == list
                    && [dot, open, close, dot2, open2, bar, bar2, dot3]
                        .iter()
                        .zip([".", "(", ")", ".", "(", "|", "|", "."])
                        .all(|(token, want)| *token == want)
                    && matches!(iter.as_str(), "iter" | "into_iter")
                    && matches!(find.as_str(), "find" | "any" | "position")
                    && x == y
                    && id == "id"
            })
            .count()
    }

    #[test]
    fn a_project_is_found_by_its_id_only_by_the_shared_settings() {
        assert_eq!(
            counted(|tokens| finds_by_id(tokens, "projects")),
            BTreeMap::new(),
            "ask SharedSettings::project"
        );
    }

    #[test]
    fn each_way_to_find_a_project_by_id_is_seen() {
        for source in [
            "fn f() { settings.projects.iter().find(|p| p.id == id) }",
            "fn f() { held\n.projects\n.iter()\n.any(|project| project.id == *id) }",
            "fn f() { settings.projects.into_iter().find(|p| p.id == id) }",
            "fn f() { held.projects.iter().any(|p| {\n p.id == project.id && p.name != project.name\n}) }",
        ] {
            assert_eq!(finds_by_id(&code_tokens(source), "projects"), 1, "{source}");
        }
        for source in [
            "fn f() { settings.project(id) }",
            "fn f() { settings.projects.iter().find(|p| p.name == name) }",
            "fn f() { settings.machines.iter().find(|m| m.id == id) }",
        ] {
            assert_eq!(finds_by_id(&code_tokens(source), "projects"), 0, "{source}");
        }
    }

    const OTHER_LISTS: &[(&str, usize, &str)] = &[
        ("factory/github/fake.rs", 3, "a fake issue's labels"),
        ("factory/pass.rs", 2, "an issue's labels"),
        ("factory/vims/answer.rs", 1, "the repos of a sign-in"),
        ("sessions/hooks.rs", 1, "folder names macOS keeps"),
    ];

    fn searches_a_list_in_any_case(tokens: &[String]) -> usize {
        searches_inline(tokens) + passes_a_named_search(tokens)
    }

    fn passes_a_named_search(tokens: &[String]) -> usize {
        let kept: Vec<&str> = tokens
            .iter()
            .map(String::as_str)
            .filter(|token| !matches!(*token, "{" | "&" | "&&" | "*"))
            .collect();
        (0..kept.len())
            .filter(|at| kept[*at] == "let")
            .filter_map(|at| match kept[at + 1..] {
                [name, "=", "|", x, "|", y, ".", "eq_ignore_ascii_case", ..] if x == y => {
                    Some(name)
                }
                [
                    name,
                    "=",
                    "|",
                    x,
                    ":",
                    _,
                    "|",
                    y,
                    ".",
                    "eq_ignore_ascii_case",
                    ..,
                ] if x == y => Some(name),
                _ => None,
            })
            .filter(|name| kept.windows(4).any(|w| w == ["any", "(", *name, ")"]))
            .count()
    }

    fn searches_inline(tokens: &[String]) -> usize {
        (0..tokens.len())
            .filter(|at| tokens[*at] == "any")
            .filter(|at| {
                let rest: Vec<&str> = tokens[at + 1..]
                    .iter()
                    .map(String::as_str)
                    .filter(|token| !matches!(*token, "{" | "&" | "*"))
                    .take(7)
                    .collect();
                matches!(rest[..], ["(", "|", _, "|", _, ".", "eq_ignore_ascii_case"])
            })
            .count()
    }

    #[test]
    fn a_list_of_logins_is_searched_in_one_place() {
        let mut searchers = pinned(&[("secrets.rs", 1)]);
        searchers.extend(OTHER_LISTS.iter().map(|(p, n, _)| (p.to_string(), *n)));
        assert_eq!(
            counted(searches_a_list_in_any_case),
            searchers,
            "ask secrets::lists_login whether a list holds a GitHub login"
        );
    }

    #[test]
    fn each_way_to_search_a_list_of_logins_is_seen() {
        for source in [
            "fn f() { logins.iter().any(|l| l.eq_ignore_ascii_case(&login)) }",
            "fn f() { logins\n.iter()\n.any(|login| author.eq_ignore_ascii_case(login)) }",
            "fn f() { logins.iter().any(|l| { l.eq_ignore_ascii_case(login) }) }",
            "fn f() { let instructs = |name: &String| name.eq_ignore_ascii_case(login);\n if !instructors.iter().any(instructs) { refuse() } }",
        ] {
            assert_eq!(
                searches_a_list_in_any_case(&code_tokens(source)),
                1,
                "{source}"
            );
        }
        for source in [
            "fn f() { lists_login(&logins, login) }",
            "fn f() { login.eq_ignore_ascii_case(other) }",
            "fn f() { let same = |name: &String| name.eq_ignore_ascii_case(login); names.iter().find(same) }",
        ] {
            assert_eq!(
                searches_a_list_in_any_case(&code_tokens(source)),
                0,
                "{source}"
            );
        }
    }

    fn drops_an_empty_session_text(tokens: &[String]) -> usize {
        followed_by(tokens, &["prepare_session_text"], 16, "is_empty")
    }

    fn cuts_a_reason(tokens: &[String]) -> usize {
        followed_by(tokens, &["sanitize"], 16, "take") + cuts_through_a_helper(tokens)
    }

    fn cuts_through_a_helper(tokens: &[String]) -> usize {
        let helpers = sanitizing_helpers(tokens);
        tokens
            .iter()
            .enumerate()
            .filter(|(_, token)| helpers.contains(&token.as_str()))
            .filter(|(at, _)| {
                let next: Vec<&String> = tokens[at + 1..]
                    .iter()
                    .take(16)
                    .take_while(|token| *token != "fn")
                    .collect();
                next.windows(5)
                    .any(|cut| cut == ["chars", "(", ")", ".", "take"])
            })
            .count()
    }

    fn sanitizing_helpers(tokens: &[String]) -> Vec<&str> {
        tokens
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| pair[0] == "fn")
            .filter(|(at, _)| {
                tokens[at + 2..]
                    .iter()
                    .take_while(|token| *token != "fn")
                    .any(|token| token == "sanitize")
            })
            .map(|(_, pair)| pair[1].as_str())
            .collect()
    }

    #[test]
    fn a_text_is_made_ready_to_store_or_show_in_one_place_each() {
        assert_eq!(
            counted(drops_an_empty_session_text),
            pinned(&[("factory/messages.rs", 1)]),
            "ask messages::prepared"
        );
        assert_eq!(
            counted(cuts_a_reason),
            pinned(&[("factory/text.rs", 1)]),
            "ask text::reason_line"
        );
        assert_eq!(
            files_with_string("\\\\r"),
            set(&["factory/text.rs", "service.rs"]),
            "ask text::escape_line_ends; service.rs escapes a systemd word"
        );
    }

    #[test]
    fn each_way_to_make_a_text_ready_is_seen() {
        let prepared = "fn f(text: &str) -> Option<String> { let text = prepare_session_text(text); (!text.is_empty()).then_some(text) }";
        assert_eq!(drops_an_empty_session_text(&code_tokens(prepared)), 1);
        let cut = "fn f() { sanitize(text, false).trim().chars().take(LIMIT).collect::<String>() }";
        assert_eq!(cuts_a_reason(&code_tokens(cut)), 1);
        for helped in [
            "fn clean(text: &str) -> String { sanitize(text, false).trim().to_string() }\nfn cut(text: &str, most: usize) -> String { let kept: String = clean(text).chars().take(most).collect(); kept.trim_end().to_string() }",
            "fn line(text: &str) -> String { sanitize(text, false).trim().to_string() }\nfn one_line(text: &str) -> String { let cut: String = line(text).chars().take(REASON_LIMIT).collect(); cut.trim_end().to_string() }",
        ] {
            assert_eq!(cuts_a_reason(&code_tokens(helped)), 1, "{helped}");
        }
        let plain = "fn f() { prepared(text); prepare_session_text(base); sanitize(text, false) }";
        assert_eq!(drops_an_empty_session_text(&code_tokens(plain)), 0);
        assert_eq!(cuts_a_reason(&code_tokens(plain)), 0);
    }
}

mod rules_still_copied_after_167 {
    use super::rules_still_copied_after_164::finds_by_id;
    use super::*;

    #[test]
    fn a_machine_is_found_by_its_id_only_by_the_shared_settings() {
        assert_eq!(
            counted(|tokens| finds_by_id(tokens, "machines")),
            pinned(&[("api/machine_names.rs", 1)]),
            "ask SharedSettings::machine; machine_names.rs looks for another machine with the same name"
        );
    }

    #[test]
    fn a_machine_that_is_not_listed_is_answered_in_one_place() {
        assert_eq!(
            files_with_string("no machine {id} in the machine list"),
            set(&["api/mod.rs"]),
            "ask api::listed_machine"
        );
    }

    #[test]
    fn each_way_to_find_a_machine_by_id_is_seen() {
        for source in [
            "fn f() { settings.machines.iter().find(|m| m.id == id) }",
            "fn f() { settings\n.machines\n.into_iter()\n.find(|m| m.id == owner) }",
            "fn f() { self.shared.machines.iter().any(|known| known.id == machine) }",
        ] {
            assert_eq!(finds_by_id(&code_tokens(source), "machines"), 1, "{source}");
        }
        for source in [
            "fn f() { settings.machine(id) }",
            "fn f() { settings.machines.iter().find(|m| m.name == name) }",
        ] {
            assert_eq!(finds_by_id(&code_tokens(source), "machines"), 0, "{source}");
        }
    }
    #[test]
    fn whether_a_route_is_served_here_or_by_the_acting_coordinator_is_asked_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["acting_for", "("])),
            pinned(&[("api/carry.rs", 1), ("attention.rs", 3)]),
            "ask api::acting_elsewhere; attention.rs holds the rule and answers its own Refusal"
        );
        assert_eq!(
            files_that_name("NoLonger"),
            set(&["api/carry.rs", "attention.rs"]),
            "ask api::acting_elsewhere"
        );
        let read_by_a_route: BTreeMap<String, usize> = counted(reads_who_acts)
            .into_iter()
            .filter(|(path, _)| path.starts_with("api/"))
            .collect();
        assert_eq!(
            read_by_a_route,
            pinned(&[
                ("api/carry.rs", 1),
                ("api/factory.rs", 2),
                ("api/factory/settings.rs", 1)
            ]),
            "ask api::acting_elsewhere; api/factory.rs asks for room on Vims and grants it, and \
             api/factory/settings.rs words a merge queue's gate"
        );
    }

    fn reads_who_acts(tokens: &[String]) -> usize {
        count(tokens, &[".", "acting", "("])
    }

    #[test]
    fn a_route_that_compares_who_acts_by_hand_is_seen() {
        for source in [
            "fn f() { let acting = self.coordinator.acting().await?; if acting == me { } }",
            "fn f() { if view.coordinator\n.acting()\n.await? != view.peers.me() { } }",
        ] {
            assert_eq!(reads_who_acts(&code_tokens(source)), 1, "{source}");
        }
        assert_eq!(
            reads_who_acts(&code_tokens(
                "fn f() { carry::acting_elsewhere(&c, &p, headers, not_done).await?; }"
            )),
            0
        );
    }

    #[test]
    fn an_answer_two_routes_give_is_worded_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &[".", "is_data", "("])),
            pinned(&[("api/error.rs", 1)]),
            "ask api::unread_body"
        );
        let answered: BTreeMap<String, usize> = counted(|tokens| {
            count(tokens, &["SetupNotStarted"]) + count(tokens, &["SetupNotRecorded"])
        })
        .into_iter()
        .filter(|(path, _)| path.starts_with("api/"))
        .collect();
        assert_eq!(
            answered,
            pinned(&[("api/error.rs", 2)]),
            "ask api::made_without_setup"
        );
        let outside: BTreeMap<String, usize> =
            counted(|tokens| count(tokens, &["Restored", "::", "Refused"]))
                .into_iter()
                .filter(|(path, _)| !path.starts_with("workspaces/"))
                .collect();
        assert_eq!(outside, BTreeMap::new(), "ask Restored::ready");
    }
    fn reads_a_version_by_hand(tokens: &[String]) -> usize {
        count(tokens, &["[", "u32", ";", "3", "]"])
    }

    #[test]
    fn a_provider_clis_version_is_read_and_compared_in_one_place() {
        assert_eq!(
            counted(reads_a_version_by_hand),
            pinned(&[("cli_version.rs", 1)]),
            "ask cli_version::is_version and cli_version::at_least"
        );
    }

    const OTHER_KILLS: &[(&str, usize, &str)] = &[(
        "workspaces/review.rs",
        1,
        "the review round's program, in a signal handler",
    )];

    #[test]
    fn a_child_process_and_its_group_are_ended_in_one_place() {
        let mut killers = pinned(&[("process.rs", 2)]);
        killers.extend(OTHER_KILLS.iter().map(|(p, n, _)| (p.to_string(), *n)));
        assert_eq!(
            counted(|tokens| count(tokens, &["killpg", "("])),
            killers,
            "run a child with process::run_bounded, output_within, stdout_within or exit_code_within"
        );
    }

    #[test]
    fn why_a_probe_of_a_program_failed_is_worded_in_one_place() {
        for (words, others) in [
            (
                "exited with code {code}",
                &["factory/vims/worker/turns.rs"][..],
            ),
            ("by a signal", &[]),
        ] {
            let mut files = set(&["process.rs"]);
            files.extend(set(others));
            assert_eq!(
                strings_per_file(|text| text.contains(words))
                    .into_keys()
                    .collect::<BTreeSet<_>>(),
                files,
                "{words}: ask process::probed, stdout_within or exit_code_within; turns.rs speaks of a turn's script"
            );
        }
    }
}

mod rules_still_copied_after_171 {
    use super::*;

    #[test]
    fn a_pull_request_is_put_back_to_draft_and_judged_in_one_place() {
        let runs: BTreeMap<String, usize> =
            counted(|tokens| count(tokens, &["mark_pr_draft", "("]))
                .into_iter()
                .filter(|(path, _)| !path.starts_with("factory/github/"))
                .collect();
        assert_eq!(
            runs,
            pinned(&[("factory/runs/mod.rs", 4), ("factory/runs/redraft.rs", 1)]),
            "ask redraft::redraft; runs/mod.rs makes the call, and applies an action that needs no answer"
        );
        assert_eq!(
            counted(|tokens| count(tokens, &["Event", "::", "PrSetDraft"]))
                .get("factory/runs/redraft.rs"),
            Some(&1)
        );
        for path in ["factory/runs/building.rs", "factory/runs/gating.rs"] {
            assert_eq!(
                counted(|tokens| count(tokens, &["PrSetDraft"])).get(path),
                None,
                "{path}: ask redraft::redraft"
            );
        }
    }

    fn reads_a_gates_machine(tokens: &[String]) -> usize {
        count(tokens, &["req", ".", "machine", ".", "parse"])
            + count(tokens, &["parse_machine", "(", "&", "req", ".", "machine"])
    }

    #[test]
    fn a_gates_machine_is_read_in_one_place() {
        assert_eq!(
            counted(reads_a_gates_machine),
            BTreeMap::new(),
            "ask Req::target, or Req::machine_id for a machine of the fleet"
        );
        let as_an_id: BTreeMap<String, usize> =
            counted(|tokens| count(tokens, &["parse_machine", "("]))
                .into_iter()
                .filter(|(path, _)| path.starts_with("factory/runs/gating"))
                .collect();
        assert_eq!(
            as_an_id,
            pinned(&[("factory/runs/gating.rs", 1)]),
            "ask Req::machine_id"
        );
        assert_eq!(
            files_with_string("the gate's machine {:?}"),
            set(&["factory/runs/gating.rs"]),
            "ask Req::target"
        );
    }

    #[test]
    fn each_way_to_read_a_gates_machine_is_seen() {
        for source in [
            "fn f() { let target: Target = req.machine.parse()?; }",
            "fn f() { req\n.machine\n.parse::<Target>().is_ok() }",
            "fn f() { parse_machine(&req.machine)?; }",
        ] {
            assert_eq!(reads_a_gates_machine(&code_tokens(source)), 1, "{source}");
        }
        assert_eq!(
            reads_a_gates_machine(&code_tokens(
                "fn f() { req.target()?; req.machine_id()?; seen.machine.parse(); parse_machine(machine); }"
            )),
            0
        );
    }

    #[test]
    fn a_state_another_step_owns_and_vimss_refusal_are_each_worded_in_one_place() {
        assert_eq!(
            files_with_string("which another step owns"),
            set(&["factory/runs/mod.rs"]),
            "ask runs::not_this_steps_state"
        );
        assert_eq!(
            files_with_string("Vims refused it: "),
            set(&["factory/vims/mod.rs"]),
            "ask Refusal::said"
        );
    }

    #[test]
    fn git_lists_a_clones_worktrees_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["worktrees_in", "("])),
            pinned(&[("workspaces/git.rs", 1), ("workspaces/mod.rs", 1)]),
            "ask Inner::worktrees; mod.rs defines the reader"
        );
        assert_eq!(
            strings_per_file(|text| text == "--porcelain")
                .into_keys()
                .collect::<BTreeSet<_>>(),
            set(&["factory/lease/repo.rs", "workspaces/git.rs"]),
            "ask Inner::worktrees; lease/repo.rs reads the answer of a push"
        );
    }
}

mod rules_still_copied_after_174 {
    use super::*;

    #[test]
    fn a_text_that_must_ping_no_one_and_forge_no_marker_is_broken_in_one_place() {
        assert_eq!(
            files_with_string(r"\u{200b}!--"),
            set(&["factory/text.rs"]),
            "ask text::defused"
        );
        assert_eq!(
            strings_per_file(|text| text == r"@\u{200b}"),
            pinned(&[("factory/messages.rs", 1), ("factory/text.rs", 1)]),
            "ask text::defused; needs_person_field breaks links and references too"
        );
    }

    fn builds_a_hiding_closure(tokens: &[String]) -> usize {
        (0..tokens.len())
            .filter(|at| tokens[*at] == "hide_known")
            .filter(|at| {
                let before: Vec<&str> = tokens[..*at]
                    .iter()
                    .rev()
                    .map(String::as_str)
                    .skip_while(|token| matches!(*token, "::" | "crate" | "secrets" | "super"))
                    .skip_while(|token| *token == "{")
                    .take(2)
                    .collect();
                matches!(before[..], ["|", params_end] if params_end != "|")
            })
            .count()
    }

    #[test]
    fn a_closure_that_hides_the_known_secrets_is_built_in_one_place() {
        assert_eq!(
            counted(builds_a_hiding_closure),
            pinned(&[("secrets.rs", 1)]),
            "ask secrets::hiding"
        );
    }

    #[test]
    fn each_way_to_build_a_hiding_closure_is_seen() {
        for source in [
            "fn f() { Arc::new(move |text: &str| crate::secrets::hide_known(text, &*secrets)) }",
            "fn f() { Arc::new(move |text| secrets::hide_known(text, &*secrets)) }",
            "fn f() { let hide = |text: &str| { hide_known(text, &*secrets) }; }",
        ] {
            assert_eq!(builds_a_hiding_closure(&code_tokens(source)), 1, "{source}");
        }
        for source in [
            "fn f() { secrets::hide_known(text, &*self.secrets) }",
            "fn f() { blocking(move || secrets::hide_known(&text, &*secrets)) }",
            "fn f() { secrets::hiding(self.secrets.clone()) }",
        ] {
            assert_eq!(builds_a_hiding_closure(&code_tokens(source)), 0, "{source}");
        }
    }

    #[test]
    fn a_machine_with_no_data_directory_is_told_so_in_one_place() {
        assert_eq!(
            files_with_string("set FOUNDRY_HOME or HOME"),
            set(&["home.rs"]),
            "ask home::for_command, or home::NO_HOME in an error"
        );
    }

    #[test]
    fn whether_a_session_job_is_at_work_is_decided_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["jobs", ".", "with", "("])),
            pinned(&[("api/review_round.rs", 2), ("api/session_job.rs", 1)]),
            "ask session_job::at_work; a review round keeps its progress beside its key"
        );
    }

    #[test]
    fn the_newest_generation_of_each_run_is_picked_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["map_or", "(", "(", "id", ",", "u64", "::", "MAX"])),
            pinned(&[("store/factory.rs", 1)]),
            "ask newest_per_run"
        );
        assert_eq!(
            counted(|tokens| count(tokens, &["highest_generations", "("])),
            pinned(&[("store/factory.rs", 5)]),
            "ask newest_per_run; a queue's records are keyed by project, and three reads of host sessions by session"
        );
    }

    #[test]
    fn a_host_records_vims_run_is_opened_only_by_the_record_itself() {
        assert_eq!(
            counted(|tokens| count(tokens, &["HostRunBody", "::", "Vims"])),
            pinned(&[("factory/vims/worker.rs", 1)]),
            "ask HostRun::vims; the Vims worker builds the record"
        );
    }
}

mod rules_still_copied_after_185 {
    use super::*;

    #[test]
    fn whether_a_sign_in_can_still_be_cancelled_is_decided_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["entry", ".", "cancelled"])),
            pinned(&[("sign_in_terminal.rs", 3)]),
            "ask SignInsHeld: a cancel and the keeping of a login are decided under one lock"
        );
    }

    #[test]
    fn a_session_job_starts_and_ends_its_session_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["sessions", ".", "end_factory", "("])),
            pinned(&[("api/factory/worker.rs", 5), ("api/session_job.rs", 1)]),
            "ask session_job::start_unless_stopped or end_or_warn; worker.rs answers a route that ends one"
        );
        assert_eq!(
            counted(|tokens| count(tokens, &["enum", "Failed"])),
            pinned(&[("api/session_job.rs", 1)]),
            "use session_job::Failed, which says why a job's files or session failed"
        );
    }

    #[test]
    fn a_pass_says_a_fault_once_until_it_changes_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["faults", ":", "BTreeMap"])),
            pinned(&[]),
            "keep them in runs::faults::Faults"
        );
        assert_eq!(
            counted(
                |tokens| count(tokens, &["reads", ".", "queue", ".", "faults", "."])
                    + count(tokens, &["reads", ".", "shadows", ".", "faults", "."])
            ),
            pinned(&[]),
            "ask Faults::settle"
        );
    }

    #[test]
    fn what_vims_printed_is_cut_and_hidden_in_one_place() {
        assert_eq!(
            files_that_name("FAILURE_CHARS"),
            set(&["factory/vims/relay/mod.rs"]),
            "ask relay::failure_text"
        );
    }

    #[test]
    fn the_attempt_a_vims_step_is_at_is_read_in_one_place() {
        let shape = [
            "to_string",
            "(",
            ")",
            ")",
            ".",
            "copied",
            "(",
            ")",
            ".",
            "unwrap_or",
            "(",
            "1",
            ")",
        ];
        assert_eq!(
            counted(|tokens| count(tokens, &shape)),
            pinned(&[("factory/vims/keys.rs", 1)]),
            "ask keys::attempt_held"
        );
    }

    #[test]
    fn a_projects_repo_and_the_logins_its_fetch_carries_are_read_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["carried_logins", "("])),
            pinned(&[("workspaces/mod.rs", 2)]),
            "ask Inner::source_of"
        );
    }
}

mod cause_words {
    use super::*;

    #[test]
    fn a_word_read_back_from_a_cause_is_spelled_only_where_the_events_are() {
        for word in [
            "gate-waits-to-hear",
            "gate-hears-again",
            "session-at-work",
            "gate-queue-left",
            "session-cut-off",
            "no-acceptance-criteria",
            "issue-closed",
            "out of view",
        ] {
            assert_eq!(
                files_with_string(word),
                set(&["factory/ledger/events.rs"]),
                "{word}: name it through ledger::events::causes"
            );
        }
    }
}

mod read_only_workspace_owner {
    use super::*;

    #[test]
    fn the_login_a_create_may_carry_is_decided_where_it_is_placed_and_where_it_is_built() {
        assert_eq!(
            files_that_name("CREATE_LOGIN_SINCE"),
            set(&["factory/placing.rs", "factory/runs/mod.rs"]),
            "build a read-only session's workspace with RunProject::read_only_workspace"
        );
    }
}

mod rules_still_copied_after_201 {
    use super::*;

    #[test]
    fn the_lease_this_machine_holds_of_a_repo_is_asked_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &[".", "of_repo", "("])),
            pinned(&[("factory/mod.rs", 2)]),
            "ask Leases::held_on"
        );
        assert_eq!(
            counted(|tokens| count(tokens, &["leased", ".", "holding", "("])),
            pinned(&[("factory/mod.rs", 1)]),
            "ask Leases::held_on"
        );
    }

    const WITHIN: usize = 24;

    fn finds_a_watched_repo(tokens: &[String]) -> usize {
        (0..tokens.len())
            .filter(|at| tokens[*at] == "watched" && tokens.get(at + 1).is_some_and(|t| t == "("))
            .filter(|at| {
                tokens[*at..]
                    .iter()
                    .take(WITHIN)
                    .take_while(|token| *token != ";")
                    .any(|token| token == "eq_ignore_ascii_case")
            })
            .count()
    }

    #[test]
    fn the_watched_project_of_a_repo_is_found_in_one_place() {
        assert_eq!(
            counted(finds_a_watched_repo),
            pinned(&[("factory/mod.rs", 1)]),
            "ask factory::watched_on"
        );
    }

    #[test]
    fn each_way_to_find_a_watched_repo_is_seen() {
        for source in [
            "fn f() { let Some(watched) = watched(&settings).into_iter().find(|watched| watched.repo.eq_ignore_ascii_case(repo)) else { return; }; }",
            "fn f() { match crate::factory::watched(settings).into_iter().find(|w| w.repo.eq_ignore_ascii_case(repo)) { _ => {} } }",
            "fn f() { watched(settings).iter().any(|held| repo.eq_ignore_ascii_case(&held.repo)) }",
        ] {
            assert_eq!(finds_a_watched_repo(&code_tokens(source)), 1, "{source}");
        }
        for source in [
            "fn f() { watched_on(&settings, repo) }",
            "fn f() { for one in watched(&settings) { look(one); } a.eq_ignore_ascii_case(b); }",
        ] {
            assert_eq!(finds_a_watched_repo(&code_tokens(source)), 0, "{source}");
        }
    }

    #[test]
    fn why_a_persons_act_on_a_run_was_not_made_is_worded_in_one_place() {
        for words in [
            "no project whose factory is on works",
            "does not hold the lease of {repo}, so nothing",
            "this machine holds no GitHub login of",
        ] {
            assert_eq!(
                files_with_string(words),
                set(&["factory/acting.rs"]),
                "{words}: ask acting::acting_on, acting::no_project, acting::not_worked or acting::no_login"
            );
        }
    }

    #[test]
    fn a_session_jobs_old_result_is_cleared_in_one_place() {
        assert_eq!(
            counted(|tokens| count(tokens, &["plain_factory", "("])),
            pinned(&[("api/council_review.rs", 1), ("api/session_job.rs", 3)]),
            "ask session_job::cleared_unless_held; the council looks for links before it clears"
        );
        assert_eq!(
            files_that_name("remove_stale"),
            set(&["api/session_job.rs", "factory/lease/repo.rs"]),
            "ask session_job::cleared_unless_held or clear_result; lease/repo.rs removes git's locks"
        );
    }
}
