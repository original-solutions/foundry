use std::os::unix::fs::symlink;

use foundry_proto::ids::MachineId;
use foundry_proto::settings::Machine;

use super::*;

struct Machinery {
    _dir: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
    worktree: PathBuf,
    clone: PathBuf,
    own: PathBuf,
    folder: PathBuf,
}

fn machinery() -> Machinery {
    let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let data = root.join("data");
    let clone = data.join("clones/p.git");
    let own = clone.join("worktrees/tree");
    let worktree = data.join("worktrees/p/w");
    for made in [&own, &worktree, &clone.join("objects"), &clone.join("refs")] {
        std::fs::create_dir_all(made).unwrap();
    }
    std::fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", own.display()),
    )
    .unwrap();
    std::fs::write(own.join("commondir"), "../..\n").unwrap();
    std::fs::write(own.join("gitdir"), "x\n").unwrap();
    Machinery {
        _dir: dir,
        folder: data.join("sessions/s"),
        root,
        data,
        worktree,
        clone,
        own,
    }
}

impl Machinery {
    fn bounds(&self) -> Bounds<'_> {
        Bounds {
            worktree: &self.worktree,
            folder: &self.folder,
            data: &self.data,
            clone: &self.clone,
            credentials: &[],
            seen: None,
            machines: &[],
            names: &[],
        }
    }

    fn settings(&self) -> Value {
        block(&sandbox(&self.bounds()).unwrap())
    }

    fn refused(&self) -> String {
        match sandbox(&self.bounds()) {
            Err(SessionError::Refused(why)) => why,
            other => panic!("{other:?}"),
        }
    }
}

fn block(sandbox: &Sandbox) -> Value {
    factory_settings_json(Path::new("/d/s.curl"), Some(sandbox))["sandbox"].clone()
}

fn list(settings: &Value, group: &str, key: &str) -> Vec<String> {
    settings[group][key]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry.as_str().unwrap().to_owned())
        .collect()
}

fn sorted(mut paths: Vec<String>) -> Vec<String> {
    paths.sort();
    paths
}

fn texts(paths: &[PathBuf]) -> Vec<String> {
    sorted(paths.iter().map(|p| p.display().to_string()).collect())
}

fn may_write(settings: &Value, path: &Path) -> bool {
    let under = |key: &str| {
        list(settings, "filesystem", key)
            .iter()
            .any(|root| path.starts_with(root))
    };
    under("allowWrite") && !under("denyWrite")
}

fn may_read(settings: &Value, path: &Path) -> bool {
    let depth = |key: &str| {
        list(settings, "filesystem", key)
            .iter()
            .filter(|root| path.starts_with(root))
            .map(String::len)
            .max()
            .unwrap_or(0)
    };
    depth("denyRead") <= depth("allowRead")
}

fn machine(name: &str, address: &str) -> Machine {
    Machine {
        id: MachineId::random(),
        name: name.into(),
        address: address.into(),
        key: foundry_proto::hex::Hex::default(),
    }
}

#[test]
fn a_sandboxed_kind_must_run_bash_in_the_sandbox_and_keeps_the_permission_hook() {
    let m = machinery();
    let given = sandbox(&m.bounds()).unwrap();
    let curl = Path::new("/d/s.curl");
    let settings = factory_settings_json(curl, Some(&given));
    let block = &settings["sandbox"];
    assert_eq!(block["enabled"], true);
    assert_eq!(block["failIfUnavailable"], true);
    assert_eq!(block["allowUnsandboxedCommands"], false);
    assert_eq!(block["excludedCommands"], json!([]));

    let mut rest = settings.clone();
    rest.as_object_mut().unwrap().remove("sandbox");
    assert_eq!(rest, factory_settings_json(curl, None));
    assert!(settings["hooks"]["PermissionRequest"].is_array());
}

