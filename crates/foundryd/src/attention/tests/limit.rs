use super::*;
use crate::store::factory::StoredScheduleEvent;
use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
use foundry_proto::ids::ScheduleId;
use foundry_proto::record::Origin;
use foundry_proto::settings::{Hour, Minute, OnLimit, Schedule, When};

const LIMIT: u32 = 120;
const OVER_AT: u64 = 9_000_000;

struct Case {
    world: World,
    owner: MachineId,
    session: Session,
    schedule: ScheduleId,
    slot: EpochMs,
    trail: Vec<StoredScheduleEvent>,
}

fn schedule(id: ScheduleId, name: &str) -> Schedule {
    Schedule {
        id,
        project: ProjectId::random(),
        base: None,
        name: name.into(),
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
        limit_minutes: Some(LIMIT),
        on_limit: Some(OnLimit::Stop),
        limit_stamp: Stamp::NONE,
    }
}

impl Case {
    fn of(peer: bool, state: SessionState, on_limit: OnLimit) -> Self {
        let mut case = Self::unnamed(peer, state, on_limit);
        let me = case.world.me;
        case.note(
            me,
            1_000,
            TrailEvent::Fired {
                name: "nightly-deps".into(),
            },
        );
        case
    }

    fn unnamed(peer: bool, state: SessionState, on_limit: OnLimit) -> Self {
        let mut world = World::new();
        let owner = if peer { world.peer } else { world.me };
        let mut session = world.session(owner, state);
        let schedule = ScheduleId::random();
        let slot = EpochMs(1_000);
        session.origin = Some(Origin::Scheduled { schedule, slot });
        world.put_session(owner, session.clone(), false);
        let mut case = Self {
            world,
            owner,
            session,
            schedule,
            slot,
            trail: Vec::new(),
        };
        case.by_owner(
            2_000,
            TrailEvent::Started {
                session: case.session.id,
                limit_minutes: LIMIT,
                on_limit,
            },
        );
        case.state(3_000, TrailState::Working, None);
        case
    }

    fn note(&mut self, writer: MachineId, at: u64, event: TrailEvent) {
        let version = self.trail.iter().filter(|e| e.owner == writer).count() as u64 + 1;
        self.trail.push(StoredScheduleEvent {
            owner: writer,
            version,
            body: ScheduleEvent {
                schedule: self.schedule,
                slot: self.slot,
                at: EpochMs(at),
                event,
            },
        });
        self.trail
            .sort_by_key(|e| (e.body.schedule, e.body.slot, e.owner, e.version));
    }

    fn by_owner(&mut self, at: u64, event: TrailEvent) {
        self.note(self.owner, at, event);
    }

    fn state(&mut self, at: u64, to: TrailState, waiting_for: Option<&str>) {
        self.by_owner(
            at,
            TrailEvent::State {
                to,
                waiting_for: waiting_for.map(str::to_owned),
            },
        );
    }

    fn over(&mut self, action: OnLimit) {
        self.by_owner(
            OVER_AT,
            TrailEvent::OverLimit {
                action,
                limit_minutes: LIMIT,
            },
        );
    }

    fn ended(&mut self, state: SessionState) {
        self.by_owner(OVER_AT + 1_000, TrailEvent::Ended { code: Some(0) });
        self.session.state = state;
        let (owner, body) = (self.owner, self.session.clone());
        self.world.put_session(owner, body, false);
    }

    fn close_terminal(&mut self) {
        let (owner, terminal, workspace) =
            (self.owner, self.session.terminal, self.session.workspace);
        self.world
            .terminal(owner, terminal, workspace, Some(Some(0)), true);
    }

    fn items(&self) -> Vec<Item> {
        let fleet = Fleet {
            me: self.world.me,
            accounts: Vec::new(),
            records: self.world.records.clone(),
            settings: self.world.settings.clone(),
            online: self.world.online.clone(),
        };
        limit_items(&fleet, &self.trail)
    }

    fn only(&self) -> Item {
        let items = self.items();
        assert_eq!(items.len(), 1, "{items:?}");
        items.into_iter().next().unwrap()
    }

    fn detail(&self) -> String {
        self.only().detail.expect("a detail")
    }
}

#[test]
fn a_scheduled_session_with_no_over_limit_in_its_trail_raises_nothing() {
    let case = Case::of(false, SessionState::Working, OnLimit::Stop);
    assert_eq!(case.items(), []);
}

