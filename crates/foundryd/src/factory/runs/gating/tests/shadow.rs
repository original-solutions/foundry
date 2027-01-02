use super::council::{
    BOT, Flow, NEXT, begin, checks, done_with, finds, passed, poster, tracker, verdict,
};
use super::gate_sessions::gate_session_in_ci::built_at;
use super::review_sessions::review_session::result;
use super::*;
use crate::factory::config::Review;
use crate::factory::council::{RUNS_BRANCH_GONE, shadow_marker};
use crate::factory::github::NoPoster;
use crate::factory::github::fake::{FakePull, Op};
use crate::factory::github::read::{
    BranchRules, CheckState, CheckStatus, ChecksRule, Mergeable, PullHead,
    ReviewState as PullReviews, RulesetView, RunPull, WorkflowRun,
};
use crate::factory::placing::Alone;
use crate::factory::runs::gating::UNSEEN_PASSES;
use crate::factory::runs::{RunReads, shadow};
use crate::factory::worker::{
    CouncilFindingState, CouncilNoRun, CouncilReviewRead, CouncilReviewStart, FileRead, ReviewState,
};
use crate::test_log::Logged;
use foundry_proto::factory::{AccountRecord, IdentityKey, Provider};
use foundry_proto::messages::COUNCIL_REVIEW_SINCE;

const HEADING: &str = "Shadow council: decides nothing";
const COULD_NOT: &str = "This shadow review could not run: ";
const MOVED_TIP: &str = "0000000000000000000000000000000000000009";

const WOULD: &str = "Would merge with review: council and autonomy: merge:";

fn would(comment: &str) -> &str {
    comment
        .lines()
        .find(|line| line.starts_with(WOULD))
        .unwrap_or_else(|| panic!("no would-merge line: {comment}"))
}

fn shadow_ws(k: u32) -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x5e00 + u128::from(k)))
}

struct Live {
    run: RunId,
    k: u32,
    head: String,
    workspace: WorkspaceId,
}

struct Side {
    flow: Flow,
    live: Vec<Live>,
    gone: Option<Duration>,
    accounts: Vec<AccountRecord>,
}

impl Side {
    fn asked() -> Side {
        Side::asked_of(begin(Review::Shadow))
    }

    fn asked_of(flow: Flow) -> Side {
        let mut side = Side {
            flow,
            live: Vec::new(),
            gone: None,
            accounts: Vec::new(),
        };
        side.asks();
        side
    }

    fn running() -> Side {
        let mut side = Side::asked();
        side.starts();
        side
    }

    fn asks(&mut self) {
        let before = self.flow.count("review-session-requested ");
        self.flow.gate_passes();
        self.flow.until("review-session-requested ", before);
    }

    fn k(&self) -> u32 {
        self.flow.last_k()
    }

    fn shows(&mut self) {
        let gate = (self.flow.k > 0).then_some((self.flow.k, SessionState::Finished));
        let mut view = built_at(
            &self.flow.run,
            SessionState::Idle,
            gate,
            self.gone,
            self.flow.turn,
        );
        for live in &self.live {
            let name = gate::shadow_name(&live.run, live.k);
            let mut record = workspace_record(machine(), live.workspace, &name);
            record.body.base = live.head.clone();
            record.body.branch = String::new();
            view = view.workspace(record);
        }
        for account in &self.accounts {
            view = view.account(account.clone());
        }
        self.flow.rig.view = view.build();
    }

    fn drives(&mut self) {
        self.shows();
        self.drives_as_seen();
    }

    fn drives_as_seen(&self) {
        shadow::drive(&self.flow.rig.ctx(), &self.flow.settings, &Alone, machine()).unwrap();
    }

    fn starts(&mut self) {
        let before = self.flow.starts().len();
        let k = self.k();
        self.flow.rig.worker.on_create(Ok(shadow_ws(k)));
        self.drives();
        assert_eq!(self.flow.starts().len(), before + 1, "{:?}", self.calls());
        self.live.push(Live {
            run: self.flow.run.clone(),
            k,
            head: self.flow.head.clone(),
            workspace: shadow_ws(k),
        });
        self.shows();
    }

    fn reads(&mut self, read: CouncilReviewRead) {
        self.flow.rig.worker.on_council_state(Ok(read));
        self.drives();
    }

    fn shows_up(&mut self, workspace: WorkspaceId) {
        self.live.push(Live {
            run: self.flow.run.clone(),
            k: 2,
            head: HEAD.into(),
            workspace,
        });
    }

    fn restarts(&mut self) {
        self.flow.rig.reads = Arc::new(Mutex::new(RunReads::default()));
    }

    fn calls(&self) -> Vec<Call> {
        calls(&self.flow.rig)
    }

    fn created(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Create { request, .. } if request.name.contains("-s") => Some(request.name),
                _ => None,
            })
            .collect()
    }

    fn comments(&self) -> Vec<String> {
        self.flow
            .comments()
            .into_iter()
            .filter(|body| body.starts_with(HEADING))
            .collect()
    }

    fn only_comment(&self) -> String {
        let comments = self.comments();
        assert_eq!(comments.len(), 1, "{comments:?}");
        comments[0].clone()
    }

    fn archives(&self) -> Vec<WorkspaceId> {
        archived(&self.flow.rig)
            .into_iter()
            .filter(|id| self.live.iter().any(|live| live.workspace == *id))
            .collect()
    }

    fn comment_reads(&self) -> usize {
        self.flow
            .rig
            .fake
            .calls()
            .iter()
            .filter(|(op, _)| *op == Op::CouncilMarked)
            .count()
    }

    fn holds(&self) -> Vec<String> {
        self.flow
            .rig
            .ctx()
            .reads()
            .shadows
            .made()
            .into_iter()
            .collect()
    }

    fn shadow_steps(&self) -> Vec<String> {
        self.flow
            .steps()
            .into_iter()
            .filter(|step| {
                step.starts_with("council-")
                    && !step.starts_with("council-shadow-")
                    && !step.starts_with("council-seats ")
            })
            .collect()
    }

    fn incomplete(&self, reason: &str) {
        let marker = shadow_marker(&self.flow.run, 2, HEAD);
        assert_eq!(
            self.only_comment(),
            format!("{HEADING}\n{COULD_NOT}{reason}.\n\n{marker}")
        );
        let steps = self.shadow_steps();
        assert_eq!(steps.len(), 1, "{steps:?}");
        assert!(
            steps[0].starts_with(&format!("council-shadow 2 {HEAD} incomplete ")),
            "{steps:?}"
        );
    }

    fn kept_in_full(&self) -> String {
        self.flow
            .steps()
            .into_iter()
            .filter_map(|step| match Step::parse(&step) {
                Step::CouncilShadowWhy { why, .. } => Some(why),
                _ => None,
            })
            .collect()
    }

    fn seat_names_an_account(&mut self) -> AccountRecord {
        self.seats_name_an_account(&[foundry_proto::settings::CouncilLens::Intent])
    }

    fn seats_name_an_account(
        &mut self,
        lenses: &[foundry_proto::settings::CouncilLens],
    ) -> AccountRecord {
        let account = AccountRecord {
            provider: Provider::Claude,
            identity: IdentityKey::new("key", "person@example.com"),
            email: "person@example.com".into(),
            ..super::council::start::openai_key()
        };
        for lens in lenses {
            self.flow.settings.council = self.flow.settings.council.clone().with(
                *lens,
                foundry_proto::settings::CouncilSeat {
                    account: Some(account.identity.clone()),
                    ..foundry_proto::settings::CouncilSeat::default()
                },
            );
        }
        self.accounts = vec![account.clone()];
        account
    }

    fn finishes_run(&self, merged: bool) {
        let mut pull = FakePull::new(12, BRANCH, &self.flow.head);
        pull.pull.open = false;
        pull.pull.merged = merged;
        self.flow.rig.fake.put_pull(REPO, pull);
        self.flow.rig.write(
            &self.flow.run,
            Event::Finished {
                outcome: crate::factory::ledger::events::Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        );
    }

    fn writes(&self) -> Vec<Op> {
        self.flow
            .rig
            .fake
            .writes()
            .into_iter()
            .map(|(op, _)| op)
            .collect()
    }

    fn review_gate_sends_back(&mut self) {
        self.flow.until("review-session-started ", 0);
        self.flow.gate_is(SessionState::Finished);
        let head = self.flow.head.clone();
        let text = result(10, "open", 1, (1, 0)).replace(HEAD, &head);
        let body = format!(
            "{}\nscore **3/5** · open\n\n{}",
            crate::factory::review::POSTED_MARKER,
            crate::factory::review::posted_state_block(
                &crate::factory::review::posted_round_state("open", 3, &head)
            )
        );
        let at = self.flow.after_now();
        self.flow.says(BOT, "Bot", at, &body);
        self.flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        self.flow.rig.worker.on_factory_file(Ok(FileRead {
            text: Some(text),
            head,
            ..FileRead::default()
        }));
        let step = self.flow.go();
        assert!(
            matches!(step, GateStep::SentBack { .. }),
            "{step:?} {:#?}",
            self.flow.steps()
        );
    }
}

pub(super) fn hides_hunter2_in(flow: &mut Flow) {
    let fake = flow.rig.fake.clone();
    flow.rig.tracker = Hiding::new(
        fake.clone(),
        Arc::new(|text: &str| text.replace("hunter2", "[hidden]")),
    )
    .with_poster(poster())
    .with_council_poster(fake.council_posting());
}

fn unreachable<T>() -> Result<T, WorkerError> {
    Err(WorkerError::Unreachable("no route".into()))
}

fn refused<T>() -> Result<T, WorkerError> {
    Err(WorkerError::Failed("the disk is full".into()))
}

mod asked {
    use super::*;

    #[test]
    fn a_review_gate_request_starts_one_council_on_its_head_in_its_own_workspace() {
        let mut side = Side::asked();
        let steps = side.flow.steps();
        side.starts();
        assert_eq!(side.k(), 2);
        let request = side
            .calls()
            .into_iter()
            .find_map(|call| match call {
                Call::Create { target, request } if request.name == "fac/8-1-s2" => {
                    Some((target, request))
                }
                _ => None,
            })
            .expect("no shadow workspace was made");
        assert_eq!(request.0, Target::Machine(machine()));
        assert_eq!(request.1.checkout, Checkout::Commit { sha: HEAD.into() });
        assert_eq!(request.1.setup, Setup::None);
        assert_eq!(request.1.tag.run, side.flow.run.to_string());
        assert_eq!(request.1.login.as_deref(), Some(LOGIN));
        let start: CouncilReviewStart = side.flow.starts().remove(0);
        assert_eq!(start.run, "8-1-s2");
        assert_eq!(start.pull_request, 12);
        assert_eq!(start.head, HEAD);
        assert_eq!(start.base, BASE_TIP);
        assert_eq!(start.next_free, 1);
        assert!(start.findings.is_empty());
        assert_eq!(start.title, "Make it faster");
        assert_eq!(start.pull_request_body, "Closes #8");
        assert!(start.issue_body.contains("It works."));
        assert_eq!(start.seats.len(), 3);
        let after = side.flow.steps();
        assert_eq!(after[..steps.len()], steps[..]);
        assert_eq!(
            after[steps.len()..],
            [
                "council-shadow-chosen 2".to_owned(),
                Step::CouncilSeats {
                    kind: CouncilKind::Shadow,
                    k: 2,
                    seats: start.seats,
                }
                .to_string(),
                format!(
                    "council-shadow-asked 2 {} {BASE_TIP} - {}",
                    shadow_ws(2),
                    machine()
                ),
                "council-shadow-started 2".to_owned(),
            ]
        );
    }

    #[test]
    fn a_request_whose_shadow_is_in_flight_starts_no_second_one() {
        let mut side = Side::running();
        side.drives();
        side.restarts();
        side.drives();
        assert_eq!(side.created().len(), 1);
        assert_eq!(side.flow.starts().len(), 1);
    }

    #[test]
    fn a_shadow_the_fleet_view_does_not_show_yet_is_not_started_twice() {
        let mut side = Side::asked();
        side.starts();
        side.live.clear();
        side.drives();
        side.drives();
        assert_eq!(side.created().len(), 1);
        assert_eq!(side.flow.starts().len(), 1);
    }

    #[test]
    fn a_shadow_the_ledger_holds_is_not_started_again_after_a_restart() {
        let mut side = Side::running();
        side.reads(passed());
        side.live.clear();
        side.restarts();
        side.drives();
        assert_eq!(side.created().len(), 1);
    }

    fn asked_again(side: &Side) {
        let steps = side.flow.steps();
        let request = steps
            .iter()
            .find(|step| step.starts_with("review-session-requested "))
            .unwrap();
        let again = request.replacen(" 2 ", " 3 ", 1);
        assert_ne!(&again, request);
        side.flow
            .rig
            .ctx()
            .write_step(
                &side.flow.run,
                &Step::parse(&again),
                &Cause::new(CauseStep::Gate, "asked-again"),
            )
            .unwrap();
    }

