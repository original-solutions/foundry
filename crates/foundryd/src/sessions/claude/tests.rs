use std::os::unix::fs::symlink;

use serde_json::{Value, json};

use super::*;

const URL: &str = "http://127.0.0.1:4100/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8";
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn command(settings: &Value, event: &str) -> String {
    settings["hooks"][event][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn bracketed_paste_turned_on_is_found_when_it_is_cut_between_reads() {
    let mut tail = Vec::new();
    assert!(!turns_paste_on(&mut tail, b"drawing \x1b[?20"));
    assert!(turns_paste_on(&mut tail, b"04h box"));

    let mut tail = Vec::new();
    assert!(turns_paste_on(&mut tail, b"\x1b[?2004h"));

    let mut tail = Vec::new();
    assert!(!turns_paste_on(&mut tail, &[b'x'; 10_000]));
    assert!(tail.len() < TAKES_INPUT.len());
    assert!(!turns_paste_on(&mut tail, b"\x1b[?2004l"));
}

#[test]
fn a_prompt_is_typed_as_one_bracketed_paste_then_enter_with_no_escape_in_it() {
    assert_eq!(
        typed_prompt("fix it\nthen \u{1b}[201~\rstop é"),
        "\u{1b}[200~fix it\nthen [201~\rstop é\u{1b}[201~\r".as_bytes()
    );
}

#[test]
fn settings_register_the_nine_events_each_with_one_command() {
    let settings = settings_json(Path::new(CURL));
    let hooks = settings["hooks"].as_object().unwrap();
    let mut names: Vec<&str> = hooks.keys().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "Notification",
            "PostToolUse",
            "PostToolUseFailure",
            "PreToolUse",
            "SessionEnd",
            "SessionStart",
            "Stop",
            "StopFailure",
            "UserPromptSubmit"
        ]
    );
    for (event, entries) in hooks {
        let entries = entries.as_array().unwrap();
        assert_eq!(entries.len(), 1, "{event}");
        let commands = entries[0]["hooks"].as_array().unwrap();
        assert_eq!(commands.len(), 1, "{event}");
        assert_eq!(commands[0]["type"], "command");
        match event.as_str() {
            "PreToolUse" | "PostToolUse" | "PostToolUseFailure" => {
                assert_eq!(entries[0]["matcher"], "*")
            }
            _ => assert!(entries[0].get("matcher").is_none(), "{event}"),
        }
    }
}

#[test]
fn a_factory_session_registers_a_permission_request_hook_and_a_plain_one_does_not() {
    let plain = settings_json(Path::new(CURL));
    assert!(plain["hooks"].get("PermissionRequest").is_none(), "{plain}");
    let factory = factory_settings_json(Path::new(CURL), None);
    let entries = factory["hooks"]["PermissionRequest"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{factory}");
    assert_eq!(entries[0]["matcher"], "*");
    let commands = entries[0]["hooks"].as_array().unwrap();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0]["type"], "command");
    for event in EVENTS
        .map(event_name)
        .iter()
        .filter(|event| **event != "PreToolUse")
    {
        assert_eq!(factory["hooks"][event], plain["hooks"][event], "{event}");
    }
}

#[test]
fn the_permission_hook_posts_the_request_then_refuses_it_whatever_the_daemon_answers() {
    for status in ["204 No Content", "500 Internal Server Error"] {
        let (posts, printed) = hook_run_answered_with(
            &|curl| factory_settings_json(curl, None),
            "PermissionRequest",
            status,
        );
        assert_eq!(posts, 1, "{status}");
        let printed: Value = serde_json::from_str(&printed)
            .unwrap_or_else(|e| panic!("{status}: not JSON ({e}): {printed:?}"));
        assert_eq!(printed, refusal(), "{status}");
    }
}

fn refusal() -> Value {
    json!({"hookSpecificOutput": {
        "hookEventName": "PermissionRequest",
        "decision": {"behavior": "deny", "message": PERMISSION_REFUSED},
    }})
}