#[test]
fn a_sandboxed_kinds_commands_may_still_read_proc() {
    let settings = machinery().settings();
    assert!(!list(&settings, "filesystem", "denyRead").is_empty());
    assert!(may_read(&settings, Path::new("/proc/self/environ")));
    assert!(may_read(&settings, Path::new("/proc/cpuinfo")));
}

#[test]
fn every_other_kind_has_no_sandbox_block() {
    let curl = Path::new("/d/s.curl");
    for settings in [
        settings_json(curl),
        factory_settings_json(curl, None),
        council_settings_json(curl, Path::new("/d/refusals")),
        factory_settings_around("true", None),
    ] {
        assert!(settings.get("sandbox").is_none(), "{settings}");
    }
}

#[test]
fn the_write_lists_are_exactly_sp2s() {
    let m = machinery();
    let settings = m.settings();
    assert_eq!(
        sorted(list(&settings, "filesystem", "allowWrite")),
        texts(&[
            m.worktree.clone(),
            m.clone.join("objects"),
            m.clone.join("refs"),
            m.clone.join("logs"),
            m.own.clone(),
            m.folder.join("gh"),
            m.folder.join("tmp"),
            m.data.join("cache"),
        ])
    );
    assert_eq!(
        sorted(list(&settings, "filesystem", "denyWrite")),
        texts(&[
            m.worktree.join(".claude"),
            m.worktree.join(".codex"),
            m.worktree.join(".agents"),
            m.worktree.join(".git"),
            m.clone.join("objects/info"),
            m.clone.join("refs/replace"),
            m.own.join("commondir"),
            m.own.join("gitdir"),
            m.own.join("config.worktree"),
            m.folder.join("skills/lessons"),
            m.folder.join("skills/lessons-delivered"),
        ])
    );
}

#[test]
fn a_session_cannot_write_the_clones_config_another_worktree_or_a_tools_home_cache() {
    let m = machinery();
    let settings = m.settings();
    let home = m.root.join("home");
    for closed in [
        m.clone.join("config"),
        m.clone.join("hooks/pre-push"),
        m.clone.join("info/attributes"),
        m.clone.join("packed-refs"),
        m.clone.join("shallow"),
        m.clone.join("commondir"),
        m.clone.join("worktrees/other/HEAD"),
        m.data.join("worktrees/p/other/a"),
        m.data.join("foundry.db"),
        home.join(".cargo/bin/cargo"),
        home.join(".npm/_cacache/x"),
        home.join("go/bin/x"),
        home.join(".cache/pip/x"),
        home.join("Library/Caches/x"),
        home.join(".zshrc"),
    ] {
        assert!(!may_write(&settings, &closed), "{}", closed.display());
    }
    for open in [
        m.worktree.join("src/main.rs"),
        m.clone.join("refs/heads/b"),
        m.clone.join("objects/ab/c"),
        m.own.join("HEAD"),
        m.data.join("cache/cargo/registry/x"),
    ] {
        assert!(may_write(&settings, &open), "{}", open.display());
    }
}

#[test]
fn a_session_writes_its_gh_and_tmp_folders_and_none_of_its_other_entries() {
    let m = machinery();
    let settings = m.settings();
    for entry in [
        "factory",
        "workspace",
        "gate",
        "asked-by-comment",
        "messages/a.md",
        "skills/lessons/a.md",
        "skills/lessons-delivered/a.md",
    ] {
        assert!(!may_write(&settings, &m.folder.join(entry)), "{entry}");
    }
    for entry in ["gh/config.yml", "tmp/a"] {
        assert!(may_write(&settings, &m.folder.join(entry)), "{entry}");
    }
    for made in ["gh", "tmp"] {
        assert_eq!(mode(&m.folder.join(made)), 0o700, "{made}");
    }
    assert_eq!(mode(&m.data.join("cache")), 0o700);
}

#[test]
fn bash_cannot_write_the_worktrees_claude_settings_or_skills() {
    let m = machinery();
    let settings = m.settings();
    for entry in [
        ".claude/settings.json",
        ".claude/settings.local.json",
        ".claude/skills/x/SKILL.md",
        ".git",
    ] {
        assert!(!may_write(&settings, &m.worktree.join(entry)), "{entry}");
    }
}