    #[test]
    fn a_request_asked_again_on_a_head_whose_shadow_runs_starts_no_second_one() {
        let mut side = Side::running();
        asked_again(&side);
        side.drives();
        side.restarts();
        side.drives();
        assert_eq!(side.created(), ["fac/8-1-s2"]);
    }

    #[test]
    fn a_request_asked_again_on_a_head_whose_shadow_is_done_starts_no_second_one() {
        for read in [passed(), CouncilReviewRead::Lost] {
            let mut side = Side::running();
            side.reads(read);
            side.live.clear();
            asked_again(&side);
            side.restarts();
            side.drives();
            assert_eq!(side.created(), ["fac/8-1-s2"]);
        }
    }

    #[test]
    fn no_other_review_setting_starts_a_shadow() {
        for review in [Review::Off, Review::ReviewGate, Review::Council] {
            let mut side = Side::asked();
            side.flow.rig.config.review = review;
            side.drives();
            assert!(side.created().is_empty(), "{review:?}");
        }
    }

    #[test]
    fn a_shadow_that_runs_is_driven_to_its_end_after_the_setting_is_turned_off() {
        let mut side = Side::running();
        side.flow.rig.config.review = Review::ReviewGate;
        side.reads(passed());
        assert_eq!(side.comments().len(), 1);
        assert_eq!(side.archives().len(), 1);
    }

    #[test]
    fn turning_shadow_on_starts_one_council_on_the_newest_head_alone() {
        let mut side = Side::asked_of(begin(Review::ReviewGate));
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.asks();
        side.flow.rig.config.review = Review::Shadow;
        side.starts();
        side.drives();
        side.restarts();
        side.drives();
        assert_eq!(side.created(), [format!("fac/8-1-s{}", side.k())]);
        assert_eq!(side.flow.starts()[0].head, NEXT);
    }

    #[test]
    fn a_head_the_pull_request_has_left_starts_no_council() {
        let mut side = Side::asked();
        side.flow
            .rig
            .fake
            .put_pull(REPO, FakePull::new(12, BRANCH, NEXT));
        side.drives();
        assert!(side.created().is_empty());
        assert!(side.comments().is_empty());
        assert!(side.shadow_steps().is_empty());
    }

    #[test]
    fn a_shadow_refused_a_place_while_its_head_was_current_still_starts_later() {
        for restarts in [false, true] {
            let mut side = Side::asked();
            side.flow.settings.paused.insert(machine());
            side.drives();
            side.flow.settings.paused.clear();
            side.review_gate_sends_back();
            side.flow.pushes(NEXT);
            side.asks();
            if restarts {
                side.restarts();
            }
            side.flow.rig.worker.on_create(Ok(shadow_ws(2)));
            side.flow.rig.worker.on_create(Ok(shadow_ws(side.k())));
            side.drives();
            assert_eq!(side.created().len(), 2);
            assert_eq!(side.created()[0], "fac/8-1-s2");
            assert_eq!(side.flow.starts()[0].head, HEAD);
            assert_eq!(side.flow.starts()[1].head, NEXT);
        }
    }

    #[test]
    fn a_finished_run_starts_none() {
        let mut side = Side::asked();
        side.finishes_run(true);
        side.drives();
        assert!(side.created().is_empty());
        assert!(side.comments().is_empty());
    }

    #[test]
    fn a_pull_request_closed_before_the_shadow_is_placed_starts_none_and_posts_nothing() {
        let mut side = Side::asked();
        let mut pull = FakePull::new(12, BRANCH, HEAD);
        pull.pull.open = false;
        side.flow.rig.fake.put_pull(REPO, pull);
        side.drives();
        assert!(side.created().is_empty());
        assert!(side.comments().is_empty());
        assert!(side.shadow_steps().is_empty());
    }
}

mod placed {
    use super::*;

    #[test]
    fn a_refused_place_leaves_the_shadow_unstarted_and_a_later_pass_asks_again() {
        let mut side = Side::asked();
        let steps = side.flow.steps();
        side.flow.settings.paused.insert(machine());
        for _ in 0..12 {
            side.drives();
            side.flow.rig.clock.advance(Duration::from_secs(60 * 60));
        }
        assert!(side.created().is_empty());
        assert!(side.comments().is_empty());
        assert_eq!(
            side.flow.steps(),
            [steps, vec!["council-shadow-chosen 2".to_owned()]].concat()
        );
        side.flow.settings.paused.clear();
        side.starts();
        assert_eq!(side.created(), ["fac/8-1-s2"]);
    }

    #[test]
    fn a_machine_below_the_council_protocol_takes_no_shadow() {
        let mut side = Side::asked();
        side.flow.rig.view = StoreView::builder()
            .online(builder())
            .sample(sample(machine(), 0))
            .online(machine())
            .speaks(machine(), COUNCIL_REVIEW_SINCE - 1)
            .build();
        side.drives_as_seen();
        assert!(side.created().is_empty());
        assert!(side.shadow_steps().is_empty());
    }

