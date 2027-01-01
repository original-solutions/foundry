use super::a_claim_placed_away_from_its_archived_workspace::steps_of;
use super::a_host_project_s_resume::interrupted_with_its_resume_owed;
use super::book::Queueing;
use super::overflow::targets;
use super::stuck_runs_failed_starts_review_rounds_and_the_fleets_slots::{
    pass_reviewed, reviewed_pr_open,
};
use super::*;
use crate::factory::placing::{GateRoom, GateWait, Need, Refused};
use crate::factory::runs::progress::release_manager_name;
use foundry_proto::factory::RunActivity;
use foundry_proto::messages::{RELEASE_MANAGER_SINCE, SANDBOX_SINCE};
use std::sync::atomic::AtomicU64;

const NOT_HEARD: &str = "builder: has not heard from the coordinator for over 5 minutes";

#[test]
fn the_texts_give_the_minutes_the_limits_are_set_to() {
    use crate::factory::{cutoff::CUT_OFF_AFTER, held::UNHEARD_AFTER, placing, runs::resume};
    let minutes = |limit: Duration| format!("{} minutes", limit.as_secs() / 60);
    assert!(placing::NOT_HEARD.ends_with(&minutes(UNHEARD_AFTER)));
    assert!(resume::CUT_OFF.contains(&minutes(CUT_OFF_AFTER)));
}

fn mini() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x4))
}

fn holding(unheard: &[ProjectId]) -> MachineHeld {
    MachineHeld {
        logins: vec![LOGIN.into()],
        skill: true,
        review: true,
        sandbox: Some(true),
        unheard: unheard.to_vec(),
        ..Default::default()
    }
}

fn builder_unheard(unheard: &[ProjectId]) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), holding(unheard))
        .speaks(builder_machine(), SANDBOX_SINCE.max(RELEASE_MANAGER_SINCE))
        .build()
}

fn builder_unheard_and_mini(unheard: &[ProjectId]) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(mini())
        .sample(sample(builder_machine(), 0))
        .sample(sample(mini(), 3))
        .held(builder_machine(), holding(unheard))
        .held(mini(), holding(&[]))
        .build()
}

fn add_mini(rig: &mut Rig) {
    rig.shared.machines.push(Machine {
        id: mini(),
        name: "mini".into(),
        address: String::new(),
        key: Hex::default(),
    });
    rig.shared.limits.insert(mini(), limits(8));
}

fn said_of(report: &PassReport, run: &RunId) -> String {
    assert_eq!(report.failed, None, "{report:?}");
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, said)| said.clone())
        .collect::<Vec<_>>()
        .join(" | ")
}

#[test]
fn a_claim_waits_while_its_only_machine_has_not_heard() {
    let mut rig = Rig::new();
    rig.view = builder_unheard(&[project_id()]);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    assert!(targets(&rig).is_empty(), "{report:?}");
    assert_eq!(
        waiting_reason(&report, 5),
        Some(format!("no machine can take it now: {NOT_HEARD}"))
    );
}

#[test]
fn a_claim_goes_to_a_machine_that_has_heard() {
    let mut rig = Rig::new();
    add_mini(&mut rig);
    rig.view = builder_unheard_and_mini(&[project_id()]);
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(targets(&rig), vec![Target::Machine(mini())]);
}

#[test]
fn a_machine_that_has_not_heard_of_another_project_takes_the_claim() {
    let mut rig = Rig::new();
    add_mini(&mut rig);
    rig.view = builder_unheard_and_mini(&[other_project()]);
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
}

#[test]
fn a_resume_waits_for_the_machine_to_hear_and_is_then_placed_once() {
    let mut rig = Rig::new();
    let run = interrupted_with_its_resume_owed(&mut rig);
    rig.view = builder_unheard(&[project_id()]);
    for _ in 0..3 {
        let report = rig.pass();
        assert_eq!(
            said_of(&report, &run),
            format!("the resume waits for a machine: {NOT_HEARD}")
        );
        assert!(targets(&rig).is_empty(), "{report:?}");
    }
    let waits = steps_of(&rig, &run)
        .iter()
        .filter(|step| *step == "machine-waiting")
        .count();
    assert_eq!(waits, 1);
    rig.view = builder_unheard(&[]);
    rig.pass();
    assert_eq!(targets(&rig), vec![Target::Machine(builder_machine())]);
}

