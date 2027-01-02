use foundry_proto::factory::ProjectFactory;
use foundry_proto::settings::Project;

use super::commit_identity::{EMAIL, NAME, octocat};
use super::*;
use crate::git_auth::{GH_TOKEN_VAR, GitAuth, TOKEN_VAR};
use crate::sessions::{Agent, Kind, PLAIN, Resume, StartChoice, project_login};

type Env = Vec<(String, String)>;

const PERSON_TOKEN: &str = "ghp_thePersonsOwnToken1234567890abcdefgh";

fn get<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    let mut found = env.iter().filter(|(key, _)| key == name);
    let value = found.next().map(|(_, value)| value.as_str());
    assert!(found.next().is_none(), "{name} is set twice");
    value
}

fn repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let out = check_git(Command::new("git"), Some(dir.path()))
        .args(["init", "-q"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success());
    dir
}

struct Person {
    data: TempDir,
    home: TempDir,
    repo: TempDir,
}

impl Person {
    fn new(config: &str) -> Person {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".gitconfig"), config).unwrap();
        Person {
            data: tempfile::tempdir().unwrap(),
            home,
            repo: repo(),
        }
    }

    fn git(&self) -> Command {
        check_git(Command::new("git"), Some(self.home.path()))
    }

    fn env(&self, count: Option<&str>) -> (usize, Env) {
        let (http, identities) = octocat();
        let auth = GitAuth::with_token(LOGIN, TOKEN, self.data.path()).unwrap();
        let env = project_login::env(&auth, &identities, count, || self.git(), self.repo.path());
        (http.calls(), env)
    }

    fn says(&self, env: &Env, args: &[&str], input: &str) -> String {
        use std::io::Write as _;
        let mut child = self
            .git()
            .arg("-C")
            .arg(self.repo.path())
            .args(args)
            .envs(env.iter().map(|(name, value)| (name, value)))
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    }

    fn credential(&self, env: &Env, host: &str) -> String {
        self.says(
            env,
            &["credential", "fill"],
            &format!("protocol=https\nhost={host}\npath=acme/shop.git\n\n"),
        )
    }

    fn config(&self, env: &Env, name: &str) -> String {
        self.says(env, &["config", "--get", name], "")
            .trim_end()
            .to_owned()
    }
}

fn with_helper() -> Person {
    Person::new(&format!(
        "[credential]\n\thelper = \"!f() {{ echo username=me; echo password={PERSON_TOKEN}; }}; f\"\n\
         [credential \"https://github.com\"]\n\tusername = alice\n"
    ))
}

#[test]
fn github_gets_the_projects_token_over_the_persons_own_helper() {
    let person = with_helper();

    let (_, env) = person.env(None);

    let filled = person.credential(&env, "github.com");
    assert!(filled.contains(&format!("password={TOKEN}\n")), "{filled}");
    assert!(filled.contains("username=x-access-token\n"), "{filled}");
    assert_eq!(get(&env, GH_TOKEN_VAR), Some(TOKEN));
    assert_eq!(get(&env, TOKEN_VAR), Some(TOKEN));
}

#[test]
fn another_host_keeps_the_persons_own_helper() {
    let person = with_helper();

    let (_, env) = person.env(None);

    assert!(get(&env, GH_TOKEN_VAR).is_some());
    let filled = person.credential(&env, "example.com");
    assert!(
        filled.contains(&format!("password={PERSON_TOKEN}\n")),
        "{filled}"
    );
}

#[test]
fn the_persons_name_email_and_other_settings_stay_and_github_is_not_asked() {
    let person = Person::new(
        "[user]\n\tname = Ada\n\temail = ada@example.com\n[commit]\n\tgpgsign = true\n",
    );

    let (calls, env) = person.env(None);

    assert!(get(&env, GH_TOKEN_VAR).is_some());
    assert_eq!(person.config(&env, "user.name"), "Ada");
    assert_eq!(person.config(&env, "user.email"), "ada@example.com");
    assert_eq!(person.config(&env, "commit.gpgsign"), "true");
    assert_eq!(calls, 0);
}

#[test]
fn a_person_with_no_name_or_email_commits_as_the_logins_account() {
    let person = Person::new("");

    let (_, env) = person.env(None);

    assert_eq!(person.config(&env, "user.name"), NAME);
    assert_eq!(person.config(&env, "user.email"), EMAIL);
}

#[test]
fn only_the_missing_one_of_name_and_email_is_filled_in() {
    let person = Person::new("[user]\n\temail = ada@example.com\n");

    let (_, env) = person.env(None);

    assert_eq!(person.config(&env, "user.name"), NAME);
    assert_eq!(person.config(&env, "user.email"), "ada@example.com");
}

#[test]
fn a_name_the_repository_sets_is_the_persons_own() {
    let person = Person::new("[user]\n\temail = ada@example.com\n");
    person.says(&Vec::new(), &["config", "user.name", "Repo Ada"], "");

    let (calls, env) = person.env(None);

    assert!(get(&env, GH_TOKEN_VAR).is_some());
    assert_eq!(person.config(&env, "user.name"), "Repo Ada");
    assert_eq!(calls, 0);
}

