use serde_json::{Value, json};

use super::*;

const SEEN: [&str; 14] = [
    "GH_TOKEN",
    "GH_CONFIG_DIR",
    "TMPDIR",
    "CARGO_HOME",
    "npm_config_cache",
    "GOMODCACHE",
    "GOCACHE",
    "PIP_CACHE_DIR",
    "POETRY_CACHE_DIR",
    "XDG_CACHE_HOME",
    "SSH_AUTH_SOCK",
    "GPG_AGENT_INFO",
    "FOUNDRY_GIT_TOKEN",
    "SSH_ASKPASS",
];

const HELD: &str = "- hook: {event: SessionStart}\n- wait_input\n";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Start {
    Build,
    Resumed,
    Gate,
    Review,
    Arbiter,
    Director,
    Council,
    Plain,
}

fn script() -> String {
    let mut script: String = SEEN
        .iter()
        .map(|name| format!("- print_env: {name}\n"))
        .collect();
    script.push_str("- print: env-done\n- wait_input\n");
    script
}

async fn start(f: &Fx, kind: Start) -> Result<SessionId, SessionError> {
    let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
    let gate = || GateStart {
        project,
        model: MODEL.into(),
        effort: EFFORT.into(),
        run: None,
    };
    let arbiter = || ArbiterStart {
        project,
        effort: EFFORT.into(),
    };
    let (tree, line) = (f.worktree.path(), f.line());
    let sessions = &f.sessions;
    match kind {
        Start::Build => {
            sessions
                .start_factory(workspace, tree, f.start_for(project), line)
                .await
        }
        Start::Resumed => {
            let resume = factory_resume::resume_of(workspace, SessionId::random());
            sessions
                .start_factory_resumed(tree, &resume, f.start_for(project), line, None)
                .await
                .map(|(id, _)| id)
        }
        Start::Gate => {
            sessions
                .start_gate_session(workspace, tree, gate(), line)
                .await
        }
        Start::Review => {
            sessions
                .start_review_session(workspace, tree, gate(), None, line)
                .await
        }
        Start::Arbiter => {
            sessions
                .start_arbiter_session(workspace, tree, arbiter(), line)
                .await
        }
        Start::Director => {
            sessions
                .start_director_session(workspace, tree, arbiter(), line)
                .await
        }
        Start::Council => {
            let seat = CouncilStart {
                provider: Provider::Claude,
                project,
                lens: Some(CouncilLens::Correctness),
                label: "correctness".into(),
                model: MODEL.into(),
                effort: EFFORT.into(),
                account: None,
                added: None,
                repo: None,
            };
            sessions
                .start_council_session(workspace, tree, seat, line)
                .await
        }
        Start::Plain => sessions.start(workspace, tree, MODEL).await,
    }
}

fn settings(f: &Fx, id: SessionId) -> Value {
    serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
}

fn denies(settings: &Value) -> Vec<&str> {
    settings["permissions"]["deny"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|rule| rule.as_str().unwrap())
        .collect()
}

fn paths<'a>(settings: &'a Value, list: &str) -> Vec<&'a str> {
    settings["sandbox"]["filesystem"][list]
        .as_array()
        .unwrap_or_else(|| panic!("no {list}: {settings}"))
        .iter()
        .map(|path| path.as_str().unwrap())
        .collect()
}

