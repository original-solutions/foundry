use std::time::{Duration, Instant};

use foundry_proto::script::ScriptChange;
use foundry_proto::settings::Project;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::factory::ledger::testing::{open_store, put, run, sync};
use crate::scripts::answer::{Answer, Badge, Tone};
use crate::scripts::listed::changed;
use crate::scripts::package::tests::add_script;
use crate::secrets::MemorySecrets;

const START: u64 = 1_791_108_796_123;
const NAME: &str = "preview-link";
const OTHER: &str = "ticket-note";

type Says = Box<dyn Fn(&Value) -> Result<Answer, Failure> + Send + Sync>;

struct Fake {
    started: Mutex<Vec<(String, String)>>,
    given: Mutex<Vec<Value>>,
    says: Mutex<Says>,
    hangs: AtomicBool,
}

pub(crate) fn shows(text: &str) -> Answer {
    Answer {
        badge: Some(Some(Badge {
            text: text.to_owned(),
            tone: Tone::Good,
        })),
        ..Answer::default()
    }
}

impl Starter for Fake {
    fn start(&self, ask: &Ask, stop: &AtomicBool) -> Ran {
        let input: Value = serde_json::from_slice(&ask.input).unwrap();
        let id = input["event"]["id"].as_str().unwrap().to_owned();
        lock(&self.started).push((ask.manifest.name.clone(), id));
        lock(&self.given).push(input.clone());
        while self.hangs.load(Ordering::SeqCst) {
            if stop.load(Ordering::SeqCst) {
                return Ran {
                    answer: Err(Failure::Stopped),
                    log: String::new(),
                };
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ran {
            answer: lock(&self.says)(&input),
            log: "a line\n".to_owned(),
        }
    }
}

struct Rig {
    me: MachineId,
    project: ProjectId,
    store: Arc<Mutex<Store>>,
    fake: Arc<Fake>,
    held: Arc<AtomicBool>,
    holds: Holds,
    secrets: Arc<MemorySecrets>,
    digest: String,
    home: TempDir,
    runner: Runner,
    _store: TempDir,
}

fn turn_on(id: Uuid, at: u64, digest: &str, events: &[&str], project: ProjectId) -> ScriptChange {
    let mut manifest = crate::scripts::manifest::tests::example();
    manifest["events"] = json!(events);
    ScriptChange::TurnOn {
        id,
        at,
        copy: serde_json::from_value(json!({ "digest": digest, "manifest": manifest })).unwrap(),
        projects: Some(vec![project]),
    }
}

impl Rig {
    fn new(events: &[&str]) -> Self {
        Self::sharing(ProjectId::random(), events)
    }

    fn sharing(project: ProjectId, events: &[&str]) -> Self {
        let (kept, store) = open_store();
        let home = tempfile::tempdir().unwrap();
        let digest = add_script(home.path(), NAME, "0.1.0").digest;
        let secrets = Arc::new(MemorySecrets::default());
        for name in [NAME, OTHER] {
            secrets
                .set(&plugin_secret(name, "PREVIEW_KEY"), "sk-secret")
                .unwrap();
        }
        let fake = Arc::new(Fake {
            started: Mutex::default(),
            given: Mutex::default(),
            says: Mutex::new(Box::new(|input| {
                Ok(shows(input["event"]["event"].as_str().unwrap()))
            })),
            hangs: AtomicBool::new(false),
        });
        let held = Arc::new(AtomicBool::new(true));
        let me = MachineId::random();
        let parts = Parts {
            me,
            store: store.clone(),
            home: home.path().to_owned(),
            secrets: secrets.clone(),
            holds: {
                let held = held.clone();
                Arc::new(move |repo| {
                    (held.load(Ordering::SeqCst) && repo == "rawphp/softfac").then_some(project)
                })
            },
            starter: fake.clone(),
            port: 4747,
        };
        let holds = parts.holds.clone();
        let rig = Self {
            holds,
            me,
            project,
            store,
            fake,
            held,
            secrets,
            digest,
            home,
            runner: Runner::new(parts),
            _store: kept,
        };
        rig.settings(|settings| {
            settings.projects.push(Project {
                id: project,
                name: "Softfac".into(),
                repo: "https://github.com/rawphp/softfac".into(),
            });
        });
        rig.change(
            NAME,
            &turn_on(Uuid::from_u128(1), START, &rig.digest, events, project),
        );
        rig
    }

    fn parts(&self) -> Parts {
        Parts {
            me: self.me,
            store: self.store.clone(),
            home: self.home.path().to_owned(),
            secrets: self.secrets.clone(),
            holds: self.holds.clone(),
            starter: self.fake.clone(),
            port: 4747,
        }
    }

    fn settings(&self, change: impl FnOnce(&mut SharedSettings)) {
        let mut store = lock(&self.store);
        let mut held = store.settings().unwrap();
        held.seq += 1;
        change(&mut held);
        store.apply_settings(held).unwrap();
    }

    fn change(&self, name: &str, change: &ScriptChange) {
        self.settings(|settings| {
            let next = changed(name, settings.scripts.get(name), change).unwrap();
            settings.scripts.insert(name.to_owned(), next);
        });
    }

    fn line(&self, version: u64, issue: u64, ms: u64, event: &str) -> String {
        self.line_of(self.me, version, 1, issue, ms, event)
    }

    fn line_of(
        &self,
        owner: MachineId,
        version: u64,
        generation: u64,
        issue: u64,
        ms: u64,
        event: &str,
    ) -> String {
        let (name, data) = match event {
            "run.claimed" => (
                "claimed",
                json!({ "machine": "mac-mini", "github_user": "octocat" }),
            ),
            "build.started" => ("session_launched", json!({ "thread_id": "thr_1" })),
            "build.pull_request" => (
                "pr_opened",
                json!({ "pr": 12, "url": "https://github.com/rawphp/softfac/pull/12" }),
            ),
            _ => unreachable!(),
        };
        let of = run(issue);
        put(
            &self.store,
            owner,
            version,
            &of,
            generation,
            ms,
            name,
            data,
            None,
        );
        format!("{of}/{owner}/{version}")
    }

    fn look(&mut self, now: u64) {
        self.runner.look(EpochMs(now), true, false).unwrap();
    }

    fn done(&self) {
        let until = Instant::now() + Duration::from_secs(10);
        while !self
            .runner
            .going
            .iter()
            .all(|going| going.thread.is_finished())
        {
            assert!(Instant::now() < until, "a script's thread does not end");
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn settle(&mut self, now: u64) {
        self.look(now);
        while !self.runner.idle() {
            self.done();
            self.look(now);
        }
    }

    fn started(&self) -> Vec<String> {
        lock(&self.fake.started)
            .iter()
            .map(|(_, id)| id.clone())
            .collect()
    }

    fn starts_reach(&self, count: usize) {
        let until = Instant::now() + Duration::from_secs(10);
        while self.started().len() < count {
            assert!(Instant::now() < until, "only {:?} started", self.started());
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn says(&self, says: impl Fn(&Value) -> Result<Answer, Failure> + Send + Sync + 'static) {
        *lock(&self.fake.says) = Box::new(says);
    }

    fn fails(&self) {
        self.says(|_| Err(Failure::Exited(Some(1))));
    }

    fn hang(&self, on: bool) {
        self.fake.hangs.store(on, Ordering::SeqCst);
    }

    fn records(&self, issue: u64) -> Vec<(MachineId, ScriptRun)> {
        of_script(&lock(&self.store), NAME, &run(issue)).unwrap()
    }

    fn entry(&self) -> Uuid {
        lock(&self.store).settings().unwrap().scripts[NAME].projects[&self.project].id
    }

    fn badge(&self, issue: u64) -> Option<String> {
        Standing(&self.records(issue))
            .badge(self.entry())
            .map(|badge| badge.text.clone())
    }

    fn tries(&self, issue: u64, id: &str) -> u32 {
        Standing(&self.records(issue))
            .tries(self.entry(), id)
            .map_or(0, |tries| tries.count)
    }

    fn drops(&self, issue: u64) -> Vec<(String, String)> {
        Standing(&self.records(issue))
            .dropped()
            .into_iter()
            .map(|drop| (drop.id.clone(), drop.reason.clone()))
            .collect()
    }
}

const PULL: &str = "build.pull_request";
const ALL: [&str; 3] = ["run.claimed", "build.started", PULL];

mod shown;

mod which_events {
    use super::*;

    #[test]
    fn an_event_the_script_asks_for_is_given_once_and_its_answer_is_kept() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START + 1, "run.claimed");
        let id = rig.line(2, 7, START + 2, PULL);
        rig.settle(START + 10);
        rig.settle(START + 5000);
        assert_eq!(rig.started(), [id]);
        assert_eq!(rig.badge(7).as_deref(), Some(PULL));
        let given = lock(&rig.fake.given)[0].clone();
        assert_eq!(given["contract"], 1);
        assert_eq!(given["event"]["project"], "Softfac");
        assert_eq!(given["settings"], json!({ "days": 7, "size": "Small" }));
    }

    #[test]
    fn nothing_from_before_it_was_turned_on_is_given() {
        let mut rig = Rig::new(&ALL);
        rig.line(1, 7, START - 1, "run.claimed");
        let at = rig.line(2, 7, START, "build.started");
        rig.settle(START + 10);
        assert_eq!(rig.started(), [at]);
    }

    #[test]
    fn events_of_one_run_go_one_at_a_time_in_the_ledgers_order() {
        let mut rig = Rig::new(&ALL);
        let ids = [
            rig.line(1, 7, START + 3, "run.claimed"),
            rig.line(2, 7, START + 2, "build.started"),
            rig.line(3, 7, START + 1, PULL),
        ];
        rig.hang(true);
        rig.look(START + 10);
        rig.look(START + 11);
        rig.starts_reach(1);
        assert_eq!(rig.runner.going.len(), 1);
        rig.hang(false);
        rig.settle(START + 12);
        assert_eq!(rig.started(), ids);
        assert_eq!(rig.badge(7).as_deref(), Some(PULL));
    }

    #[test]
    fn a_later_event_waits_while_an_earlier_one_is_tried_again() {
        let mut rig = Rig::new(&ALL);
        let first = rig.line(1, 7, START + 1, "run.claimed");
        rig.line(2, 7, START + 2, PULL);
        rig.fails();
        rig.settle(START + 10);
        rig.settle(START + 11);
        assert_eq!(rig.started(), [first]);
    }

    #[test]
    fn at_most_two_starts_of_one_script_go_at_once_over_all_runs() {
        let mut rig = Rig::new(&[PULL]);
        for issue in 1..=3 {
            rig.line(issue, issue, START + issue, PULL);
        }
        rig.hang(true);
        rig.look(START + 10);
        rig.look(START + 11);
        assert_eq!(rig.runner.going.len(), 2);
        rig.hang(false);
        rig.settle(START + 12);
        assert_eq!(rig.started().len(), 3);
    }

    #[test]
    fn two_scripts_do_not_wait_for_each_other() {
        let mut rig = Rig::new(&[PULL]);
        let digest = add_script(rig.home.path(), OTHER, "0.1.0").digest;
        let mut other = turn_on(Uuid::from_u128(9), START, &digest, &[PULL], rig.project);
        if let ScriptChange::TurnOn { copy, .. } = &mut other {
            copy.manifest.name = OTHER.to_owned();
        }
        rig.change(OTHER, &other);
        for issue in 1..=2 {
            rig.line(issue, issue, START + issue, PULL);
        }
        rig.hang(true);
        rig.look(START + 10);
        assert_eq!(rig.runner.going.len(), 4);
        rig.hang(false);
        rig.settle(START + 11);
    }

    #[test]
    fn a_line_that_syncs_late_is_given_though_later_ones_have_gone() {
        let mut rig = Rig::new(&ALL);
        let later = rig.line_of(MachineId::random(), 5, 2, 7, START + 9, PULL);
        rig.settle(START + 10);
        let late = rig.line_of(MachineId::random(), 1, 1, 7, START + 1, "run.claimed");
        rig.settle(START + 20);
        assert_eq!(rig.started(), [later, late]);
        assert_eq!(rig.badge(7).as_deref(), Some(PULL));
    }

    #[test]
    fn a_line_older_than_a_day_is_dropped_and_not_given() {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START + 1, PULL);
        rig.settle(START + 1 + DAY);
        assert!(rig.started().is_empty());
        assert_eq!(rig.drops(7), [(id, "it waited 24 hours".to_owned())]);
    }

    #[test]
    fn a_line_a_moment_short_of_a_day_old_is_given() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START + 1, PULL);
        rig.settle(START + DAY);
        assert_eq!(rig.started().len(), 1);
    }
}

mod who_starts {
    use super::*;