#[test]
fn bash_cannot_write_the_worktrees_codex_or_agents_folder() {
    let m = machinery();
    let settings = m.settings();
    for entry in [
        ".codex/config.toml",
        ".codex/hooks.json",
        ".agents/skills/x/SKILL.md",
    ] {
        assert!(!may_write(&settings, &m.worktree.join(entry)), "{entry}");
    }
    assert!(may_write(&settings, &m.worktree.join("AGENTS.md")));
}

#[test]
fn a_codex_folder_that_is_a_link_is_closed_where_it_stands_and_where_it_leads() {
    for name in [".codex", ".agents"] {
        let m = machinery();
        let real = m.worktree.join("shared");
        std::fs::create_dir(&real).unwrap();
        symlink("shared", m.worktree.join(name)).unwrap();
        let closed = list(&m.settings(), "filesystem", "denyWrite");
        for path in [real, m.worktree.join(name)] {
            assert!(closed.contains(&path.display().to_string()), "{closed:?}");
        }
    }
}

#[test]
fn a_claude_folder_that_is_a_link_is_closed_where_it_stands_and_where_it_leads() {
    let m = machinery();
    let real = m.worktree.join("shared");
    std::fs::create_dir(&real).unwrap();
    symlink("shared", m.worktree.join(".claude")).unwrap();
    let closed = list(&m.settings(), "filesystem", "denyWrite");
    for path in [real, m.worktree.join(".claude")] {
        assert!(closed.contains(&path.display().to_string()), "{closed:?}");
    }
}

#[test]
fn each_missing_closed_path_is_made_before_the_start() {
    let m = machinery();
    m.settings();
    for folder in [
        m.worktree.join(".claude"),
        m.worktree.join(".codex"),
        m.worktree.join(".agents"),
        m.clone.join("objects/info"),
        m.clone.join("refs/replace"),
        m.folder.join("skills/lessons"),
        m.folder.join("skills/lessons-delivered"),
    ] {
        assert_eq!(
            std::fs::read_dir(&folder).unwrap().count(),
            0,
            "{}",
            folder.display()
        );
    }
    let config = m.own.join("config.worktree");
    assert_eq!(std::fs::read(config).unwrap(), b"");
}

#[test]
fn a_closed_path_that_exists_is_left_as_it_is() {
    let m = machinery();
    let kept = [
        m.worktree.join(".claude/settings.json"),
        m.clone.join("objects/info/alternates"),
        m.clone.join("refs/replace/a"),
        m.own.join("config.worktree"),
    ];
    for path in &kept {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "mine").unwrap();
    }
    m.settings();
    for path in &kept {
        assert_eq!(std::fs::read(path).unwrap(), b"mine", "{}", path.display());
    }
    assert_eq!(std::fs::read(m.own.join("gitdir")).unwrap(), b"x\n");
    assert_eq!(std::fs::read(m.own.join("commondir")).unwrap(), b"../..\n");
}

#[test]
fn a_shared_write_root_an_earlier_session_turned_into_a_link_refuses_the_start() {
    for root in ["clones/p.git/refs", "clones/p.git/logs", "cache"] {
        let m = machinery();
        let path = m.data.join(root);
        let _ = std::fs::remove_dir_all(&path);
        let outside = m.root.join("outside");
        std::fs::create_dir(&outside).unwrap();
        symlink(&outside, &path).unwrap();
        let why = m.refused();
        assert!(why.contains(&path.display().to_string()), "{why}");
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
    }
}

#[test]
fn a_worktree_whose_git_file_leads_out_of_the_projects_clone_refuses_the_start() {
    let m = machinery();
    let other = m.data.join("clones/other.git/worktrees/tree");
    std::fs::create_dir_all(&other).unwrap();
    for target in [&other, &m.clone, &m.root.join("gone")] {
        std::fs::write(
            m.worktree.join(".git"),
            format!("gitdir: {}\n", target.display()),
        )
        .unwrap();
        let why = m.refused();
        assert!(why.contains("clone"), "{why}");
    }
    std::fs::write(m.worktree.join(".git"), "nonsense").unwrap();
    assert!(m.refused().contains("clone"));
}