#[test]
fn a_review_round_waits_for_a_machine_that_has_heard() {
    let mut rig = Rig::new();
    let run = reviewed_pr_open(&mut rig, 8);
    rig.view = builder_unheard(&[project_id()]);
    for _ in 0..2 {
        let waits = said_of(&pass_reviewed(&mut rig), &run);
        assert!(waits.starts_with("feedback: Waiting"), "{waits}");
        assert!(waits.contains(NOT_HEARD), "{waits}");
        assert!(targets(&rig).is_empty(), "{waits}");
    }
}

fn rounds_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xf1))
}

fn made_on_the_builder(unheard: &[ProjectId]) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), holding(unheard))
        .workspace(workspace_record(
            builder_machine(),
            rounds_workspace(),
            "fac/8-1-f1",
        ))
        .build()
}

fn round_on_the_builder(rig: &mut Rig) -> RunId {
    let run = reviewed_pr_open(rig, 8);
    rig.view = builder_unheard(&[]);
    rig.worker.inner.on_create(Ok(rounds_workspace()));
    while targets(rig).is_empty() {
        let said = said_of(&pass_reviewed(rig), &run);
        assert!(said.starts_with("feedback: "), "{said}");
    }
    run
}

#[test]
fn a_review_round_that_waits_for_its_machine_to_hear_holds_no_run_slot() {
    let mut rig = Rig::new();
    rig.fleet_settings(|f| f.max_runs = 1);
    let run = round_on_the_builder(&mut rig);
    rig.view = made_on_the_builder(&[project_id()]);
    rig.hub.ready(5);
    let mut claims = Vec::new();
    for _ in 0..4 {
        rig.clock.advance(crate::factory::pass::SNAPSHOT_EVERY);
        let report = pass_reviewed(&mut rig);
        let waits = said_of(&report, &run);
        assert!(waits.contains(NOT_HEARD), "{waits}");
        claims.push(waiting_reason(&report, 5));
    }
    let no_machine = Some(format!("no machine can take it now: {NOT_HEARD}"));
    assert_eq!(claims[1..], vec![no_machine; 3]);
}

fn claimed_on_the_builder(unheard: &[ProjectId]) -> StoreView {
    StoreView::builder()
        .online(me())
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), holding(unheard))
        .workspace(workspace_record(
            builder_machine(),
            rounds_workspace(),
            "fac/5-1",
        ))
        .build()
}

fn claim_on_the_builder(rig: &mut Rig) -> RunId {
    rig.view = builder_unheard(&[]);
    rig.worker.inner.on_create(Ok(rounds_workspace()));
    rig.hub.ready(5);
    let report = rig.pass();
    let [(run, _)] = &report.runs[..] else {
        panic!("{report:?}");
    };
    run.clone()
}

fn count(rig: &Rig, run: &RunId, step: &str) -> usize {
    steps_of(rig, run).iter().filter(|s| *s == step).count()
}

fn sessions_started(rig: &Rig) -> usize {
    rig.worker
        .inner
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::StartSession { .. }))
        .count()
}

#[test]
fn a_claimed_run_whose_machine_stops_hearing_names_it_and_starts_no_session() {
    let mut rig = Rig::new();
    let run = claim_on_the_builder(&mut rig);
    rig.view = claimed_on_the_builder(&[project_id()]);
    for _ in 0..2 {
        let report = rig.pass();
        let waits = format!("the start waits for its machine: {NOT_HEARD}");
        assert_eq!(said_of(&report, &run), waits);
        let notes: Vec<_> = rig.status().runs.into_iter().map(|run| run.note).collect();
        assert_eq!(notes, vec![Some(waits)]);
    }
    assert_eq!(sessions_started(&rig), 0);
}

#[test]
fn a_claimed_run_shows_on_its_card_that_it_waits_for_its_machine_to_hear() {
    let mut rig = Rig::new();
    let run = claim_on_the_builder(&mut rig);
    let activity = |rig: &Rig| rig.status().runs[0].activity;
    rig.view = claimed_on_the_builder(&[project_id()]);
    for _ in 0..4 {
        rig.pass();
    }
    assert_eq!(count(&rig, &run, "machine-waiting"), 1);
    assert_eq!(count(&rig, &run, "machine-wait-over"), 0);
    assert_eq!(activity(&rig), Some(RunActivity::WaitingOnMachine));

    rig.view = claimed_on_the_builder(&[]);
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0xf2))));
    for _ in 0..3 {
        rig.pass();
    }
    assert_eq!(sessions_started(&rig), 1);
    assert_eq!(count(&rig, &run, "machine-waiting"), 1);
    assert_eq!(count(&rig, &run, "machine-wait-over"), 1);
    assert_ne!(activity(&rig), Some(RunActivity::WaitingOnMachine));
}