    #[test]
    fn a_machine_that_does_not_act_starts_none() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START + 1, PULL);
        rig.runner.look(EpochMs(START + 10), false, false).unwrap();
        assert!(rig.runner.idle() && rig.started().is_empty());
        rig.settle(START + 11);
        assert_eq!(rig.started().len(), 1);
    }

    #[test]
    fn a_project_whose_lease_is_not_held_waits_for_it() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START + 1, PULL);
        rig.held.store(false, Ordering::SeqCst);
        rig.settle(START + 10);
        assert!(rig.started().is_empty());
        rig.held.store(true, Ordering::SeqCst);
        rig.settle(START + 11);
        assert_eq!(rig.started().len(), 1);
    }

    #[test]
    fn another_project_is_never_given_to_it() {
        let mut rig = Rig::new(&[PULL]);
        let elsewhere = ProjectId::random();
        let on = turn_on(Uuid::from_u128(2), START, &rig.digest, &[PULL], elsewhere);
        rig.change(NAME, &on);
        rig.line(1, 7, START + 1, PULL);
        rig.settle(START + 10);
        assert!(rig.started().is_empty());
        assert!(rig.records(7).is_empty());
    }

    #[test]
    fn a_script_that_is_off_is_not_started() {
        let mut rig = Rig::new(&[PULL]);
        rig.change(NAME, &ScriptChange::TurnOff);
        rig.line(1, 7, START + 1, PULL);
        rig.settle(START + 10);
        assert!(rig.started().is_empty());
    }

    #[test]
    fn a_machine_without_the_secret_leaves_the_event_waiting() {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START + 1, PULL);
        let secret = plugin_secret(NAME, "PREVIEW_KEY");
        rig.secrets.remove(&secret).unwrap();
        rig.settle(START + 10);
        assert!(rig.started().is_empty());
        assert_eq!(rig.tries(7, &id), 0);
        rig.secrets.set(&secret, "sk-2").unwrap();
        rig.settle(START + 11);
        assert_eq!(rig.started(), [id]);
    }

    #[test]
    fn a_machine_that_holds_another_digest_leaves_the_event_waiting() {
        let mut rig = Rig::new(&[PULL]);
        let on = turn_on(Uuid::from_u128(2), START, "another", &[PULL], rig.project);
        rig.settings(|settings| {
            settings.scripts.clear();
        });
        rig.change(NAME, &on);
        rig.line(1, 7, START + 1, PULL);
        rig.settle(START + 10);
        assert!(rig.started().is_empty());
    }
}