#[test]
fn a_stopped_session_is_one_item_of_its_owner_that_says_it_was_stopped() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.by_owner(
        OVER_AT + 500,
        TrailEvent::LimitDone {
            action: OnLimit::Stop,
        },
    );
    case.ended(SessionState::Finished);
    case.close_terminal();
    let item = case.only();
    assert_eq!(item.id, format!("scheduled_over_limit:{}", case.session.id));
    assert_eq!(item.kind, Kind::ScheduledOverLimit);
    assert_eq!(item.machine, case.world.me);
    assert_eq!(item.machine_name, "this-mac");
    assert_eq!(
        item.title.as_deref(),
        Some("Scheduled session over its limit")
    );
    assert_eq!(
        item.detail.as_deref(),
        Some("nightly-deps on this-mac: stopped after 120 minutes; Resume it to carry on")
    );
    assert_eq!(
        item.todo,
        "Resume it from its card, or archive its workspace"
    );
    assert_eq!(item.terminal, None);
}

#[test]
fn a_stopped_session_waiting_on_a_permission_prompt_names_the_tool() {
    let mut case = Case::of(false, SessionState::WaitingForYou, OnLimit::Stop);
    case.state(4_000, TrailState::WaitingForYou, Some("Bash"));
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    assert_eq!(
        case.detail(),
        "nightly-deps on this-mac: stopped after 120 minutes while waiting for \
                 permission to use Bash; Resume it to carry on"
    );
}

#[test]
fn a_stopped_session_waiting_on_a_question_says_so() {
    let mut case = Case::of(false, SessionState::WaitingForYou, OnLimit::Stop);
    case.state(4_000, TrailState::WaitingForYou, Some("AskUserQuestion"));
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    assert_eq!(
        case.detail(),
        "nightly-deps on this-mac: stopped after 120 minutes while waiting for an \
                 answer to a question; Resume it to carry on"
    );
}

#[test]
fn only_the_newest_state_before_over_limit_names_a_tool() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.state(4_000, TrailState::WaitingForYou, Some("Bash"));
    case.state(5_000, TrailState::Working, None);
    case.over(OnLimit::Stop);
    case.state(OVER_AT + 100, TrailState::WaitingForYou, Some("Edit"));
    case.ended(SessionState::Finished);
    assert_eq!(
        case.detail(),
        "nightly-deps on this-mac: stopped after 120 minutes; Resume it to carry on"
    );
}

#[test]
fn a_stop_not_yet_done_says_it_is_stopping_it_and_points_at_its_terminal() {
    let mut case = Case::of(false, SessionState::Stuck, OnLimit::Stop);
    case.over(OnLimit::Stop);
    let item = case.only();
    assert_eq!(
        item.detail.as_deref(),
        Some("nightly-deps on this-mac: stopping it after 120 minutes")
    );
    assert_eq!(item.todo, "Open its terminal and see what it is doing");
    assert_eq!(item.terminal, Some(case.session.terminal));
}

#[test]
fn a_stop_that_failed_says_it_could_not_stop_it() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.by_owner(OVER_AT + 90_000, TrailEvent::StopFailed);
    let item = case.only();
    assert_eq!(
        item.detail.as_deref(),
        Some("nightly-deps on this-mac: could not stop it: it is still running")
    );
    assert_eq!(item.todo, "Open its terminal and see what it is doing");
}

#[test]
fn notify_says_it_is_still_running_then_that_it_ran_past_and_ended() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Notify);
    case.over(OnLimit::Notify);
    case.by_owner(
        OVER_AT + 1,
        TrailEvent::LimitDone {
            action: OnLimit::Notify,
        },
    );
    let item = case.only();
    assert_eq!(
        item.detail.as_deref(),
        Some("nightly-deps on this-mac: still running past 120 minutes")
    );
    assert_eq!(item.todo, "Open its terminal and see what it is doing");
    assert_eq!(item.terminal, Some(case.session.terminal));
    case.ended(SessionState::Finished);
    assert_eq!(
        case.detail(),
        "nightly-deps on this-mac: ran past 120 minutes and ended"
    );
}