#[test]
fn a_worktree_with_no_git_file_gets_no_write_root_in_the_clone() {
    let m = machinery();
    std::fs::remove_file(m.worktree.join(".git")).unwrap();
    let settings = m.settings();
    assert!(!may_write(&settings, &m.clone.join("refs/heads/a")));
    assert!(may_write(&settings, &m.worktree.join("a")));
}

#[test]
fn foundrys_home_is_closed_to_reads_but_for_what_the_session_works_with() {
    let m = machinery();
    let settings = m.settings();
    for closed in [
        "foundry.db",
        "secrets.json",
        "sessions/s.given",
        "sessions/other/tmp/a",
        "worktrees/p/other/a",
        "clones/other.git/config",
        "accounts/a/.credentials.json",
    ] {
        assert!(!may_read(&settings, &m.data.join(closed)), "{closed}");
    }
    for open in [
        "sessions/s/messages/a.md",
        "worktrees/p/w/a",
        "clones/p.git/config",
        "cache/cargo/a",
        "git-askpass",
        "bin/foundry-hold",
    ] {
        assert!(may_read(&settings, &m.data.join(open)), "{open}");
    }
}

mod compile_queue {
    use super::*;

    #[test]
    fn a_session_queues_a_compile_and_does_not_change_what_it_waits_behind() {
        let m = machinery();
        let settings = m.settings();
        for queue in ["cache/capacity/v1/lock", "cache/capacity/peaks"] {
            assert!(may_write(&settings, &m.data.join(queue)), "{queue}");
            assert!(may_read(&settings, &m.data.join(queue)), "{queue}");
        }
        for copy in ["bin", "bin/foundry-hold", "bin/foundry-hold.new"] {
            assert!(!may_write(&settings, &m.data.join(copy)), "{copy}");
            assert!(may_read(&settings, &m.data.join(copy)), "{copy}");
        }
    }
}

#[test]
fn a_credential_path_is_closed_where_it_leads() {
    let m = machinery();
    let real = m.root.join("dotfiles/ssh");
    std::fs::create_dir_all(&real).unwrap();
    let home = m.root.join("home");
    std::fs::create_dir(&home).unwrap();
    symlink(&real, home.join(".ssh")).unwrap();
    let credentials = [home.join(".ssh"), home.join(".netrc")];
    let given = sandbox(&Bounds {
        credentials: &credentials,
        ..m.bounds()
    })
    .unwrap();
    let closed = list(&block(&given), "filesystem", "denyRead");
    for path in [real, home.join(".netrc")] {
        assert!(closed.contains(&path.display().to_string()), "{closed:?}");
    }
}

#[test]
fn the_hub_is_read_and_not_written_but_for_the_repos_own_skill_sources() {
    let m = machinery();
    let own = m.worktree.join("skills/mine");
    let elsewhere = m.root.join("elsewhere/skill");
    let stage = m.data.join("hub-stage");
    for dir in [&own, &elsewhere, &stage] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let seen = crate::skills::hub::Seen {
        stage: stage.clone(),
        folders: vec![stage.clone()],
        sources: vec![own.clone(), elsewhere.clone()],
        skills: Vec::new(),
    };
    let given = sandbox(&Bounds {
        seen: Some(&seen),
        ..m.bounds()
    })
    .unwrap();
    let settings = block(&given);
    let closed = list(&settings, "filesystem", "denyWrite");
    for path in [&stage, &elsewhere] {
        assert!(closed.contains(&path.display().to_string()), "{closed:?}");
        assert!(may_read(&settings, path), "{}", path.display());
    }
    assert!(may_write(&settings, &own.join("SKILL.md")));
}