mod tries {
    use super::*;

    #[test]
    fn a_failed_start_is_tried_five_times_one_two_four_and_eight_minutes_apart() {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START, PULL);
        rig.fails();
        let mut now = START + 10;
        rig.settle(now);
        for (count, minutes) in [(1, 1), (2, 2), (3, 4), (4, 8)] {
            assert_eq!(rig.tries(7, &id), count);
            rig.settle(now + minutes * MINUTE - 1);
            assert_eq!(rig.started().len(), count as usize);
            now += minutes * MINUTE;
            rig.settle(now);
            assert_eq!(rig.started().len(), count as usize + 1);
        }
        assert_eq!(rig.drops(7), [(id, "it exited with 1".to_owned())]);
        rig.settle(now + 60 * MINUTE);
        assert_eq!(rig.started().len(), 5);
    }

    #[test]
    fn the_event_after_a_dropped_one_goes() {
        let mut rig = Rig::new(&ALL);
        rig.line(1, 7, START, "run.claimed");
        let next = rig.line(2, 7, START + 1, PULL);
        rig.fails();
        for minutes in [0, 1, 3, 7, 15] {
            rig.settle(START + 10 + minutes * MINUTE);
        }
        assert_eq!(rig.started().len(), 6);
        assert_eq!(rig.started().last(), Some(&next));
    }

    #[test]
    fn the_try_is_in_the_record_while_the_script_runs() {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START, PULL);
        rig.hang(true);
        rig.look(START + 10);
        assert_eq!(rig.tries(7, &id), 1);
        let running = rig.records(7)[0].1.entry.as_ref().unwrap().running.clone();
        assert_eq!(running.unwrap().event, id);
        rig.hang(false);
        rig.settle(START + 11);
    }

    fn stopped_by(stop: impl FnOnce(&mut Rig), again: impl FnOnce(&mut Rig)) {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START, PULL);
        rig.hang(true);
        rig.look(START + 10);
        rig.starts_reach(1);
        stop(&mut rig);
        rig.done();
        rig.hang(false);
        rig.runner.look(EpochMs(START + 12), true, true).unwrap();
        assert_eq!(rig.tries(7, &id), 0);
        assert!(
            rig.records(7)[0]
                .1
                .entry
                .as_ref()
                .unwrap()
                .running
                .is_none()
        );
        again(&mut rig);
        rig.settle(START + 13);
        assert_eq!(rig.started().len(), 2);
        assert!(rig.badge(7).is_some());
    }

    #[test]
    fn a_start_a_lost_lease_stopped_is_not_a_try() {
        stopped_by(
            |rig| {
                rig.held.store(false, Ordering::SeqCst);
                rig.look(START + 11);
            },
            |rig| rig.held.store(true, Ordering::SeqCst),
        );
    }

    #[test]
    fn a_start_safe_mode_stopped_is_not_a_try() {
        stopped_by(
            |rig| rig.runner.look(EpochMs(START + 11), true, true).unwrap(),
            |_| {},
        );
    }

    #[test]
    fn a_start_a_new_version_stopped_is_not_a_try() {
        stopped_by(
            |rig| {
                let digest = add_script(rig.home.path(), NAME, "0.2.0").digest;
                let ScriptChange::TurnOn { copy, .. } =
                    turn_on(Uuid::nil(), 0, &digest, &[PULL], rig.project)
                else {
                    unreachable!()
                };
                let next = ScriptChange::UseVersion {
                    id: Uuid::from_u128(5),
                    at: START + 11,
                    copy,
                };
                rig.change(NAME, &next);
                rig.runner.look(EpochMs(START + 11), true, true).unwrap();
            },
            |_| {},
        );
    }

    #[test]
    fn a_start_that_answered_before_the_stop_was_seen_counts() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START, PULL);
        rig.look(START + 10);
        rig.done();
        rig.runner.look(EpochMs(START + 11), true, true).unwrap();
        assert_eq!(rig.badge(7).as_deref(), Some(PULL));
    }

    #[test]
    fn turning_it_off_and_on_again_does_not_give_what_was_waiting() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START, PULL);
        rig.fails();
        rig.settle(START + 10);
        rig.change(NAME, &ScriptChange::TurnOff);
        rig.look(START + 11);
        let again = turn_on(
            Uuid::from_u128(3),
            START + 12,
            &rig.digest,
            &[PULL],
            rig.project,
        );
        rig.change(NAME, &again);
        rig.settle(START + 5 * MINUTE);
        assert_eq!(rig.started().len(), 1);
        assert!(rig.drops(7).is_empty());
    }
}

