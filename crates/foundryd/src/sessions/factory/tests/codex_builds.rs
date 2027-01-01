use std::os::unix::fs::symlink;

use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::AccountId;
use foundry_proto::record::SessionAccount;
use foundry_proto::settings::Machine;

use super::*;
use crate::accounts::{key_name, url_name};
use crate::sandbox::{CREDENTIALS_REASON, SandboxCheck};
use crate::sessions::{Agent, PLAIN, Parts, Prepared, Resume};

const KEY: &str = "sk-made-up-build-key";
const ENDPOINT: &str = "https://own.example/v1";
const FLEET: &str = "100.64.0.9";
const BRIEF: &str = "the brief of issue 7";
const LINE: &str = "/factory-build acme/widgets#7 {body}";
const OLD: &str = "conv-a";

struct Build {
    _dir: TempDir,
    root: PathBuf,
    sessions: Sessions,
    project: ProjectId,
    workspace: WorkspaceId,
    account: AccountRecord,
}

struct Ready {
    env: Vec<(String, String)>,
    given: Vec<String>,
    launch: codex::Launch,
}

impl Build {
    fn new(endpoint: Option<&str>) -> Build {
        Self::new_in(tempfile::tempdir().unwrap(), endpoint, "data")
    }

    fn new_in(dir: TempDir, endpoint: Option<&str>, named: &str) -> Build {
        let root = dir.path().canonicalize().unwrap();
        let (data, home) = (root.join("data"), root.join("home"));
        let (me, project) = (MachineId::random(), ProjectId::random());
        let id = AccountId::random();
        let account = AccountRecord {
            kind: match endpoint {
                Some(_) => AccountKind::Endpoint,
                None => AccountKind::ApiKey,
            },
            id,
            owner: me,
            provider: Provider::Codex,
            identity: IdentityKey::new("key", &id.to_string()),
            email: "Work key".into(),
            plan: Plan::default(),
            directory: data
                .join("accounts")
                .join(id.to_string())
                .display()
                .to_string(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        };
        let clone = data.join("clones").join(format!("{project}.git"));
        let own = clone.join("worktrees/tree");
        let worktree = data.join("worktrees/p/tree");
        let skill = home.join(".claude/skills/factory-build");
        for made in [
            Path::new(&account.directory),
            &own,
            &worktree,
            &clone.join("objects"),
            &clone.join("refs"),
            &skill,
            &root.join("codex-program"),
        ] {
            std::fs::create_dir_all(made).unwrap();
        }
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", own.display()),
        )
        .unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        std::fs::write(own.join("gitdir"), "x\n").unwrap();
        std::fs::write(own.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(clone.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: factory-build\ndescription: d\n---\n",
        )
        .unwrap();
        let program = root.join("codex-program/codex");
        std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let store = Arc::new(Mutex::new(Store::open(data.join("foundry.db")).unwrap()));
        {
            let mut store = store.lock().unwrap();
            store
                .write_own_factory(me, FactoryBody::Account(account.clone()))
                .unwrap();
            let mut shared = store.settings().unwrap();
            shared.seq += 1;
            shared.machines = vec![Machine {
                id: MachineId::random(),
                name: "worker-one".into(),
                address: FLEET.into(),
                key: foundry_proto::hex::Hex::default(),
            }];
            store.apply_settings(shared).unwrap();
        }
        let secrets = Arc::new(Kept::new(MemorySecrets::default()));
        secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
        secrets.set(&key_name(id), KEY).unwrap();
        if let Some(url) = endpoint {
            secrets.set(&url_name(id), url).unwrap();
        }
        let data = root.join(named);
        if !data.exists() {
            symlink("data", &data).unwrap();
        }
        let terminals = Terminals::new(me, store.clone(), &data, "no-holder".into());
        let missing = root.join("no-such-program");
        let config = Config {
            codex: vec![program.display().to_string()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["claude".into()],
            claude_json: home.join(".claude.json"),
            hook_port: 0,
            gateway_url: None,
            sandbox: Some(SandboxCheck {
                bwrap: missing.clone(),
                socat: missing,
            }),
        };
        let sessions = Sessions::new(me, store.clone(), Arc::new(terminals), &data, config)
            .with_git_home(home)
            .with_secrets(secrets.clone());
        sessions.login().hold(me, store, None);
        Build {
            _dir: dir,
            root,
            sessions,
            project,
            workspace: WorkspaceId::random(),
            account,
        }
    }

    fn at(&self, path: &str) -> PathBuf {
        self.root.join(path)
    }

    fn worktree(&self) -> PathBuf {
        self.at("data/worktrees/p/tree")
    }

    fn clone(&self) -> PathBuf {
        self.at("data/clones").join(format!("{}.git", self.project))
    }

    fn own(&self, id: SessionId) -> PathBuf {
        self.at("data/sessions").join(id.to_string())
    }

    fn bound(&self) -> SessionAccount {
        SessionAccount {
            identity: self.account.identity.clone(),
            directory: self.account.directory.clone(),
            past_gateway: false,
        }
    }

    fn resume(&self) -> Resume {
        Resume {
            provider: Provider::Codex,
            account: Some(self.bound()),
            conversation: OLD.into(),
            ..super::factory_resume::resume_of(self.workspace, SessionId::random())
        }
    }

    async fn local(&self, provider: Provider) -> Result<FactoryLaunch, SessionError> {
        let start = FactoryStart {
            builder: String::new(),
            project: self.project,
            login: LOGIN.into(),
            model: MODEL.into(),
            effort: EFFORT.into(),
            run: None,
            suite_elsewhere: true,
            provider,
        };
        local_launch(
            &self.sessions.inner,
            &self.worktree(),
            start,
            0,
            Some(BRIEF.into()),
        )
        .await
    }

    async fn prepare(&self, resume: Option<&Resume>, line: &str) -> Result<Ready, SessionError> {
        let factory = self.local(Provider::Codex).await?;
        let prepared = self
            .sessions
            .inner
            .prepare_codex(
                factory.id,
                self.workspace,
                &self.worktree(),
                MODEL,
                Some(line),
                Parts {
                    factory: Some(&factory),
                    gate: false,
                    resume,
                    choice: &PLAIN,
                },
            )
            .await?;
        let Prepared {
            given,
            bound,
            prompt: None,
            agent: Agent::Codex(launch),
            ..
        } = prepared
        else {
            panic!("not a Codex launch");
        };
        assert_eq!(bound, Some(self.bound()));
        assert_eq!(launch.id, factory.id);
        Ok(Ready {
            env: factory.env,
            given,
            launch,
        })
    }

    async fn ready(&self, resumed: bool) -> Ready {
        let resume = self.resume();
        self.prepare(resumed.then_some(&resume), LINE)
            .await
            .unwrap()
    }
}

fn said(ready: &Ready) -> String {
    let first = ready.launch.first.clone().unwrap();
    let file = first
        .strip_prefix("Read the file ")
        .and_then(|rest| rest.strip_suffix(" and follow it."));
    match file {
        Some(file) => {
            let file = Path::new(file);
            assert_eq!(file.parent(), ready.launch.start_in.as_deref());
            std::fs::read_to_string(file).unwrap()
        }
        None => first,
    }
}

fn body(messages: &Path) -> PathBuf {
    let mut bodies: Vec<PathBuf> = std::fs::read_dir(messages)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| std::fs::read_to_string(path).is_ok_and(|text| text == BRIEF))
        .collect();
    assert_eq!(bodies.len(), 1, "{bodies:?}");
    bodies.remove(0)
}

fn profile(ready: &Ready) -> toml::Table {
    let text = std::fs::read_to_string(ready.launch.profile()).unwrap();
    for secret in [KEY, TOKEN] {
        assert!(!text.contains(secret));
    }
    text.parse().unwrap()
}

fn files(profile: &toml::Table) -> Vec<(PathBuf, String)> {
    profile["permissions"]["foundry-build"]["filesystem"]
        .as_table()
        .unwrap()
        .iter()
        .map(|(path, access)| (path.into(), access.as_str().unwrap().to_owned()))
        .collect()
}

fn access(files: &[(PathBuf, String)], path: &Path) -> Option<String> {
    files
        .iter()
        .filter(|(root, _)| path.starts_with(root))
        .max_by_key(|(root, _)| root.components().count())
        .map(|(_, access)| access.clone())
}

async fn each(check: impl AsyncFn(&Build, &Ready, bool, Option<&str>)) {
    for endpoint in [None, Some(ENDPOINT)] {
        for resumed in [false, true] {
            let build = Build::new(endpoint);
            let ready = build.ready(resumed).await;
            check(&build, &ready, resumed, endpoint).await;
        }
    }
}

#[tokio::test]
async fn it_starts_on_its_own_profile_in_its_own_messages() {
    each(async |build, ready, resumed, _| {
        let id = ready.launch.id;
        let messages = build.own(id).join("messages");
        let mut wanted = vec![];
        if resumed {
            wanted.push("resume".to_owned());
        }
        wanted.extend(
            [
                "-p",
                &format!("foundry-{id}"),
                "-m",
                MODEL,
                "--no-daemon",
                "--dangerously-bypass-hook-trust",
            ]
            .map(str::to_owned),
        );
        if resumed {
            wanted.push(OLD.to_owned());
        }
        wanted.extend(["--".to_owned(), ready.launch.first.clone().unwrap()]);
        let argv = ready.launch.argv(&["codex".into()]);
        let at = argv.iter().position(|part| part == "codex").unwrap();
        assert_eq!(argv[at + 1..], wanted);
        for name in ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"] {
            assert!(
                argv[..at].windows(2).any(|pair| pair == ["-u", name]),
                "{argv:?}"
            );
        }
        assert_eq!(ready.launch.folder(&build.worktree()), messages);
        assert_eq!(
            ready.launch.profile().parent(),
            Some(Path::new(&build.account.directory))
        );
    })
    .await;
}

