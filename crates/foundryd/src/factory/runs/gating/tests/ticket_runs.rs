use super::council::{self, Flow, checks, done_with, found, passed, poster, verdict};
use super::gate_sessions::gate_session_in_ci::{receipt_on, view_at};
use super::recovery::a_failure_owed_to_a_session_that_has_ended::{firsts, placed};
use super::review_sessions::review_session::result;
use super::*;
use crate::factory::config::Review;
use crate::factory::github::fake::{FakePull, Op};
use crate::factory::github::read::CheckState;
use crate::factory::messages::Message;
use crate::factory::review;
use crate::factory::runs::building::{self, BuildStep};
use crate::factory::runs::resume::{self, ResumeStep};
use crate::factory::runs::ruling;
use crate::factory::runs::start::{self, ClaimOutcome, StartStep};
use crate::factory::tests::tickets::{SECTION, TITLE, Tickets, ticket};
use crate::factory::worker::ReviewState;
use crate::sessions::turns::TurnText;
use foundry_proto::settings::DisputedFindingMode;

const PR_BODY: &str = "ISS-123 https://tracker.example/acme/issue/ISS-123";

const GITHUB_ISSUE_CALLS: [Op; 24] = [
    Op::Snapshot,
    Op::ListIssues,
    Op::Issue,
    Op::IssueLabels,
    Op::Approval,
    Op::ClaimedApproval,
    Op::TextCheck,
    Op::TextEditedSince,
    Op::MergedHold,
    Op::OpenBlockers,
    Op::TextBlockers,
    Op::ActivitySince,
    Op::SetState,
    Op::SetIssueLabel,
    Op::RetryStuck,
    Op::Assign,
    Op::Unassign,
    Op::IssueComments,
    Op::InstructorComments,
    Op::TrustedComments,
    Op::CreateIssueComment,
    Op::EditIssueComment,
    Op::LabelNames,
    Op::OpenPullRequestsClosing,
];

struct Played {
    flow: Flow,
    tickets: Arc<Tickets>,
}

fn publish(rig: &Rig, branch: &str) {
    rig.fake.set_tip(REPO, "main", BASE_TIP);
    rig.fake.set_tip(REPO, branch, HEAD);
    for at in [BASE_TIP, HEAD] {
        rig.fake
            .put_file(REPO, ".dw/config.yml", at, DEFAULT_CONFIG);
    }
    let mut pull = FakePull::new(12, branch, HEAD);
    pull.title = TITLE.into();
    pull.body = PR_BODY.into();
    rig.fake.put_pull(REPO, pull);
    checks(&rig.fake, HEAD, CheckState::Passed);
}

impl Played {
    fn on(review: Review) -> Self {
        Self::of(
            review,
            Tickets::new(REPO, LOGIN, "factory:ready", LABELED_AT),
            |_| {},
        )
    }

