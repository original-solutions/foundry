use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus};
use foundry_proto::ids::ProjectId;
use serde_json::{Value, json};

use super::at_limit_from_its_hooks::{held, served};
use super::codex_accounts::{codex, held_codex, on_codex, refusal, runs_on};
use super::codex_hooks::{
    INTERRUPT, MODEL_REQUEST_ENDED, PROMPT, STOP, answer, files_holding, payload, post, with,
};
use super::codex_sessions::SCRIPT;
use super::*;
use crate::sessions::brief::StepKind;
use crate::sessions::factory::{Mark, MarkKind, MarkOwner, Seat};
use crate::sessions::turns::TurnText;
use crate::test_log::Logged;

const BAD_KEY: &str = "unexpected status 401 Unauthorized: Incorrect API key provided., url: http://127.0.0.1:9/v1/responses";
const TOO_LONG: &str = "Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.";
const LOST: &str = "Connection failed: error sending request";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Runs {
    Seat,
    Build,
    Manual,
}

fn mark(f: &Fixture, id: SessionId, runs: Runs) {
    let kind = match runs {
        Runs::Manual => return,
        Runs::Seat => None,
        Runs::Build => Some(MarkKind::Build),
    };
    let mut factory = lock(&f.sessions.inner.factory);
    factory.marks.insert(
        id,
        Mark {
            owner: MarkOwner::Project(ProjectId::random()),
            kind,
        },
    );
    if runs == Runs::Seat {
        let seat = Seat::new(f.worktree.path().to_owned());
        factory.seats.insert(id, seat);
    }
}

async fn on_a_key(runs: Runs, status: AccountStatus) -> (Fixture, SessionId, AccountRecord) {
    on_an_account(AccountKind::ApiKey, runs, status).await
}

async fn on_an_account(
    kind: AccountKind,
    runs: Runs,
    status: AccountStatus,
) -> (Fixture, SessionId, AccountRecord) {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, None);
    served(&mut f).await;
    let key = codex(&f, "Work key", kind, status);
    let choice = StartChoice {
        try_again: true,
        ..on_codex(Some(&key))
    };
    let id = runs_on(&f, choice, &key).await;
    f.until_state(id, SessionState::Idle).await;
    mark(&f, id, runs);
    (f, id, key)
}

fn failed(error: &str) -> Value {
    let mut failed = with(MODEL_REQUEST_ENDED, "status", json!("failed"));
    failed["error"] = json!(error);
    failed["response_id"] = Value::Null;
    failed["token_usage"] = Value::Null;
    failed
}

fn lost(attempt: u64) -> Value {
    let mut lost = failed(LOST);
    lost["attempt_number"] = json!(attempt);
    lost
}

fn compaction_failed(error: &str) -> Value {
    let mut failed = failed(error);
    failed["kind"] = json!("foreground_compaction");
    failed
}

fn turns(f: &Fixture, id: SessionId) -> Option<(u64, u64)> {
    let turn = f.store.lock().unwrap().session_turn(id).unwrap();
    turn.map(|held| (held.turn, held.prompts))
}

async fn turn(f: &Fixture, id: SessionId, turn: u64) -> TurnText {
    f.sessions.turn_text(id, turn).await.unwrap()
}

fn failed_turn(api_error: &str) -> TurnText {
    TurnText {
        message: String::new(),
        question: None,
        api_error: Some(api_error.to_owned()),
    }
}