#[test]
fn the_item_carries_its_over_limit_at_and_its_sentence() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    let item = case.only();
    assert_eq!(item.raised_at, Some(EpochMs(OVER_AT)));
    assert_eq!(
        item.sentence.as_deref(),
        Some("The scheduled session of nightly-deps on this-mac passed its 120-minute limit")
    );
    assert_eq!(
        serde_json::to_value(item.kind).unwrap(),
        serde_json::to_value(foundry_proto::settings::AwayKind::ScheduledOverLimit).unwrap()
    );
}

#[test]
fn with_no_fired_event_the_name_is_the_schedules_in_the_settings() {
    let mut case = Case::unnamed(false, SessionState::Working, OnLimit::Stop);
    let id = case.schedule;
    case.world
        .settings
        .schedules
        .insert(id, schedule(id, "weekly-audit"));
    case.over(OnLimit::Stop);
    assert_eq!(
        case.detail(),
        "weekly-audit on this-mac: stopping it after 120 minutes"
    );
}

#[test]
fn with_no_name_anywhere_it_is_a_removed_schedule() {
    let mut case = Case::unnamed(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    let item = case.only();
    assert_eq!(
        item.detail.as_deref(),
        Some("a removed schedule on this-mac: stopping it after 120 minutes")
    );
    assert_eq!(
        item.sentence.as_deref(),
        Some(
            "The scheduled session of a removed schedule on this-mac passed its \
                     120-minute limit"
        )
    );
}

#[test]
fn a_session_of_a_peer_is_raised_the_same_with_the_peer_as_its_machine() {
    let mut case = Case::of(true, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    let item = case.only();
    assert_eq!(item.machine, case.world.peer);
    assert_eq!(item.machine_name, "trilogy-mac");
    assert_eq!(
        item.detail.as_deref(),
        Some("nightly-deps on trilogy-mac: stopping it after 120 minutes")
    );
}

#[test]
fn the_item_clears_when_any_machine_resumes_the_session() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    assert_eq!(case.items().len(), 1);
    let peer = case.world.peer;
    let mut resumed = case.world.session(peer, SessionState::Working);
    resumed.resumed_from = Some(case.session.id);
    case.world.put_session(peer, resumed, false);
    assert_eq!(case.items(), []);
}

#[test]
fn the_item_clears_when_the_session_is_prompted() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Notify);
    case.over(OnLimit::Notify);
    assert_eq!(case.items().len(), 1);
    case.by_owner(OVER_AT + 10, TrailEvent::Prompted);
    assert_eq!(case.items(), []);
}

#[test]
fn the_item_clears_when_the_workspace_is_archived() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    assert_eq!(case.items().len(), 1);
    case.by_owner(OVER_AT + 10_000, TrailEvent::Archived);
    assert_eq!(case.items(), []);
}

#[test]
fn the_item_clears_when_the_workspace_record_is_deleted() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    let (owner, workspace) = (case.owner, case.session.workspace);
    case.world.put_workspace(owner, workspace, None, true);
    assert_eq!(case.items(), []);
}

#[test]
fn an_over_limit_seen_twice_is_still_one_item() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.over(OnLimit::Stop);
    assert_eq!(case.items().len(), 1);
}

#[test]
fn the_item_stays_cleared_when_the_resumed_session_is_resumed_again() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    assert_eq!(case.items().len(), 1);
    let me = case.world.me;
    let mut first = case.world.session(me, SessionState::Working);
    first.resumed_from = Some(case.session.id);
    case.world.put_session(me, first.clone(), false);
    let stopped = case.session.clone();
    case.world.put_session(me, stopped, true);
    assert_eq!(case.items(), []);
    let mut second = case.world.session(me, SessionState::Working);
    second.resumed_from = Some(first.id);
    first.resumed_from = None;
    case.world.put_session(me, first, true);
    case.world.put_session(me, second, false);
    assert_eq!(case.items(), []);
}

#[test]
fn the_item_clears_when_the_session_record_is_forgotten_or_expires() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    assert_eq!(case.items().len(), 1);
    let (owner, mut gone) = (case.owner, case.session.clone());
    gone.resumed_from = None;
    case.world.put_session(owner, gone, true);
    assert_eq!(case.items(), []);
}

#[test]
fn the_tool_a_stopped_session_waited_for_is_shown_with_its_secrets_hidden() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.state(
        4_000,
        TrailState::WaitingForYou,
        Some("Fetch https://bot:hunter2@example.com/x"),
    );
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    assert_eq!(
        case.detail(),
        "nightly-deps on this-mac: stopped after 120 minutes while waiting for \
                 permission to use Fetch https://***@example.com/x; Resume it to carry on"
    );
}

