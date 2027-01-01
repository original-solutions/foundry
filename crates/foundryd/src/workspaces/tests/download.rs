use super::project_login::{
    LOGIN, REFUSED, all_carried, named, none_carried, refuse_tokens, remote_calls, signed_in, wrap,
};
use super::*;

fn downloads(setup: &Setup, remote: &Remote) -> usize {
    remote_calls(setup, remote, 0)
        .iter()
        .filter(|(_, args)| args.split_whitespace().any(|word| word == "fetch"))
        .count()
}

fn handle(setup: &Setup) -> Workspaces {
    Workspaces {
        inner: Arc::clone(&setup.workspaces.inner),
    }
}

struct Held {
    blocked: PathBuf,
    release: PathBuf,
}

impl Held {
    fn new(setup: &Setup) -> Self {
        let held = Self {
            blocked: setup.data.path().join("blocked"),
            release: setup.data.path().join("release"),
        };
        wrap(
            setup,
            &format!(
                "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in *\" fetch \"*\"+refs/heads/\"*) \
                 touch '{}'; while [ ! -e '{}' ]; do sleep 0.05; done;; esac;; esac",
                held.blocked.display(),
                held.release.display()
            ),
        );
        held
    }

    async fn reached(&self) {
        until(|| self.blocked.exists()).await;
    }

    fn let_go(&self) {
        std::fs::write(&self.release, "").unwrap();
    }
}

fn main_of(remote: &Remote) -> String {
    git(&remote.bare, &["rev-parse", "refs/heads/main"])
        .trim()
        .to_owned()
}

async fn until(done: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "it never happened");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn on_disk(setup: &Setup, remote: &Remote) -> bool {
    setup
        .clone_of(remote.project)
        .join("refs/remotes/origin/main")
        .exists()
}

#[tokio::test]
async fn a_download_fetches_the_project_with_its_login() {
    let (setup, remote) = signed_in();

    setup.workspaces.download(remote.project).await.unwrap();

    let clone = setup.clone_of(remote.project);
    assert_eq!(
        git(&clone, &["rev-parse", "refs/remotes/origin/main"]).trim(),
        main_of(&remote)
    );
    all_carried(&remote_calls(&setup, &remote, 0));
}

#[tokio::test]
async fn a_download_without_a_login_runs_git_as_the_machine_has_it() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);

    setup.workspaces.download(remote.project).await.unwrap();

    assert!(on_disk(&setup, &remote));
    none_carried(&remote_calls(&setup, &remote, 0));
}

#[tokio::test]
async fn a_project_already_here_is_answered_without_asking_the_remote() {
    let (setup, remote) = signed_in();
    setup.workspaces.download(remote.project).await.unwrap();
    setup.past_the_last_fetch();
    let mark = setup.git_calls().len();

    setup.workspaces.download(remote.project).await.unwrap();

    assert_eq!(remote_calls(&setup, &remote, mark), []);
}

#[tokio::test]
async fn a_project_whose_repo_moved_is_downloaded_from_the_new_one() {
    let (setup, remote) = signed_in();
    setup.workspaces.download(remote.project).await.unwrap();
    let other = setup.project(&[("README.md", "elsewhere\n")]);
    {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        let project = settings
            .projects
            .iter_mut()
            .find(|p| p.id == remote.project)
            .unwrap();
        project.repo = other.bare.to_string_lossy().into_owned();
        assert!(store.apply_settings(settings).unwrap());
    }

    setup.workspaces.download(remote.project).await.unwrap();

    let clone = setup.clone_of(remote.project);
    assert_eq!(
        git(&clone, &["rev-parse", "refs/remotes/origin/main"]).trim(),
        main_of(&other)
    );
}

#[tokio::test]
async fn two_calls_at_once_share_one_download_and_its_answer() {
    let (setup, remote) = signed_in();
    let held = Held::new(&setup);
    let call = || {
        let workspaces = handle(&setup);
        let project = remote.project;
        tokio::spawn(async move { workspaces.download(project).await })
    };

    let first = call();
    held.reached().await;
    let second = call();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!first.is_finished() && !second.is_finished());
    held.let_go();

    first.await.unwrap().unwrap();
    second.await.unwrap().unwrap();
    assert_eq!(downloads(&setup, &remote), 1);
}

#[tokio::test]
async fn two_calls_at_once_share_a_failure_and_a_later_call_tries_again() {
    let (setup, remote) = signed_in();
    let wrapper = setup.data.path().join("git-wrapper.sh");
    let working = std::fs::read(&wrapper).unwrap();
    refuse_tokens(
        &setup,
        "fatal: Authentication failed for 'https://github.com/a/b/'",
    );
    let logs = Logged::everywhere();

    let (first, second) = tokio::join!(
        setup.workspaces.download(remote.project),
        setup.workspaces.download(remote.project)
    );

    for failed in [first, second] {
        let said = failed.unwrap_err().to_string();
        assert!(said.ends_with(REFUSED), "{said}");
        assert!(!said.contains(TOKEN));
    }
    assert_eq!(downloads(&setup, &remote), 1);
    assert!(!logs.text().contains(TOKEN));

    std::fs::write(&wrapper, working).unwrap();
    setup.workspaces.download(remote.project).await.unwrap();
    assert!(on_disk(&setup, &remote));
}

#[tokio::test]
async fn a_caller_that_goes_away_does_not_stop_the_download() {
    let (setup, remote) = signed_in();
    let held = Held::new(&setup);
    let caller = tokio::spawn({
        let (workspaces, project) = (handle(&setup), remote.project);
        async move { workspaces.download(project).await }
    });
    held.reached().await;

    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    held.let_go();

    until(|| on_disk(&setup, &remote)).await;
}

#[tokio::test]
async fn a_create_during_a_download_waits_for_it_and_downloads_nothing() {
    let (setup, remote) = signed_in();
    let held = Held::new(&setup);
    let download = tokio::spawn({
        let (workspaces, project) = (handle(&setup), remote.project);
        async move { workspaces.download(project).await }
    });
    held.reached().await;
    let create = tokio::spawn({
        let (workspaces, project) = (handle(&setup), remote.project);
        async move { workspaces.create(project, "main", "first").await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!create.is_finished());
    held.let_go();

    download.await.unwrap().unwrap();
    let workspace = create.await.unwrap().unwrap();

    let worktree = setup.workspaces.worktree(workspace).await.unwrap();
    assert_eq!(
        git(&worktree, &["rev-parse", "HEAD"]).trim(),
        main_of(&remote)
    );
    assert_eq!(downloads(&setup, &remote), 1);
}

#[tokio::test]
async fn a_project_nobody_added_is_not_downloaded() {
    let (setup, remote) = signed_in();
    named(&setup, remote.project, LOGIN);

    let err = setup
        .workspaces
        .download(ProjectId::random())
        .await
        .unwrap_err();

    assert!(matches!(*err, WorkspaceError::UnknownProject(_)), "{err}");
}