    fn of(review: Review, tickets: Tickets, once_claimed: impl FnOnce(&Tickets)) -> Self {
        let mut rig = Rig::on_fake();
        for op in GITHUB_ISSUE_CALLS {
            rig.fake.fail(op, usize::MAX);
        }
        rig.fake.set_tip(REPO, "release", BASE_TIP);
        let tickets = Arc::new(tickets);
        rig.tracker = Hiding::new(
            tickets.over(rig.fake.clone()),
            Arc::new(|text: &str| text.to_owned()),
        )
        .with_poster(poster())
        .with_council_poster(rig.fake.council_posting())
        .with_arbiter_poster(poster());
        council::configure(&mut rig, review);
        rig.config.gate_in_ci = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        rig.worker.on_create(Ok(workspace()));
        rig.worker.on_start_session(Ok(session()));
        let claimed = start::claim(
            &rig.ctx(),
            &shared(),
            ticket(),
            Target::Machine(rig.machine),
        )
        .unwrap();
        let ClaimOutcome::Claimed { run } = claimed else {
            panic!("{claimed:?}");
        };
        once_claimed(&tickets);
        start::advance(&rig.ctx(), &run, &shared()).unwrap();
        let branch = rig
            .worker
            .calls()
            .into_iter()
            .find_map(|call| match call {
                Call::Create { request, .. } => Some(request.name),
                _ => None,
            })
            .unwrap();
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, workspace(), &branch))
            .build();
        assert_eq!(
            start::advance(&rig.ctx(), &run, &shared()).unwrap(),
            StartStep::Started { session: session() }
        );
        publish(&rig, &branch);
        Self {
            flow: Flow::playing(rig, run),
            tickets,
        }
    }

    fn builds(&mut self) {
        self.says(format!("Built.\nFACTORY-DONE: {URL12}"));
        let Flow { rig, run, turn, .. } = &mut self.flow;
        show(rig, run, SessionState::Idle, 1, &[]);
        let built = building::advance(&rig.ctx(), run).unwrap();
        assert!(matches!(built, BuildStep::ReadyForGate { .. }), "{built:?}");
        view_at(rig, run, SessionState::Idle, None, None, *turn);
    }

    fn says(&self, message: String) {
        self.flow.rig.worker.on_turn(Ok(TurnText {
            message,
            question: None,
            api_error: None,
        }));
    }

    fn review_gate_says(&mut self, status: &str, score: i64, text: &str) -> GateStep {
        let flow = &mut self.flow;
        flow.gate_passes();
        flow.gate_is(SessionState::Finished);
        for _ in 0..4 {
            flow.go();
            if !flow.rig.worker.review_starts().is_empty() {
                break;
            }
        }
        let state = review::posted_state_block(&review::posted_round_state(status, score, HEAD));
        flow.rig.fake.add_typed_comment(
            REPO,
            12,
            (council::BOT, "Bot"),
            flow.rig.ledger.now_ms(),
            &format!(
                "{}\nscore **{score}/5** · {status}\n\n{state}",
                review::POSTED_MARKER
            ),
        );
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        flow.rig.worker.on_factory_file(Ok(receipt_on(text, HEAD)));
        flow.go()
    }

    fn disputes(&mut self) -> GateStep {
        self.says("F1 is wrong: the test covers it.\n\nFACTORY-STOP: stuck".into());
        let Flow { rig, run, .. } = &mut self.flow;
        view_at(rig, run, SessionState::Idle, None, None, 2);
        let stopped = building::advance(&rig.ctx(), run).unwrap();
        let BuildStep::Ruling(asked) = stopped else {
            panic!("{stopped:?}");
        };
        rig.worker.on_create(Ok(workspace()));
        ruling::advance(
            &rig.ctx(),
            run,
            &shared(),
            &mut open_slots(),
            &crate::factory::placing::Alone,
            &asked,
        )
        .unwrap()
    }

    fn first(&self) -> Message {
        self.flow
            .rig
            .worker
            .calls()
            .into_iter()
            .find_map(|call| match call {
                Call::StartSession { first, .. } => Some(first),
                _ => None,
            })
            .unwrap()
    }

    fn base(&self) -> String {
        self.flow
            .rig
            .worker
            .calls()
            .into_iter()
            .find_map(|call| match call {
                Call::Create { request, .. } => match request.checkout {
                    Checkout::NewBranch { base, .. } => Some(base),
                    other => panic!("{other:?}"),
                },
                _ => None,
            })
            .unwrap()
    }

    fn launched_titles(&self) -> Vec<Option<String>> {
        let Flow { rig, run, .. } = &self.flow;
        rig.ledger
            .read(run)
            .unwrap()
            .into_iter()
            .filter_map(
                |event| match Event::from_parts(&event.event, &event.data)? {
                    Event::SessionLaunched { title, .. } => Some(title),
                    _ => None,
                },
            )
            .collect()
    }

    fn gate_brief(&self) -> String {
        self.flow
            .rig
            .worker
            .calls()
            .into_iter()
            .find_map(|call| match call {
                Call::StartGateSession { first, .. } => first.body,
                _ => None,
            })
            .unwrap()
    }

    fn reads_nothing_on_github(&self) {
        let made: Vec<_> = self
            .flow
            .rig
            .fake
            .calls()
            .into_iter()
            .filter(|(op, _)| GITHUB_ISSUE_CALLS.contains(op))
            .collect();
        assert_eq!(made, Vec::new());
    }
}

#[track_caller]
fn claimed_text(said: &str) {
    assert!(said.contains("CLAIMED-TEXT"), "{said}");
    assert!(!said.contains("EDITED-TEXT"), "{said}");
}

#[test]
fn a_ticket_s_build_starts_on_its_key_with_its_text_in_the_brief() {
    let played = Played::on(Review::Off);
    let first = played.first();
    assert!(
        first
            .line
            .starts_with(&format!("/factory-build {REPO}#ISS-123 ")),
        "{}",
        first.line
    );
    let body = first.body.unwrap();
    assert!(body.ends_with(&format!("\n\n{SECTION}")), "{body}");
    played.reads_nothing_on_github();
}

