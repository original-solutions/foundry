pub mod shape;

#[cfg(test)]
mod digest {
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
    use foundry_proto::factory::{FactoryBody, FactoryRecord, FactoryStatus, RunId, StuckCode};
    use foundry_proto::hex::Hex;
    use foundry_proto::ids::{
        MachineId, ProjectId, ScheduleId, SessionId, TerminalId, WorkspaceId,
    };
    use foundry_proto::record::{AnyRecord, Origin, Record, Session};
    use foundry_proto::settings::{
        Hour, Machine, Minute, OnLimit, Project, Schedule, SharedSettings, Stamp, When,
    };
    use foundry_proto::state::SessionState;
    use foundry_proto::units::EpochMs;
    use serde_json::{Value, json};

    use super::shape::{self, Digest, DigestRun, DigestSlot, SlotEnd, SlotLimit, SlotWedged};
    use super::since;
    use crate::factory::ledger::testing::{T0, open_store, put};
    use crate::raise::{Item, Kind};
    use crate::store::Store;

    const FROM: EpochMs = EpochMs(T0);
    const BEFORE: u64 = T0 - 60_000;
    const AFTER: u64 = T0 + 60_000;

    struct Night {
        _data: tempfile::TempDir,
        store: Arc<Mutex<Store>>,
        me: MachineId,
        version: Cell<u64>,
        status: BTreeMap<ProjectId, (MachineId, FactoryStatus)>,
    }

    impl Night {
        fn new() -> Self {
            let (data, store) = open_store();
            Self {
                _data: data,
                store,
                me: MachineId::random(),
                version: Cell::new(0),
                status: BTreeMap::new(),
            }
        }

        fn settings(&self, change: impl FnOnce(&mut SharedSettings)) {
            let mut store = self.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            change(&mut held);
            store.apply_settings(held).unwrap();
        }

        fn project(&self, name: &str) -> ProjectId {
            let id = ProjectId::random();
            self.settings(|s| {
                s.projects.push(Project {
                    id,
                    name: name.into(),
                    repo: format!("https://github.com/o/{name}.git"),
                });
            });
            id
        }

        fn schedule(&self, project: ProjectId, name: &str) -> ScheduleId {
            let id = ScheduleId::random();
            self.settings(|s| {
                s.schedules.insert(
                    id,
                    Schedule {
                        id,
                        project,
                        base: None,
                        name: name.into(),
                        model: "sonnet".into(),
                        prompt: "update the dependencies".into(),
                        when: When::Day {
                            hour: Hour::new(9).unwrap(),
                            minute: Minute::new(0).unwrap(),
                        },
                        zone: "Australia/Brisbane".into(),
                        paused: false,
                        armed: EpochMs(1),
                        fired: None,
                        effort: None,
                        limit_minutes: None,
                        on_limit: None,
                        limit_stamp: Stamp::NONE,
                    },
                );
            });
            id
        }

        fn next_version(&self) -> u64 {
            self.version.set(self.version.get() + 1);
            self.version.get()
        }

        fn run(&self, run: &RunId, ms: u64, event: &str, data: Value) {
            self.caused(run, ms, event, data, None);
        }

        fn caused(&self, run: &RunId, ms: u64, event: &str, data: Value, cause: Option<Value>) {
            let version = self.next_version();
            put(
                &self.store,
                self.me,
                version,
                run,
                1,
                ms,
                event,
                data,
                cause,
            );
        }

        fn trail(&self, schedule: ScheduleId, slot: u64, at: u64, event: TrailEvent) {
            self.trail_at(self.next_version(), schedule, slot, at, event);
        }