#[tokio::test]
async fn a_failed_request_of_a_seat_or_a_build_is_its_failed_turn_and_no_later_stop_or_interrupt_writes_it_again()
 {
    for runs in [Runs::Seat, Runs::Build] {
        let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
        assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);

        assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Idle);

        let written = failed_turn("authentication_failed");
        assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?}");
        assert_eq!(turn(&f, id, 1).await, written);
        assert_eq!(held(&f, &key).status, AccountStatus::Failed);

        for late in [payload(STOP), payload(INTERRUPT), lost(2)] {
            assert_eq!(post(&f, id, &late).await, SessionState::Idle);
            assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?} {late}");
            assert_eq!(turn(&f, id, 1).await, written);
            assert_eq!(held(&f, &key).status, AccountStatus::Failed);
        }

        assert_eq!(post(&f, id, &payload(PROMPT)).await, SessionState::Working);
        let done = with(STOP, "last_assistant_message", json!("All done."));
        assert_eq!(post(&f, id, &done).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((2, 2)), "{runs:?}");
        let completed = turn(&f, id, 2).await;
        assert_eq!(completed.message, "All done.");
        assert_eq!(completed.api_error, None);
        assert_eq!(held(&f, &key).status, AccountStatus::Ready);
    }
}

#[tokio::test]
async fn a_later_turn_whose_prompt_never_arrived_is_written_and_settles_its_account() {
    const LATER: &str = "01a29fb0-0000-7000-8000-000000000001";
    let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    post(&f, id, &failed(BAD_KEY)).await;

    let mut done = with(STOP, "last_assistant_message", json!("All done."));
    done["turn_id"] = json!(LATER);
    assert_eq!(post(&f, id, &done).await, SessionState::Idle);

    assert_eq!(turns(&f, id), Some((2, 1)));
    let completed = turn(&f, id, 2).await;
    assert_eq!(completed.message, "All done.");
    assert_eq!(completed.api_error, None);
    assert_eq!(held(&f, &key).status, AccountStatus::Ready);

    post(&f, id, &payload(PROMPT)).await;
    post(&f, id, &lost(1)).await;
    let mut refused = failed(BAD_KEY);
    refused["turn_id"] = json!(LATER);
    for _ in 0..2 {
        assert_eq!(post(&f, id, &refused).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((4, 2)));
    }
    assert_eq!(turn(&f, id, 4).await, failed_turn("authentication_failed"));
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);
}

#[tokio::test]
async fn a_later_end_of_a_failed_turn_leaves_the_brief_and_the_trail_alone() {
    for runs in [Runs::Seat, Runs::Build] {
        let (f, id, _) = on_a_key(runs, AccountStatus::Ready).await;
        let noted = || {
            (
                f.sessions.briefs()[&id].clone(),
                f.sessions.trail(id).unwrap(),
            )
        };
        let kinds = || noted().1.iter().map(|step| step.kind).collect::<Vec<_>>();
        post(&f, id, &payload(PROMPT)).await;
        post(&f, id, &failed(BAD_KEY)).await;
        let at_its_failure = noted();
        assert_eq!(kinds(), [StepKind::Prompt, StepKind::Done], "{runs:?}");

        let late = with(STOP, "last_assistant_message", json!("Too late."));
        for end in [late, lost(2), payload(INTERRUPT)] {
            post(&f, id, &end).await;
            assert_eq!(noted(), at_its_failure, "{runs:?} {end}");
        }

        post(&f, id, &payload(PROMPT)).await;
        let done = with(STOP, "last_assistant_message", json!("All done."));
        post(&f, id, &done).await;
        assert_eq!(noted().0.said.as_deref(), Some("All done."));
        let twice = [StepKind::Prompt, StepKind::Done].repeat(2);
        assert_eq!(kinds(), twice, "{runs:?}");
    }
}

#[tokio::test]
async fn a_stop_is_refused_while_it_cannot_be_told_whether_its_turn_failed() {
    let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    post(&f, id, &failed(BAD_KEY)).await;
    let kept = factory::folder(&f.sessions.inner.dir, id).join("counts");
    let aside = kept.with_extension("aside");
    std::fs::rename(&kept, &aside).unwrap();
    std::os::unix::fs::symlink(&kept, &kept).unwrap();
    let trail = f.sessions.trail(id);

    let (status, _) = answer(&f, id, &payload(STOP)).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(f.sessions.trail(id), trail);
    assert_eq!(turns(&f, id), Some((1, 1)));
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);

    std::fs::rename(&aside, &kept).unwrap();
    assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
    assert_eq!(turns(&f, id), Some((1, 1)));
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);
}