#[test]
fn a_ticket_edited_before_its_launch_is_built_on_the_base_and_title_it_was_claimed_with() {
    let tickets = Tickets::new(REPO, LOGIN, "factory:ready", LABELED_AT)
        .with_body("CLAIMED-TEXT\n\n## Base\n\nrelease\n");
    let played = Played::of(Review::Off, tickets, Tickets::edited);
    assert_eq!(played.base(), "release");
    assert_eq!(played.launched_titles(), [Some(TITLE.to_owned())]);
    played.reads_nothing_on_github();
}

#[test]
fn a_base_added_to_a_ticket_after_its_claim_is_not_the_run_s() {
    let tickets = Tickets::new(REPO, LOGIN, "factory:ready", LABELED_AT);
    let played = Played::of(Review::Off, tickets, Tickets::edited);
    assert_eq!(played.base(), "main");
}

#[test]
fn a_ticket_edited_half_way_is_built_gated_and_reviewed_by_review_gate_on_its_claimed_text() {
    let mut played = Played::on(Review::ReviewGate);
    played.tickets.edited();
    played.builds();
    let step = played.review_gate_says("done", 5, &result(0, "done", 1, (0, 0)));
    assert!(
        matches!(step, GateStep::Passed { .. }),
        "{step:?} {:?}",
        played.flow.steps()
    );
    let starts = played.flow.rig.worker.review_starts();
    let [asked] = starts.as_slice() else {
        panic!("{:?}", played.flow.steps());
    };
    claimed_text(&serde_json::to_string(&asked.review).unwrap());
    claimed_text(&played.gate_brief());
    played.reads_nothing_on_github();
}

#[test]
fn a_ticket_edited_half_way_is_reviewed_by_the_council_on_its_claimed_text() {
    let mut played = Played::on(Review::Council);
    played.tickets.edited();
    played.builds();
    let step = played.flow.reviewed(passed());
    assert!(
        matches!(step, GateStep::Passed { .. }),
        "{step:?} {:?}",
        played.flow.steps()
    );
    for start in played.flow.starts() {
        claimed_text(&start.issue_body);
        assert!(start.issue_body.contains("Do it in Rust."));
    }
    assert_eq!(played.flow.starts().len(), 1);
    claimed_text(&played.gate_brief());
    played.reads_nothing_on_github();
}

#[test]
fn a_ticket_edited_half_way_is_ruled_on_by_the_arbiter_on_its_claimed_text() {
    let mut played = Played::on(Review::ReviewGate);
    played.flow.rig.settings.director.disputed_finding = DisputedFindingMode::Rule;
    played.tickets.edited();
    played.builds();
    let step = played.review_gate_says("open", 3, &result(10, "open", 1, (1, 0)));
    assert!(matches!(step, GateStep::SentBack { .. }), "{step:?}");
    assert_eq!(played.disputes(), GateStep::Running);
    let starts = played.flow.rig.worker.arbiter_starts();
    let [asked] = starts.as_slice() else {
        panic!("{:?}", played.flow.steps());
    };
    claimed_text(&asked.issue_body);
    assert!(asked.issue_body.contains("Do it in Rust."));
    played.reads_nothing_on_github();
}

#[test]
fn a_long_review_leaves_the_ticket_s_text_whole_in_the_brief_of_a_resumed_session() {
    let mut played = Played::on(Review::Council);
    played.builds();
    played.flow.started();
    let faults = (1..=1500)
        .map(|n| found(&format!("c{n}"), &"x".repeat(60)))
        .collect();
    let Flow { rig, run, turn, .. } = &mut played.flow;
    rig.worker.on_council_state(Ok(done_with(
        [
            verdict(false, faults, &[]),
            verdict(true, Vec::new(), &[]),
            verdict(true, Vec::new(), &[]),
        ],
        false,
    )));
    view_at(rig, run, SessionState::Finished, None, None, *turn);
    assert_eq!(go(rig, run), GateStep::Resuming { attempt: 1 });
    placed(rig, run);
    assert!(matches!(
        resume::advance(&rig.ctx(), run).unwrap(),
        ResumeStep::Started { .. }
    ));
    let [(_, first)] = &firsts(rig)[..] else {
        panic!("{:?}", rig.steps(run));
    };
    let body = first.body.as_deref().unwrap();
    assert!(body.len() <= messages::BODY_LIMIT, "{}", body.len());
    assert!(body.contains("c1 | "), "{body}");
    assert!(body.ends_with(&format!("\n\n{SECTION}")), "{body}");
}
