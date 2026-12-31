use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use foundry_proto::factory::{PrEnd, RunEvent, RunId, StuckCode};
use foundry_proto::ids::MachineId;
use foundry_proto::settings::CouncilLens;
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{Place, PublicEvent, TABLE, payloads};
use crate::factory::ledger::events::{Cause, CauseStep, CheckRead, Event, Outcome, causes};
use crate::factory::ledger::steps::{
    CouncilEnd, CouncilKind, CouncilSeatEnd, CouncilSettle, CouncilSite, QueuedKind, Step,
};
use crate::factory::ledger::testing::{T0, held, ledger, open_store, put, run, ticking};
use crate::factory::ledger::{Ledger, read};
use crate::factory::lifecycle::State;
use crate::factory::runs::{Stop, StuckStop};
use crate::factory::worker::CouncilSeatStart;
use crate::store::Store;
use crate::store::factory::RunLine;

const A: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
const B: &str = "b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2";
const C: &str = "c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3";
const MARK: &str = "zanzibar";
const PULL: &str = "https://github.com/rawphp/softfac/pull/12";
const PLACE: Place<'static> = Place {
    project: "Softfac",
    address: "https://foundry.example/",
};

struct Recorded {
    _dir: TempDir,
    store: Arc<Mutex<Store>>,
    ledger: Ledger,
    run: RunId,
}

impl Recorded {
    fn new(issue: u64) -> Self {
        let (dir, store) = open_store();
        let ledger = ledger(&store, MachineId::random(), 1, ticking(T0, 1000));
        Recorded {
            _dir: dir,
            store,
            ledger,
            run: run(issue),
        }
    }

    fn event(&self, event: Event) -> &Self {
        self.because(event, CauseStep::Pass, "advanced")
    }

    fn because(&self, event: Event, step: CauseStep, reason: &str) -> &Self {
        self.ledger
            .write(&self.run, &event, &Cause::new(step, reason))
            .unwrap();
        self
    }

    fn step(&self, step: Step) -> &Self {
        let written = step.to_string();
        assert_eq!(Step::parse(&written), step);
        self.event(Event::StepChanged { step: written })
    }

    fn finish(&self, outcome: Outcome, pr_url: Option<&str>, pr_end: Option<PrEnd>) -> &Self {
        let cause = Cause::new(CauseStep::Watch, "over");
        self.ledger
            .finish(&self.run, outcome, None, pr_url, &cause, pr_end)
            .unwrap();
        self
    }

    fn events(&self) -> Vec<RunEvent> {
        read::events(&self.store.lock().unwrap(), &self.run).unwrap()
    }

    fn lines(&self) -> Vec<RunLine> {
        self.store.lock().unwrap().run_lines(&self.run).unwrap()
    }

    fn given(&self) -> Vec<Value> {
        payloads(&self.lines(), PLACE)
            .into_iter()
            .map(|given| serde_json::to_value(given.payload).unwrap())
            .collect()
    }

    fn names(&self) -> Vec<String> {
        names(&self.given())
    }

    fn heads(&self) -> Vec<(String, Option<String>)> {
        self.given()
            .iter()
            .map(|payload| (text(payload, "event").unwrap(), text(payload, "head")))
            .collect()
    }
}

fn text(payload: &Value, field: &str) -> Option<String> {
    payload[field].as_str().map(str::to_owned)
}

fn names(given: &[Value]) -> Vec<String> {
    given
        .iter()
        .map(|payload| text(payload, "event").unwrap())
        .collect()
}

fn at(event: &str, head: Option<&str>) -> (String, Option<String>) {
    (event.to_owned(), head.map(str::to_owned))
}

fn claimed() -> Event {
    Event::Claimed {
        machine: "mac-mini".into(),
        github_user: MARK.into(),
    }
}

fn launched() -> Event {
    Event::SessionLaunched {
        thread_id: "thr_1".into(),
        worktree: Some(format!("/tmp/{MARK}")),
        branch: Some(format!("feat/{MARK}")),
        model_instance: None,
        model: None,
        model_options: None,
        resumed_from: None,
        base: None,
        title: Some(format!("feat: {MARK}")),
    }
}

fn opened() -> Event {
    Event::PrOpened {
        pr: 12,
        url: format!("{PULL}?{MARK}"),
    }
}

fn gate_asked(attempt: u32, k: u32, head: &str) -> Step {
    Step::GateSessionRequested {
        attempt,
        k,
        head: head.into(),
        base: C.into(),
        target: "main".into(),
        criteria: vec!["ab".repeat(32)],
    }
}

fn suite_asked(attempt: u32, k: u32, head: &str) -> Step {
    Step::GateRequested {
        attempt,
        k,
        head: head.into(),
        base: C.into(),
        target: "local".into(),
    }
}

fn could_not_run(attempt: u32, k: u32) -> Step {
    Step::GateCouldNotRun {
        attempt,
        k,
        failures: 1,
        wait: "1".into(),
        reason: MARK.into(),
    }
}

fn ci_waiting(attempt: u32, head: &str) -> Step {
    Step::CiWaiting {
        attempt,
        head: head.to_owned(),
        generation: 1,
        ms: T0,
        base: C.to_owned(),
    }
}

fn review_asked(attempt: u32, k: u32, head: &str) -> Step {
    Step::ReviewRequested {
        attempt,
        k,
        head: head.into(),
        target: "main".into(),
    }
}

