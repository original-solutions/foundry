use foundry_proto::away::{TrailEvent, TrailState};
use foundry_proto::ids::ScheduleId;
use foundry_proto::record::Origin;
use foundry_proto::units::EpochMs;

use super::*;
use crate::sessions::STUCK_AFTER;

const CRASH: &str = "
- sleep_ms: 500
- hook: {event: UserPromptSubmit}
- exit: 3
";

const AT_WORK: &str = "
- sleep_ms: 500
- hook: {event: UserPromptSubmit}
- wait_input
";

async fn start(
    daemon: &Daemon,
    workspace: WorkspaceId,
    origin: Option<Origin>,
) -> (SessionId, TerminalId) {
    let mut body = serde_json::json!({"model": MODEL, "prompt": "Tidy the backlog."});
    if let Some(origin) = origin {
        body["origin"] = serde_json::json!(origin);
        body["limit_minutes"] = 45.into();
        body["on_limit"] = "notify".into();
    }
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(body),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();
    (session, daemon.session_record(session).terminal)
}

async fn archive(daemon: &Daemon, workspace: WorkspaceId, force: bool) {
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(serde_json::json!({"force": force})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(daemon.archived(workspace));
}

async fn close(daemon: &Daemon, terminal: TerminalId) {
    let reply = daemon
        .call("POST", &format!("/api/terminals/{terminal}/close"), None)
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!daemon.running(terminal));
}

async fn until_ended(daemon: &Daemon, session: SessionId) -> SessionState {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let state = daemon.session_record(session).state;
        if state.is_ended() {
            return state;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "session {session} is {state:?}, never ended"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn trail_to_its_end(daemon: &Daemon) -> Vec<TrailEvent> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let trail: Vec<TrailEvent> = daemon
            .store
            .lock()
            .unwrap()
            .schedule_events_since(EpochMs(0))
            .unwrap()
            .into_iter()
            .map(|event| event.body.event)
            .collect();
        if trail
            .iter()
            .any(|event| matches!(event, TrailEvent::Ended { .. }))
        {
            return trail;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the trail has no end: {trail:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn scheduled() -> Origin {
    Origin::Scheduled {
        schedule: ScheduleId(uuid::Uuid::from_u128(7)),
        slot: EpochMs(1_766_400_000_000),
    }
}

async fn assert_trail_ends_cleanly(daemon: &Daemon) {
    let trail = trail_to_its_end(daemon).await;
    assert!(
        !trail.iter().any(|event| matches!(
            event,
            TrailEvent::State {
                to: TrailState::Failed,
                ..
            }
        )),
        "{trail:?}"
    );
    let codes: Vec<Option<i32>> = trail
        .iter()
        .filter_map(|event| match event {
            TrailEvent::Ended { code, .. } => Some(*code),
            _ => None,
        })
        .collect();
    assert_eq!(codes, [Some(0)], "{trail:?}");
}

async fn until_stuck(daemon: &Daemon, session: SessionId) {
    daemon.until_session(session, SessionState::Working).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    tokio::time::pause();
    tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
    let deadline = std::time::Instant::now() + WAIT;
    while daemon.session_record(session).state != SessionState::Stuck {
        assert!(
            std::time::Instant::now() < deadline,
            "session {session} never got stuck"
        );
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(1));
    }
    tokio::time::resume();
}

#[tokio::test]
async fn an_archive_ends_an_idle_scheduled_session_as_finished_and_its_trail_never_failed() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "nightly").await;
    let (session, terminal) = start(&daemon, workspace, Some(scheduled())).await;
    daemon.until_session(session, SessionState::Idle).await;

    archive(&daemon, workspace, false).await;

    assert!(!daemon.running(terminal));
    assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
    assert_trail_ends_cleanly(&daemon).await;
}

#[tokio::test]
async fn a_close_of_an_idle_manual_sessions_terminal_ends_it_as_finished() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "mine").await;
    let (session, terminal) = start(&daemon, workspace, None).await;
    daemon.until_session(session, SessionState::Idle).await;

    close(&daemon, terminal).await;

    assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
}

#[tokio::test]
async fn a_close_of_a_working_manual_sessions_terminal_ends_it_as_finished() {
    let daemon = Daemon::new(AT_WORK).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "mine").await;
    let (session, terminal) = start(&daemon, workspace, None).await;
    daemon.until_session(session, SessionState::Working).await;

    close(&daemon, terminal).await;

    assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
}

#[tokio::test]
async fn an_archive_ends_a_working_scheduled_session_as_finished_and_its_trail_never_failed() {
    let daemon = Daemon::new(AT_WORK).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "nightly").await;
    let (session, terminal) = start(&daemon, workspace, Some(scheduled())).await;
    daemon.until_session(session, SessionState::Working).await;

    archive(&daemon, workspace, false).await;

    assert!(!daemon.running(terminal));
    assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
    assert_trail_ends_cleanly(&daemon).await;
}

#[tokio::test]
async fn an_archive_ends_a_stuck_session_as_finished() {
    let daemon = Daemon::new(AT_WORK).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "mine").await;
    let (session, _) = start(&daemon, workspace, None).await;
    until_stuck(&daemon, session).await;

    archive(&daemon, workspace, false).await;

    assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
}

#[tokio::test]
async fn an_archive_ends_every_live_session_of_its_workspace_as_finished_and_no_other() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "mine").await;
    let elsewhere = daemon.create_workspace(project, "other").await;
    let (first, _) = start(&daemon, workspace, None).await;
    let (second, _) = start(&daemon, workspace, None).await;
    let (other, other_terminal) = start(&daemon, elsewhere, None).await;
    for session in [first, second, other] {
        daemon.until_session(session, SessionState::Idle).await;
    }

    archive(&daemon, workspace, false).await;

    assert_eq!(until_ended(&daemon, first).await, SessionState::Finished);
    assert_eq!(until_ended(&daemon, second).await, SessionState::Finished);
    assert!(daemon.running(other_terminal));
    assert_eq!(daemon.session_record(other).state, SessionState::Idle);
}

#[tokio::test]
async fn a_factory_session_whose_terminal_is_closed_over_the_api_still_fails() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let session = daemon.start_factory(project, workspace).await;
    let idle = daemon.until_session(session, SessionState::Idle).await;

    close(&daemon, idle.terminal).await;

    assert_eq!(until_ended(&daemon, session).await, SessionState::Failed);
}

#[tokio::test]
async fn a_factory_session_archived_out_from_under_the_factory_still_fails() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let session = daemon.start_factory(project, workspace).await;
    daemon.until_session(session, SessionState::Idle).await;

    archive(&daemon, workspace, true).await;

    assert_eq!(until_ended(&daemon, session).await, SessionState::Failed);
}

#[tokio::test]
async fn a_session_whose_agent_crashed_stays_failed_when_its_workspace_is_archived() {
    let daemon = Daemon::new(CRASH).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "mine").await;
    let (session, _) = start(&daemon, workspace, None).await;
    assert_eq!(until_ended(&daemon, session).await, SessionState::Failed);

    archive(&daemon, workspace, false).await;

    assert_eq!(daemon.session_record(session).state, SessionState::Failed);
}