mod versions {
    use super::*;

    fn version(rig: &Rig, id: u128, events: &[&str]) -> ScriptChange {
        let digest = add_script(rig.home.path(), NAME, &format!("0.{id}.0")).digest;
        let ScriptChange::TurnOn { copy, .. } =
            turn_on(Uuid::nil(), 0, &digest, events, rig.project)
        else {
            unreachable!()
        };
        ScriptChange::UseVersion {
            id: Uuid::from_u128(id),
            at: START + 20,
            copy,
        }
    }

    #[test]
    fn a_new_version_gets_what_the_old_one_left_with_five_tries_of_its_own() {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START, PULL);
        rig.fails();
        rig.settle(START + 10);
        rig.settle(START + 10 + MINUTE);
        assert_eq!(rig.tries(7, &id), 2);
        rig.change(NAME, &version(&rig, 2, &[PULL]));
        rig.settle(START + 11 + MINUTE);
        assert_eq!(rig.tries(7, &id), 1);
        assert_eq!(rig.started().len(), 3);
    }

    #[test]
    fn a_new_version_is_not_given_what_the_old_one_answered_or_dropped() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START, PULL);
        rig.settle(START + 10);
        rig.change(NAME, &version(&rig, 2, &[PULL]));
        rig.settle(START + 21);
        assert_eq!(rig.started().len(), 1);
        assert_eq!(rig.badge(7), None);
    }

    #[test]
    fn a_new_version_gets_a_line_of_the_old_ones_time_that_syncs_late() {
        let mut rig = Rig::new(&[PULL]);
        rig.settle(START + 10);
        rig.change(NAME, &version(&rig, 2, &[PULL]));
        rig.settle(START + 21);
        let id = rig.line(1, 7, START + 5, PULL);
        rig.settle(START + 22);
        assert_eq!(rig.started(), [id]);
    }

    #[test]
    fn an_event_only_the_new_version_asks_for_counts_from_the_change() {
        let mut rig = Rig::new(&[PULL]);
        rig.change(NAME, &version(&rig, 2, &ALL));
        rig.line(1, 7, START + 19, "run.claimed");
        let after = rig.line(2, 7, START + 20, "build.started");
        rig.settle(START + 21);
        assert_eq!(rig.started(), [after]);
    }
}