fn passed(sha: &str) -> Step {
    Step::GatePassed {
        sha: sha.into(),
        n: 1,
    }
}

fn failing(attempt: u32, kind: &str) -> Step {
    Step::GateFailing {
        attempt,
        kind: kind.into(),
    }
}

fn line(attempt: u32, command: &str, exit_code: i32) -> Event {
    Event::GateCommand {
        attempt,
        command: command.into(),
        exit_code,
        duration_ms: 5,
    }
}

fn checks_read(sha: &str, state: &str) -> Event {
    Event::ChecksRead {
        sha: sha.into(),
        checks: vec![CheckRead {
            name: MARK.into(),
            state: state.into(),
            conclusion: None,
            url: None,
        }],
    }
}

fn back_to_building() -> Event {
    Event::StateChanged {
        from: State::PrOpen,
        to: State::Building,
    }
}

fn review_saved(k: u32, status: &str, head: &str) -> Step {
    Step::ReviewSaved {
        k,
        status: status.into(),
        round: 1,
        score: "3".into(),
        head: head.into(),
        blockers: 0,
        actions: 1,
        settled: 0,
        comment: "77".into(),
        ids: vec!["f1".into()],
    }
}

fn stop(code: StuckCode) -> Step {
    Step::StuckStop {
        decision: serde_json::to_string(&StuckStop {
            code,
            stop: Stop {
                detail: Some(MARK.into()),
                session_text: Some(MARK.into()),
                ..Stop::new(MARK)
            },
        })
        .unwrap(),
    }
}

fn stuck() -> Event {
    Event::Stuck {
        reason: format!("the session said {MARK}"),
        branch: Some(format!("feat/{MARK}")),
        commits_ahead: Some(2),
    }
}

fn finding(kind: CouncilKind, head: &str) -> Step {
    Step::CouncilFinding {
        pr: 12,
        kind,
        id: "c1".into(),
        head: head.into(),
        site: Some(CouncilSite {
            path: format!("src/{MARK}.rs"),
            line: 4,
        }),
        text: format!("the {MARK} is wrong"),
    }
}

fn saved(kind: CouncilKind, head: &str, open: &[&str]) -> Step {
    Step::CouncilSaved {
        pr: 12,
        kind,
        review: 1,
        head: head.into(),
        base: C.into(),
        clean: open.is_empty(),
        open: open.iter().map(|id| (*id).to_owned()).collect(),
        closed: vec![],
        settled: vec![CouncilSettle {
            id: "c9".into(),
            login: MARK.into(),
            reason: MARK.into(),
        }],
    }
}

fn council_asked(attempt: u32, k: u32, head: &str) -> Step {
    Step::CouncilRequested {
        attempt,
        k,
        head: head.into(),
        target: "main".into(),
        workspace: MachineId::random().to_string(),
        review: 1,
    }
}

fn seats(kind: CouncilKind, k: u32) -> Step {
    Step::CouncilSeats {
        kind,
        k,
        seats: vec![CouncilSeatStart {
            lens: CouncilLens::Intent,
            provider: Default::default(),
            model: "opus".into(),
            effort: "high".into(),
        }],
    }
}

fn council_ended(k: u32, ready: bool) -> Step {
    Step::CouncilEnded {
        k,
        end: CouncilEnd {
            seats: vec![CouncilSeatEnd {
                lens: CouncilLens::Intent,
                model: "opus".into(),
                effort: "high".into(),
                ready,
                win: None,
                risk: None,
            }],
            clean: ready,
            diff_facts: None,
            diff_facts_failed: String::new(),
        },
    }
}

fn merged_run() -> Recorded {
    let run = Recorded::new(8);
    run.event(claimed())
        .event(launched())
        .event(opened())
        .step(gate_asked(1, 1, A))
        .step(failing(1, "command"))
        .step(gate_asked(2, 2, B))
        .step(passed(B))
        .step(review_asked(2, 3, B))
        .step(finding(CouncilKind::Review, B))
        .step(failing(2, "review"))
        .step(gate_asked(3, 4, C))
        .step(passed(C))
        .step(review_asked(3, 5, C))
        .step(Step::ReviewPassed { k: 5 })
        .step(Step::GateReadyMarked { attempt: 3 })
        .finish(Outcome::PrOpen, Some(PULL), Some(PrEnd::Merged));
    run
}

fn asking_run() -> Recorded {
    let run = Recorded::new(9);
    run.event(claimed())
        .event(Event::TriageResult {
            passed: false,
            reasons: vec![MARK.into()],
        })
        .event(Event::QuestionsPosted {
            questions: format!("Which {MARK}?"),
        })
        .finish(Outcome::NeedsInfo, None, None);
    run
}

fn stuck_run() -> Recorded {
    let run = Recorded::new(10);
    run.event(claimed())
        .event(launched())
        .event(opened())
        .step(gate_asked(1, 1, A))
        .step(stop(StuckCode::GateRetriesUsedUp))
        .because(
            stuck(),
            CauseStep::Gate,
            StuckCode::GateRetriesUsedUp.as_str(),
        )
        .finish(Outcome::Stuck, Some(PULL), Some(PrEnd::Closed));
    run
}