#[test]
fn the_permission_hook_refuses_the_request_while_nothing_listens() {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let port = crate::test_ports::free_port();
    let curl = dir.path().join("s.curl");
    let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
    write_curl_config(&curl, &url, TOKEN).unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let slept = dir.path().join("slept");
    let stub = bin.join("sleep");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\necho \"$1\" >> {}\n",
            shell_quote(&slept.to_string_lossy())
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());

    let started = std::time::Instant::now();
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(command(
            &factory_settings_json(&curl, None),
            "PermissionRequest",
        ))
        .env("PATH", path)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin
        .write_all(br#"{"hook_event_name":"PermissionRequest"}"#)
        .unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();

    assert!(output.status.success(), "the hook command fails");
    let printed = String::from_utf8(output.stdout).unwrap();
    let printed: Value =
        serde_json::from_str(&printed).unwrap_or_else(|e| panic!("not JSON ({e}): {printed:?}"));
    assert_eq!(printed, refusal());
    let waits = std::fs::read_to_string(&slept).unwrap();
    assert_eq!(
        waits,
        "1\n".repeat(HOOK_RETRIES as usize),
        "the post was not tried again"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn the_refusal_tells_the_agent_nobody_answers_and_what_to_do_instead() {
    for words in [
        "nobody",
        "did not run",
        "literal paths",
        "FACTORY-STOP: stuck",
    ] {
        assert!(PERMISSION_REFUSED.contains(words), "{words}");
    }
}

#[test]
fn a_plain_session_approves_project_mcp_servers_and_a_factory_session_disables_them() {
    let plain = settings_json(Path::new(CURL));
    assert_eq!(plain["enableAllProjectMcpServers"], true, "{plain}");
    assert_eq!(
        plain["attribution"],
        json!({"commit": "", "pr": "", "sessionUrl": false}),
        "{plain}"
    );

    let factory = factory_settings_json(Path::new(CURL), None);
    assert_eq!(factory["enableAllProjectMcpServers"], false, "{factory}");
    assert_eq!(
        factory["attribution"],
        json!({"commit": "", "pr": "", "sessionUrl": false}),
        "{factory}"
    );
}

#[test]
fn factory_args_disable_mcps_and_cap_autocompact() {
    assert_eq!(
        factory_args("high"),
        vec![
            "--dangerously-skip-permissions",
            "--effort",
            "high",
            "--strict-mcp-config",
            "--autocompact",
            FACTORY_AUTOCOMPACT,
        ]
    );
}

#[test]
fn local_factory_args_add_project_settings_only() {
    assert_eq!(
        local_factory_args("high"),
        [
            factory_args("high"),
            vec!["--setting-sources".into(), "project,local".into()]
        ]
        .concat()
    );
}

mod arbiter {
    use super::*;

    #[test]
    fn the_arbiter_runs_on_fable_with_read_grep_and_glob_only_and_no_setting_sources() {
        assert_eq!(ARBITER_MODEL, "fable");
        assert_eq!(
            arbiter_factory_args("high"),
            [
                factory_args("high"),
                vec![
                    "--setting-sources".into(),
                    String::new(),
                    "--tools".into(),
                    "Read,Grep,Glob".into(),
                ],
            ]
            .concat()
        );
    }

    #[test]
    fn the_review_sessions_arguments_keep_the_read_tool_only() {
        assert_eq!(
            watching_factory_args("high"),
            [
                factory_args("high"),
                vec![
                    "--setting-sources".into(),
                    String::new(),
                    "--tools".into(),
                    "Read".into(),
                ],
            ]
            .concat()
        );
    }
}

mod thread_start {
    use super::*;

    #[test]
    fn a_thread_session_runs_with_the_arbiters_flags_but_no_autocompact() {
        let mut arbiter = arbiter_factory_args("high");
        let at = arbiter.iter().position(|a| a == "--autocompact").unwrap();
        arbiter.drain(at..at + 2);
        assert_eq!(thread_factory_args("high"), arbiter);
    }

    #[test]
    fn a_thread_session_sees_no_hub() {
        use FactoryArgs::Thread;
        assert!(!sees_hub(Some(Thread)));
        assert!(!hub_flag(Some(Thread), false));
        assert!(!hub_flag(Some(Thread), true));
    }

    #[test]
    fn its_settings_are_a_seats_with_automatic_compaction_off() {
        let (curl, refusals) = (Path::new(CURL), Path::new("/s/refused"));
        let mut wanted = council_settings_json(curl, refusals);
        assert_eq!(wanted.get("autoCompactEnabled"), None);
        wanted["autoCompactEnabled"] = json!(false);
        assert_eq!(thread_settings_json(curl, refusals), wanted);
    }
}

mod tool_check;

mod council_seat;

mod skills_hub {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::sessions::factory::FactoryArgs;

    fn folder_rule(verb: &str, path: &Path) -> String {
        format!("{verb}(/{}/**)", path.display())
    }

    fn list(settings: &Value, key: &str) -> Vec<String> {
        settings["permissions"][key]
            .as_array()
            .map(|rules| {
                rules
                    .iter()
                    .map(|rule| rule.as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn skill(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(
            dir.join(name).join("SKILL.md"),
            "---\ndescription: d\n---\n",
        )
        .unwrap();
    }

    struct Hub {
        _dir: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
        data: PathBuf,
        elsewhere: PathBuf,
    }

    fn find(home: &Path) -> Option<crate::skills::hub::Listed> {
        crate::skills::hub::find(Some(home.as_os_str().to_owned()))
    }

    fn hub() -> Hub {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let home = root.join("home");
        let data = root.join("data");
        let elsewhere = root.join("elsewhere");
        let real = root.join("real-hub");
        skill(&real, "plain");
        skill(&elsewhere, "linked");
        symlink(elsewhere.join("linked"), real.join("linked")).unwrap();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        symlink(&real, home.join(".claude/skills")).unwrap();
        Hub {
            _dir: dir,
            root,
            home,
            data,
            elsewhere,
        }
    }

    #[test]
    fn the_hub_flag_follows_ms1s_table_row_by_row() {
        use FactoryArgs::{Arbiter, Local, Watching};
        assert!(sees_hub(Some(Local)));
        assert!(sees_hub(None));
        assert!(!sees_hub(Some(Watching)));
        assert!(!sees_hub(Some(Arbiter)));

        assert!(hub_flag(Some(Local), false));
        assert!(hub_flag(Some(Local), true));
        assert!(!hub_flag(None, false));
        assert!(hub_flag(None, true));
        assert!(!hub_flag(Some(Watching), false));
        assert!(!hub_flag(Some(Watching), true));
        assert!(!hub_flag(Some(Arbiter), false));
        assert!(!hub_flag(Some(Arbiter), true));
    }

    #[test]
    fn the_folder_form_of_allow_read_and_deny_edit_write_double_slash_rules() {
        let mut settings = json!({});
        allow_read_folder(&mut settings, Path::new("/a/b[1]"));
        deny_edit(&mut settings, Path::new("/a/b[1]"));
        deny_edit(&mut settings, Path::new("/a/b[1]"));
        assert_eq!(list(&settings, "allow"), ["Read(//a/b\\[1\\]/**)"]);
        assert_eq!(list(&settings, "deny"), ["Edit(//a/b\\[1\\]/**)"]);
    }

    #[test]
    fn no_hub_means_nothing_is_staged() {
        let h = hub();
        let none = hub_seen(&h.data, find(&h.root.join("nowhere"))).unwrap();
        assert!(none.is_none());
        assert!(!h.data.join("hub-stage").exists());
        std::fs::create_dir_all(h.root.join("filehome/.claude")).unwrap();
        std::fs::write(h.root.join("filehome/.claude/skills"), "x").unwrap();
        let file = hub_seen(&h.data, find(&h.root.join("filehome"))).unwrap();
        assert!(file.is_none());
        assert!(!h.data.join("hub-stage").exists());
    }

    #[test]
    fn the_hub_paths_are_the_stage_the_hub_both_ways_and_each_source_but_never_a_parent() {
        let h = hub();
        let seen = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
        let stage = std::fs::canonicalize(&h.data).unwrap().join("hub-stage");
        assert_eq!(seen.stage, stage);
        let hub = h.home.join(".claude/skills");
        let resolved = h.root.join("real-hub");
        for path in [&stage, &hub, &resolved] {
            assert!(seen.folders.contains(path), "{path:?} {:?}", seen.folders);
        }
        assert_eq!(
            std::fs::read_link(stage.join(".claude/skills")).unwrap(),
            hub
        );
        let sources = [h.elsewhere.join("linked"), resolved.join("plain")];
        for source in &sources {
            assert!(
                seen.sources.contains(source),
                "{source:?} {:?}",
                seen.sources
            );
        }
        let mut settings = json!({});
        hub_permissions(&mut settings, &seen, &h.root.join("elsewhere-worktree"));
        let allow = list(&settings, "allow");
        let deny = list(&settings, "deny");
        for path in seen.folders.iter().chain(&seen.sources) {
            assert!(
                allow.contains(&folder_rule("Read", path)),
                "{path:?} {allow:?}"
            );
            assert!(
                deny.contains(&folder_rule("Edit", path)),
                "{path:?} {deny:?}"
            );
        }
        for parent in [&h.home, &h.home.join(".claude"), &h.root, &h.elsewhere] {
            assert!(
                !allow.contains(&folder_rule("Read", parent)),
                "{parent:?} {allow:?}"
            );
            assert!(
                !deny.contains(&folder_rule("Edit", parent)),
                "{parent:?} {deny:?}"
            );
        }
        assert!(settings["permissions"]["additionalDirectories"].is_null());
    }

    #[test]
    fn a_skill_kept_in_codexs_folder_is_read_and_all_beside_it_stays_denied() {
        let h = hub();
        let codex = h.home.join(".codex");
        let skill = codex.join("skills/kept");
        for made in [&skill, &codex.join("skills/other"), &codex.join("sessions")] {
            std::fs::create_dir_all(made).unwrap();
        }
        std::fs::write(codex.join("config.toml"), "x").unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: kept\ndescription: d\n---\n",
        )
        .unwrap();
        let worktree = h.root.join("elsewhere-worktree");
        let denies = |seen: &crate::skills::hub::Seen| {
            let mut settings = json!({});
            deny_read(&mut settings, &codex, &worktree, Some(seen));
            list(&settings, "deny")
        };
        let both = |path: &Path| [permission_rule("Read", path, ""), folder_rule("Read", path)];

        let without = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
        assert_eq!(denies(&without), both(&codex));

        symlink(&skill, h.root.join("real-hub/kept")).unwrap();
        let with = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
        assert!(with.sources.contains(&skill), "{:?}", with.sources);
        let shut = ["auth.json", "config.toml", "sessions", "skills/other"];
        let shut: Vec<String> = shut
            .iter()
            .flat_map(|name| both(&codex.join(name)))
            .collect();
        assert_eq!(denies(&with), shut);
    }

    #[test]
    fn a_skill_kept_in_a_linked_codex_folder_is_read_and_all_beside_it_stays_denied() {
        let h = hub();
        let real = h.root.join("codex-config");
        let skill = real.join("skills/kept");
        for made in [&skill, &real.join("sessions")] {
            std::fs::create_dir_all(made).unwrap();
        }
        std::fs::write(real.join("config.toml"), "x").unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: kept\ndescription: d\n---\n",
        )
        .unwrap();
        let codex = h.home.join(".codex");
        symlink(&real, &codex).unwrap();
        symlink(&skill, h.root.join("real-hub/kept")).unwrap();
        let seen = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
        assert!(seen.sources.contains(&skill), "{:?}", seen.sources);

        let mut settings = json!({});
        deny_read(
            &mut settings,
            &codex,
            &h.root.join("elsewhere-worktree"),
            Some(&seen),
        );

        let of_real: Vec<String> = list(&settings, "deny")
            .into_iter()
            .filter(|rule| rule.contains("codex-config"))
            .collect();
        let shut: Vec<String> = ["auth.json", "config.toml", "sessions"]
            .iter()
            .map(|name| real.join(name))
            .flat_map(|path| {
                [
                    permission_rule("Read", &path, ""),
                    folder_rule("Read", &path),
                ]
            })
            .collect();
        assert_eq!(of_real, shut);
    }

    #[test]
    fn a_worktree_inside_the_git_work_tree_holding_a_source_gets_no_deny_for_it() {
        let h = hub();
        let seen = hub_seen(&h.data, find(&h.home)).unwrap().unwrap();
        std::fs::write(h.elsewhere.join(".git"), "gitdir: x").unwrap();
        let worktree = h.elsewhere.join("trees/one");
        std::fs::create_dir_all(&worktree).unwrap();
        let mut settings = json!({});

        hub_permissions(&mut settings, &seen, &worktree);

        let (allow, deny) = (list(&settings, "allow"), list(&settings, "deny"));
        let drained = h.elsewhere.join("linked");
        let kept = h.root.join("real-hub/plain");
        assert!(allow.contains(&folder_rule("Read", &drained)), "{allow:?}");
        assert!(!deny.contains(&folder_rule("Edit", &drained)), "{deny:?}");
        assert!(allow.contains(&folder_rule("Read", &kept)), "{allow:?}");
        assert!(deny.contains(&folder_rule("Edit", &kept)), "{deny:?}");
        assert!(deny.contains(&folder_rule("Edit", &seen.stage)), "{deny:?}");
    }
}

mod sandbox;

const CURL: &str = "/data/sessions/67e55044-10b1-426f-9247-bb680e5fe0c8.curl";

#[test]
fn the_hook_command_posts_stdin_through_a_curl_config_quietly_and_never_blocks_the_agent() {
    let settings = settings_json(Path::new(CURL));
    let want = format!(
        "p=$(cat); n=0; while printf '%s' \"$p\" | curl -q -sS -m 5 -K '{CURL}' -X POST \
             --data-binary @- >/dev/null 2>&1; [ $? -eq 7 ] && [ $n -lt 10 ]; \
             do n=$((n+1)); sleep 1; done; true"
    );
    for event in ["SessionStart", "PostToolUse", "SessionEnd"] {
        assert_eq!(command(&settings, event), want);
    }
}

#[test]
fn the_settings_hold_neither_the_token_nor_a_bearer_header() {
    let text = settings_json(Path::new(CURL)).to_string();
    assert!(!text.contains(TOKEN) && !text.contains("Bearer"), "{text}");
}

fn hook_request_with_a_curlrc_and_proxies_set() -> Option<String> {
    use std::io::{Read as _, Write as _};
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let curl = dir.path().join("sessions").join("s.curl");
    let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
    write_curl_config(&curl, &url, TOKEN).unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let proxy = "http://127.0.0.1:9";
    std::fs::write(
        home.join(".curlrc"),
        format!("proxy = \"{proxy}\"\nheader = \"X-From-Curlrc: 1\"\n"),
    )
    .unwrap();

    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(command(&settings_json(&curl), "Stop"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("HOME", &home)
        .envs(["ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"].map(|k| (k, proxy)))
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"{"hook_event_name":"Stop"}"#)
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let request = loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut seen = Vec::new();
                let mut chunk = [0u8; 4096];
                while !String::from_utf8_lossy(&seen).contains(r#""Stop"}"#) {
                    let n = stream.read(&mut chunk).unwrap();
                    assert!(n > 0, "the request ended early");
                    seen.extend_from_slice(&chunk[..n]);
                }
                stream
                    .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .unwrap();
                break Some(String::from_utf8_lossy(&seen).into_owned());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if child.try_wait().unwrap().is_some() {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    if let Ok((_, _)) = listener.accept() {
                        panic!("a connection came after curl exited");
                    }
                    break None;
                }
                assert!(std::time::Instant::now() < deadline, "curl did not finish");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(e) => panic!("accept: {e}"),
        }
    };
    assert!(child.wait().unwrap().success(), "the hook command fails");
    request
}

fn hook_posts_answered_with(status: &str) -> usize {
    hook_run_answered_with(&settings_json, "Stop", status).0
}

fn hook_run_answered_with(
    settings: &dyn Fn(&Path) -> Value,
    event: &str,
    status: &str,
) -> (usize, String) {
    use std::io::{Read as _, Write as _};
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let curl = dir.path().join("sessions").join("s.curl");
    let url = format!("http://127.0.0.1:{port}/hooks/67e55044-10b1-426f-9247-bb680e5fe0c8");
    write_curl_config(&curl, &url, TOKEN).unwrap();
    let answer = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let payload = format!(r#"{{"hook_event_name":"{event}"}}"#);
    let end_of_payload = format!(r#""{event}"}}"#);
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let (mut posts, end) = (
            0,
            std::time::Instant::now() + std::time::Duration::from_secs(4),
        );
        while std::time::Instant::now() < end {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    let mut seen = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !String::from_utf8_lossy(&seen).contains(&end_of_payload) {
                        let n = stream.read(&mut chunk).unwrap();
                        assert!(n > 0, "the request ended early");
                        seen.extend_from_slice(&chunk[..n]);
                    }
                    stream.write_all(answer.as_bytes()).unwrap();
                    posts += 1;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("accept: {e}"),
            }
        }
        posts
    });
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(command(&settings(&curl), event))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(payload.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "the hook command fails");
    (
        server.join().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

#[test]
fn a_hook_the_daemon_answers_with_a_server_error_is_posted_once() {
    assert_eq!(hook_posts_answered_with("500 Internal Server Error"), 1);
    assert_eq!(hook_posts_answered_with("503 Service Unavailable"), 1);
}

#[test]
fn the_hook_command_reads_no_curlrc_and_uses_no_proxy() {
    let request = hook_request_with_a_curlrc_and_proxies_set()
        .expect("the hook reached the daemon straight, not through a proxy");
    assert!(
        request.starts_with("POST /hooks/67e55044-10b1-426f-9247-bb680e5fe0c8 HTTP/1.1\r\n"),
        "{request}"
    );
    assert!(
        request.contains(&format!("Authorization: Bearer {TOKEN}\r\n")),
        "{request}"
    );
    assert!(!request.contains("X-From-Curlrc"), "{request}");
}

#[test]
fn a_path_is_quoted_so_sh_reads_it_back_whatever_it_holds() {
    for path in ["/a/b", "/a b/c", "/it's/x", "/'''/'", "/a\"b$c`d`/e"] {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("printf %s {}", shell_quote(path)))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), path);
    }
}

#[test]
fn the_hook_command_quotes_a_config_path_with_a_space_and_a_quote() {
    let settings = settings_json(Path::new("/home/me/it's here/sessions/x.curl"));
    let command = command(&settings, "Stop");
    assert!(
        command.contains(r"-K '/home/me/it'\''s here/sessions/x.curl' "),
        "{command}"
    );
}

#[test]
fn the_curl_config_holds_the_headers_and_the_url_and_is_written_new_with_mode_0600() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions").join("s.curl");

    write_curl_config(&path, URL, TOKEN).unwrap();

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        format!(
            "header = \"Content-Type: application/json\"\n\
                 header = \"Authorization: Bearer {TOKEN}\"\n\
                 url = \"{URL}\"\n\
                 noproxy = \"*\"\n"
        )
    );
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    assert!(
        write_curl_config(&path, URL, TOKEN).is_err(),
        "a second write"
    );
}