#[tokio::test]
async fn its_first_message_names_the_skill_by_its_real_path_and_a_brief_it_can_read() {
    each(async |build, ready, _, _| {
                let messages = build.own(ready.launch.id).join("messages");
                let body = body(&messages);
                let skill = build.at("data/hub-stage/.claude/skills/factory-build/SKILL.md");
                let skill = std::fs::canonicalize(skill).unwrap();
                assert_eq!(
                    said(ready),
                    format!(
                        "Read {} and follow it with these arguments: acme/widgets#7 {}. If {} has an AGENTS.md, read it first and follow it.",
                        skill.display(),
                        body.display(),
                        build.worktree().display(),
                    )
                );
                assert!(skill.is_file());
                let files = files(&profile(ready));
                for path in [&skill, &body] {
                    assert_eq!(access(&files, path).as_deref(), Some("read"), "{path:?}");
                }
            })
            .await;
}

#[tokio::test]
async fn a_build_reads_its_skill_when_the_claude_folder_is_a_link() {
    let build = Build::new(None);
    let real = build.at("home/dotfiles/claude");
    std::fs::create_dir_all(build.at("home/dotfiles")).unwrap();
    std::fs::rename(build.at("home/.claude"), &real).unwrap();
    std::fs::create_dir_all(real.join("projects")).unwrap();
    symlink(&real, build.at("home/.claude")).unwrap();

    let ready = build.ready(false).await;

    let skill = real.join("skills/factory-build/SKILL.md");
    let skill = std::fs::canonicalize(skill).unwrap();
    let said = said(&ready);
    assert!(
        said.starts_with(&format!("Read {} and follow it", skill.display())),
        "{said}"
    );
    let files = files(&profile(&ready));
    assert_eq!(access(&files, &skill).as_deref(), Some("read"));
}

