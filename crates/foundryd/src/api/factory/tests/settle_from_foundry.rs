use std::sync::atomic::{AtomicBool, Ordering};

use foundry_proto::factory::CouncilSettleRecord;
use foundry_proto::messages::COUNCIL_SETTLE_SINCE;

use super::*;
use crate::factory::ledger::events::Outcome;
use crate::factory::ledger::steps::{CouncilKind, CouncilSettle, CouncilSite, Step};
use crate::factory::runs::{Stop, StuckCode, StuckStop, recorded_reason};
use crate::factory::worker::{LeaseLost, Lost};

const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
const PR: u64 = 12;

fn path(route: &str) -> String {
    format!("/api/factory/runs/{}/{route}", run_id())
}

fn write(machine: &Served, event: &Event) {
    machine
        .ledger(3)
        .write(&run_id(), event, &Cause::new(CauseStep::Gate, "test"))
        .unwrap();
}

fn step(machine: &Served, step: &Step) {
    write(
        machine,
        &Event::StepChanged {
            step: step.to_string(),
        },
    );
}

fn raised(id: &str, site: Option<(&str, u32)>, text: &str) -> Step {
    Step::CouncilFinding {
        pr: PR,
        kind: CouncilKind::Review,
        id: id.to_owned(),
        head: HEAD.to_owned(),
        site: site.map(|(path, line)| CouncilSite {
            path: path.to_owned(),
            line,
        }),
        text: text.to_owned(),
    }
}

fn configured(machine: &Served, review: &str) {
    configured_with(machine, &format!("review: {review}"));
}

fn configured_with(machine: &Served, review: &str) {
    machine.hub.set_tip(REPO, "main", HEAD);
    machine.hub.put_file(
        REPO,
        ".dw/config.yml",
        HEAD,
        &format!(
            "factory:\n  instructors: [softfac-bot]\n  base: main\n  provision: []\n  \
                     gate: [cargo test]\n  {review}\n  \
                     limits: {{ minutes: 90, gate_retries: 2 }}\n  autonomy: pr\n"
        ),
    );
}

fn stuck(machine: &Served) {
    stuck_after(machine, &[]);
}

fn stuck_after(machine: &Served, more: &[Step]) {
    stuck_saying(machine, more, None);
}

fn stuck_saying(machine: &Served, more: &[Step], reason: Option<String>) {
    machine.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
    building_run(machine, 3);
    write(
        machine,
        &Event::PrOpened {
            pr: PR,
            url: format!("https://github.com/{REPO}/pull/{PR}"),
        },
    );
    step(machine, &raised("c1", Some(("src/a.rs", 7)), "It leaks."));
    step(machine, &raised("c2", None, "No test covers it."));
    step(machine, &raised("c3", Some(("src/b.rs", 1)), "Wrong name."));
    step(
        machine,
        &Step::CouncilSaved {
            pr: PR,
            kind: CouncilKind::Review,
            review: 1,
            head: HEAD.to_owned(),
            base: HEAD.to_owned(),
            clean: false,
            open: vec!["c1".to_owned(), "c2".to_owned()],
            closed: Vec::new(),
            settled: vec![CouncilSettle {
                id: "c3".to_owned(),
                login: "octocat".to_owned(),
                reason: "fine".to_owned(),
            }],
        },
    );
    for later in more {
        step(machine, later);
    }
    if let Some(reason) = reason {
        write(
            machine,
            &Event::Stuck {
                reason,
                branch: None,
                commits_ahead: None,
            },
        );
    }
    machine
        .ledger(3)
        .finish(
            &run_id(),
            Outcome::Stuck,
            None,
            None,
            &Cause::new(CauseStep::Gate, "test"),
            None,
        )
        .unwrap();
}

struct LostAfterOneCheck(AtomicBool);

impl Guard for LostAfterOneCheck {
    fn check(&self) -> Result<u64, LeaseLost> {
        if self.0.swap(true, Ordering::SeqCst) {
            return Lost.check();
        }
        Ok(3)
    }
}

