use super::*;
use crate::factory::github::fake::{FakeIssue, approval_history};
use crate::factory::github::read::Actor;
use crate::factory::github::{IssueLabels, OtherKind, Retried, TrackerError};
use crate::factory::ledger::events::Outcome;
use crate::factory::messages::BODY_LIMIT;
use crate::factory::runs::{Stop, StuckCode, StuckStop};
use foundry_proto::factory::{
    FactoryBody, IssueKey, ResumeAsk, ResumeAsker, ResumeFailure, ResumeState,
};
use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::FACTORY_RESUME_SINCE;
use foundry_proto::record::{AnyRecord, MachineSample, Record, Session};
use foundry_proto::settings::Limits;
use foundry_proto::state::SessionState;

const ISSUE: u64 = 8;
const APPROVED: &str = "2026-12-01T00:00:00Z";
const TIP: &str = "0123456789abcdef0123456789abcdef01234567";
const CONFIG: &str = "factory:\n  instructors: [softfac-owner]\n  base: main\n  provision: [cargo fetch]\n  gate:\n    - cargo test\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

fn resume_path() -> String {
    format!("/api/factory/runs/{}/resume", run_id())
}

fn session_id() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e55))
}

fn workspace_id() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x3c))
}

fn error_of(answer: &Value) -> String {
    answer["error"].as_str().unwrap_or_default().to_owned()
}

fn held(machine: &Served, generation: u64) {
    machine.hold(
        LeaseState::Held { generation },
        Arc::new(AlwaysHeld(generation)),
    );
}

fn write(machine: &Served, run: &RunId, generation: u64, event: Event) {
    machine
        .ledger(generation)
        .write(run, &event, &Cause::new(CauseStep::Pass, "resume-route"))
        .unwrap();
}

fn stuck_events(machine: &Served, run: &RunId, generation: u64, claimed: &str, code: &str) {
    stuck_events_with(machine, run, generation, claimed, code, None);
}