#[test]
fn a_rewritten_curl_config_holds_the_new_url_and_stays_private() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions").join("s.curl");
    write_curl_config(&path, "http://127.0.0.1:1/hooks/old", TOKEN).unwrap();
    std::fs::write(path.with_extension("curl.new"), "left part way").unwrap();

    rewrite_curl_config(&path, URL, TOKEN).unwrap();

    let fresh = dir.path().join("fresh.curl");
    write_curl_config(&fresh, URL, TOKEN).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        std::fs::read_to_string(&fresh).unwrap()
    );
    assert_eq!(mode(&path), 0o600);
    assert!(!path.with_extension("curl.new").exists());
}

#[test]
fn a_rewritten_key_curl_config_holds_the_new_url_and_stays_private() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions").join("s.keycurl");
    write_key_curl(&path, "http://127.0.0.1:1/hooks/old/key", TOKEN).unwrap();
    std::fs::write(path.with_extension("keycurl.new"), "left part way").unwrap();

    rewrite_key_curl(&path, URL, TOKEN).unwrap();

    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        key_curl_config(URL, TOKEN)
    );
    assert_eq!(mode(&path), 0o600);
    assert!(!path.with_extension("keycurl.new").exists());
}

#[test]
fn the_token_is_read_back_from_the_curl_config_and_is_none_with_no_bearer_header() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions").join("s.curl");
    write_curl_config(&path, URL, TOKEN).unwrap();
    assert_eq!(curl_token(&path).as_deref(), Some(TOKEN));

    let bare = dir.path().join("bare.curl");
    std::fs::write(
        &bare,
        format!("header = \"Content-Type: application/json\"\nurl = \"{URL}\"\n"),
    )
    .unwrap();
    assert_eq!(curl_token(&bare), None);
    let empty = dir.path().join("empty.curl");
    std::fs::write(&empty, "header = \"Authorization: Bearer \"\n").unwrap();
    assert_eq!(curl_token(&empty), None, "an empty bearer value");
    assert_eq!(curl_token(&dir.path().join("missing.curl")), None);
}