#[test]
fn a_claimed_run_is_not_stopped_for_the_time_it_waits_for_its_machine_to_hear() {
    let wall = Arc::new(AtomicU64::new(crate::wall::system_ms()));
    let read = wall.clone();
    let mut rig = Rig::new();
    rig.ledger = rig
        .ledger
        .at(1)
        .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
    let run = claim_on_the_builder(&mut rig);
    rig.view = claimed_on_the_builder(&[project_id()]);
    let limit = 90 * 60_000;
    for _ in 0..4 {
        let said = said_of(&rig.pass(), &run);
        assert_eq!(
            said,
            format!("the start waits for its machine: {NOT_HEARD}")
        );
        wall.fetch_add(limit, Ordering::SeqCst);
    }
    rig.view = claimed_on_the_builder(&[]);
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0xf2))));
    for _ in 0..3 {
        rig.pass();
    }
    assert_eq!(sessions_started(&rig), 1);
    assert!(
        !steps_of(&rig, &run).iter().any(|s| s.starts_with("stuck")),
        "{:?}",
        steps_of(&rig, &run)
    );
}

#[test]
fn a_review_round_moved_off_a_machine_that_stops_hearing_leaves_no_workspace_there() {
    let mut rig = Rig::new();
    round_on_the_builder(&mut rig);
    let archived = |rig: &Rig| {
        rig.worker
            .inner
            .calls()
            .iter()
            .filter(|call| {
                matches!(call, Call::Archive { workspace } if *workspace == rounds_workspace())
            })
            .count()
    };
    assert_eq!(archived(&rig), 0);
    rig.view = made_on_the_builder(&[project_id()]);
    pass_reviewed(&mut rig);
    assert_eq!(archived(&rig), 1);
}

#[test]
fn a_review_round_is_moved_off_a_machine_that_stops_hearing_and_cannot_be_reached() {
    let mut rig = Rig::new();
    let run = round_on_the_builder(&mut rig);
    rig.view = made_on_the_builder(&[project_id()]);
    rig.worker
        .inner
        .on_archive(Err(WorkerError::Unreachable("no route".into())));
    let waits = said_of(&pass_reviewed(&mut rig), &run);
    assert!(waits.starts_with("feedback: Waiting"), "{waits}");
    assert!(waits.contains(NOT_HEARD), "{waits}");
}

fn minis_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xf4))
}

fn left_on_the_builder(made_on_the_mini: bool) -> StoreView {
    let view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .online(mini())
        .sample(sample(builder_machine(), 0))
        .sample(sample(mini(), 3))
        .held(builder_machine(), holding(&[project_id()]))
        .held(mini(), holding(&[]))
        .workspace(workspace_record(
            builder_machine(),
            rounds_workspace(),
            "fac/8-1-f1",
        ));
    if !made_on_the_mini {
        return view.build();
    }
    view.workspace(workspace_record(mini(), minis_workspace(), "fac/8-1-f1"))
        .build()
}

#[test]
fn a_round_s_copy_on_a_machine_that_did_not_answer_is_archived_once_it_answers() {
    let mut rig = Rig::new();
    round_on_the_builder(&mut rig);
    rig.view = made_on_the_builder(&[project_id()]);
    for _ in 0..3 {
        rig.worker
            .inner
            .on_archive(Err(WorkerError::Unreachable("timed out".into())));
    }
    for _ in 0..2 {
        assert_eq!(pass_reviewed(&mut rig).archived, vec![]);
    }
    assert_eq!(pass_reviewed(&mut rig).archived, vec![rounds_workspace()]);
}

#[test]
fn a_round_s_copy_left_behind_is_archived_after_the_round_is_made_elsewhere() {
    let mut rig = Rig::new();
    let run = round_on_the_builder(&mut rig);
    add_mini(&mut rig);
    rig.view = made_on_the_builder(&[project_id()]);
    for _ in 0..4 {
        rig.worker
            .inner
            .on_archive(Err(WorkerError::Unreachable("timed out".into())));
    }
    assert_eq!(pass_reviewed(&mut rig).archived, vec![]);
    rig.view = left_on_the_builder(false);
    rig.worker.inner.on_create(Ok(minis_workspace()));
    let made = format!("feedback-workspace 1 {}", minis_workspace());
    pass_reviewed(&mut rig);
    assert_eq!(count(&rig, &run, &made), 1, "{:?}", steps_of(&rig, &run));
    rig.view = left_on_the_builder(true);
    let mut archived = Vec::new();
    for _ in 0..4 {
        archived.extend(pass_reviewed(&mut rig).archived);
    }
    assert_eq!(archived, vec![rounds_workspace()]);
}

