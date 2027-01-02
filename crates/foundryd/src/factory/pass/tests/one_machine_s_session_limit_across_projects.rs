use super::*;
use crate::factory::github::{Commenting, write};

struct Meanwhile<'a> {
    hub: Arc<Hub>,
    then: Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
}

impl crate::factory::github::Gh for Meanwhile<'_> {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        self.hub.gh(args)
    }

    fn label_writes(&self, repo: &str) -> u64 {
        crate::factory::github::Gh::label_writes(&*self.hub, repo)
    }
}

impl Commenting for Meanwhile<'_> {
    fn hide(&self, text: &str) -> String {
        text.to_owned()
    }

    fn post_claim(
        &self,
        repo: &str,
        issue: IssueKey,
        run: &RunId,
        target: &Target,
        mode: foundry_proto::factory::TurnMode,
    ) -> Result<(), TrackerError> {
        let then = self.then.lock().unwrap().take();
        if let Some(then) = then {
            then();
        }
        write::post_claim(self, repo, issue, run, target, mode)
    }
}

fn pass_over(rig: &mut Rig, tracker: &dyn Commenting) -> PassReport {
    let world = World {
        director: "",
        project: &rig.project,
        lease: &rig.lease,
        guard: rig.guard.as_ref(),
        tracker,
        worker: &rig.worker,
        view: &rig.view,
        ledger: &rig.ledger,
        store: &rig.store,
        me: me(),
        sending: &rig.sending,
        shared: &rig.shared,
        book: &rig.book,
        clock: &*rig.clock,
        pool: &rig.pool,
        zone: &rig.zone,
        credential: rig.credential.clone(),
        app_to_install: rig.app_to_install.clone(),
        app_lacks_actions: rig.app_lacks_actions,
    };
    run(&world, &mut rig.memo)
}

fn two_projects(sessions: u32) -> (Rig, Rig) {
    let mut x = Rig::new();
    x.shared.limits.insert(builder_machine(), limits(sessions));
    x.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    let mut y = Rig::new();
    y.project.id = other_project();
    y.shared = x.shared.clone();
    y.book = x.book.clone();
    (x, y)
}

pub(super) fn builder_at(version: u64, sessions: u32, ready: bool) -> StoreView {
    builder_of(version, sessions, ready).build()
}

fn builder_of(
    version: u64,
    sessions: u32,
    ready: bool,
) -> crate::factory::worker::FleetViewBuilder {
    let mut view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), sessions).at(version))
        .held(builder_machine(), builder_held());
    if ready {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x77));
        let terminal = TerminalId(uuid::Uuid::from_u128(0x78));
        view = view
            .workspace(
                workspace_record(builder_machine(), workspace, "fac/5-1")
                    .with(|w| w.setup = Some(terminal)),
            )
            .terminal(Record {
                owner: builder_machine(),
                version: 1,
                deleted: false,
                body: foundry_proto::record::Terminal {
                    id: terminal,
                    workspace,
                    state: foundry_proto::state::TerminalState::Exited,
                    exit_code: Some(0),
                },
            });
    }
    view
}

pub(super) fn session_5() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x79))
}

pub(super) fn builder_showing(version: u64, sessions: u32, session_at: u64) -> StoreView {
    builder_of(version, sessions, false)
        .session(
            session_record(
                builder_machine(),
                session_5(),
                WorkspaceId(uuid::Uuid::from_u128(0x77)),
                SessionState::Working,
            )
            .at(session_at),
        )
        .build()
}

fn no_machine(report: &PassReport, issue: u64) -> String {
    let reason = waiting_reason(report, issue).unwrap_or_default();
    assert!(
        reason.starts_with("no machine can take it now"),
        "{reason}: {report:?}"
    );
    reason
}

