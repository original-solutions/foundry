use super::*;
use crate::secrets::SecretsError;

pub(super) const LOGIN: &str = "rawphp";
const MACHINE: &str = "build-box";
pub(super) const REFUSED: &str =
    "GitHub refused the login rawphp on build-box. Sign in with GitHub again.";

pub(super) fn named(setup: &Setup, project: ProjectId, login: &str) {
    let mut store = setup.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings
        .projects
        .iter_mut()
        .find(|p| p.id == project)
        .unwrap()
        .login = Some(login.to_owned());
    settings.machines.retain(|m| m.id != setup.me);
    settings.machines.push(foundry_proto::settings::Machine {
        id: setup.me,
        name: MACHINE.into(),
        address: "127.0.0.1:1".into(),
        key: Default::default(),
    });
    assert!(store.apply_settings(settings).unwrap());
}

pub(super) fn signed_in() -> (Setup, Remote) {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    named(&setup, remote.project, LOGIN);
    (setup, remote)
}

fn reaches_the_remote(args: &str, remote: &Remote) -> bool {
    let words: Vec<&str> = args.split_whitespace().collect();
    let asks = words.contains(&"fetch") || words.contains(&"ls-remote");
    asks && (args.contains(&*remote.bare.to_string_lossy()) || words.contains(&"origin"))
}

pub(super) fn remote_calls(setup: &Setup, remote: &Remote, mark: usize) -> Vec<(bool, String)> {
    setup
        .git_calls()
        .into_iter()
        .skip(mark)
        .filter(|(_, _, args, _, _)| reaches_the_remote(args, remote))
        .map(|(token, _, args, _, _)| (token, args))
        .collect()
}

pub(super) fn all_carried(calls: &[(bool, String)]) {
    assert!(!calls.is_empty());
    assert!(calls.iter().all(|(token, _)| *token), "{calls:#?}");
}

pub(super) fn none_carried(calls: &[(bool, String)]) {
    assert!(!calls.is_empty());
    assert!(calls.iter().all(|(token, _)| !*token), "{calls:#?}");
}

pub(super) fn refuse_tokens(setup: &Setup, said: &str) {
    let log = setup.data.path().join("git-calls.log");
    let header = format!(
        "if [ -n \"$FOUNDRY_GIT_TOKEN\" ]; then\n\
         printf 'token\\t%s\\t\\t\\t%s\\n' \"$(pwd -P)\" \"$*\" >> '{}'\n\
         printf '%s\\n' \"{said}\" >&2\nexit 128\nfi",
        log.display()
    );
    wrap(setup, &header);
}

pub(super) fn wrap(setup: &Setup, header: &str) {
    let wrapper = setup.data.path().join("git-wrapper.sh");
    let script = std::fs::read_to_string(&wrapper).unwrap().replacen(
        "#!/bin/sh\n",
        &format!("#!/bin/sh\n{header}\n"),
        1,
    );
    std::fs::write(&wrapper, script).unwrap();
}

async fn round(setup: &Setup) {
    for task in setup.workspaces.inner.fetch_ahead_round().await {
        task.await.unwrap();
    }
}

#[tokio::test]
async fn the_first_download_uses_the_projects_login_with_the_factory_off() {
    let (setup, remote) = signed_in();

    setup.create(&remote, "main", "first").await;

    all_carried(&remote_calls(&setup, &remote, 0));
}

#[tokio::test]
async fn a_later_creates_fetch_uses_the_projects_login() {
    let (setup, remote) = signed_in();
    setup.create(&remote, "main", "first").await;
    setup.past_the_last_fetch();
    let mark = setup.git_calls().len();

    setup.create(&remote, "main", "second").await;

    all_carried(&remote_calls(&setup, &remote, mark));
}

#[tokio::test]
async fn the_default_branch_is_read_with_the_projects_login() {
    let (setup, remote) = signed_in();

    setup
        .workspaces
        .create(remote.project, "", "unnamed")
        .await
        .unwrap();

    let calls = remote_calls(&setup, &remote, 0);
    all_carried(&calls);
    assert!(
        calls.iter().any(|(_, args)| args.contains("--symref")),
        "{calls:#?}"
    );
}

#[tokio::test]
async fn the_background_fetch_uses_the_projects_login() {
    let (setup, remote) = signed_in();
    setup.create(&remote, "main", "first").await;
    remote.push("main", &[("README.md", "moved\n")]);
    let mark = setup.git_calls().len();

    round(&setup).await;

    all_carried(&remote_calls(&setup, &remote, mark));
}