fn real(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn only_the_build_and_the_gate_session_run_bash_in_the_sandbox() {
    let f = Fx::new(HELD).await;
    for kind in [
        Start::Build,
        Start::Resumed,
        Start::Gate,
        Start::Review,
        Start::Arbiter,
        Start::Director,
        Start::Council,
        Start::Plain,
    ] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let held = matches!(kind, Start::Build | Start::Resumed | Start::Gate);
        assert_eq!(settings["sandbox"].is_object(), held, "{kind:?} {settings}");
        if held {
            assert_eq!(settings["sandbox"]["enabled"], json!(true), "{kind:?}");
            assert_eq!(
                settings["sandbox"]["failIfUnavailable"],
                json!(true),
                "{kind:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_factory_kind_is_refused_the_credentials_and_a_plain_session_is_not() {
    let f = Fx::new(HELD).await;
    let ssh = format!("Read(/{}/**)", f.git_home.path().join(".ssh").display());
    let claude = format!(
        "Read(/{})",
        f.git_home
            .path()
            .join(".claude/.credentials.json")
            .display()
    );
    for kind in [
        Start::Build,
        Start::Resumed,
        Start::Gate,
        Start::Review,
        Start::Arbiter,
        Start::Director,
        Start::Council,
        Start::Plain,
    ] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let denied = denies(&settings);
        for rule in [ssh.as_str(), claude.as_str()] {
            assert_eq!(
                denied.contains(&rule),
                kind != Start::Plain,
                "{kind:?} {rule} {denied:?}"
            );
        }
    }
}

#[tokio::test]
async fn every_factory_kind_is_refused_foundrys_own_files_and_a_plain_session_is_not() {
    let f = Fx::new(HELD).await;
    let data = real(f.data.path());
    let wanted = [
        format!("Read(/{data}/secrets.json*)"),
        format!("Read(/{data}/sessions/*.given)"),
        format!("Edit(/{data}/clones/*/hooks/**)"),
    ];
    for kind in [
        Start::Build,
        Start::Resumed,
        Start::Gate,
        Start::Review,
        Start::Arbiter,
        Start::Director,
        Start::Council,
        Start::Plain,
    ] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let denied = denies(&settings);
        for rule in &wanted {
            assert_eq!(
                denied.contains(&rule.as_str()),
                kind != Start::Plain,
                "{kind:?} {rule} {denied:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_factory_session_is_refused_the_other_projects_folders_and_not_its_own() {
    let f = Fx::new(HELD).await;
    let projects = f.git_home.path().join(".claude/projects");
    let own: String = real(f.worktree.path())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    for name in [own.as_str(), "other"] {
        std::fs::create_dir_all(projects.join(name)).unwrap();
    }
    let start_of = format!("Read(/{}/", real(&projects));
    for kind in [
        Start::Build,
        Start::Resumed,
        Start::Gate,
        Start::Review,
        Start::Arbiter,
    ] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let ends: Vec<&str> = denies(&settings)
            .into_iter()
            .filter_map(|rule| rule.strip_prefix(&start_of))
            .collect();
        assert_eq!(ends, ["**/*.jsonl)", "o*/**)"], "{kind:?}");
    }
}

#[tokio::test]
async fn a_sandboxed_session_may_write_its_own_folders_and_read_what_pushing_needs() {
    let f = Fx::new(HELD).await;
    for kind in [Start::Build, Start::Resumed, Start::Gate] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let own = folder(&f.sessions_dir(), id);
        let data = real(f.data.path());

        let mut expected = vec![
            real(f.worktree.path()),
            real(&own.join("gh")),
            real(&own.join("tmp")),
            format!("{data}/cache"),
        ];
        expected.sort();
        let mut writes = paths(&settings, "allowWrite");
        writes.sort_unstable();
        assert_eq!(writes, expected, "{kind:?}");

        assert!(paths(&settings, "denyRead").contains(&data.as_str()));
        let reads = paths(&settings, "allowRead");
        for path in [
            real(f.worktree.path()),
            real(&own),
            format!("{data}/cache"),
            format!("{data}/git-askpass"),
            format!("{data}/bin"),
        ] {
            assert!(reads.contains(&path.as_str()), "{kind:?} {path} {reads:?}");
        }
        assert!(f.worktree.path().join(".claude").is_dir());
    }
}

#[tokio::test]
async fn the_look_for_links_knows_each_part_of_foundrys_home_a_session_may_read() {
    let mut f = Fx::new(HELD).await;
    let workspace = foundry_proto::record::Workspace {
        id: WorkspaceId::random(),
        project: ProjectId::random(),
        name: "a".into(),
        branch: "a".into(),
        base: "main".into(),
        setup: None,
    };
    let trees = crate::workspaces::folder_in(f.data.path(), &workspace);
    std::fs::create_dir_all(&trees).unwrap();
    f.worktree = tempfile::tempdir_in(&trees).unwrap();
    let data = PathBuf::from(real(f.data.path()));
    let mut known = crate::sessions::links::OPENED;
    known.sort_unstable();
    for kind in [Start::Build, Start::Resumed, Start::Gate] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let mut parts: Vec<&str> = paths(&settings, "allowRead")
            .into_iter()
            .filter_map(|path| Path::new(path).strip_prefix(&data).ok())
            .map(|part| part.iter().next().unwrap().to_str().unwrap())
            .collect();
        parts.sort_unstable();
        parts.dedup();
        assert_eq!(parts, known, "{kind:?} {settings}");
    }
}

#[tokio::test]
async fn a_sandboxed_session_is_given_the_credentials_to_refuse_and_the_hub_to_read() {
    let f = Fx::new(HELD).await;
    let home = PathBuf::from(real(f.git_home.path()));
    let account = PathBuf::from(real(f.data.path())).join("default-login");
    f.sessions
        .login()
        .hold(f.me, f.store.clone(), Some(account.clone()));
    let hub = real(&home.join(".claude/skills"));
    for kind in [Start::Build, Start::Resumed, Start::Gate] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let refused = paths(&settings, "denyRead");
        for path in [
            home.join(".ssh"),
            home.join(".claude/.credentials.json"),
            home.join(".claude/projects"),
            account.join(".credentials.json"),
        ] {
            let path = path.to_str().unwrap();
            assert!(refused.contains(&path), "{kind:?} {path} {refused:?}");
        }
        for list in ["allowRead", "denyWrite"] {
            let held = paths(&settings, list);
            assert!(held.contains(&hub.as_str()), "{kind:?} {list} {held:?}");
        }
    }
}

