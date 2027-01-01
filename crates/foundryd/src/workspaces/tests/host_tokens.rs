use super::project_login::{LOGIN, named, wrap};
use super::*;
use crate::secrets::SecretsError;

pub(super) const PRIVATE: &str = "https://gitlab.com/acme/private";
pub(super) const ALICE: &str = "glpat-alicetokenvalue0123456789";
const BOB: &str = "glpat-bobtokenvalue012345678901";
const NO_ASKPASS: &str = "-";

struct Hosted {
    setup: Setup,
    remote: Remote,
    secrets: Arc<MemorySecrets>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Asked {
    pub(super) user: String,
    pub(super) token: String,
    pub(super) args: String,
}

fn ask_askpass(setup: &Setup, host: &str, user: &str) {
    let data = setup.data.path().display();
    wrap(
        setup,
        &format!(
            "case \"$* \" in *'fetch '*|*'ls-remote '*) case \"$* \" in *https://*|*' origin '*)\n\
             u={NO_ASKPASS}; p={NO_ASKPASS}\n\
             case \"$GIT_ASKPASS\" in '{data}'/*)\n\
             u=$(\"$GIT_ASKPASS\" \"Username for 'https://{host}': \")\n\
             p=$(\"$GIT_ASKPASS\" \"Password for 'https://{user}@{host}': \") ;;\n\
             esac\n\
             printf '%s\\t%s\\t%s\\n' \"$u\" \"$p\" \"$*\" >> '{data}/asked.log' ;;\n\
             esac ;; esac"
        ),
    );
}

fn serve_at(setup: &Setup, remote: &Remote, urls: &[&str]) {
    let wrapper = setup.data.path().join("git-wrapper.sh");
    let script = std::fs::read_to_string(&wrapper).unwrap();
    let (before, git) = script.rsplit_once("exec ").unwrap();
    let git = git.trim_end().strip_suffix(" \"$@\"").unwrap();
    let mapped: String = urls
        .iter()
        .map(|url| format!(" -c 'url.{}.insteadOf={url}'", remote.bare.display()))
        .collect();
    std::fs::write(
        &wrapper,
        format!("{before}GIT_ALLOW_PROTOCOL=https:file exec {git}{mapped} \"$@\"\n"),
    )
    .unwrap();
}

pub(super) fn serve(setup: &Setup, remote: &Remote, repo: &str, host: &str, user: &str) {
    move_repo(setup, remote.project, repo);
    serve_at(
        setup,
        remote,
        &[repo, &format!("https://{host}/acme/private")],
    );
    ask_askpass(setup, host, user);
}

pub(super) fn asked(setup: &Setup) -> Vec<Asked> {
    let log = setup.data.path().join("asked.log");
    let asked = std::fs::read_to_string(&log).unwrap_or_default();
    let _ = std::fs::remove_file(log);
    asked
        .lines()
        .map(|line| {
            let mut parts = line.splitn(3, '\t').map(str::to_owned);
            Asked {
                user: parts.next().unwrap(),
                token: parts.next().unwrap(),
                args: parts.next().unwrap(),
            }
        })
        .collect()
}

fn hosted_at(repo: &str, host: &str, user: &str, tokens: &[(&str, &str)]) -> Hosted {
    let secrets = secrets_with_token();
    for (name, value) in tokens {
        secrets.set(name, value).unwrap();
    }
    let setup = Setup::with_git_log(Some(secrets.clone()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    serve(&setup, &remote, repo, host, user);
    Hosted {
        setup,
        remote,
        secrets,
    }
}

fn hosted(tokens: &[(&str, &str)]) -> Hosted {
    hosted_at(PRIVATE, "gitlab.com", "oauth2", tokens)
}

impl Hosted {
    fn asked(&self) -> Vec<Asked> {
        asked(&self.setup)
    }

    fn given(&self, user: &str, token: &str) -> Vec<String> {
        let asked = self.asked();
        assert!(!asked.is_empty());
        for call in &asked {
            assert_eq!(
                (call.user.as_str(), call.token.as_str()),
                (user, token),
                "{asked:#?}"
            );
        }
        asked.into_iter().map(|call| call.args).collect()
    }

    async fn create(&self, base: &str, name: &str) -> Result<(), WorkspaceError> {
        self.setup
            .workspaces
            .create(self.remote.project, base, name)
            .await
            .map(|_| ())
    }

    async fn round(&self) {
        for task in self.setup.workspaces.inner.fetch_ahead_round().await {
            task.await.unwrap();
        }
    }

    fn refuse(&self, said: &str) {
        let data = self.setup.data.path().display();
        wrap(
            &self.setup,
            &format!(
                "case \"$GIT_ASKPASS\" in '{data}'/*) case \"$*\" in *https://*)\n\
                 printf 'refused\\n' >> '{data}/refused.log'\n\
                 printf '%s\\n' \"{said}\" >&2; exit 128 ;; esac ;; esac"
            ),
        );
    }

    fn refusals(&self) -> usize {
        std::fs::read_to_string(self.setup.data.path().join("refused.log"))
            .unwrap_or_default()
            .lines()
            .count()
    }
}

#[tokio::test]
async fn the_first_clone_is_given_the_stored_token() {
    let h = hosted(&[("gitlab:alice", ALICE)]);

    h.create("main", "first").await.unwrap();

    h.given("oauth2", ALICE);
}

#[tokio::test]
async fn a_download_is_given_the_stored_token() {
    let h = hosted(&[("gitlab:alice", ALICE)]);

    h.setup.workspaces.download(h.remote.project).await.unwrap();

    h.given("oauth2", ALICE);
}

#[tokio::test]
async fn a_later_creates_fetch_is_given_the_token_stored_last() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.create("main", "first").await.unwrap();
    h.given("oauth2", ALICE);
    h.setup.past_the_last_fetch();
    h.secrets.set("gitlab:alice", BOB).unwrap();

    h.create("main", "second").await.unwrap();

    h.given("oauth2", BOB);
}

#[tokio::test]
async fn the_default_branch_is_read_with_the_stored_token() {
    let h = hosted(&[("gitlab:alice", ALICE)]);

    h.create("", "unnamed").await.unwrap();

    let calls = h.given("oauth2", ALICE);
    assert!(
        calls.iter().any(|args| args.contains("--symref")),
        "{calls:#?}"
    );
}

#[tokio::test]
async fn the_background_fetch_is_given_the_stored_token() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.create("main", "first").await.unwrap();
    h.remote.push("main", &[("README.md", "moved\n")]);
    h.asked();

    h.round().await;

    h.given("oauth2", ALICE);
}

#[tokio::test]
async fn a_missing_commit_is_fetched_with_the_stored_token() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.create("main", "first").await.unwrap();
    h.remote.push("main", &[("README.md", "moved\n")]);
    let sha = h.setup.remote_at(&h.remote, "refs/heads/main");
    h.asked();