#[test]
fn trust_marks_made_at_once_through_one_lock_are_all_kept() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(".claude.json");
    std::fs::write(&file, json!({"keep": 1}).to_string()).unwrap();
    let lock = std::sync::Mutex::new(());
    let worktrees: Vec<_> = (0..8).map(|_| tempfile::tempdir().unwrap()).collect();

    std::thread::scope(|scope| {
        for worktree in &worktrees {
            let (lock, file) = (&lock, &file);
            scope.spawn(move || mark_trusted_locked(lock, file, worktree.path()).unwrap());
        }
    });

    let got = read(&file);
    assert_eq!(got["keep"], 1);
    for worktree in &worktrees {
        let key = std::fs::canonicalize(worktree.path()).unwrap();
        assert_eq!(
            got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
            true,
            "{key:?}"
        );
    }
}

#[test]
fn settings_are_written_new_with_mode_0600_in_a_0700_folder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions").join("s.json");
    let value = settings_json(Path::new(CURL));

    write_settings(&path, &value).unwrap();

    assert_eq!(read(&path), value);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    assert!(write_settings(&path, &value).is_err(), "a second write");
}

#[test]
fn a_missing_claude_json_is_created_with_mode_0600_and_just_the_two_marks() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let file = dir.path().join(".claude.json");

    mark_trusted(&file, worktree.path()).unwrap();

    let key = std::fs::canonicalize(worktree.path()).unwrap();
    assert_eq!(
        read(&file),
        json!({
            "hasCompletedOnboarding": true,
            "projects": {key.to_str().unwrap(): {"hasTrustDialogAccepted": true}}
        })
    );
    assert_eq!(mode(&file), 0o600);
}