#[test]
fn the_network_list_holds_each_machines_address_and_name_and_never_localhost() {
    let m = machinery();
    let machines = [
        machine("mac", "100.64.0.1"),
        machine("w1", "100.64.0.2"),
        machine("localhost", ""),
    ];
    let given = sandbox(&Bounds {
        machines: &machines,
        ..m.bounds()
    })
    .unwrap();
    let settings = block(&given);
    assert_eq!(
        sorted(list(&settings, "network", "deniedDomains")),
        ["100.64.0.1", "100.64.0.2", "mac", "w1"]
    );
    assert_eq!(settings["network"]["allowLocalBinding"], true);

    let none = m.settings();
    assert_eq!(none["network"]["deniedDomains"], json!([]));
    assert_eq!(none["network"]["allowLocalBinding"], true);
}

#[test]
fn the_network_list_adds_the_names_tailscale_gives_the_machines_once_each() {
    let m = machinery();
    let machines = [machine("renamed", "100.64.0.1")];
    let names = ["renamed", "box", "box.tail1.ts.net", "", "localhost"].map(str::to_owned);
    let given = sandbox(&Bounds {
        machines: &machines,
        names: &names,
        ..m.bounds()
    })
    .unwrap();
    assert_eq!(
        list(&block(&given), "network", "deniedDomains"),
        ["100.64.0.1", "renamed", "box", "box.tail1.ts.net"]
    );
}

const LINUX_FOLDER: &str =
    "/home/ubuntu/.local/share/foundry/sessions/67e55044-10b1-426f-9247-bb680e5fe0c8";

#[test]
fn a_temporary_folder_too_long_for_the_sandboxs_sockets_gets_a_short_name() {
    let link = short_tmp_in(Path::new(LINUX_FOLDER), Path::new("/tmp")).unwrap();
    assert_eq!(
        link,
        Path::new("/tmp/foundry-67e55044-10b1-426f-9247-bb680e5fe0c8")
    );
    let socket = format!("{}/claude-socks-0123456789abcdef.sock", link.display());
    assert!(socket.len() <= 107, "{socket}");
}

#[test]
fn a_temporary_folder_is_named_short_only_past_the_socket_limit() {
    let socket = "/tmp/claude-socks-0123456789abcdef.sock".len();
    let fits = format!("/{}", "a".repeat(107 - socket - 1));
    assert_eq!(short_tmp_in(Path::new(&fits), Path::new("/tmp")), None);
    let over = format!("{fits}a");
    assert!(short_tmp_in(Path::new(&over), Path::new("/tmp")).is_some());
}

#[test]
fn a_short_name_leads_to_the_sessions_own_temporary_folder_until_removed() {
    let m = machinery();
    let tmp = private_dir(&m.folder.join(TMP)).unwrap();
    let short = m.root.join("short");
    for _ in 0..2 {
        make_short_tmp(&short, &tmp).unwrap();
        assert_eq!(std::fs::canonicalize(&short).unwrap(), tmp);
    }
    std::fs::write(short.join("kept"), "x").unwrap();
    assert!(tmp.join("kept").exists());
    remove_short_tmp(&short, &tmp).unwrap();
    assert!(std::fs::symlink_metadata(&short).is_err());
    assert!(tmp.join("kept").exists());
    remove_short_tmp(&short, &tmp).unwrap();
}

#[test]
fn a_short_name_leads_to_the_same_folder_when_the_root_is_mounted_elsewhere() {
    let m = machinery();
    let tmp = private_dir(&m.folder.join(TMP)).unwrap();
    let short = m.root.join("short");
    make_short_tmp(&short, &tmp).unwrap();
    let under = |path: &Path| m.root.join("newroot").join(path.strip_prefix("/").unwrap());
    std::fs::create_dir_all(under(&tmp)).unwrap();
    symlink(std::fs::read_link(&short).unwrap(), under(&short)).unwrap();
    assert_eq!(std::fs::canonicalize(under(&short)).unwrap(), under(&tmp));
}