async fn one_stuck(review: &str) -> Vec<Served> {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    configured(&fleet[0], review);
    stuck(&fleet[0]);
    fleet
}

fn settles(machine: &Served) -> Vec<CouncilSettleRecord> {
    machine
        .store
        .lock()
        .unwrap()
        .council_settles_of_issue(REPO, run_id().issue())
        .unwrap()
}

fn states(answer: &Value) -> Vec<(String, String)> {
    answer["findings"]
        .as_array()
        .unwrap_or_else(|| panic!("{answer}"))
        .iter()
        .map(|finding| {
            (
                finding["id"].as_str().unwrap().to_owned(),
                finding["state"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn held(states: &[(&str, &str)]) -> Vec<(String, String)> {
    states
        .iter()
        .map(|(id, state)| ((*id).to_owned(), (*state).to_owned()))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_findings_of_a_stuck_run_are_its_open_and_settled_ones() {
    let fleet = one_stuck("council").await;
    let (status, answer) = fleet[0].get(&path("findings")).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer,
        json!({ "findings": [
                    { "id": "c1", "text": "It leaks.", "path": "src/a.rs", "line": 7, "state": "open" },
                    { "id": "c2", "text": "No test covers it.", "state": "open" },
                    { "id": "c3", "text": "Wrong name.", "path": "src/b.rs", "line": 1, "state": "settled" },
                ] })
    );
}

async fn stopped(code: StuckCode, reason: &str, session: Option<&str>) -> Vec<Served> {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    configured(&fleet[0], "council");
    let stop = |session_text: Option<&str>| Stop {
        reason: reason.to_owned(),
        session_text: session_text.map(str::to_owned),
        ..Stop::default()
    };
    let decision = StuckStop {
        code,
        stop: stop(None),
    };
    stuck_saying(
        &fleet[0],
        &[Step::StuckStop {
            decision: serde_json::to_string(&decision).unwrap(),
        }],
        Some(recorded_reason(&stop(session))),
    );
    fleet
}

async fn council_stop(machine: &Served) -> Value {
    let (status, answer) = machine.get(&path("findings")).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["findings"].as_array().unwrap().len(), 3, "{answer}");
    answer["council_stop"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_over_the_councils_findings_is_said_with_them_and_with_a_settles_answer() {
    let late = format!("{} I dispute c2: it is covered.", "x".repeat(400));
    for (code, reason, session) in [
        (
            StuckCode::ReviewRoundsSpent,
            "the rounds ran out, open findings c1, c2",
            None,
        ),
        (
            StuckCode::ReviewNoProgress,
            "no progress, open findings c1, c2",
            None,
        ),
        (
            StuckCode::ReviewNoChange,
            "no change, open findings c2",
            None,
        ),
        (
            StuckCode::SessionStuck,
            "the session stopped and said it was stuck",
            Some(late.as_str()),
        ),
    ] {
        let fleet = stopped(code.clone(), reason, session).await;
        assert_eq!(council_stop(&fleet[0]).await, json!(true), "{code:?}");
        let ask = json!({ "ids": ["c1", "c2"], "reason": "fine" });
        let (status, answer) = fleet[0].post(&path("settle"), Some(ask)).await;
        assert_eq!(status, 200, "{code:?}: {answer}");
        assert_eq!(answer["council_stop"], json!(true), "{code:?}: {answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_the_councils_findings_did_not_cause_is_not_said_to_be_theirs() {
    for (code, reason, session) in [
        (
            StuckCode::ReviewRoundsSpent,
            "the acceptance receipt was rejected and the review rounds are spent",
            Some("criterion c1 has no test"),
        ),
        (
            StuckCode::GateRetriesUsedUp,
            "the gate failed after c1 was fixed",
            None,
        ),
        (
            StuckCode::SessionStuck,
            "the session stopped and said it was stuck",
            Some("I dispute c11 and abc1."),
        ),
        (
            StuckCode::SessionStuck,
            "the session stopped over a missing credential",
            Some("c3 was settled by a person, but the credentials are missing."),
        ),
    ] {
        let fleet = stopped(code.clone(), reason, session).await;
        assert_eq!(council_stop(&fleet[0]).await, Value::Null, "{reason}");
    }
}

fn retry_run() -> RunId {
    RunId::new(REPO, run_id().issue(), 2).unwrap()
}

fn retried(machine: &Served, review: Option<Step>, said: &str) {
    let stop = Stop {
        reason: "the session stopped and said it was stuck".to_owned(),
        ..Stop::default()
    };
    let decision = StuckStop {
        code: StuckCode::SessionStuck,
        stop: stop.clone(),
    };
    let decided = Step::StuckStop {
        decision: serde_json::to_string(&decision).unwrap(),
    };
    let told = recorded_reason(&Stop {
        session_text: Some(said.to_owned()),
        ..stop
    });
    let changed = |step: Step| Event::StepChanged {
        step: step.to_string(),
    };
    let ledger = machine.ledger(3);
    let cause = Cause::new(CauseStep::Gate, "test");
    let events = [
        Event::StateChanged {
            from: State::Triage,
            to: State::Building,
        },
        Event::PrOpened {
            pr: PR,
            url: format!("https://github.com/{REPO}/pull/{PR}"),
        },
    ]
    .into_iter()
    .chain(review.map(changed))
    .chain([
        changed(decided),
        Event::Stuck {
            reason: told,
            branch: None,
            commits_ahead: None,
        },
    ]);
    for event in events {
        ledger.write(&retry_run(), &event, &cause).unwrap();
    }
    ledger
        .finish(&retry_run(), Outcome::Stuck, None, None, &cause, None)
        .unwrap();
}

fn second_review(open: &[&str]) -> Step {
    Step::CouncilSaved {
        pr: PR,
        kind: CouncilKind::Review,
        review: 2,
        head: HEAD.to_owned(),
        base: HEAD.to_owned(),
        clean: open.is_empty(),
        open: open.iter().map(|id| (*id).to_owned()).collect(),
        closed: Vec::new(),
        settled: Vec::new(),
    }
}

async fn settled_on(machine: &Served, run: &RunId, ids: &[&str]) {
    let ask = json!({ "ids": ids, "reason": "fine" });
    let route = format!("/api/factory/runs/{run}/settle");
    let (status, answer) = machine.post(&route, Some(ask)).await;
    assert_eq!(status, 200, "{answer}");
}

async fn council_stop_of(machine: &Served, run: &RunId) -> Value {
    let route = format!("/api/factory/runs/{run}/findings");
    let (status, answer) = machine.get(&route).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["findings"].as_array().unwrap().len(), 3, "{answer}");
    answer["council_stop"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finding_settled_on_an_earlier_attempt_does_not_make_a_retrys_stop_the_councils() {
    let disputed = Some("I dispute c1: it is covered.");
    let fleet = stopped(StuckCode::SessionStuck, "it was stuck", disputed).await;
    let machine = &fleet[0];
    settled_on(machine, &run_id(), &["c1", "c2"]).await;
    let said = "c1 was settled by a person, but the credentials are missing.";
    retried(machine, None, said);
    assert_eq!(council_stop_of(machine, &retry_run()).await, Value::Null);
    assert_eq!(council_stop_of(machine, &run_id()).await, json!(true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retrys_stop_over_a_finding_still_open_is_the_councils_after_its_settle_too() {
    let disputed = Some("I dispute c1: it is covered.");
    let fleet = stopped(StuckCode::SessionStuck, "it was stuck", disputed).await;
    let machine = &fleet[0];
    settled_on(machine, &run_id(), &["c1"]).await;
    retried(machine, None, "I dispute c2: it is covered.");
    assert_eq!(council_stop_of(machine, &retry_run()).await, json!(true));
    settled_on(machine, &retry_run(), &["c2"]).await;
    assert_eq!(council_stop_of(machine, &retry_run()).await, json!(true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retrys_stop_over_a_finding_its_own_review_left_open_is_the_councils() {
    for (open, expected) in [
        (["c1", "c2"].as_slice(), json!(true)),
        (["c2"].as_slice(), Value::Null),
    ] {
        let fleet = stopped(StuckCode::SessionStuck, "it was stuck", None).await;
        let machine = &fleet[0];
        settled_on(machine, &run_id(), &["c1", "c2"]).await;
        retried(
            machine,
            Some(second_review(open)),
            "I dispute c1: it is covered.",
        );
        assert_eq!(
            council_stop_of(machine, &retry_run()).await,
            expected,
            "{open:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_with_no_council_review_has_no_findings_and_an_unknown_run_is_404() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    configured(alone, "council");
    let (status, answer) = alone.get(&path("findings")).await;
    assert_eq!(status, 404, "{answer}");
    alone.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
    let ask = json!({ "ids": ["c1"], "reason": "fine" });
    let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, 404, "{answer}");

    building_run(alone, 3);
    let (status, answer) = alone.get(&path("findings")).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer, json!({ "findings": [] }));
    write(
        alone,
        &Event::PrOpened {
            pr: PR,
            url: format!("https://github.com/{REPO}/pull/{PR}"),
        },
    );
    let (status, answer) = alone.get(&path("findings")).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer, json!({ "findings": [] }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_of_a_finished_run_writes_one_record_per_id_and_answers_the_findings() {
    let fleet = one_stuck("council").await;
    let alone = &fleet[0];
    let ask = json!({ "ids": ["c1", "c2", "c1"], "reason": "  out of scope \n" });
    let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        states(&answer),
        held(&[("c1", "settled"), ("c2", "settled"), ("c3", "settled")])
    );
    let written = settles(alone);
    assert_eq!(written.len(), 2, "{written:?}");
    for (record, id) in written.iter().zip(["c1", "c2"]) {
        assert_eq!(record.run, run_id());
        assert_eq!(record.repo, REPO);
        assert_eq!(record.pr, PR);
        assert_eq!(record.finding, id);
        assert_eq!(record.reason, "out of scope");
        assert!(record.ms > 0);
    }
    let (_, read) = alone.get(&path("findings")).await;
    assert_eq!(read["findings"], answer["findings"]);
    assert_eq!(alone.hub.writes(), [], "nothing is written to GitHub");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asking_again_for_a_settled_id_answers_200_and_writes_no_second_record() {
    let fleet = one_stuck("council").await;
    let alone = &fleet[0];
    let first = json!({ "ids": ["c1"], "reason": "first" });
    let (status, answer) = alone.post(&path("settle"), Some(first)).await;
    assert_eq!(status, 200, "{answer}");
    let again = json!({ "ids": ["c1", "c2"], "reason": "second" });
    let (status, answer) = alone.post(&path("settle"), Some(again)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        states(&answer),
        held(&[("c1", "settled"), ("c2", "settled"), ("c3", "settled")])
    );
    let reasons: Vec<(String, String)> = settles(alone)
        .into_iter()
        .map(|record| (record.finding, record.reason))
        .collect();
    assert_eq!(reasons, held(&[("c1", "first"), ("c2", "second")]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_settle_is_422_names_the_field_and_writes_nothing() {
    let fleet = one_stuck("council").await;
    let alone = &fleet[0];
    for (ask, field, says) in [
        (json!({ "ids": [], "reason": "fine" }), "ids", "finding"),
        (
            json!({ "ids": ["c1", "c9"], "reason": "fine" }),
            "ids",
            "c9",
        ),
        (
            json!({ "ids": ["c1", "c3"], "reason": "fine" }),
            "ids",
            "c3",
        ),
        (
            json!({ "ids": ["c1"], "reason": " \n\t" }),
            "reason",
            "reason",
        ),
    ] {
        let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["field"], json!(field), "{answer}");
        assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
        assert_eq!(settles(alone), []);
    }
    let (_, answer) = alone.get(&path("findings")).await;
    assert_eq!(
        states(&answer),
        held(&[("c1", "open"), ("c2", "open"), ("c3", "settled")])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_in_a_project_without_the_council_is_422_on_review() {
    for review in ["review-gate", "shadow", "off", "nonsense"] {
        let fleet = one_stuck(review).await;
        let ask = json!({ "ids": ["c1"], "reason": "fine" });
        let (status, answer) = fleet[0].post(&path("settle"), Some(ask)).await;
        assert_eq!(status, 422, "{review}: {answer}");
        assert_eq!(answer["field"], json!("review"), "{review}: {answer}");
        assert_eq!(settles(&fleet[0]), [], "{review}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settles_reason_is_cut_and_stored_with_a_known_secret_hidden() {
    let fleet = one_stuck("council").await;
    let alone = &fleet[0];
    let reason = format!("{} {TOKEN} tail", "x".repeat(480));
    let ask = json!({ "ids": ["c1"], "reason": reason });
    let (status, body) = alone.send("POST", &path("settle"), Some(ask), &[]).await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains(TOKEN), "{body}");
    let long = json!({ "ids": ["c2"], "reason": "y".repeat(900) });
    let (status, answer) = alone.post(&path("settle"), Some(long)).await;
    assert_eq!(status, 200, "{answer}");
    let written = settles(alone);
    assert_eq!(written[0].reason, format!("{} *** tail", "x".repeat(480)));
    assert_eq!(
        written[1].reason,
        crate::factory::council::settle_reason(&"y".repeat(900))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_sent_to_a_machine_that_is_not_the_holder_is_written_by_the_holder() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    configured(holder, "council");
    stuck(holder);
    holder.write_status(holding(3, 4));
    until(|| other.statuses().len() == 1).await;

    let ask = json!({ "ids": ["c2"], "reason": "fine" });
    let (status, answer) = other.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        states(&answer),
        held(&[("c1", "open"), ("c2", "settled"), ("c3", "settled")])
    );
    assert_eq!(settles(holder).len(), 1);
    assert_eq!(other.hub.calls(), [], "only the holder reads GitHub");
    until(|| settles(other).len() == 1).await;
    let (status, answer) = other.get(&path("findings")).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(states(&answer)[1], ("c2".to_owned(), "settled".to_owned()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_already_carried_or_whose_lease_was_lost_writes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    let ask = json!({ "ids": ["c1"], "reason": "fine" });
    let (status, body) = alone
        .send(
            "POST",
            &path("settle"),
            Some(ask.clone()),
            &[(CARRIED, "1")],
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("lease"), "{body}");

    configured(alone, "council");
    stuck(alone);
    alone.hold(
        LeaseState::Held { generation: 3 },
        Arc::new(LostAfterOneCheck(AtomicBool::new(false))),
    );
    let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        answer["error"].as_str().unwrap().contains("lease was lost"),
        "{answer}"
    );
    assert_eq!(settles(alone), []);
}

async fn settled_nothing(machine: &Served, ids: &[&str], refusal: u16) -> Value {
    let ask = json!({ "ids": ids, "reason": "fine" });
    let (status, answer) = machine.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, refusal, "{answer}");
    assert_eq!(settles(machine), []);
    answer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fleet_with_a_machine_below_the_settle_protocol_is_refused_and_named() {
    let fleet = one_stuck("council").await;
    let alone = &fleet[0];
    let other = MachineId::random();
    let speaks = |protocol: u16| {
        alone
            .store
            .lock()
            .unwrap()
            .note_factory_link(other, protocol)
            .unwrap();
    };
    {
        let mut store = alone.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines.push(foundry_proto::settings::Machine {
            id: other,
            name: "machine-unlinked".into(),
            address: "100.64.0.9".into(),
            key: Default::default(),
        });
        assert!(store.apply_settings(settings).unwrap());
    }
    let answer = settled_nothing(alone, &["c1"], 409).await;
    for says in ["machine-unlinked", "not known"] {
        assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
    }
    speaks(COUNCIL_SETTLE_SINCE - 1);
    let answer = settled_nothing(alone, &["c1"], 409).await;
    for says in ["machine-unlinked", "below"] {
        assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
    }
    speaks(COUNCIL_SETTLE_SINCE);
    let ask = json!({ "ids": ["c1"], "reason": "fine" });
    let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(settles(alone).len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reason_whose_secrets_cannot_be_hidden_is_503_and_writes_nothing() {
    let fleet = one_stuck("council").await;
    let alone = &fleet[0];
    for reads in [0, 1] {
        alone.secrets.readable_for(reads);
        let answer = settled_nothing(alone, &["c1"], 503).await;
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .starts_with("the secret store could not be read, so nothing was done"),
            "{reads}: {answer}"
        );
    }
    alone.secrets.readable(true);
    let ask = json!({ "ids": ["c1"], "reason": crate::secrets::HIDDEN_UNREADABLE });
    let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(settles(alone)[0].reason, crate::secrets::HIDDEN_UNREADABLE);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_settle_whose_answer_cannot_be_hidden_is_still_made_and_says_so() {
    let fleet = one_stuck("council").await;
    let alone = &fleet[0];
    alone.secrets.readable_for(2);
    let ask = json!({ "ids": ["c1"], "reason": "the lock is held" });
    let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["unreadable"], json!(true), "{answer}");
    let reasons: Vec<String> = settles(alone).into_iter().map(|s| s.reason).collect();
    assert_eq!(reasons, ["the lock is held"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_closed_finding_and_one_no_saved_review_lists_are_neither_read_nor_settled() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let alone = &fleet[0];
    configured(alone, "council");
    let second = Step::CouncilSaved {
        pr: PR,
        kind: CouncilKind::Review,
        review: 2,
        head: HEAD.to_owned(),
        base: HEAD.to_owned(),
        clean: false,
        open: vec!["c1".to_owned()],
        closed: vec!["c2".to_owned()],
        settled: Vec::new(),
    };
    let unsaved = raised("c4", None, "No review saved this one.");
    stuck_after(alone, &[second, unsaved]);
    let (status, answer) = alone.get(&path("findings")).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(states(&answer), held(&[("c1", "open"), ("c3", "settled")]));
    for id in ["c2", "c4"] {
        let answer = settled_nothing(alone, &["c1", id], 422).await;
        assert_eq!(answer["field"], json!("ids"), "{answer}");
        let error = answer["error"].as_str().unwrap();
        assert!(error.contains(id) && !error.contains("c1"), "{answer}");
    }
}

mod the_council_gate {
    use super::*;
    use foundry_proto::settings::CouncilGate;

    fn at(gate: CouncilGate) -> Option<ProjectFactory> {
        Some(ProjectFactory {
            council_gate: Some(gate),
            ..on().unwrap()
        })
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_open_finding_is_settled_while_the_council_decides_and_after_it_is_off() {
        for gate in [CouncilGate::Decides, CouncilGate::Off] {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), at(gate)).await;
            configured_with(&fleet[0], "review_gate: true");
            stuck(&fleet[0]);
            let ask = json!({ "ids": ["c1", "c2"], "reason": "fine" });
            let (status, answer) = fleet[0].post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 200, "{gate:?}: {answer}");
            let settled: Vec<String> = settles(&fleet[0])
                .into_iter()
                .map(|settle| settle.finding)
                .collect();
            assert_eq!(settled, ["c1", "c2"], "{gate:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_file_that_names_review_gate_still_refuses_a_settle_under_any_gate() {
        let fleet = fleet(
            1,
            &format!("https://github.com/{REPO}"),
            at(CouncilGate::Decides),
        )
        .await;
        configured(&fleet[0], "review-gate");
        stuck(&fleet[0]);
        let ask = json!({ "ids": ["c1"], "reason": "fine" });
        let (status, answer) = fleet[0].post(&path("settle"), Some(ask)).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(settles(&fleet[0]), Vec::new());
    }
}