#[test]
fn other_keys_and_the_entrys_other_fields_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let key = std::fs::canonicalize(worktree.path()).unwrap();
    let key = key.to_str().unwrap();
    let file = dir.path().join(".claude.json");
    let before = json!({
        "oauthAccount": {"emailAddress": "a@b.c"},
        "projects": {
            key: {"allowedTools": ["Bash"], "hasTrustDialogAccepted": false},
            "/other": {"hasTrustDialogAccepted": false}
        }
    });
    std::fs::write(&file, before.to_string()).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o646)).unwrap();

    mark_trusted(&file, worktree.path()).unwrap();

    let mut want = before.clone();
    want["projects"][key]["hasTrustDialogAccepted"] = json!(true);
    want["hasCompletedOnboarding"] = json!(true);
    assert_eq!(read(&file), want);
    assert_eq!(mode(&file), 0o646, "the file's mode is kept");
    let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(left.len(), 1, "no temporary file is left behind");
}

#[test]
fn a_new_project_entry_is_added_beside_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let file = dir.path().join(".claude.json");
    std::fs::write(&file, json!({"projects": {"/other": {"x": 1}}}).to_string()).unwrap();

    mark_trusted(&file, worktree.path()).unwrap();

    let key = std::fs::canonicalize(worktree.path()).unwrap();
    let got = read(&file);
    assert_eq!(got["projects"]["/other"], json!({"x": 1}));
    assert_eq!(
        got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
        true
    );
}