#[test]
fn a_session_whose_record_has_not_come_clears_with_the_workspace_it_was_placed_in() {
    let mut case = Case::of(true, SessionState::Working, OnLimit::Stop);
    let me = case.world.me;
    let (session, workspace) = (case.session.id, case.session.workspace);
    case.note(
        me,
        1_500,
        TrailEvent::Placed {
            machine: case.owner,
            workspace,
        },
    );
    case.over(OnLimit::Stop);
    case.world
        .records
        .retain(|r| !matches!(r, AnyRecord::Session(s) if s.body.id == session));
    assert_eq!(case.only().id, format!("scheduled_over_limit:{session}"));
    let owner = case.owner;
    case.world.put_workspace(owner, workspace, None, true);
    assert_eq!(case.items(), []);
}

#[test]
fn a_trail_with_no_started_finds_its_session_by_origin() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    let me = case.world.me;
    case.world.session(me, SessionState::Working);
    case.trail
        .retain(|e| !matches!(e.body.event, TrailEvent::Started { .. }));
    case.over(OnLimit::Stop);
    let item = case.only();
    assert_eq!(item.id, format!("scheduled_over_limit:{}", case.session.id));
    assert_eq!(item.terminal, Some(case.session.terminal));
}

#[test]
fn two_nights_of_one_schedule_are_two_items_and_a_prompt_clears_only_its_own() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    let (monday, first_slot) = (case.session.id, case.slot);
    let me = case.world.me;
    let mut tuesday = case.world.session(me, SessionState::Working);
    let second_slot = EpochMs(86_401_000);
    tuesday.origin = Some(Origin::Scheduled {
        schedule: case.schedule,
        slot: second_slot,
    });
    case.world.put_session(me, tuesday.clone(), false);
    case.slot = second_slot;
    case.by_owner(
        86_402_000,
        TrailEvent::Started {
            session: tuesday.id,
            limit_minutes: LIMIT,
            on_limit: OnLimit::Stop,
        },
    );
    case.by_owner(
        95_000_000,
        TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: LIMIT,
        },
    );
    let id = |session: SessionId| format!("scheduled_over_limit:{session}");
    let read = |case: &Case| -> Vec<(String, Option<EpochMs>)> {
        case.items()
            .into_iter()
            .map(|item| (item.id, item.raised_at))
            .collect()
    };
    assert_eq!(
        read(&case),
        [
            (id(monday), Some(EpochMs(OVER_AT))),
            (id(tuesday.id), Some(EpochMs(95_000_000))),
        ]
    );
    case.slot = first_slot;
    case.by_owner(96_000_000, TrailEvent::Prompted);
    assert_eq!(read(&case), [(id(tuesday.id), Some(EpochMs(95_000_000)))]);
}

#[test]
fn notify_that_ran_past_and_ended_points_at_its_terminal() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Notify);
    case.over(OnLimit::Notify);
    case.ended(SessionState::Finished);
    assert_eq!(
        case.only().todo,
        "Open its terminal and see what it is doing"
    );
}

#[test]
fn a_record_that_ended_with_no_ended_in_the_trail_is_read_as_running() {
    for (action, outcome) in [
        (OnLimit::Stop, "stopping it after 120 minutes"),
        (OnLimit::Notify, "still running past 120 minutes"),
    ] {
        let mut case = Case::of(false, SessionState::Working, action);
        case.over(action);
        case.session.state = SessionState::Finished;
        let (owner, body) = (case.owner, case.session.clone());
        case.world.put_session(owner, body, false);
        assert_eq!(
            case.detail(),
            format!("nightly-deps on this-mac: {outcome}"),
            "{action:?}"
        );
    }
}

fn offline(case: &mut Case) {
    let peer = case.world.peer;
    case.world.online.remove(&peer);
    let online = case.world.online.clone();
    case.world.records = case
        .world
        .records
        .iter()
        .cloned()
        .map(|record| as_seen(record, &online))
        .collect();
}

#[test]
fn an_offline_peers_session_is_raised_from_its_trail() {
    for (action, outcome) in [
        (OnLimit::Stop, "stopping it after 120 minutes"),
        (OnLimit::Notify, "still running past 120 minutes"),
    ] {
        let mut case = Case::of(true, SessionState::Working, action);
        case.over(action);
        offline(&mut case);
        assert_eq!(
            case.detail(),
            format!("nightly-deps on trilogy-mac: {outcome}"),
            "{action:?}"
        );
    }
}