    #[test]
    fn a_workspace_no_machine_answered_for_is_asked_for_again() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        assert!(side.flow.starts().is_empty());
        assert!(side.comments().is_empty());
        assert!(side.shadow_steps().is_empty());
        side.starts();
        assert_eq!(side.created(), ["fac/8-1-s2", "fac/8-1-s2"]);
    }

    #[test]
    fn a_workspace_made_without_an_answer_gets_its_start_once_it_shows() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        side.shows_up(shadow_ws(2));
        side.drives();
        assert_eq!(side.created().len(), 1);
        assert_eq!(side.flow.starts().len(), 1);
        assert!(side.comments().is_empty());
        side.reads(passed());
        assert_eq!(side.archives().len(), 1);
    }

    #[test]
    fn of_two_workspaces_made_for_one_shadow_the_one_without_its_council_is_archived() {
        for restarts in [false, true] {
            let mut side = Side::asked();
            side.flow.rig.worker.on_create(unreachable());
            side.drives();
            side.starts();
            let spare = shadow_ws(9);
            side.live.insert(
                0,
                Live {
                    run: side.flow.run.clone(),
                    k: 2,
                    head: HEAD.into(),
                    workspace: spare,
                },
            );
            if restarts {
                side.restarts();
            }
            side.reads(CouncilReviewRead::Running);
            assert_eq!(side.archives(), [spare]);
            assert_eq!(side.flow.starts().len(), 1);
            assert!(side.comments().is_empty());
            side.live.remove(0);
            side.reads(passed());
            assert!(would(&side.only_comment()).ends_with(" yes."));
            assert_eq!(side.archives(), [shadow_ws(2)]);
        }
    }

    #[test]
    fn a_start_a_restart_left_unconfirmed_is_sent_again() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_start_council(unreachable());
        side.starts();
        side.restarts();
        side.reads(CouncilReviewRead::Lost);
        assert_eq!(side.flow.starts().len(), 2);
        assert!(side.comments().is_empty());
        assert!(side.archives().is_empty());
        side.reads(passed());
        assert!(would(&side.only_comment()).ends_with(" yes."));
    }

    #[test]
    fn a_start_sent_again_after_a_restart_keeps_the_base_it_was_asked_with() {
        for waits in [false, true] {
            let mut side = Side::asked();
            side.flow.rig.worker.on_start_council(unreachable());
            side.starts();
            side.flow.rig.fake.set_tip(REPO, "main", MOVED_TIP);
            side.restarts();
            side.reads(if waits {
                CouncilReviewRead::Waits {
                    reason: "no room".into(),
                }
            } else {
                CouncilReviewRead::Lost
            });
            let starts = side.flow.starts();
            assert_eq!(starts.len(), 2);
            assert_eq!(starts[1].base, BASE_TIP);
            assert_eq!(side.flow.count("council-shadow-asked "), 1);
            side.reads(passed());
            let text = side.only_comment();
            assert!(text.contains("still the reviewed base: no."), "{text}");
            let steps = side.shadow_steps();
            let saved = steps
                .iter()
                .find(|step| step.starts_with("council-saved "))
                .unwrap_or_else(|| panic!("{steps:?}"));
            assert!(saved.contains(BASE_TIP), "{saved}");
            assert!(!saved.contains(MOVED_TIP), "{saved}");
        }
    }

    #[test]
    fn a_start_sent_again_after_its_run_finished_writes_nothing_and_still_runs() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_start_council(unreachable());
        side.starts();
        side.finishes_run(true);
        let steps = side.flow.steps();
        side.drives();
        assert_eq!(side.flow.starts().len(), 2);
        assert_eq!(side.flow.steps(), steps);
        side.reads(passed());
        side.only_comment();
        assert_eq!(side.archives(), [shadow_ws(2)]);
        assert_eq!(side.flow.steps(), steps);
    }

    #[test]
    fn a_start_first_sent_after_its_run_finished_writes_nothing_and_still_runs() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        side.finishes_run(true);
        let steps = side.flow.steps();
        side.shows_up(shadow_ws(2));
        side.drives();
        assert_eq!(side.flow.starts().len(), 1);
        assert_eq!(side.flow.steps(), steps);
        side.reads(passed());
        side.only_comment();
        assert_eq!(side.archives(), [shadow_ws(2)]);
        assert_eq!(side.flow.steps(), steps);
    }

    #[test]
    fn a_shadow_keeps_its_machine_from_its_create_to_its_end() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        assert_eq!(side.holds(), ["fac/8-1-s2"]);
        side.starts();
        assert_eq!(side.holds(), ["fac/8-1-s2"]);
        side.reads(passed());
        assert!(side.holds().is_empty());
    }

    #[test]
    fn a_shadow_whose_create_went_unanswered_keeps_its_machine_when_its_workspace_shows() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        assert_eq!(side.holds(), ["fac/8-1-s2"]);
        side.shows_up(shadow_ws(2));
        side.drives();
        assert_eq!(side.flow.starts().len(), 1);
        assert_eq!(side.created().len(), 1);
        assert_eq!(side.holds(), ["fac/8-1-s2"]);
        side.reads(passed());
        assert!(side.holds().is_empty());
    }

    #[test]
    fn a_shadow_whose_create_is_not_sent_again_gives_its_machine_back() {
        for finishes in [false, true] {
            let mut side = Side::asked();
            side.flow.rig.worker.on_create(unreachable());
            side.drives();
            if finishes {
                side.finishes_run(true);
            } else {
                side.flow.rig.config.review = Review::ReviewGate;
            }
            for _ in 0..UNSEEN_PASSES {
                assert_eq!(side.holds(), ["fac/8-1-s2"]);
                assert!(side.comments().is_empty());
                side.drives();
            }
            assert!(side.holds().is_empty());
            assert!(side.only_comment().contains(NOT_SHOWN));
            assert_eq!(side.created().len(), 1);
            side.drives();
            assert_eq!(side.comments().len(), 1);
        }
    }

    #[test]
    fn a_create_that_keeps_going_unanswered_is_sent_again_and_never_counted_missing() {
        let mut side = Side::asked();
        let passes = UNSEEN_PASSES as usize * 2;
        for sent in 1..=passes {
            side.flow.rig.worker.on_create(unreachable());
            side.drives();
            assert_eq!(side.created().len(), sent);
            assert!(side.comments().is_empty());
            assert_eq!(side.holds(), ["fac/8-1-s2"]);
        }
        side.starts();
        side.reads(passed());
        assert!(!side.only_comment().contains(NOT_SHOWN));
        assert!(side.holds().is_empty());
    }

    #[test]
    fn a_shadow_whose_comment_is_found_before_its_create_is_answered_gives_its_machine_back() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        assert_eq!(side.holds(), ["fac/8-1-s2"]);
        let marker = shadow_marker(&side.flow.run, 2, HEAD);
        side.flow
            .rig
            .ctx()
            .council_poster()
            .unwrap()
            .unwrap()
            .post(REPO, 12, &format!("{HEADING}\n"), &marker)
            .unwrap();
        side.drives();
        assert!(side.holds().is_empty());
        assert_eq!(side.comments().len(), 1);
        assert_eq!(side.shadow_steps().len(), 1);
        assert_eq!(side.created().len(), 1);
    }

    const AWAY: Option<Duration> = Some(Duration::from_secs(60));

    #[test]
    fn a_workspace_is_not_missed_while_its_machine_is_offline() {
        for restarts in [false, true] {
            let mut side = Side::asked();
            side.starts();
            let hidden = side.live.remove(0);
            side.gone = AWAY;
            if restarts {
                side.restarts();
            }
            for _ in 0..UNSEEN_PASSES * 2 {
                side.drives();
            }
            assert!(side.comments().is_empty());
            side.gone = None;
            for _ in 1..UNSEEN_PASSES {
                side.drives();
            }
            assert!(side.comments().is_empty());
            side.live.push(hidden);
            side.reads(passed());
            assert!(would(&side.only_comment()).ends_with(" yes."));
            assert_eq!(side.created().len(), 1);
        }
    }

    #[test]
    fn a_hidden_shadow_whose_machine_is_gone_could_not_run() {
        for restarts in [false, true] {
            let mut side = Side::asked();
            side.starts();
            side.live.clear();
            if restarts {
                side.restarts();
            }
            side.gone = Some(gate::MACHINE_GONE_AFTER - Duration::from_secs(1));
            side.drives();
            assert!(side.comments().is_empty());
            side.gone = Some(gate::MACHINE_GONE_AFTER);
            side.drives();
            let name = side.flow.rig.ctx().target_name(Target::Machine(machine()));
            side.incomplete(&format!(
                "the shadow review's machine {name} was unreachable for 5 minutes"
            ));
            assert!(side.holds().is_empty());
            side.drives();
            assert_eq!(side.comments().len(), 1);
        }
    }

    #[test]
    fn a_hidden_shadow_whose_machine_left_the_settings_could_not_run() {
        let mut side = Side::asked();
        side.starts();
        side.live.clear();
        side.gone = Some(Duration::ZERO);
        side.flow.settings.machines.clear();
        for _ in 0..UNSEEN_PASSES {
            assert!(side.comments().is_empty());
            side.drives();
        }
        side.incomplete(NOT_SHOWN);
    }

    #[test]
    fn a_shadow_recorded_with_no_machine_is_missed_whatever_is_offline() {
        let mut side = Side::asked();
        side.flow
            .rig
            .ctx()
            .write_step(
                &side.flow.run,
                &Step::parse(&format!(
                    "council-shadow-asked 2 {} {BASE_TIP} -",
                    shadow_ws(2)
                )),
                &Cause::new(CauseStep::Gate, "asked-before"),
            )
            .unwrap();
        side.gone = AWAY;
        for _ in 0..UNSEEN_PASSES {
            assert!(side.comments().is_empty());
            side.drives();
        }
        side.incomplete(NOT_SHOWN);
        assert!(side.created().is_empty());
    }

    const NOT_READY: &str = "no machine has every account and agent the council's seats need";
    const NO_MACHINE_READY: &str =
        "no machine has every account and agent the council's seats need";
    const NO_LONGER_READY: &str =
        "its machine no longer has every account and agent the council's seats need";

    #[test]
    fn a_shadow_whose_seats_no_machine_can_run_could_not_run_at_once_and_names_no_account() {
        let mut side = Side::asked();
        side.seats_name_an_account(&foundry_proto::settings::CouncilLens::ALL);
        side.accounts.clear();
        side.drives();
        side.incomplete(NOT_READY);
        assert!(side.created().is_empty());
        let full = side.kept_in_full();
        assert!(
            full.contains("person@example.com is not signed in"),
            "{full}"
        );
    }

    #[test]
    fn a_shadow_runs_the_seats_its_machine_can_run_and_names_the_missing_agent_alone() {
        use foundry_proto::settings::CouncilLens;

        let mut side = Side::asked();
        side.seat_names_an_account();
        side.accounts.clear();
        side.starts();
        let ran = [CouncilLens::Correctness, CouncilLens::ShippingRisk];
        let start = side.flow.starts().remove(0);
        let lenses: Vec<CouncilLens> = start.seats.iter().map(|seat| seat.lens).collect();
        assert_eq!(lenses, ran);
        let missing: Vec<_> = side
            .flow
            .steps()
            .iter()
            .filter_map(|step| match Step::parse(step) {
                Step::CouncilMissing { missing, .. } => Some(missing),
                _ => None,
            })
            .collect();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].len(), 1);
        assert!(
            missing[0][0].reason.contains("person@example.com"),
            "{missing:?}"
        );
        side.reads(super::council::council_list::all_ready(&ran));
        let comment = side.only_comment();
        assert!(
            comment.contains("2 of 3 seats ran. Claude: not available."),
            "{comment}"
        );
        assert!(!comment.contains("person@example.com"), "{comment}");
        assert!(
            comment.contains("No council seat had the intent lens."),
            "{comment}"
        );
        assert!(!comment.contains(&machine().to_string()), "{comment}");
    }

    #[test]
    fn a_shadow_asked_for_again_never_starts_without_a_recorded_seat_that_signed_out() {
        let mut side = Side::asked();
        side.seat_names_an_account();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        assert_eq!(side.flow.count("council-seats "), 1);
        side.accounts.clear();
        side.flow.rig.worker.on_create(Ok(shadow_ws(2)));
        side.drives();
        side.incomplete(NO_MACHINE_READY);
        assert!(side.flow.starts().is_empty());
        assert_eq!(side.flow.count("council-seats "), 1);
    }

    #[test]
    fn a_shadow_whose_seat_signs_out_before_its_start_is_sent_could_not_run() {
        let mut side = Side::asked();
        side.seat_names_an_account();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        assert_eq!(side.created().len(), 1);
        assert!(side.comments().is_empty());
        side.shows_up(shadow_ws(2));
        side.accounts.clear();
        side.drives();
        side.incomplete(NO_LONGER_READY);
        assert!(side.flow.starts().is_empty());
        let full = side.kept_in_full();
        assert!(
            full.contains("cannot run the council's seats: person@example.com is not signed in"),
            "{full}"
        );
    }

    fn its_worker_names_the_account(mut side: Side) {
        let why = "Person@example.com is not signed in on builder";
        let logged = Logged::default();
        let capture = logged.capture();
        side.reads(CouncilReviewRead::CouldNotRun {
            kind: CouncilNoRun::StartFailed,
            reason: why.into(),
            quoted: None,
            turn: None,
        });
        drop(capture);
        side.incomplete("an account a seat runs on could not be used");
        let full = side.kept_in_full();
        assert!(full.contains(why), "{full}");
        let run = side.flow.run.to_string();
        let warnings = logged.warnings();
        assert!(
            warnings
                .iter()
                .any(|line| line.contains(why) && line.contains(&run)),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_shadow_whose_worker_names_an_account_says_so_only_in_the_ledger_and_the_log() {
        let mut side = Side::asked();
        side.seat_names_an_account();
        side.starts();
        its_worker_names_the_account(side);
    }

    #[test]
    fn an_account_only_the_fleet_lists_is_kept_out_of_the_comment() {
        let mut side = Side::asked();
        let none_named = side.flow.settings.council.clone();
        side.seat_names_an_account();
        side.flow.settings.council = none_named;
        side.starts();
        assert!(
            side.flow.starts()[0]
                .seats
                .iter()
                .all(|seat| seat.account.is_none())
        );
        its_worker_names_the_account(side);
    }

    #[test]
    fn an_account_only_a_seat_names_is_kept_out_of_the_comment() {
        let mut side = Side::asked();
        side.seat_names_an_account();
        side.starts();
        side.accounts.clear();
        its_worker_names_the_account(side);
    }

    fn labelled(side: &mut Side, labels: &[&str]) {
        let account = side.seat_names_an_account();
        side.accounts
            .extend(labels.iter().map(|label| AccountRecord {
                identity: IdentityKey::new("key", label),
                email: (*label).into(),
                ..account.clone()
            }));
    }

    #[test]
    fn an_account_whose_label_is_part_of_a_word_leaves_the_reason_as_it_is() {
        let mut side = Side::asked();
        labelled(&mut side, &["work"]);
        side.flow.rig.worker.on_create(refused());
        side.drives();
        side.incomplete("the council's workspace could not be made: the disk is full");
        assert_eq!(side.kept_in_full(), "");
    }

    #[test]
    fn a_label_or_a_machine_named_like_a_word_of_foundrys_own_reason_hides_nothing() {
        let words = ["council", "seat", "workspace", "fleet", "commit", "build"];
        let CouncilReviewRead::Done(mut silent) = passed() else {
            panic!("not done");
        };
        silent.seats[1].verdicts.clear();
        for (read, reason) in [
            (None, NOT_SHOWN),
            (
                Some(CouncilReviewRead::Lost),
                "the council review ended with no result for this commit",
            ),
            (
                Some(CouncilReviewRead::Unknown),
                "the council review's state is one this build does not know",
            ),
            (
                Some(CouncilReviewRead::Done(silent)),
                "a council seat gave no verdict",
            ),
        ] {
            for machine in words {
                let mut side = Side::asked();
                labelled(&mut side, &words);
                side.flow.settings.machines[0].name = machine.into();
                side.starts();
                match read.clone() {
                    None => side.live.clear(),
                    Some(read) => {
                        for _ in 1..UNSEEN_PASSES {
                            side.flow.rig.worker.on_council_state(Ok(read.clone()));
                        }
                        side.reads(read);
                    }
                }
                for _ in 0..UNSEEN_PASSES {
                    side.drives();
                }
                side.incomplete(reason);
                assert_eq!(side.kept_in_full(), "");
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    enum Refuses {
        Create,
        CreateThenThePost,
        StartOfAShownWorkspace,
        StartOfAHiddenWorkspace,
        StateRead,
    }

    impl Refuses {
        const ALL: [Refuses; 5] = [
            Refuses::Create,
            Refuses::CreateThenThePost,
            Refuses::StartOfAShownWorkspace,
            Refuses::StartOfAHiddenWorkspace,
            Refuses::StateRead,
        ];

        fn before(self) -> &'static str {
            match self {
                Refuses::Create | Refuses::CreateThenThePost => {
                    "the council's workspace could not be made: "
                }
                Refuses::StartOfAShownWorkspace | Refuses::StartOfAHiddenWorkspace => {
                    "the council could not be started: "
                }
                Refuses::StateRead => {
                    "the council review's state could not be read: the call failed: "
                }
            }
        }

        fn drives(self, side: &mut Side, said: &str) {
            let failed = || WorkerError::Failed(said.to_owned());
            match self {
                Refuses::Create => {
                    side.flow.rig.worker.on_create(Err(failed()));
                    side.drives();
                }
                Refuses::CreateThenThePost => {
                    side.flow.rig.worker.on_create(Err(failed()));
                    side.flow.rig.fake.fail(Op::CouncilPost, 1);
                    side.drives();
                    assert!(side.comments().is_empty());
                    side.drives();
                }
                Refuses::StartOfAShownWorkspace => {
                    side.flow.rig.worker.on_start_council(Err(failed()));
                    side.starts();
                    side.drives();
                }
                Refuses::StartOfAHiddenWorkspace => {
                    side.flow.rig.worker.on_start_council(Err(failed()));
                    side.starts();
                    side.live.clear();
                    for _ in 0..UNSEEN_PASSES {
                        side.drives();
                    }
                }
                Refuses::StateRead => {
                    side.starts();
                    for _ in 0..UNSEEN_PASSES {
                        side.flow.rig.worker.on_council_state(Err(failed()));
                        side.drives();
                    }
                }
            }
        }
    }

    #[test]
    fn a_refusal_that_names_an_account_or_a_machine_says_so_only_in_the_ledger() {
        for refuses in Refuses::ALL {
            for (said, public) in [
                (
                    "Person@example.com is not signed in on Studio",
                    "an account a seat runs on could not be used",
                ),
                (
                    "the disk of Studio is full",
                    "its machine could not run the council",
                ),
                (
                    "/home/studio-data is full",
                    "its machine could not run the council",
                ),
                (
                    "/home/studio_data is full",
                    "its machine could not run the council",
                ),
            ] {
                let mut side = Side::asked();
                side.seat_names_an_account();
                side.flow.settings.machines[0].name = "studio".into();
                refuses.drives(&mut side, said);
                side.incomplete(public);
                assert_eq!(
                    side.kept_in_full(),
                    format!("{}{said}", refuses.before()),
                    "{refuses:?}"
                );
            }
        }
    }

    #[test]
    fn a_label_or_a_machine_named_like_a_word_foundry_puts_before_a_refusal_hides_nothing() {
        let words = ["council", "workspace", "started", "state", "call"];
        for refuses in Refuses::ALL {
            for word in words {
                for is_a_label in [true, false] {
                    let mut side = Side::asked();
                    if is_a_label {
                        labelled(&mut side, &[word]);
                    } else {
                        side.flow.settings.machines[0].name = word.into();
                    }
                    refuses.drives(&mut side, "the disk is full");
                    side.incomplete(&format!("{}the disk is full", refuses.before()));
                    assert_eq!(side.kept_in_full(), "", "{refuses:?}");
                }
            }
        }
    }

    fn worker_says(reason: String, quoted: Option<&str>) -> CouncilReviewRead {
        CouncilReviewRead::CouldNotRun {
            kind: CouncilNoRun::Ended,
            reason,
            quoted: quoted.map(str::to_owned),
            turn: Some(1),
        }
    }

    #[test]
    fn a_label_or_a_machine_named_like_a_word_of_the_workers_own_reason_hides_nothing() {
        for (reason, quoted) in [
            ("seat 2 ended before its turn 1 answer", ""),
            (
                "seat 2's turn 1 failed: the council model is overloaded",
                "model is overloaded",
            ),
            (
                "this council pull request changes docs/a.md, so a seat cannot take its turn",
                "docs/a.md",
            ),
        ] {
            for word in ["seat", "turn", "council"] {
                for is_a_label in [true, false] {
                    let mut side = Side::asked();
                    if is_a_label {
                        labelled(&mut side, &[word]);
                    } else {
                        side.flow.settings.machines[0].name = word.into();
                    }
                    side.starts();
                    side.reads(worker_says(reason.into(), Some(quoted)));
                    side.incomplete(reason);
                    assert_eq!(side.kept_in_full(), "", "{word}");
                }
            }
        }
    }

    #[test]
    fn what_the_worker_quotes_is_still_checked_for_names() {
        for (said, quoted, public) in [
            (
                "Person@example.com is signed out",
                Some("Person@example.com is signed out"),
                "an account a seat runs on could not be used",
            ),
            (
                "the disk of Studio is full",
                Some("the disk of Studio is full"),
                "its machine could not run the council",
            ),
            (
                "the disk of Studio is full",
                Some("words the reason does not hold"),
                "its machine could not run the council",
            ),
            (
                "the disk of Studio is full",
                None,
                "its machine could not run the council",
            ),
        ] {
            let mut side = Side::asked();
            side.seat_names_an_account();
            side.flow.settings.machines[0].name = "studio".into();
            side.starts();
            let whole = format!("seat 2 was not sent its turn 2: {said}");
            side.reads(worker_says(whole.clone(), quoted));
            side.incomplete(public);
            assert_eq!(side.kept_in_full(), whole);
        }
    }

    #[test]
    fn a_label_beside_a_hyphen_or_an_underscore_is_still_a_name() {
        for said in ["/home/studio-data is full", "/home/studio_data is full"] {
            let mut side = Side::asked();
            labelled(&mut side, &["studio"]);
            side.starts();
            let whole = format!("seat 2 was not sent its turn 2: {said}");
            side.reads(worker_says(whole.clone(), Some(said)));
            side.incomplete("an account a seat runs on could not be used");
            assert_eq!(side.kept_in_full(), whole);
        }
    }

    #[test]
    fn a_shadow_whose_worker_names_only_its_machine_says_so_only_in_the_ledger_and_the_log() {
        for what in ["signed in", "installed"] {
            let why =
                format!("an Antigravity seat is not ready: Antigravity is not {what} on Studio.");
            let mut side = Side::asked();
            side.flow.settings.machines[0].name = "studio".into();
            side.starts();
            let logged = Logged::default();
            let capture = logged.capture();
            side.reads(CouncilReviewRead::CouldNotRun {
                kind: CouncilNoRun::StartFailed,
                reason: why.clone(),
                quoted: None,
                turn: None,
            });
            drop(capture);
            side.incomplete("its machine could not run the council");
            assert_eq!(side.kept_in_full(), why);
            let run = side.flow.run.to_string();
            let warnings = logged.warnings();
            assert!(
                warnings
                    .iter()
                    .any(|line| line.contains(&why) && line.contains(&run)),
                "{warnings:?}"
            );
        }
    }

    const NOT_SHOWN: &str = "its workspace is not in the fleet";

    #[test]
    fn a_shadow_whose_workspace_never_shows_could_not_run() {
        for restarts in [false, true] {
            let mut side = Side::asked();
            side.starts();
            side.live.clear();
            if restarts {
                side.restarts();
            }
            for _ in 1..UNSEEN_PASSES {
                side.drives();
            }
            assert!(side.comments().is_empty());
            side.drives();
            side.incomplete(NOT_SHOWN);
            side.drives();
            assert_eq!(side.comments().len(), 1);
            assert_eq!(side.created().len(), 1);
        }
    }

    #[test]
    fn a_shadow_whose_workspace_never_shows_ends_once_its_run_finished_or_the_setting_is_off() {
        for finishes in [false, true] {
            let mut side = Side::asked();
            side.starts();
            side.live.clear();
            if finishes {
                side.finishes_run(true);
            } else {
                side.flow.rig.config.review = Review::ReviewGate;
            }
            for _ in 0..UNSEEN_PASSES {
                assert!(side.comments().is_empty());
                side.drives();
            }
            assert!(side.only_comment().contains(NOT_SHOWN));
            for _ in 0..UNSEEN_PASSES {
                side.drives();
            }
            assert_eq!(side.comments().len(), 1);
        }
    }

    #[test]
    fn a_workspace_that_shows_after_its_shadow_was_given_up_is_archived() {
        for finishes in [false, true] {
            let mut side = Side::asked();
            side.starts();
            let late = side.live.remove(0);
            if finishes {
                side.finishes_run(true);
            }
            for _ in 0..UNSEEN_PASSES {
                side.drives();
            }
            side.live.push(late);
            side.drives();
            assert_eq!(side.archives(), [shadow_ws(2)]);
            assert_eq!(side.comments().len(), 1);
            assert_eq!(side.flow.starts().len(), 1);
        }
    }

    #[test]
    fn a_workspace_that_shows_in_time_starts_its_count_again() {
        let mut side = Side::asked();
        side.starts();
        for _ in 0..2 {
            let hidden = side.live.remove(0);
            for _ in 1..UNSEEN_PASSES {
                side.drives();
            }
            side.live.push(hidden);
            side.reads(CouncilReviewRead::Running);
        }
        assert!(side.comments().is_empty());
    }

    #[test]
    fn a_refused_start_whose_workspace_never_shows_tells_its_own_reason() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_start_council(refused());
        side.starts();
        side.live.clear();
        for _ in 0..UNSEEN_PASSES {
            side.drives();
        }
        side.incomplete("the council could not be started: the disk is full");
    }

    #[test]
    fn a_workspace_made_before_a_restart_and_never_sent_its_start_gets_one() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        side.restarts();
        side.shows_up(shadow_ws(2));
        side.reads(CouncilReviewRead::Lost);
        assert_eq!(side.flow.starts().len(), 1);
        assert!(side.comments().is_empty());
    }

    #[test]
    fn a_council_a_restart_finds_lost_after_its_start_was_confirmed_could_not_run() {
        let mut side = Side::running();
        side.restarts();
        side.reads(CouncilReviewRead::Lost);
        side.incomplete("the council review ended with no result for this commit");
        assert_eq!(side.flow.starts().len(), 1);
    }

    #[test]
    fn a_refused_workspace_is_an_incomplete_shadow_that_is_not_asked_for_again() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_create(refused());
        side.drives();
        assert!(side.flow.starts().is_empty());
        side.incomplete("the council's workspace could not be made: the disk is full");
        assert!(side.holds().is_empty());
        side.restarts();
        side.drives();
        assert_eq!(side.created().len(), 1);
        assert_eq!(side.comments().len(), 1);
    }

    #[test]
    fn a_refused_start_is_an_incomplete_shadow() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_start_council(refused());
        side.starts();
        side.drives();
        side.incomplete("the council could not be started: the disk is full");
        assert_eq!(side.archives(), [shadow_ws(2)]);
        assert_eq!(side.flow.starts().len(), 1);
    }

    #[test]
    fn a_start_no_machine_answered_for_is_sent_again_as_it_was() {
        let mut side = Side::asked();
        side.flow.rig.worker.on_start_council(unreachable());
        side.starts();
        side.flow.rig.fake.set_tip(REPO, "main", MOVED_TIP);
        side.drives();
        let starts = side.flow.starts();
        assert_eq!(starts.len(), 2);
        assert_eq!(starts[0], starts[1]);
        side.drives();
        assert_eq!(side.flow.starts().len(), 2);
        assert!(side.comments().is_empty());
    }

    #[test]
    fn with_no_poster_nothing_is_started() {
        let mut side = Side::asked();
        side.flow.rig.tracker = tracker(
            &side.flow.rig.fake,
            Arc::new(|| Err(NoPoster::Never("no review app".into()))),
        );
        side.drives();
        assert!(side.created().is_empty());
        side.flow.rig.tracker = tracker(&side.flow.rig.fake, poster());
        side.starts();
    }
}