fn told_run() -> Recorded {
    let run = Recorded::new(12);
    run.event(claimed())
        .event(launched())
        .event(Event::QuestionsPosted {
            questions: format!("Which {MARK}?"),
        })
        .event(opened())
        .step(gate_asked(1, 1, A))
        .step(passed(A))
        .step(review_asked(1, 2, A))
        .step(finding(CouncilKind::Review, A))
        .step(failing(1, "review"))
        .because(stuck(), CauseStep::Gate, MARK)
        .finish(Outcome::Stuck, Some(PULL), Some(PrEnd::Closed));
    run
}

fn with_the_issues_body(told: &Recorded) -> Recorded {
    let run = Recorded::new(told.run.issue().to_string().parse().unwrap());
    let owner = MachineId::random();
    for (version, mut event) in (1..).zip(told.events()) {
        event.data["body"] = json!(format!("The issue asks for {MARK}."));
        put(
            &run.store,
            owner,
            version,
            &run.run,
            event.generation,
            event.ms,
            &event.event,
            event.data,
            event.cause,
        );
    }
    run
}

mod the_table {
    use super::*;

    #[test]
    fn names_the_twelve_events_of_the_spec() {
        let names: Vec<&str> = PublicEvent::ALL.iter().map(|event| event.name()).collect();
        assert_eq!(
            names,
            [
                "run.claimed",
                "run.needs_info",
                "run.stuck",
                "run.ended",
                "build.started",
                "build.pull_request",
                "gate.passed",
                "gate.failed",
                "review.passed",
                "review.findings",
                "pull_request.ready",
                "pull_request.merged",
            ]
        );
    }

    #[test]
    fn has_a_ledger_event_behind_each_of_the_twelve() {
        let behind: BTreeSet<PublicEvent> = TABLE.iter().map(|(public, _)| *public).collect();
        assert_eq!(behind, BTreeSet::from(PublicEvent::ALL));

        let given: BTreeSet<String> = [merged_run(), asking_run(), stuck_run()]
            .iter()
            .flat_map(Recorded::names)
            .collect();
        let twelve = PublicEvent::ALL.map(|event| event.name().to_owned());
        assert_eq!(given, BTreeSet::from(twelve));
    }
}

mod a_payload {
    use super::*;

    #[test]
    fn has_the_shape_of_the_specs_example() {
        let run = merged_run();
        let lines = run.lines();
        let given = payloads(&lines, PLACE);
        assert_eq!(given[3].place, lines[4].place());
        assert_eq!(
            serde_json::to_string(&given[3].payload).unwrap(),
            format!(
                concat!(
                    r#"{{"contract":1,"id":"rawphp__softfac__8__1/{}/{}","event":"gate.failed","#,
                    r#""seq":5,"at":"2026-10-04T10:13:20.123Z","project":"Softfac","#,
                    r#""repo":"rawphp/softfac","issue":"8","run":"rawphp__softfac__8__1","#,
                    r#""head":"{}","pull_request":"{}","#,
                    r#""link":"https://foundry.example/?card=rawphp__softfac__8__1"}}"#
                ),
                lines[4].owner, lines[4].version, A, PULL
            )
        );
    }

    #[test]
    fn leaves_out_what_the_event_does_not_have() {
        let claimed = &merged_run().given()[0];
        for field in ["head", "pull_request", "code"] {
            assert!(claimed.get(field).is_none(), "{field} in {claimed}");
        }
    }

    #[test]
    fn has_every_field_that_plugin_try_gives_the_same_event() {
        let written = include_str!("../../../scripts/new/plugin.json").replace("NAME", "mine");
        let manifest = crate::scripts::manifest::parse(written.as_bytes()).unwrap();
        let given: Vec<Value> = [merged_run(), asking_run(), stuck_run(), told_run()]
            .iter()
            .flat_map(Recorded::given)
            .collect();
        for event in PublicEvent::ALL {
            let sample =
                crate::scripts::sample::event(&manifest, event, &std::collections::BTreeMap::new());
            let sample = serde_json::to_value(sample).unwrap();
            let sampled = |field: &str| sample["event"].get(field).is_some();
            let real = |field: &str| {
                given
                    .iter()
                    .filter(|payload| payload["event"] == event.name())
                    .any(|payload| payload.get(field).is_some())
            };
            assert_eq!(sampled("head"), real("head"), "{}", event.name());
            for field in ["pull_request", "code"] {
                assert!(
                    !sampled(field) || real(field),
                    "{} has no {field}",
                    event.name()
                );
            }
        }
    }

    #[test]
    fn carries_the_code_a_run_got_stuck_on() {
        let given = stuck_run().given();
        let stuck = given
            .iter()
            .find(|payload| payload["event"] == "run.stuck")
            .unwrap();
        assert_eq!(stuck["code"], "gate-retries-used-up");
        assert_eq!(
            given
                .iter()
                .filter(|payload| payload.get("code").is_some())
                .count(),
            1
        );
    }

    #[test]
    fn takes_the_code_of_the_kept_stop_when_the_cause_has_none() {
        let run = Recorded::new(8);
        run.step(stop(StuckCode::ThreadGone)).event(stuck());
        assert_eq!(run.given()[0]["code"], "thread-gone");
    }

    #[test]
    fn has_the_same_id_each_time_the_ledger_is_read() {
        let run = merged_run();
        let ids = |given: Vec<Value>| -> Vec<Value> {
            given.iter().map(|payload| payload["id"].clone()).collect()
        };
        let first = ids(run.given());
        assert_eq!(first.len(), 10);
        assert_eq!(first, ids(run.given()));
        assert_eq!(
            first
                .iter()
                .map(Value::to_string)
                .collect::<BTreeSet<_>>()
                .len(),
            10
        );
    }

