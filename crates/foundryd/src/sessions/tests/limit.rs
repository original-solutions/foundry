use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use foundry_proto::away::{ScheduleEvent, TrailEvent};
use foundry_proto::factory::{FactoryBody, FactoryRecord};
use foundry_proto::ids::{ProjectId, ScheduleId};
use foundry_proto::record::{Origin, Workspace};
use foundry_proto::settings::{Hour, Minute, OnLimit, Schedule, SharedSettings, Stamp, When};
use foundry_proto::units::EpochMs;

use super::*;
use crate::clock::FakeClock;

const ALIVE: &str = "- wait_input\n";
const MINUTE: Duration = Duration::from_secs(60);
const MINUTE_MS: u64 = 60_000;
const T0: u64 = 1_800_000_000_000;

struct Wall(AtomicU64);

impl crate::wall::WallClock for Wall {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl Wall {
    fn advance(&self, by: Duration) {
        self.0
            .fetch_add(u64::try_from(by.as_millis()).unwrap(), Ordering::SeqCst);
    }
}

struct Run {
    f: Fixture,
    clock: Arc<FakeClock>,
    wall: Arc<Wall>,
    id: SessionId,
    schedule: ScheduleId,
    slot: EpochMs,
}

fn schedule(id: ScheduleId, limit_minutes: Option<u32>, on_limit: Option<OnLimit>) -> Schedule {
    Schedule {
        id,
        project: ProjectId::random(),
        base: None,
        name: "nightly-deps".into(),
        model: "sonnet".into(),
        prompt: "update the deps".into(),
        when: When::Day {
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(0).unwrap(),
        },
        zone: "Australia/Brisbane".into(),
        paused: false,
        armed: EpochMs(0),
        fired: None,
        effort: None,
        limit_minutes,
        on_limit,
        limit_stamp: Stamp::NONE,
    }
}

fn set_schedule(f: &Fixture, seq: u64, schedule: Option<Schedule>) {
    let mut settings = SharedSettings {
        seq,
        ..SharedSettings::default()
    };
    if let Some(schedule) = schedule {
        settings.schedules = BTreeMap::from([(schedule.id, schedule)]);
    }
    assert!(f.store.lock().unwrap().apply_settings(settings).unwrap());
}

fn note(f: &Fixture, schedule: ScheduleId, slot: EpochMs, at: u64, event: TrailEvent) {
    f.store
        .lock()
        .unwrap()
        .write_own_factory(
            f.me,
            FactoryBody::ScheduleEvent(ScheduleEvent {
                schedule,
                slot,
                at: EpochMs(at),
                event,
            }),
        )
        .unwrap();
}

fn trail(run: &Run) -> Vec<TrailEvent> {
    trail_of(&run.f, run.schedule, run.slot)
}

fn trail_of(f: &Fixture, schedule: ScheduleId, slot: EpochMs) -> Vec<TrailEvent> {
    f.store
        .lock()
        .unwrap()
        .readable_slot_events(schedule, slot)
        .unwrap()
        .into_iter()
        .map(|stored| stored.body.event)
        .collect()
}

fn count(run: &Run, want: impl Fn(&TrailEvent) -> bool) -> usize {
    trail(run).iter().filter(|event| want(event)).count()
}

fn overs(run: &Run) -> Vec<TrailEvent> {
    trail(run)
        .into_iter()
        .filter(|event| matches!(event, TrailEvent::OverLimit { .. }))
        .collect()
}

fn done(run: &Run) -> Vec<TrailEvent> {
    trail(run)
        .into_iter()
        .filter(|event| matches!(event, TrailEvent::LimitDone { .. }))
        .collect()
}

fn tried(run: &Run) -> u32 {
    run.f.sessions.inner.limit.tried.load(Ordering::SeqCst)
}

fn fail_stops(sessions: &Sessions) {
    sessions.inner.limit.fail_stop.store(true, Ordering::SeqCst);
}

async fn unscheduled(script: &str) -> (Fixture, Arc<FakeClock>, Arc<Wall>, SessionId) {
    let f = Fixture::new(script).await;
    let clock = Arc::new(FakeClock::new());
    let wall = Arc::new(Wall(AtomicU64::new(T0)));
    let _ = f.sessions.inner.clock.set(clock.clone());
    let _ = f.sessions.inner.wall.set(wall.clone());
    let id = f.start().await;
    (f, clock, wall, id)
}

async fn scheduled_with(script: &str, settings: Option<(Option<u32>, Option<OnLimit>)>) -> Run {
    let (f, clock, wall, id) = unscheduled(script).await;
    let schedule_id = ScheduleId::random();
    let slot = EpochMs(T0 - 5 * 60 * MINUTE_MS);
    if let Some((limit_minutes, on_limit)) = settings {
        set_schedule(&f, 1, Some(schedule(schedule_id, limit_minutes, on_limit)));
    }
    let live = f.sessions.inner.live(id).unwrap();
    {
        let mut body = live.body.lock().await;
        body.origin = Some(Origin::Scheduled {
            schedule: schedule_id,
            slot,
        });
        f.sessions.inner.write(body.clone()).await.unwrap();
    }
    note(
        &f,
        schedule_id,
        slot,
        T0,
        TrailEvent::Started {
            session: id,
            limit_minutes: settings
                .and_then(|(limit, _)| limit)
                .unwrap_or(Schedule::DEFAULT_LIMIT_MINUTES),
            on_limit: settings.and_then(|(_, on)| on).unwrap_or(OnLimit::Stop),
        },
    );
    Run {
        f,
        clock,
        wall,
        id,
        schedule: schedule_id,
        slot,
    }
}

async fn scheduled() -> Run {
    scheduled_with(ALIVE, Some((None, None))).await
}

async fn hook(run: &Run, hook: state::Hook) -> SessionState {
    drive(&run.f, run.id, Event::Hook(hook)).await
}

async fn drive(f: &Fixture, id: SessionId, event: Event) -> SessionState {
    let live = f.sessions.inner.live(id).unwrap();
    f.sessions.inner.event(&live, event).await.unwrap()
}

async fn working(run: &Run) {
    hook(run, state::Hook::SessionStart).await;
    assert_eq!(
        hook(run, state::Hook::UserPromptSubmit).await,
        SessionState::Working
    );
}

fn pass_time(run: &Run, by: Duration) {
    run.clock.advance(by);
    run.wall.advance(by);
}

async fn pass(run: &Run) {
    run.f.sessions.inner.limit_pass().await;
}

async fn until_done(run: &Run) {
    until("limit_done to be written", || !done(run).is_empty()).await;
}

async fn until_exit_applied(run: &Run) {
    run.f.until_state(run.id, SessionState::Finished).await;
    until("the exit to be applied", || {
        run.f.sessions.inner.live(run.id).is_none()
    })
    .await;
}

async fn restart(run: &mut Run, before_adopt: impl FnOnce(&Sessions)) {
    let f = &mut run.f;
    f.server.abort();
    let _ = (&mut f.server).await;
    let new = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        f.sessions.inner.config.clone(),
    )
    .with_secrets(f.secrets.clone())
    .with_folders(crate::workspaces::folder_in)
    .with_clock(run.clock.clone())
    .with_wall(run.wall.clone());
    before_adopt(&new);
    drop(std::mem::replace(&mut f.sessions, new));
    f.sessions.adopt().await;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", f.port))
        .await
        .unwrap();
    let router = f.sessions.router();
    f.server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
}