fn only_the_file_is_left(dir: &Path) {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, [".claude.json"], "no temp file is left");
}

#[test]
fn a_file_changed_while_merging_is_merged_again_and_keeps_the_change() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let file = dir.path().join(".claude.json");
    std::fs::write(&file, json!({"keep": 1}).to_string()).unwrap();

    mark_trusted_with(&file, worktree.path(), |attempt| {
        if attempt == 1 {
            std::fs::write(&file, json!({"keep": 1, "added": 2}).to_string()).unwrap();
        }
    })
    .unwrap();

    let key = std::fs::canonicalize(worktree.path()).unwrap();
    let got = read(&file);
    assert_eq!(got["keep"], 1);
    assert_eq!(got["added"], 2, "the write made during the merge");
    assert_eq!(
        got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
        true
    );
    only_the_file_is_left(dir.path());
}

#[test]
fn a_file_that_changes_on_every_try_still_gets_the_mark_after_the_last_try() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let file = dir.path().join(".claude.json");
    std::fs::write(&file, json!({"keep": 1}).to_string()).unwrap();
    let mut tries = 0;

    mark_trusted_with(&file, worktree.path(), |attempt| {
        tries = attempt;
        std::fs::write(&file, json!({"keep": 1, "n": attempt}).to_string()).unwrap();
    })
    .unwrap();

    assert_eq!(tries, MERGE_TRIES);
    let key = std::fs::canonicalize(worktree.path()).unwrap();
    assert_eq!(
        read(&file)["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
        true
    );
    only_the_file_is_left(dir.path());
}

