use super::council::{BOT, Flow, NEXT, begin, passed};
use super::review_sessions::review_session::result;
use super::*;
use crate::factory::config::Review;
use crate::factory::ledger::steps::Step;
use crate::factory::runs::gating::{gate_pass, with_its_reviewer};
use crate::factory::worker::{CouncilReviewRead, FileRead, ReviewRead, ReviewState};
use foundry_proto::factory::CouncilSettleRecord;
use foundry_proto::settings::CouncilGate;

const TO_THE_COUNCIL: [CouncilGate; 2] = [CouncilGate::Off, CouncilGate::Advises];

pub(super) fn starts_at(gate: CouncilGate) -> Flow {
    let mut flow = begin(Review::Off);
    turned(&mut flow, gate);
    flow
}

fn turned(flow: &mut Flow, gate: CouncilGate) {
    flow.rig.config.review_gate = true;
    flow.rig.config.review_set = false;
    let config = flow.rig.config.clone().with_gate(gate);
    let events = flow.rig.events(&flow.run);
    let config = with_its_reviewer(&flow.rig.ctx(), &flow.run, &events, config).unwrap();
    flow.rig.config = config;
}

fn reviewer_under(flow: &Flow, gate: CouncilGate) -> Review {
    let config = flow.rig.config.clone().with_gate(gate);
    let events = flow.rig.events(&flow.run);
    with_its_reviewer(&flow.rig.ctx(), &flow.run, &events, config)
        .unwrap()
        .review
}

pub(super) fn ends_review_gate(flow: &mut Flow, open: u64) -> GateStep {
    let before = flow.count("review-saved ");
    flow.until("review-session-started ", 0);
    flow.gate_is(SessionState::Finished);
    let head = flow.head.clone();
    let (exit, status, score) = if open == 0 {
        (0, "done", 5)
    } else {
        (10, "open", 3)
    };
    flow.rig
        .worker
        .on_review_read(Ok(ReviewRead::from(ReviewState::Done)));
    flow.rig.worker.on_factory_file(Ok(FileRead {
        text: Some(result(exit, status, 1, (open, 0)).replace(HEAD, &head)),
        head: head.clone(),
        ..FileRead::default()
    }));
    let body = format!(
        "{}\nscore **{score}/5** · {status}\n\n{}",
        crate::factory::review::POSTED_MARKER,
        crate::factory::review::posted_state_block(&crate::factory::review::posted_round_state(
            status, score, &head
        ))
    );
    let posted = flow.rig.fake.comments_on(REPO, 12);
    if posted.last().is_some_and(|comment| {
        comment
            .body
            .starts_with(crate::factory::review::POSTED_MARKER)
    }) {
        flow.rig
            .fake
            .edit_last_comment(REPO, 12, BOT, "2026-10-04T10:00:00Z", &body);
    } else {
        flow.says(BOT, "Bot", flow.after_now(), &body);
    }
    let mut last = GateStep::Running;
    for _ in 0..8 {
        last = flow.go();
        if !matches!(
            last,
            GateStep::Running | GateStep::NotReady | GateStep::ChecksPending
        ) {
            break;
        }
        flow.gate_is(SessionState::Finished);
    }
    assert_eq!(
        flow.count("review-saved "),
        before + 1,
        "{:#?}",
        flow.steps()
    );
    last
}

pub(super) fn left_with_a_council_finding() -> Flow {
    let mut flow = starts_at(CouncilGate::Decides);
    flow.sent_back(&["c1"]);
    flow
}

fn left_with_a_review_gate_finding() -> Flow {
    let mut flow = starts_at(CouncilGate::Off);
    flow.gate_passes();
    let step = ends_review_gate(&mut flow, 1);
    assert!(matches!(step, GateStep::SentBack { .. }), "{step:?}");
    flow
}

fn council_finding_settled(flow: &Flow, id: &str) {
    let asked = CouncilSettleRecord {
        run: flow.run.clone(),
        repo: REPO.into(),
        pr: 12,
        finding: id.into(),
        reason: "that is intended".into(),
        ms: 1,
    };
    assert_eq!(flow.rig.ctx().ledger.settle_council(&[asked]).unwrap(), 1);
    another_pass(flow);
}

fn another_pass(flow: &Flow) {
    flow.rig.reads.lock().unwrap().begin_pass();
}

