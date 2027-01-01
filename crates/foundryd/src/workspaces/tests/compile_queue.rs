use foundry_proto::factory::RunEvent;

use super::*;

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