mod driven {
    use super::*;

    #[test]
    fn a_shadow_that_runs_or_waits_records_nothing_however_long_it_takes() {
        let mut side = Side::running();
        let steps = side.flow.steps();
        for _ in 0..6 {
            side.reads(CouncilReviewRead::Running);
            side.reads(CouncilReviewRead::Waits {
                reason: "the machine is full".into(),
            });
            side.flow.rig.worker.on_council_state(unreachable());
            side.drives();
            side.flow.rig.clock.advance(Duration::from_secs(60 * 60));
        }
        assert_eq!(side.flow.steps(), steps);
        assert!(side.comments().is_empty());
        assert!(side.archives().is_empty());
    }

    #[test]
    fn a_shadow_whose_machine_is_gone_could_not_run() {
        let mut side = Side::running();
        side.gone = Some(gate::MACHINE_GONE_AFTER - Duration::from_secs(1));
        side.flow.rig.worker.on_council_state(unreachable());
        side.drives();
        assert!(side.comments().is_empty());
        side.gone = Some(gate::MACHINE_GONE_AFTER);
        side.flow.rig.worker.on_council_state(unreachable());
        side.drives();
        let name = side.flow.rig.ctx().target_name(Target::Machine(machine()));
        side.incomplete(&format!(
            "the shadow review's machine {name} was unreachable for 5 minutes"
        ));
    }

    #[test]
    fn a_finished_run_s_shadow_on_a_gone_machine_is_told_once_and_archived_when_it_is_back() {
        let mut side = Side::running();
        side.finishes_run(true);
        side.gone = Some(gate::MACHINE_GONE_AFTER);
        side.drives();
        side.only_comment();
        let tried = side.archives().len();
        let looked = side.comment_reads();
        for _ in 0..3 {
            side.drives();
        }
        assert_eq!(side.comment_reads(), looked);
        assert_eq!(side.comments().len(), 1);
        assert_eq!(side.archives().len(), tried);
        side.gone = None;
        side.drives();
        assert_eq!(side.archives().len(), tried + 1);
    }

