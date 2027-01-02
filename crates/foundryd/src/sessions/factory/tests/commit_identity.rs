use std::collections::VecDeque;

use super::*;
use crate::github_http::{Method, Reply, Request as Call};

pub const NAME: &str = "Mona Octocat";
pub const EMAIL: &str = "583231+Factory-Bot@users.noreply.github.com";
const FALLBACK_EMAIL: &str = "factory-bot@users.noreply.github.com";
const NAMED: &str = r#"{"id":583231,"login":"Factory-Bot","name":"Mona Octocat"}"#;

const IDENTITY_SCRIPT: &str = r"
- print_env: GIT_CONFIG_COUNT
- print_env: GIT_CONFIG_KEY_0
- print_env: GIT_CONFIG_VALUE_0
- print_env: GIT_CONFIG_KEY_1
- print_env: GIT_CONFIG_VALUE_1
- print_env: GIT_CONFIG_KEY_2
- print_env: GIT_CONFIG_VALUE_2
- wait_input
";

type Answer = Result<(u16, String), String>;

pub struct Scripted {
    answers: Mutex<VecDeque<Answer>>,
    asked: Mutex<Vec<(Method, String, String)>>,
}

impl Scripted {
    fn new(answers: impl IntoIterator<Item = Answer>) -> Arc<Scripted> {
        Arc::new(Scripted {
            answers: Mutex::new(answers.into_iter().collect()),
            asked: Mutex::default(),
        })
    }

