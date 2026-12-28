//! Fleet tests of the firing loop: the acting machine fires a slot once, and a machine that
//! takes the role after a gap, on a copy from before it, fires nothing for that slot.
//!
//! Tokio time is one clock for the whole fleet here, so a machine's sleep is modelled as its loop
//! stopping and starting again: the hold it meets on waking is the start hold. The other way in,
//! a loop that runs through the sleep and sees the gap on the clock that counts through it, is
//! covered by the unit tests in `schedule.rs`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use foundry_proto::ids::{MachineId, ProjectId, ScheduleId};
use foundry_proto::settings::{Edit, Hour, Minute, Project, Schedule, When};
use foundry_proto::units::EpochMs;
use foundryd::api::Api;
use foundryd::coordinator::Coordinator;
use foundryd::sessions::{self, Sessions};
use foundryd::sync::OFFLINE_AFTER;
use foundryd::terminals::Terminals;
use foundryd::wall::WallClock;
use foundryd::workspaces::Workspaces;
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::*;

const WAIT: Duration = Duration::from_secs(120);

/// One wall clock for the whole fleet, which the test sets.
struct FakeWall(AtomicU64);

impl WallClock for FakeWall {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Milliseconds since the epoch of an RFC 3339 instant.
fn ms(text: &str) -> u64 {
    text.parse::<jiff::Timestamp>()
        .unwrap()
        .as_millisecond()
        .try_into()
        .unwrap()
}

/// Gives `daemon` a coordinator that reads `wall`, as the daemon gives its coordinator the
/// clock it gives the loop. Call it before the test first awaits.
fn coordinate_on(daemon: &mut Daemon, wall: &Arc<FakeWall>) -> Arc<Coordinator> {
    let coordinator = Arc::new(
        Coordinator::new(daemon.id, daemon.store.clone(), daemon.peers.clone())
            .with_wall_clock(Arc::clone(wall) as _),
    );
    daemon.peers.coordinate(coordinator.clone());
    daemon.coordinator = Some(coordinator.clone());
    coordinator
}

/// The API of `daemon`, whose placement queue the loop puts its runs in. No session starts:
/// nothing here places a waiting request.
fn api_of(daemon: &Daemon) -> (TempDir, Api) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let terminals = Arc::new(Terminals::new(
        daemon.id,
        daemon.store.clone(),
        &data,
        data.join("foundry-holder"),
    ));
    let workspaces = Arc::new(Workspaces::new(
        daemon.id,
        daemon.store.clone(),
        &data,
        terminals.clone(),
    ));
    let sessions = Arc::new(Sessions::new(
        daemon.id,
        daemon.store.clone(),
        terminals.clone(),
        &data,
        sessions::Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["false".into()],
            claude_json: data.join(".claude.json"),
            hook_port: 9,
            gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            sandbox: None,
        },
    ));
    let api = Api::new(
        daemon.store.clone(),
        daemon.peers.clone(),
        terminals,
        workspaces,
        sessions,
        Vec::new(),
    );
    (dir, api)
}

/// The firing loop of one machine, stopped when dropped.
struct Firing(JoinHandle<()>);

