use super::*;
use crate::coordinator::numbered;
use foundry_proto::factory::{Priority, ProjectDefaults};
use foundry_proto::settings::{Edit, Project, SharedSettings};

const PRIVATE: &str = "https://github.com/o/private";
const LOGIN_ONLY: &str = "[ -n \"$FOUNDRY_GIT_TOKEN\" ] && exit 0; exit 128";
const GIT_ONLY: &str = "[ -n \"$FOUNDRY_GIT_TOKEN\" ] && exit 128; exit 0";

fn added(setup: &Setup, repo: &str, on: bool) -> (ProjectId, SharedSettings) {
    added_with(setup, repo, on, None)
}

fn added_with(
    setup: &Setup,
    repo: &str,
    on: bool,
    login: Option<&str>,
) -> (ProjectId, SharedSettings) {
    let mut settings = setup.store.lock().unwrap().settings().unwrap();
    settings.factory.get_or_insert_default().project_defaults = Some(ProjectDefaults {
        login: "rawphp".into(),
        on,
        priority: Priority::Normal,
    });
    let id = ProjectId::random();
    let project = Project {
        id,
        name: "added".into(),
        repo: repo.into(),
        login: login.map(str::to_owned),
    };
    let next = numbered(&settings, &Edit::SetProject { project }, setup.me);
    (id, next)
}

async fn read(setup: &Setup, repo: &str, on: bool) -> RepoRead {
    let (id, settings) = added(setup, repo, on);
    setup.workspaces.can_read(id, &settings).await
}

fn with_git_that(script: &str, secrets: Arc<dyn Secrets>) -> Setup {
    let setup = Setup::with_git_log(Some(secrets));
    let wrapper = setup.data.path().join("git-wrapper.sh");
    let logs = std::fs::read_to_string(&wrapper).unwrap();
    let (logs, _) = logs.split_once("exec ").unwrap();
    std::fs::write(&wrapper, format!("{logs}{script}\n")).unwrap();
    setup
}

fn reads_with_token(setup: &Setup) -> Vec<bool> {
    setup
        .git_calls()
        .iter()
        .filter(|(_, _, args, ..)| args.contains("ls-remote"))
        .map(|(token, ..)| *token)
        .collect()
}