    #[test]
    fn keeps_its_id_when_lines_of_an_older_lease_arrive_late() {
        let run = Recorded::new(9);
        let old = MachineId::random();
        let new = MachineId::random();
        let write = |owner, version, generation, event: Event| {
            let (name, data) = event.parts();
            let ms = T0 + version;
            put(
                &run.store, owner, version, &run.run, generation, ms, name, data, None,
            );
        };
        write(new, 1, 2, launched());
        write(new, 2, 2, opened());
        let ids = |given: &[Value]| -> Vec<(String, String, u64)> {
            given
                .iter()
                .map(|payload| {
                    (
                        text(payload, "event").unwrap(),
                        text(payload, "id").unwrap(),
                        payload["seq"].as_u64().unwrap(),
                    )
                })
                .collect()
        };
        let before = ids(&run.given());
        let id = |owner, version| format!("{}/{owner}/{version}", run.run);
        assert_eq!(
            before,
            [
                ("build.started".to_owned(), id(new, 1), 1),
                ("build.pull_request".to_owned(), id(new, 2), 2),
            ]
        );
        write(old, 1, 1, claimed());
        write(old, 2, 1, launched());
        assert_eq!(
            ids(&run.given()),
            [
                ("run.claimed".to_owned(), id(old, 1), 1),
                ("build.started".to_owned(), id(old, 2), 2),
                ("build.started".to_owned(), id(new, 1), 3),
                ("build.pull_request".to_owned(), id(new, 2), 4),
            ]
        );
    }

    #[test]
    fn holds_no_word_of_the_title_body_question_finding_or_stuck_reason() {
        let run = with_the_issues_body(&told_run());
        let events = run.events();
        for (what, event, field) in [
            ("title", "session_launched", "title"),
            ("body", "session_launched", "body"),
            ("question", "questions_posted", "questions"),
            ("finding", "step_changed", "step"),
            ("stuck reason", "stuck", "reason"),
        ] {
            assert!(
                events.iter().any(|held| held.event == event
                    && held.data[field]
                        .as_str()
                        .is_some_and(|text| text.contains(MARK))),
                "the run's {what} does not hold the marker word"
            );
        }
        assert!(
            events
                .iter()
                .all(|held| held.data["body"].as_str().unwrap().contains(MARK))
        );
        let given = run.given();
        assert_eq!(
            names(&given),
            [
                "run.claimed",
                "build.started",
                "run.needs_info",
                "build.pull_request",
                "gate.passed",
                "review.findings",
                "run.stuck",
                "run.ended",
            ]
        );
        for payload in given {
            assert!(!payload.to_string().contains(MARK), "{payload}");
        }
    }

    #[test]
    fn holds_no_word_a_session_an_issue_or_a_person_wrote() {
        let odd = Recorded::new(11);
        odd.step(Step::GateRequested {
            attempt: 1,
            k: 1,
            head: MARK.into(),
            base: C.into(),
            target: "main".into(),
        })
        .step(failing(1, "command"))
        .step(stop(StuckCode::Other(MARK.into())))
        .because(stuck(), CauseStep::Gate, MARK)
        .step(failing(1, MARK));
        assert_eq!(
            odd.heads(),
            [at("gate.failed", None), at("run.stuck", None)]
        );
        for run in [merged_run(), asking_run(), stuck_run(), odd] {
            let written = serde_json::to_string(&run.events()).unwrap();
            assert!(written.contains(MARK), "the run holds no marker word");
            for payload in run.given() {
                assert!(!payload.to_string().contains(MARK), "{payload}");
            }
        }
    }
}

mod a_recorded_run {
    use super::*;

    #[test]
    fn that_merges_gives_its_events_in_order() {
        assert_eq!(
            merged_run().heads(),
            [
                at("run.claimed", None),
                at("build.started", None),
                at("build.pull_request", None),
                at("gate.failed", Some(A)),
                at("gate.passed", Some(B)),
                at("review.findings", Some(B)),
                at("gate.passed", Some(C)),
                at("review.passed", Some(C)),
                at("pull_request.ready", Some(C)),
                at("pull_request.merged", None),
            ]
        );
    }

    #[test]
    fn that_asks_gives_its_questions_and_its_end() {
        assert_eq!(
            asking_run().names(),
            ["run.claimed", "run.needs_info", "run.ended"]
        );
    }

    #[test]
    fn that_gets_stuck_and_is_closed_gives_its_last_gate_failure() {
        assert_eq!(
            stuck_run().heads(),
            [
                at("run.claimed", None),
                at("build.started", None),
                at("build.pull_request", None),
                at("gate.failed", Some(A)),
                at("run.stuck", None),
                at("run.ended", None),
            ]
        );
    }

    #[test]
    fn is_unchanged_by_reading_its_events() {
        let run = merged_run();
        let before = held(&run.store, &run.run);
        run.given();
        assert_eq!(held(&run.store, &run.run), before);
    }