#[tokio::test]
async fn a_failed_turn_whose_counts_cannot_be_kept_is_not_counted_and_its_account_is_failed() {
    let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    let blocked = factory::folder(&f.sessions.inner.dir, id).join("counts.new");
    std::fs::create_dir(&blocked).unwrap();

    let (status, _) = answer(&f, id, &failed(BAD_KEY)).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(f.state(id), Some(SessionState::Working));
    assert_eq!(turns(&f, id), Some((0, 1)));
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);

    std::fs::remove_dir(&blocked).unwrap();
    assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Idle);
    assert_eq!(turns(&f, id), Some((1, 1)));
    assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);
}

#[tokio::test]
async fn a_failed_turn_whose_account_the_store_never_takes_is_kept_and_answered_500() {
    let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Ready).await;
    let director = Mark {
        owner: MarkOwner::Director,
        kind: None,
    };
    lock(&f.sessions.inner.factory).marks.insert(id, director);
    post(&f, id, &payload(PROMPT)).await;
    f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);

    let (status, _) = answer(&f, id, &failed(BAD_KEY)).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(f.state(id), Some(SessionState::Idle));
    assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
    assert_eq!(held(&f, &key).status, AccountStatus::Ready);
}

#[tokio::test]
async fn a_failed_turn_counted_only_on_disk_at_a_restart_is_still_known_as_failed() {
    let (mut f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    let refused = failed(BAD_KEY);
    f.store.lock().unwrap().fail(Op::ApplyFactory, usize::MAX);

    let (status, _) = answer(&f, id, &refused).await;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(turns(&f, id), Some((0, 1)));
    let counts = factory::folder(&f.sessions.inner.dir, id).join("counts");
    let its_id = refused["turn_id"].as_str().unwrap();
    let kept = std::fs::read_to_string(counts).unwrap();
    assert_eq!(kept, format!("1 1 0\n{its_id}"));

    f.store.lock().unwrap().fail(Op::ApplyFactory, 0);
    held_codex(&mut f, None);
    f.sessions.adopt().await;
    served(&mut f).await;
    mark(&f, id, Runs::Build);

    let late = with(STOP, "last_assistant_message", json!("Too late."));
    assert_eq!(post(&f, id, &late).await, SessionState::Idle);
    assert_eq!(turns(&f, id), Some((1, 1)));
    assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
}

#[tokio::test]
async fn a_stop_posted_while_its_turns_failure_is_still_being_written_waits_for_it() {
    let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    let live = f.sessions.inner.live(id).unwrap();
    let held_open = live.body.lock().await;
    let refused = failed(BAD_KEY);
    let late = with(STOP, "last_assistant_message", json!("Too late."));

    let ((first, _), (second, _), ()) =
        tokio::join!(answer(&f, id, &refused), answer(&f, id, &late), async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(turns(&f, id), Some((0, 1)));
            drop(held_open);
        });

    let no_content = StatusCode::NO_CONTENT;
    assert_eq!((first, second), (no_content, no_content));
    assert_eq!(f.state(id), Some(SessionState::Idle));
    assert_eq!(turns(&f, id), Some((1, 1)));
    assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);
    let trail = f.sessions.trail(id).unwrap();
    let kinds: Vec<_> = trail.iter().map(|step| step.kind).collect();
    assert_eq!(kinds, [StepKind::Prompt, StepKind::Done]);
    assert!(!format!("{trail:?}").contains("Too late."), "{trail:?}");
    assert_ne!(f.sessions.briefs()[&id].said.as_deref(), Some("Too late."));
}