    fn unreadable() -> [(Result<CouncilReviewRead, WorkerError>, &'static str); 2] {
        [
            (
                Ok(CouncilReviewRead::Unknown),
                "the council review's state is one this build does not know",
            ),
            (
                refused(),
                "the council review's state could not be read: the call failed: the disk is full",
            ),
        ]
    }

    #[test]
    fn a_shadow_whose_state_is_never_read_could_not_run() {
        for (read, reason) in unreadable() {
            let mut side = Side::running();
            for pass in 1..=crate::factory::runs::gating::UNSEEN_PASSES {
                assert!(side.comments().is_empty(), "{pass}");
                side.flow.rig.worker.on_council_state(read.clone());
                side.drives();
            }
            side.incomplete(reason);
            assert_eq!(side.archives(), [shadow_ws(2)]);
        }
    }

    #[test]
    fn a_shadow_whose_state_is_read_in_time_runs_on() {
        for (read, reason) in unreadable() {
            let mut side = Side::running();
            for _ in 0..2 {
                for _ in 1..crate::factory::runs::gating::UNSEEN_PASSES {
                    side.flow.rig.worker.on_council_state(read.clone());
                    side.drives();
                }
                side.reads(CouncilReviewRead::Running);
            }
            assert!(side.comments().is_empty(), "{reason}");
            assert!(side.archives().is_empty(), "{reason}");
        }
    }

    #[test]
    fn a_shadow_that_waits_is_sent_its_start_again_no_oftener_than_a_review_is() {
        for restarts in [false, true] {
            let mut side = Side::running();
            let waits = || CouncilReviewRead::Waits {
                reason: "the machine is full".into(),
            };
            if restarts {
                side.restarts();
                side.reads(waits());
                assert_eq!(side.flow.starts().len(), 2);
            }
            let before = side.flow.starts().len();
            side.reads(waits());
            assert_eq!(side.flow.starts().len(), before);
            side.flow
                .rig
                .clock
                .advance(crate::factory::runs::gating::COUNCIL_START_EVERY);
            side.reads(waits());
            let starts = side.flow.starts();
            assert_eq!(starts.len(), before + 1);
            assert_eq!(starts.first(), starts.last());
        }
    }

    #[test]
    fn a_finished_shadow_posts_records_and_archives_and_writes_nothing_else() {
        let mut side = Side::running();
        let writes = side.writes().len();
        let labels = side.flow.rig.fake.labels(REPO, 8);
        let state =
            crate::factory::runs::progress::read_progress(&side.flow.rig.events(&side.flow.run))
                .state;
        side.reads(finds(&["c1"]));
        assert_eq!(side.writes()[writes..], [Op::CouncilPost]);
        assert_eq!(side.flow.rig.fake.labels(REPO, 8), labels);
        assert_eq!(
            crate::factory::runs::progress::read_progress(&side.flow.rig.events(&side.flow.run))
                .state,
            state
        );
        assert!(sends(&side.flow.rig).is_empty());
        let comment = side.only_comment();
        assert!(comment.contains("the c1 fault"), "{comment}");
        assert!(comment.contains("Would merge with review: council"));
        assert!(comment.ends_with(&shadow_marker(&side.flow.run, 2, HEAD)));
        let steps = side.shadow_steps();
        assert_eq!(steps.len(), 3, "{steps:?}");
        assert!(steps[0].starts_with("council-finding "), "{steps:?}");
        assert!(steps[1].starts_with("council-saved "), "{steps:?}");
        assert!(
            steps[2].starts_with(&format!("council-shadow 2 {HEAD} complete ")),
            "{steps:?}"
        );
        assert_eq!(side.archives(), [shadow_ws(2)]);
        assert_eq!(side.flow.go(), GateStep::Running);
    }

    #[test]
    fn a_shadow_that_could_not_run_says_why_and_records_no_id() {
        for (read, reason) in [
            (
                CouncilReviewRead::Lost,
                "the council review ended with no result for this commit",
            ),
            (
                CouncilReviewRead::CouldNotRun {
                    kind: CouncilNoRun::TimedOut,
                    reason: "a seat ran out of time".into(),
                    quoted: None,
                    turn: Some(1),
                },
                "a seat ran out of time",
            ),
        ] {
            let mut side = Side::running();
            side.reads(read);
            side.incomplete(reason);
            assert_eq!(side.archives(), [shadow_ws(2)]);
        }
    }

    #[test]
    fn a_seat_that_gave_no_verdict_makes_the_shadow_incomplete() {
        let mut side = Side::running();
        let CouncilReviewRead::Done(mut done) = passed() else {
            panic!("not done");
        };
        done.seats[1].verdicts.clear();
        side.reads(CouncilReviewRead::Done(done));
        side.incomplete("a council seat gave no verdict");
    }

    #[test]
    fn a_post_that_fails_is_tried_again_on_a_later_pass() {
        let mut side = Side::running();
        side.flow.rig.fake.fail(Op::CouncilPost, 1);
        side.reads(passed());
        assert!(side.comments().is_empty());
        assert!(side.shadow_steps().is_empty());
        assert!(side.archives().is_empty());
        side.reads(passed());
        assert_eq!(side.comments().len(), 1);
        assert_eq!(side.archives().len(), 1);
    }

    #[test]
    fn a_post_whose_answer_was_lost_is_not_posted_twice() {
        let mut side = Side::running();
        side.flow.rig.fake.lose(Op::CouncilPost, 1);
        side.reads(passed());
        side.restarts();
        side.reads(passed());
        assert_eq!(side.comments().len(), 1);
        assert_eq!(side.shadow_steps().len(), 2);
        assert_eq!(side.archives().len(), 1);
    }

    #[test]
    fn a_restart_between_the_post_and_the_archive_leaves_one_comment_and_one_archive() {
        for finished in [false, true] {
            let mut side = Side::running();
            if finished {
                side.finishes_run(true);
            }
            side.flow.rig.worker.on_archive(unreachable());
            side.reads(passed());
            let steps = side.flow.steps();
            assert_eq!(side.archives().len(), 1);
            side.restarts();
            side.reads(passed());
            assert_eq!(side.comments().len(), 1, "{finished}");
            assert_eq!(side.archives().len(), 2, "{finished}");
            assert_eq!(side.flow.steps(), steps, "{finished}");
            assert_eq!(side.flow.starts().len(), 1);
            side.live.clear();
            side.drives();
            assert_eq!(side.created().len(), 1);
        }
    }

    #[test]
    fn a_restart_half_way_through_the_record_writes_only_what_is_missing() {
        let mut whole = Side::running();
        whole.reads(finds(&["c1"]));
        let steps = whole.shadow_steps();
        let mut side = Side::running();
        for step in &steps[..2] {
            side.flow.rig.step(&side.flow.run, step);
        }
        side.restarts();
        side.reads(finds(&["c1"]));
        assert_eq!(side.shadow_steps(), steps);
        assert_eq!(side.comments().len(), 1);
        assert_eq!(side.archives(), [shadow_ws(2)]);
    }
}

mod told {
    use super::*;

    fn told(change: impl FnOnce(&mut Side)) -> String {
        let mut side = Side::running();
        change(&mut side);
        side.reads(passed());
        side.only_comment()
    }

    pub(super) fn hides_hunter2(side: &mut Side) {
        hides_hunter2_in(&mut side.flow);
    }

    #[test]
    fn a_secret_never_reaches_the_comment_or_the_ledger() {
        let finding = || {
            let mut found = finds(&["c1"]);
            if let CouncilReviewRead::Done(done) = &mut found {
                for finding in done
                    .seats
                    .iter_mut()
                    .flat_map(|seat| &mut seat.verdicts)
                    .flat_map(|verdict| &mut verdict.findings)
                {
                    finding.text = "the fault prints hunter2".into();
                }
            }
            found
        };
        let refusal = || CouncilReviewRead::CouldNotRun {
            kind: CouncilNoRun::TimedOut,
            reason: "no seat took hunter2".into(),
            quoted: None,
            turn: Some(1),
        };
        for read in [finding(), refusal()] {
            let mut side = Side::running();
            hides_hunter2(&mut side);
            side.reads(read);
            let comment = side.only_comment();
            assert!(comment.contains("[hidden]"), "{comment}");
            assert!(!comment.contains("hunter2"), "{comment}");
            let steps = side.flow.steps();
            assert!(
                !steps.iter().any(|step| step.contains("hunter2")),
                "{steps:?}"
            );
        }
    }

    #[test]
    fn the_checks_and_the_machine_are_told_as_they_stood() {
        let text = told(|_| ());
        assert!(
            text.contains(
                "- 3. Gated in CI: yes. Required checks: lint passed, test passed. Built on Vims: no."
            ),
            "{text}"
        );
        let text = told(|side| checks(&side.flow.rig.fake, HEAD, CheckState::Failed));
        assert!(text.contains("lint failed, test failed"), "{text}");
        let text = told(|side| checks(&side.flow.rig.fake, HEAD, CheckState::Pending));
        assert!(text.contains("lint pending, test pending"), "{text}");
        let text = told(|side| checks(&side.flow.rig.fake, HEAD, CheckState::Missing));
        assert!(text.contains("lint not reported"), "{text}");
    }

    #[test]
    fn the_base_and_mergeability_are_told_as_they_stood() {
        let base = "- 8. The default branch is still the reviewed base: ";
        let text = told(|_| ());
        assert!(text.contains(&format!("{base}yes.")), "{text}");
        assert!(text.contains("- 9. Mergeable: yes."), "{text}");
        let text = told(|side| side.flow.rig.fake.set_tip(REPO, "main", MOVED_TIP));
        assert!(text.contains(&format!("{base}no.")), "{text}");
        for (state, words) in [
            (Mergeable::Conflicting, "no, it conflicts"),
            (Mergeable::Unknown, "GitHub has not said"),
        ] {
            let text = told(|side| {
                let mut pull = FakePull::new(12, BRANCH, HEAD);
                pull.pull.mergeable = state;
                side.flow.rig.fake.put_pull(REPO, pull);
            });
            assert!(
                text.contains(&format!("- 9. Mergeable: {words}.")),
                "{text}"
            );
        }
    }

    #[test]
    fn a_shadow_that_outlives_a_restart_records_the_base_its_seats_read() {
        for moved in [false, true] {
            let mut side = Side::running();
            if moved {
                side.flow.rig.fake.set_tip(REPO, "main", MOVED_TIP);
            }
            side.restarts();
            side.reads(passed());
            let answer = if moved { "no" } else { "yes" };
            let text = side.only_comment();
            assert!(
                text.contains(&format!("still the reviewed base: {answer}.")),
                "{text}"
            );
            let steps = side.shadow_steps();
            let saved = steps
                .iter()
                .find(|step| step.starts_with("council-saved "))
                .unwrap_or_else(|| panic!("{steps:?}"));
            assert!(saved.contains(BASE_TIP), "{saved}");
            assert!(!saved.contains(MOVED_TIP), "{saved}");
        }
    }

    #[test]
    fn a_small_clean_change_would_merge_and_its_lines_are_counted() {
        let text = told(|_| ());
        assert!(text.contains("This change is 4 lines."), "{text}");
        assert_eq!(would(&text), format!("{WOULD} yes."));
    }

    #[test]
    fn a_change_whose_file_list_is_not_readable_would_not_merge() {
        for bad in [Some("0g".to_owned()), Some("0a1b".to_owned()), None] {
            let mut side = Side::running();
            let CouncilReviewRead::Done(mut done) = passed() else {
                panic!("not done");
            };
            done.diff_facts = bad;
            side.reads(CouncilReviewRead::Done(done));
            let text = side.only_comment();
            assert!(
                text.contains("This change's line count could not be read."),
                "{text}"
            );
            assert!(would(&text).starts_with(&format!("{WOULD} no.")), "{text}");
        }
    }

    #[test]
    fn a_branch_deleted_during_the_review_is_said_at_once_and_is_no_failed_read() {
        let mut side = Side::running();
        side.flow.rig.fake.put_pull_head(
            REPO,
            12,
            PullHead {
                branch: String::new(),
                retargeted: false,
                shared: false,
                gone: true,
            },
        );
        side.reads(passed());
        let text = side.only_comment();
        assert_eq!(would(&text), format!("{WOULD} yes."));
        assert!(text.contains(RUNS_BRANCH_GONE), "{text}");
        assert!(
            text.contains("branch was deleted, so GitHub can no longer show"),
            "{text}"
        );
        assert!(!text.contains("could not be read"), "{text}");
    }

    #[test]
    fn a_read_that_fails_once_is_read_again_before_the_comment_is_posted() {
        for op in [
            Op::DefaultBranch,
            Op::PullHead,
            Op::BranchRules,
            Op::ReviewState,
        ] {
            let mut side = Side::running();
            side.flow.rig.fake.fail(op, 1);
            side.reads(passed());
            assert!(side.comments().is_empty(), "{op:?}");
            side.reads(passed());
            let text = side.only_comment();
            assert_eq!(would(&text), format!("{WOULD} yes."), "{op:?}");
        }
    }

    #[test]
    fn a_read_that_keeps_failing_is_said_in_the_comment() {
        let mut side = Side::running();
        side.flow.rig.fake.fail(Op::ReviewState, 100);
        side.reads(passed());
        for _ in 2..UNSEEN_PASSES {
            side.reads(passed());
            assert!(side.comments().is_empty());
        }
        side.reads(passed());
        let text = side.only_comment();
        assert!(
            text.contains("It fails: the pull request's review threads could not be read."),
            "{text}"
        );
    }

    #[test]
    fn a_finding_a_person_settled_would_not_merge() {
        let mut side = Side::running();
        side.reads(finds(&["c1"]));
        side.live.clear();
        let at = side.flow.after_now();
        side.flow
            .says("tom", "User", at, "settle c1: that is intended");
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.asks();
        side.starts();
        side.reads(passed());
        let comments = side.comments();
        assert_eq!(comments.len(), 2);
        assert_eq!(
            would(&comments[1]),
            format!("{WOULD} no. {}", crate::factory::council::SETTLED)
        );
    }

    #[test]
    fn a_finding_a_ruling_settled_would_not_merge() {
        let text = told(|side| {
            side.flow.rig.step(
                &side.flow.run,
                r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#,
            );
        });
        assert_eq!(
            would(&text),
            format!("{WOULD} no. {}", crate::factory::council::SETTLED)
        );
    }

    #[test]
    fn a_merged_pull_request_is_not_told_as_closed_and_a_closed_one_is() {
        let text = told(|side| side.finishes_run(true));
        assert_eq!(would(&text), format!("{WOULD} yes."));
        let text = told(|side| side.finishes_run(false));
        assert_eq!(
            would(&text),
            format!("{WOULD} no. {}", crate::factory::council::CLOSED)
        );
    }

    #[test]
    fn the_pauses_and_the_switch_are_told_as_they_stood() {
        let text = told(|side| {
            side.flow.rig.settings.fleet.paused = false;
            side.flow.settings.project_factory.clear();
        });
        assert!(
            text.contains(
                "- 11. The factory pause: off. The project's Factory switch: off. The pause on this machine: off."
            ),
            "{text}"
        );
        let text = told(|side| {
            side.flow.rig.settings.fleet.paused = true;
            side.flow.settings.paused.insert(machine());
        });
        assert!(text.contains("The factory pause: on."), "{text}");
        assert!(text.contains("The pause on this machine: on."), "{text}");
    }

    mod criteria_that_need_a_person {
        use super::*;

        fn told_with(line: Option<&str>) -> String {
            told(|side| {
                if let Some(line) = line {
                    side.flow.rig.step(&side.flow.run, line);
                }
            })
        }

        #[test]
        fn the_comment_counts_those_the_receipt_of_the_reviewed_head_lists() {
            const ONE: &str = r#"gate-receipt-needs-person 1 [{"criterion":"It works.","what":"a person opens the page"}]"#;
            for (line, says) in [
                (None, "0. It holds."),
                (
                    Some(ONE),
                    "1. It fails: 1 acceptance criterion needs a person.",
                ),
                (
                    Some("gate-receipt-needs-person 1 []"),
                    "could not be read. It fails: the criteria that need a person could not be read.",
                ),
            ] {
                let text = told_with(line);
                let want = format!("- 12. Acceptance criteria that need a person: {says}");
                assert!(text.lines().any(|line| line == want), "{want:?} in {text}");
            }
        }
    }

