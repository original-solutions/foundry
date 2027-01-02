use std::sync::atomic::{AtomicBool, Ordering};

use super::super::director::{Director, Files};
use super::super::session_job::{Look, SessionHost as _};
use super::*;

type LiveHost = super::super::session_job::LiveHost<Director>;

fn director_start(project: ProjectId) -> crate::sessions::factory::ArbiterStart {
    crate::sessions::factory::ArbiterStart {
        project,
        effort: "high".into(),
    }
}

fn first() -> crate::factory::messages::Message {
    crate::factory::messages::Message {
        line: crate::factory::director::first_message(None),
        body: None,
    }
}

fn sessions_in(daemon: &Daemon, workspace: WorkspaceId) -> Vec<AnyRecord> {
    daemon
            .records()
            .into_iter()
            .filter(|record| {
                matches!(record, AnyRecord::Session(session) if session.body.workspace == workspace)
            })
            .collect()
}

async fn until_ended(host: &LiveHost, session: SessionId) -> Look {
    let mut look = Look::Running;
    for _ in 0..400 {
        look = host.look(session).await;
        if look != Look::Running {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    look
}

#[tokio::test]
async fn the_live_director_host_writes_the_body_into_the_workspaces_worktree() {
    let daemon = Daemon::new("- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "director").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let files = Files {
        head: "a".repeat(40),
        run: "9-1-d1".to_owned(),
        body: "the director's body".to_owned(),
    };

    let prepared = host.prepare(workspace, files).await.unwrap();

    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    assert_eq!(prepared, worktree);
    assert_eq!(
        std::fs::read_to_string(worktree.join(crate::factory::director::BODY_PATH)).unwrap(),
        "the director's body"
    );
}

#[tokio::test]
async fn the_live_director_host_reads_the_first_turns_last_message_once_it_stops() {
    let daemon = Daemon::new(
        "- hook: {event: Stop, last_assistant_message: \"the answer is written\"}\n- wait_input\n",
    )
    .await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "director").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let session = host
        .start(workspace, director_start(project), first(), Arc::default())
        .await
        .unwrap();

    let look = until_ended(&host, session).await;

    assert_eq!(look, Look::Ended("the answer is written".to_owned()));
}

#[tokio::test]
async fn the_live_director_host_says_gone_for_a_session_it_does_not_have() {
    let daemon = Daemon::new("- wait_input\n").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());

    assert_eq!(host.look(SessionId::random()).await, Look::Gone);
}

#[tokio::test]
async fn the_live_director_host_ends_the_workspaces_director_session() {
    let daemon = Daemon::new("- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "director").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let session = host
        .start(workspace, director_start(project), first(), Arc::default())
        .await
        .unwrap();
    assert_eq!(host.look(session).await, Look::Running);

    host.end(workspace).await;

    assert_eq!(daemon.sessions.factory_ends(workspace), 1);
    assert_eq!(until_ended(&host, session).await, Look::Gone);
}

#[tokio::test]
async fn a_live_director_host_start_whose_job_was_stopped_opens_no_session() {
    let daemon = Daemon::new("- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "director").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let stopped = Arc::new(AtomicBool::new(true));

    let started = host
        .start(workspace, director_start(project), first(), stopped)
        .await;

    assert_eq!(started, Err("the director's job was stopped".to_owned()));
    let opened = sessions_in(&daemon, workspace);
    assert!(opened.is_empty(), "{opened:?}");
    assert_eq!(daemon.sessions.factory_ends(workspace), 0);
}

#[tokio::test]
async fn a_live_director_host_start_whose_job_stops_while_it_starts_ends_the_session_it_opened() {
    let daemon = Daemon::new("- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "director").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let stopped = Arc::new(AtomicBool::new(false));
    let flip = {
        let (sessions, stopped) = (daemon.sessions.clone(), stopped.clone());
        tokio::spawn(async move {
            for _ in 0..1_000_000 {
                if !sessions.factory_sessions(project).is_empty() {
                    stopped.store(true, Ordering::SeqCst);
                    return true;
                }
                tokio::task::yield_now().await;
            }
            false
        })
    };

    let started = host
        .start(workspace, director_start(project), first(), stopped)
        .await;

    assert!(flip.await.unwrap(), "the start was never seen in flight");
    assert_eq!(started, Err("the director's job was stopped".to_owned()));
    let opened = sessions_in(&daemon, workspace);
    assert!(!opened.is_empty(), "{opened:?}");
    assert_eq!(daemon.sessions.factory_ends(workspace), 1);
}