#[tokio::test]
async fn a_stop_after_a_restart_does_not_write_a_failed_turn_again() {
    let (mut f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Idle);

    held_codex(&mut f, None);
    f.sessions.adopt().await;
    served(&mut f).await;
    assert_eq!(f.state(id), Some(SessionState::Idle));
    mark(&f, id, Runs::Build);

    assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
    assert_eq!(turns(&f, id), Some((1, 1)));
    assert_eq!(turn(&f, id, 1).await, failed_turn("authentication_failed"));
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);

    post(&f, id, &payload(PROMPT)).await;
    assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
    assert_eq!(turns(&f, id), Some((2, 2)));
    assert_eq!(held(&f, &key).status, AccountStatus::Ready);
}

#[tokio::test]
async fn a_failed_request_of_another_thread_or_kind_changes_nothing_and_the_stop_after_it_completes_the_turn()
 {
    let mut elsewhere = failed(BAD_KEY);
    elsewhere["thread_id"] = json!("01a29fb0-0000-7000-8000-000000000000");
    let mut other_kind = failed(BAD_KEY);
    other_kind["kind"] = json!("compaction");
    for runs in [Runs::Seat, Runs::Build] {
        let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
        for (n, other) in [&elsewhere, &other_kind].into_iter().enumerate() {
            let n = u64::try_from(n).unwrap();
            post(&f, id, &payload(PROMPT)).await;
            let before = f.record(id).unwrap().body;

            assert_eq!(post(&f, id, other).await, SessionState::Working);

            assert_eq!(f.record(id).unwrap().body, before);
            assert_eq!(turns(&f, id), Some((n, n + 1)), "{runs:?} {other}");
            assert_eq!(held(&f, &key).status, AccountStatus::Ready);

            assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
            assert_eq!(turns(&f, id), Some((n + 1, n + 1)));
            assert_eq!(turn(&f, id, n + 1).await.api_error, None);
        }
    }
}

#[tokio::test]
async fn a_completed_turn_leaves_the_next_stop_to_write_a_turn_with_no_prompt_between() {
    let (f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;

    for (n, said) in [(1, "One."), (2, "Two.")] {
        let done = with(STOP, "last_assistant_message", json!(said));
        assert_eq!(post(&f, id, &done).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((n, 1)));
        assert_eq!(turn(&f, id, n).await.message, said);
    }
}

#[tokio::test]
async fn a_failed_attempt_in_a_manual_session_changes_nothing_and_its_retry_completes_the_turn() {
    let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Failed).await;
    post(&f, id, &payload(PROMPT)).await;
    let before = f.record(id).unwrap().body;

    assert_eq!(post(&f, id, &failed(LOST)).await, SessionState::Working);
    assert_eq!(f.record(id).unwrap().body, before);
    assert_eq!(turns(&f, id), None);
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);

    let retried = payload(MODEL_REQUEST_ENDED);
    assert_eq!(post(&f, id, &retried).await, SessionState::Working);
    assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
    assert_eq!(held(&f, &key).status, AccountStatus::Ready);
}