    #[test]
    fn of_another_build_reads_without_an_error() {
        let run = Recorded::new(8);
        let owner = MachineId::random();
        let odd = [
            ("claimed", json!({"machine": "mac-mini"})),
            (
                "claimed",
                json!({"machine": "mac-mini", "github_user": "rawphp"}),
            ),
            ("step_changed", json!({"step": "gate-passed"})),
            ("step_changed", json!({"step": "a step of tomorrow"})),
            ("an_event_of_tomorrow", json!([1, 2])),
            ("stuck", json!({"reason": MARK})),
            ("finished", Value::Null),
        ];
        for (version, (event, data)) in (1..).zip(odd) {
            put(
                &run.store,
                owner,
                version,
                &run.run,
                1,
                T0 + version,
                event,
                data,
                None,
            );
        }
        let given = run.given();
        assert_eq!(names(&given), ["run.claimed", "run.stuck"]);
        assert_eq!(given[0]["seq"], 2);
        assert_eq!(given[1]["seq"], 6);
        assert!(given[1].get("code").is_none());
    }
}

mod a_stuck_run {
    use super::*;

    #[test]
    fn takes_its_code_from_the_cause_with_no_stop_kept() {
        let run = Recorded::new(8);
        run.because(
            stuck(),
            CauseStep::Gate,
            StuckCode::GateRetriesUsedUp.as_str(),
        );
        assert_eq!(run.given()[0]["code"], "gate-retries-used-up");
    }

    #[test]
    fn takes_the_code_of_the_cause_over_an_earlier_stop() {
        let run = Recorded::new(8);
        run.step(stop(StuckCode::ThreadGone)).because(
            stuck(),
            CauseStep::Gate,
            StuckCode::GateRetriesUsedUp.as_str(),
        );
        assert_eq!(run.given()[0]["code"], "gate-retries-used-up");
    }
}

mod a_pull_request {
    use super::*;

    #[test]
    fn is_opened_once_however_often_it_is_handed_off() {
        let run = Recorded::new(8);
        run.event(opened()).event(opened());
        assert_eq!(run.names(), ["build.pull_request"]);
    }

    #[test]
    fn carried_from_an_earlier_run_is_not_opened_again() {
        let run = Recorded::new(8);
        run.because(opened(), CauseStep::Start, causes::RESUMED)
            .event(opened())
            .event(launched());
        assert_eq!(run.names(), ["build.started"]);
        assert_eq!(run.given()[0]["pull_request"], PULL);
    }

    #[test]
    fn a_stop_left_open_is_named_on_the_stop() {
        let run = Recorded::new(8);
        run.event(Event::PrLeft {
            pr: 12,
            url: PULL.into(),
        })
        .event(stuck());
        assert_eq!(run.names(), ["run.stuck"]);
        assert_eq!(run.given()[0]["pull_request"], PULL);
    }
}

mod an_end {
    use super::*;

    #[test]
    fn of_a_run_a_new_attempt_replaced_is_given() {
        let run = Recorded::new(8);
        run.finish(Outcome::PrOpen, None, None);
        assert_eq!(run.names(), ["run.ended"]);
    }

    #[test]
    fn that_cannot_say_merged_or_closed_is_not_given() {
        let run = Recorded::new(8);
        run.finish(Outcome::PrOpen, Some(PULL), None);
        assert_eq!(run.names(), Vec::<String>::new());
    }
}

mod a_gate {
    use super::*;

    #[test]
    fn fails_for_each_kind_that_is_not_the_review() {
        for kind in ["command", "conflict", "checks", "receipt"] {
            let run = Recorded::new(8);
            run.step(Step::CiWaiting {
                attempt: 1,
                head: A.into(),
                generation: 1,
                ms: T0,
                base: C.into(),
            })
            .step(failing(1, kind));
            assert_eq!(run.heads(), [at("gate.failed", Some(A))], "{kind}");
        }
    }