#[test]
fn an_already_trusted_file_is_not_written_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let key = std::fs::canonicalize(worktree.path()).unwrap();
    let file = dir.path().join(".claude.json");
    let text = format!(
        "{{ \"z\": 1, \"hasCompletedOnboarding\": true,\n \"projects\": {{ {:?}: {{\"hasTrustDialogAccepted\":true}} }} }}",
        key.to_str().unwrap()
    );
    std::fs::write(&file, &text).unwrap();
    let before = std::fs::metadata(&file).unwrap().modified().unwrap();

    mark_trusted(&file, worktree.path()).unwrap();

    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert_eq!(
        std::fs::metadata(&file).unwrap().modified().unwrap(),
        before
    );
}

#[test]
fn a_trusted_folder_in_a_config_that_never_finished_first_run_setup_gets_that_mark() {
    for unfinished in [json!({}), json!({"hasCompletedOnboarding": false})] {
        let dir = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let key = std::fs::canonicalize(worktree.path()).unwrap();
        let file = dir.path().join(".claude.json");
        let mut before = unfinished;
        before["oauthAccount"] = json!({"emailAddress": "a@b.c"});
        before["projects"] = json!({key.to_str().unwrap(): {"hasTrustDialogAccepted": true}});
        std::fs::write(&file, before.to_string()).unwrap();

        mark_trusted(&file, worktree.path()).unwrap();

        let mut want = before;
        want["hasCompletedOnboarding"] = json!(true);
        assert_eq!(read(&file), want);
    }
}