fn stuck_events_with(
    machine: &Served,
    run: &RunId,
    generation: u64,
    claimed: &str,
    code: &str,
    answered: Option<&RunId>,
) {
    let answered = answered.map(|answered| Event::StepChanged {
        step: format!("director-accepted {answered}"),
    });
    let mut events = vec![
        Event::Claimed {
            machine: claimed.into(),
            github_user: "softfac-bot".into(),
        },
        Event::StepChanged {
            step: format!("approved {APPROVED}"),
        },
        Event::SessionLaunched {
            thread_id: session_id().0.to_string(),
            worktree: Some(workspace_id().0.to_string()),
            branch: Some("fac/8-1".into()),
            model_instance: None,
            model: None,
            model_options: None,
            resumed_from: None,
            base: None,
            title: None,
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        Event::StateChanged {
            from: State::Triage,
            to: State::Building,
        },
        Event::StateChanged {
            from: State::Building,
            to: State::Stuck,
        },
        Event::Stuck {
            reason: "the gate failed".into(),
            branch: None,
            commits_ahead: None,
        },
        Event::StepChanged {
            step: format!(
                "stuck-stop {}",
                serde_json::to_string(&StuckStop {
                    code: StuckCode::from(code),
                    stop: Stop::new("the gate failed"),
                })
                .unwrap()
            ),
        },
        Event::Finished {
            outcome: Outcome::Stuck,
            total_ms: 0,
            gate_attempts: 0,
            review_cycles: None,
            pr_url: None,
            pr_end: None,
        },
    ];
    events.splice(2..2, answered);
    for event in events {
        write(machine, run, generation, event);
    }
}

fn the_issue(machine: &Served, labels: &[&str], edits: &[(&str, &str)]) {
    machine.hub.put_issue(
        REPO,
        ISSUE,
        FakeIssue {
            title: "Resume me".into(),
            labels: labels.iter().map(|label| (*label).to_owned()).collect(),
            history: approval_history(APPROVED, "softfac-owner", edits),
            ..FakeIssue::default()
        },
    );
    machine.hub.put_file(REPO, ".dw/config.yml", TIP, CONFIG);
    machine.hub.set_tip(REPO, "main", TIP);
}

fn a_session(since: Option<u64>, conversation: Option<&str>) -> Session {
    Session {
        id: session_id(),
        workspace: workspace_id(),
        terminal: TerminalId::random(),
        model: "claude-opus-5-5".into(),
        state: SessionState::Idle,
        since,
        conversation: conversation.map(str::to_owned),
        run: Some(run_id()),
        ..Session::fixture()
    }
}

fn stored(machine: &Served, body: Session, deleted: bool) {
    let mut store = machine.store.lock().unwrap();
    let version = store.own_next_version().unwrap();
    let record = AnyRecord::Session(Record {
        owner: machine.me,
        version,
        deleted,
        body,
    });
    store.apply(&record, machine.me).unwrap();
}

fn the_session(machine: &Served, since: Option<u64>, conversation: Option<&str>) {
    stored(machine, a_session(since, conversation), false);
}

fn a_replacement(since: Option<u64>, conversation: Option<&str>) -> Session {
    Session {
        id: SessionId(uuid::Uuid::from_u128(0x5e56)),
        resumed_from: Some(session_id()),
        run: Some(RunId::new(REPO, ISSUE, 2).unwrap()),
        ..a_session(since, conversation)
    }
}

fn handed_over(machine: &Served, replacement: Session) {
    stored(machine, replacement, false);
    stored(machine, a_session(None, Some("conversation-1")), true);
}

fn ready(machine: &Served) {
    held(machine, 3);
    stuck_events(machine, &run_id(), 3, "machine-0", "gate-retries-used-up");
    the_issue(machine, &["factory:stuck"], &[]);
    the_session(machine, None, Some("conversation-1"));
}

fn configure(machine: &Served, edit: impl FnOnce(&mut SharedSettings)) {
    let mut store = machine.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    edit(&mut settings);
    assert!(store.apply_settings(settings).unwrap());
}

fn runs_allowed(machine: &Served, max: u32) {
    configure(machine, |settings| {
        settings.factory = Some(FactorySettings {
            max_runs: max,
            ..FactorySettings::default()
        });
    });
}

fn free_slots(machine: &Served, max: u32) -> u32 {
    let book = machine.leases.book();
    let ticket = book.ticket(project_id());
    let mut taken = 0;
    while book.take_run(ticket, max) {
        taken += 1;
    }
    for _ in 0..taken {
        book.give_run(ticket);
    }
    taken
}

fn ask_of(machine: &Served) -> Option<ResumeAsk> {
    machine
        .store
        .lock()
        .unwrap()
        .resume_ask(&run_id())
        .unwrap()
        .map(|held| held.record)
}

fn events_held(machine: &Served) -> usize {
    machine
        .store
        .lock()
        .unwrap()
        .run_events(&run_id())
        .unwrap()
        .len()
}

async fn refused(machine: &Served, says: &str) {
    let before = events_held(machine);
    let (status, answer) = machine.post(&resume_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(error_of(&answer).contains(says), "{answer}");
    assert_eq!(ask_of(machine), None, "nothing is written on a refusal");
    assert_eq!(events_held(machine), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stuck_run_is_asked_to_resume_with_its_message_and_holds_a_slot() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    let before = events_held(holder);

    let (status, answer) = holder
        .post(
            &resume_path(),
            Some(json!({ "message": "try the other way" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["asked"], json!(true), "{answer}");
    let ask = ask_of(holder).expect("the ask is written");
    assert_eq!(ask.run, run_id());
    assert_eq!(ask.generation, 3);
    assert_eq!(ask.session, session_id());
    assert_eq!(ask.message.as_deref(), Some("try the other way"));
    assert_eq!(ask.state, ResumeState::Starting);
    assert_eq!(ask.asked_by, ResumeAsker::Card { machine: holder.me });
    assert_eq!(
        events_held(holder),
        before,
        "the route writes no ledger event"
    );
    assert_eq!(
        free_slots(holder, 2),
        1,
        "the ask holds one of two run slots"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_is_not_the_newest_attempt_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    let newer = RunId::new(REPO, ISSUE, 2).unwrap();
    stuck_events(holder, &newer, 3, "machine-0", "gate-retries-used-up");
    refused(holder, "newest attempt").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_that_is_not_stuck_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    building_run(holder, 3);
    the_issue(holder, &["factory:stuck"], &[]);
    the_session(holder, None, Some("conversation-1"));
    refused(holder, "not stuck").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_card_moved_off_stuck_or_closed_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    holder.hub.set_labels(REPO, ISSUE, &["factory:ready"]);
    refused(holder, "factory:stuck").await;
    holder.hub.set_labels(REPO, ISSUE, &["factory:stuck"]);
    holder.hub.set_closed(REPO, ISSUE, true);
    refused(holder, "closed").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_stopped_over_its_issue_text_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    stuck_events(
        holder,
        &run_id(),
        3,
        "machine-0",
        "text-changed-during-build",
    );
    the_issue(holder, &["factory:stuck"], &[]);
    the_session(holder, None, Some("conversation-1"));
    refused(holder, "text").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_issue_text_changed_by_a_stranger_since_approval_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    the_issue(
        holder,
        &["factory:stuck"],
        &[("2026-12-02T00:00:00Z", "stranger")],
    );
    refused(holder, "text").await;
}

mod an_issue_whose_pull_request_merged {
    use super::*;
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::factory::github::MergedHold;
    use crate::factory::worker::LeaseLost;

    const MERGED: &str = "2026-12-02T00:00:00Z";
    const AFTER: &str = "2026-12-03T00:00:00Z";

    fn merged(machine: &Served, edits: &[(&str, &str)]) {
        ready(machine);
        the_issue(machine, &["factory:stuck"], edits);
        machine.hub.merge_at(REPO, 12, "fac/8-1", MERGED);
    }

    fn said(machine: &Served) -> Vec<String> {
        machine
            .hub
            .comments(REPO, ISSUE)
            .into_iter()
            .filter(|body| body.contains("what is still owed"))
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn is_refused_on_the_card_moved_to_proposed_and_told_once() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        merged(holder, &[]);
        runs_allowed(holder, 2);

        refused(holder, "#12").await;
        assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:proposed"]);
        let told = said(holder);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("#12"), "{told:?}");
        assert_eq!(free_slots(holder, 2), 2, "no run slot is taken");

        holder.hub.set_labels(REPO, ISSUE, &["factory:stuck"]);
        refused(holder, "#12").await;
        assert_eq!(said(holder).len(), 1, "the comment is posted once");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn is_resumed_on_the_card_once_an_instructor_has_edited_the_body() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        merged(holder, &[(AFTER, "softfac-owner")]);
        runs_allowed(holder, 2);

        let (status, answer) = holder.post(&resume_path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
        assert_eq!(said(holder), Vec::<String>::new());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn is_refused_with_the_reason_and_not_moved_while_its_edits_are_cut_off() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        merged(holder, &[]);
        runs_allowed(holder, 2);
        let mut history = approval_history(APPROVED, "softfac-owner", &[(AFTER, "someone")]);
        history.user_content_edits.total_count = 150;
        holder.hub.set_history(REPO, ISSUE, history);

        refused(holder, "cut off").await;
        assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
        assert_eq!(said(holder), Vec::<String>::new());
        assert_eq!(free_slots(holder, 2), 2, "no run slot is taken");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn is_left_alone_by_a_second_ask_while_the_first_is_starting() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        ready(holder);
        the_issue(holder, &["factory:stuck"], &[]);
        runs_allowed(holder, 2);
        let (status, answer) = holder.post(&resume_path(), None).await;
        assert_eq!(status, 200, "{answer}");

        holder.hub.merge_at(REPO, 12, "fac/8-1", MERGED);
        let (status, answer) = holder.post(&resume_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        let said_no = error_of(&answer);
        assert!(
            said_no.contains("already has a resume starting"),
            "{said_no}"
        );
        assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
        assert_eq!(said(holder), Vec::<String>::new());
        assert_eq!(ask_of(holder).unwrap().state, ResumeState::Starting);
    }

    struct Generation(AtomicU64);

    impl Guard for Generation {
        fn check(&self) -> Result<u64, LeaseLost> {
            Ok(self.0.load(Ordering::SeqCst))
        }
    }

    struct TakenOnTheRead {
        hub: Arc<FakeGitHub>,
        lease: Arc<Generation>,
    }

    impl TakenOnTheRead {
        fn hub(&self) -> &FakeGitHub {
            &self.hub
        }
    }

    impl IssueHost for TakenOnTheRead {
        crate::factory::github::forward_tracker!(hub => ISSUES except merged_hold);

        fn merged_hold(
            &self,
            repo: &str,
            issue: IssueKey,
            prs: &BTreeSet<u64>,
            branches: &BTreeSet<String>,
            instructors: &[String],
        ) -> Result<MergedHold, TrackerError> {
            let read =
                IssueHost::merged_hold(self.hub(), repo, issue.into(), prs, branches, instructors);
            self.lease.0.store(4, Ordering::SeqCst);
            read
        }

        fn retry_stuck(
            &self,
            repo: &str,
            issue: IssueKey,
            approved_at: &str,
        ) -> Result<Retried, TrackerError> {
            IssueHost::retry_stuck(self.hub(), repo, issue.into(), approved_at)
        }
    }

    impl CodeHost for TakenOnTheRead {
        crate::factory::github::forward_tracker!(hub => CODE);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn is_neither_told_nor_moved_when_the_lease_is_lost_during_the_read() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        merged(holder, &[]);
        runs_allowed(holder, 2);
        let lease = Arc::new(Generation(AtomicU64::new(3)));
        holder.hold(LeaseState::Held { generation: 3 }, lease.clone());
        *holder.tracker.lock().unwrap() = Some(
            Arc::new(TakenOnTheRead {
                hub: holder.hub.clone(),
                lease,
            })
            .into(),
        );

        refused(holder, "lease was lost").await;
        assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
        assert_eq!(holder.hub.comments(REPO, ISSUE), Vec::<String>::new());
        assert_eq!(free_slots(holder, 2), 2, "no run slot is taken");
    }
}

type MakeError = fn() -> TrackerError;

struct Refusing {
    hub: Arc<FakeGitHub>,
    error: MakeError,
}

impl Refusing {
    fn hub(&self) -> &FakeGitHub {
        &self.hub
    }
}

impl IssueHost for Refusing {
    crate::factory::github::forward_tracker!(hub => ISSUES except issue_labels);

    fn issue_labels(
        &self,
        _: &str,
        _: &[IssueKey],
    ) -> Result<BTreeMap<IssueKey, IssueLabels>, TrackerError> {
        Err((self.error)())
    }

    fn retry_stuck(
        &self,
        repo: &str,
        issue: IssueKey,
        approved_at: &str,
    ) -> Result<Retried, TrackerError> {
        IssueHost::retry_stuck(self.hub(), repo, issue.into(), approved_at)
    }
}

impl CodeHost for Refusing {
    crate::factory::github::forward_tracker!(hub => CODE);
}

async fn not_asked(machine: &Served, path: &str, status: u16) -> String {
    let (answered, answer) = machine.post(path, None).await;
    assert_eq!(answered, status, "{answer}");
    assert_eq!(ask_of(machine), None, "nothing is written on a refusal");
    assert_eq!(free_slots(machine, 2), 2, "the slot taken is given back");
    error_of(&answer)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_github_error_is_answered_with_its_status_and_the_token_hidden() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    let errors: [(MakeError, u16, &str); 3] = [
        (
            || TrackerError::Auth {
                command: "gh api graphql".into(),
                stderr: format!("HTTP 401: Bad credentials for {TOKEN}"),
            },
            409,
            "Bad credentials for ***",
        ),
        (
            || TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!("gh refused {TOKEN}"),
            },
            502,
            "gh refused ***",
        ),
        (
            || TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message: "gh got no answer".into(),
            },
            504,
            "gh got no answer",
        ),
    ];
    for (error, status, says) in errors {
        *holder.tracker.lock().unwrap() = Some(
            Arc::new(Refusing {
                hub: holder.hub.clone(),
                error,
            })
            .into(),
        );
        let said = not_asked(holder, &resume_path(), status).await;
        assert!(said.contains(says), "{said}");
        assert!(!said.contains(TOKEN), "{said}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_holder_with_no_github_credential_refuses_and_asks_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    *holder.tracker.lock().unwrap() = None;
    let said = not_asked(holder, &resume_path(), 409).await;
    assert!(said.contains("so the resume was not asked"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_the_holder_does_not_know_is_not_found() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    let unknown = RunId::new(REPO, 999, 1).unwrap();
    let path = format!("/api/factory/runs/{unknown}/resume");
    let said = not_asked(holder, &path, 404).await;
    assert!(said.contains(&unknown.to_string()), "{said}");
    let held = holder.store.lock().unwrap().resume_ask(&unknown).unwrap();
    assert!(held.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_vims_run_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    stuck_events(holder, &run_id(), 3, "vims", "gate-retries-used-up");
    the_issue(holder, &["factory:stuck"], &[]);
    the_session(holder, None, Some("conversation-1"));
    refused(holder, "Vims").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_settled_over_seven_days_or_without_a_conversation_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    the_session(holder, Some(1), Some("conversation-1"));
    refused(holder, "seven days").await;
    the_session(holder, None, None);
    refused(holder, "conversation").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_build_session_not_marked_with_the_stuck_run_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    for run in [None, Some(RunId::new(REPO, ISSUE + 1, 1).unwrap())] {
        let unmarked = Session {
            run,
            ..a_session(None, Some("conversation-1"))
        };
        stored(holder, unmarked, false);
        refused(holder, "not marked").await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replacement_a_lost_reply_left_behind_is_run_ns_build_session() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    handed_over(holder, a_replacement(None, Some("conversation-1")));
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    let ask = ask_of(holder).expect("the ask is written");
    assert_eq!(ask.session, session_id(), "the ask names run N's session");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replacement_is_held_to_the_conversation_and_the_window() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    handed_over(holder, a_replacement(Some(1), Some("conversation-1")));
    refused(holder, "seven days").await;
    stored(holder, a_replacement(None, None), false);
    refused(holder, "conversation").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_that_is_not_the_replacement_of_the_next_attempt_does_not_stand_in() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    let replacement = a_replacement(None, Some("conversation-1"));
    for other in [
        Session {
            run: Some(RunId::new(REPO, ISSUE, 3).unwrap()),
            ..replacement.clone()
        },
        Session {
            resumed_from: None,
            ..replacement.clone()
        },
    ] {
        handed_over(holder, other);
        refused(holder, "no longer stored").await;
    }
    handed_over(holder, replacement.clone());
    stored(holder, replacement, true);
    refused(holder, "no longer stored").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_with_no_session_stored_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    stuck_events(holder, &run_id(), 3, "machine-0", "gate-retries-used-up");
    the_issue(holder, &["factory:stuck"], &[]);
    refused(holder, "session").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_paused_machine_is_refused_and_one_over_its_session_load_and_disk_limits_is_asked() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    let me = holder.me;
    configure(holder, |settings| {
        settings.paused.insert(me);
    });
    refused(holder, "paused").await;
    assert_eq!(free_slots(holder, 2), 2, "a refusal takes no slot");
    configure(holder, |settings| {
        settings.paused.remove(&me);
        settings.limits.insert(
            me,
            Limits {
                max_sessions: 1,
                max_load_per_core: 1.0,
                min_free_disk: foundry_proto::units::Bytes(10 * 1024 * 1024 * 1024),
            },
        );
    });
    {
        let mut store = holder.store.lock().unwrap();
        let version = store.own_next_version().unwrap();
        let record = AnyRecord::MachineSample(Record {
            owner: me,
            version,
            deleted: false,
            body: MachineSample {
                sessions: 1,
                load_per_core: 1.5,
                free_data_volume: foundry_proto::units::Bytes(5 * 1024 * 1024 * 1024),
                ..MachineSample::fixture()
            },
        });
        store.apply(&record, me).unwrap();
    }
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["asked"], json!(true), "{answer}");
    let ask = ask_of(holder).expect("the ask is written");
    assert_eq!(ask.state, ResumeState::Starting);
    assert_eq!(free_slots(holder, 2), 1, "the ask holds one slot");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_paused_by_max_sessions_0_is_refused_and_takes_no_slot() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    let me = holder.me;
    configure(holder, |settings| {
        settings.limits.insert(
            me,
            Limits {
                max_sessions: 0,
                max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                min_free_disk: Limits::NO_MIN_FREE_DISK,
            },
        );
    });
    {
        let mut store = holder.store.lock().unwrap();
        let version = store.own_next_version().unwrap();
        let record = AnyRecord::MachineSample(Record {
            owner: me,
            version,
            deleted: false,
            body: MachineSample::fixture(),
        });
        store.apply(&record, me).unwrap();
    }
    refused(holder, "paused").await;
    assert_eq!(free_slots(holder, 2), 2, "a refusal takes no slot");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offline_machine_is_refused_and_takes_no_slot() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    stuck_events(holder, &run_id(), 3, "machine-0", "gate-retries-used-up");
    the_issue(holder, &["factory:stuck"], &[]);
    runs_allowed(holder, 2);
    let other = MachineId::random();
    configure(holder, |settings| {
        settings.machines.push(foundry_proto::settings::Machine {
            id: other,
            name: "machine-away".into(),
            address: "100.64.0.9".into(),
            key: Default::default(),
        });
    });
    {
        let mut store = holder.store.lock().unwrap();
        let record = AnyRecord::Session(Record {
            owner: other,
            version: 1,
            deleted: false,
            body: a_session(None, Some("conversation-1")),
        });
        store.apply(&record, other).unwrap();
    }
    refused(holder, "machine-away: offline").await;
    assert_eq!(free_slots(holder, 2), 2, "a refusal takes no slot");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fleet_with_a_machine_below_the_resume_protocol_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    let other = MachineId::random();
    configure(holder, |settings| {
        settings.machines.push(foundry_proto::settings::Machine {
            id: other,
            name: "machine-unlinked".into(),
            address: "100.64.0.9".into(),
            key: Default::default(),
        });
    });
    refused(holder, "not known").await;
    holder
        .store
        .lock()
        .unwrap()
        .note_factory_link(other, FACTORY_RESUME_SINCE - 1)
        .unwrap();
    refused(holder, "below").await;
    holder
        .store
        .lock()
        .unwrap()
        .note_factory_link(other, FACTORY_RESUME_SINCE)
        .unwrap();
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 200, "{answer}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_with_used_comments_waits_for_every_machine_to_keep_them() {
    use crate::factory::resume_asks::{New, ResumeAsks};
    use foundry_proto::factory::ResumeAsker;
    use foundry_proto::messages::RESUME_COMMENTS_SINCE;
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    let other = MachineId::random();
    configure(holder, |settings| {
        settings.machines.push(foundry_proto::settings::Machine {
            id: other,
            name: "machine-behind".into(),
            address: "100.64.0.9".into(),
            key: Default::default(),
        });
    });
    let speaks = |protocol| {
        holder
            .store
            .lock()
            .unwrap()
            .note_factory_link(other, protocol)
            .unwrap();
    };
    speaks(FACTORY_RESUME_SINCE);
    let asks = ResumeAsks::new(holder.store.clone(), holder.me, 1, Arc::new(str::to_owned));
    let refusal = asks.refusal(
        New {
            run: run_id(),
            session: SessionId::random(),
            asked_by: ResumeAsker::Comment {
                id: 991,
                login: "tom".into(),
            },
            message: None,
        },
        "no",
    );
    asks.refuse(&refusal).unwrap();
    let before = asks.read(&run_id()).unwrap();
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(error_of(&answer).contains("below"), "{answer}");
    assert_eq!(asks.read(&run_id()).unwrap(), before);
    speaks(RESUME_COMMENTS_SINCE);
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    let held = asks.read(&run_id()).unwrap().unwrap().record;
    assert_eq!(held.used, [991]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_full_fleet_is_refused_and_takes_no_slot() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 1);
    let book = holder.leases.book();
    assert!(book.take_run(book.ticket(project_id()), 1));
    refused(holder, "run slot").await;
    refused(holder, "try again").await;
    assert_eq!(free_slots(holder, 1), 0);
    book.give_run(book.ticket(project_id()));
    assert_eq!(free_slots(holder, 1), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ask_already_starting_is_refused_and_takes_no_second_slot() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(error_of(&answer).contains("already"), "{answer}");
    assert_eq!(free_slots(holder, 2), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ask_that_cannot_be_written_gives_its_slot_back() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    let newer = ResumeAsk {
        run: run_id(),
        generation: 9,
        session: session_id(),
        asked_by: ResumeAsker::Card { machine: holder.me },
        message: None,
        state: ResumeState::Failed {
            cause: ResumeFailure::Gone,
            reason: Some("the session is gone".into()),
        },
        used: Vec::new(),
        public_reason: false,
    };
    holder
        .store
        .lock()
        .unwrap()
        .write_own_factory(holder.me, FactoryBody::ResumeAsk(newer))
        .unwrap();
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(error_of(&answer).contains("lease"), "{answer}");
    assert_eq!(free_slots(holder, 2), 2, "the slot is given back");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_too_long_or_with_a_nul_is_refused_and_one_at_the_limit_is_asked() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    runs_allowed(holder, 2);
    for message in ["x".repeat(BODY_LIMIT + 1), "one\0two".to_owned()] {
        let (status, answer) = holder
            .post(&resume_path(), Some(json!({ "message": message })))
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(
            error_of(&answer).contains("a message's body is at most"),
            "{answer}"
        );
        assert_eq!(ask_of(holder), None);
        assert_eq!(free_slots(holder, 2), 2);
    }
    let full = "x".repeat(BODY_LIMIT);
    let (status, answer) = holder
        .post(&resume_path(), Some(json!({ "message": full })))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(ask_of(holder).unwrap().message, Some(full));
}

fn edited_by_app(machine: &Served, slug: &str) {
    let mut history = approval_history(
        APPROVED,
        "softfac-owner",
        &[("2026-12-02T00:00:00Z", "somebody")],
    );
    let app = Some(Actor {
        typename: Some("Bot".into()),
        login: slug.into(),
    });
    history.editor = app.clone();
    history.user_content_edits.nodes[0].editor = app;
    machine.hub.put_issue(
        REPO,
        ISSUE,
        FakeIssue {
            title: "Resume me".into(),
            labels: ["factory:stuck".to_owned()].into(),
            history,
            ..FakeIssue::default()
        },
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_by_the_projects_own_app_is_no_change_of_text_and_another_apps_is() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    ready(holder);
    edited_by_app(holder, "another-app");
    refused(holder, "changed since it was approved").await;
    edited_by_app(holder, "softfac-app");
    let (status, answer) = holder.post(&resume_path(), None).await;
    assert_eq!(status, 200, "{answer}");
    assert!(ask_of(holder).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_by_an_app_the_director_s_record_names_is_no_change_of_text() {
    use foundry_proto::factory::{DirectorState, DirectorStop};

    for (accepted, editor, status) in [
        (false, "another-app", 409),
        (true, "another-app", 200),
        (true, "third-app", 409),
    ] {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        held(holder, 3);
        let answered = RunId::new(REPO, ISSUE, 7).unwrap();
        holder
            .ledger(3)
            .director_records()
            .write(crate::factory::director_records::New {
                run: answered.clone(),
                stop: DirectorStop::NeedsInfo {
                    mode: foundry_proto::settings::NeedsInfoMode::Draft,
                },
                title: "Resume me",
                body: "",
                approved_at: APPROVED,
                approved_by: "softfac-owner",
                apps: &["another-app[bot]".into()],
                state: DirectorState::Waiting,
                reason: None,
            })
            .unwrap();
        stuck_events_with(
            holder,
            &run_id(),
            3,
            "machine-0",
            "gate-retries-used-up",
            accepted.then_some(&answered),
        );
        the_issue(holder, &["factory:stuck"], &[]);
        the_session(holder, None, Some("conversation-1"));
        edited_by_app(holder, editor);
        let (got, answer) = holder.post(&resume_path(), None).await;
        assert_eq!(got, status, "{accepted} {editor}: {answer}");
        assert_eq!(
            status == 409,
            answer.to_string().contains("changed since it was approved"),
            "{answer}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_sent_to_a_machine_that_is_not_the_holder_is_asked_by_the_holder() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (holder, other) = (&fleet[0], &fleet[1]);
    ready(holder);
    for (machine, peer) in [(holder, other.me), (other, holder.me)] {
        machine
            .store
            .lock()
            .unwrap()
            .note_factory_link(peer, FACTORY_RESUME_SINCE)
            .unwrap();
    }
    holder.write_status(holding(3, 4));
    until(|| other.statuses().len() == 1).await;

    let (status, answer) = other
        .post(
            &resume_path(),
            Some(json!({ "message": "try the other way" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["asked"], json!(true), "{answer}");
    let ask = ask_of(holder).expect("the holder has the ask");
    assert_eq!(ask.message.as_deref(), Some("try the other way"));
    assert_eq!(ask.asked_by, ResumeAsker::Card { machine: holder.me });
    assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
    let own = other
        .store
        .lock()
        .unwrap()
        .factory_since(other.me, 0, usize::MAX)
        .unwrap();
    assert_eq!(own, [], "nothing is written on the sender");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_already_carried_or_with_no_holder_is_refused() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
    let (first, second) = (&fleet[0], &fleet[1]);
    let (status, answer) = second.post(&resume_path(), None).await;
    assert_eq!(status, 409, "{answer}");
    assert!(
        error_of(&answer).contains("no machine is known to hold the lease"),
        "{answer}"
    );
    ready(second);
    second.write_status(holding(3, 4));
    until(|| first.statuses().len() == 1).await;
    let (status, body) = first
        .send("POST", &resume_path(), None, &[(CARRIED, "1")])
        .await;
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("lease"), "{body}");
    assert_eq!(first.hub.calls(), []);
    assert_eq!(second.hub.calls(), [], "the carried ask went no further");
    assert_eq!(ask_of(first), None);
    assert_eq!(ask_of(second), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_on_an_offline_machine_is_refused_by_name_and_takes_no_slot() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
    let holder = &fleet[0];
    held(holder, 3);
    stuck_events(holder, &run_id(), 3, "machine-away", "gate-retries-used-up");
    the_issue(holder, &["factory:stuck"], &[]);
    runs_allowed(holder, 2);
    let away = MachineId::random();
    configure(holder, |settings| {
        settings.machines.push(Machine {
            id: away,
            name: "machine-away".into(),
            address: "100.64.0.9".into(),
            key: Hex::default(),
        });
    });
    let put = |record: AnyRecord| {
        holder.store.lock().unwrap().apply(&record, away).unwrap();
    };
    holder
        .store
        .lock()
        .unwrap()
        .note_factory_link(away, FACTORY_RESUME_SINCE)
        .unwrap();
    put(AnyRecord::Session(Record {
        owner: away,
        version: 1,
        deleted: false,
        body: a_session(None, Some("conversation-1")),
    }));
    refused(holder, "machine-away: offline").await;
    assert_eq!(free_slots(holder, 2), 2);
    put(AnyRecord::MachineSample(Record {
        owner: away,
        version: 2,
        deleted: false,
        body: MachineSample::fixture(),
    }));
    refused(holder, "machine-away: offline").await;
    assert_eq!(free_slots(holder, 2), 2);
}