#[tokio::test]
async fn a_hub_skill_kept_in_codexs_folder_is_not_denied_to_a_session_that_sees_the_hub() {
    let f = Fx::new(HELD).await;
    let home = PathBuf::from(real(f.git_home.path()));
    let codex = home.join(".codex");
    let skill = codex.join("skills/kept");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(codex.join("auth.json"), "made-up").unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: kept\ndescription: d\n---\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&skill, home.join(".claude/skills/kept")).unwrap();
    let rule = |path: &Path, end: &str| format!("Read(/{}{end})", path.display());
    for kind in [Start::Build, Start::Resumed, Start::Gate, Start::Review] {
        let id = start(&f, kind).await.unwrap();
        let settings = settings(&f, id);
        let denied = denies(&settings);
        let is_denied = |path: &Path, end: &str| denied.contains(&rule(path, end).as_str());
        let sees_hub = kind != Start::Review;
        assert_eq!(
            is_denied(&codex.join("auth.json"), ""),
            sees_hub,
            "{kind:?}"
        );
        for shut in [&codex, &skill] {
            let whole = !sees_hub && shut == &codex;
            for end in ["", "/**"] {
                assert_eq!(is_denied(shut, end), whole, "{kind:?} {shut:?} {denied:?}");
            }
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_long_temporary_folder_is_the_sessions_own_under_a_short_name() {
    let f = Fx::with_prefix(&script(), &"f".repeat(24)).await;
    for kind in [Start::Build, Start::Resumed, Start::Gate] {
        let id = start(&f, kind).await.unwrap();
        let seen = f.shown(id, |t| t.contains("env-done")).await;
        let short = format!("/tmp/foundry-{id}");
        assert_eq!(value(&seen, "TMPDIR="), Some(short.clone()), "{seen}");
        let own = folder(&f.sessions_dir(), id);
        assert_eq!(
            std::fs::canonicalize(&short).unwrap(),
            std::fs::canonicalize(own.join("tmp")).unwrap()
        );
        let settings = settings(&f, id);
        assert!(!paths(&settings, "allowWrite").contains(&short.as_str()));
        remove_folder(&own).unwrap();
        assert!(std::fs::symlink_metadata(&short).is_err());
    }
}

#[test]
fn a_daemon_that_holds_an_agent_socket_starts_sandboxed_sessions_without_it() {
    let probe = concat!(
        "sessions::factory::tests::sandboxed::",
        "a_sandboxed_session_s_environment_is_its_own_folders_and_the_shared_cache"
    );
    let out = Command::new(std::env::current_exe().unwrap())
        .args([probe, "--exact", "--test-threads=1"])
        .env("SSH_AUTH_SOCK", "/run/ssh")
        .env("GPG_AGENT_INFO", "/run/gpg")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn a_sandboxed_session_s_environment_is_its_own_folders_and_the_shared_cache() {
    let f = Fx::new(&script()).await;
    for kind in [Start::Build, Start::Resumed, Start::Gate] {
        let id = start(&f, kind).await.unwrap();
        let seen = f.shown(id, |t| t.contains("env-done")).await;
        let own = folder(&f.sessions_dir(), id);
        let text = |path: PathBuf| path.to_str().unwrap().to_owned();
        let gh = match kind {
            Start::Build | Start::Resumed => text(own.join("gh")),
            _ => "/dev/null".to_owned(),
        };
        assert_eq!(value(&seen, "GH_CONFIG_DIR="), Some(gh), "{kind:?} {seen}");
        assert_eq!(
            value(&seen, "TMPDIR="),
            Some(text(own.join("tmp"))),
            "{seen}"
        );
        let cache = text(f.data.path().join("cache"));
        let mut folders = Vec::new();
        for name in &SEEN[3..10] {
            let held = value(&seen, &format!("{name}=")).unwrap();
            assert_eq!(
                Path::new(&held).parent(),
                Some(Path::new(&cache)),
                "{name} {held}"
            );
            folders.push(held);
        }
        folders.sort();
        folders.dedup();
        assert_eq!(folders.len(), 7, "{folders:?}");
        for name in ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"] {
            assert!(seen.contains(&format!("{name} unset")), "{name} {seen}");
        }
        assert_eq!(
            seen.contains(TOKEN),
            matches!(kind, Start::Build | Start::Resumed),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn a_session_that_runs_no_bash_keeps_its_own_temporary_folder_and_caches() {
    let f = Fx::new(&script()).await;
    for kind in [Start::Review, Start::Arbiter, Start::Director, Start::Plain] {
        let id = start(&f, kind).await.unwrap();
        let seen = f.shown(id, |t| t.contains("env-done")).await;
        let data = f.data.path().to_str().unwrap();
        for name in &SEEN[2..10] {
            let held = value(&seen, &format!("{name}=")).unwrap_or_default();
            assert!(!held.starts_with(data), "{kind:?} {name} {held}");
        }
        assert!(!folder(&f.sessions_dir(), id).join("tmp").exists());
    }
}

#[test]
fn an_agent_socket_the_daemon_holds_does_not_reach_the_command() {
    let show = "echo \"[${SSH_AUTH_SOCK-unset}][${GPG_AGENT_INFO-unset}][$KEPT]\"";
    let argv = claude::without(
        &claude::AGENTS,
        ["sh", "-c", show].map(str::to_owned).to_vec(),
    );
    let out = Command::new(&argv[0])
        .args(&argv[1..])
        .env("SSH_AUTH_SOCK", "/run/ssh")
        .env("GPG_AGENT_INFO", "/run/gpg")
        .env("KEPT", "kept")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "[unset][unset][kept]"
    );
}

#[tokio::test]
async fn a_worktree_of_another_clone_is_refused_and_leaves_no_session_folder() {
    let f = Fx::new(HELD).await;
    let other = tempfile::tempdir().unwrap();
    let own = other.path().join("worktrees/wt");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    let made = Command::new("git")
        .args(["init", "-q", "--separate-git-dir"])
        .args([&own, f.worktree.path()])
        .status()
        .unwrap();
    assert!(made.success());

    let error = start(&f, Start::Build).await.unwrap_err();

    assert!(matches!(error, SessionError::Refused(_)), "{error}");
    let left: Vec<_> = std::fs::read_dir(f.sessions_dir())
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

fn list_a_machine(f: &Fx) {
    let machine = foundry_proto::settings::Machine {
        id: MachineId::random(),
        name: "worker-one".into(),
        address: "100.64.0.9".into(),
        key: foundry_proto::hex::Hex::default(),
    };
    let mut store = f.store.lock().unwrap();
    let mut shared = store.settings().unwrap();
    shared.seq += 1;
    shared.machines = vec![machine];
    store.apply_settings(shared).unwrap();
}

fn tailscale(f: &Fx, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let cli = f.data.path().join("tailscale");
    std::fs::write(&cli, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    cli
}

#[tokio::test]
async fn a_renamed_machine_is_denied_by_the_names_tailscale_gives_it_too() {
    let mut f = Fx::new(HELD).await;
    list_a_machine(&f);
    let status = r#"{"Self": {}, "Peer": {"k": {"DNSName": "box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.9"]}}}"#;
    let cli = tailscale(&f, &format!("echo '{status}'"));
    f.sessions = f.again(true).with_tailscale(cli);

    let id = start(&f, Start::Build).await.unwrap();

    assert_eq!(
        settings(&f, id)["sandbox"]["network"]["deniedDomains"],
        json!(["100.64.0.9", "worker-one", "box", "box.tail1.ts.net"])
    );
}

#[tokio::test]
async fn a_codex_builds_check_is_given_what_a_start_is_given() {
    let mut f = Fx::new(HELD).await;
    list_a_machine(&f);
    let status = r#"{"Self": {}, "Peer": {"k": {"DNSName": "box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.9"]}}}"#;
    let cli = tailscale(&f, &format!("echo '{status}'"));
    f.sessions = f.again(true).with_tailscale(cli);
    let default = f.data.path().join("default-login");
    let login = f.sessions.login();
    login.hold(f.me, f.store.clone(), Some(default.clone()));
    let account =
        account_at_start::account(&f, "a@x.com", foundry_proto::factory::AccountStatus::Ready);
    let read = f.sessions.build_sources();

    let given = read().await.unwrap();

    assert_eq!(given.names, ["box", "box.tail1.ts.net"]);
    assert_eq!(given.shared.machines[0].address, "100.64.0.9");
    assert_eq!(given.accounts, [PathBuf::from(account.directory), default]);
    let home = hub::service_home(f.sessions.inner.hub_home());
    assert_eq!(given.user_home, home);

    {
        let mut store = f.store.lock().unwrap();
        let mut shared = store.settings().unwrap();
        shared.seq += 1;
        shared.machines.clear();
        store.apply_settings(shared).unwrap();
    }
    let given = read().await.unwrap();
    assert!(given.shared.machines.is_empty(), "read anew each time");
    assert!(given.names.is_empty());
}

#[tokio::test]
async fn a_start_tailscale_cannot_answer_denies_the_list_alone() {
    let mut f = Fx::new(HELD).await;
    list_a_machine(&f);
    let cli = tailscale(&f, "exit 1");
    f.sessions = f.again(true).with_tailscale(cli);

    let id = start(&f, Start::Build).await.unwrap();

    assert_eq!(
        settings(&f, id)["sandbox"]["network"]["deniedDomains"],
        json!(["100.64.0.9", "worker-one"])
    );
}

#[tokio::test]
async fn a_machine_on_the_list_is_a_domain_the_sandbox_denies() {
    let f = Fx::new(HELD).await;
    list_a_machine(&f);

    let id = start(&f, Start::Build).await.unwrap();

    assert_eq!(
        settings(&f, id)["sandbox"]["network"],
        json!({"deniedDomains": ["100.64.0.9", "worker-one"], "allowLocalBinding": true})
    );
}