    #[test]
    fn failure_already_given_is_not_given_again_by_the_stop() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(failing(1, "conflict"))
            .step(stop(StuckCode::ChecksRetriesUsedUp));
        assert_eq!(run.names(), ["gate.failed"]);
    }

    #[test]
    fn failed_for_the_last_time_when_the_checks_retries_are_used_up() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(failing(1, "checks"))
            .step(gate_asked(2, 2, B))
            .step(stop(StuckCode::ChecksRetriesUsedUp));
        assert_eq!(
            run.heads(),
            [at("gate.failed", Some(A)), at("gate.failed", Some(B))]
        );
    }

    #[test]
    fn failed_when_the_rounds_were_spent_on_its_receipt() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(Step::GateReceiptFailed { k: 1 })
            .step(stop(StuckCode::ReviewRoundsSpent));
        assert_eq!(run.heads(), [at("gate.failed", Some(A))]);
    }

    #[test]
    fn did_not_fail_when_the_run_stopped_for_the_review() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(Step::GateReceiptFailed { k: 1 })
            .step(failing(1, "receipt"))
            .step(gate_asked(2, 2, B))
            .step(passed(B))
            .step(review_asked(2, 3, B))
            .step(stop(StuckCode::ReviewRoundsSpent));
        assert_eq!(run.names(), ["gate.failed", "gate.passed"]);
    }

    #[test]
    fn that_ran_again_for_a_ruling_on_one_head_passes_once() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(passed(A))
            .step(failing(1, "review"))
            .step(Step::RulingGateRequested {
                attempt: 2,
                k: 3,
                head: A.into(),
                target: "main".into(),
                from: 1,
            })
            .step(passed(A));
        assert_eq!(run.names(), ["gate.passed", "review.findings"]);
    }

    #[test]
    fn that_failed_since_passes_again_on_the_same_head() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(passed(A))
            .step(failing(1, "checks"))
            .step(gate_asked(2, 2, A))
            .step(passed(A));
        assert_eq!(run.names(), ["gate.passed", "gate.failed", "gate.passed"]);
    }

    #[test]
    fn asked_of_a_machine_fails_on_the_head_it_was_asked_for() {
        let run = Recorded::new(8);
        run.step(Step::GateRequested {
            attempt: 1,
            k: 1,
            head: A.into(),
            base: C.into(),
            target: "main".into(),
        })
        .step(failing(1, "command"));
        assert_eq!(run.heads(), [at("gate.failed", Some(A))]);
    }

    #[test]
    fn failed_for_the_last_time_on_a_conflict_no_gate_was_asked_for() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(failing(1, "command"))
            .event(line(2, "merge", 1))
            .step(stop(StuckCode::GateRetriesUsedUp));
        assert_eq!(
            run.heads(),
            [at("gate.failed", Some(A)), at("gate.failed", None)]
        );
    }

    #[test]
    fn failed_when_the_run_stopped_before_sending_the_failure_back() {
        let failures = [
            line(1, "cargo test", 101),
            line(1, "merge", 1),
            checks_read(A, "failed"),
            Event::StepChanged {
                step: Step::GateReceiptFailed { k: 1 }.to_string(),
            },
        ];
        for failure in failures {
            for code in [StuckCode::SessionStuck, StuckCode::Other("new-code".into())] {
                let run = Recorded::new(8);
                run.step(gate_asked(1, 1, A))
                    .event(failure.clone())
                    .step(stop(code.clone()));
                assert_eq!(
                    run.heads(),
                    [at("gate.failed", Some(A))],
                    "{failure:?} {code:?}"
                );
            }
        }
    }

    #[test]
    fn did_not_fail_when_what_failed_was_put_right_before_the_stop() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(line(1, "merge", 1))
            .event(line(1, "merge", 0))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), Vec::<String>::new());

        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(line(1, "cargo test", 101))
            .step(gate_asked(1, 2, B))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), Vec::<String>::new());

        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(checks_read(A, "passed"))
            .event(checks_read(B, "failed"))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), Vec::<String>::new());

        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(line(1, "cargo test", 101))
            .step(passed(A))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), ["gate.passed"]);
    }

    #[test]
    fn conflict_gone_before_the_gate_was_asked_for_is_not_given_by_the_stop() {
        for asked in [gate_asked(2, 2, B), suite_asked(2, 2, B), ci_waiting(2, B)] {
            let run = Recorded::new(8);
            run.step(gate_asked(1, 1, A))
                .step(failing(1, "command"))
                .event(line(2, "merge", 1))
                .step(asked)
                .step(stop(StuckCode::SessionStuck));
            assert_eq!(run.heads(), [at("gate.failed", Some(A))]);
        }
    }

    #[test]
    fn conflict_of_a_queued_attempt_is_given_by_the_stop_only_while_it_stands() {
        let sent_back = at("gate.failed", Some(A));
        let stopped = at("gate.failed", None);
        for (codes, given) in [
            (vec![1, 0], vec![sent_back.clone()]),
            (vec![1], vec![sent_back.clone(), stopped.clone()]),
            (vec![1, 0, 1], vec![sent_back, stopped]),
        ] {
            let run = Recorded::new(8);
            run.step(gate_asked(1, 1, A))
                .step(failing(1, "command"))
                .step(Step::GateQueued {
                    attempt: 2,
                    kind: QueuedKind::Gate,
                    ms: T0,
                });
            for code in &codes {
                run.event(line(2, "merge", *code));
            }
            run.step(stop(StuckCode::SessionGone));
            assert_eq!(run.heads(), given, "{codes:?}");
        }
    }

    #[test]
    fn that_ended_in_failure_with_no_line_for_its_command_is_given_by_the_stop() {
        for code in [
            StuckCode::SessionGone,
            StuckCode::SessionEnded,
            StuckCode::PrNotBound,
        ] {
            let run = Recorded::new(8);
            run.step(suite_asked(1, 1, A))
                .step(failing(1, "command"))
                .event(line(2, "merge", 1))
                .step(suite_asked(2, 2, B))
                .step(Step::GateEnded { k: 2, code: 101 })
                .step(stop(code));
            assert_eq!(
                run.heads(),
                [at("gate.failed", Some(A)), at("gate.failed", Some(B))]
            );
        }
    }

    #[test]
    fn that_ended_in_failure_is_not_given_once_it_no_longer_stands() {
        for since in [
            could_not_run(1, 1),
            suite_asked(1, 2, A),
            ci_waiting(1, A),
            passed(A),
            suite_asked(2, 2, B),
        ] {
            let run = Recorded::new(8);
            run.step(suite_asked(1, 1, A))
                .step(Step::GateEnded { k: 1, code: 101 })
                .step(since)
                .step(stop(StuckCode::SessionGone));
            assert!(!run.names().contains(&"gate.failed".to_owned()));
        }
    }

    #[test]
    fn is_not_failed_by_the_end_of_a_review_or_of_an_earlier_gate() {
        let run = Recorded::new(8);
        run.step(suite_asked(1, 1, A))
            .step(Step::GateEnded { k: 1, code: 0 })
            .step(review_asked(1, 2, A))
            .step(Step::GateEnded { k: 2, code: 1 })
            .step(stop(StuckCode::SessionGone));
        assert_eq!(run.names(), Vec::<String>::new());

        let run = Recorded::new(8);
        run.step(suite_asked(1, 1, A))
            .step(suite_asked(1, 2, A))
            .step(Step::GateEnded { k: 1, code: 101 })
            .step(stop(StuckCode::SessionGone));
        assert_eq!(run.names(), Vec::<String>::new());
    }

    #[test]
    fn failed_when_one_of_its_checks_failed_and_another_passed() {
        let check = |name: &str, state: &str| CheckRead {
            name: name.into(),
            state: state.into(),
            conclusion: None,
            url: None,
        };
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(Event::ChecksRead {
                sha: A.into(),
                checks: vec![check("build", "passed"), check("test", "failed")],
            })
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.heads(), [at("gate.failed", Some(A))]);
    }

    #[test]
    fn did_not_fail_when_its_checks_or_its_receipt_were_put_right_on_the_same_head() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(checks_read(A, "failed"))
            .event(checks_read(A, "passed"))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), Vec::<String>::new());

        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(Step::GateReceiptFailed { k: 1 })
            .step(gate_asked(1, 2, A))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), Vec::<String>::new());
    }

    #[test]
    fn failure_of_the_last_attempt_is_not_given_again_for_the_next() {
        for (failure, kind) in [
            (line(1, "cargo test", 101), "command"),
            (checks_read(A, "failed"), "checks"),
        ] {
            let run = Recorded::new(8);
            run.step(gate_asked(1, 1, A))
                .event(failure)
                .step(failing(1, kind))
                .step(gate_asked(2, 2, B))
                .step(stop(StuckCode::SessionStuck));
            assert_eq!(run.heads(), [at("gate.failed", Some(A))]);
        }
    }

    #[test]
    fn failure_with_no_retry_left_wins_over_open_findings() {
        for code in [StuckCode::ChecksRetriesUsedUp, StuckCode::GateRetriesUsedUp] {
            let run = Recorded::new(8);
            run.step(review_asked(1, 1, A))
                .step(review_saved(1, "open", A))
                .event(checks_read(A, "failed"))
                .step(stop(code));
            assert_eq!(run.heads(), [at("gate.failed", Some(A))]);
        }
    }

    #[test]
    fn failure_a_stop_gave_is_not_given_by_a_later_stop() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(line(1, "cargo test", 101))
            .step(stop(StuckCode::SessionStuck))
            .event(back_to_building())
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), ["gate.failed"]);
    }

    #[test]
    fn passes_again_on_the_same_head_in_a_new_round_of_building() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .step(passed(A))
            .event(back_to_building())
            .step(gate_asked(2, 2, A))
            .step(passed(A));
        assert_eq!(
            run.heads(),
            [at("gate.passed", Some(A)), at("gate.passed", Some(A))]
        );
    }
}