#[test]
fn a_short_name_in_a_linked_folder_leads_to_the_sessions_own_temporary_folder() {
    let m = machinery();
    let tmp = private_dir(&m.folder.join(TMP)).unwrap();
    let deep = private_dir(&m.root.join("a/b/c")).unwrap();
    symlink(&deep, m.root.join("linked")).unwrap();
    let short = m.root.join("linked/short");
    make_short_tmp(&short, &tmp).unwrap();
    assert_eq!(std::fs::canonicalize(&short).unwrap(), tmp);
}

#[test]
fn a_short_name_held_by_anything_but_the_sessions_link_is_refused_and_left() {
    let m = machinery();
    let tmp = private_dir(&m.folder.join(TMP)).unwrap();
    let (link, dir, file) = (m.root.join("l"), m.root.join("d"), m.root.join("f"));
    symlink(&m.worktree, &link).unwrap();
    private_dir(&dir).unwrap();
    std::fs::write(&file, "x").unwrap();
    for held in [&link, &dir, &file] {
        let refused = make_short_tmp(held, &tmp);
        assert!(
            matches!(refused, Err(SessionError::Refused(_))),
            "{held:?} {refused:?}"
        );
        remove_short_tmp(held, &tmp).unwrap();
        assert!(std::fs::symlink_metadata(held).is_ok(), "{held:?}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_long_temporary_folder_gets_a_short_name_and_no_write_root_beyond_sp2s() {
    let m = machinery();
    let folder = m
        .data
        .join("a".repeat(40))
        .join(foundry_proto::ids::SessionId::random().to_string());
    let short = short_tmp(&folder).unwrap();
    let given = sandbox(&Bounds {
        folder: &folder,
        ..m.bounds()
    })
    .unwrap();
    assert_eq!(
        std::fs::canonicalize(&short).unwrap(),
        std::fs::canonicalize(folder.join(TMP)).unwrap()
    );
    assert_eq!(
        sorted(list(&block(&given), "filesystem", "allowWrite")),
        texts(&[
            m.worktree.clone(),
            m.clone.join("objects"),
            m.clone.join("refs"),
            m.clone.join("logs"),
            m.own.clone(),
            folder.join("gh"),
            folder.join("tmp"),
            m.data.join("cache"),
        ])
    );
    crate::sessions::factory::remove_folder(&folder).unwrap();
    assert!(std::fs::symlink_metadata(&short).is_err());
    assert!(!folder.exists());
}

mod credential_links {
    use super::*;

    #[test]
    fn the_folders_that_hold_only_credentials_are_searched() {
        let mut searched: Vec<&str> = searched_credentials().collect();
        searched.sort_unstable();
        assert_eq!(
            searched,
            [
                ".aws",
                ".azure",
                ".config/gcloud",
                ".config/gh",
                ".gnupg",
                ".kube",
                ".ssh",
            ]
        );
    }

    #[test]
    fn every_other_home_place_is_named_as_left_out() {
        for left_out in NOT_SEARCHED {
            let inside_one =
                searched_credentials().any(|folder| Path::new(left_out).starts_with(folder));
            assert!(
                HOME_CREDENTIALS.contains(&left_out) || inside_one,
                "{left_out} is not a credential place"
            );
        }
        for path in HOME_CREDENTIALS {
            assert_ne!(
                searched_credentials().any(|folder| folder == path),
                NOT_SEARCHED.contains(&path),
                "{path}"
            );
        }
    }
}

#[test]
fn the_credential_paths_are_sp4s_home_and_claude_code_lists() {
    let home = Path::new("/home/t");
    let account = PathBuf::from("/data/accounts/a");
    let paths = credential_paths(home, std::slice::from_ref(&account));
    let mut wanted: Vec<PathBuf> = [
        ".ssh",
        ".gnupg",
        ".aws",
        ".azure",
        ".config/gcloud",
        ".config/gh",
        ".netrc",
        ".docker/config.json",
        ".kube",
        ".git-credentials",
        ".npmrc",
        ".cargo/credentials",
        ".cargo/credentials.toml",
        ".pypirc",
        ".gem/credentials",
        ".bash_history",
        ".zsh_history",
        ".zsh_sessions",
        ".sh_history",
        ".local/share/fish/fish_history",
        ".claude.json",
        ".claude/.credentials.json",
        ".claude/projects",
        ".codex",
    ]
    .map(|path| home.join(path))
    .to_vec();
    if cfg!(target_os = "macos") {
        wanted.extend(
            [
                "Library/Keychains",
                "Library/Cookies",
                "Library/Application Support/Google/Chrome",
                "Library/Application Support/Chromium",
                "Library/Application Support/BraveSoftware",
                "Library/Application Support/Microsoft Edge",
                "Library/Application Support/Firefox",
                "Library/Application Support/Arc",
                "Library/Application Support/Vivaldi",
                "Library/Application Support/com.operasoftware.Opera",
            ]
            .map(|path| home.join(path)),
        );
    }
    wanted.extend([".credentials.json", "projects", ".claude.json"].map(|path| account.join(path)));
    assert_eq!(texts(&paths), texts(&wanted));
}

#[test]
fn a_denied_read_is_a_rule_for_the_path_and_for_all_under_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir(root.join("real")).unwrap();
    symlink(root.join("real"), root.join(".ssh")).unwrap();
    let mut settings = json!({});
    deny_read(&mut settings, &root.join(".ssh"), Path::new("/w"), None);
    deny_read(
        &mut settings,
        Path::new("/none/a[1]"),
        Path::new("/w"),
        None,
    );
    let root = root.display();
    assert_eq!(
        settings["permissions"]["deny"],
        json!([
            format!("Read(/{root}/.ssh)"),
            format!("Read(/{root}/.ssh/**)"),
            format!("Read(/{root}/real)"),
            format!("Read(/{root}/real/**)"),
            r"Read(//none/a\[1\])",
            r"Read(//none/a\[1\]/**)",
        ])
    );
}

fn denied(projects: &Path, worktree: &Path) -> Vec<String> {
    let mut settings = json!({});
    deny_read(&mut settings, projects, worktree, None);
    let start = format!("Read(/{}", projects.display());
    texts_of(&settings["permissions"]["deny"])
        .into_iter()
        .map(|rule| {
            let end = rule.strip_prefix(&start).unwrap();
            end.strip_suffix(')').unwrap().to_owned()
        })
        .collect()
}

fn texts_of(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|text| text.as_str().unwrap().to_owned())
        .collect()
}

