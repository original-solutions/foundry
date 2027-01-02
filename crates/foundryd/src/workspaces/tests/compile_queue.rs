use foundry_proto::factory::RunEvent;

use super::*;

#[cfg(target_os = "linux")]
const NAMED: &str = "[build]\nrustc-wrapper = \"sccache\"\n";
const TELL: &str = "echo \"<$FOUNDRY_PLACE $FOUNDRY_PLACE_SINCE $FOUNDRY_PROJECT>\"";

async fn told(setup: &Setup, remote: &Remote, provision: Provision, run: Option<&str>) -> String {
    let id = setup
        .make(
            remote,
            "told",
            new_branch("main", "told"),
            provision,
            run.and_then(|run| tag(remote.project, run)),
        )
        .await
        .unwrap();
    let terminal = setup.setup_ended(id).await;
    setup.screen(terminal.id).await
}

fn says(screen: &str) -> Vec<String> {
    let (_, rest) = screen.rsplit_once('<').expect("the setup said its place");
    rest.split_once('>')
        .unwrap()
        .0
        .split(' ')
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn a_gates_commands_wait_as_a_gate_from_the_time_their_run_started() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let run = "owner__repo__7__1";
    setup
        .store
        .lock()
        .unwrap()
        .write_own_run_events(
            setup.me,
            vec![RunEvent {
                run: run.parse().unwrap(),
                generation: 1,
                ts: String::new(),
                ms: 1_234,
                event: "claimed".into(),
                data: serde_json::json!({}),
                cause: None,
            }],
        )
        .unwrap();
    let screen = told(&setup, &remote, commands(&[TELL], 30), Some(run)).await;
    assert_eq!(
        says(&screen),
        ["gate", "1234", &remote.project.to_string()],
        "{screen}"
    );
}

#[tokio::test]
async fn the_setup_of_a_workspace_waits_as_who_made_it() {
    let config = format!("factory:\n  provision:\n    - '{TELL}'\n");
    for (place, run) in [("person", None), ("other", Some("owner__repo__7__1"))] {
        let setup = Setup::new();
        let remote = setup.project(&[(".dw/config.yml", config.as_str())]);
        let screen = told(&setup, &remote, Provision::Own, run).await;
        let said = says(&screen);
        assert_eq!(said[0], place, "{screen}");
        assert!(said[1].parse::<u64>().unwrap() > 1_234, "{screen}");
        assert_eq!(said[2], remote.project.to_string(), "{screen}");
    }
}

#[tokio::test]
async fn the_setup_of_a_workspace_made_for_a_scheduled_session_waits_as_other_work() {
    let config = format!("factory:\n  provision:\n    - '{TELL}'\n");
    let setup = Setup::new();
    let remote = setup.project(&[(".dw/config.yml", config.as_str())]);
    let id = setup
        .workspaces
        .create_scheduled(remote.project, "main", "nightly")
        .await
        .unwrap();
    let terminal = setup.setup_ended(id).await;
    let screen = setup.screen(terminal.id).await;
    let said = says(&screen);
    assert_eq!(said[0], "other", "{screen}");
    assert_eq!(said[2], remote.project.to_string(), "{screen}");
}

async fn with_no_setup(setup: &Setup, remote: &Remote) -> (WorkspaceId, PathBuf) {
    let id = setup
        .make(
            remote,
            "plain",
            new_branch("main", "plain"),
            Provision::Own,
            None,
        )
        .await
        .unwrap();
    (id, setup.workspaces.worktree(id).await.unwrap())
}

#[tokio::test]
async fn a_shell_opens_when_its_workspaces_record_cannot_be_read() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (id, folder) = with_no_setup(&setup, &remote).await;
    let damaged = rusqlite::Connection::open(setup.data.path().join("foundry.db"))
        .unwrap()
        .execute(
            "UPDATE records SET record = '{}' WHERE kind = 'workspace'",
            [],
        )
        .unwrap();
    assert_eq!(damaged, 1);

    let env: HashMap<_, _> = setup
        .workspaces
        .shell_env(id, &folder)
        .await
        .into_iter()
        .collect();

    assert_eq!(env["FOUNDRY_PLACE"], "person");
    assert_eq!(env.get("FOUNDRY_PROJECT"), None);
}

#[cfg(target_os = "linux")]
mod wrapper {
    use super::*;

    const TELL_WRAPPER: &str = "printf %s \"$RUSTC_WRAPPER\" > wrapper.txt";

    fn with_the_copy() -> (Setup, TempDir) {
        let (setup, user) = (Setup::new(), TempDir::new().unwrap());
        setup
            .workspaces
            .set_inherited(&[("HOME", user.path().to_str().unwrap())]);
        let copy = crate::home::hold_copy(setup.data.path());
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(copy, "").unwrap();
        (setup, user)
    }

    async fn of_a_shell(setup: &Setup, remote: &Remote) -> Option<PathBuf> {
        let (id, folder) = with_no_setup(setup, remote).await;
        let env = setup.workspaces.shell_env(id, &folder).await;
        env.into_iter()
            .find(|(name, _)| name == "RUSTC_WRAPPER")
            .map(|(_, value)| value.into())
    }

    #[tokio::test]
    async fn a_shell_compiles_through_foundrys_copy() {
        let (setup, _user) = with_the_copy();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let copy = crate::home::hold_copy(setup.data.path());
        assert_eq!(of_a_shell(&setup, &remote).await, Some(copy));
    }

    #[tokio::test]
    async fn a_shell_keeps_the_wrapper_its_project_or_its_person_named() {
        let (setup, _user) = with_the_copy();
        let remote = setup.project(&[(".cargo/config.toml", NAMED)]);
        assert_eq!(of_a_shell(&setup, &remote).await, None, "the project");

        let (setup, user) = with_the_copy();
        let remote = setup.project(&[("README.md", "hello\n")]);
        std::fs::create_dir_all(user.path().join(".cargo")).unwrap();
        std::fs::write(user.path().join(".cargo/config.toml"), NAMED).unwrap();
        assert_eq!(of_a_shell(&setup, &remote).await, None, "the person");
    }

    async fn of_a_gates_command(path: &str, text: &str) -> (PathBuf, PathBuf) {
        let (setup, _user) = with_the_copy();
        let remote = setup.project(&[(path, text)]);
        let id = setup
            .make(
                &remote,
                "told",
                new_branch("main", "told"),
                commands(&[TELL_WRAPPER], 30),
                None,
            )
            .await
            .unwrap();
        let terminal = setup.setup_ended(id).await;
        assert_eq!(terminal.exit_code, Some(0), "{path}");
        let worktree = setup.workspaces.worktree(id).await.unwrap();
        let seen = std::fs::read(worktree.join("wrapper.txt")).unwrap();
        (
            String::from_utf8_lossy(&seen).into_owned().into(),
            crate::home::hold_copy(setup.data.path()),
        )
    }

    #[tokio::test]
    async fn a_gates_commands_compile_through_foundrys_copy_unless_one_is_named() {
        let (seen, copy) = of_a_gates_command("README.md", "hello\n").await;
        assert_eq!(seen, copy, "no wrapper is named");

        let (seen, copy) = of_a_gates_command(".cargo/config.toml", NAMED).await;
        assert_ne!(seen, copy, "the project names one");
    }
}