#[tokio::test]
async fn a_missing_commit_is_fetched_with_the_projects_login() {
    let (setup, remote) = signed_in();
    setup.create(&remote, "main", "first").await;
    remote.push("main", &[("README.md", "moved\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let mark = setup.git_calls().len();

    setup
        .workspaces
        .inner
        .fetch_unless_held(remote.project, &sha)
        .await
        .unwrap();

    all_carried(&remote_calls(&setup, &remote, mark));
}

#[tokio::test]
async fn a_factory_that_is_on_keeps_its_own_logins() {
    let secrets = secrets_with_token();
    secrets
        .set("github:someone", "ghp_othertokenvalue0123456789abcd")
        .unwrap();
    let setup = Setup::with_git_log(Some(secrets));
    let remote = setup.project(&[("README.md", "hello\n")]);
    named(&setup, remote.project, "someone");
    setup.factory_on(remote.project, LOGIN);
    refuse_tokens(
        &setup,
        "fatal: Authentication failed for 'https://github.com/a/b/'",
    );

    let err = setup
        .workspaces
        .create(remote.project, "main", "run")
        .await
        .unwrap_err()
        .to_string();

    assert!(err.ends_with("'https://github.com/a/b/'"), "{err}");
}

#[tokio::test]
async fn a_project_without_a_usable_login_runs_git_as_before() {
    let mut seen = Vec::new();
    for login in [None, Some("nobody-here")] {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        if let Some(login) = login {
            named(&setup, remote.project, login);
        }
        setup
            .workspaces
            .create(remote.project, "", "first")
            .await
            .unwrap();
        remote.push("main", &[("README.md", "moved\n")]);
        let sha = setup.remote_at(&remote, "refs/heads/main");
        setup
            .workspaces
            .inner
            .fetch_unless_held(remote.project, &sha)
            .await
            .unwrap();
        none_carried(&remote_calls(&setup, &remote, 0));
        assert!(!setup.data.path().join("fetches").exists());
        round(&setup).await;
        none_carried(&remote_calls(&setup, &remote, 0));
        let commands: Vec<String> = setup
            .git_calls()
            .into_iter()
            .map(|(_, _, args, _, _)| args.split_whitespace().next().unwrap().to_owned())
            .collect();
        seen.push(commands);
    }
    assert_eq!(seen[0], seen[1]);
}

#[tokio::test]
async fn a_refused_token_says_so_and_is_not_tried_again_without_it() {
    for said in [
        "fatal: Authentication failed for 'https://github.com/a/b/'",
        "fatal: unable to access 'https://github.com/a/b/': The requested URL returned error: 403",
    ] {
        let logs = Logged::everywhere();
        let (setup, remote) = signed_in();
        refuse_tokens(&setup, said);

        let err = setup
            .workspaces
            .create(remote.project, "main", "run")
            .await
            .unwrap_err()
            .to_string();

        assert!(err.contains(said), "{err}");
        assert!(err.ends_with(REFUSED), "{err}");
        assert!(!err.contains(TOKEN));
        all_carried(&remote_calls(&setup, &remote, 0));
        assert!(!logs.text().contains(TOKEN));
    }
}

#[tokio::test]
async fn a_fetch_that_fails_for_another_reason_does_not_blame_the_login() {
    let (setup, remote) = signed_in();
    refuse_tokens(&setup, "fatal: Could not resolve host: github.com");

    let err = setup
        .workspaces
        .create(remote.project, "main", "run")
        .await
        .unwrap_err()
        .to_string();

    assert!(err.ends_with("Could not resolve host: github.com"), "{err}");
}

#[tokio::test]
async fn a_refused_background_fetch_and_missing_commit_say_so_too() {
    let logs = Logged::everywhere();
    let (setup, remote) = signed_in();
    setup.create(&remote, "main", "first").await;
    remote.push("main", &[("README.md", "moved\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    refuse_tokens(
        &setup,
        "fatal: Authentication failed for 'https://github.com/a/b/'",
    );
    let mark = setup.git_calls().len();

    let err = setup
        .workspaces
        .inner
        .fetch_unless_held(remote.project, &sha)
        .await
        .unwrap_err()
        .to_string();
    round(&setup).await;

    assert!(err.ends_with(REFUSED), "{err}");
    assert!(logs.text().contains(REFUSED), "{}", logs.text());
    all_carried(&remote_calls(&setup, &remote, mark));
}

struct UnreadableSecrets;

impl crate::secrets::Secrets for UnreadableSecrets {
    fn get(&self, _name: &str) -> Result<Option<String>, SecretsError> {
        Err(SecretsError::Unreadable {
            path: "secrets".into(),
        })
    }

    fn set(&self, _name: &str, _value: &str) -> Result<(), SecretsError> {
        unreachable!()
    }

    fn update(&self, _name: &str, _edit: crate::secrets::Edit<'_>) -> Result<(), SecretsError> {
        unreachable!()
    }
}

#[tokio::test]
async fn a_secrets_store_that_cannot_be_read_stops_the_fetch_instead_of_going_without_the_login() {
    let setup = Setup::with_git_log(Some(Arc::new(UnreadableSecrets)));
    let remote = setup.project(&[("README.md", "hello\n")]);
    named(&setup, remote.project, LOGIN);

    let created = setup.workspaces.create(remote.project, "main", "run").await;
    let downloaded = setup.workspaces.download(remote.project).await;

    assert!(
        matches!(created, Err(WorkspaceError::NoToken(NoToken::Store { .. }))),
        "{created:?}"
    );
    let refused = downloaded.unwrap_err();
    assert!(
        matches!(*refused, WorkspaceError::NoToken(NoToken::Store { .. })),
        "{refused:?}"
    );
    assert_eq!(remote_calls(&setup, &remote, 0), []);
}
