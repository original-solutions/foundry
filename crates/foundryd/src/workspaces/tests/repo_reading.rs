use super::*;
use foundry_proto::factory::{Priority, ProjectDefaults};

fn default_login(setup: &Setup, on: bool) {
    let mut store = setup.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings.factory.get_or_insert_default().project_defaults = Some(ProjectDefaults {
        login: "rawphp".into(),
        on,
        priority: Priority::Normal,
    });
    assert!(store.apply_settings(settings).unwrap());
}

#[tokio::test]
async fn a_repo_git_reads_is_read_without_a_token() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    default_login(&setup, true);
    let remote = setup.project(&[("README.md", "hello\n")]);
    assert!(
        setup
            .workspaces
            .can_read(&remote.bare.to_string_lossy())
            .await
    );
    let calls = setup.git_calls();
    assert!(calls.iter().all(|(token, ..)| !token), "{calls:#?}");
}

#[tokio::test]
async fn a_repo_that_is_not_there_is_not_read() {
    let setup = Setup::new();
    let gone = setup.data.path().join("typo.git");
    assert!(!setup.workspaces.can_read(&gone.to_string_lossy()).await);
}

#[tokio::test]
async fn a_repo_git_cannot_read_is_tried_with_the_login_a_new_project_follows() {
    for (on, tried) in [(true, 1), (false, 0)] {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        default_login(&setup, on);
        let gone = setup.data.path().join("private.git");
        assert!(!setup.workspaces.can_read(&gone.to_string_lossy()).await);
        let calls = setup.git_calls();
        let with_token = calls
            .iter()
            .filter(|(token, _, args, ..)| *token && args.contains("ls-remote"))
            .count();
        assert_eq!(with_token, tried, "{calls:#?}");
    }
}