#[test]
fn a_review_round_whose_machine_stops_hearing_starts_no_session_until_it_hears() {
    let mut rig = Rig::new();
    let run = round_on_the_builder(&mut rig);
    rig.view = made_on_the_builder(&[project_id()]);
    for _ in 0..3 {
        let waits = said_of(&pass_reviewed(&mut rig), &run);
        assert!(waits.starts_with("feedback: Waiting"), "{waits}");
        assert!(waits.contains(NOT_HEARD), "{waits}");
        assert_eq!(sessions_started(&rig), 0, "{waits}");
    }
    rig.view = made_on_the_builder(&[]);
    rig.worker.inner.on_create(Ok(rounds_workspace()));
    rig.worker
        .inner
        .on_start_session(Ok(SessionId(uuid::Uuid::from_u128(0xf2))));
    for _ in 0..3 {
        pass_reviewed(&mut rig);
    }
    assert_eq!(sessions_started(&rig), 1);
}

fn room<'a>(book: &'a Book, project: ProjectId) -> Queueing<'a> {
    let ticket = book.ticket(project);
    assert!(book.begin(ticket, Held::default()));
    Queueing {
        book,
        ticket,
        pass: 1,
    }
}

fn placed(
    room: &Queueing<'_>,
    view: &StoreView,
    settings: &SharedSettings,
    project: ProjectId,
    need: Need,
    run: &RunId,
) -> Result<MachineId, Refused> {
    room.place(
        view,
        settings,
        placing::For::project(LOGIN, settings, project),
        need,
        run,
        "fac/gate",
    )
}

#[test]
fn a_gate_s_session_waits_for_a_machine_that_has_heard_and_its_suite_does_not() {
    let settings = Rig::new().shared;
    let view = builder_unheard(&[project_id()]);
    let book = Book::default();
    let room = room(&book, project_id());
    let run = RunId::new(REPO, 5, 1).unwrap();
    for need in [
        Need::GateSession,
        Need::Arbiter,
        Need::Shadow,
        Need::Director,
    ] {
        let refused = placed(&room, &view, &settings, project_id(), need, &run).unwrap_err();
        assert!(refused.unheard, "{need:?}: {refused:?}");
        assert_eq!(refused.reasons, vec![NOT_HEARD.to_owned()], "{need:?}");
    }
    assert_eq!(
        placed(&room, &view, &settings, project_id(), Need::Gate, &run),
        Ok(builder_machine())
    );
}

#[test]
fn a_release_manager_waits_for_a_machine_that_has_heard() {
    let settings = Rig::new().shared;
    let book = Book::default();
    let room = room(&book, project_id());
    let place = |unheard: &[ProjectId]| {
        room.place_alone(
            &builder_unheard(unheard),
            &settings,
            LOGIN,
            Need::ReleaseManager,
            &release_manager_name(),
        )
    };
    let refused = place(&[project_id()]).unwrap_err();
    assert!(refused.unheard, "{refused:?}");
    assert_eq!(place(&[]), Ok(builder_machine()));
}

#[test]
fn a_waiting_gate_session_keeps_no_machine_that_has_not_heard_of_its_project() {
    let mut rig = Rig::new();
    add_mini(&mut rig);
    let mut settings = rig.shared;
    settings.limits.get_mut(&mini()).unwrap().max_load_per_core = 0.0;
    let view = builder_unheard_and_mini(&[project_id()]);
    let book = Book::default();
    let first = room(&book, project_id());
    let run = RunId::new(REPO, 5, 1).unwrap();
    let need = Need::GateSession;
    assert!(placed(&first, &view, &settings, project_id(), need, &run).is_err());
    first.wait(GateWait {
        run: &run,
        attempt: 1,
        need,
        room: true,
        login: LOGIN,
        since: None,
        now: 5,
        provider: foundry_proto::factory::Provider::Claude,
        floor: crate::factory::placing::Floor::Any,
    });
    let second = room(&book, other_project());
    let run = RunId::new(REPO, 7, 1).unwrap();
    assert_eq!(
        placed(&second, &view, &settings, other_project(), need, &run),
        Ok(builder_machine())
    );
}