fn archive(f: &Fixture, id: WorkspaceId) {
    let mut store = f.store.lock().unwrap();
    let record = Record {
        owner: f.me,
        version: store.own_next_version().unwrap(),
        deleted: true,
        body: Workspace {
            id,
            project: ProjectId::random(),
            name: "w".into(),
            branch: "feature".into(),
            base: "main".into(),
            setup: None,
        },
    };
    store.apply(&AnyRecord::Workspace(record), f.me).unwrap();
}

fn terminal_deleted(run: &Run) -> Option<bool> {
    let terminal = run.f.record(run.id).unwrap().body.terminal;
    run.f
        .store
        .lock()
        .unwrap()
        .terminal(terminal)
        .unwrap()
        .map(|r| r.deleted)
}

async fn stopped_after_the_limit(run: &Run) {
    pass_time(run, 120 * MINUTE);
    pass(run).await;
    assert_eq!(
        overs(run),
        vec![TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 120,
        }]
    );
    run.f.until_state(run.id, SessionState::Finished).await;
    until_done(run).await;
    assert_eq!(
        done(run),
        vec![TrailEvent::LimitDone {
            action: OnLimit::Stop
        }]
    );
    until("the terminal record to be deleted", || {
        terminal_deleted(run) == Some(true)
    })
    .await;
}

#[tokio::test]
async fn a_working_session_under_its_limit_is_left_alone() {
    let run = scheduled().await;
    working(&run).await;
    pass_time(&run, 119 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_working_session_past_its_limit_is_stopped_once_and_settles() {
    let run = scheduled().await;
    working(&run).await;
    stopped_after_the_limit(&run).await;
    pass(&run).await;
    pass(&run).await;
    assert_eq!(overs(&run).len(), 1);
    assert_eq!(done(&run).len(), 1);
}

#[tokio::test]
async fn a_session_waiting_for_a_person_past_its_limit_is_stopped() {
    let run = scheduled().await;
    working(&run).await;
    assert_eq!(
        hook(&run, state::Hook::Notification).await,
        SessionState::WaitingForYou
    );
    stopped_after_the_limit(&run).await;
}

#[tokio::test]
async fn a_stuck_session_past_its_limit_is_stopped() {
    let run = scheduled().await;
    working(&run).await;
    assert_eq!(
        drive(&run.f, run.id, Event::Stalled).await,
        SessionState::Stuck
    );
    stopped_after_the_limit(&run).await;
}

#[tokio::test]
async fn under_notify_limit_done_is_written_at_once_and_the_session_runs_on() {
    let run = scheduled_with(ALIVE, Some((None, Some(OnLimit::Notify)))).await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(
        overs(&run),
        vec![TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: 120,
        }]
    );
    assert_eq!(
        done(&run),
        vec![TrailEvent::LimitDone {
            action: OnLimit::Notify
        }]
    );
    assert_eq!(tried(&run), 0);
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_starting_or_idle_session_is_not_checked_and_one_that_works_again_is() {
    let run = scheduled().await;
    pass_time(&run, 200 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    assert_eq!(
        hook(&run, state::Hook::SessionStart).await,
        SessionState::Idle
    );
    pass(&run).await;
    assert!(overs(&run).is_empty());
    fail_stops(&run.f.sessions);
    assert_eq!(
        hook(&run, state::Hook::UserPromptSubmit).await,
        SessionState::Working
    );
    pass(&run).await;
    assert_eq!(overs(&run).len(), 1);
}

#[tokio::test]
async fn a_session_idle_after_its_first_turn_is_not_checked_until_it_works_again() {
    let run = scheduled().await;
    working(&run).await;
    assert_eq!(hook(&run, state::Hook::Stop).await, SessionState::Idle);
    pass_time(&run, 200 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    fail_stops(&run.f.sessions);
    assert_eq!(
        hook(&run, state::Hook::PostToolUse).await,
        SessionState::Working
    );
    pass(&run).await;
    assert_eq!(overs(&run).len(), 1);
}

#[tokio::test]
async fn a_session_a_person_prompted_is_never_checked_before_or_after_a_restart() {
    let mut run = scheduled().await;
    working(&run).await;
    note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
    pass_time(&run, 500 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    restart(&mut run, |_| {}).await;
    pass(&run).await;
    assert!(overs(&run).is_empty());
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_failed_stop_is_tried_on_the_next_two_passes_then_stop_failed_is_written_once() {
    let run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(tried(&run), 3);
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(tried(&run), 3);
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 1);
    assert_eq!(overs(&run).len(), 1);
    assert!(done(&run).is_empty());
}

#[tokio::test]
async fn a_prompt_between_tries_ends_the_tries() {
    let run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
    pass(&run).await;
    pass(&run).await;
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
}

#[tokio::test]
async fn an_adopted_session_with_an_unfinished_stop_is_stopped_again_with_its_tries_afresh() {
    let mut run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 120 * MINUTE);
    for _ in 0..4 {
        pass(&run).await;
    }
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 1);
    restart(&mut run, fail_stops).await;
    pass(&run).await;
    pass(&run).await;
    pass(&run).await;
    assert_eq!(tried(&run), 3);
    assert_eq!(overs(&run).len(), 1);
}

#[tokio::test]
async fn an_adopted_running_session_with_over_limit_stop_is_stopped() {
    let mut run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    restart(&mut run, |_| {}).await;
    pass(&run).await;
    run.f.until_state(run.id, SessionState::Finished).await;
    until_done(&run).await;
    assert_eq!(overs(&run).len(), 1);
    assert_eq!(done(&run).len(), 1);
}

#[tokio::test]
async fn a_prompt_between_tries_after_adoption_ends_the_tries() {
    let mut run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    restart(&mut run, fail_stops).await;
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(tried(&run), 1);
}

#[tokio::test]
async fn a_session_that_ended_before_the_restart_with_over_limit_stop_gets_limit_done() {
    let mut run = scheduled_with("- wait_input\n- exit: 0\n", Some((None, None))).await;
    working(&run).await;
    run.f.enter(run.id).await;
    until_exit_applied(&run).await;
    note(
        &run.f,
        run.schedule,
        run.slot,
        T0,
        TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 120,
        },
    );
    restart(&mut run, |_| {}).await;
    assert!(done(&run).is_empty());
    pass(&run).await;
    pass(&run).await;
    assert_eq!(
        done(&run),
        vec![TrailEvent::LimitDone {
            action: OnLimit::Stop
        }]
    );
}

#[tokio::test]
async fn an_adopted_session_with_over_limit_notify_gets_limit_done() {
    let mut run = scheduled_with(ALIVE, Some((None, Some(OnLimit::Notify)))).await;
    working(&run).await;
    note(
        &run.f,
        run.schedule,
        run.slot,
        T0,
        TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: 120,
        },
    );
    restart(&mut run, |_| {}).await;
    pass(&run).await;
    pass(&run).await;
    assert_eq!(
        done(&run),
        vec![TrailEvent::LimitDone {
            action: OnLimit::Notify
        }]
    );
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

mod notify_after_an_end {
    use super::*;

    fn over_notify(run: &Run) {
        note(
            &run.f,
            run.schedule,
            run.slot,
            T0,
            TrailEvent::OverLimit {
                action: OnLimit::Notify,
                limit_minutes: 120,
            },
        );
    }

    fn notified() -> Vec<TrailEvent> {
        vec![TrailEvent::LimitDone {
            action: OnLimit::Notify,
        }]
    }

    #[tokio::test]
    async fn a_session_that_ended_before_the_restart_with_over_limit_notify_gets_limit_done_once() {
        let mut run = scheduled_with(
            "- wait_input\n- exit: 0\n",
            Some((None, Some(OnLimit::Notify))),
        )
        .await;
        working(&run).await;
        run.f.enter(run.id).await;
        until_exit_applied(&run).await;
        over_notify(&run);
        restart(&mut run, |_| {}).await;
        assert!(done(&run).is_empty());
        pass(&run).await;
        pass(&run).await;
        assert_eq!(done(&run), notified());
    }

    #[tokio::test]
    async fn an_adopted_session_with_over_limit_notify_that_ends_before_a_pass_gets_limit_done_once()
     {
        let mut run = scheduled_with(
            "- wait_input\n- exit: 0\n",
            Some((None, Some(OnLimit::Notify))),
        )
        .await;
        working(&run).await;
        over_notify(&run);
        restart(&mut run, |_| {}).await;
        assert!(done(&run).is_empty());
        run.f.enter(run.id).await;
        run.f.until_state(run.id, SessionState::Finished).await;
        until_done(&run).await;
        pass(&run).await;
        pass(&run).await;
        assert_eq!(done(&run), notified());
    }
}

#[tokio::test]
async fn an_adopted_session_is_aged_by_the_wall_clock_from_its_started_event() {
    let mut run = scheduled().await;
    working(&run).await;
    pass_time(&run, 90 * MINUTE);
    restart(&mut run, fail_stops).await;
    run.clock.advance(1000 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    run.wall.advance(29 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    run.wall.advance(MINUTE);
    pass(&run).await;
    assert_eq!(overs(&run).len(), 1);
    assert_eq!(tried(&run), 1);
}

#[tokio::test]
async fn a_session_with_no_origin_is_never_checked() {
    let (f, clock, wall, id) = unscheduled(ALIVE).await;
    drive(&f, id, Event::Hook(state::Hook::SessionStart)).await;
    drive(&f, id, Event::Hook(state::Hook::UserPromptSubmit)).await;
    clock.advance(1000 * MINUTE);
    wall.advance(1000 * MINUTE);
    f.sessions.inner.limit_pass().await;
    assert!(
        f.store
            .lock()
            .unwrap()
            .over_limit_trails_since(EpochMs(0))
            .unwrap()
            .is_empty()
    );
    assert_eq!(f.state(id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_lowered_limit_applies_to_a_running_session() {
    let run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 30 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    set_schedule(
        &run.f,
        2,
        Some(schedule(run.schedule, Some(30), Some(OnLimit::Stop))),
    );
    pass(&run).await;
    assert_eq!(
        overs(&run),
        vec![TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 30,
        }]
    );
}

#[tokio::test]
async fn a_removed_schedule_takes_its_limit_and_action_from_the_started_event() {
    let run = scheduled_with(ALIVE, None).await;
    note(
        &run.f,
        run.schedule,
        run.slot,
        T0,
        TrailEvent::Started {
            session: run.id,
            limit_minutes: 45,
            on_limit: OnLimit::Notify,
        },
    );
    working(&run).await;
    pass_time(&run, 44 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    pass_time(&run, MINUTE);
    pass(&run).await;
    assert_eq!(
        overs(&run),
        vec![TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: 45,
        }]
    );
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

#[tokio::test]
async fn archived_is_written_once_when_the_workspace_record_is_deleted() {
    let run = scheduled().await;
    pass(&run).await;
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::Archived)), 0);
    let workspace = run.f.record(run.id).unwrap().body.workspace;
    archive(&run.f, workspace);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::Archived)), 1);
}

#[tokio::test]
async fn archived_is_not_written_again_once_the_prune_has_deleted_it() {
    let run = scheduled().await;
    archive(&run.f, run.f.record(run.id).unwrap().body.workspace);
    pass(&run).await;
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::Archived)), 1);
    prune_the_trail(&run, T0 + 1);
    pass(&run).await;
    assert_eq!(trail(&run), []);
}

