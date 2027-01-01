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

fn before_git(setup: &Setup, header: &str) {
    let wrapper = setup.data.path().join("git-wrapper.sh");
    let script = std::fs::read_to_string(&wrapper).unwrap().replacen(
        "#!/bin/sh\n",
        &format!("#!/bin/sh\n{header}\n"),
        1,
    );
    std::fs::write(&wrapper, script).unwrap();
}

fn read_within(setup: &mut Setup, limit: Duration) {
    Arc::get_mut(&mut setup.workspaces.inner)
        .unwrap()
        .read_within = limit;
}

fn fetch_folders(setup: &Setup) -> Vec<PathBuf> {
    std::fs::read_dir(setup.data.path().join("fetches"))
        .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn a_repo_only_the_default_login_can_read_is_read_while_that_login_is_followed() {
    for on in [true, false] {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        default_login(&setup, on);
        let remote = setup.project(&[("README.md", "hello\n")]);
        before_git(
            &setup,
            "[ -n \"$FOUNDRY_GIT_TOKEN\" ] || { echo refused >&2; exit 128; }",
        );
        let read = setup
            .workspaces
            .can_read(&remote.bare.to_string_lossy())
            .await;
        assert_eq!(read, on);
        assert_eq!(fetch_folders(&setup), Vec::<PathBuf>::new());
    }
}

#[tokio::test]
async fn a_host_that_never_answers_git_is_given_up_on_at_the_limit() {
    let mut setup = Setup::with_git_log(None);
    read_within(&mut setup, Duration::from_millis(300));
    before_git(&setup, "sleep 60");
    let started = Instant::now();
    assert!(
        !setup
            .workspaces
            .can_read("https://github.com/o/silent")
            .await
    );
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[tokio::test]
async fn a_read_with_the_login_that_hits_the_limit_leaves_no_fetch_folder() {
    let mut setup = Setup::with_git_log(Some(secrets_with_token()));
    default_login(&setup, true);
    read_within(&mut setup, Duration::from_secs(3));
    let asked = setup.data.path().join("asked");
    before_git(
        &setup,
        &format!(
            "[ -n \"$FOUNDRY_GIT_TOKEN\" ] || exit 128\ntouch '{}'\nsleep 60",
            asked.display()
        ),
    );
    assert!(
        !setup
            .workspaces
            .can_read("https://github.com/o/silent")
            .await
    );
    assert!(asked.exists(), "the login was never tried");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fetch_folders(&setup).is_empty() {
        assert!(Instant::now() < deadline, "{:?}", fetch_folders(&setup));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_check_whose_caller_goes_away_leaves_no_fetch_folder() {
    let mut setup = Setup::with_git_log(Some(secrets_with_token()));
    default_login(&setup, true);
    read_within(&mut setup, Duration::from_secs(3));
    let asked = setup.data.path().join("asked");
    before_git(
        &setup,
        &format!(
            "[ -n \"$FOUNDRY_GIT_TOKEN\" ] || exit 128\ntouch '{}'\nsleep 60",
            asked.display()
        ),
    );
    {
        let check = setup.workspaces.can_read("https://github.com/o/silent");
        tokio::pin!(check);
        while !asked.exists() {
            tokio::select! {
                read = &mut check => panic!("answered {read} before the caller left"),
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fetch_folders(&setup).is_empty() {
        assert!(Instant::now() < deadline, "{:?}", fetch_folders(&setup));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