mod more_machines {
    use super::*;

    fn pair(events: &[&str]) -> (Rig, Rig) {
        let first = Rig::new(events);
        let second = Rig::sharing(first.project, events);
        (first, second)
    }

    fn sync_all(from: &Rig, to: &Rig) {
        sync(&from.store, from.me, &to.store);
    }

    #[test]
    fn a_takeover_goes_on_with_the_count_of_tries() {
        let (mut first, mut second) = pair(&[PULL]);
        let id = first.line(1, 7, START, PULL);
        first.fails();
        second.fails();
        first.settle(START + 10);
        first.settle(START + 10 + MINUTE);
        sync_all(&first, &second);
        second.settle(START + 11 + MINUTE);
        assert!(second.started().is_empty(), "its wait goes on too");
        second.settle(START + 10 + 3 * MINUTE);
        assert_eq!(second.tries(7, &id), 3);
        second.settle(START + 10 + 7 * MINUTE);
        second.settle(START + 10 + 15 * MINUTE);
        assert_eq!(second.started().len(), 3);
        assert_eq!(second.drops(7).len(), 1);
    }

    #[test]
    fn an_older_machine_that_comes_back_does_not_hide_the_newer_badge() {
        let (mut first, mut second) = pair(&ALL);
        let claimed = first.line(1, 7, START, "run.claimed");
        first.settle(START + 10);
        assert_eq!(first.badge(7).as_deref(), Some("run.claimed"));
        let newer = second.line_of(first.me, 2, 1, 7, START + 1, PULL);
        second.settle(START + 20);
        assert_eq!(second.started(), std::slice::from_ref(&newer));
        sync_all(&first, &second);
        sync_all(&second, &first);
        for rig in [&first, &second] {
            assert_eq!(rig.badge(7).as_deref(), Some(PULL));
            let records = rig.records(7);
            assert!(Standing(&records).settled(&claimed) && Standing(&records).settled(&newer));
        }
    }

    #[test]
    fn a_digest_is_the_same_with_what_a_script_showed_as_without_it() {
        let mut rig = Rig::new(&ALL);
        rig.line(1, 7, START, "run.claimed");
        rig.line(2, 7, START + 1, PULL);
        put(
            &rig.store,
            rig.me,
            3,
            &run(7),
            1,
            START + 2,
            "stuck",
            json!({ "reason": "the suite failed" }),
            None,
        );
        let digest = |rig: &Rig| {
            let store = lock(&rig.store);
            let digest =
                crate::digest::since(&*store, &[], &BTreeMap::new(), EpochMs(START - 1)).unwrap();
            serde_json::to_string(&digest).unwrap()
        };
        let before = digest(&rig);
        assert!(before.contains("rawphp/softfac"), "{before}");
        rig.says(|_| Ok(shows("words of a script")));
        rig.settle(START + 10);
        assert_eq!(rig.badge(7).as_deref(), Some("words of a script"));
        assert_eq!(digest(&rig), before);
    }

    #[test]
    fn a_badge_that_was_taken_away_stays_away() {
        let (mut first, mut second) = pair(&ALL);
        first.line(1, 7, START, "run.claimed");
        first.settle(START + 10);
        second.line_of(first.me, 2, 1, 7, START + 1, PULL);
        second.says(|_| {
            Ok(Answer {
                badge: Some(None),
                ..Answer::default()
            })
        });
        second.settle(START + 20);
        sync_all(&first, &second);
        sync_all(&second, &first);
        assert_eq!((first.badge(7), second.badge(7)), (None, None));
    }