#[tokio::test]
async fn a_resume_whose_line_starts_no_build_is_passed_on_as_it_is() {
    let build = Build::new(None);
    let resume = build.resume();
    let line = "The factory gate failed, fix it.";
    let ready = build.prepare(Some(&resume), line).await.unwrap();
    assert!(said(&ready).starts_with(line), "{}", said(&ready));
    assert!(!said(&ready).contains("SKILL.md"));
}

#[tokio::test]
async fn its_profile_asks_no_one_and_trusts_only_its_messages() {
    each(async |build, ready, _, endpoint| {
        let profile = profile(ready);
        let messages = build.own(ready.launch.id).join("messages");
        let text = |name: &str| profile[name].as_str().unwrap().to_owned();
        assert_eq!(text("default_permissions"), "foundry-build");
        assert_eq!(text("approval_policy"), "never");
        assert_eq!(text("web_search"), "disabled");
        assert_eq!(text("model_reasoning_effort"), EFFORT);
        assert!(!profile.contains_key("mcp_servers"));
        assert!(!profile.contains_key("sandbox_mode"));
        assert_eq!(profile["tui"]["resume_cwd"].as_str(), Some("current"));
        let trusted: Vec<&String> = profile["projects"].as_table().unwrap().keys().collect();
        assert_eq!(trusted, [messages.to_str().unwrap()]);
        let instructions = text("developer_instructions");
        assert!(
            instructions.contains(build.worktree().to_str().unwrap()),
            "{instructions}"
        );
        let provider = &profile["model_providers"][&text("model_provider")];
        assert_eq!(
            provider["base_url"].as_str(),
            Some(endpoint.unwrap_or("https://api.openai.com/v1"))
        );
        for retries in ["request_max_retries", "stream_max_retries"] {
            assert_eq!(provider[retries].as_integer(), Some(0), "{retries}");
        }
        let network = &profile["permissions"]["foundry-build"]["network"];
        assert_eq!(network["enabled"].as_bool(), Some(true));
        let domains = network["domains"].as_table().unwrap();
        assert_eq!(domains["*"].as_str(), Some("allow"));
        for denied in [FLEET, "worker-one"] {
            assert_eq!(domains[denied].as_str(), Some("deny"), "{denied}");
        }
    })
    .await;
}