fn open_ids(flow: &Flow) -> Vec<String> {
    flow.steps()
        .iter()
        .filter_map(|step| match Step::parse(step) {
            Step::ReviewSaved { ids, .. } => Some(ids),
            _ => None,
        })
        .next_back()
        .unwrap()
}

fn ruled_wrong(flow: &Flow, ids: &[String]) {
    let rulings: Vec<_> = ids
        .iter()
        .map(|id| serde_json::json!({"id": id, "ruling": "wrong", "reason": "it is intended"}))
        .collect();
    let step = format!(
        "ruling-saved 1 9 {}",
        serde_json::to_string(&rulings).unwrap()
    );
    assert!(
        matches!(Step::parse(&step), Step::RulingSaved { .. }),
        "{step}"
    );
    flow.rig.write(&flow.run, Event::StepChanged { step });
}

#[test]
fn a_head_the_council_passed_keeps_its_place_after_the_gate_is_turned_down() {
    for gate in TO_THE_COUNCIL {
        let mut flow = starts_at(CouncilGate::Decides);
        assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: 12 });
        turned(&mut flow, gate);
        assert_eq!(flow.rig.config.review, Review::Council, "{gate:?}");
        let events = flow.rig.events(&flow.run);
        let pass = gate_pass(&events, &flow.rig.config).unwrap();
        assert!(pass.reviewed, "{gate:?}");
    }
}

#[test]
fn a_head_review_gate_passed_keeps_its_place_after_the_council_decides() {
    for gate in TO_THE_COUNCIL {
        let mut flow = starts_at(gate);
        flow.gate_passes();
        assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
        turned(&mut flow, CouncilGate::Decides);
        assert_eq!(flow.rig.config.review, Review::ReviewGate, "{gate:?}");
        let events = flow.rig.events(&flow.run);
        let pass = gate_pass(&events, &flow.rig.config).unwrap();
        assert!(pass.reviewed, "{gate:?}");
    }
}

#[test]
fn a_pull_request_with_an_open_finding_of_the_council_stays_with_it() {
    for gate in TO_THE_COUNCIL {
        let mut flow = left_with_a_council_finding();
        flow.pushes(NEXT);
        turned(&mut flow, gate);
        assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: 12 });
        assert_eq!(flow.count("council-requested "), 2, "{gate:?}");
        assert_eq!(flow.count("review-session-requested "), 0, "{gate:?}");
    }
}

#[test]
fn a_pull_request_with_an_open_finding_of_review_gate_stays_with_it() {
    let mut flow = left_with_a_review_gate_finding();
    flow.pushes(NEXT);
    turned(&mut flow, CouncilGate::Decides);
    let before = flow.count("review-session-requested ");
    flow.gate_passes();
    flow.until("review-session-requested ", before);
    assert_eq!(flow.count("council-requested "), 0);
    assert_eq!(
        reviewer_under(&flow, CouncilGate::Decides),
        Review::ReviewGate
    );
}

#[test]
fn a_later_attempt_stays_while_the_attempt_before_left_a_finding_open() {
    let flow = left_with_a_review_gate_finding().second_run(HEAD);
    let mut flow = flow;
    turned(&mut flow, CouncilGate::Decides);
    assert_eq!(flow.rig.config.review, Review::ReviewGate);
    let mut flow = left_with_a_council_finding().second_run(HEAD);
    turned(&mut flow, CouncilGate::Off);
    assert_eq!(flow.rig.config.review, Review::Council);
}

#[test]
fn a_gate_session_placed_for_the_council_is_followed_by_its_review() {
    for gate in TO_THE_COUNCIL {
        let mut flow = starts_at(CouncilGate::Decides);
        flow.gate_passes();
        assert!(
            flow.has("gate-session-reviewer 1 council"),
            "{:#?}",
            flow.steps()
        );
        turned(&mut flow, gate);
        flow.until("council-started ", 0);
        flow.rig.worker.on_council_state(Ok(passed()));
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        assert_eq!(flow.count("review-session-requested "), 0, "{gate:?}");
    }
}

#[test]
fn a_gate_session_placed_for_review_gate_is_followed_by_its_review() {
    for gate in TO_THE_COUNCIL {
        let mut flow = starts_at(gate);
        flow.gate_passes();
        assert!(!flow.has("gate-session-reviewer "), "{:#?}", flow.steps());
        turned(&mut flow, CouncilGate::Decides);
        assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
        assert_eq!(flow.count("council-requested "), 0, "{gate:?}");
    }
}