    #[test]
    fn the_review_threads_are_read_with_the_projects_own_app() {
        for bot in [None, Some(BOT.to_owned())] {
            let mut side = Side::running();
            side.flow.rig.project.bot.clone_from(&bot);
            side.reads(passed());
            let read = side.flow.rig.fake.review_bots();
            let own: Vec<String> = bot.into_iter().collect();
            assert!(!read.is_empty());
            assert!(read.iter().all(|bots| *bots == own), "{read:?}");
        }
    }

    #[test]
    fn the_rules_the_runs_and_the_reviews_are_told_with_their_result() {
        let line = |text: &str, start: &str| {
            text.lines()
                .find(|line| line.starts_with(start))
                .unwrap_or_else(|| panic!("no line starts {start:?} in {text}"))
                .to_owned()
        };
        let text = told(|side| {
            let fake = &side.flow.rig.fake;
            let url = |name: &str| format!("https://github.com/rawphp/softfac/actions/runs/{name}");
            let status = |name: &str| CheckStatus {
                name: name.into(),
                state: CheckState::Passed,
                conclusion: String::new(),
                url: Some(url(name)),
            };
            fake.put_actions_checks(REPO, HEAD, vec![status("lint"), status("test")]);
            for name in ["lint", "test"] {
                fake.put_workflow_run(
                    REPO,
                    &url(name),
                    WorkflowRun {
                        event: "pull_request".into(),
                        head_sha: HEAD.into(),
                        pulls: vec![RunPull {
                            number: 12,
                            base_ref: "main".into(),
                        }],
                        head_branch: Some(BRANCH.into()),
                        head_repo: Some(REPO.into()),
                    },
                );
            }
            fake.put_branch_rules(
                REPO,
                "main",
                BranchRules {
                    rulesets: vec![7],
                    checks: vec![ChecksRule {
                        ruleset: 7,
                        contexts: vec!["test".into()],
                        strict: true,
                    }],
                },
            );
            fake.put_ruleset(
                REPO,
                7,
                RulesetView {
                    name: "main".into(),
                    current_user_can_bypass: Some("always".into()),
                },
            );
            fake.put_review_state(
                REPO,
                12,
                PullReviews {
                    threads: vec![true, false],
                    reviews: Vec::new(),
                },
            );
        });
        assert!(
            line(&text, "- 3.")
                .ends_with("The checks' workflow runs: all from this pull request. It holds."),
            "{text}"
        );
        assert!(
            line(&text, "- 8.").ends_with(
                "Its rulesets require checks and up-to-date branches: yes. Whether the merging \
                 login can bypass them: main always. It fails: the ruleset main can be bypassed \
                 by the merging login."
            ),
            "{text}"
        );
        assert_eq!(
            line(&text, "- 10."),
            "- 10. Unresolved review threads: 1. Reviews that request changes: 0. It fails: the \
             pull request has an unresolved review thread."
        );
        assert!(!text.contains("not read by"), "{text}");
    }
}

mod with_the_merge_queue_on {
    use super::*;
    use foundry_proto::factory::{MergeQueue, ProjectFactory};

    const ON: [MergeQueue; 2] = [MergeQueue::Press, MergeQueue::Auto];
    const ONLY_FOR_THE_REMOVED_PART: [Op; 9] = [
        Op::DefaultBranch,
        Op::BranchTip,
        Op::PullHead,
        Op::BranchRules,
        Op::Ruleset,
        Op::ActionsChecks,
        Op::WorkflowRun,
        Op::ReviewState,
        Op::PullRequest,
    ];

    fn with_queue(mode: MergeQueue) -> Side {
        let mut side = Side::running();
        turn_on(&mut side, mode);
        side
    }

    pub(super) fn turn_on(side: &mut Side, mode: MergeQueue) {
        side.flow.settings.project_factory.insert(
            project_id(),
            ProjectFactory {
                on: true,
                merge_queue: mode,
                ..ProjectFactory::default()
            },
        );
    }

    const ALL_READY: &str = "\
        - correctness (model opus): COUNCIL-READY yes, WIN high, RISK low\n\
        - shipping_risk (model opus): COUNCIL-READY yes, WIN high, RISK low\n\
        - intent (model opus): COUNCIL-READY yes, WIN high, RISK low";
    const ONE_NOT_READY: &str = "\
        - correctness (model opus): COUNCIL-READY no, WIN high, RISK low\n\
        - shipping_risk (model opus): COUNCIL-READY yes, WIN high, RISK low\n\
        - intent (model opus): COUNCIL-READY yes, WIN high, RISK low";
    const NOTHING_OPEN: &str = "No open findings.";
    const ONE_OPEN: &str = "Open findings:\n\n- c1 | src/lib.rs:4 | the c1 fault";

    fn short(side: &Side, seats: &str, findings: &str) -> String {
        format!(
            "Shadow council: decides nothing\n\
             This change is 4 lines.\n\
             \n\
             The seats:\n\
             \n\
             {seats}\n\
             \n\
             {findings}\n\
             \n\
             {}",
            shadow_marker(&side.flow.run, 2, HEAD)
        )
    }

    #[test]
    fn the_comment_is_the_line_count_the_seats_and_the_findings() {
        for mode in ON {
            let mut side = with_queue(mode);
            side.reads(passed());
            assert_eq!(side.only_comment(), short(&side, ALL_READY, NOTHING_OPEN));
            let mut side = with_queue(mode);
            side.reads(finds(&["c1"]));
            assert_eq!(side.only_comment(), short(&side, ONE_NOT_READY, ONE_OPEN));
        }
    }

    #[test]
    fn a_queue_that_is_off_or_a_project_with_no_record_keeps_the_whole_comment() {
        for (recorded, switch) in [(true, "on"), (false, "off")] {
            let mut side = with_queue(MergeQueue::Off);
            if !recorded {
                side.flow.settings.project_factory.clear();
            }
            side.reads(passed());
            assert_eq!(
                side.only_comment(),
                format!(
                    "Shadow council: decides nothing\n\
                     This change is 4 lines.\n\
                     Would merge with review: council and autonomy: merge: yes.\n\
                     As they stood:\n\
                     - 3. Gated in CI: yes. Required checks: lint passed, test passed. \
                     Built on Vims: no. The checks' workflow runs: not from this pull request \
                     for lint, test. It fails: the required check lint is not from a workflow \
                     run of this pull request.\n\
                     - 8. The default branch is still the reviewed base: yes. Its rulesets \
                     require checks and up-to-date branches: no. Whether the merging login can \
                     bypass them: there is no ruleset. It fails: the default branch has no \
                     ruleset requiring checks and up-to-date branches.\n\
                     - 9. Mergeable: yes.\n\
                     - 10. Unresolved review threads: 0. Reviews that request changes: 0. It \
                     holds.\n\
                     - 11. The factory pause: off. The project's Factory switch: {switch}. The \
                     pause on this machine: off.\n\
                     - 12. Acceptance criteria that need a person: 0. It holds.\n\
                     \n\
                     The seats:\n\
                     \n\
                     {ALL_READY}\n\
                     \n\
                     {NOTHING_OPEN}\n\
                     \n\
                     {}",
                    shadow_marker(&side.flow.run, 2, HEAD)
                )
            );
        }
    }

    #[test]
    fn the_comment_is_posted_on_the_first_pass_without_the_reads_of_the_removed_part() {
        for mode in ON {
            let mut side = with_queue(mode);
            for op in ONLY_FOR_THE_REMOVED_PART {
                side.flow.rig.fake.fail(op, 100);
            }
            let before = side.flow.rig.fake.calls().len();
            side.reads(finds(&["c1"]));
            assert_eq!(side.only_comment(), short(&side, ONE_NOT_READY, ONE_OPEN));
            let calls = side.flow.rig.fake.calls().split_off(before);
            assert!(
                !calls
                    .iter()
                    .any(|(op, _)| ONLY_FOR_THE_REMOVED_PART.contains(op)),
                "{calls:?}"
            );
        }
    }

    #[test]
    fn the_review_writes_the_same_steps_and_archives_its_workspace() {
        let ended = |mode| {
            let mut side = with_queue(mode);
            side.reads(finds(&["c1", "c2"]));
            assert_eq!(side.comments().len(), 1);
            assert_eq!(side.archives(), [shadow_ws(2)]);
            side.shadow_steps()
        };
        let off = ended(MergeQueue::Off);
        let kinds: Vec<&str> = off
            .iter()
            .filter_map(|step| step.split(' ').next())
            .collect();
        assert_eq!(
            kinds,
            [
                "council-finding",
                "council-finding",
                "council-saved",
                "council-shadow"
            ]
        );
        for mode in ON {
            assert_eq!(ended(mode), off);
        }
    }

    #[test]
    fn a_review_that_could_not_run_says_the_same_as_with_the_queue_off() {
        for mode in [MergeQueue::Off, MergeQueue::Press, MergeQueue::Auto] {
            let mut side = with_queue(mode);
            side.reads(CouncilReviewRead::Lost);
            side.incomplete("the council review ended with no result for this commit");
            assert_eq!(side.archives(), [shadow_ws(2)]);
        }
    }

    #[test]
    fn a_line_count_that_cannot_be_read_is_said() {
        let mut side = with_queue(MergeQueue::Press);
        let CouncilReviewRead::Done(mut done) = passed() else {
            panic!("not done");
        };
        done.diff_facts = None;
        side.reads(CouncilReviewRead::Done(done));
        let whole = short(&side, ALL_READY, NOTHING_OPEN);
        assert_eq!(
            side.only_comment(),
            whole.replace(
                "This change is 4 lines.",
                "This change's line count could not be read."
            )
        );
    }

    #[test]
    fn a_secret_in_a_seats_model_or_a_findings_site_or_text_is_hidden() {
        let mut side = with_queue(MergeQueue::Press);
        told::hides_hunter2(&mut side);
        let CouncilReviewRead::Done(mut done) = finds(&["c1"]) else {
            panic!("not done");
        };
        done.seats[0].model = "opus-hunter2".into();
        let found = &mut done.seats[0].verdicts[0].findings[0];
        found.site.as_mut().unwrap().path = "src/hunter2.rs".into();
        found.text = "the fault prints hunter2".into();
        side.reads(CouncilReviewRead::Done(done));
        let comment = side.only_comment();
        assert!(comment.contains("(model opus-[hidden])"), "{comment}");
        assert!(
            comment.contains("| src/[hidden].rs:4 | the fault prints [hidden]"),
            "{comment}"
        );
        assert!(!comment.contains("hunter2"), "{comment}");
    }
}

mod kept_apart {
    use super::*;

    #[test]
    fn a_shadow_review_and_a_council_review_on_one_pull_request_each_number_from_c1() {
        let mut flow = begin(Review::Council);
        flow.rig.config.limits.gate_retries = 9;
        flow.sent_back(&["c1"]);
        flow.pushes(NEXT);
        flow.rig.config.review = Review::Shadow;
        let mut side = Side::asked_of(flow);
        side.starts();
        let start = side.flow.starts().pop().unwrap();
        assert_eq!(start.head, NEXT);
        assert_eq!(start.next_free, 1);
        assert!(start.findings.is_empty());
        let CouncilReviewRead::Done(mut done) = finds(&["c1"]) else {
            panic!("not done");
        };
        done.seats[0].verdicts[0].findings[0].text = "a shadow fault".into();
        let sent = sends(&side.flow.rig).len();
        side.reads(CouncilReviewRead::Done(done));
        assert!(side.only_comment().contains("a shadow fault"));
        assert_eq!(sends(&side.flow.rig).len(), sent);
        side.live.clear();
        side.review_gate_sends_back();
        let mut flow = side.flow;
        flow.pushes(MOVED);
        flow.rig.config.review = Review::Council;
        flow.started();
        let review = flow.starts().pop().unwrap();
        assert_eq!(review.next_free, 2);
        let held: Vec<(&str, &str)> = review
            .findings
            .iter()
            .map(|held| (held.id.as_str(), held.text.as_str()))
            .collect();
        assert_eq!(held, [("c1", "the c1 fault")]);
        let CouncilReviewRead::Done(held) = super::super::council::holds(&["c1"]) else {
            panic!("not done");
        };
        let CouncilReviewRead::Done(mut said) = finds(&["c2"]) else {
            panic!("not done");
        };
        said.seats[0].verdicts[0].still_open = held.seats[0].verdicts[0].still_open.clone();
        flow.rig
            .worker
            .on_council_state(Ok(CouncilReviewRead::Done(said)));
        let step = flow.go();
        assert!(
            matches!(step, GateStep::SentBack { .. }),
            "{step:?} {:#?}",
            flow.steps()
        );
        for call in sends(&flow.rig) {
            assert!(!format!("{call:?}").contains("a shadow fault"));
        }
        let shown: Vec<String> = flow
            .comments()
            .into_iter()
            .filter(|body| body.contains("a shadow fault"))
            .collect();
        assert_eq!(shown.len(), 1);
        assert!(shown[0].starts_with(HEADING));
    }