#[test]
fn an_offline_peers_session_that_ended_is_still_raised() {
    let mut case = Case::of(true, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    case.ended(SessionState::Finished);
    offline(&mut case);
    assert_eq!(
        case.detail(),
        "nightly-deps on trilogy-mac: stopped after 120 minutes; Resume it to carry on"
    );
}

#[test]
fn the_item_title_is_the_kinds_title() {
    let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
    case.over(OnLimit::Stop);
    assert_eq!(
        case.only().title.as_deref(),
        Some(crate::raise::title(Kind::ScheduledOverLimit))
    );
}

fn named(store: &mut Store, me: MachineId, peer: MachineId) {
    let mut held = store.settings().unwrap();
    held.seq += 1;
    let machine = |id, name: &str| Machine {
        id,
        name: name.into(),
        address: "100.64.0.1".into(),
        key: Hex::default(),
    };
    held.machines = vec![machine(me, "this-mac"), machine(peer, "trilogy-mac")];
    store.apply_settings(held).unwrap();
}

fn stored_session(owner: MachineId, schedule: ScheduleId, slot: EpochMs) -> AnyRecord {
    AnyRecord::Session(Record {
        owner,
        version: 1,
        deleted: false,
        body: Session {
            id: SessionId::random(),
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "opus".into(),
            state: SessionState::Working,
            origin: Some(Origin::Scheduled { schedule, slot }),
            ..Session::fixture()
        },
    })
}

fn event(
    owner: MachineId,
    version: u64,
    schedule: ScheduleId,
    slot: EpochMs,
    event: TrailEvent,
) -> FactoryRecord {
    FactoryRecord {
        owner,
        version,
        body: FactoryBody::ScheduleEvent(ScheduleEvent {
            schedule,
            slot,
            at: EpochMs(crate::wall::system_ms()),
            event,
        }),
    }
}

fn attention_on(store: Store, me: MachineId) -> (Arc<Mutex<Store>>, Attention) {
    let store = Arc::new(Mutex::new(store));
    let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
    let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
    (store.clone(), Attention::new(me, store, peers, coordinator))
}

fn over_limits(items: Vec<Item>) -> Vec<Item> {
    items
        .into_iter()
        .filter(|i| i.kind == Kind::ScheduledOverLimit)
        .collect()
}

#[tokio::test]
async fn a_peers_session_over_its_limit_is_raised_here_from_the_synced_trail() {
    let data = tempfile::tempdir().unwrap();
    let (me, peer) = (MachineId::random(), MachineId::random());
    let mut store = Store::open(data.path().join("foundry.db")).unwrap();
    named(&mut store, me, peer);
    let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
    let session = stored_session(peer, schedule, slot);
    let AnyRecord::Session(record) = &session else {
        unreachable!()
    };
    let id = record.body.id;
    store.apply(&session, peer).unwrap();
    let trail = [
        TrailEvent::Fired {
            name: "nightly-deps".into(),
        },
        TrailEvent::Started {
            session: id,
            limit_minutes: LIMIT,
            on_limit: OnLimit::Stop,
        },
        TrailEvent::OverLimit {
            action: OnLimit::Stop,
            limit_minutes: LIMIT,
        },
        TrailEvent::Ended { code: Some(0) },
    ];
    for (version, body) in trail.into_iter().enumerate() {
        let record = event(peer, version as u64 + 1, schedule, slot, body);
        store.apply_factory(&record, peer).unwrap();
    }
    let (_store, attention) = attention_on(store, me);
    let items = over_limits(attention.items().await.unwrap());
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.id, format!("scheduled_over_limit:{id}"));
    assert_eq!(item.machine, peer);
    assert_eq!(
        item.detail.as_deref(),
        Some("nightly-deps on trilogy-mac: stopped after 120 minutes; Resume it to carry on")
    );
    assert!(item.raised_at.is_some());
    assert_eq!(
        item.sentence.as_deref(),
        Some("The scheduled session of nightly-deps on trilogy-mac passed its 120-minute limit")
    );
}