#[test]
fn a_pull_request_nothing_holds_gets_its_next_review_from_the_new_reviewer() {
    for gate in TO_THE_COUNCIL {
        let flow = starts_at(CouncilGate::Decides);
        assert_ne!(reviewer_under(&flow, gate), Review::Council, "{gate:?}");
        let flow = starts_at(gate);
        assert_eq!(reviewer_under(&flow, CouncilGate::Decides), Review::Council);
    }
}

#[test]
fn a_new_head_after_a_pass_goes_to_the_new_reviewer() {
    let mut flow = starts_at(CouncilGate::Decides);
    assert_eq!(flow.reviewed(passed()), GateStep::Passed { pr: 12 });
    let mut flow = flow.resumed_run(NEXT, "2026-07-01T00:00:00Z");
    turned(&mut flow, CouncilGate::Off);
    assert_eq!(flow.rig.config.review, Review::ReviewGate);
    let mut flow = starts_at(CouncilGate::Off);
    flow.gate_passes();
    assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
    let mut flow = flow.resumed_run(NEXT, "2026-07-01T00:00:00Z");
    turned(&mut flow, CouncilGate::Decides);
    assert_eq!(flow.rig.config.review, Review::Council);
}

#[test]
fn settling_the_councils_last_open_finding_moves_the_pull_request_at_once() {
    let mut flow = starts_at(CouncilGate::Decides);
    flow.sent_back(&["c1", "c2"]);
    council_finding_settled(&flow, "c1");
    assert_eq!(reviewer_under(&flow, CouncilGate::Off), Review::Council);
    council_finding_settled(&flow, "c2");
    assert_eq!(reviewer_under(&flow, CouncilGate::Off), Review::ReviewGate);
    assert_eq!(reviewer_under(&flow, CouncilGate::Advises), Review::Shadow);
}

#[test]
fn ruling_out_review_gates_last_open_finding_moves_the_pull_request_at_once() {
    let flow = left_with_a_review_gate_finding();
    let ids = open_ids(&flow);
    assert!(!ids.is_empty());
    assert_eq!(
        reviewer_under(&flow, CouncilGate::Decides),
        Review::ReviewGate
    );
    ruled_wrong(&flow, &ids);
    assert_eq!(reviewer_under(&flow, CouncilGate::Decides), Review::Council);
}

#[test]
fn a_review_key_in_the_file_moves_every_pull_request_as_it_did() {
    let mut flow = left_with_a_council_finding();
    flow.rig.config.review_set = true;
    flow.rig.config.review = Review::ReviewGate;
    assert_eq!(
        reviewer_under(&flow, CouncilGate::Decides),
        Review::ReviewGate
    );
}

#[test]
fn a_gate_change_ends_no_running_council() {
    for gate in TO_THE_COUNCIL {
        let mut flow = starts_at(CouncilGate::Decides);
        flow.started();
        turned(&mut flow, gate);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(!flow.has("review-dropped "), "{:#?}", flow.steps());
        flow.rig.worker.on_council_state(Ok(passed()));
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        assert_eq!(flow.starts().len(), 1, "{gate:?}");
    }
}

#[test]
fn a_gate_change_ends_no_running_review_gate() {
    let mut flow = starts_at(CouncilGate::Advises);
    flow.gate_passes();
    flow.until("review-session-started ", 0);
    turned(&mut flow, CouncilGate::Decides);
    assert!(!flow.has("review-dropped "));
    assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
    assert_eq!(flow.count("review-session-requested "), 1);
}

#[test]
fn removing_every_member_ends_no_running_council() {
    let mut flow = starts_at(CouncilGate::Decides);
    flow.settings.council.members = vec![Default::default()];
    flow.started();
    flow.settings.council.members.clear();
    assert_eq!(flow.go(), GateStep::Running);
    flow.rig.worker.on_council_state(Ok(passed()));
    assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
    assert_eq!(flow.starts().len(), 1);
}

mod a_review_that_backs_off {
    use super::*;