    #[test]
    fn the_next_shadow_is_given_what_the_last_one_left_open() {
        let mut side = Side::running();
        side.review_gate_sends_back();
        side.reads(finds(&["c1", "c2"]));
        side.live.clear();
        side.flow.pushes(NEXT);
        side.asks();
        side.starts();
        let start = side.flow.starts().pop().unwrap();
        assert_eq!(start.next_free, 3);
        let held: Vec<(&str, CouncilFindingState)> = start
            .findings
            .iter()
            .map(|held| (held.id.as_str(), held.state))
            .collect();
        assert_eq!(
            held,
            [
                ("c1", CouncilFindingState::Open),
                ("c2", CouncilFindingState::Open)
            ]
        );
    }

    fn open_in_the_record(side: &Side) -> Vec<String> {
        side.flow
            .rig
            .ctx()
            .council_record(
                8.into(),
                12,
                crate::factory::ledger::steps::CouncilKind::Shadow,
            )
            .unwrap()
            .open()
    }

    #[test]
    fn an_older_shadow_that_ends_last_leaves_what_a_newer_one_found_open() {
        for restarts in [false, true] {
            let mut side = Side::running();
            side.review_gate_sends_back();
            side.flow.pushes(NEXT);
            side.asks();
            side.starts();
            let id = format!("c{}", side.flow.starts()[1].next_free);
            let older = side.live.remove(0);
            side.reads(finds(&[&id]));
            side.live = vec![older];
            if restarts {
                side.restarts();
            }
            side.reads(finds(&["c1"]));
            let comments = side.comments();
            assert_eq!(comments.len(), 2);
            assert!(comments[1].contains("the c1 fault"), "{}", comments[1]);
            assert!(!comments[1].contains(&id), "{}", comments[1]);
            assert_eq!(open_in_the_record(&side), ["c1".to_owned(), id]);
        }
    }

    #[test]
    fn a_shadow_closes_what_it_was_given_and_no_longer_finds() {
        for restarts in [false, true] {
            let mut side = Side::running();
            side.reads(finds(&["c1", "c2"]));
            side.live.clear();
            side.review_gate_sends_back();
            side.flow.pushes(NEXT);
            side.asks();
            side.starts();
            if restarts {
                side.restarts();
            }
            side.reads(super::super::council::holds(&["c2"]));
            assert_eq!(open_in_the_record(&side), ["c2"]);
        }
    }

    #[test]
    fn an_older_shadow_that_ends_last_does_not_reopen_what_a_newer_one_closed() {
        let mut side = Side::running();
        side.reads(finds(&["c1"]));
        side.live.clear();
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.asks();
        side.starts();
        let older = side.k();
        asked_after(&mut side);
        let newest = side.k();
        assert!(newest > older);
        let older = side.live.remove(0);
        side.reads(passed());
        assert!(open_in_the_record(&side).is_empty());
        side.live = vec![older];
        side.reads(super::super::council::holds(&["c1"]));
        assert!(open_in_the_record(&side).is_empty());
    }

    fn asked_after(side: &mut Side) {
        side.flow.pushes(MOVED);
        let last = side
            .flow
            .steps()
            .into_iter()
            .rfind(|step| step.starts_with("review-session-requested "))
            .unwrap();
        let k = side.k();
        let again = last
            .replacen(&format!(" {k} "), &format!(" {} ", k + 1), 1)
            .replace(NEXT, MOVED);
        assert_ne!(again, last);
        side.flow
            .rig
            .ctx()
            .write_step(
                &side.flow.run,
                &Step::parse(&again),
                &Cause::new(CauseStep::Gate, "asked-again"),
            )
            .unwrap();
        side.starts();
    }

    #[test]
    fn two_shadows_of_one_run_at_once_take_no_id_twice() {
        let mut side = Side::running();
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.asks();
        side.starts();
        let starts = side.flow.starts();
        assert_eq!(starts.len(), 2);
        assert!(
            starts[1].next_free > starts[0].next_free + 119,
            "{}",
            starts[1].next_free
        );
        let first = side.live.remove(0);
        side.reads(passed());
        side.live = vec![first];
        side.reads(finds(&["c1"]));
        assert_eq!(side.comments().len(), 2);
        assert_eq!(side.flow.count("council-shadow "), 2);
    }