fn by_login() -> RepoRead {
    RepoRead::NotByLogin("rawphp".into())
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

async fn until_no_fetch_folder(setup: &Setup) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !fetch_folders(setup).is_empty() {
        assert!(Instant::now() < deadline, "{:?}", fetch_folders(setup));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_repo_not_on_github_is_read_by_the_machines_own_git_whatever_the_defaults() {
    for on in [true, false] {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        let there = remote.bare.to_string_lossy().into_owned();
        let gone = setup.data.path().join("typo.git");
        assert_eq!(read(&setup, &there, on).await, RepoRead::Read);
        assert_eq!(
            read(&setup, &gone.to_string_lossy(), on).await,
            RepoRead::NotByGit
        );
        assert_eq!(reads_with_token(&setup), [false, false]);
    }
}

#[tokio::test]
async fn a_github_repo_is_read_by_the_default_login_alone_while_new_projects_follow_it() {
    for (script, answer) in [
        (LOGIN_ONLY, RepoRead::Read),
        (GIT_ONLY, by_login()),
        ("exit 128", by_login()),
    ] {
        let setup = with_git_that(script, secrets_with_token());
        assert_eq!(read(&setup, PRIVATE, true).await, answer, "{script}");
        assert_eq!(reads_with_token(&setup), [true], "{script}");
        assert_eq!(fetch_folders(&setup), Vec::<PathBuf>::new());
    }
}

#[tokio::test]
async fn a_github_repo_is_read_by_the_machines_own_git_alone_while_the_defaults_are_off() {
    for (script, answer) in [(GIT_ONLY, RepoRead::Read), (LOGIN_ONLY, RepoRead::NotByGit)] {
        let setup = with_git_that(script, secrets_with_token());
        assert_eq!(read(&setup, PRIVATE, false).await, answer, "{script}");
        assert_eq!(reads_with_token(&setup), [false], "{script}");
    }
}

#[tokio::test]
async fn a_default_login_this_machine_holds_no_token_for_reads_nothing() {
    let setup = with_git_that("exit 0", Arc::new(MemorySecrets::default()));
    assert_eq!(read(&setup, PRIVATE, true).await, by_login());
    assert_eq!(reads_with_token(&setup), Vec::<bool>::new());
}

#[tokio::test]
async fn a_host_that_never_answers_git_is_given_up_on_at_the_limit() {
    let mut setup = with_git_that("sleep 60", secrets_with_token());
    read_within(&mut setup, Duration::from_millis(300));
    let started = Instant::now();
    assert_eq!(read(&setup, PRIVATE, false).await, RepoRead::NotByGit);
    assert!(started.elapsed() < Duration::from_secs(30));
}

#[tokio::test]
async fn a_read_with_the_login_that_hits_the_limit_leaves_no_fetch_folder() {
    let mut setup = with_git_that("sleep 60", secrets_with_token());
    read_within(&mut setup, Duration::from_secs(3));
    assert_eq!(read(&setup, PRIVATE, true).await, by_login());
    assert_eq!(reads_with_token(&setup), [true], "the login was not tried");
    until_no_fetch_folder(&setup).await;
}

#[tokio::test]
async fn a_check_whose_caller_goes_away_leaves_no_fetch_folder() {
    let mut setup = with_git_that("sleep 60", secrets_with_token());
    read_within(&mut setup, Duration::from_secs(3));
    {
        let check = read(&setup, PRIVATE, true);
        tokio::pin!(check);
        let log = setup.data.path().join("git-calls.log");
        while !log.exists() {
            tokio::select! {
                read = &mut check => panic!("answered {read:?} before the caller left"),
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    }
    assert_eq!(fetch_folders(&setup).len(), 1);
    until_no_fetch_folder(&setup).await;
}

#[tokio::test]
async fn the_sweep_at_the_start_removes_what_a_stopped_daemons_check_left_and_no_other_fetch() {
    let setup = Setup::new();
    let fetches = setup.data.path().join("fetches");
    let project = fetches.join(format!("{}.git", ProjectId::random()));
    let left = [
        fetches.join("check-1.git"),
        fetches.join("check-2.partial"),
        project.clone(),
    ];
    for folder in left {
        std::fs::create_dir_all(folder.join("objects")).unwrap();
    }
    setup.workspaces.sweep().await.unwrap();
    assert_eq!(fetch_folders(&setup), [project]);
}

mod project_login {
    use super::*;

    async fn read_as(setup: &Setup, on: bool, login: &str) -> RepoRead {
        let (id, settings) = added_with(setup, PRIVATE, on, Some(login));
        setup.workspaces.can_read(id, &settings).await
    }

    fn alice_signed_in() -> Arc<dyn Secrets> {
        let secrets = secrets_with_token();
        secrets.set("github:alice", TOKEN).unwrap();
        secrets
    }

    #[tokio::test]
    async fn a_repo_added_with_a_login_is_read_with_its_token_alone() {
        for (script, answer) in [
            (LOGIN_ONLY, RepoRead::Read),
            (GIT_ONLY, RepoRead::NotByLogin("alice".into())),
        ] {
            let setup = with_git_that(script, alice_signed_in());
            assert_eq!(read_as(&setup, false, "alice").await, answer, "{script}");
            assert_eq!(reads_with_token(&setup), [true], "{script}");
            assert_eq!(fetch_folders(&setup), Vec::<PathBuf>::new());
        }
    }

    #[tokio::test]
    async fn a_login_this_machine_holds_no_token_for_leaves_the_read_to_its_own_git() {
        for (script, answer) in [(GIT_ONLY, RepoRead::Read), ("exit 128", RepoRead::NotByGit)] {
            let setup = with_git_that(script, secrets_with_token());
            assert_eq!(read_as(&setup, false, "alice").await, answer, "{script}");
            assert_eq!(reads_with_token(&setup), [false], "{script}");
        }
    }

    #[tokio::test]
    async fn a_factory_the_defaults_turn_on_reads_with_its_own_login() {
        let setup = with_git_that("exit 128", alice_signed_in());
        assert_eq!(read_as(&setup, true, "alice").await, by_login());
    }
}