#[test]
fn a_file_that_is_not_json_is_an_error_that_leaves_it_alone_and_does_not_quote_it() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let file = dir.path().join(".claude.json");
    let text = r#"{"oauthToken": "SECRET-VALUE" nope"#;
    std::fs::write(&file, text).unwrap();

    let error = mark_trusted(&file, worktree.path()).unwrap_err();

    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("SECRET-VALUE"), "{shown}");
    assert!(shown.contains(".claude.json"), "{shown}");
}

#[test]
fn projects_or_the_entry_that_is_not_an_object_is_an_error_that_leaves_the_file_alone() {
    let worktree = tempfile::tempdir().unwrap();
    let key = std::fs::canonicalize(worktree.path()).unwrap();
    for text in [
        json!([1]).to_string(),
        json!({"projects": []}).to_string(),
        json!({"projects": {key.to_str().unwrap(): "yes"}}).to_string(),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".claude.json");
        std::fs::write(&file, &text).unwrap();

        assert!(mark_trusted(&file, worktree.path()).is_err(), "{text}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }
}

#[test]
fn a_worktree_given_through_a_symlink_is_trusted_under_its_canonical_path() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let link = dir.path().join("link");
    symlink(worktree.path(), &link).unwrap();
    let file = dir.path().join(".claude.json");

    mark_trusted(&file, &link).unwrap();

    let key = std::fs::canonicalize(worktree.path()).unwrap();
    let got = read(&file);
    let projects = got["projects"].as_object().unwrap();
    assert_eq!(projects.keys().collect::<Vec<_>>(), [key.to_str().unwrap()]);
}

#[test]
fn a_symlinked_claude_json_has_its_target_updated_and_stays_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = tempfile::tempdir().unwrap();
    let target = dir.path().join("real.json");
    std::fs::write(&target, json!({"keep": true}).to_string()).unwrap();
    let link = dir.path().join(".claude.json");
    symlink(&target, &link).unwrap();

    mark_trusted(&link, worktree.path()).unwrap();

    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    let key = std::fs::canonicalize(worktree.path()).unwrap();
    let got = read(&target);
    assert_eq!(got["keep"], true);
    assert_eq!(
        got["projects"][key.to_str().unwrap()]["hasTrustDialogAccepted"],
        true
    );
}

#[test]
fn claude_json_is_in_the_config_dir_when_set_else_in_home_else_nowhere() {
    let os = |s: &str| Some(OsString::from(s));
    assert_eq!(
        claude_json(os("/cfg"), os("/home/me")),
        Some(PathBuf::from("/cfg/.claude.json"))
    );
    assert_eq!(
        claude_json(os(""), os("/home/me")),
        Some(PathBuf::from("/home/me/.claude.json"))
    );
    assert_eq!(
        claude_json(None, os("/home/me")),
        Some(PathBuf::from("/home/me/.claude.json"))
    );
    assert_eq!(claude_json(None, None), None);
    assert_eq!(claude_json(os(""), os("")), None);
}

mod hook_names {
    use super::*;

    #[test]
    fn every_registered_event_has_its_own_name() {
        for hook in EVENTS.iter().chain(&TOOL_EVENTS) {
            assert!(hook.name().is_some_and(|name| !name.is_empty()), "{hook:?}");
        }
    }
}

mod claude_code_version {
    use super::*;

    #[test]
    fn three_numbers_parse() {
        assert_eq!(
            ClaudeVersion::parse("2.1.322"),
            Some(ClaudeVersion(2, 1, 322))
        );
        assert_eq!(ClaudeVersion::parse("0.0.0"), Some(ClaudeVersion(0, 0, 0)));
    }

    #[test]
    fn anything_else_is_none() {
        for text in [
            "",
            "2.1",
            "v2.1.3",
            "2.1.3.4",
            "2.1.x",
            "2..3",
            " 2.1.3",
            "2.1.3 ",
            "-1.2.3",
            "2.1.99999999999",
        ] {
            assert_eq!(ClaudeVersion::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn versions_compare_numerically_part_by_part() {
        assert!(ClaudeVersion(2, 1, 300) < OLDEST_PASSING);
        assert!(ClaudeVersion(2, 1, 1000) > OLDEST_PASSING);
        assert!(ClaudeVersion(2, 2, 0) > OLDEST_PASSING);
        assert!(ClaudeVersion(1, 9, 999) < OLDEST_PASSING);
        assert!(ClaudeVersion(10, 0, 0) > ClaudeVersion(9, 0, 0));
    }

    #[test]
    fn display_writes_the_three_parts() {
        assert_eq!(ClaudeVersion(2, 1, 322).to_string(), "2.1.322");
        assert_eq!(OLDEST_PASSING.to_string(), "2.1.322");
    }
}