mod archived_after_the_session_record {
    use foundry_proto::record::Terminal;
    use foundry_proto::state::TerminalState;

    use super::*;

    const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

    fn write(run: &Run, make: impl FnOnce(MachineId, u64) -> AnyRecord) {
        let me = run.f.me;
        let mut store = run.f.store.lock().unwrap();
        store.write_own(|version| make(me, version)).unwrap();
    }

    fn begun(session: SessionId) -> TrailEvent {
        TrailEvent::Started {
            session,
            limit_minutes: 120,
            on_limit: OnLimit::Stop,
        }
    }

    async fn settled() -> Run {
        let f = Fixture::in_dir(ALIVE, &std::env::temp_dir()).await;
        let clock = Arc::new(FakeClock::new());
        let wall = Arc::new(Wall(AtomicU64::new(T0)));
        let _ = f.sessions.inner.clock.set(clock.clone());
        let _ = f.sessions.inner.wall.set(wall.clone());
        let run = Run {
            f,
            clock,
            wall,
            id: SessionId::random(),
            schedule: ScheduleId::random(),
            slot: EpochMs(T0 - 5 * 60 * MINUTE_MS),
        };
        set_schedule(&run.f, 1, Some(schedule(run.schedule, None, None)));
        note(&run.f, run.schedule, run.slot, T0, begun(run.id));
        let (terminal, workspace) = (TerminalId::random(), WorkspaceId::random());
        write(&run, |owner, version| {
            AnyRecord::Terminal(Record {
                owner,
                version,
                deleted: true,
                body: Terminal {
                    id: terminal,
                    workspace,
                    state: TerminalState::Exited,
                    exit_code: Some(0),
                },
            })
        });
        write(&run, |owner, version| {
            AnyRecord::Session(Record {
                owner,
                version,
                deleted: false,
                body: Session {
                    id: run.id,
                    workspace,
                    terminal,
                    model: MODEL.into(),
                    state: SessionState::Finished,
                    since: Some(T0),
                    conversation: Some("conv-a".into()),
                    origin: Some(Origin::Scheduled {
                        schedule: run.schedule,
                        slot: run.slot,
                    }),
                    ..Session::fixture()
                },
            })
        });
        run
    }