    #[test]
    fn an_answer_that_syncs_after_another_machine_dropped_the_event_takes_it_off() {
        let (mut first, mut second) = pair(&[PULL]);
        let id = first.line(1, 7, START, PULL);
        second.line_of(first.me, 1, 1, 7, START, PULL);
        first.settle(START + 10);
        second.settle(START + DAY);
        assert_eq!(second.drops(7).len(), 1);
        sync_all(&first, &second);
        assert!(second.drops(7).is_empty());
        assert!(Standing(&second.records(7)).settled(&id));
    }
}

mod after_the_daemon_ended {
    use super::*;

    fn next_daemon(rig: &mut Rig) {
        let old = &rig.runner.parts;
        let parts = Parts {
            me: old.me,
            store: old.store.clone(),
            home: old.home.clone(),
            secrets: old.secrets.clone(),
            holds: old.holds.clone(),
            starter: old.starter.clone(),
            port: old.port,
        };
        rig.runner = Runner::new(parts);
    }

    #[test]
    fn a_start_that_was_cut_off_counts_as_a_try_and_goes_again_after_its_wait() {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START, PULL);
        rig.hang(true);
        rig.look(START + 10);
        rig.starts_reach(1);
        next_daemon(&mut rig);
        rig.hang(false);
        rig.runner.cut_off(EpochMs(START + 20)).unwrap();
        assert!(
            rig.records(7)[0]
                .1
                .entry
                .as_ref()
                .unwrap()
                .running
                .is_none()
        );
        assert_eq!(rig.tries(7, &id), 1);
        rig.settle(START + 19 + MINUTE);
        assert_eq!(rig.started().len(), 1);
        rig.settle(START + 20 + MINUTE);
        assert_eq!(rig.started().len(), 2);
        assert!(rig.badge(7).is_some());
        let kept = starts::last(rig.home.path(), NAME).unwrap();
        assert_eq!(
            kept[1].ended.as_ref().unwrap().outcome,
            Outcome::Failed(CUT_OFF.to_owned())
        );
    }

    #[test]
    fn a_script_that_ends_the_daemon_each_time_is_started_five_times_and_no_more() {
        let mut rig = Rig::new(&[PULL]);
        let id = rig.line(1, 7, START, PULL);
        rig.hang(true);
        let mut now = START;
        for count in 1..=8 {
            now += 10 * MINUTE;
            rig.look(now);
            rig.starts_reach(count.min(5));
            next_daemon(&mut rig);
            rig.runner.cut_off(EpochMs(now + 1)).unwrap();
        }
        rig.hang(false);
        assert_eq!(rig.started().len(), 5);
        assert_eq!(rig.drops(7), [(id, CUT_OFF.to_owned())]);
    }
}

mod what_the_machine_keeps {
    use super::*;

    #[test]
    fn each_start_is_kept_with_what_started_it_its_answer_and_its_log() {
        let mut rig = Rig::new(&ALL);
        let first = rig.line(1, 7, START, "run.claimed");
        rig.settle(START + 10);
        rig.fails();
        rig.line(2, 7, START + 1, PULL);
        rig.settle(START + 20);
        let kept = starts::last(rig.home.path(), NAME).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(
            (kept[1].event_id.as_str(), kept[1].event.as_str()),
            (first.as_str(), "run.claimed")
        );
        let ended = kept[1].ended.as_ref().unwrap();
        assert_eq!(ended.log, "a line\n");
        assert_eq!(
            ended.outcome,
            Outcome::Answered(json!({ "badge": { "text": "run.claimed", "tone": "good" } }))
        );
        assert_eq!(
            kept[0].ended.as_ref().unwrap().outcome,
            Outcome::Failed("it exited with 1".to_owned())
        );
    }

    #[test]
    fn a_script_that_hangs_does_not_hold_up_a_look_or_the_store() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START, PULL);
        rig.hang(true);
        rig.look(START + 10);
        rig.starts_reach(1);
        assert!(rig.store.try_lock().is_ok());
        rig.look(START + 11);
        assert!(!rig.runner.idle());
        rig.hang(false);
        rig.settle(START + 12);
    }

    #[test]
    fn no_way_to_fail_adds_a_line_to_the_runs_ledger() {
        let mut rig = Rig::new(&[PULL]);
        rig.line(1, 7, START, PULL);
        let ledger = |rig: &Rig| lock(&rig.store).run_events(&run(7)).unwrap();
        let before = ledger(&rig);
        let ways: [fn() -> Failure; 5] = [
            || Failure::NoAnswer(1),
            || Failure::Exited(Some(1)),
            || Failure::TooLong,
            || Failure::KeeperEnded,
            || Failure::NotStarted,
        ];
        let mut now = START + 10;
        for (tried, way) in ways.into_iter().enumerate() {
            rig.says(move |_| Err(way()));
            rig.settle(now);
            assert_eq!(rig.started().len(), tried + 1);
            assert_eq!(ledger(&rig), before);
            now += 8 * MINUTE;
        }
        rig.settle(now);
        assert_eq!(rig.drops(7).len(), 1);
        assert_eq!(ledger(&rig), before);
    }
}

mod safe_mode {
    use foundry_proto::settings::{SettingKey, Stamp, StampKey};