    fn waits_for(flow: &mut Flow, prefix: &str, before: usize) {
        for _ in 0..4 {
            if flow.count(prefix) > before {
                return;
            }
            flow.go();
        }
        assert!(flow.count(prefix) > before, "{:#?}", flow.steps());
    }

    #[test]
    fn a_council_that_could_not_run_is_asked_again_after_the_gate_is_turned_down() {
        for gate in TO_THE_COUNCIL {
            let mut flow = starts_at(CouncilGate::Decides);
            let step = flow.reviewed(CouncilReviewRead::Lost);
            assert!(matches!(step, GateStep::BackingOff { .. }), "{step:?}");
            turned(&mut flow, gate);
            assert_eq!(flow.rig.config.review, Review::Council, "{gate:?}");
            waits_for(&mut flow, "council-requested ", 1);
            flow.until("council-started ", 1);
            flow.rig.worker.on_council_state(Ok(passed()));
            assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
            assert_eq!(flow.count("review-session-requested "), 0, "{gate:?}");
        }
    }

    #[test]
    fn a_review_gate_that_could_not_run_is_asked_again_after_the_council_decides() {
        for gate in TO_THE_COUNCIL {
            let mut flow = starts_at(gate);
            flow.gate_passes();
            flow.until("review-session-started ", 0);
            flow.gate_is(SessionState::Finished);
            flow.rig
                .worker
                .on_review_read(Ok(ReviewRead::from(ReviewState::Lost)));
            flow.rig.worker.on_factory_file(Ok(FileRead {
                head: flow.head.clone(),
                ..FileRead::default()
            }));
            waits_for(&mut flow, "review-could-not-run ", 0);
            turned(&mut flow, CouncilGate::Decides);
            assert_ne!(flow.rig.config.review, Review::Council, "{gate:?}");
            waits_for(&mut flow, "review-session-requested ", 1);
            flow.until("review-session-started ", 1);
            assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
            assert_eq!(flow.count("council-requested "), 0, "{gate:?}");
        }
    }
}

#[test]
fn who_reviews_a_run_is_read_once_in_a_pass_and_again_in_the_next() {
    let flow = left_with_a_council_finding();
    let gate = CouncilGate::Off;
    another_pass(&flow);
    assert_eq!(reviewer_under(&flow, gate), Review::Council);
    let asked = CouncilSettleRecord {
        run: flow.run.clone(),
        repo: REPO.into(),
        pr: 12,
        finding: "c1".into(),
        reason: "that is intended".into(),
        ms: 1,
    };
    assert_eq!(flow.rig.ctx().ledger.settle_council(&[asked]).unwrap(), 1);
    assert_eq!(reviewer_under(&flow, gate), Review::Council);
    another_pass(&flow);
    assert_eq!(reviewer_under(&flow, gate), Review::ReviewGate);
}

mod the_council_decides {
    use super::*;
    use crate::factory::runs::gating::{KeptBecause, KeptPull, kept_by_review_gate};
    use crate::factory::runs::question::History;

    fn kept(flow: &Flow) -> Option<KeptPull> {
        let ctx = flow.rig.ctx();
        let events = flow.rig.events(&flow.run);
        kept_by_review_gate(&History::of(&ctx), &flow.run, &events).unwrap()
    }

    fn for_reason(because: KeptBecause) -> Option<KeptPull> {
        Some(KeptPull {
            pr: 12,
            because,
            left: false,
        })
    }

    #[test]
    fn a_pull_request_review_gate_passed_is_kept_as_passed() {
        let mut flow = starts_at(CouncilGate::Advises);
        flow.gate_passes();
        assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
        assert_eq!(kept(&flow), for_reason(KeptBecause::Passed));
    }

    #[test]
    fn a_pull_request_whose_head_moved_after_review_gate_passed_it_is_not_kept() {
        let mut flow = starts_at(CouncilGate::Advises);
        flow.gate_passes();
        assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
        let mut events = flow.rig.events(&flow.run);
        let mut moved = events
            .iter()
            .rfind(|event| event.data["step"].is_string())
            .unwrap()
            .clone();
        let head = NEXT.to_owned();
        moved.data["step"] = Step::GateHeadMoved { attempt: 1, head }.to_string().into();
        events.push(moved);
        let ctx = flow.rig.ctx();
        let kept = kept_by_review_gate(&History::of(&ctx), &flow.run, &events).unwrap();
        assert_eq!(kept, None);
        let config = flow.rig.config.clone().with_gate(CouncilGate::Decides);
        let config = with_its_reviewer(&ctx, &flow.run, &events, config).unwrap();
        assert_eq!(config.review, Review::Council);
    }