#[tokio::test]
async fn it_writes_its_roots_and_no_credential_is_open_to_it() {
    each(async |build, ready, _, _| {
        let id = ready.launch.id;
        let (files, own, clone) = (files(&profile(ready)), build.own(id), build.clone());
        let worktree = build.worktree();
        for open in [
            worktree.join("src/lib.rs"),
            worktree.join("AGENTS.md"),
            own.join("gh/hosts.yml"),
            own.join("tmp/x"),
            build.at("data/cache/cargo/x"),
            clone.join("objects/aa"),
            clone.join("refs/heads/x"),
            clone.join("logs/x"),
            clone.join("worktrees/tree/index"),
        ] {
            assert_eq!(access(&files, &open).as_deref(), Some("write"), "{open:?}");
        }
        for read in [
            worktree.join(".git"),
            worktree.join(".codex/config.toml"),
            worktree.join(".agents/skills/x"),
            worktree.join(".claude/settings.json"),
            clone.join("config"),
            own.join("messages/x.md"),
            own.join("reach.json"),
        ] {
            assert_eq!(access(&files, &read).as_deref(), Some("read"), "{read:?}");
        }
        for made in [".codex", ".agents"] {
            assert!(worktree.join(made).is_dir(), "{made}");
        }
        for closed in [
            PathBuf::from(&build.account.directory).join("auth.json"),
            build.at("data/secrets.json"),
            build.at("data/foundry.db"),
            build.at("data/sessions").join(format!("{id}.given")),
            build.at("home/.codex/auth.json"),
            build.at("home/.ssh/id_ed25519"),
            build.at("home/.config/gh/hosts.yml"),
        ] {
            let access = access(&files, &closed);
            assert!(
                access.is_none() || access.as_deref() == Some("deny"),
                "{closed:?}: {access:?}"
            );
        }
        if cfg!(target_os = "linux") {
            assert!(files.iter().all(|(path, _)| path != Path::new(":root")));
        }
    })
    .await;
}

#[tokio::test]
async fn every_folder_of_its_environment_is_one_it_may_write() {
    each(async |build, ready, _, endpoint| {
        let files = files(&profile(ready));
        let get = |wanted: &str| {
            ready
                .env
                .iter()
                .find(|(name, _)| name == wanted)
                .map(|(_, value)| value.as_str())
        };
        for name in [
            "TMPDIR",
            "GH_CONFIG_DIR",
            "CARGO_HOME",
            "npm_config_cache",
            "GOMODCACHE",
            "GOCACHE",
            "PIP_CACHE_DIR",
            "POETRY_CACHE_DIR",
            "XDG_CACHE_HOME",
        ] {
            let folder = Path::new(get(name).unwrap_or_else(|| panic!("no {name}")));
            let folder = folder.canonicalize().unwrap_or_else(|_| folder.into());
            assert_eq!(access(&files, &folder).as_deref(), Some("write"), "{name}");
        }
        assert_eq!(get("GH_TOKEN"), Some(TOKEN));
        assert!(Path::new(get("GIT_ASKPASS").unwrap()).is_file());
        for name in ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"] {
            assert_eq!(get(name), None);
        }
        assert_eq!(
            ready.launch.env(),
            [
                ("CODEX_HOME".to_owned(), build.account.directory.clone()),
                ("FOUNDRY_PROVIDER_KEY".to_owned(), KEY.to_owned()),
            ]
        );
        let key = ready.launch.account.key.as_ref().unwrap();
        assert_eq!(key.base_url.as_deref(), endpoint);
    })
    .await;
}