    use super::*;
    use crate::script_runs::items::Items;
    use crate::script_runs::looks::Turn;
    use crate::scripts::safe_mode::{Told, asks, told};

    struct Case {
        rig: Rig,
        turn: Turn,
        here: Arc<AtomicBool>,
    }

    impl Case {
        fn new() -> Self {
            let rig = Rig::new(&ALL);
            let here = Arc::new(AtomicBool::new(false));
            let turn = Turn::new(rig.parts(), Arc::new(Items::default()), here.clone());
            Self { rig, turn, here }
        }

        fn look(&mut self, now: u64) -> Option<bool> {
            let sent = self.turn.look(EpochMs(now), true).unwrap();
            sent.map(|wish| wish.on)
        }

        fn stopped_reaches(&mut self, now: u64) {
            let until = Instant::now() + Duration::from_secs(10);
            while !self.here.load(Ordering::SeqCst) {
                assert!(Instant::now() < until, "the script does not stop");
                self.look(now);
            }
        }

        fn told(&self) -> Told {
            told(self.rig.home.path())
        }

        fn fleet(&self, stopped: bool, seq: u64) -> Stamp {
            let by = self.rig.me;
            let stamp = Stamp { seq, by };
            self.rig.settings(|settings| {
                settings.scripts_stopped = stopped;
                settings
                    .stamps
                    .insert(StampKey::Setting(SettingKey::ScriptsStopped), stamp);
            });
            stamp
        }
    }

    #[test]
    fn it_stops_what_runs_here_before_the_fleet_has_answered_and_off_gives_the_event_again() {
        let mut case = Case::new();
        let id = case.rig.line(1, 7, START + 1, "run.claimed");
        case.rig.hang(true);
        case.look(START + 10);
        case.rig.starts_reach(1);
        let on = asks(case.rig.home.path(), true).unwrap();
        assert_eq!(case.look(START + 11), Some(true));
        case.stopped_reaches(START + 12);
        assert_eq!(case.rig.tries(7, &id), 0);
        let told = case.told();
        assert_eq!(
            (told.wish, told.here, told.accepted),
            (Some(on.id), true, false)
        );
        case.turn.answered(on.id, Err("no link is open".to_owned()));
        assert_eq!(case.told().refused.as_deref(), Some("no link is open"));
        assert_eq!(case.look(START + 13), Some(true));
        let stamp = case.fleet(true, 40);
        case.turn.answered(on.id, Ok(stamp));
        assert_eq!(case.look(START + 14), None);
        assert!(case.told().accepted && case.told().refused.is_none());
        assert_eq!(case.rig.started().len(), 1);

        case.rig.hang(false);
        let off = asks(case.rig.home.path(), false).unwrap();
        assert_eq!(case.look(START + 15), Some(false));
        assert!(
            case.here.load(Ordering::SeqCst),
            "the fleet is still stopped"
        );
        assert!(!case.told().here);
        let stamp = case.fleet(false, 41);
        case.turn.answered(off.id, Ok(stamp));
        case.look(START + 16);
        assert!(!case.here.load(Ordering::SeqCst));
        assert!(case.told().here && case.told().accepted);
        case.rig.starts_reach(2);
        assert_eq!(case.rig.started(), [id.clone(), id]);
    }

    #[test]
    fn a_later_change_by_another_machine_ends_the_switch_made_here() {
        let mut case = Case::new();
        let on = asks(case.rig.home.path(), true).unwrap();
        case.look(START + 1);
        case.turn.answered(
            on.id,
            Ok(Stamp {
                seq: 40,
                by: case.rig.me,
            }),
        );
        case.look(START + 2);
        assert!(
            !case.told().accepted,
            "the copy here is older than the edit"
        );
        assert!(case.here.load(Ordering::SeqCst));
        case.fleet(false, 41);
        case.look(START + 3);
        assert!(case.told().accepted);
        assert!(!case.here.load(Ordering::SeqCst));
    }

    #[test]
    fn the_fleets_switch_stops_scripts_on_a_machine_that_was_not_asked() {
        let mut case = Case::new();
        case.rig.line(1, 7, START + 1, "run.claimed");
        case.fleet(true, 40);
        assert_eq!(case.look(START + 10), None);
        assert!(case.here.load(Ordering::SeqCst));
        assert_eq!(case.rig.started(), Vec::<String>::new());
    }

    #[test]
    fn a_machine_that_has_not_confirmed_is_named() {
        let mut case = Case::new();
        let other = MachineId::random();
        case.rig.settings(|settings| {
            for (id, name) in [(case.rig.me, "here"), (other, "studio")] {
                settings.machines.push(
                    serde_json::from_value(json!({
                        "id": id, "name": name, "address": "100.64.0.1", "port": 4747
                    }))
                    .unwrap(),
                );
            }
        });
        asks(case.rig.home.path(), true).unwrap();
        case.look(START + 1);
        assert_eq!(case.told().unconfirmed, ["studio"]);
        asks(case.rig.home.path(), false).unwrap();
        case.look(START + 2);
        assert_eq!(case.told().unconfirmed, Vec::<String>::new());
    }