fn projects(m: &Machinery, names: &[&str]) -> PathBuf {
    let projects = m.root.join("projects");
    for name in names {
        std::fs::create_dir_all(projects.join(name)).unwrap();
    }
    projects
}

#[test]
fn a_projects_folder_that_is_a_link_keeps_the_sessions_own_folder_open_by_both_names() {
    let m = machinery();
    let real = m.root.join("transcripts");
    for name in ["-w-a", "q"] {
        std::fs::create_dir_all(real.join(name)).unwrap();
    }
    let link = m.root.join("projects");
    symlink(&real, &link).unwrap();
    let mut settings = json!({});
    deny_read(&mut settings, &link, Path::new("/w/a"), None);
    let wanted: Vec<String> = [&link, &real]
        .iter()
        .flat_map(|path| ["/**/*.jsonl", "/q*/**"].map(|end| permission_rule("Read", path, end)))
        .collect();
    assert_eq!(texts_of(&settings["permissions"]["deny"]), wanted);
}

#[test]
fn claude_codes_projects_folder_denies_its_transcripts_and_every_other_projects_folder() {
    let m = machinery();
    let projects = projects(
        &m,
        &[
            "-w-a-1",
            "-w-a-2",
            "-w-a-2x",
            "-w-a",
            "-w-a-1--claude",
            "[x]",
            "q",
        ],
    );
    assert_eq!(
        denied(&projects, Path::new("/w/a.1")),
        [
            "/**/*.jsonl",
            "/-w-a-1-*/**",
            "/-w-a-2*/**",
            "/-w-a/**",
            r"/\[*/**",
            "/q*/**",
        ]
    );
}