#[test]
fn two_projects_passes_at_once_place_one_run_on_a_machine_with_one_session_free() {
    let (mut x, mut y) = two_projects(1);
    x.hub.ready(5);
    y.hub.ready(7);
    let mut theirs = None;
    let tracker = Meanwhile {
        hub: x.hub.clone(),
        then: Mutex::new(Some(Box::new(|| theirs = Some(y.pass())))),
    };
    let ours = pass_over(&mut x, &tracker);
    drop(tracker);
    let theirs = theirs.expect("the other project's pass ran during the claim");
    assert_eq!(ours.failed, None, "{ours:?}");
    assert_eq!(x.claimed_issues(), vec![5], "{ours:?}");
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

struct FailsOncePicked {
    hub: Arc<Hub>,
    book: Arc<Book>,
    panics: bool,
}

impl crate::factory::github::Gh for FailsOncePicked {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        let picked = self
            .book
            .lock()
            .holds
            .get(&project_id())
            .is_some_and(|holds| !holds.is_empty());
        if !picked {
            return self.hub.gh(args);
        }
        assert!(
            !self.panics,
            "the test's tracker panics once a machine is picked"
        );
        Err(TrackerError::Timeout {
            command: "the test's tracker".into(),
            seconds: 1,
        })
    }

    fn label_writes(&self, repo: &str) -> u64 {
        crate::factory::github::Gh::label_writes(&*self.hub, repo)
    }
}

impl Commenting for FailsOncePicked {
    fn hide(&self, text: &str) -> String {
        text.to_owned()
    }
}