    #[test]
    fn a_daemon_that_starts_finds_the_switch_and_starts_nothing() {
        let case = Case::new();
        case.rig.line(1, 7, START + 1, "run.claimed");
        asks(case.rig.home.path(), true).unwrap();
        let here = Arc::new(AtomicBool::new(false));
        let mut next = Turn::new(case.rig.parts(), Arc::new(Items::default()), here.clone());
        next.look(EpochMs(START + 10), true).unwrap();
        assert!(here.load(Ordering::SeqCst));
        assert_eq!(case.rig.started(), Vec::<String>::new());
    }
}

mod attention {
    use std::collections::BTreeSet;

    use super::*;
    use crate::raise::{Fleet, Item, Kind, Source};
    use crate::script_runs::items::Items;

    fn items(rig: &Rig, acting: bool) -> Vec<Item> {
        let items = Items::default();
        let settings = lock(&rig.store).settings_shared().unwrap();
        items
            .read(&rig.store, rig.home.path(), &settings, acting)
            .unwrap();
        items.items(&Fleet {
            me: rig.me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: (*settings).clone(),
            online: BTreeSet::new(),
        })
    }

    fn of(rig: &Rig, kind: Kind) -> Option<Item> {
        items(rig, true).into_iter().find(|item| item.kind == kind)
    }

    #[test]
    fn three_failures_in_a_row_raise_one_item_and_a_good_answer_clears_it() {
        let mut rig = Rig::new(&ALL);
        rig.line(1, 7, START + 1, "run.claimed");
        rig.fails();
        let mut now = START + 10;
        for _ in 0..2 {
            rig.settle(now);
            now += 5 * MINUTE;
        }
        assert!(items(&rig, true).is_empty());
        rig.settle(now);
        let item = of(&rig, Kind::ScriptFailing).unwrap();
        assert_eq!(item.id, format!("script_failing:{NAME}"));
        assert_eq!(
            item.detail.as_deref(),
            Some("preview-link failed three times in a row: it exited with 1")
        );
        assert_eq!(item.raised_at, Some(EpochMs(now)));
        assert!(items(&rig, false).is_empty());
        rig.says(|_| Ok(shows("up")));
        rig.settle(now + 5 * MINUTE);
        assert!(items(&rig, true).is_empty());
    }

    #[test]
    fn dropped_events_stand_until_dismissed_and_another_drop_raises_them_again() {
        let mut rig = Rig::new(&ALL);
        rig.line(1, 7, START + 1, "run.claimed");
        rig.line(1, 8, START + 1, "run.claimed");
        rig.held.store(false, Ordering::SeqCst);
        rig.settle(START + 10);
        rig.held.store(true, Ordering::SeqCst);
        let first = START + DAY + 10;
        rig.settle(first);
        let item = of(&rig, Kind::ScriptDropped).unwrap();
        assert_eq!(item.card(), format!("script_dropped:{NAME}@{first}"));
        let said = item.detail.clone().unwrap();
        for run in ["rawphp/softfac#7", "rawphp/softfac#8"] {
            assert!(
                said.contains(&format!("run.claimed of {run} (it waited 24 hours)")),
                "{said}"
            );
        }

        rig.line(2, 7, first, "build.started");
        rig.settle(first + 1);
        assert_eq!(rig.badge(7).as_deref(), Some("build.started"));
        assert_eq!(of(&rig, Kind::ScriptDropped), Some(item.clone()));
        rig.change(NAME, &ScriptChange::TurnOff);
        assert_eq!(of(&rig, Kind::ScriptDropped), Some(item.clone()));
        rig.change(
            NAME,
            &turn_on(Uuid::from_u128(2), first, &rig.digest, &ALL, rig.project),
        );
        assert_eq!(of(&rig, Kind::ScriptDropped), Some(item.clone()));

        rig.settings(|settings| {
            settings.dismissed.insert(item.card().to_owned());
        });
        assert_eq!(of(&rig, Kind::ScriptDropped), Some(item));
        rig.line(2, 8, first + 1, "build.started");
        rig.held.store(false, Ordering::SeqCst);
        rig.settle(first + 2);
        rig.held.store(true, Ordering::SeqCst);
        let second = first + DAY + 10;
        rig.settle(second);
        let again = of(&rig, Kind::ScriptDropped).unwrap();
        assert_eq!(again.card(), format!("script_dropped:{NAME}@{second}"));
        let said = again.detail.unwrap();
        assert!(
            said.contains("build.started") && !said.contains("run.claimed"),
            "{said}"
        );

        rig.settings(|settings| {
            settings.scripts.remove(NAME);
        });
        assert!(items(&rig, true).is_empty());
    }
}

mod removed {
    use super::*;

    #[test]
    fn a_script_taken_off_this_machine_is_stopped_and_its_event_waits() {
        let mut rig = Rig::new(&ALL);
        let id = rig.line(1, 7, START + 1, "run.claimed");
        rig.hang(true);
        rig.look(START + 10);
        rig.starts_reach(1);
        crate::checks::kept::remove(rig.home.path(), NAME).unwrap();
        rig.settle(START + 11);
        assert_eq!(rig.tries(7, &id), 0);
        assert_eq!(rig.started(), [id]);
    }
}