    async fn expired() -> Run {
        let run = settled().await;
        run.wall.advance(WEEK);
        run.f.sessions.expire_settled().await;
        deleted_record(&run);
        run
    }

    fn deleted_record(run: &Run) -> Record<Session> {
        let record = run.f.store.lock().unwrap().session(run.id).unwrap();
        let record = record.expect("the session's record is kept");
        assert!(record.deleted);
        record
    }

    fn workspace(run: &Run) -> WorkspaceId {
        deleted_record(run).body.workspace
    }

    fn stored_workspace(run: &Run) -> WorkspaceId {
        run.f.record(run.id).unwrap().body.workspace
    }

    fn stand(run: &Run, id: WorkspaceId) {
        write(run, |owner, version| {
            AnyRecord::Workspace(Record {
                owner,
                version,
                deleted: false,
                body: Workspace {
                    id,
                    project: ProjectId::random(),
                    name: "w".into(),
                    branch: "feature".into(),
                    base: "main".into(),
                    setup: None,
                },
            })
        });
    }

    fn spoil_the_workspace(run: &Run) {
        let db = rusqlite::Connection::open(run.f.data.path().join("foundry.db")).unwrap();
        let spoilt = db
            .execute(
                "UPDATE records SET record = '{}' WHERE kind = 'workspace' AND id = ?1",
                [workspace(run).to_string()],
            )
            .unwrap();
        assert_eq!(spoilt, 1);
    }

    async fn reads_in_the_next_pass(run: &Run) -> (bool, bool) {
        let failing = |op| run.f.store.lock().unwrap().failing(op) == 0;
        run.f.store.lock().unwrap().fail(Op::SlotEvents, 1);
        pass(run).await;
        let trail = failing(Op::SlotEvents);
        run.f.store.lock().unwrap().clear_faults();
        run.f.store.lock().unwrap().fail(Op::Workspace, 1);
        pass(run).await;
        let workspace = failing(Op::Workspace);
        run.f.store.lock().unwrap().clear_faults();
        (workspace, trail)
    }

    fn archived(run: &Run) -> usize {
        count(run, |e| matches!(e, TrailEvent::Archived))
    }

    #[tokio::test]
    async fn a_session_record_deleted_by_expiry_gives_one_archived_after_two_passes() {
        let run = expired().await;
        archive(&run.f, workspace(&run));
        pass(&run).await;
        assert_eq!(archived(&run), 1);
        pass(&run).await;
        assert_eq!(archived(&run), 1);
    }

    #[tokio::test]
    async fn a_session_record_deleted_by_a_resume_gives_one_archived_after_two_passes() {
        let run = settled().await;
        let outcome: Result<Unsettled, SessionError> = run
            .f
            .sessions
            .unsettle(
                run.id,
                |_, _| async { panic!("nothing is restored") },
                |_| async { Ok(TerminalId::random()) },
            )
            .await;
        assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
        pass(&run).await;
        assert_eq!(archived(&run), 0);
        archive(&run.f, workspace(&run));
        pass(&run).await;
        assert_eq!(archived(&run), 1);
        pass(&run).await;
        assert_eq!(archived(&run), 1);
    }

    #[tokio::test]
    async fn a_deleted_record_whose_workspace_still_stands_gives_no_archived() {
        let run = expired().await;
        let id = workspace(&run);
        pass(&run).await;
        assert_eq!(archived(&run), 0);
        stand(&run, id);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(archived(&run), 0);
    }

    #[tokio::test]
    async fn a_pruned_trail_gives_no_archived_for_a_deleted_record() {
        let run = expired().await;
        archive(&run.f, workspace(&run));
        pass(&run).await;
        assert_eq!(archived(&run), 1);
        prune_the_trail(&run, run.wall.0.load(Ordering::SeqCst) + 1);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(trail(&run), []);
    }