        fn trail_at(
            &self,
            version: u64,
            schedule: ScheduleId,
            slot: u64,
            at: u64,
            event: TrailEvent,
        ) {
            let record = FactoryRecord {
                owner: self.me,
                version,
                body: FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot: EpochMs(slot),
                    at: EpochMs(at),
                    event,
                }),
            };
            let mut store = self.store.lock().unwrap();
            store.apply_factory(&record, self.me).unwrap();
        }

        fn session(&self, origin: Option<Origin>) -> (SessionId, TerminalId) {
            let (id, terminal) = (SessionId::random(), TerminalId::random());
            let owner = self.me;
            let mut store = self.store.lock().unwrap();
            store
                .write_own(|version| {
                    AnyRecord::Session(Record {
                        owner,
                        version,
                        deleted: false,
                        body: Session {
                            id,
                            workspace: WorkspaceId::random(),
                            terminal,
                            model: "sonnet".into(),
                            state: SessionState::WaitingForYou,
                            name: None,
                            since: None,
                            folder: None,
                            conversation: None,
                            transcript: None,
                            resumed_from: None,
                            account: None,
                            run: None,
                            origin,
                        },
                    })
                })
                .unwrap();
            (id, terminal)
        }

        fn item(&self, id: &str, kind: Kind, project: Option<ProjectId>) -> Item {
            Item {
                id: id.into(),
                kind,
                project,
                machine: self.me,
                machine_name: "studio".into(),
                what: "something".into(),
                title: None,
                detail: None,
                todo: "look".into(),
                terminal: None,
                issue_url: None,
                pr_url: None,
                retryable: false,
                approved_at: None,
            }
        }

        fn holds(&mut self, project: ProjectId, ready: Value) {
            let status = serde_json::from_value(json!({
                "project": project, "pass": 41, "holds": true, "generation": 3,
                "not_holding": null, "idle": null, "owner_ignored": false,
                "ready": ready, "feedback_waiting": [], "runs": [], "held_up": [],
                "gate_infra": [], "finished": [], "foreign": [], "credential": null,
            }))
            .unwrap();
            self.status.insert(project, (self.me, status));
        }

        fn digest(&self, attention: &[Item]) -> Digest {
            self.digest_from(attention, FROM)
        }

        fn digest_from(&self, attention: &[Item], from: EpochMs) -> Digest {
            since(&self.store.lock().unwrap(), attention, &self.status, from).unwrap()
        }

        fn slot(&self, schedule: ScheduleId, slot: u64) -> DigestSlot {
            let digest = self.digest(&[]);
            let mut held = digest.scheduled.into_iter();
            held.find(|s| s.schedule == schedule && s.slot == EpochMs(slot))
                .expect("the slot is listed")
        }
    }

    fn run_of(repo: &str, issue: u64, attempt: u32) -> RunId {
        RunId::new(&format!("o/{repo}"), issue, attempt).unwrap()
    }

    fn pr_open() -> Value {
        json!({ "from": "building", "to": "pr-open" })
    }

    fn finished(pr_end: &str, pr_url: Option<&str>) -> Value {
        json!({
            "outcome": "pr-open", "total_ms": 1, "gate_attempts": 1, "review_cycles": 0,
            "pr_url": pr_url, "pr_end": pr_end,
        })
    }

    fn issues(runs: &[DigestRun]) -> Vec<(&str, u64, u32)> {
        runs.iter()
            .map(|r| (r.project_name.as_str(), r.issue, r.run.attempt()))
            .collect()
    }

    fn fired(name: &str) -> TrailEvent {
        TrailEvent::Fired { name: name.into() }
    }

    fn state(to: TrailState, waiting_for: Option<&str>) -> TrailEvent {
        TrailEvent::State {
            to,
            waiting_for: waiting_for.map(Into::into),
        }
    }

    #[test]
    fn since_is_the_function_the_daily_post_takes() {
        let _: shape::Since = since;
    }

    #[test]
    fn a_night_with_no_records_is_empty_and_echoes_from() {
        let night = Night::new();
        night.project("alpha");
        let digest = night.digest(&[]);
        assert_eq!(digest.from, FROM);
        assert_eq!(
            serde_json::to_value(&digest).unwrap(),
            json!({
                "from": T0, "needs_you": [], "wedged_runs": [], "wedged_slots": [], "ready": [],
                "merged": [], "merged_by_factory": [], "held": [], "ended": [], "scheduled": [],
            })
        );
    }

    #[test]
    fn needs_you_is_every_item_by_project_name_then_as_the_list_has_them() {
        let night = Night::new();
        let (zeta, alpha) = (night.project("zeta"), night.project("alpha"));
        let items = [
            night.item("a", Kind::SessionWaiting, None),
            night.item("b", Kind::SessionWaiting, Some(zeta)),
            night.item("c", Kind::RunStuck, Some(alpha)),
            night.item("d", Kind::RunStuck, Some(zeta)),
            night.item("e", Kind::GatewayUnhealthy, Some(alpha)),
            night.item("f", Kind::GatewayUnhealthy, Some(ProjectId::random())),
        ];
        let digest = night.digest(&items);
        let ids: Vec<&str> = digest
            .needs_you
            .iter()
            .map(|n| n.item.id.as_str())
            .collect();
        assert_eq!(ids, ["c", "e", "b", "d", "a", "f"]);
        assert_eq!(digest.needs_you[0].item, items[2]);
    }

    #[test]
    fn a_waiting_scheduled_session_says_what_it_waits_for() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let (_, scheduled) = night.session(Some(Origin::Scheduled {
            schedule,
            slot: EpochMs(BEFORE),
        }));
        let (_, by_hand) = night.session(None);
        night.trail_at(
            9,
            schedule,
            BEFORE,
            BEFORE,
            state(TrailState::WaitingForYou, Some("the newest question")),
        );
        night.trail_at(
            4,
            schedule,
            BEFORE,
            AFTER,
            state(TrailState::WaitingForYou, Some("an older question")),
        );
        night.trail_at(
            11,
            schedule,
            BEFORE,
            AFTER,
            state(TrailState::Working, None),
        );
        night.trail_at(
            12,
            schedule,
            AFTER,
            AFTER,
            state(TrailState::WaitingForYou, Some("another slot's question")),
        );
        let waiting = |id: &str, kind, terminal| Item {
            terminal: Some(terminal),
            ..night.item(id, kind, None)
        };
        let digest = night.digest(&[
            waiting("a", Kind::SessionWaiting, scheduled),
            waiting("b", Kind::SessionWaiting, by_hand),
            waiting("c", Kind::SessionWaiting, TerminalId::random()),
            waiting("d", Kind::SessionStuck, scheduled),
        ]);
        let said: Vec<Option<&str>> = digest
            .needs_you
            .iter()
            .map(|n| n.waiting_for.as_deref())
            .collect();
        assert_eq!(said, [Some("the newest question"), None, None, None]);
    }

    #[test]
    fn a_run_stuck_after_from_is_wedged_with_its_code_and_the_first_line_of_its_newest_reason() {
        let night = Night::new();
        let project = night.project("alpha");
        let run = run_of("alpha", 7, 2);
        night.run(
            &run,
            BEFORE,
            "session_launched",
            json!({ "title": "Fix the parser" }),
        );
        night.run(
            &run,
            BEFORE,
            "step_changed",
            json!({ "step": "stuck-stop {\"code\":\"session-gone\",\"stop\":{\"reason\":\"x\"}}" }),
        );
        night.run(
            &run,
            AFTER + 5,
            "stuck",
            json!({ "reason": "the first stop" }),
        );
        night.run(
            &run,
            AFTER,
            "stuck",
            json!({ "reason": "the session is gone\nand its terminal" }),
        );
        let digest = night.digest(&[]);
        assert_eq!(
            digest.wedged_runs,
            [DigestRun {
                project,
                project_name: "alpha".into(),
                run,
                issue: 7,
                title: Some("Fix the parser".into()),
                issue_url: "https://github.com/o/alpha/issues/7".into(),
                pr_url: None,
                code: Some(StuckCode::SessionGone),
                reason: Some("the session is gone".into()),
                squash: None,
            }]
        );
        assert!(digest.ready.is_empty() && digest.ended.is_empty() && digest.merged.is_empty());
    }

    #[test]
    fn a_run_stuck_before_from_and_still_stuck_is_only_what_needs_you() {
        let night = Night::new();
        let project = night.project("alpha");
        for (issue, ms) in [(7, BEFORE), (8, T0)] {
            let run = run_of("alpha", issue, 1);
            night.run(&run, ms, "stuck", json!({ "reason": "old" }));
        }
        let digest = night.digest(&[night.item("run_stuck:7", Kind::RunStuck, Some(project))]);
        assert_eq!(digest.wedged_runs, []);
        assert_eq!(digest.needs_you.len(), 1);
        assert_eq!(digest.needs_you[0].item.kind, Kind::RunStuck);
    }

    #[test]
    fn a_run_that_reached_pr_open_twice_after_from_is_ready_once_with_its_newest_pr() {
        let night = Night::new();
        night.project("alpha");
        let run = run_of("alpha", 7, 1);
        let opened = |pr: u64| json!({ "pr": pr, "url": format!("https://pr/{pr}") });
        night.run(&run, AFTER, "pr_opened", opened(1));
        night.run(&run, AFTER, "state_changed", pr_open());
        night.run(
            &run,
            AFTER,
            "state_changed",
            json!({ "from": "pr-open", "to": "building" }),
        );
        night.run(&run, AFTER, "pr_opened", opened(2));
        night.run(&run, AFTER, "state_changed", pr_open());
        let building = run_of("alpha", 8, 1);
        night.run(
            &building,
            AFTER,
            "state_changed",
            json!({ "from": "triage", "to": "building" }),
        );
        let digest = night.digest(&[]);
        assert_eq!(issues(&digest.ready), [("alpha", 7, 1)]);
        assert_eq!(digest.ready[0].pr_url.as_deref(), Some("https://pr/2"));
        assert_eq!(digest.ready[0].code, None);
        assert_eq!(digest.ready[0].reason, None);
    }

    #[test]
    fn a_run_ready_before_from_and_merged_after_is_merged_and_not_ready() {
        let night = Night::new();
        night.project("alpha");
        let by_person = run_of("alpha", 7, 1);
        let by_factory = run_of("alpha", 8, 1);
        let long_merged = run_of("alpha", 9, 1);
        for run in [&by_person, &by_factory, &long_merged] {
            night.run(run, BEFORE, "state_changed", pr_open());
            night.run(
                run,
                BEFORE,
                "pr_opened",
                json!({ "pr": 1, "url": "https://pr/opened" }),
            );
        }
        night.run(
            &by_factory,
            BEFORE,
            "step_changed",
            json!({ "step": "merge-recorded aaaa111 bbbb222" }),
        );
        night.run(
            &by_person,
            BEFORE,
            "step_changed",
            json!({ "step": "merge-recorded-not aaaa111 bbbb222" }),
        );
        let merged = finished("merged", Some("https://pr/finished"));
        night.run(&by_person, AFTER, "finished", merged.clone());
        night.run(&by_factory, AFTER, "finished", merged.clone());
        night.run(&long_merged, BEFORE, "finished", merged);
        let digest = night.digest(&[]);
        assert_eq!(digest.ready, []);
        assert_eq!(digest.ended, []);
        assert_eq!(issues(&digest.merged), [("alpha", 7, 1)]);
        assert_eq!(
            digest.merged[0].pr_url.as_deref(),
            Some("https://pr/finished")
        );
        assert_eq!(digest.merged[0].squash, None);
        assert_eq!(issues(&digest.merged_by_factory), [("alpha", 8, 1)]);
        assert_eq!(
            digest.merged_by_factory[0].squash.as_deref(),
            Some("bbbb222")
        );
    }

    #[test]
    fn a_closed_pull_request_and_a_closed_issue_each_end_without_a_merge() {
        let night = Night::new();
        night.project("alpha");
        night.run(
            &run_of("alpha", 7, 1),
            AFTER,
            "finished",
            finished("closed", None),
        );
        let abandoned = json!({
            "outcome": "stuck", "total_ms": 1, "gate_attempts": 0, "review_cycles": 0,
        });
        for (issue, ms, reason) in [
            (8, AFTER, "issue-closed"),
            (9, AFTER, "stuck"),
            (10, BEFORE, "issue-closed"),
        ] {
            night.caused(
                &run_of("alpha", issue, 1),
                ms,
                "finished",
                abandoned.clone(),
                Some(json!({ "step": "pass", "reason": reason })),
            );
        }
        let digest = night.digest(&[]);
        assert_eq!(issues(&digest.ended), [("alpha", 7, 1), ("alpha", 8, 1)]);
        assert_eq!(digest.merged, []);
        assert_eq!(digest.wedged_runs, []);
    }

    #[test]
    fn a_held_issue_is_listed_whatever_from_is() {
        let mut night = Night::new();
        let (zeta, alpha) = (night.project("zeta"), night.project("alpha"));
        let held = "held: 3 stuck rounds; eligible from 2026-12-23T09:00:00Z";
        night.holds(
            zeta,
            json!([{ "issue": 4, "title": "Four", "reason": held }]),
        );
        night.holds(
            alpha,
            json!([
                { "issue": 9, "title": "Nine", "reason": held },
                { "issue": 2, "title": "Two", "reason": "waiting for a slot" },
                { "issue": 3, "title": "Three", "reason": held },
                { "issue": 5, "title": "Five", "reason": "was held: once" },
            ]),
        );
        for from in [EpochMs(0), FROM, EpochMs(u64::MAX)] {
            let digest = night.digest_from(&[], from);
            let listed: Vec<(&str, u64, &str)> = digest
                .held
                .iter()
                .map(|h| (h.project_name.as_str(), h.issue, h.title.as_str()))
                .collect();
            assert_eq!(
                listed,
                [
                    ("alpha", 3, "Three"),
                    ("alpha", 9, "Nine"),
                    ("zeta", 4, "Four")
                ]
            );
            assert_eq!(digest.held[0].reason, held);
            assert_eq!(digest.held[0].project, alpha);
        }
    }

    #[test]
    fn runs_are_ordered_by_project_issue_and_attempt_and_never_by_time() {
        let night = Night::new();
        night.project("zeta");
        night.project("alpha");
        let order = [
            ("zeta", 1, 1),
            ("alpha", 20, 1),
            ("alpha", 3, 2),
            ("alpha", 3, 1),
        ];
        for (nth, (repo, issue, attempt)) in order.into_iter().enumerate() {
            let run = run_of(repo, issue, attempt);
            let ms = AFTER + nth as u64;
            night.run(&run, ms, "state_changed", pr_open());
            night.run(&run, ms, "stuck", json!({ "reason": "x" }));
            night.run(&run, ms, "finished", finished("closed", None));
        }
        let expected = [
            ("alpha", 3, 1),
            ("alpha", 3, 2),
            ("alpha", 20, 1),
            ("zeta", 1, 1),
        ];
        let digest = night.digest(&[]);
        assert_eq!(issues(&digest.ready), expected);
        assert_eq!(issues(&digest.wedged_runs), expected);
        assert_eq!(issues(&digest.ended), expected);
    }

    #[test]
    fn a_project_that_is_not_on_github_and_a_run_of_no_project_are_left_out() {
        let night = Night::new();
        night.settings(|s| {
            s.projects.push(Project {
                id: ProjectId::random(),
                name: "elsewhere".into(),
                repo: "https://git.example/o/elsewhere".into(),
            });
        });
        for repo in ["elsewhere", "unknown"] {
            let run = run_of(repo, 1, 1);
            night.run(&run, AFTER, "stuck", json!({ "reason": "x" }));
        }
        assert_eq!(night.digest(&[]).wedged_runs, []);
    }

    #[test]
    fn a_slot_with_only_fired_is_not_started() {
        let night = Night::new();
        let project = night.project("alpha");
        let schedule = night.schedule(project, "nightly");
        night.trail(schedule, BEFORE, AFTER, fired("an old name"));
        assert_eq!(
            night.slot(schedule, BEFORE),
            DigestSlot {
                schedule,
                name: "nightly".into(),
                project: Some(project),
                project_name: Some("alpha".into()),
                slot: EpochMs(BEFORE),
                machine: None,
                machine_name: None,
                session: None,
                terminal: None,
                end: SlotEnd::NotStarted,
                last_state: None,
                waiting_for: None,
                code: None,
                place_failed: None,
                limit: None,
                fired_at: Some(EpochMs(AFTER)),
                started_at: None,
                ended_at: None,
            }
        );
    }

    #[test]
    fn a_slot_is_read_whole_with_its_machine_session_terminal_state_and_code() {
        let night = Night::new();
        let me = night.me;
        night.settings(|s| {
            s.machines.push(Machine {
                id: me,
                name: "studio".into(),
                address: "100.64.0.1:7433".into(),
                key: Hex::default(),
            });
        });
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let (session, terminal) = night.session(None);
        night.trail(schedule, BEFORE, BEFORE, fired("nightly"));
        let placed = TrailEvent::Placed {
            machine: me,
            workspace: WorkspaceId::random(),
        };
        night.trail(schedule, BEFORE, BEFORE + 1, placed);
        assert_eq!(night.digest(&[]).scheduled, []);
        let started = TrailEvent::Started {
            session,
            limit_minutes: 60,
            on_limit: OnLimit::Stop,
        };
        night.trail(schedule, BEFORE, BEFORE + 2, started);
        night.trail(
            schedule,
            BEFORE,
            AFTER + 9,
            state(TrailState::Working, None),
        );
        let asks = state(TrailState::WaitingForYou, Some("a permission"));
        night.trail(schedule, BEFORE, AFTER, asks);
        let running = night.slot(schedule, BEFORE);
        assert_eq!(running.end, SlotEnd::Running);
        assert_eq!(running.machine, Some(me));
        assert_eq!(running.machine_name.as_deref(), Some("studio"));
        assert_eq!(running.session, Some(session));
        assert_eq!(running.terminal, Some(terminal));
        assert_eq!(running.last_state, Some(TrailState::WaitingForYou));
        assert_eq!(running.waiting_for.as_deref(), Some("a permission"));
        assert_eq!(running.fired_at, Some(EpochMs(BEFORE)));
        assert_eq!(running.started_at, Some(EpochMs(BEFORE + 2)));
        assert_eq!((running.ended_at, running.code), (None, None));

        let ended = TrailEvent::Ended { code: Some(3) };
        night.trail(schedule, BEFORE, AFTER + 10, ended);
        let ended = night.slot(schedule, BEFORE);
        assert_eq!((ended.end, ended.code), (SlotEnd::Ended, Some(3)));
        assert_eq!(ended.ended_at, Some(EpochMs(AFTER + 10)));
        assert_eq!(ended.limit, None);

        night.trail(schedule, BEFORE, AFTER + 11, TrailEvent::Archived);
        let archived = night.slot(schedule, BEFORE);
        assert_eq!((archived.end, archived.code), (SlotEnd::Archived, Some(3)));
    }

    #[test]
    fn a_slot_that_was_not_placed_says_why() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        night.trail(schedule, BEFORE, AFTER, fired("nightly"));
        let failed = TrailEvent::PlaceFailed {
            reason: "no machine had room".into(),
        };
        night.trail(schedule, BEFORE, AFTER, failed);
        let slot = night.slot(schedule, BEFORE);
        assert_eq!(slot.end, SlotEnd::PlaceFailed);
        assert_eq!(slot.place_failed.as_deref(), Some("no machine had room"));
    }

    #[test]
    fn a_failed_stop_wins_over_a_stop_and_a_stop_over_a_notice() {
        let over = |action| TrailEvent::OverLimit {
            action,
            limit_minutes: 60,
        };
        let done = |action| TrailEvent::LimitDone { action };
        for (events, limit) in [
            (vec![over(OnLimit::Notify)], Some(SlotLimit::Over)),
            (vec![over(OnLimit::Stop)], None),
            (
                vec![over(OnLimit::Notify), done(OnLimit::Notify)],
                Some(SlotLimit::Over),
            ),
            (
                vec![done(OnLimit::Stop), over(OnLimit::Notify)],
                Some(SlotLimit::Stopped),
            ),
            (
                vec![over(OnLimit::Stop), done(OnLimit::Stop)],
                Some(SlotLimit::Stopped),
            ),
            (
                vec![TrailEvent::StopFailed, done(OnLimit::Stop)],
                Some(SlotLimit::StopFailed),
            ),
        ] {
            let night = Night::new();
            let schedule = night.schedule(night.project("alpha"), "nightly");
            for event in events.clone() {
                night.trail(schedule, BEFORE, AFTER, event);
            }
            assert_eq!(night.slot(schedule, BEFORE).limit, limit, "{events:?}");
        }
    }

    #[test]
    fn a_removed_schedules_slot_is_listed_under_the_name_it_last_fired_with() {
        let night = Night::new();
        let schedule = ScheduleId::random();
        night.trail_at(5, schedule, BEFORE, BEFORE, fired("the newest name"));
        night.trail_at(2, schedule, BEFORE, AFTER, fired("an older name"));
        let slot = night.slot(schedule, BEFORE);
        assert_eq!(slot.name, "the newest name");
        assert_eq!((slot.project, slot.project_name), (None, None));
    }

    #[test]
    fn slots_are_ordered_by_project_then_schedule_name_then_newest_slot_first() {
        let night = Night::new();
        let removed = ScheduleId::random();
        let alpha = night.project("alpha");
        let late = night.schedule(alpha, "weekly");
        let early = night.schedule(alpha, "nightly");
        let zeta = night.schedule(night.project("zeta"), "a first name");
        let mut at = AFTER;
        for (schedule, slot) in [(removed, 1), (zeta, 1), (late, 1), (early, 9), (early, 2)] {
            night.trail(schedule, slot, at, fired("a name"));
            night.trail(schedule, slot, at, state(TrailState::Stuck, None));
            at += 1;
        }
        let digest = night.digest(&[]);
        let expected = [(early, 9), (early, 2), (late, 1), (zeta, 1), (removed, 1)];
        let listed: Vec<(ScheduleId, u64)> = digest
            .scheduled
            .iter()
            .map(|s| (s.schedule, s.slot.0))
            .collect();
        assert_eq!(listed, expected);
        let wedged: Vec<(ScheduleId, u64)> = digest
            .wedged_slots
            .iter()
            .map(|w| (w.slot.schedule, w.slot.slot.0))
            .collect();
        assert_eq!(wedged, expected);
    }

    #[test]
    fn a_wedged_slot_is_listed_once_with_the_newest_of_what_went_wrong_after_from() {
        let night = Night::new();
        let schedule = night.schedule(night.project("alpha"), "nightly");
        let over = || TrailEvent::OverLimit {
            action: OnLimit::Notify,
            limit_minutes: 60,
        };
        let stuck = || state(TrailState::Stuck, None);
        let failed = || state(TrailState::Failed, None);
        let mut version = 0;
        for (slot, events) in [
            (1, vec![(AFTER, stuck())]),
            (2, vec![(AFTER + 5, stuck()), (AFTER, failed())]),
            (3, vec![(AFTER + 5, failed()), (AFTER, over())]),
            (4, vec![(AFTER, stuck()), (BEFORE, failed())]),
            (
                5,
                vec![(BEFORE, stuck()), (AFTER, state(TrailState::Idle, None))],
            ),
            (6, vec![(T0, over())]),
        ] {
            for (at, event) in events {
                version += 1;
                night.trail_at(version, schedule, slot, at, event);
            }
        }
        let digest = night.digest(&[]);
        let wedged: Vec<(u64, SlotWedged)> = digest
            .wedged_slots
            .iter()
            .map(|w| (w.slot.slot.0, w.why))
            .collect();
        assert_eq!(
            wedged,
            [
                (4, SlotWedged::Stuck),
                (3, SlotWedged::OverLimit),
                (2, SlotWedged::Failed),
                (1, SlotWedged::Stuck),
            ]
        );
        assert_eq!(digest.wedged_slots[0].slot, night.slot(schedule, 4));
    }

    #[test]
    fn a_password_in_a_url_is_never_in_the_digest() {
        let mut night = Night::new();
        let project = night.project("alpha");
        let told = "fetch https://bot:hunter2@example.com/r failed";
        let run = run_of("alpha", 7, 1);
        night.run(&run, AFTER, "session_launched", json!({ "title": told }));
        night.run(&run, AFTER, "stuck", json!({ "reason": told }));
        night.holds(
            project,
            json!([{ "issue": 1, "title": told, "reason": format!("held: {told}") }]),
        );
        let schedule = night.schedule(project, "nightly");
        let failed = TrailEvent::PlaceFailed {
            reason: told.into(),
        };
        night.trail(schedule, 1, AFTER, failed);
        let asks = state(TrailState::WaitingForYou, Some(told));
        night.trail(schedule, 1, AFTER, asks);
        let shown = serde_json::to_string(&night.digest(&[])).unwrap();
        assert!(shown.contains("example.com"), "{shown}");
        assert!(!shown.contains("hunter2"), "{shown}");
    }
}