#[tokio::test]
async fn a_failed_request_then_an_interrupt_or_a_new_prompt_and_a_stop_is_idle_with_no_error() {
    const ERROR: &str = "authentication_failed";
    for ends in [vec![INTERRUPT], vec![PROMPT, STOP]] {
        let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        assert_eq!(post(&f, id, &failed(BAD_KEY)).await, SessionState::Working);

        for hook in &ends {
            post(&f, id, &payload(hook)).await;
        }

        assert_eq!(f.state(id), Some(SessionState::Idle), "{ends:?}");
        assert_eq!(files_holding(f.data.path(), ERROR), Vec::<PathBuf>::new());
        assert_eq!(held(&f, &key).status, AccountStatus::Ready, "{ends:?}");
    }

    let (f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    post(&f, id, &failed(BAD_KEY)).await;
    assert_ne!(files_holding(f.data.path(), ERROR), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn an_interrupt_straight_after_a_failed_request_of_a_seat_or_a_build_is_idle_and_adds_no_error()
 {
    for runs in [Runs::Seat, Runs::Build] {
        let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;
        post(&f, id, &lost(1)).await;

        assert_eq!(post(&f, id, &payload(INTERRUPT)).await, SessionState::Idle);

        assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?}");
        assert_eq!(turn(&f, id, 1).await, failed_turn("server_error"));
        assert_eq!(held(&f, &key).status, AccountStatus::Ready);

        post(&f, id, &payload(PROMPT)).await;
        assert_eq!(post(&f, id, &payload(STOP)).await, SessionState::Idle);
        assert_eq!(turns(&f, id), Some((2, 2)), "{runs:?}");
        assert_eq!(turn(&f, id, 2).await.api_error, None);
    }
}

#[tokio::test]
async fn each_failure_is_written_with_its_api_error_and_marks_its_account_as_its_row_says() {
    const SHAPE: &str = "Payment is required., url: http://127.0.0.1:9/v1/responses";
    let payment = format!("unexpected status 402 Payment Required: {SHAPE}");
    let rows = [
        (BAD_KEY, "authentication_failed", true),
        (payment.as_str(), "billing_error", true),
        (
            "Quota exceeded. Check your plan and billing details.",
            "billing_error",
            true,
        ),
        (
            "exceeded retry limit, last status: 429 Too Many Requests",
            "server_error",
            false,
        ),
        (LOST, "server_error", false),
        (
            "stream disconnected before completion: idle timeout waiting for SSE",
            "server_error",
            false,
        ),
        (
            "We\u{2019}re currently experiencing high demand, which may cause temporary errors.",
            "server_error",
            false,
        ),
        (TOO_LONG, "unknown", false),
    ];
    for at_start in [AccountStatus::Ready, AccountStatus::Failed] {
        let (f, id, key) = on_a_key(Runs::Build, at_start).await;
        for (n, (error, api_error, refused)) in (1..).zip(rows) {
            if at_start == AccountStatus::Failed && refused {
                continue;
            }
            let before = held(&f, &key);
            post(&f, id, &payload(PROMPT)).await;

            assert_eq!(post(&f, id, &failed(error)).await, SessionState::Idle);

            let (newest, _) = turns(&f, id).unwrap();
            assert_eq!(turn(&f, id, newest).await, failed_turn(api_error), "{n}");
            if refused {
                assert_eq!(held(&f, &key).status, AccountStatus::Failed, "{error}");
                post(&f, id, &payload(PROMPT)).await;
                post(&f, id, &payload(STOP)).await;
                assert_eq!(held(&f, &key).status, AccountStatus::Ready, "{error}");
            } else {
                assert_eq!(held(&f, &key), before, "{error}");
            }
        }
    }
}

#[tokio::test]
async fn a_refused_turn_fails_an_endpoint_too_and_no_new_start_takes_a_failed_account() {
    let (f, id, key) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    let own = codex(&f, "Own", AccountKind::Endpoint, AccountStatus::Ready);
    let other = runs_on(&f, on_codex(Some(&own)), &own).await;
    f.until_state(other, SessionState::Idle).await;
    mark(&f, other, Runs::Seat);

    for (session, record) in [(id, &key), (other, &own)] {
        post(&f, session, &payload(PROMPT)).await;
        post(&f, session, &failed(BAD_KEY)).await;

        assert_eq!(held(&f, record).status, AccountStatus::Failed);
        let (reason, _) = refusal(&f, on_codex(Some(record))).await;
        assert_eq!(reason, "account_turn_failed");
    }
}

#[tokio::test]
async fn the_vendors_message_is_kept_nowhere() {
    const MARKER: &str = "sk-part-marker-2244";
    let logged = Logged::everywhere();
    let (f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
    let errors = [
        format!("unexpected status 401 Unauthorized: Incorrect API key provided: {MARKER}."),
        format!("exceeded retry limit, last status: 429 {MARKER}"),
        MARKER.to_owned(),
    ];
    for error in errors {
        post(&f, id, &payload(PROMPT)).await;
        assert_eq!(post(&f, id, &failed(&error)).await, SessionState::Idle);
    }

    assert_eq!(turns(&f, id), Some((3, 3)));
    let kept = [
        format!("{:?}", f.record(id).unwrap()),
        format!("{:?}", f.sessions.briefs()),
        format!("{:?}", f.sessions.trail(id).unwrap()),
        logged.text(),
    ];
    for text in kept {
        assert!(!text.is_empty() && !text.contains(MARKER), "{text}");
    }
    assert_eq!(files_holding(f.data.path(), MARKER), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn the_first_attempt_on_a_dead_connection_is_the_failed_turn_and_the_second_adds_none() {
    for runs in [Runs::Seat, Runs::Build] {
        let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
        let account = held(&f, &key);
        post(&f, id, &payload(PROMPT)).await;

        for attempt in [1, 2] {
            let state = post(&f, id, &lost(attempt)).await;
            assert_eq!(state, SessionState::Idle, "{runs:?} {attempt}");
            assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?} {attempt}");
            assert_eq!(turn(&f, id, 1).await, failed_turn("server_error"));
            assert_eq!(held(&f, &key), account, "{runs:?} {attempt}");
        }
    }
}

#[tokio::test]
async fn a_failed_compaction_in_the_foreground_is_the_failed_turn_with_no_stop() {
    for runs in [Runs::Seat, Runs::Build] {
        let (f, id, key) = on_a_key(runs, AccountStatus::Ready).await;
        post(&f, id, &payload(PROMPT)).await;

        let refused = compaction_failed(BAD_KEY);
        assert_eq!(post(&f, id, &refused).await, SessionState::Idle, "{runs:?}");

        assert_eq!(turns(&f, id), Some((1, 1)), "{runs:?}");
        let written = failed_turn("authentication_failed");
        assert_eq!(turn(&f, id, 1).await, written, "{runs:?}");
        assert_eq!(held(&f, &key).status, AccountStatus::Failed, "{runs:?}");
    }
}

#[tokio::test]
async fn a_manual_session_does_not_change_on_a_dead_connection_or_a_failed_compaction() {
    let (f, id, key) = on_a_key(Runs::Manual, AccountStatus::Ready).await;
    post(&f, id, &payload(PROMPT)).await;
    let before = f.record(id).unwrap().body;
    let account = held(&f, &key);

    for failure in (1..=8).map(lost).chain([compaction_failed(BAD_KEY)]) {
        let state = post(&f, id, &failure).await;
        assert_eq!(state, SessionState::Working, "{failure}");
        assert_eq!(f.record(id).unwrap().body, before, "{failure}");
        assert_eq!(turns(&f, id), None, "{failure}");
        assert_eq!(held(&f, &key), account, "{failure}");
    }
}

mod readable_steps {
    use super::*;
    use crate::sessions::brief::StepOutcome;

    #[tokio::test]
    async fn a_failed_request_marks_the_end_of_its_turn_and_not_of_the_next() {
        let (f, id, _) = on_a_key(Runs::Build, AccountStatus::Ready).await;
        let mut next_end = payload(STOP);
        next_end["turn_id"] = json!("01a29fb0-0000-7000-8000-000000000002");
        for hook in [payload(PROMPT), failed(BAD_KEY), payload(PROMPT), next_end] {
            post(&f, id, &hook).await;
        }

        let steps = f.sessions.trail(id).unwrap();
        let ends: Vec<_> = steps
            .iter()
            .filter(|step| step.kind == StepKind::Done)
            .collect();
        assert_eq!(ends.len(), 2, "{ends:?}");
        assert_eq!(ends[0].outcome, Some(StepOutcome::Failed));
        assert_eq!(ends[0].said, None);
        assert_eq!(ends[1].outcome, None);
        assert!(ends[1].said.is_some());
    }
}

mod on_a_plan {
    use super::*;

    const AT_THE_PLANS_LIMIT: &str =
        "You've hit your usage limit. Upgrade to Pro, or try again at 5:04 PM.";
    const A_LIMIT_OF_A_MINUTE: &str = "unexpected status 429 Too Many Requests: usage limit of 60 requests per minute reached, try again in 20 seconds";

    async fn plan(runs: Runs, status: AccountStatus) -> (Fixture, SessionId, AccountRecord) {
        on_an_account(AccountKind::Subscription, runs, status).await
    }

    #[tokio::test]
    async fn a_refused_or_used_up_plan_is_failed_until_a_turn_completes() {
        for runs in [Runs::Seat, Runs::Build] {
            for (error, api_error) in [
                (BAD_KEY, "authentication_failed"),
                (AT_THE_PLANS_LIMIT, "billing_error"),
            ] {
                let (f, id, plan) = plan(runs, AccountStatus::Ready).await;
                post(&f, id, &payload(PROMPT)).await;
                assert_eq!(post(&f, id, &failed(error)).await, SessionState::Idle);
                assert_eq!(turn(&f, id, 1).await, failed_turn(api_error), "{runs:?}");
                assert_eq!(held(&f, &plan).status, AccountStatus::Failed, "{error}");

                post(&f, id, &payload(PROMPT)).await;
                post(&f, id, &payload(STOP)).await;
                assert_eq!(held(&f, &plan).status, AccountStatus::Ready, "{error}");
            }
        }
    }

    #[tokio::test]
    async fn a_usage_limit_is_still_read_only_on_a_plan_in_a_build_taken_up_after_a_restart() {
        for (kind, error, api_error, status) in [
            (
                AccountKind::Subscription,
                AT_THE_PLANS_LIMIT,
                "billing_error",
                AccountStatus::Failed,
            ),
            (
                AccountKind::ApiKey,
                A_LIMIT_OF_A_MINUTE,
                "server_error",
                AccountStatus::Ready,
            ),
        ] {
            let (mut f, id, account) = on_an_account(kind, Runs::Build, AccountStatus::Ready).await;
            held_codex(&mut f, None);
            f.sessions.adopt().await;
            served(&mut f).await;
            mark(&f, id, Runs::Build);

            post(&f, id, &payload(PROMPT)).await;
            assert_eq!(post(&f, id, &failed(error)).await, SessionState::Idle);

            assert_eq!(turn(&f, id, 1).await, failed_turn(api_error), "{kind:?}");
            assert_eq!(held(&f, &account).status, status, "{kind:?}");
        }
    }

    #[tokio::test]
    async fn a_vendors_usage_limit_of_a_minute_does_not_fail_a_key_or_an_endpoint() {
        for kind in [AccountKind::ApiKey, AccountKind::Endpoint] {
            let (f, id, key) = on_an_account(kind, Runs::Build, AccountStatus::Ready).await;
            post(&f, id, &payload(PROMPT)).await;
            post(&f, id, &failed(A_LIMIT_OF_A_MINUTE)).await;

            assert_eq!(
                turn(&f, id, 1).await,
                failed_turn("server_error"),
                "{kind:?}"
            );
            assert_eq!(held(&f, &key).status, AccountStatus::Ready, "{kind:?}");
        }
    }

    #[tokio::test]
    async fn a_failed_plan_refuses_a_person_until_a_turn_they_start_by_trying_again_completes() {
        let (f, id, plan) = plan(Runs::Manual, AccountStatus::Failed).await;
        assert_eq!(held(&f, &plan).status, AccountStatus::Failed);
        let (reason, said) = refusal(&f, on_codex(Some(&plan))).await;
        assert_eq!(reason, "account_turn_failed");
        assert!(said.contains("Try again"), "{said}");

        post(&f, id, &payload(PROMPT)).await;
        assert_eq!(held(&f, &plan).status, AccountStatus::Failed);
        post(&f, id, &payload(STOP)).await;
        assert_eq!(held(&f, &plan).status, AccountStatus::Ready);
    }
}