    fn asked_for(side: &Side, k: u32) -> Vec<(String, String)> {
        side.flow
            .steps()
            .iter()
            .filter_map(|step| match Step::parse(step) {
                Step::CouncilShadowAsked {
                    k: of, base, given, ..
                } if of == k => Some((base, given.join(","))),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_start_sent_again_after_a_restart_closes_what_an_older_shadow_found_since() {
        let mut side = Side::running();
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.asks();
        side.starts();
        let k = side.k();
        let newer = side.live.pop().unwrap();
        side.reads(finds(&["c1"]));
        assert_eq!(open_in_the_record(&side), ["c1"]);
        side.flow.rig.fake.set_tip(REPO, "main", MOVED_TIP);
        side.live = vec![newer];
        side.restarts();
        side.reads(CouncilReviewRead::Waits {
            reason: "no room".into(),
        });
        assert_eq!(side.flow.starts().len(), 3);
        assert_eq!(
            asked_for(&side, k),
            [
                (BASE_TIP.to_owned(), String::new()),
                (BASE_TIP.to_owned(), "c1".to_owned())
            ]
        );
        side.restarts();
        side.reads(passed());
        assert_eq!(side.comments().len(), 2);
        assert!(open_in_the_record(&side).is_empty());
    }
}

mod reopening {
    use super::*;
    use foundry_proto::messages::COUNCIL_REOPENS_SINCE;

    const LATER: &str = "0000000000000000000000000000000000000004";
    const LAST: &str = "0000000000000000000000000000000000000005";

    fn with_c1_closed() -> Side {
        let mut side = Side::running();
        side.flow.rig.config.limits.gate_retries = 9;
        side.reads(finds(&["c1"]));
        side.live.clear();
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.asks();
        side.starts();
        side.reads(passed());
        side.live.clear();
        assert!(open_in_the_record(&side).is_empty());
        side
    }

    fn open_in_the_record(side: &Side) -> Vec<String> {
        side.flow
            .rig
            .ctx()
            .council_record(
                8.into(),
                12,
                crate::factory::ledger::steps::CouncilKind::Shadow,
            )
            .unwrap()
            .open()
    }

    fn asked_for(side: &mut Side, head: &str) {
        let was = side.flow.head.clone();
        side.flow.pushes(head);
        let last = side
            .flow
            .steps()
            .into_iter()
            .rfind(|step| step.starts_with("review-session-requested "))
            .unwrap();
        let k = side.k();
        let again = last
            .replacen(&format!(" {k} "), &format!(" {} ", k + 1), 1)
            .replace(&was, head);
        assert_ne!(again, last);
        side.flow
            .rig
            .ctx()
            .write_step(
                &side.flow.run,
                &Step::parse(&again),
                &Cause::new(CauseStep::Gate, "asked-again"),
            )
            .unwrap();
    }

    fn drives_at(side: &mut Side, protocol: u16) {
        side.shows();
        side.flow.rig.view = std::mem::take(&mut side.flow.rig.view).speaking(machine(), protocol);
        side.drives_as_seen();
    }

    fn starts_at(side: &mut Side, protocol: u16) -> CouncilReviewStart {
        let before = side.flow.starts().len();
        let k = side.k();
        side.flow.rig.worker.on_create(Ok(shadow_ws(k)));
        drives_at(side, protocol);
        assert_eq!(side.flow.starts().len(), before + 1, "{:?}", side.calls());
        side.live.push(Live {
            run: side.flow.run.clone(),
            k,
            head: side.flow.head.clone(),
            workspace: shadow_ws(k),
        });
        side.flow.starts().pop().unwrap()
    }

    #[test]
    fn only_a_machine_that_speaks_it_is_sent_the_closed_ids() {
        for (protocol, closed) in [
            (COUNCIL_REOPENS_SINCE, vec!["c1".to_owned()]),
            (COUNCIL_REOPENS_SINCE - 1, Vec::new()),
        ] {
            let mut side = with_c1_closed();
            asked_for(&mut side, MOVED);
            let start = starts_at(&mut side, protocol);
            assert_eq!(start.closed, closed);
            assert!(start.findings.is_empty());
            side.reads(passed());
            assert_eq!(side.flow.count("council-shadow "), 3);
        }
    }

    #[test]
    fn a_start_sent_again_holds_the_closed_ids_back_from_a_machine_now_below_it() {
        let mut side = with_c1_closed();
        asked_for(&mut side, MOVED);
        starts_at(&mut side, COUNCIL_REOPENS_SINCE);
        for (protocol, closed) in [
            (COUNCIL_REOPENS_SINCE - 1, Vec::new()),
            (COUNCIL_REOPENS_SINCE, vec!["c1".to_owned()]),
        ] {
            let before = side.flow.starts().len();
            side.flow
                .rig
                .clock
                .advance(crate::factory::runs::gating::COUNCIL_START_EVERY);
            side.flow
                .rig
                .worker
                .on_council_state(Ok(CouncilReviewRead::Waits {
                    reason: "the machine is full".into(),
                }));
            drives_at(&mut side, protocol);
            let starts = side.flow.starts();
            assert_eq!(starts.len(), before + 1);
            assert_eq!(starts.last().unwrap().closed, closed);
        }
    }

    #[test]
    fn an_older_shadow_that_ends_last_reopens_what_was_closed_before_it_was_asked() {
        for restarts in [false, true] {
            let mut side = with_c1_closed();
            asked_for(&mut side, MOVED);
            side.starts();
            asked_for(&mut side, LATER);
            side.starts();
            let older = side.live.remove(0);
            side.reads(passed());
            assert!(open_in_the_record(&side).is_empty());
            side.live = vec![older];
            if restarts {
                side.restarts();
            }
            side.reads(super::super::council::holds(&["c1"]));
            assert_eq!(open_in_the_record(&side), ["c1"], "restarts: {restarts}");
        }
    }

    fn says_of_c1(text: &str) -> CouncilReviewRead {
        use super::super::council::{done_with, found, verdict};
        let seat = || verdict(false, vec![found("c1", text)], &[]);
        done_with([seat(), seat(), seat()], false)
    }

    #[test]
    fn an_older_shadow_that_ends_last_leaves_closed_what_newer_ones_reopened_and_closed() {
        for (read, open) in [
            (super::super::council::holds(&["c1"]), Vec::new()),
            (says_of_c1("another fault"), vec!["c2"]),
        ] {
            let mut side = with_c1_closed();
            asked_for(&mut side, MOVED);
            side.starts();
            let older = side.live.remove(0);
            asked_for(&mut side, LATER);
            side.starts();
            side.reads(super::super::council::holds(&["c1"]));
            assert_eq!(open_in_the_record(&side), ["c1"]);
            side.live.clear();
            asked_for(&mut side, LAST);
            side.starts();
            side.reads(passed());
            assert!(open_in_the_record(&side).is_empty());
            side.live = vec![older];
            side.reads(read);
            assert_eq!(open_in_the_record(&side), open);
        }
    }

    #[test]
    fn an_older_shadow_given_a_finding_open_raises_no_other_once_a_newer_one_closed_it() {
        for restarts in [false, true] {
            let mut side = Side::running();
            side.flow.rig.config.limits.gate_retries = 9;
            side.reads(finds(&["c1"]));
            side.live.clear();
            side.review_gate_sends_back();
            side.flow.pushes(NEXT);
            side.asks();
            side.starts();
            let older = side.live.remove(0);
            asked_for(&mut side, MOVED);
            side.starts();
            side.reads(passed());
            assert!(open_in_the_record(&side).is_empty());
            side.live = vec![older];
            if restarts {
                side.restarts();
            }
            side.reads(says_of_c1("another fault"));
            assert!(open_in_the_record(&side).is_empty());
            assert_eq!(side.flow.count("council-finding "), 1);
        }
    }

    fn kept_words(side: &Side) -> Vec<(String, String)> {
        side.flow
            .steps()
            .iter()
            .filter_map(|step| match Step::parse(step) {
                Step::CouncilFinding { id, text, .. } => Some((id, text)),
                _ => None,
            })
            .collect()
    }

    fn numbered_from(next: u64, read: CouncilReviewRead) -> CouncilReviewRead {
        let CouncilReviewRead::Done(mut done) = read else {
            panic!("{read:?}");
        };
        done.next_free = next;
        CouncilReviewRead::Done(done)
    }

    #[test]
    fn an_older_shadows_new_words_are_kept_when_a_newer_one_already_reopened_the_finding() {
        for restarts in [false, true] {
            let mut side = with_c1_closed();
            asked_for(&mut side, MOVED);
            side.starts();
            let older = side.live.remove(0);
            asked_for(&mut side, LATER);
            side.starts();
            side.reads(super::super::council::holds(&["c1"]));
            side.live = vec![older];
            if restarts {
                side.restarts();
            }
            side.reads(says_of_c1("another fault"));
            assert_eq!(open_in_the_record(&side), ["c1", "c2"]);
            assert_eq!(kept_words(&side)[1].1, "another fault");
        }
    }

    #[test]
    fn an_older_shadows_new_words_are_kept_when_a_newer_one_saved_the_findings_settle() {
        for restarts in [false, true] {
            let mut side = with_c1_closed();
            asked_for(&mut side, MOVED);
            side.starts();
            let older = side.live.remove(0);
            asked_for(&mut side, LATER);
            side.starts();
            let at = side.flow.after_now();
            side.flow.says("tom", "User", at, "settle c1: intended");
            side.reads(passed());
            let saved =
                side.flow
                    .steps()
                    .into_iter()
                    .rev()
                    .find_map(|step| match Step::parse(&step) {
                        Step::CouncilSaved { settled, .. } => Some(settled),
                        _ => None,
                    });
            assert_eq!(saved.unwrap()[0].id, "c1");
            side.live = vec![older];
            if restarts {
                side.restarts();
            }
            side.reads(says_of_c1("another fault"));
            assert_eq!(open_in_the_record(&side), ["c2"]);
            assert_eq!(kept_words(&side)[1].1, "another fault");
            assert!(side.comments().pop().unwrap().contains("another fault"));
        }
    }

    #[test]
    fn what_turn_one_said_under_a_closed_id_is_kept_when_the_last_turn_only_lists_it() {
        use super::super::council::{after_turn_one, found, holds, verdict};
        let mut side = with_c1_closed();
        asked_for(&mut side, MOVED);
        side.starts();
        let says = || verdict(false, vec![found("c1", "the token is logged")], &[]);
        side.reads(after_turn_one([says(), says(), says()], holds(&["c1"])));
        assert_eq!(open_in_the_record(&side), ["c1", "c2"]);
        assert_eq!(kept_words(&side)[1].1, "the token is logged");
    }

    #[test]
    fn an_older_shadow_leaves_closed_what_one_older_still_closed_before_the_newest_ended() {
        let mut side = Side::running();
        side.flow.rig.config.limits.gate_retries = 9;
        side.reads(finds(&["c1"]));
        side.live.clear();
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.asks();
        side.starts();
        let oldest = side.live.remove(0);
        asked_for(&mut side, MOVED);
        side.starts();
        let middle = side.live.remove(0);
        asked_for(&mut side, LATER);
        side.starts();
        let newest = side.live.remove(0);
        for ends in [oldest, newest] {
            side.live = vec![ends];
            side.reads(passed());
            assert!(open_in_the_record(&side).is_empty());
        }
        side.live = vec![middle];
        side.reads(super::super::council::holds(&["c1"]));
        assert!(open_in_the_record(&side).is_empty());
    }

    #[test]
    fn new_words_take_no_id_that_another_live_shadow_may_give() {
        let mut side = with_c1_closed();
        asked_for(&mut side, MOVED);
        side.starts();
        let older = side.live.remove(0);
        asked_for(&mut side, LATER);
        side.starts();
        let starts = side.flow.starts();
        let [.., first, second] = &starts[..] else {
            panic!("{starts:?}");
        };
        let (first, second) = (first.next_free, second.next_free);
        assert!(second > first + 119, "{first} {second}");
        side.reads(numbered_from(second, says_of_c1("another fault")));
        side.live = vec![older];
        let raised = format!("c{first}");
        side.reads(numbered_from(first + 1, finds(&[&raised])));
        assert_eq!(
            kept_words(&side)[1..],
            [
                (format!("c{second}"), "another fault".to_owned()),
                (raised.clone(), format!("the {raised} fault")),
            ]
        );
    }
}

mod beside_the_run {
    use super::*;

    #[test]
    fn a_shadow_review_finishes_after_review_gate_sends_the_head_back_and_changes_no_label_or_step()
    {
        let mut side = Side::running();
        side.review_gate_sends_back();
        side.flow.pushes(NEXT);
        side.shows();
        let labels = side.flow.rig.fake.labels(REPO, 8);
        let steps = side.flow.steps();
        let writes = side.writes().len();
        let sent = sends(&side.flow.rig).len();
        let state =
            crate::factory::runs::progress::read_progress(&side.flow.rig.events(&side.flow.run))
                .state;
        let rounds = side.flow.rounds();
        side.reads(done_with(
            [
                verdict(true, Vec::new(), &[]),
                verdict(true, Vec::new(), &[]),
                verdict(true, Vec::new(), &[]),
            ],
            true,
        ));
        let comment = side.only_comment();
        assert!(comment.ends_with(&shadow_marker(&side.flow.run, 2, HEAD)));
        assert_eq!(side.archives(), [shadow_ws(2)]);
        assert_eq!(side.writes()[writes..], [Op::CouncilPost]);
        assert_eq!(side.flow.rig.fake.labels(REPO, 8), labels);
        assert_eq!(sends(&side.flow.rig).len(), sent);
        assert_eq!(
            crate::factory::runs::progress::read_progress(&side.flow.rig.events(&side.flow.run))
                .state,
            state
        );
        assert_eq!(side.flow.rounds(), rounds);
        let after = side.flow.steps();
        assert_eq!(after[..steps.len()], steps[..]);
        assert!(
            after[steps.len()..]
                .iter()
                .all(|step| step.starts_with("council-")),
            "{after:?}"
        );
        side.live.clear();
        side.shows();
        side.asks();
        assert_eq!(side.flow.count("review-session-requested "), 2);
    }

    #[test]
    fn a_shadow_review_finishes_after_the_pull_request_merges_and_the_run_is_finished() {
        let mut side = Side::running();
        side.finishes_run(true);
        let steps = side.flow.steps();
        side.reads(finds(&["c1"]));
        assert!(side.only_comment().contains("the c1 fault"));
        assert_eq!(side.archives(), [shadow_ws(2)]);
        assert_eq!(side.flow.steps(), steps);
    }
}

mod council_list {
    use foundry_proto::settings::{CouncilLens, CouncilSeat, CouncilSettings, LensSeat};

    use super::super::council::council_list::{FIVE, all_ready, on_an_added_lens, seated};
    use super::*;
    use foundry_proto::factory::MergeQueue;
    use foundry_proto::ids::LensId;

    fn running(lenses: &[CouncilLens]) -> Side {
        let mut flow = begin(Review::Shadow);
        seated(&mut flow, lenses);
        let mut side = Side::asked_of(flow);
        side.starts();
        side
    }

    #[test]
    fn a_second_shadow_leaves_room_for_every_id_the_first_ones_seats_can_use() {
        for restarts in [false, true] {
            let mut side = running(&[CouncilLens::Correctness; 7]);
            seated(&mut side.flow, &FIVE[..1]);
            if restarts {
                side.restarts();
            }
            side.review_gate_sends_back();
            side.flow.pushes(NEXT);
            side.asks();
            side.starts();
            let starts = side.flow.starts();
            assert_eq!(starts.len(), 2);
            let seven_seats = 7 * 20 * 2;
            let reviews_with_no_seats_kept = 2 * 3 * 20 * 2;
            assert_eq!(
                starts[1].next_free,
                starts[0].next_free + seven_seats + reviews_with_no_seats_kept
            );
        }
    }

    #[test]
    fn a_shadow_that_five_ready_seats_answer_passes_whatever_settings_say_since() {
        let mut side = running(&FIVE);
        seated(&mut side.flow, &FIVE[..1]);
        side.restarts();
        side.reads(all_ready(&FIVE));
        let comment = side.only_comment();
        assert!(comment.contains("correctness 3"), "{comment}");
        assert!(!comment.contains(COULD_NOT), "{comment}");
        assert!(!comment.contains("No council seat had"), "{comment}");
    }

    #[test]
    fn a_shadow_that_four_of_its_five_seats_answer_could_not_run() {
        let mut side = running(&FIVE);
        seated(&mut side.flow, &FIVE[1..]);
        side.reads(all_ready(&FIVE[1..]));
        side.incomplete("a council seat gave no verdict");
    }

    #[test]
    fn the_comment_names_an_added_lens_by_the_name_a_person_gave_it() {
        for queued in [false, true] {
            let id = LensId::random();
            let mut flow = begin(Review::Shadow);
            on_an_added_lens(&mut flow, id, "Is the schema safe?");
            let mut side = Side::asked_of(flow);
            side.starts();
            if queued {
                with_the_merge_queue_on::turn_on(&mut side, MergeQueue::Press);
            }
            side.reads(all_ready(&[CouncilLens::Added(id)]));
            let comment = side.only_comment();
            assert_eq!(comment.contains(WOULD), !queued, "{comment}");
            assert!(comment.contains("- Schema (model"), "{comment}");
            assert!(!comment.contains("added"), "{comment}");
        }
    }

    #[test]
    fn a_shadow_whose_seats_leave_a_lens_out_would_not_merge() {
        let lenses = [CouncilLens::Correctness, CouncilLens::ShippingRisk];
        let mut side = running(&lenses);
        side.reads(all_ready(&lenses));
        let comment = side.only_comment();
        assert!(
            would(&comment).contains("No council seat had the intent lens."),
            "{comment}"
        );
    }

    fn on_codex(flow: &mut Flow) {
        flow.settings.council = CouncilSettings::of(vec![LensSeat {
            lens: CouncilLens::Correctness,
            seat: CouncilSeat {
                agent: None,
                codex: Some(foundry_proto::factory::AgentModel {
                    model: "gpt-5.5-codex".into(),
                    effort: "xhigh".into(),
                }),
                model: None,
                effort: None,
                account: None,
            },
        }]);
    }

    #[test]
    fn a_shadow_started_again_keeps_the_seats_it_was_first_asked_with() {
        for read in [
            CouncilReviewRead::Lost,
            CouncilReviewRead::Waits {
                reason: "no room".into(),
            },
        ] {
            let mut flow = begin(Review::Shadow);
            seated(&mut flow, &FIVE);
            let mut side = Side::asked_of(flow);
            side.flow.rig.worker.on_start_council(unreachable());
            side.starts();
            seated(&mut side.flow, &FIVE[..1]);
            side.restarts();
            side.reads(read);
            let starts = side.flow.starts();
            assert_eq!(starts.len(), 2);
            assert_eq!(starts[0].seats.len(), FIVE.len());
            assert_eq!(starts[1].seats, starts[0].seats);
            assert_eq!(side.flow.count("council-seats "), 1);
            side.reads(all_ready(&FIVE));
            assert!(!side.only_comment().contains(COULD_NOT));
        }
    }

    #[test]
    fn a_shadow_whose_workspace_is_asked_for_again_keeps_its_seats_and_their_agents() {
        let mut flow = begin(Review::Shadow);
        seated(&mut flow, &FIVE);
        let mut side = Side::asked_of(flow);
        side.flow.rig.worker.on_create(unreachable());
        side.drives();
        assert!(side.flow.starts().is_empty());
        assert_eq!(side.flow.count("council-seats "), 1);
        on_codex(&mut side.flow);
        side.starts();
        let lenses: Vec<CouncilLens> = side.flow.starts()[0]
            .seats
            .iter()
            .map(|seat| seat.lens)
            .collect();
        assert_eq!(lenses, FIVE);
        assert_eq!(side.flow.count("council-seats "), 1);
    }
}

mod the_council_gate {
    use super::super::who_stays::{ends_review_gate, left_with_a_council_finding, starts_at};
    use super::*;
    use foundry_proto::settings::CouncilGate;

    #[test]
    fn a_council_that_advises_comments_and_leaves_review_gates_pass_alone() {
        let mut side = Side::asked_of(starts_at(CouncilGate::Advises));
        side.starts();
        side.reads(finds(&["c1"]));
        let comment = side.only_comment();
        assert!(comment.contains("the c1 fault"), "{comment}");
        assert_eq!(
            ends_review_gate(&mut side.flow, 0),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(side.flow.count("council-requested "), 0);
    }

    #[test]
    fn a_council_that_is_off_is_never_asked() {
        let mut side = Side::asked_of(starts_at(CouncilGate::Off));
        side.drives();
        assert_eq!(
            ends_review_gate(&mut side.flow, 0),
            GateStep::Passed { pr: 12 }
        );
        side.drives();
        assert!(side.created().is_empty());
        assert!(side.flow.starts().is_empty());
        assert!(side.comments().is_empty());
    }

    #[test]
    fn a_pull_request_that_stays_with_the_council_gets_no_shadow() {
        let mut flow = left_with_a_council_finding();
        flow.rig.config = flow.rig.config.clone().with_gate(CouncilGate::Advises);
        assert_eq!(flow.rig.config.review, Review::Shadow);
        let started = flow.starts().len();
        let mut side = Side {
            flow,
            live: Vec::new(),
            gone: None,
            accounts: Vec::new(),
        };
        side.drives();
        assert!(side.created().is_empty());
        assert_eq!(side.flow.starts().len(), started);
    }
}