#[tokio::test]
async fn an_over_limit_written_after_the_items_were_cached_shows_once_the_revision_moves() {
    let data = tempfile::tempdir().unwrap();
    let (me, peer) = (MachineId::random(), MachineId::random());
    let mut store = Store::open(data.path().join("foundry.db")).unwrap();
    named(&mut store, me, peer);
    let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
    let session = stored_session(me, schedule, slot);
    let AnyRecord::Session(record) = &session else {
        unreachable!()
    };
    let id = record.body.id;
    store.apply(&session, me).unwrap();
    store
        .write_own_factory(
            me,
            FactoryBody::ScheduleEvent(ScheduleEvent {
                schedule,
                slot,
                at: EpochMs(crate::wall::system_ms()),
                event: TrailEvent::Started {
                    session: id,
                    limit_minutes: LIMIT,
                    on_limit: OnLimit::Notify,
                },
            }),
        )
        .unwrap();
    let (store, attention) = attention_on(store, me);
    assert_eq!(over_limits(attention.items().await.unwrap()), []);
    assert_eq!(over_limits(attention.items().await.unwrap()), []);
    store
        .lock()
        .unwrap()
        .write_own_factory(
            me,
            FactoryBody::ScheduleEvent(ScheduleEvent {
                schedule,
                slot,
                at: EpochMs(crate::wall::system_ms()),
                event: TrailEvent::OverLimit {
                    action: OnLimit::Notify,
                    limit_minutes: LIMIT,
                },
            }),
        )
        .unwrap();
    let items = over_limits(attention.items().await.unwrap());
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        items[0].detail.as_deref(),
        Some("a removed schedule on this-mac: still running past 120 minutes")
    );
}

#[tokio::test]
async fn a_trail_row_this_build_cannot_read_leaves_the_items_standing() {
    let data = tempfile::tempdir().unwrap();
    let db = data.path().join("foundry.db");
    let (me, peer) = (MachineId::random(), MachineId::random());
    let mut store = Store::open(db.clone()).unwrap();
    named(&mut store, me, peer);
    let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
    let session = stored_session(me, schedule, slot);
    let AnyRecord::Session(record) = &session else {
        unreachable!()
    };
    let id = record.body.id;
    store.apply(&session, me).unwrap();
    for event in [
        TrailEvent::Started {
            session: id,
            limit_minutes: LIMIT,
            on_limit: OnLimit::Notify,
        },
        TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: LIMIT,
        },
    ] {
        store
            .write_own_factory(
                me,
                FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot,
                    at: EpochMs(crate::wall::system_ms()),
                    event,
                }),
            )
            .unwrap();
    }
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('schedule_event', ?1, ?2, 1, ?3)",
            rusqlite::params![
                format!("{schedule}/{}/{peer}/1", slot.0),
                peer.to_string(),
                "not a record"
            ],
        )
        .unwrap();
    let (_store, attention) = attention_on(store, me);
    let items = over_limits(attention.items().await.unwrap());
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, format!("scheduled_over_limit:{id}"));
}

async fn raised_after(days: u64) -> (SessionId, Vec<Item>) {
    let data = tempfile::tempdir().unwrap();
    let (me, peer) = (MachineId::random(), MachineId::random());
    let mut store = Store::open(data.path().join("foundry.db")).unwrap();
    named(&mut store, me, peer);
    let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
    let session = stored_session(me, schedule, slot);
    let AnyRecord::Session(record) = &session else {
        unreachable!()
    };
    let id = record.body.id;
    store.apply(&session, me).unwrap();
    let at = EpochMs(crate::wall::system_ms() - days * 24 * 60 * 60 * 1_000);
    for event in [
        TrailEvent::Started {
            session: id,
            limit_minutes: LIMIT,
            on_limit: OnLimit::Notify,
        },
        TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: LIMIT,
        },
    ] {
        store
            .write_own_factory(
                me,
                FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot,
                    at,
                    event,
                }),
            )
            .unwrap();
    }
    let (_store, attention) = attention_on(store, me);
    (id, over_limits(attention.items().await.unwrap()))
}

#[tokio::test]
async fn a_trail_older_than_ninety_days_raises_nothing() {
    assert_eq!(raised_after(91).await.1, []);
}

#[tokio::test]
async fn a_trail_of_the_last_ninety_days_still_raises_its_item() {
    let (session, items) = raised_after(89).await;
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, format!("scheduled_over_limit:{session}"));
}