    h.setup
        .workspaces
        .inner
        .fetch_unless_held(h.remote.project, &sha)
        .await
        .unwrap();

    h.given("oauth2", ALICE);
}

#[tokio::test]
async fn a_repo_on_another_host_is_checked_with_its_stored_token_before_it_is_added() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    let settings = h.setup.store.lock().unwrap().settings().unwrap();

    let read = h
        .setup
        .workspaces
        .can_read(h.remote.project, &settings)
        .await;

    assert_eq!(read, RepoRead::Read);
    h.given("oauth2", ALICE);
}

#[tokio::test]
async fn a_repo_whose_stored_token_is_refused_is_reported_as_not_read_with_it() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.refuse("remote: HTTP Basic: Access denied");
    let settings = h.setup.store.lock().unwrap().settings().unwrap();

    let read = h
        .setup
        .workspaces
        .can_read(h.remote.project, &settings)
        .await;

    assert_eq!(read, RepoRead::NotByStoredToken("gitlab:alice".to_owned()));
    assert_eq!(h.refusals(), 1);
    assert_eq!(h.asked(), []);
}

pub(super) fn only_names(url: &str, calls: &[String]) {
    let urls: Vec<&str> = calls
        .iter()
        .flat_map(|args| args.split(' '))
        .filter(|arg| arg.starts_with("https://"))
        .collect();
    assert!(!urls.is_empty(), "{calls:#?}");
    assert!(urls.iter().all(|named| *named == url), "{calls:#?}");
}

#[tokio::test]
async fn every_call_is_given_the_address_without_the_user_name_in_it() {
    let repo = "https://alice@gitlab.com/acme/private";
    let h = hosted_at(repo, "gitlab.com", "oauth2", &[("gitlab:alice", ALICE)]);

    h.create("", "first").await.unwrap();
    let first = h.given("oauth2", ALICE);
    only_names(PRIVATE, &first);
    for call in ["--symref", "fetch "] {
        assert!(first.iter().any(|args| args.contains(call)), "{first:#?}");
    }

    h.setup.past_the_last_fetch();
    h.create("", "second").await.unwrap();
    let second = h.given("oauth2", ALICE);
    only_names(PRIVATE, &second);
    assert!(
        second.iter().any(|args| args.contains("--heads")),
        "{second:#?}"
    );

    h.remote.push("main", &[("README.md", "moved\n")]);
    h.round().await;
    only_names(PRIVATE, &h.given("oauth2", ALICE));
}