    pub(super) fn calls(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

impl Http for Scripted {
    fn send(&self, call: &Call) -> Result<Reply, String> {
        self.asked
            .lock()
            .unwrap()
            .push((call.method, call.path.clone(), call.bearer.clone()));
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("a call no answer was scripted for")
            .map(|(status, body)| Reply {
                status,
                body,
                more: false,
            })
    }

    fn api(&self) -> &str {
        "https://scripted.invalid"
    }
}

fn ok(body: &str) -> Answer {
    Ok((200, body.into()))
}

fn reading(answers: impl IntoIterator<Item = Answer>) -> (Arc<Scripted>, Identities) {
    let http = Scripted::new(answers);
    let identities = Identities::default();
    identities.read_with(http.clone());
    (http, identities)
}

pub fn octocat() -> (Arc<Scripted>, Identities) {
    reading([ok(NAMED)])
}

fn env_of(identities: &Identities) -> Vec<(String, String)> {
    let data = tempfile::tempdir().unwrap();
    let secrets = MemorySecrets::default();
    secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
    let own = data.path().join("own");
    factory_env(&secrets, LOGIN, data.path(), &own, identities).unwrap()
}

fn injected(identities: &Identities) -> (String, String) {
    let env = env_of(identities);
    let get = |name: &str| {
        let mut found = env.iter().filter(|(key, _)| key == name);
        let value = found.next().map(|(_, value)| value.clone());
        assert!(found.next().is_none(), "{name} is set twice");
        value.unwrap_or_else(|| panic!("no {name}"))
    };
    assert_eq!(get("GIT_CONFIG_COUNT"), "3");
    assert_eq!(get("GIT_CONFIG_KEY_0"), "credential.helper");
    assert_eq!(get("GIT_CONFIG_VALUE_0"), "");
    assert_eq!(get("GIT_CONFIG_KEY_1"), "user.name");
    assert_eq!(get("GIT_CONFIG_KEY_2"), "user.email");
    (get("GIT_CONFIG_VALUE_1"), get("GIT_CONFIG_VALUE_2"))
}

fn pair(name: &str, email: &str) -> (String, String) {
    (name.into(), email.into())
}

#[test]
fn an_account_with_a_name_gives_its_name_and_its_noreply_address() {
    let (http, identities) = octocat();

    assert_eq!(injected(&identities), pair(NAME, EMAIL));

    assert_eq!(
        *http.asked.lock().unwrap(),
        [(Method::Get, "/user".to_owned(), TOKEN.to_owned())]
    );
}

#[test]
fn an_account_with_no_usable_name_gives_its_login_as_github_spells_it() {
    for name in [
        r#","name":null"#,
        "",
        r#","name":"""#,
        r#","name":"  \t ""#,
        r#","name":"...""#,
        r#","name":"Mo\u0000na""#,
    ] {
        let body = format!(r#"{{"id":583231,"login":"Factory-Bot"{name}}}"#);
        let (_, identities) = reading([ok(&body)]);

        assert_eq!(injected(&identities), pair("Factory-Bot", EMAIL), "{body}");
    }
}

#[test]
fn a_read_that_fails_gives_the_login_and_one_warning_and_a_later_start_reads_again() {
    for (failed, why) in [
        (Err("timeout: global".into()), "timeout: global"),
        (Ok((401, r#"{"message":"Bad credentials"}"#.into())), "401"),
        (Ok((503, NAMED.into())), "503"),
        (ok("<html>secret-body"), "could not be read"),
        (ok(r#"{"login":"Factory-Bot"}"#), "could not be read"),
    ] {
        let (http, identities) = reading([failed, ok(NAMED)]);
        let logged = Logged::default();
        let capture = logged.capture();

        assert_eq!(injected(&identities), pair(LOGIN, FALLBACK_EMAIL), "{why}");
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{why}: {}", logged.text());
        assert!(warnings[0].contains(LOGIN), "{warnings:?}");
        assert!(warnings[0].contains(why), "{warnings:?}");

        assert_eq!(injected(&identities), pair(NAME, EMAIL), "{why}");
        drop(capture);
        assert_eq!(http.calls(), 2, "{why}");
        assert_eq!(logged.warnings().len(), 1, "{}", logged.text());
        assert!(!logged.text().contains(TOKEN), "{}", logged.text());
        assert!(!logged.text().contains("secret-body"), "{}", logged.text());
    }
}

#[test]
fn a_token_of_another_account_gives_the_login_and_one_warning_until_it_is_corrected() {
    let (http, identities) = reading([ok(r#"{"id":7,"login":"alice","name":"Alice"}"#), ok(NAMED)]);
    let logged = Logged::default();
    let capture = logged.capture();

    assert_eq!(injected(&identities), pair(LOGIN, FALLBACK_EMAIL));
    let warnings = logged.warnings();
    assert_eq!(warnings.len(), 1, "{}", logged.text());
    assert!(warnings[0].contains(LOGIN), "{warnings:?}");
    assert!(warnings[0].contains("alice"), "{warnings:?}");

    assert_eq!(injected(&identities), pair(NAME, EMAIL));
    drop(capture);
    assert_eq!(http.calls(), 2);
    assert_eq!(logged.warnings().len(), 1, "{}", logged.text());
    assert!(!logged.text().contains(TOKEN), "{}", logged.text());
}

#[test]
fn an_account_read_once_is_kept_for_its_login_alone() {
    let (http, identities) = reading([
        ok(NAMED),
        ok(r#"{"id":7,"login":"other-bot","name":"Other"}"#),
    ]);

    assert_eq!(injected(&identities), pair(NAME, EMAIL));
    assert_eq!(injected(&identities), pair(NAME, EMAIL));
    assert_eq!(http.calls(), 1);

    let other = identities.of("other-bot", "ghp_other");
    assert_eq!(other.name, "Other");
    assert_eq!(other.email, "7+other-bot@users.noreply.github.com");
    assert_eq!(injected(&identities), pair(NAME, EMAIL));
    assert_eq!(http.calls(), 2);
}

#[test]
fn the_session_gets_no_author_or_committer_variable() {
    let (_, identities) = octocat();
    let env = env_of(&identities);
    let named: Vec<&str> = env
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| name.starts_with("GIT_AUTHOR") || name.starts_with("GIT_COMMITTER"))
        .collect();
    assert!(named.is_empty(), "{named:?}");
}

struct Repo {
    home: TempDir,
    repo: TempDir,
    identities: Identities,
}

impl Repo {
    fn new() -> Repo {
        let repo = Repo {
            home: tempfile::tempdir().unwrap(),
            repo: tempfile::tempdir().unwrap(),
            identities: octocat().1,
        };
        repo.ran(repo.git(&["init", "-q"]));
        repo
    }

    fn git(&self, args: &[&str]) -> Command {
        let mut git = factory_git(self.home.path(), args, &self.identities);
        git.current_dir(self.repo.path());
        for name in ["GIT_AUTHOR", "GIT_COMMITTER"] {
            git.env_remove(format!("{name}_NAME"))
                .env_remove(format!("{name}_EMAIL"));
        }
        git.env_remove("EMAIL");
        git
    }

    fn ran(&self, mut git: Command) -> String {
        let out = git.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn head(&self) -> String {
        self.ran(self.git(&["log", "-1", "--format=%an <%ae> | %cn <%ce>"]))
    }

    fn commit(&self) -> Command {
        self.git(&["commit", "-q", "--allow-empty", "-m", "a build's commit"])
    }
}

fn both(who: &str) -> String {
    format!("{who} | {who}")
}

#[test]
fn a_commit_on_a_machine_with_no_identity_is_authored_and_committed_as_the_account() {
    let repo = Repo::new();
    assert_eq!(std::fs::read_dir(repo.home.path()).unwrap().count(), 0);

    repo.ran(repo.commit());

    assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
}

#[test]
fn a_commit_is_the_accounts_over_an_identity_in_the_global_and_the_repos_config() {
    let repo = Repo::new();
    std::fs::write(
        repo.home.path().join(".gitconfig"),
        "[user]\n\tname = Owner Name\n\temail = owner@example.com\n",
    )
    .unwrap();
    repo.ran(repo.commit());
    assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));

    repo.ran(repo.git(&["config", "--local", "user.name", "Repo Name"]));
    repo.ran(repo.git(&["config", "--local", "user.email", "repo@example.com"]));
    repo.ran(repo.commit());
    assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
}

const AUTHOR_AND_COMMITTER: &str = "[author]\n\tname = Owner Author\n\temail = author@owner\n\
             [committer]\n\tname = Owner Committer\n\temail = committer@owner\n";

#[test]
fn a_commit_is_the_accounts_over_an_author_and_a_committer_in_the_config() {
    let repo = Repo::new();
    std::fs::write(repo.home.path().join(".gitconfig"), AUTHOR_AND_COMMITTER).unwrap();
    repo.ran(repo.commit());
    assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));

    for key in ["author", "committer"] {
        let (name, email) = (format!("{key}.name"), format!("{key}.email"));
        repo.ran(repo.git(&["config", "--local", &name, "Repo Name"]));
        repo.ran(repo.git(&["config", "--local", &email, "repo@example.com"]));
    }
    repo.ran(repo.commit());
    assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
}

#[test]
fn a_commit_and_a_tag_are_not_signed_by_the_owners_config() {
    let repo = Repo::new();
    std::fs::write(
        repo.home.path().join(".gitconfig"),
        "[commit]\n\tgpgsign = true\n[tag]\n\tgpgsign = true\n\tforceSignAnnotated = true\n\
                 [gpg]\n\tprogram = /nonexistent/gpg\n",
    )
    .unwrap();

    repo.ran(repo.commit());
    repo.ran(repo.git(&["tag", "-m", "a build's tag", "v1"]));
    repo.ran(repo.git(&["tag", "-a", "-m", "a build's tag", "v2"]));

    assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
    assert_eq!(repo.ran(repo.git(&["tag"])), "v1\nv2");
}

#[test]
fn an_identity_a_command_names_itself_still_wins() {
    let repo = Repo::new();
    std::fs::write(repo.home.path().join(".gitconfig"), AUTHOR_AND_COMMITTER).unwrap();
    repo.ran(repo.git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "a test's commit",
    ]));
    assert_eq!(repo.head(), both("Test <test@example.com>"));

    let mut commit = repo.commit();
    commit
        .env("GIT_AUTHOR_NAME", "Author")
        .env("GIT_AUTHOR_EMAIL", "author@example.com");
    repo.ran(commit);
    assert_eq!(
        repo.head(),
        format!("Author <author@example.com> | {NAME} <{EMAIL}>")
    );
}

#[tokio::test]
async fn a_build_session_is_started_with_the_identity_and_a_second_start_makes_no_call() {
    let f = Fx::new(IDENTITY_SCRIPT).await;
    let http = Scripted::new([Err("no route".into()), ok(NAMED)]);
    let sessions = f.again(true).with_github(http.clone());

    for (name, email, calls) in [
        (LOGIN, FALLBACK_EMAIL, 1),
        (NAME, EMAIL, 2),
        (NAME, EMAIL, 2),
    ] {
        let id = sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                f.line(),
            )
            .await
            .unwrap();
        let seen = f
            .shown(id, |t| value(t, "GIT_CONFIG_VALUE_2=").is_some())
            .await;
        for (variable, expected) in [
            ("GIT_CONFIG_COUNT=", "3"),
            ("GIT_CONFIG_KEY_0=", "credential.helper"),
            ("GIT_CONFIG_VALUE_0=", ""),
            ("GIT_CONFIG_KEY_1=", "user.name"),
            ("GIT_CONFIG_VALUE_1=", name),
            ("GIT_CONFIG_KEY_2=", "user.email"),
            ("GIT_CONFIG_VALUE_2=", email),
        ] {
            assert_eq!(value(&seen, variable).as_deref(), Some(expected), "{seen}");
        }
        assert_eq!(http.calls(), calls);
    }
}

#[tokio::test]
async fn a_resumed_build_session_is_started_with_the_identity() {
    let f = Fx::new(IDENTITY_SCRIPT).await;
    let sessions = f.again(true).with_github(Scripted::new([ok(NAMED)]));
    let resume = crate::sessions::Resume {
        workspace: WorkspaceId::random(),
        model: MODEL.into(),
        from: SessionId::random(),
        name: None,
        folder: None,
        conversation: "conv-a".into(),
        transcript: None,
        account: None,
        provider: foundry_proto::factory::Provider::Claude,
        review: None,
        gate: None,
    };

    let (id, _) = sessions
        .start_factory_resumed(
            f.worktree.path(),
            &resume,
            f.start_for(ProjectId::random()),
            f.line(),
            None,
        )
        .await
        .unwrap();

    let seen = f
        .shown(id, |t| value(t, "GIT_CONFIG_VALUE_2=").is_some())
        .await;
    assert_eq!(value(&seen, "GIT_CONFIG_VALUE_1=").as_deref(), Some(NAME));
    assert_eq!(value(&seen, "GIT_CONFIG_VALUE_2=").as_deref(), Some(EMAIL));
}

#[tokio::test]
async fn a_gate_session_and_a_persons_session_get_no_user_name_and_read_no_account() {
    let f = Fx::new(IDENTITY_SCRIPT).await;
    let http = Scripted::new([]);
    let sessions = f.again(true).with_github(http.clone());
    let gate = GateStart {
        project: ProjectId::random(),
        model: MODEL.into(),
        effort: EFFORT.into(),
        run: None,
    };

    let gated = sessions
        .start_gate_session(WorkspaceId::random(), f.worktree.path(), gate, f.line())
        .await
        .unwrap();
    let persons = sessions
        .start(WorkspaceId::random(), f.worktree.path(), MODEL)
        .await
        .unwrap();

    for id in [gated, persons] {
        let seen = f
            .shown(id, |t| t.contains("GIT_CONFIG_VALUE_2 unset"))
            .await;
        assert!(!seen.contains("user.name"), "{seen}");
        assert!(!seen.contains("user.email"), "{seen}");
    }
    assert_eq!(http.calls(), 0);
}