#[test]
fn a_projects_folder_differing_from_the_sessions_own_only_in_case_is_not_denied() {
    let m = machinery();
    let projects = projects(&m, &["-W-A-1", "-W-B"]);
    assert_eq!(
        denied(&projects, Path::new("/w/a/1")),
        ["/**/*.jsonl", "/-W-B*/**"]
    );
}

#[test]
fn a_worktree_path_over_claude_codes_limit_keeps_the_folder_its_cut_name_starts() {
    let m = machinery();
    let long = format!("/{}", "w".repeat(210));
    let own = format!("-{}-1a2b3c", "w".repeat(199));
    let projects = projects(&m, &[&own, "-w"]);
    assert_eq!(
        denied(&projects, Path::new(&long)),
        ["/**/*.jsonl", "/-w/**"]
    );
}

#[test]
fn a_projects_folder_that_is_missing_adds_no_rule_and_one_that_cannot_be_listed_is_denied() {
    let m = machinery();
    let missing = m.root.join("none/projects");
    assert_eq!(denied(&missing, Path::new("/w")), ["/**/*.jsonl"]);
    std::fs::create_dir(m.root.join("none")).unwrap();
    std::fs::write(&missing, "a file").unwrap();
    assert_eq!(denied(&missing, Path::new("/w")), ["/**/*.jsonl", "/**"]);
}

#[test]
fn foundrys_own_files_are_denied_to_the_file_tools_by_both_spellings() {
    let m = machinery();
    let link = m.root.join("link");
    symlink(&m.data, &link).unwrap();
    let mut settings = json!({});
    deny_foundry(&mut settings, &link);
    let reads = [
        "secrets.json*",
        "store.sqlite*",
        "sessions/*.curl*",
        "sessions/*.keycurl*",
        "sessions/*.given",
        "terminals/*.sock",
        "terminals/*.lock",
        "terminals/*.env",
        "terminals/held/**",
        "github-sign-ins/**",
        "accounts/*/.credentials.json*",
    ];
    let edits = [
        "sessions/*.json",
        "sessions/*/factory",
        "sessions/*/workspace",
        "sessions/*/gate",
        "sessions/*/council",
        "sessions/*/council-refused",
        "sessions/*/council-refused-by-check",
        "sessions/*/notes/**",
        "sessions/*/reach.json",
        "sessions/*/asked-by-comment",
        "sessions/*/transcript",
        "sessions/*/done",
        "clones/*/config*",
        "clones/*/commondir",
        "clones/*/hooks/**",
        "clones/*/info/**",
        "clones/*/objects/info/**",
        "clones/*/refs/replace/**",
        "clones/*/worktrees/*/commondir",
        "clones/*/worktrees/*/gitdir",
        "clones/*/worktrees/*/config.worktree",
        "worktrees/*/*/.git",
        "factory/leases/**",
        "fetches/**",
        "relay/**",
        "reviews/**",
        "councils/**",
        "director/**",
        "removing/**",
        "reads/**",
        "update.json*",
        "versions/**",
        "git-askpass",
        "git-askpass-service",
        "bin/**",
    ];
    let mut wanted: Vec<String> = [&link, &m.data]
        .iter()
        .flat_map(|data| {
            let data = data.display();
            reads
                .iter()
                .map(|end| format!("Read(/{data}/{end})"))
                .chain(
                    reads
                        .iter()
                        .chain(&edits)
                        .map(|end| format!("Edit(/{data}/{end})")),
                )
                .collect::<Vec<_>>()
        })
        .collect();
    let mut held = texts_of(&settings["permissions"]["deny"]);
    wanted.sort();
    held.sort();
    assert_eq!(held, wanted);
}