impl Drop for Firing {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn fire(coordinator: &Arc<Coordinator>, api: &Api, wall: &Arc<FakeWall>) -> Firing {
    Firing(tokio::spawn(foundryd::schedule::run(
        coordinator.clone(),
        api.peers.me(),
        api.store.clone(),
        api.placements.clone(),
        Arc::clone(wall) as Arc<dyn WallClock>,
    )))
}

async fn acting_becomes(coordinator: &Coordinator, want: MachineId) {
    let start = Instant::now();
    while coordinator.acting().await.unwrap() != want {
        assert!(start.elapsed() <= WAIT, "{want} did not take the role");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn names(api: &Api) -> Vec<String> {
    api.placements.list().into_iter().map(|r| r.name).collect()
}

/// Machine 0 is first in priority and sleeps over a slot that machine 1 fires: its loop stops,
/// and starts again when it wakes. When it wakes it believes it acts, on its copy from before it
/// slept, until the link to machine 1 is back; the role then comes to it with machine 1's fired
/// slot, and it fires nothing for that slot.
#[tokio::test(start_paused = true)]
async fn a_machine_that_takes_the_role_after_a_gap_fires_nothing_for_a_slot_already_fired() {
    let slot = ms("2026-12-01T09:00:00+10:00");
    let wall = Arc::new(FakeWall(AtomicU64::new(slot - 60 * 60_000)));
    let mut fleet = Fleet::start(2);
    let (sleeper, other) = (fleet.daemons[0].id, fleet.daemons[1].id);
    let first = coordinate_on(&mut fleet.daemons[0], &wall);
    let second = coordinate_on(&mut fleet.daemons[1], &wall);
    let (_first_dir, first_api) = api_of(&fleet.daemons[0]);
    let (_second_dir, second_api) = api_of(&fleet.daemons[1]);
    until(WAIT, "both machines online", || {
        fleet.daemons.iter().all(|d| d.peers.online().len() == 2)
    })
    .await;
    acting_becomes(&first, sleeper).await;
    acting_becomes(&second, sleeper).await;

    // The sleeper makes a project and a daily schedule, an hour before the slot.
    let project = Project {
        id: ProjectId(uuid::Uuid::from_u128(7)),
        name: "portal".into(),
        repo: "https://example.invalid/portal.git".into(),
    };
    first
        .edit(Edit::SetProject {
            project: project.clone(),
        })
        .await
        .unwrap();
    let id = ScheduleId::random();
    first
        .edit(Edit::CreateSchedule {
            schedule: Schedule {
                id,
                project: project.id,
                base: None,
                name: "nightly-deps".into(),
                model: "opus".into(),
                prompt: "Sweep the dependencies.".into(),
                when: When::Day {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                zone: "Australia/Brisbane".into(),
                paused: false,
                armed: EpochMs(0),
                fired: None,
                effort: None,
                limit_minutes: None,
                on_limit: None,
                limit_stamp: foundry_proto::settings::Stamp::NONE,
            },
        })
        .await
        .unwrap();
    until(WAIT, "the schedule reaches both", || {
        fleet.daemons[1].settings().schedules.contains_key(&id)
    })
    .await;

    // Both run their loops; nothing is due yet.
    let first_firing = fire(&first, &first_api, &wall);
    let _second_firing = fire(&second, &second_api, &wall);
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(names(&first_api).is_empty() && names(&second_api).is_empty());

    // The sleeper sleeps: its loop stops and its links drop. The other takes the role,
    // the slot comes, and the other fires it once.
    drop(first_firing);
    fleet.cut(0);
    acting_becomes(&second, other).await;
    wall.0.store(slot + 30_000, Ordering::SeqCst);
    until(WAIT, "the other machine fires the slot", || {
        !names(&second_api).is_empty()
    })
    .await;
    assert_eq!(names(&second_api), ["nightly-deps-261201-0900"]);
    assert_eq!(
        fleet.daemons[1].settings().schedules[&id].fired,
        Some(EpochMs(slot))
    );
    assert_eq!(fleet.daemons[0].settings().schedules[&id].fired, None);
    tokio::time::sleep(OFFLINE_AFTER * 2).await;

    // The sleeper wakes. For 20 seconds its link is not back: it believes it acts, on a copy
    // with the slot not fired. Then the link is back and the role comes to it.
    let _first_firing = fire(&first, &first_api, &wall);
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(first.acting().await.unwrap(), sleeper);
    assert_eq!(fleet.daemons[0].settings().schedules[&id].fired, None);
    fleet.heal(0);
    acting_becomes(&second, sleeper).await;
    until(WAIT, "the fired slot reaches the sleeper", || {
        fleet.daemons[0].settings().schedules[&id].fired == Some(EpochMs(slot))
    })
    .await;

    // Well past the hold, the slot was placed once, by the machine that fired it.
    tokio::time::sleep(Duration::from_secs(120)).await;
    assert_eq!(first.acting().await.unwrap(), sleeper);
    assert!(names(&first_api).is_empty(), "{:?}", names(&first_api));
    assert_eq!(names(&second_api), ["nightly-deps-261201-0900"]);
    assert_eq!(
        fleet.daemons[0].settings().schedules[&id].fired,
        Some(EpochMs(slot))
    );
}