    #[tokio::test]
    async fn a_deleted_record_with_over_limit_stop_gets_archived_and_no_limit_done() {
        let run = expired().await;
        let over = TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 120,
        };
        note(&run.f, run.schedule, run.slot, T0, over.clone());
        pass(&run).await;
        assert_eq!(trail(&run), [begun(run.id), over.clone()]);
        archive(&run.f, workspace(&run));
        pass(&run).await;
        pass(&run).await;
        assert_eq!(trail(&run), [begun(run.id), over, TrailEvent::Archived]);
        assert_eq!(tried(&run), 0);
    }

    #[tokio::test]
    async fn a_slot_with_two_session_records_gets_one_archived() {
        let run = expired().await;
        let mut second = deleted_record(&run);
        second.body.id = SessionId::random();
        second.body.terminal = TerminalId::random();
        note(&run.f, run.schedule, run.slot, T0, begun(second.body.id));
        write(&run, |_, version| {
            second.version = version;
            AnyRecord::Session(second)
        });
        archive(&run.f, workspace(&run));
        pass(&run).await;
        pass(&run).await;
        assert_eq!(archived(&run), 1);
    }

    #[tokio::test]
    async fn another_machines_deleted_session_record_is_left_to_that_machine() {
        let run = expired().await;
        let (peer, schedule) = (MachineId::random(), ScheduleId::random());
        let mut record = deleted_record(&run);
        record.owner = peer;
        record.version = 1;
        record.body.id = SessionId::random();
        record.body.origin = Some(Origin::Scheduled {
            schedule,
            slot: run.slot,
        });
        let theirs = begun(record.body.id);
        note(&run.f, schedule, run.slot, T0, theirs.clone());
        run.f
            .store
            .lock()
            .unwrap()
            .apply(&AnyRecord::Session(record), peer)
            .unwrap();
        archive(&run.f, workspace(&run));
        pass(&run).await;
        assert_eq!(archived(&run), 1);
        assert_eq!(trail_of(&run.f, schedule, run.slot), [theirs]);
    }

    fn now(run: &Run) -> u64 {
        run.wall.0.load(Ordering::SeqCst)
    }

    fn archived_at(run: &Run) -> Vec<u64> {
        let store = run.f.store.lock().unwrap();
        let events = store.readable_slot_events(run.schedule, run.slot).unwrap();
        events
            .into_iter()
            .filter(|stored| stored.body.event == TrailEvent::Archived)
            .map(|stored| stored.body.at.0)
            .collect()
    }

    fn in_the_digest(run: &Run, from: u64) -> bool {
        let store = run.f.store.lock().unwrap();
        let digest = crate::digest::since(&*store, &[], &BTreeMap::new(), EpochMs(from)).unwrap();
        digest.scheduled.iter().any(|slot| slot.slot == run.slot)
    }

    #[tokio::test]
    async fn a_workspace_archived_before_the_first_pass_does_not_bring_its_slot_into_the_digest() {
        let run = expired().await;
        let last = T0 + MINUTE_MS;
        note(
            &run.f,
            run.schedule,
            run.slot,
            last,
            TrailEvent::Ended { code: Some(0) },
        );
        archive(&run.f, workspace(&run));
        let from = now(&run) - 24 * 60 * MINUTE_MS;
        pass(&run).await;
        assert_eq!(archived_at(&run), [last]);
        assert!(!in_the_digest(&run, from));
        assert!(in_the_digest(&run, T0));
        prune_the_trail(&run, last + 1);
        pass(&run).await;
        assert_eq!(trail(&run), []);
    }

    #[tokio::test]
    async fn a_workspace_archived_between_two_passes_brings_its_slot_into_the_digest() {
        let run = expired().await;
        pass(&run).await;
        let from = now(&run);
        run.wall.advance(MINUTE);
        archive(&run.f, workspace(&run));
        assert!(!in_the_digest(&run, from));
        pass(&run).await;
        assert_eq!(archived_at(&run), [from + MINUTE_MS]);
        assert!(in_the_digest(&run, from));
    }

    #[tokio::test]
    async fn a_refused_archived_is_written_later_with_the_time_of_that_pass() {
        let run = expired().await;
        pass(&run).await;
        archive(&run.f, workspace(&run));
        let db = rusqlite::Connection::open(run.f.data.path().join("foundry.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse_trail BEFORE INSERT ON factory_records
                 WHEN NEW.kind = 'schedule_event'
                 BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();
        pass(&run).await;
        assert_eq!(archived(&run), 0);
        db.execute_batch("DROP TRIGGER refuse_trail").unwrap();
        run.wall.advance(MINUTE);
        pass(&run).await;
        assert_eq!(archived_at(&run), [now(&run)]);
    }

    #[tokio::test]
    async fn a_kept_record_of_the_slot_gives_archived_the_time_of_the_pass() {
        let run = expired().await;
        let mut kept = deleted_record(&run);
        kept.deleted = false;
        kept.body.id = SessionId::random();
        kept.body.terminal = TerminalId::random();
        note(&run.f, run.schedule, run.slot, T0, begun(kept.body.id));
        write(&run, |_, version| {
            kept.version = version;
            AnyRecord::Session(kept)
        });
        archive(&run.f, workspace(&run));
        pass(&run).await;
        assert_eq!(archived_at(&run), [now(&run)]);
    }

    #[tokio::test]
    async fn a_deleted_record_with_an_unreadable_workspace_does_not_stop_the_pass() {
        let run = expired().await;
        archive(&run.f, workspace(&run));
        spoil_the_workspace(&run);
        let schedule = ScheduleId::random();
        let mut owes = deleted_record(&run);
        owes.deleted = false;
        owes.body.id = SessionId::random();
        owes.body.terminal = TerminalId::random();
        owes.body.workspace = WorkspaceId::random();
        owes.body.origin = Some(Origin::Scheduled {
            schedule,
            slot: run.slot,
        });
        let over = TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 120,
        };
        note(&run.f, schedule, run.slot, T0, over.clone());
        write(&run, |_, version| {
            owes.version = version;
            AnyRecord::Session(owes)
        });
        pass(&run).await;
        let done = TrailEvent::LimitDone {
            action: OnLimit::Stop,
        };
        assert_eq!(trail_of(&run.f, schedule, run.slot), [over, done]);
        assert_eq!(archived(&run), 0);
    }

    #[tokio::test]
    async fn a_workspace_seen_standing_only_beside_a_kept_record_gives_the_time_of_the_pass() {
        let run = settled().await;
        let id = stored_workspace(&run);
        stand(&run, id);
        pass(&run).await;
        run.wall.advance(WEEK);
        run.f.sessions.expire_settled().await;
        deleted_record(&run);
        archive(&run.f, id);
        let from = now(&run) - 1;
        pass(&run).await;
        assert_eq!(archived_at(&run), [now(&run)]);
        assert!(in_the_digest(&run, from));
    }

    #[tokio::test]
    async fn a_deleted_record_already_marked_archived_is_not_read_again() {
        let run = expired().await;
        archive(&run.f, workspace(&run));
        pass(&run).await;
        pass(&run).await;
        assert_eq!(archived(&run), 1);
        assert_eq!(reads_in_the_next_pass(&run).await, (false, false));
    }

    #[tokio::test]
    async fn a_deleted_record_whose_trail_was_pruned_is_not_read_again() {
        let run = expired().await;
        archive(&run.f, workspace(&run));
        prune_the_trail(&run, now(&run) + 1);
        pass(&run).await;
        assert_eq!(reads_in_the_next_pass(&run).await, (false, false));
    }

    #[tokio::test]
    async fn a_deleted_record_whose_workspace_stands_has_no_trail_read_and_is_looked_at_again() {
        let run = expired().await;
        stand(&run, workspace(&run));
        pass(&run).await;
        assert_eq!(reads_in_the_next_pass(&run).await, (true, false));
        archive(&run.f, workspace(&run));
        pass(&run).await;
        assert_eq!(archived(&run), 1);
    }

    #[tokio::test]
    async fn deleted_records_in_one_workspace_read_it_once_in_a_pass() {
        let run = expired().await;
        stand(&run, workspace(&run));
        let mut other = deleted_record(&run);
        other.body.id = SessionId::random();
        write(&run, |_, version| {
            other.version = version;
            AnyRecord::Session(other)
        });
        let reads = || {
            run.f
                .sessions
                .inner
                .limit
                .workspace_reads
                .load(Ordering::SeqCst)
        };
        let before = reads();
        pass(&run).await;
        assert_eq!(reads() - before, 1);
        pass(&run).await;
        assert_eq!(reads() - before, 2);
    }

    #[tokio::test]
    async fn a_settled_deleted_record_that_comes_back_is_read_again() {
        let run = expired().await;
        archive(&run.f, workspace(&run));
        pass(&run).await;
        pass(&run).await;
        let mut back = deleted_record(&run);
        assert_eq!(reads_in_the_next_pass(&run).await, (false, false));
        back.deleted = false;
        write(&run, |_, version| {
            back.version = version;
            AnyRecord::Session(back)
        });
        assert_eq!(reads_in_the_next_pass(&run).await, (true, true));
    }

    #[tokio::test]
    async fn a_kept_record_already_marked_archived_is_still_read() {
        let run = settled().await;
        archive(&run.f, stored_workspace(&run));
        pass(&run).await;
        pass(&run).await;
        assert_eq!(archived(&run), 1);
        assert_eq!(reads_in_the_next_pass(&run).await, (true, true));
    }

    #[tokio::test]
    async fn an_unreadable_workspace_of_a_deleted_record_is_warned_about_once() {
        let run = expired().await;
        archive(&run.f, workspace(&run));
        spoil_the_workspace(&run);
        let logs = Logged::default();
        let _capture = logs.capture();
        pass(&run).await;
        pass(&run).await;
        let text = logs.text();
        assert_eq!(text.matches("cannot be read").count(), 1, "{text}");
        stand(&run, workspace(&run));
        pass(&run).await;
        archive(&run.f, workspace(&run));
        pass(&run).await;
        assert_eq!(archived(&run), 1);
    }

    #[tokio::test]
    async fn a_busy_store_ends_the_pass_and_the_next_pass_writes_archived() {
        let run = expired().await;
        let schedule = ScheduleId::random();
        let mut second = deleted_record(&run);
        second.body.id = SessionId::random();
        second.body.origin = Some(Origin::Scheduled {
            schedule,
            slot: run.slot,
        });
        let start = begun(second.body.id);
        note(&run.f, schedule, run.slot, T0, start.clone());
        write(&run, |_, version| {
            second.version = version;
            AnyRecord::Session(second)
        });
        archive(&run.f, workspace(&run));
        run.f.store.lock().unwrap().fail(Op::Workspace, 1);
        pass(&run).await;
        assert_eq!(archived(&run), 0);
        assert_eq!(trail_of(&run.f, schedule, run.slot), vec![start.clone()]);
        pass(&run).await;
        assert_eq!(archived(&run), 1);
        assert_eq!(
            trail_of(&run.f, schedule, run.slot),
            [start, TrailEvent::Archived]
        );
    }
}