#[test]
fn settings_the_daemon_passes_on_in_its_environment_are_kept() {
    let person = Person::new("");

    let (_, env) = person.env(Some("1"));

    assert_eq!(get(&env, "GIT_CONFIG_KEY_0"), None);
    let mut with_own = env.clone();
    with_own.push(("GIT_CONFIG_KEY_0".into(), "core.editor".into()));
    with_own.push(("GIT_CONFIG_VALUE_0".into(), "mine".into()));
    assert_eq!(person.config(&with_own, "core.editor"), "mine");
    let filled = person.credential(&with_own, "github.com");
    assert!(filled.contains(&format!("password={TOKEN}\n")), "{filled}");
}

struct Shop {
    f: Fx,
    project: ProjectId,
    workspace: WorkspaceId,
}

impl Shop {
    async fn new(login: Option<&str>) -> Shop {
        let f = Fx::new("- wait_input\n").await;
        std::fs::remove_dir_all(f.git_home.path().join(".claude")).unwrap();
        let (project, workspace) = (ProjectId::random(), WorkspaceId::random());
        f.archive(workspace, project, false);
        let shop = Shop {
            f,
            project,
            workspace,
        };
        shop.settings(|settings| {
            settings.projects.push(Project {
                id: project,
                name: "shop".into(),
                repo: "https://github.com/acme/shop".into(),
                login: login.map(str::to_owned),
            });
        });
        shop
    }

    fn settings(&self, change: impl FnOnce(&mut foundry_proto::settings::SharedSettings)) {
        let mut store = self.f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        change(&mut settings);
        assert!(store.apply_settings(settings).unwrap());
    }

    async fn prepared(
        &self,
        sessions: &Sessions,
        kind: Kind<'_>,
    ) -> Result<(SessionId, Env, Vec<String>), SessionError> {
        let id = SessionId::random();
        let prepared = sessions
            .inner
            .prepare_claude(
                id,
                self.workspace,
                self.f.worktree.path(),
                None,
                kind.parts(),
            )
            .await?;
        let Agent::Claude(launch) = &prepared.agent else {
            panic!("not a Claude session")
        };
        let (_, env) = launch.command(&["claude".into()], MODEL, None);
        Ok((id, env, prepared.given))
    }

    async fn env(&self, kind: Kind<'_>) -> Env {
        self.prepared(&self.f.sessions, kind).await.unwrap().1
    }

    fn resume(&self) -> Resume {
        Resume {
            workspace: self.workspace,
            model: MODEL.into(),
            from: SessionId::random(),
            name: None,
            folder: None,
            conversation: "conv".into(),
            transcript: None,
            account: None,
            provider: foundry_proto::factory::Provider::Claude,
            review: None,
            gate: None,
        }
    }
}

fn holds_no_git(env: &Env) {
    for name in [GH_TOKEN_VAR, TOKEN_VAR, "GIT_ASKPASS", "GIT_CONFIG_COUNT"] {
        assert_eq!(get(env, name), None, "{name}");
    }
}

fn holds_the_token(env: &Env) {
    assert_eq!(get(env, GH_TOKEN_VAR), Some(TOKEN));
    assert_eq!(get(env, TOKEN_VAR), Some(TOKEN));
    let askpass = get(env, "GIT_ASKPASS").unwrap();
    let said = Command::new(askpass)
        .arg("Password for 'https://x-access-token@github.com': ")
        .env(TOKEN_VAR, TOKEN)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&said.stdout).trim_end(), TOKEN);
}

#[tokio::test]
async fn a_session_a_person_starts_is_given_the_projects_login() {
    let shop = Shop::new(Some(LOGIN)).await;

    holds_the_token(&shop.env(Kind::Plain(&PLAIN)).await);
}

#[tokio::test]
async fn a_session_a_person_resumes_is_given_the_projects_login() {
    let shop = Shop::new(Some(LOGIN)).await;
    let resume = shop.resume();

    holds_the_token(&shop.env(Kind::Resume(&resume)).await);
}

#[tokio::test]
async fn a_scheduled_session_keeps_what_it_has_today() {
    let shop = Shop::new(Some(LOGIN)).await;
    let scheduled = StartChoice {
        origin: Some(foundry_proto::record::Origin::Scheduled {
            schedule: foundry_proto::ids::ScheduleId::random(),
            slot: foundry_proto::units::EpochMs(1),
        }),
        ..PLAIN.clone()
    };

    holds_no_git(&shop.env(Kind::Plain(&scheduled)).await);
}

#[tokio::test]
async fn a_session_of_a_project_with_no_login_keeps_what_it_has_today() {
    let shop = Shop::new(None).await;

    holds_no_git(&shop.env(Kind::Plain(&PLAIN)).await);
}