mod a_worker_the_coordinator_s_records_stop_reaching {
    use super::super::following_a_building_run::building_with_report;
    use super::*;
    use crate::factory::cutoff::{CUT_OFF_AFTER, TICK};
    use crate::factory::held;
    use crate::factory::status::Freshness;
    use crate::wall::system_ms;
    use foundry_proto::settings::Project;

    const MINUTE_MS: u64 = 60_000;
    const HELD_BACK: Duration = Duration::from_secs(40 * 60);

    struct Made {
        workspace: WorkspaceId,
        name: String,
        archived: bool,
        session: Option<(SessionId, SessionState)>,
    }

    struct Builder {
        rig: Rig,
        run: RunId,
        wall: Arc<AtomicU64>,
        _dir: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        freshness: Freshness,
        records_flow: bool,
        running_since: Option<Duration>,
        made: Vec<Made>,
        calls_seen: usize,
        started: Vec<SessionId>,
        cut_off: Vec<SessionId>,
    }

    fn workspace(n: u128) -> WorkspaceId {
        WorkspaceId(uuid::Uuid::from_u128(n))
    }

    fn session(n: u128) -> SessionId {
        SessionId(uuid::Uuid::from_u128(n))
    }

    fn running(state: SessionState) -> bool {
        matches!(state, SessionState::Working | SessionState::Idle)
    }

    fn builder() -> Builder {
        let wall = Arc::new(AtomicU64::new(system_ms() - 70 * MINUTE_MS));
        let read = wall.clone();
        let mut rig = Rig::new();
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(move || read.load(Ordering::SeqCst)));
        let run = building_with_report(&mut rig);
        rig.ledger
            .write(
                &run,
                &Event::SessionLaunched {
                    thread_id: session(0x56).to_string(),
                    worktree: Some(workspace(0x55).to_string()),
                    branch: Some("fac/5-1".into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: Some("main".into()),
                    title: Some("Issue 5".into()),
                },
                &Cause::new(CauseStep::Start, "test"),
            )
            .unwrap();
        for n in [0xa0_u128, 0xb0] {
            rig.worker.inner.on_create(Ok(workspace(n + 5)));
            rig.worker.inner.on_start_session(Ok(session(n + 6)));
        }
        let (dir, store) = open_store();
        let mut settings = SharedSettings {
            seq: 9,
            projects: vec![Project {
                id: project_id(),
                name: "foundry".into(),
                repo: format!("https://github.com/{REPO}.git"),
                login: None,
            }],
            ..SharedSettings::default()
        };
        settings.project_factory.insert(
            project_id(),
            ProjectFactory {
                on: true,
                ..ProjectFactory::default()
            },
        );
        assert!(store.lock().unwrap().apply_settings(settings).unwrap());
        let freshness = Freshness::new(rig.clock.clone());
        Builder {
            rig,
            run,
            wall,
            _dir: dir,
            store,
            freshness,
            records_flow: true,
            running_since: None,
            made: vec![Made {
                workspace: workspace(0x55),
                name: "fac/5-1".into(),
                archived: false,
                session: Some((session(0x56), SessionState::Working)),
            }],
            calls_seen: 0,
            started: Vec::new(),
            cut_off: Vec::new(),
        }
    }

    impl Builder {
        fn runs_for(&mut self, time: Duration) {
            for _ in 0..time.as_secs() / TICK.as_secs() {
                self.tick();
            }
        }

        fn tick(&mut self) {
            self.rig.clock.advance(TICK);
            self.wall
                .fetch_add(TICK.as_millis() as u64, Ordering::SeqCst);
            self.end_what_is_cut_off();
            let unheard = self.says_what_it_has_not_heard();
            self.show(&unheard);
            let report = self.rig.pass();
            assert_eq!(report.failed, None, "{report:?}");
            if self.records_flow {
                self.freshness.received(&self.rig.status());
            }
            self.do_what_was_asked();
        }

        fn end_what_is_cut_off(&mut self) {
            let now = self.rig.clock.now();
            let mut live: Vec<&mut (SessionId, SessionState)> = self
                .made
                .iter_mut()
                .filter(|made| !made.archived)
                .filter_map(|made| made.session.as_mut())
                .filter(|(_, state)| running(*state))
                .collect();
            if live.is_empty() {
                self.running_since = None;
                return;
            }
            let since = *self.running_since.get_or_insert(now);
            let quiet = self.freshness.since_holding(project_id()).min(now - since);
            if quiet < CUT_OFF_AFTER {
                return;
            }
            for (id, state) in &mut live {
                *state = SessionState::Failed;
                self.cut_off.push(*id);
            }
        }

