use foundry_proto::factory::RunId;
use foundryd::factory::gate;
use foundryd::factory::worker::{CreateWorkspace, RulingStart, Target, Worker as _};
use foundryd::workspaces::{Checkout, FactoryTag, Setup};

use super::{Harness, LOGIN, Options, REPO, TOKEN, WAIT, git, isolated, live};
use crate::until;

const ISSUE: u64 = 41;
const ATTEMPT: u32 = 1;

async fn a_ruling_start_is_accepted_on(machine: usize) {
    let h = Harness::start(Options::default()).await;
    let base = git(&h.work, &["rev-parse", "HEAD"]);
    let head = h.push_to("main", "feature.txt", "faster widgets\n");
    let settings = h.fleet.daemons[0].settings();
    let project = settings.projects[0].id;
    let effort = settings.factory.clone().unwrap().effort;
    let run = RunId::new(REPO, ISSUE, ATTEMPT).unwrap();
    let on = h.fleet.daemons[machine].id;
    let request = CreateWorkspace {
        project,
        name: gate::arbiter_name(&run, 1),
        checkout: Checkout::Commit { sha: head.clone() },
        setup: Setup::None,
        tag: FactoryTag {
            project,
            run: run.to_string(),
        },
        turn_mode: Default::default(),
        login: Some(LOGIN.into()),
    };
    let start = RulingStart {
        project,
        effort,
        token: TOKEN.into(),
        login: LOGIN.into(),
        repo: REPO.into(),
        pull_request: 7,
        issue_body: "Make the widgets faster.".into(),
        title: "Make the widgets faster".into(),
        pull_request_body: "The widgets are faster.".into(),
        findings: vec![
            [
                "f1",
                "major",
                "feature.txt:1",
                "The widgets are not fast enough",
                "Make them faster",
            ]
            .join(" | "),
        ],
        message: "f1 is wrong: the widgets are fast enough.".into(),
        base,
        head,
        run: format!("{ISSUE}-{ATTEMPT}-a1"),
        unseen_commits: None,
    };
    let worker = h.worker(0);
    let workspace = tokio::task::spawn_blocking(move || {
        let workspace = worker
            .create(Target::Machine(on), request)
            .expect("the worker makes the ruling's workspace");
        assert_eq!(worker.start_arbiter(workspace, start), Ok(()));
        workspace
    })
    .await
    .unwrap();
    until(WAIT, "a live ruling session in the workspace", || {
        h.sessions_in(workspace)
            .iter()
            .any(|session| session.owner == on && live(session))
    })
    .await;
}

#[test]
fn a_ruling_start_carried_to_another_machine_is_accepted_and_starts_the_ruling_session() {
    isolated(
        module_path!(),
        "a_ruling_start_carried_to_another_machine_is_accepted_and_starts_the_ruling_session",
        || a_ruling_start_is_accepted_on(1),
    );
}

#[test]
fn a_ruling_start_on_the_coordinator_itself_is_accepted_and_starts_the_ruling_session() {
    isolated(
        module_path!(),
        "a_ruling_start_on_the_coordinator_itself_is_accepted_and_starts_the_ruling_session",
        || a_ruling_start_is_accepted_on(0),
    );
}