#[tokio::test]
async fn a_session_on_a_machine_without_the_logins_token_starts_as_today() {
    let shop = Shop::new(Some("somebody-else")).await;

    holds_no_git(&shop.env(Kind::Plain(&PLAIN)).await);
}

#[tokio::test]
async fn a_manual_session_of_a_project_whose_factory_is_on_keeps_what_it_has_today() {
    let shop = Shop::new(Some(LOGIN)).await;
    shop.settings(|settings| {
        settings.project_factory.insert(
            shop.project,
            ProjectFactory {
                on: true,
                logins: vec![LOGIN.into()],
                ..ProjectFactory::default()
            },
        );
    });

    holds_no_git(&shop.env(Kind::Plain(&PLAIN)).await);
}

#[tokio::test]
async fn a_start_whose_secrets_cannot_be_read_is_refused_and_leaves_nothing() {
    let shop = Shop::new(Some(LOGIN)).await;
    let sessions = shop.f.again_using(Some(Arc::new(NoToken)));

    let refused = shop.prepared(&sessions, Kind::Plain(&PLAIN)).await;

    let error = refused.map(|_| ()).unwrap_err();
    assert!(matches!(error, SessionError::NoToken(_)), "{error}");
    shop.f.assert_nothing_left(&sessions, shop.project);
}

struct NoToken;

impl Secrets for NoToken {
    fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
        if name == GATEWAY {
            return Ok(Some("gw-key".into()));
        }
        Err(crate::secrets::SecretsError::Unreadable {
            path: "secrets".into(),
        })
    }

    fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretsError> {
        Ok(())
    }

    fn update(
        &self,
        _: &str,
        _: crate::secrets::Edit<'_>,
    ) -> Result<(), crate::secrets::SecretsError> {
        Ok(())
    }
}

#[tokio::test]
async fn the_token_stays_hidden_after_it_is_replaced_and_is_kept_only_where_a_builds_is() {
    let logged = Logged::everywhere();
    let shop = Shop::new(Some(LOGIN)).await;

    let (id, _, given) = shop
        .prepared(&shop.f.sessions, Kind::Plain(&PLAIN))
        .await
        .unwrap();

    assert!(given.contains(&TOKEN.to_owned()));
    shop.f
        .secrets
        .set(&format!("github:{LOGIN}"), "ghp_the_newer_one")
        .unwrap();
    assert!(shop.f.secrets.hidden().unwrap().contains(&TOKEN.to_owned()));
    let holding: Vec<PathBuf> = files_below(shop.f.data.path())
        .into_iter()
        .filter(|path| {
            std::fs::read(path)
                .unwrap()
                .windows(TOKEN.len())
                .any(|part| part == TOKEN.as_bytes())
        })
        .collect();
    let given_file = shop.f.sessions_dir().join(format!("{id}.given"));
    assert_eq!(holding, std::slice::from_ref(&given_file));
    let mode = std::fs::metadata(given_file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(!logged.text().contains(TOKEN));
}

fn files_below(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder)
        .unwrap()
        .flatten()
        .flat_map(|entry| match entry.file_type().unwrap() {
            kind if kind.is_dir() => files_below(&entry.path()),
            kind if kind.is_file() => vec![entry.path()],
            _ => Vec::new(),
        })
        .collect()
}

#[tokio::test]
async fn a_started_session_answers_a_github_prompt_with_the_token_and_shows_it_hidden() {
    let shop = Shop::new(Some(LOGIN)).await;
    shop.f.rescript(&format!(
        "- print_env: GH_TOKEN\n- wait_input\n- stop: {{last_assistant_message: \"token {TOKEN} end\"}}\n- wait_input\n"
    ));

    let id = shop
        .f
        .sessions
        .start(shop.workspace, shop.f.worktree.path(), MODEL)
        .await
        .unwrap();

    let seen = shop.f.shown(id, |t| value(t, "GH_TOKEN=").is_some()).await;
    assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));
    assert_eq!(value(&seen, "ASKPASS=").as_deref(), Some(TOKEN));
}

#[test]
fn a_person_whose_git_sends_the_repos_path_still_pushes_with_the_projects_token() {
    for section in ["credential", "credential \"https://github.com\""] {
        let person = Person::new(&format!("[{section}]\n\tuseHttpPath = true\n"));

        let (_, env) = person.env(None);

        let filled = person.credential(&env, "github.com");
        assert!(filled.contains(&format!("password={TOKEN}\n")), "{filled}");
    }
}

#[test]
fn another_host_keeps_the_persons_own_choice_to_send_the_repos_path() {
    let person = Person::new(
        "[credential]\n\tuseHttpPath = true\n\
         \thelper = \"!f() { grep -q ^path= && echo username=me && echo password=by-path; }; f\"\n",
    );

    let (_, env) = person.env(None);

    let filled = person.credential(&env, "git.example.com");
    assert!(filled.contains("password=by-path\n"), "{filled}");
}