    #[test]
    fn a_pull_request_with_an_open_finding_is_kept_until_it_is_settled() {
        let flow = left_with_a_review_gate_finding();
        assert_eq!(kept(&flow), for_reason(KeptBecause::OpenFinding));
        let ids = open_ids(&flow);
        ruled_wrong(&flow, &ids);
        assert_eq!(kept(&flow), None);
    }

    #[test]
    fn a_later_attempt_is_kept_for_the_finding_the_attempt_before_left() {
        let flow = left_with_a_review_gate_finding().second_run(HEAD);
        assert_eq!(kept(&flow), for_reason(KeptBecause::OpenFinding));
    }

    fn left_to_the_next() -> Option<KeptPull> {
        for_reason(KeptBecause::OpenFinding).map(|kept| KeptPull { left: true, ..kept })
    }

    fn stopped(flow: &Flow) {
        flow.rig.write(
            &flow.run,
            Event::Finished {
                outcome: crate::factory::ledger::events::Outcome::Stuck,
                total_ms: 1,
                gate_attempts: 1,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        );
    }

    #[test]
    fn a_stopped_run_leaves_its_finding_to_the_next_attempt() {
        let flow = left_with_a_review_gate_finding();
        stopped(&flow);
        assert_eq!(kept(&flow), left_to_the_next());
        let flow = left_with_a_review_gate_finding();
        let ids = open_ids(&flow);
        ruled_wrong(&flow, &ids);
        stopped(&flow);
        assert_eq!(kept(&flow), None);
    }

    #[test]
    fn a_stopped_run_review_gate_passed_or_was_reviewing_is_not_kept() {
        let mut flow = starts_at(CouncilGate::Advises);
        flow.gate_passes();
        flow.until("review-session-started ", 0);
        stopped(&flow);
        assert_eq!(kept(&flow), None);
        let mut flow = starts_at(CouncilGate::Advises);
        flow.gate_passes();
        assert_eq!(ends_review_gate(&mut flow, 0), GateStep::Passed { pr: 12 });
        stopped(&flow);
        assert_eq!(kept(&flow), None);
    }

    #[test]
    fn an_attempt_with_no_pull_request_yet_is_kept_for_the_one_before() {
        let flow = left_with_a_review_gate_finding();
        stopped(&flow);
        let ctx = flow.rig.ctx();
        let next = RunId::new(flow.run.repo(), flow.run.issue(), flow.run.attempt() + 1).unwrap();
        let kept = kept_by_review_gate(&History::of(&ctx), &next, &[]).unwrap();
        assert_eq!(kept, left_to_the_next());
    }

    #[test]
    fn a_pull_request_review_gate_reviews_now_is_kept_as_in_review() {
        let mut flow = starts_at(CouncilGate::Advises);
        flow.gate_passes();
        flow.until("review-session-started ", 0);
        assert_eq!(kept(&flow), for_reason(KeptBecause::InReview));
    }

    #[test]
    fn a_pull_request_the_council_holds_or_nothing_holds_is_not_kept() {
        let flow = starts_at(CouncilGate::Advises);
        assert_eq!(kept(&flow), None);
        assert_eq!(kept(&left_with_a_council_finding()), None);
        let mut flow = starts_at(CouncilGate::Decides);
        flow.started();
        assert_eq!(kept(&flow), None);
    }

    #[test]
    fn every_pull_request_listed_is_one_that_stays_and_no_other() {
        let mut passed_one = starts_at(CouncilGate::Advises);
        passed_one.gate_passes();
        ends_review_gate(&mut passed_one, 0);
        let mut in_review = starts_at(CouncilGate::Advises);
        in_review.gate_passes();
        in_review.until("review-session-started ", 0);
        for flow in [
            passed_one,
            in_review,
            left_with_a_review_gate_finding(),
            starts_at(CouncilGate::Advises),
        ] {
            let stays = reviewer_under(&flow, CouncilGate::Decides) == Review::ReviewGate;
            assert_eq!(kept(&flow).is_some(), stays, "{:#?}", flow.steps());
        }
    }
}