#[tokio::test]
async fn another_machines_scheduled_session_is_left_to_that_machine() {
    let run = scheduled().await;
    let (peer, schedule) = (MachineId::random(), ScheduleId::random());
    let mut body = run.f.record(run.id).unwrap().body;
    body.id = SessionId::random();
    body.terminal = TerminalId::random();
    body.workspace = WorkspaceId::random();
    body.state = SessionState::Finished;
    body.origin = Some(Origin::Scheduled {
        schedule,
        slot: run.slot,
    });
    let events = [
        TrailEvent::Started {
            session: body.id,
            limit_minutes: 120,
            on_limit: OnLimit::Stop,
        },
        TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 120,
        },
    ];
    {
        let mut store = run.f.store.lock().unwrap();
        let gone = Record {
            owner: peer,
            version: 1,
            deleted: true,
            body: Workspace {
                id: body.workspace,
                project: ProjectId::random(),
                name: "w".into(),
                branch: "feature".into(),
                base: "main".into(),
                setup: None,
            },
        };
        store.apply(&AnyRecord::Workspace(gone), peer).unwrap();
        let session = Record {
            owner: peer,
            version: 2,
            deleted: false,
            body,
        };
        store.apply(&AnyRecord::Session(session), peer).unwrap();
        for (version, event) in (1..).zip(events.clone()) {
            let record = FactoryRecord {
                owner: peer,
                version,
                body: FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot: run.slot,
                    at: EpochMs(T0),
                    event,
                }),
            };
            store.apply_factory(&record, peer).unwrap();
        }
    }
    pass_time(&run, 240 * MINUTE);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(trail_of(&run.f, schedule, run.slot), events);
    assert_eq!(tried(&run), 0);
}

fn prune_the_trail(run: &Run, before: u64) {
    note(
        &run.f,
        ScheduleId::random(),
        run.slot,
        before,
        TrailEvent::Prompted,
    );
    run.f
        .store
        .lock()
        .unwrap()
        .forget_away_records_before(EpochMs(before))
        .unwrap();
    assert_eq!(trail(run), []);
}

#[tokio::test]
async fn a_session_a_person_prompted_is_not_stopped_once_the_prune_has_deleted_its_trail() {
    let run = scheduled().await;
    working(&run).await;
    note(&run.f, run.schedule, run.slot, T0 + 1, TrailEvent::Prompted);
    pass_time(&run, 91 * 24 * 60 * MINUTE);
    prune_the_trail(&run, T0 + 2);
    pass(&run).await;
    assert_eq!(trail(&run), []);
    assert_eq!(tried(&run), 0);
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_session_reported_under_notify_is_not_reported_again_after_the_prune() {
    let run = scheduled_with(ALIVE, Some((None, Some(OnLimit::Notify)))).await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    assert_eq!(overs(&run).len(), 1);
    pass_time(&run, 91 * 24 * 60 * MINUTE);
    prune_the_trail(&run, T0 + 121 * MINUTE_MS);
    pass(&run).await;
    assert_eq!(trail(&run), []);
}

#[tokio::test]
async fn a_session_whose_over_limit_cannot_be_written_is_left_running_until_it_can() {
    let run = scheduled().await;
    working(&run).await;
    let db = rusqlite::Connection::open(run.f.data.path().join("foundry.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_trail BEFORE INSERT ON factory_records
             WHEN NEW.kind = 'schedule_event'
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
    )
    .unwrap();
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    assert_eq!(tried(&run), 0);
    assert_eq!(overs(&run), []);
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
    db.execute_batch("DROP TRIGGER refuse_trail").unwrap();
    pass(&run).await;
    assert_eq!(overs(&run).len(), 1);
    assert_eq!(tried(&run), 1);
}

fn prompted_after_the_read(run: &Run) {
    let store = run.f.store.clone();
    let (me, schedule, slot) = (run.f.me, run.schedule, run.slot);
    *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
        store
            .lock()
            .unwrap()
            .write_own_factory(
                me,
                FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot,
                    at: EpochMs(T0),
                    event: TrailEvent::Prompted,
                }),
            )
            .unwrap();
    }));
}

#[tokio::test]
async fn a_prompt_that_lands_after_the_pass_read_the_trail_keeps_the_session_running() {
    let run = scheduled().await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    prompted_after_the_read(&run);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    assert_eq!(tried(&run), 0);
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

#[tokio::test]
async fn a_prompt_that_lands_after_the_pass_read_the_trail_ends_the_tries() {
    let run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    prompted_after_the_read(&run);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
}

#[tokio::test]
async fn a_longer_limit_set_after_the_pass_read_the_settings_keeps_the_session_running() {
    let run = scheduled().await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    let store = run.f.store.clone();
    let longer = schedule(run.schedule, Some(240), Some(OnLimit::Stop));
    *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
        let settings = SharedSettings {
            seq: 2,
            schedules: BTreeMap::from([(longer.id, longer)]),
            ..SharedSettings::default()
        };
        assert!(store.lock().unwrap().apply_settings(settings).unwrap());
    }));
    pass(&run).await;
    assert!(overs(&run).is_empty());
    assert_eq!(tried(&run), 0);
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

#[tokio::test]
async fn notify_set_after_the_pass_read_the_settings_notifies_and_does_not_stop() {
    let run = scheduled().await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    let store = run.f.store.clone();
    let notify = schedule(run.schedule, None, Some(OnLimit::Notify));
    *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
        let settings = SharedSettings {
            seq: 2,
            schedules: BTreeMap::from([(notify.id, notify)]),
            ..SharedSettings::default()
        };
        assert!(store.lock().unwrap().apply_settings(settings).unwrap());
    }));
    pass(&run).await;
    assert_eq!(
        overs(&run),
        vec![TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: 120,
        }]
    );
    assert_eq!(tried(&run), 0);
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

fn idle_after_the_read(run: &Run) {
    let live = run.f.sessions.inner.live(run.id).unwrap();
    *run.f.sessions.inner.limit.after_read.lock().unwrap() = Some(Box::pin(async move {
        live.body.lock().await.state = SessionState::Idle;
    }));
}