#[tokio::test]
async fn the_projects_url_picks_the_token_and_the_user_name() {
    let many = [
        ("gitlab:carol", "glpat-carol"),
        ("gitlab:alice", "glpat-alice"),
        ("gitlab:bob", "glpat-bob"),
        ("bitbucket:zed", "bb-zed"),
        ("bitbucket:team", "bb-team"),
        ("service:git.example.com", "svc-example"),
        ("service:localhost", "svc-local"),
    ];
    for (repo, host, user, token) in [
        (PRIVATE, "gitlab.com", "oauth2", "glpat-alice"),
        (
            "https://GitLab.COM/acme/private",
            "gitlab.com",
            "oauth2",
            "glpat-alice",
        ),
        (
            "https://bob@gitlab.com/acme/private",
            "gitlab.com",
            "oauth2",
            "glpat-bob",
        ),
        (
            "https://nobody@gitlab.com/acme/private",
            "gitlab.com",
            "oauth2",
            "glpat-alice",
        ),
        (
            "https://bitbucket.org/acme/private",
            "bitbucket.org",
            "x-bitbucket-api-token-auth",
            "bb-team",
        ),
        (
            "https://zed@bitbucket.org/acme/private",
            "bitbucket.org",
            "x-bitbucket-api-token-auth",
            "bb-zed",
        ),
        (
            "https://git.example.com/acme/private",
            "git.example.com",
            "oauth2",
            "svc-example",
        ),
        (
            "https://deploy@Git.Example.com/acme/private",
            "git.example.com",
            "deploy",
            "svc-example",
        ),
        (
            "https://localhost/acme/private",
            "localhost",
            "oauth2",
            "svc-local",
        ),
    ] {
        let h = hosted_at(repo, host, user, &many);
        h.create("main", "first").await.expect(repo);
        let asked = h.given(user, token);
        let named = format!("https://{host}/acme/private");
        assert!(
            asked
                .iter()
                .flat_map(|args| args.split(' '))
                .filter(|arg| arg.starts_with("https://"))
                .all(|arg| arg == named),
            "{repo}: {asked:#?}"
        );
        assert!(
            asked.iter().any(|args| args.contains(&named)),
            "{repo}: {asked:#?}"
        );
    }
}