mod a_review {
    use super::*;

    #[test]
    fn asked_of_a_session_passes_on_the_head_it_was_asked_for() {
        let run = Recorded::new(8);
        run.step(Step::ReviewSessionRequested {
            attempt: 1,
            k: 1,
            head: A.into(),
            target: "main".into(),
            workspace: MachineId::random().to_string(),
        })
        .step(Step::ReviewPassed { k: 1 });
        assert_eq!(run.heads(), [at("review.passed", Some(A))]);
    }

    #[test]
    fn that_stops_the_run_gives_its_findings() {
        for code in [
            StuckCode::ReviewRoundsSpent,
            StuckCode::ReviewNoProgress,
            StuckCode::SessionStuck,
        ] {
            let run = Recorded::new(8);
            run.step(review_asked(1, 1, A))
                .step(review_saved(1, "open", A))
                .step(stop(code.clone()))
                .step(stop(code.clone()));
            assert_eq!(run.heads(), [at("review.findings", Some(A))], "{code:?}");

            let run = council(CouncilKind::Review, &["c1"], true);
            run.step(stop(code.clone()));
            assert_eq!(run.heads(), [at("review.findings", Some(A))], "{code:?}");
        }
    }

    #[test]
    fn with_findings_open_wins_over_a_conflict_on_the_same_head() {
        let run = Recorded::new(8);
        run.step(review_asked(1, 1, A))
            .step(review_saved(1, "open", A))
            .event(line(1, "merge", 1))
            .step(stop(StuckCode::ReviewRoundsSpent));
        assert_eq!(run.names(), ["review.findings"]);
    }

    #[test]
    fn saved_after_its_head_was_sent_back_for_the_gate_gives_no_findings_on_the_stop() {
        for kind in ["conflict", "checks"] {
            let run = Recorded::new(8);
            run.step(review_asked(1, 1, A))
                .step(failing(1, kind))
                .step(review_saved(1, "open", A))
                .step(stop(StuckCode::TimeLimit));
            assert_eq!(run.heads(), [at("gate.failed", Some(A))]);
        }
    }

    #[test]
    fn that_stops_a_resumed_run_gives_its_findings_after_a_stop_for_the_gate() {
        let run = Recorded::new(8);
        run.step(gate_asked(1, 1, A))
            .event(line(1, "cargo test", 101))
            .step(stop(StuckCode::SessionStuck))
            .step(gate_asked(1, 2, A))
            .step(passed(A))
            .step(review_asked(1, 3, A))
            .step(review_saved(3, "open", A))
            .step(stop(StuckCode::ReviewRoundsSpent));
        assert_eq!(
            run.names(),
            ["gate.failed", "gate.passed", "review.findings"]
        );
    }