#[tokio::test]
async fn a_session_that_went_idle_after_the_pass_read_the_store_is_not_stopped() {
    let run = scheduled().await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    idle_after_the_read(&run);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    assert_eq!(tried(&run), 0);
    assert!(run.f.sessions.inner.live(run.id).is_some());
}

#[tokio::test]
async fn a_session_that_goes_idle_while_its_lock_is_held_after_the_read_is_not_stopped() {
    let run = scheduled().await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    idle_after_the_read(&run);
    let live = run.f.sessions.inner.live(run.id).unwrap();
    let held = live.body.lock().await;
    let inner = run.f.sessions.inner.clone();
    let passing = tokio::spawn(async move { inner.limit_pass().await });
    until("the pass to read the store", || {
        run.f
            .sessions
            .inner
            .limit
            .after_read
            .lock()
            .unwrap()
            .is_none()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(held);
    passing.await.unwrap();
    assert_eq!(live.body.lock().await.state, SessionState::Idle);
    assert!(overs(&run).is_empty());
    assert_eq!(tried(&run), 0);
    assert!(run.f.sessions.inner.live(run.id).is_some());
}

#[tokio::test]
async fn a_prompt_written_while_a_retry_waits_for_the_session_ends_the_tries() {
    let run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    pass_time(&run, 120 * MINUTE);
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    let live = run.f.sessions.inner.live(run.id).unwrap();
    let held = live.body.lock().await;
    let inner = run.f.sessions.inner.clone();
    let retry = tokio::spawn(async move { inner.limit_pass().await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!retry.is_finished());
    note(&run.f, run.schedule, run.slot, T0, TrailEvent::Prompted);
    drop(held);
    retry.await.unwrap();
    pass(&run).await;
    pass(&run).await;
    assert_eq!(tried(&run), 1);
    assert_eq!(count(&run, |e| matches!(e, TrailEvent::StopFailed)), 0);
    assert_eq!(run.f.state(run.id), Some(SessionState::Working));
}

pub(super) fn spoil_slot(f: &Fixture, schedule: ScheduleId, slot: EpochMs) {
    let stranger = foundry_proto::ids::MachineId::random();
    let conn = rusqlite::Connection::open(f.data.path().join("foundry.db")).unwrap();
    conn.busy_timeout(Duration::from_secs(5)).unwrap();
    let changed = conn
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
                 VALUES ('schedule_event', ?1, ?2, 1, 'not a record')",
            rusqlite::params![
                format!("{schedule}/{}/{stranger}/1", slot.0),
                stranger.to_string()
            ],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

#[tokio::test]
async fn a_slot_with_a_row_this_build_cannot_read_is_still_stopped_and_so_is_a_clean_one() {
    let run = scheduled_with(ALIVE, None).await;
    let other = run.f.start().await;
    let other_schedule = ScheduleId::random();
    {
        let live = run.f.sessions.inner.live(other).unwrap();
        let mut body = live.body.lock().await;
        body.origin = Some(Origin::Scheduled {
            schedule: other_schedule,
            slot: run.slot,
        });
        run.f.sessions.inner.write(body.clone()).await.unwrap();
    }
    note(
        &run.f,
        other_schedule,
        run.slot,
        T0,
        TrailEvent::Started {
            session: other,
            limit_minutes: 120,
            on_limit: OnLimit::Stop,
        },
    );
    working(&run).await;
    drive(&run.f, other, Event::Hook(state::Hook::SessionStart)).await;
    assert_eq!(
        drive(&run.f, other, Event::Hook(state::Hook::UserPromptSubmit)).await,
        SessionState::Working
    );
    spoil_slot(&run.f, run.schedule, run.slot);
    assert!(
        run.f
            .store
            .lock()
            .unwrap()
            .slot_events(run.schedule, run.slot)
            .is_err()
    );
    stopped_after_the_limit(&run).await;
    run.f.until_state(other, SessionState::Finished).await;
    let stop_done = TrailEvent::LimitDone {
        action: OnLimit::Stop,
    };
    until("the clean slot's limit_done to be written", || {
        trail_of(&run.f, other_schedule, run.slot).contains(&stop_done)
    })
    .await;
    assert!(
        trail_of(&run.f, other_schedule, run.slot).contains(&TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: 120,
        })
    );
}

#[tokio::test]
async fn a_session_the_limit_stopped_resumes_with_its_conversation() {
    let transcript = tempfile::NamedTempFile::new().unwrap();
    let script = format!(
        "- hook: {{event: SessionStart}}\n- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{}'}}\n- wait_input\n",
        transcript.path().display()
    );
    let run = scheduled_with(&script, Some((None, None))).await;
    until("conversation", || {
        run.f
            .record(run.id)
            .and_then(|r| r.body.conversation)
            .is_some()
    })
    .await;
    run.f.until_state(run.id, SessionState::Working).await;
    stopped_after_the_limit(&run).await;
    run.wall.0.store(crate::wall::system_ms(), Ordering::SeqCst);
    std::fs::write(run.f.data.path().join("script.yaml"), ALIVE).unwrap();
    let worktree = run.f.worktree.path().to_path_buf();
    let sessions = &run.f.sessions;
    let outcome = sessions
        .unsettle(
            run.id,
            |_, _| async { panic!("nothing is restored") },
            |resume| async move { sessions.start_resumed(&worktree, &resume).await },
        )
        .await;
    assert!(matches!(outcome, Ok(Unsettled::Started(_))), "{outcome:?}");
    let resumed = run
        .f
        .store
        .lock()
        .unwrap()
        .sessions_of(run.f.me)
        .unwrap()
        .into_iter()
        .find(|r| r.body.resumed_from == Some(run.id))
        .expect("a resumed session");
    assert_eq!(resumed.body.conversation.as_deref(), Some("conv-a"));
}

#[tokio::test]
async fn a_session_this_daemon_started_is_aged_by_the_monotonic_clock_not_the_wall_clock() {
    let run = scheduled().await;
    working(&run).await;
    fail_stops(&run.f.sessions);
    run.wall.advance(1000 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    run.clock.advance(119 * MINUTE);
    pass(&run).await;
    assert!(overs(&run).is_empty());
    run.clock.advance(MINUTE);
    pass(&run).await;
    pass(&run).await;
    assert_eq!(overs(&run).len(), 1);
}

#[tokio::test]
async fn adopt_starts_the_pass_on_its_own_and_drop_aborts_it() {
    let mut run = scheduled().await;
    working(&run).await;
    pass_time(&run, 120 * MINUTE);
    restart(&mut run, |sessions| {
        fail_stops(sessions);
        *sessions.inner.limit.every.lock().unwrap() = Some(Duration::from_millis(20));
    })
    .await;
    until("the pass to write over_limit on its own", || {
        overs(&run).len() == 1
    })
    .await;
    let task = run
        .f
        .sessions
        .inner
        .limit
        .task
        .lock()
        .unwrap()
        .clone()
        .unwrap();
    assert!(!task.is_finished());
    restart(&mut run, |_| {}).await;
    until("the dropped daemon's pass to be aborted", || {
        task.is_finished()
    })
    .await;
}

mod away {
    use foundry_proto::settings::{AwayKind, AwaySettings};

    use super::*;
    use crate::attention::Attention;
    use crate::coordinator::Coordinator;
    use crate::digest::webhook::{Parts, Poster};
    use crate::raise::{Item, Kind};
    use crate::secrets::NOTIFY_WEBHOOK;

    const LIMIT: u32 = 10;

    struct NoDialer;

    impl Dialer for NoDialer {
        fn dial(&self, _machine: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no machine is dialled")) })
        }
    }

    async fn started_with_its_prompt() -> Run {
        let f = Fixture::new(ALIVE).await;
        let clock = Arc::new(FakeClock::new());
        let now = crate::wall::system_ms();
        let wall = Arc::new(Wall(AtomicU64::new(now)));
        let _ = f.sessions.inner.clock.set(clock.clone());
        let _ = f.sessions.inner.wall.set(wall.clone());
        let schedule_id = ScheduleId::random();
        let slot = EpochMs(now - MINUTE_MS);
        set_schedule(
            &f,
            1,
            Some(schedule(schedule_id, Some(LIMIT), Some(OnLimit::Stop))),
        );
        let choice = StartChoice {
            origin: Some(Origin::Scheduled {
                schedule: schedule_id,
                slot,
            }),
            limit_minutes: Some(LIMIT),
            on_limit: Some(OnLimit::Stop),
            ..StartChoice::default()
        };
        let id = f
            .sessions
            .start_chosen(
                WorkspaceId::random(),
                f.worktree.path(),
                MODEL,
                None,
                &choice,
            )
            .await
            .unwrap();
        let run = Run {
            f,
            clock,
            wall,
            id,
            schedule: schedule_id,
            slot,
        };
        until("started to be written", || !trail(&run).is_empty()).await;
        prompt(&run).await;
        run
    }

    async fn prompt(run: &Run) {
        let body = r#"{"hook_event_name":"UserPromptSubmit","session_id":"conv-1","transcript_path":"/t/conv-1.jsonl","prompt":"go"}"#;
        assert_eq!(
            loopback_hook(&run.f, run.id, body).await,
            StatusCode::NO_CONTENT
        );
    }

    fn node(run: &Run) -> (Peers, Arc<Coordinator>, Arc<Attention>) {
        let (me, store) = (run.f.me, run.f.store.clone());
        let peers = Peers::new(me, store.clone(), Arc::new(NoDialer));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        peers.coordinate(coordinator.clone());
        let attention = Attention::new(me, store, peers.clone(), coordinator.clone());
        (peers, coordinator, Arc::new(attention))
    }

    async fn over_limit_items(run: &Run) -> Vec<Item> {
        let (_, _, attention) = node(run);
        let mut items = attention.items().await.unwrap();
        items.retain(|item| item.kind == Kind::ScheduledOverLimit);
        items
    }

    async fn posted(run: &Run) -> Vec<serde_json::Value> {
        let (told, mut posts) = tokio::sync::mpsc::unbounded_channel();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        let hook = Router::new().fallback(move |body: String| {
            told.send(body).unwrap();
            async {}
        });
        let hook = tokio::spawn(async move { axum::serve(listener, hook).await });
        {
            let mut store = run.f.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.machines = vec![Machine {
                id: run.f.me,
                name: "tower".into(),
                address: "100.64.0.7".into(),
                key: Default::default(),
            }];
            held.away = Some(AwaySettings {
                digest_at: "07:30".into(),
                zone: "UTC".into(),
                notify: [AwayKind::ScheduledOverLimit].into(),
            });
            assert!(store.apply_settings(held).unwrap());
        }
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set(NOTIFY_WEBHOOK, &url).unwrap();
        let (peers, coordinator, attention) = node(run);
        let poster = Poster::new(Parts {
            me: run.f.me,
            attention,
            store: run.f.store.clone(),
            peers,
            coordinator,
            secrets,
            wall: run.wall.clone(),
            clock: run.clock.clone(),
            port: 7420,
            within: Duration::from_secs(10),
            statuses: crate::api::factory::believed_statuses,
            failing: Arc::default(),
        });

        tokio::time::pause();
        let poster = tokio::spawn(poster.run());
        let mut bodies = Vec::new();
        while let Ok(body) = tokio::time::timeout(5 * MINUTE, posts.recv()).await {
            bodies.push(serde_json::from_str(&body.unwrap()).unwrap());
        }
        assert!(!poster.is_finished());
        poster.abort();
        hook.abort();
        tokio::time::resume();
        bodies
    }

    #[tokio::test]
    async fn a_scheduled_session_past_its_10_minutes_is_ended_and_its_item_is_posted() {
        let run = started_with_its_prompt().await;
        pass_time(&run, 9 * MINUTE);
        pass(&run).await;
        assert!(overs(&run).is_empty());
        pass_time(&run, MINUTE);
        pass(&run).await;
        run.f.until_state(run.id, SessionState::Finished).await;
        until_done(&run).await;

        let mut held = trail(&run);
        held.retain(|event| !matches!(event, TrailEvent::State { .. }));
        assert!(
            matches!(
                held.as_slice(),
                [
                    TrailEvent::Started {
                        limit_minutes: LIMIT,
                        on_limit: OnLimit::Stop,
                        ..
                    },
                    TrailEvent::FirstPrompt { .. },
                    TrailEvent::OverLimit {
                        action: OnLimit::Stop,
                        limit_minutes: LIMIT,
                    },
                    TrailEvent::Ended { .. },
                    TrailEvent::LimitDone {
                        action: OnLimit::Stop,
                    },
                ]
            ),
            "{held:?}"
        );

        let items = over_limit_items(&run).await;
        assert_eq!(items.len(), 1, "{items:?}");
        let detail = items[0].detail.as_deref().unwrap();
        assert!(detail.starts_with("nightly-deps on "), "{detail}");
        assert!(detail.contains(": stopped after 10 minutes"), "{detail}");

        let posts = posted(&run).await;
        assert_eq!(posts.len(), 1, "{posts:?}");
        assert_eq!(posts[0]["kind"], "scheduled_over_limit");
        assert_eq!(posts[0]["title"], "Scheduled session over its limit");
        assert_eq!(
            posts[0]["what"],
            "The scheduled session of nightly-deps on tower passed its 10-minute limit"
        );
    }

    #[tokio::test]
    async fn a_scheduled_session_a_person_prompts_before_its_limit_is_left_running() {
        let run = started_with_its_prompt().await;
        pass_time(&run, 5 * MINUTE);
        prompt(&run).await;
        assert_eq!(count(&run, |event| *event == TrailEvent::Prompted), 1);
        pass_time(&run, 500 * MINUTE);
        pass(&run).await;
        pass(&run).await;
        assert_eq!(overs(&run), []);
        assert_eq!(done(&run), []);
        assert_eq!(run.f.state(run.id), Some(SessionState::Working));
        assert_eq!(over_limit_items(&run).await, []);
        assert_eq!(posted(&run).await, Vec::<serde_json::Value>::new());
    }
}
