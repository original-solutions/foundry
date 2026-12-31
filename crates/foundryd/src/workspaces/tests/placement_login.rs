use super::*;
use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};

fn host_on(setup: &Setup, project: ProjectId, login: &str) {
    let mut store = setup.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings.project_host.insert(
        project,
        ProjectHost {
            on: true,
            paused: false,
            login: login.into(),
            options: HostOptions::Vims(VimsOptions::default()),
        },
    );
    assert!(store.apply_settings(settings).unwrap());
}

#[tokio::test]
async fn a_create_that_carries_a_login_fetches_with_its_token_while_the_factory_is_off() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    host_on(&setup, remote.project, "rawphp");
    setup
        .workspaces
        .create_as(
            remote.project,
            "gate",
            new_branch("main", "fac/3-1"),
            Provision::None,
            tag(remote.project, "run"),
            Some("rawphp".into()),
        )
        .await
        .unwrap();
    let calls = setup.git_calls();
    assert_eq!(
        calls.iter().filter(|(token, ..)| *token).count(),
        1,
        "{calls:#?}"
    );
}

#[tokio::test]
async fn a_carried_login_is_used_in_place_of_the_projects_logins() {
    let setup = Setup::with_secrets(Arc::new(MemorySecrets::default()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on_logins(remote.project, &["nobody", "placed"]);
    let err = setup
        .workspaces
        .create_as(
            remote.project,
            "gate",
            new_branch("main", "fac/3-1"),
            Provision::None,
            tag(remote.project, "run"),
            Some("placed".into()),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::NoToken(_)), "{err:?}");
    assert!(err.to_string().contains("placed"), "{err}");
    assert!(!err.to_string().contains("nobody"), "{err}");
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn a_carried_login_that_is_none_of_the_projects_logins_is_refused_and_no_token_is_read() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "nobody");
    host_on(&setup, remote.project, "hosted");
    let err = setup
        .workspaces
        .create_as(
            remote.project,
            "gate",
            new_branch("main", "fac/3-1"),
            Provision::None,
            tag(remote.project, "run"),
            Some("rawphp".into()),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::LoginRefused(_)), "{err:?}");
    let calls = setup.git_calls();
    assert!(!calls.iter().any(|(token, ..)| *token), "{calls:#?}");
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn a_carried_login_of_a_factory_or_host_that_is_off_is_refused_and_no_token_is_read() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on_logins(remote.project, &["placed"]);
    host_on(&setup, remote.project, "hosted");
    {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .project_factory
            .get_mut(&remote.project)
            .unwrap()
            .on = false;
        settings.project_host.get_mut(&remote.project).unwrap().on = false;
        assert!(store.apply_settings(settings).unwrap());
    }
    for login in ["placed", "hosted"] {
        let err = setup
            .workspaces
            .create_as(
                remote.project,
                "gate",
                new_branch("main", "fac/3-1"),
                Provision::None,
                tag(remote.project, "run"),
                Some(login.into()),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, WorkspaceError::LoginRefused(_)),
            "{login}: {err:?}"
        );
    }
    let calls = setup.git_calls();
    assert!(!calls.iter().any(|(token, ..)| *token), "{calls:#?}");
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn a_create_with_no_login_carried_fetches_as_it_did() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup
        .workspaces
        .create_as(
            remote.project,
            "gate",
            new_branch("main", "fac/3-1"),
            Provision::None,
            tag(remote.project, "run"),
            None,
        )
        .await
        .unwrap();
    let calls = setup.git_calls();
    assert!(!calls.iter().any(|(token, ..)| *token), "{calls:#?}");
}