    #[test]
    fn findings_of_the_last_attempt_are_not_given_again_for_the_next() {
        let run = Recorded::new(8);
        run.step(review_asked(1, 1, A))
            .step(review_saved(1, "open", A))
            .step(failing(1, "review"))
            .step(gate_asked(2, 2, B))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.heads(), [at("review.findings", Some(A))]);
    }

    #[test]
    fn already_sent_back_or_with_nothing_open_gives_no_findings_on_the_stop() {
        let run = Recorded::new(8);
        run.step(review_asked(1, 1, A))
            .step(review_saved(1, "open", A))
            .step(failing(1, "review"))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), ["review.findings"]);

        let run = Recorded::new(8);
        run.step(review_asked(1, 1, A))
            .step(review_saved(1, "open", A))
            .step(review_saved(1, "passed", A))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), Vec::<String>::new());

        let run = Recorded::new(8);
        run.step(review_asked(1, 1, A))
            .step(review_saved(1, "open", B))
            .step(stop(StuckCode::SessionStuck));
        assert_eq!(run.names(), Vec::<String>::new());

        let run = council(CouncilKind::Shadow, &["c1"], true);
        run.step(stop(StuckCode::ReviewRoundsSpent));
        assert_eq!(run.names(), Vec::<String>::new());
    }

    fn council(kind: CouncilKind, open: &[&str], ready: bool) -> Recorded {
        let run = Recorded::new(8);
        run.step(council_asked(1, 1, A))
            .step(seats(CouncilKind::Review, 1))
            .step(council_ended(1, ready))
            .step(finding(kind, A))
            .step(saved(kind, A, open))
            .step(Step::CouncilPosted { k: 1, comment: 77 });
        run
    }

    #[test]
    fn by_the_council_passes_with_nothing_open_and_every_seat_ready() {
        assert_eq!(
            council(CouncilKind::Review, &[], true).heads(),
            [at("review.passed", Some(A))]
        );
    }

    #[test]
    fn by_the_council_does_not_pass_with_a_finding_open_or_a_seat_not_ready() {
        for (open, ready) in [(&["c1"][..], true), (&[][..], false)] {
            let run = council(CouncilKind::Review, open, ready);
            assert_eq!(run.names(), Vec::<String>::new());
            run.step(failing(1, "review"));
            assert_eq!(run.heads(), [at("review.findings", Some(A))]);
        }
    }

    #[test]
    fn by_the_council_does_not_pass_when_a_seat_that_started_gave_no_answer() {
        let mut started = seats(CouncilKind::Review, 1);
        if let Step::CouncilSeats { seats, .. } = &mut started {
            let mut silent = seats[0].clone();
            silent.lens = CouncilLens::Correctness;
            seats.push(silent);
        }
        let run = Recorded::new(8);
        run.step(council_asked(1, 1, A))
            .step(started)
            .step(council_ended(1, true))
            .step(saved(CouncilKind::Review, A, &[]))
            .step(Step::CouncilPosted { k: 1, comment: 77 });
        assert_eq!(run.names(), Vec::<String>::new());
    }

    #[test]
    fn by_the_council_does_not_pass_on_what_another_review_of_the_head_saved() {
        let mut other = saved(CouncilKind::Review, A, &[]);
        if let Step::CouncilSaved { review, .. } = &mut other {
            *review = 2;
        }
        let run = Recorded::new(8);
        run.step(council_asked(1, 1, A))
            .step(seats(CouncilKind::Review, 1))
            .step(council_ended(1, true))
            .step(other)
            .step(Step::CouncilPosted { k: 1, comment: 77 });
        assert_eq!(run.names(), Vec::<String>::new());
    }

    #[test]
    fn is_not_decided_by_what_the_shadow_council_saved() {
        assert_eq!(
            council(CouncilKind::Shadow, &[], true).names(),
            Vec::<String>::new()
        );
    }

    #[test]
    fn with_a_shadow_council_gives_only_what_the_deciding_reviewer_said() {
        let run = Recorded::new(8);
        run.step(review_asked(1, 1, A))
            .step(Step::CouncilShadowAsked {
                k: 1,
                workspace: MachineId::random().to_string(),
                base: C.into(),
                given: vec![],
                machine: None,
            })
            .step(seats(CouncilKind::Shadow, 1))
            .step(finding(CouncilKind::Shadow, A))
            .step(saved(CouncilKind::Shadow, A, &["c1"]))
            .step(Step::CouncilShadow {
                k: 1,
                head: A.into(),
                complete: true,
                comment: 78,
            });
        assert_eq!(run.names(), Vec::<String>::new());
        run.step(Step::ReviewPassed { k: 1 });
        assert_eq!(run.heads(), [at("review.passed", Some(A))]);
    }

    #[test]
    fn carried_to_a_new_head_passes_on_that_head() {
        let run = Recorded::new(8);
        run.step(Step::ReviewCarried {
            attempt: 2,
            reviewed: A.into(),
            head: B.into(),
        });
        assert_eq!(run.heads(), [at("review.passed", Some(B))]);
    }
}