        fn says_what_it_has_not_heard(&self) -> Vec<ProjectId> {
            let mut store = self.store.lock().unwrap();
            let unheard = held::unheard(&store, builder_machine(), &self.freshness).unwrap();
            store
                .write_own_factory(builder_machine(), FactoryBody::Held(holding(&unheard)))
                .unwrap();
            unheard
        }

        fn show(&mut self, unheard: &[ProjectId]) {
            let mut view = StoreView::builder()
                .online(me())
                .online(builder_machine())
                .sample(sample(builder_machine(), 0))
                .held(builder_machine(), holding(unheard));
            for made in &self.made {
                let record = workspace_record(builder_machine(), made.workspace, &made.name);
                view = view.workspace(if made.archived { record.gone() } else { record });
                if let Some((id, state)) = made.session {
                    let mut record =
                        session_record(builder_machine(), id, made.workspace, state).at(2);
                    record.body.cut_off = self.cut_off.contains(&id);
                    view = view.session(record);
                }
            }
            self.rig.view = view.build();
        }

        fn do_what_was_asked(&mut self) {
            let calls = self.rig.worker.inner.calls();
            for call in &calls[self.calls_seen..] {
                match call {
                    Call::Create { request, .. } => {
                        let n = 0xa5 + 0x10 * (self.made.len() as u128 - 1);
                        self.made.push(Made {
                            workspace: workspace(n),
                            name: request.name.clone(),
                            archived: false,
                            session: None,
                        });
                    }
                    Call::StartSession { workspace, .. } => {
                        let id = session(0xa6 + 0x10 * self.started.len() as u128);
                        let made = self
                            .made
                            .iter_mut()
                            .find(|made| made.workspace == *workspace)
                            .expect("a workspace this worker made");
                        made.session = Some((id, SessionState::Working));
                        self.started.push(id);
                    }
                    Call::Archive { workspace } => {
                        for made in &mut self.made {
                            made.archived |= made.workspace == *workspace;
                        }
                    }
                    _ => {}
                }
            }
            self.calls_seen = calls.len();
        }

        fn is_building(&self) -> bool {
            let steps = steps_of(&self.rig, &self.run);
            self.rig.hub.labels(5) == ["factory:building"]
                && !steps.iter().any(|step| step.starts_with("stuck"))
        }

        fn note(&self) -> Option<String> {
            self.live().note
        }

        fn live(&self) -> LiveRun {
            self.rig
                .status()
                .runs
                .into_iter()
                .find(|live| live.run == self.run)
                .expect("the run is live")
        }
    }

    #[test]
    fn for_40_minutes_the_run_stays_building_and_gets_one_session_once_they_flow() {
        let mut builder = builder();
        builder.runs_for(Duration::from_secs(5 * 60));
        assert!(builder.cut_off.is_empty(), "{:?}", builder.cut_off);

        builder.records_flow = false;
        builder.runs_for(HELD_BACK);
        assert_eq!(builder.cut_off, [session(0x56)]);
        assert!(builder.started.is_empty(), "{:?}", builder.started);
        assert!(builder.is_building());
        assert_eq!(
            builder.note(),
            Some(format!("the resume waits for a machine: {NOT_HEARD}"))
        );

        builder.records_flow = true;
        builder.runs_for(Duration::from_secs(20 * 60));
        assert_eq!(builder.started, [session(0xa6)]);
        assert_eq!(builder.cut_off, [session(0x56)]);
        assert!(builder.is_building());
    }

    #[test]
    fn the_card_says_the_run_waits_for_a_machine_only_while_it_waits() {
        let mut builder = builder();
        builder.runs_for(Duration::from_secs(5 * 60));
        assert_ne!(builder.live().activity, Some(RunActivity::WaitingOnMachine));

        builder.records_flow = false;
        builder.runs_for(HELD_BACK);
        let waiting = builder.live();
        assert_eq!(waiting.activity, Some(RunActivity::WaitingOnMachine));
        let waited = builder.wall.load(Ordering::SeqCst) - waiting.activity_since.unwrap();
        assert!((MINUTE_MS..20 * MINUTE_MS).contains(&waited), "{waited}");

        builder.records_flow = true;
        builder.runs_for(Duration::from_secs(5 * 60));
        assert_eq!(builder.started, [session(0xa6)]);
        assert_ne!(builder.live().activity, Some(RunActivity::WaitingOnMachine));
    }
}