fn a_pass_that_ends_after_its_claim_picked(panics: bool) {
    let (mut x, mut y) = two_projects(1);
    x.view = builder_at(1, 0, false);
    y.view = builder_at(1, 0, false);
    x.hub.ready(5);
    y.hub.ready(7);
    let tracker = FailsOncePicked {
        hub: x.hub.clone(),
        book: x.book.clone(),
        panics,
    };
    let ours = pass_over(&mut x, &tracker);
    assert!(ours.failed.is_some(), "{ours:?}");
    assert!(
        x.ledger
            .read(&RunId::new(REPO, 5, 1).unwrap())
            .is_ok_and(|events| events.iter().all(|e| e.event != "claimed")),
        "the claim recorded no run: {ours:?}"
    );
    let theirs = y.pass();
    assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_pass_that_fails_after_its_claim_picked_a_machine_leaves_it_free() {
    a_pass_that_ends_after_its_claim_picked(false);
}

#[test]
fn a_pass_that_panics_after_its_claim_picked_a_machine_leaves_it_free() {
    a_pass_that_ends_after_its_claim_picked(true);
}

fn claimed_on_a_machine_long_gone(x: &Rig) -> (RunId, StoreView) {
    let gone = MachineId(uuid::Uuid::from_u128(0x7a1));
    let run = RunId::new(REPO, 5, 1).unwrap();
    let cause = Cause::new(CauseStep::Start, "test");
    let step = |step: &str| Event::StepChanged { step: step.into() };
    for event in [
        step(&format!("approved {LABELED_AT}")),
        Event::Claimed {
            machine: gone.to_string(),
            github_user: LOGIN.into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        step("launch-model opus"),
        step("workspace-requested fac/5-1"),
    ] {
        x.ledger.write(&run, &event, &cause).unwrap();
    }
    x.hub.issue(5, &["factory:triage"]);
    x.hub.edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    let view = builder_of(1, 0, false)
        .unreachable(gone, Duration::from_secs(15 * 60))
        .build();
    (run, view)
}

#[test]
fn a_claim_moved_to_the_builder_holds_it_against_another_project_s_pass() {
    let (mut x, mut y) = two_projects(1);
    let (run, view) = claimed_on_a_machine_long_gone(&x);
    x.view = view.clone();
    let ours = x.pass();
    assert!(
        x.ledger.read(&run).unwrap().iter().any(|event| {
            event.data["step"]
                .as_str()
                .is_some_and(|step| step.starts_with("claim-moved "))
        }),
        "the claim moved: {ours:?}"
    );
    y.view = view.clone();
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
    let restarted = Arc::new(Book::default());
    seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
    let (_, mut after) = two_projects(1);
    after.book = restarted;
    after.view = view;
    after.hub.ready(7);
    let theirs = after.pass();
    assert!(after.claimed_issues().is_empty(), "{theirs:?}");
}

fn placements_after(steps: &[String]) -> (usize, bool, Option<(MachineId, bool)>) {
    let (x, _) = two_projects(1);
    let (run, _) = claimed_on_a_machine_long_gone(&x);
    let cause = Cause::new(CauseStep::Forward, "test");
    for step in steps {
        x.ledger
            .write(&run, &Event::StepChanged { step: step.clone() }, &cause)
            .unwrap();
    }
    placements(&x.ledger.read(&run).unwrap())
}

#[test]
fn the_newest_placement_decides_the_machine_and_a_given_up_one_names_none() {
    let gone = MachineId(uuid::Uuid::from_u128(0x7a1));
    let b = builder_machine();
    assert_eq!(placements_after(&[]), (1, false, Some((gone, true))));
    assert_eq!(
        placements_after(&[format!("claim-moved {b}")]),
        (2, false, Some((b, true)))
    );
    assert_eq!(
        placements_after(&[
            format!("claim-moved {b}"),
            format!("claim-moved-given-up {b}"),
        ]),
        (2, true, None)
    );
    assert_eq!(
        placements_after(&[
            format!("resume-machine 1 {b}"),
            format!("resume-machine-given-up 1 {b}"),
        ]),
        (2, true, None)
    );
    assert_eq!(
        placements_after(&[
            format!("feedback-machine 1 {b}"),
            format!("feedback-machine-given-up 1 {b}"),
            format!("feedback-machine 1 {gone}"),
        ]),
        (3, false, Some((gone, false)))
    );
}

#[test]
fn a_claim_placed_before_a_restart_holds_its_machine_once_the_book_is_seeded() {
    let (mut x, _) = two_projects(1);
    x.view = builder_at(1, 0, false);
    x.hub.ready(5);
    let ours = x.pass();
    assert_eq!(x.claimed_issues(), vec![5], "{ours:?}");
    let restarted = Arc::new(Book::default());
    seed(&restarted, &x.ledger, project_id(), REPO, LOGIN).unwrap();
    let (_, mut y) = two_projects(1);
    y.book = restarted;
    y.view = builder_at(1, 0, false);
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

#[test]
fn a_run_whose_session_started_holds_its_machine_until_its_samples_show_the_session() {
    let (mut x, mut y) = two_projects(1);
    x.view = builder_at(3, 0, true);
    y.view = builder_at(3, 0, false);
    x.hub.ready(5);
    let report = x.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
        "{report:?}"
    );
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

#[test]
fn a_run_whose_session_the_samples_show_is_not_counted_twice() {
    let (mut x, mut y) = two_projects(2);
    x.worker.inner.on_start_session(Ok(session_5()));
    x.view = builder_at(3, 0, true);
    x.hub.ready(5);
    let report = x.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
        "{report:?}"
    );
    for version in [4, 5] {
        x.view = builder_at(version, 1, true);
        let report = x.pass();
        assert_eq!(report.failed, None, "{report:?}");
    }
    y.view = builder_showing(6, 1, 4);
    y.hub.ready(7);
    let theirs = y.pass();
    assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn the_first_sample_after_the_session_started_counts_it_without_this_project_s_next_pass() {
    let (mut x, mut y) = two_projects(2);
    x.worker.inner.on_start_session(Ok(session_5()));
    x.view = builder_at(3, 0, true);
    x.hub.ready(5);
    let report = x.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
        "{report:?}"
    );
    y.view = builder_showing(5, 1, 4);
    y.hub.ready(7);
    let theirs = y.pass();
    assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_sample_written_before_the_session_s_record_does_not_end_its_hold() {
    let (mut x, mut y) = two_projects(1);
    x.worker.inner.on_start_session(Ok(session_5()));
    x.view = builder_at(3, 0, true);
    x.hub.ready(5);
    let report = x.pass();
    assert!(
        report
            .runs
            .iter()
            .any(|(run, said)| run.issue() == 5 && said.contains("session started")),
        "{report:?}"
    );
    y.view = builder_showing(4, 0, 5);
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

fn builder_with_an_earlier_session(version: u64, sessions: u32, state: SessionState) -> StoreView {
    let earlier = SessionId(uuid::Uuid::from_u128(0x7b));
    builder_of(version, sessions, false)
        .session(
            session_record(
                builder_machine(),
                earlier,
                WorkspaceId(uuid::Uuid::from_u128(0x77)),
                SessionState::Finished,
            )
            .at(2),
        )
        .turn(SessionTurn {
            session: earlier,
            workspace: WorkspaceId(uuid::Uuid::from_u128(0x77)),
            project: project_id(),
            turn: 1,
            prompts: 1,
            question: false,
        })
        .session(
            session_record(
                builder_machine(),
                session_5(),
                WorkspaceId(uuid::Uuid::from_u128(0x77)),
                state,
            )
            .at(5),
        )
        .build()
}

#[test]
fn a_session_another_session_of_its_workspace_hides_still_holds_its_machine() {
    let (mut x, mut y) = two_projects(1);
    x.worker.inner.on_start_session(Ok(session_5()));
    x.view = builder_at(3, 0, true);
    x.hub.ready(5);
    x.pass();
    y.view = builder_with_an_earlier_session(4, 0, SessionState::Working);
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

#[test]
fn a_session_that_ended_while_another_hid_it_lets_its_machine_go() {
    let (mut x, mut y) = two_projects(1);
    x.worker.inner.on_start_session(Ok(session_5()));
    x.view = builder_at(3, 0, true);
    x.hub.ready(5);
    x.pass();
    y.view = builder_with_an_earlier_session(6, 0, SessionState::Failed);
    y.hub.ready(7);
    let theirs = y.pass();
    assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_session_another_machine_runs_lets_the_picked_machine_go() {
    let (mut x, mut y) = two_projects(1);
    x.worker.inner.on_start_session(Ok(session_5()));
    x.view = builder_at(3, 0, true);
    x.hub.ready(5);
    x.pass();
    y.view = builder_of(3, 0, false)
        .session(
            session_record(
                me(),
                session_5(),
                WorkspaceId(uuid::Uuid::from_u128(0x77)),
                SessionState::Working,
            )
            .at(9),
        )
        .build();
    y.hub.ready(7);
    let theirs = y.pass();
    assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
}

#[test]
fn a_session_start_that_never_reached_the_machine_keeps_its_hold() {
    let (mut x, mut y) = two_projects(1);
    x.worker
        .inner
        .on_start_session(Err(crate::factory::worker::WorkerError::Unreachable(
            "cut off".into(),
        )));
    x.view = builder_at(3, 0, true);
    x.hub.ready(5);
    let report = x.pass();
    assert_eq!(x.claimed_issues(), vec![5], "{report:?}");
    y.view = builder_at(4, 0, false);
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

#[test]
fn a_started_session_is_still_counted_after_this_project_s_next_pass_at_the_same_sample() {
    let (mut x, mut y) = two_projects(1);
    x.view = builder_at(3, 0, true);
    y.view = builder_at(3, 0, false);
    x.hub.ready(5);
    x.pass();
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    y.hub.ready(7);
    let theirs = y.pass();
    assert!(y.claimed_issues().is_empty(), "{theirs:?}");
    let reason = no_machine(&theirs, 7);
    assert!(
        reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

#[test]
fn a_skipped_claim_holds_no_machine() {
    let (mut x, _) = two_projects(1);
    x.hub.ready(5);
    x.hub
        .edit(5, |issue| issue.assignees = vec!["someone".into()]);
    x.hub.ready(6);
    let report = x.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(x.claimed_issues(), vec![6], "{report:?}");
}

#[test]
fn a_run_given_up_before_its_session_started_holds_no_machine() {
    let (mut x, mut y) = two_projects(1);
    x.hub.ready(5);
    x.pass();
    assert_eq!(x.claimed_issues(), vec![5]);
    let run = RunId::new(REPO, 5, 1).unwrap();
    x.ledger
        .write(
            &run,
            &Event::StateChanged {
                from: State::Triage,
                to: State::Stuck,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    x.pass();
    y.hub.ready(7);
    let theirs = y.pass();
    assert_eq!(y.claimed_issues(), vec![7], "{theirs:?}");
}