#[tokio::test]
async fn its_environment_names_what_its_profile_opens_when_the_data_folder_is_a_link() {
    let build = Build::new_in(tempfile::tempdir().unwrap(), None, "linked");
    assert!(build.at("linked").is_symlink());
    let ready = build.ready(false).await;
    let files = files(&profile(&ready));
    for (name, wanted) in [
        ("GH_CONFIG_DIR", "write"),
        ("CARGO_HOME", "write"),
        ("npm_config_cache", "write"),
        ("GOMODCACHE", "write"),
        ("GOCACHE", "write"),
        ("PIP_CACHE_DIR", "write"),
        ("POETRY_CACHE_DIR", "write"),
        ("XDG_CACHE_HOME", "write"),
        ("GIT_ASKPASS", "read"),
    ] {
        let (_, path) = ready.env.iter().find(|(held, _)| held == name).unwrap();
        let access = access(&files, Path::new(path));
        assert_eq!(access.as_deref(), Some(wanted), "{name} {path}");
    }
    let (_, tmp) = ready.env.iter().find(|(held, _)| held == "TMPDIR").unwrap();
    let own = build.own(ready.launch.id).join("tmp");
    let short = claude::short_tmp(&build.own(ready.launch.id));
    assert_eq!(Path::new(tmp), short.as_ref().unwrap_or(&own));
    assert_eq!(access(&files, &own).as_deref(), Some("write"));
    remove_folder(&build.own(ready.launch.id)).unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_short_name_of_its_temporary_folder_is_one_it_may_follow_and_write() {
    let long = "a-data-folder-far-from-tmp-".repeat(4);
    let dir = tempfile::Builder::new()
        .prefix(&long)
        .tempdir_in("/var/tmp")
        .unwrap();
    let build = Build::new_in(dir, None, "data");
    let ready = build.ready(false).await;
    let id = ready.launch.id;
    let tmp = ready.env.iter().find(|(name, _)| name == "TMPDIR");
    let short = PathBuf::from(&tmp.unwrap().1);
    let real = short.canonicalize();
    let link = tempfile::tempdir().unwrap();
    let data = link.path().join("data");
    symlink(build.at("data"), &data).unwrap();
    let named = folder(&data.join("sessions"), id);
    assert_eq!(claude::short_tmp(&named), None);
    remove_folder(&named).unwrap();
    assert!(std::fs::symlink_metadata(&short).is_err());

    assert_eq!(short, Path::new(&format!("/tmp/foundry-{id}")));
    assert_eq!(real.unwrap(), build.own(id).join("tmp"));
    let files = files(&profile(&ready));
    assert_eq!(access(&files, &short).as_deref(), Some("read"));
    let real = access(&files, &build.own(id).join("tmp"));
    assert_eq!(real.as_deref(), Some("write"));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn its_start_waits_for_the_folders_another_look_is_listing() {
    let build = Build::new(None);
    let other = build.sessions.inner.walk.hold();
    let mut start = Box::pin(build.ready(false));
    let early = tokio::time::timeout(Duration::from_millis(500), &mut start).await;
    assert!(early.is_err());
    drop(other);
    start.await;
}

#[tokio::test]
async fn its_token_and_its_key_are_held_out_of_every_answer() {
    each(async |build, ready, _, _| {
        assert_eq!(ready.given, [KEY, TOKEN]);
        let (_, _, given) = build.sessions.inner.files(ready.launch.id);
        let text = std::fs::read_to_string(&given).unwrap();
        for secret in [KEY, TOKEN] {
            assert!(text.contains(secret));
        }
        let mode = std::fs::metadata(&given).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    })
    .await;
}

#[tokio::test]
async fn its_hook_checks_the_folders_its_profile_opens() {
    let build = Build::new(None);
    let ready = build.ready(false).await;
    let own = build.own(ready.launch.id);
    let reach: serde_json::Value =
        serde_json::from_slice(&std::fs::read(own.join("reach.json")).unwrap()).unwrap();
    let files = files(&profile(&ready));
    let writes = reach["write"].as_array().unwrap();
    assert!(!writes.is_empty());
    for root in writes {
        let root = Path::new(root.as_str().unwrap());
        assert_eq!(access(&files, root).as_deref(), Some("write"), "{root:?}");
    }
    assert_eq!(reach["worktree"], *build.worktree().to_str().unwrap());
    assert_eq!(reach["suite_elsewhere"], true);
    assert!(is_a_builds(&own.join(MARK)));
    assert!(reach["lessons"].is_null(), "{reach}");
    let lessons = crate::skills::folder(&build.at("data"), ready.launch.id);
    let lessons = std::fs::canonicalize(lessons)
        .unwrap()
        .join("lessons/factory-build.md");
    assert!(lessons.is_file(), "{lessons:?}");
    assert_eq!(access(&files, &lessons).as_deref(), Some("read"));
}

#[tokio::test]
async fn claudes_own_sandbox_is_asked_of_a_claude_build_alone() {
    let build = Build::new(None);
    build.local(Provider::Codex).await.unwrap();
    let refused = build.local(Provider::Claude).await.err().unwrap();
    assert!(matches!(refused, SessionError::Sandbox(_)), "{refused:?}");
}

#[tokio::test]
async fn a_link_out_of_a_credential_folder_refuses_it() {
    let build = Build::new(None);
    let folder = build.at("home/.aws");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(build.at("home/dotfiles")).unwrap();
    std::fs::write(build.at("home/dotfiles/hidden"), "made-up").unwrap();
    symlink(build.at("home/dotfiles/hidden"), folder.join("credentials")).unwrap();
    let refused = build.local(Provider::Codex).await.err().unwrap();
    assert!(
        refused.to_string().starts_with(CREDENTIALS_REASON),
        "{refused}"
    );
}

#[tokio::test]
async fn a_build_with_no_skill_to_follow_leaves_no_file_behind() {
    let build = Build::new(None);
    std::fs::remove_dir_all(build.at("home/.claude/skills")).unwrap();
    let refused = build.prepare(None, LINE).await.err().unwrap();
    assert!(
        refused
            .to_string()
            .starts_with("this machine's skills hub has no factory-build"),
        "{refused}"
    );
    assert_eq!(left(&build), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_build_refused_after_its_folder_was_made_leaves_no_file_behind() {
    let build = Build::new(None);
    std::fs::remove_file(build.at("codex-program/codex")).unwrap();
    let refused = build.prepare(None, LINE).await.err().unwrap();
    assert!(
        refused
            .to_string()
            .starts_with("the folder of this machine's Codex is not found"),
        "{refused}"
    );
    assert_eq!(left(&build), Vec::<PathBuf>::new());
}

fn left(build: &Build) -> Vec<PathBuf> {
    [
        build.account.directory.clone().into(),
        build.at("data/sessions"),
    ]
    .iter()
    .flat_map(|folder: &PathBuf| std::fs::read_dir(folder).into_iter().flatten())
    .map(|entry| entry.unwrap().path())
    .collect()
}

#[tokio::test]
async fn a_persons_resume_of_an_ended_build_is_not_a_seats() {
    let build = Build::new(None);
    let ready = build.ready(false).await;
    let resume = Resume {
        from: ready.launch.id,
        ..build.resume()
    };
    let seat = |resume: Resume| {
        let build = &build;
        async move {
            resumed_seat(&build.sessions.inner, &build.worktree(), &resume)
                .await
                .map(|launch| launch.is_some())
        }
    };
    assert!(!seat(resume.clone()).await.unwrap());
    std::fs::remove_file(ready.launch.profile()).unwrap();
    assert!(!seat(resume).await.unwrap());
}