#[tokio::test]
async fn a_url_no_token_serves_runs_git_with_the_same_arguments_as_with_no_token_stored() {
    let many = [
        ("gitlab:alice", ALICE),
        ("bitbucket:team", "bb-team"),
        ("service:git.example.com", "svc-example"),
    ];
    for repo in [
        "https://gitlab.com:8443/acme/private",
        "https://gitlab.com:443/acme/private",
        "https://alice:pw@gitlab.com/acme/private",
        "https://alice:@gitlab.com/acme/private",
        "http://gitlab.com/acme/private",
        "ssh://git@gitlab.com/acme/private",
        "git@gitlab.com:acme/private",
        "https://github.com/acme/private",
        "https://GitHub.com/acme/private",
        "https://sub.gitlab.com/acme/private",
        "https://gitlab.com.evil.example/acme/private",
        "https://example.com/acme/private",
    ] {
        let mut seen = Vec::new();
        for tokens in [&many[..], &[]] {
            let h = hosted_at(repo, "gitlab.com", "oauth2", tokens);
            h.create("", "first").await.expect(repo);
            h.remote.push("main", &[("README.md", "moved\n")]);
            h.round().await;
            let calls = h.setup.git_calls();
            assert!(calls.iter().all(|(token, ..)| !token), "{repo}: {calls:#?}");
            assert!(
                h.asked().iter().all(|call| call.user == NO_ASKPASS),
                "{repo}"
            );
            let data = h.setup.data.path().to_string_lossy().into_owned();
            let ids = |args: &str| {
                args.replace(&data, "")
                    .split_whitespace()
                    .filter(|word| !word.contains('/') || word.contains("://"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            seen.push(
                calls
                    .iter()
                    .filter(|(_, _, args, ..)| {
                        args.starts_with("fetch") || args.starts_with("ls-remote")
                    })
                    .map(|(_, _, args, ..)| ids(args))
                    .collect::<Vec<_>>(),
            );
        }
        assert!(!seen[0].is_empty(), "{repo}");
        assert_eq!(seen[0], seen[1], "{repo}");
    }
}

#[tokio::test]
async fn a_project_with_its_factory_on_is_never_given_a_host_token() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.setup.factory_on(h.remote.project, LOGIN);

    h.create("main", "first").await.unwrap();

    let asked = h.asked();
    assert!(!asked.is_empty());
    assert!(
        asked
            .iter()
            .all(|call| call.user.is_empty() && call.token.is_empty()),
        "{asked:#?}"
    );
}

#[tokio::test]
async fn a_host_token_goes_to_its_host_though_the_project_names_a_github_login() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    named(&h.setup, h.remote.project, LOGIN);

    h.create("main", "first").await.unwrap();

    h.given("oauth2", ALICE);
}

#[tokio::test]
async fn a_failure_with_a_stored_token_names_it_and_is_not_tried_again_without_it() {
    for said in [
        "fatal: Authentication failed for 'https://gitlab.com/acme/private/'",
        "remote: HTTP Basic: Access denied",
        "fatal: repository 'https://gitlab.com/acme/private/' not found",
    ] {
        let logs = Logged::everywhere();
        let h = hosted(&[("gitlab:alice", ALICE)]);
        h.refuse(said);

        let err = h.create("main", "run").await.unwrap_err().to_string();

        assert!(
            err.ends_with(&format!(
                "{said}\nFoundry used the stored token gitlab:alice."
            )),
            "{err}"
        );
        assert_eq!(h.refusals(), 1);
        assert_eq!(h.asked(), []);
        assert!(!err.contains(ALICE));
        assert!(!logs.text().contains(ALICE));
    }
}

#[tokio::test]
async fn a_background_fetch_refused_with_a_stored_token_logs_its_name() {
    let logs = Logged::everywhere();
    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.create("main", "first").await.unwrap();
    h.asked();
    h.refuse("remote: HTTP Basic: Access denied");

    h.round().await;

    assert!(
        logs.text()
            .contains("Foundry used the stored token gitlab:alice."),
        "{}",
        logs.text()
    );
    assert!(h.refusals() > 0);
    assert_eq!(h.asked(), []);
}

struct UnreadableSecrets;

impl crate::secrets::Secrets for UnreadableSecrets {
    fn get(&self, _name: &str) -> Result<Option<String>, SecretsError> {
        Err(self.names().unwrap_err())
    }

    fn set(&self, _name: &str, _value: &str) -> Result<(), SecretsError> {
        unreachable!()
    }

    fn update(&self, _name: &str, _edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
        unreachable!()
    }

    fn names(&self) -> Result<Vec<String>, SecretsError> {
        Err(SecretsError::Unreadable {
            path: "secrets".into(),
        })
    }
}

#[tokio::test]
async fn a_store_that_cannot_be_read_stops_the_fetch_instead_of_going_without_the_token() {
    for repo in [PRIVATE, "https://git.example.com/acme/private"] {
        let setup = Setup::with_git_log(Some(Arc::new(UnreadableSecrets)));
        let remote = setup.project(&[("README.md", "hello\n")]);
        move_repo(&setup, remote.project, repo);

        let err = setup
            .workspaces
            .create(remote.project, "main", "run")
            .await
            .unwrap_err();

        assert!(matches!(err, WorkspaceError::NoToken(_)), "{err:?}");
        assert!(!err.to_string().contains("GitHub"), "{err}");
        let asked = setup.git_calls();
        assert!(
            !asked.iter().any(|(_, _, args, ..)| args.contains("fetch ")),
            "{asked:#?}"
        );
    }
}

#[tokio::test]
async fn a_repo_is_not_blamed_when_the_stored_tokens_for_its_host_cannot_be_read() {
    let logs = Logged::everywhere();
    let setup = Setup::with_git_log(Some(Arc::new(UnreadableSecrets)));
    let remote = setup.project(&[("README.md", "hello\n")]);
    move_repo(&setup, remote.project, PRIVATE);
    let settings = setup.store.lock().unwrap().settings().unwrap();

    let read = setup.workspaces.can_read(remote.project, &settings).await;

    assert_eq!(format!("{read:?}"), "StoredTokensUnread(\"gitlab.com\")");
    assert!(
        logs.text()
            .contains("the tokens stored for gitlab.com could not be read"),
        "{}",
        logs.text()
    );
}

#[tokio::test]
async fn a_first_and_a_later_fetch_refused_with_a_stored_token_say_one_was_used() {
    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.refuse("remote: HTTP Basic: Access denied");
    let first = h.create("main", "first").await.unwrap_err();

    let h = hosted(&[("gitlab:alice", ALICE)]);
    h.create("main", "first").await.unwrap();
    h.setup.past_the_last_fetch();
    h.refuse("remote: HTTP Basic: Access denied");
    let later = h.create("main", "second").await.unwrap_err();

    for err in [first, later] {
        assert!(
            matches!(
                &err,
                WorkspaceError::GitWithStoredToken {
                    command: "fetch",
                    ..
                }
            ),
            "{err:?}"
        );
        assert!(err.to_string().starts_with("git fetch failed: "), "{err}");
    }
}
