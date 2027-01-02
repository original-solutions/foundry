use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

#[tokio::test]
async fn the_live_review_host_opens_a_read_only_session_with_no_project_settings() {
    use super::super::review_round::{LiveHost, RoundHost as _};
    let daemon = Daemon::new("- print_args\n- hook: {event: Stop}\n- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "gate").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let start = crate::sessions::factory::GateStart {
        project,
        model: MODEL.into(),
        effort: "high".into(),
        run: None,
    };
    let first = crate::factory::messages::review_session_first(".factory/review-out/report.md");
    let session = host
        .start(
            workspace,
            start,
            "rawphp/softfac".to_owned(),
            first,
            Arc::default(),
        )
        .await
        .unwrap();
    let terminal = daemon
        .until_session(session, SessionState::Idle)
        .await
        .terminal;
    let screen = daemon.terminals.tail(terminal, 1 << 16).await.unwrap();
    let args: Vec<&str> = screen
        .lines()
        .filter_map(|line| line.trim_end().strip_prefix("ARG="))
        .collect();
    let after = |flag: &str| {
        args.iter()
            .position(|a| *a == flag)
            .map(|at| args.get(at + 1).copied().unwrap_or_default())
    };
    assert_eq!(after("--setting-sources"), Some(""), "{args:?}");
    assert_eq!(after("--tools"), Some("Read"), "{args:?}");

    let review = crate::workspaces::ReviewSetup {
        head: "0123456789abcdef0123456789abcdef01234567".into(),
        token: TOKEN.into(),
        ..Default::default()
    };
    assert_eq!(
        host.prepare(workspace, review).await,
        Err(super::super::review_round::Unprepared::NotReady(
            "it has no review-gate checkout".into()
        ))
    );
}

#[tokio::test]
async fn a_live_review_host_start_whose_round_was_stopped_opens_no_session() {
    use super::super::review_round::{LiveHost, RoundHost as _};
    let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "gate").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let start = crate::sessions::factory::GateStart {
        project,
        model: MODEL.into(),
        effort: "high".into(),
        run: None,
    };
    let first = crate::factory::messages::review_session_first(".factory/review-out/report.md");
    let stopped = Arc::new(AtomicBool::new(false));
    stopped.store(true, Ordering::SeqCst);
    let started = host
        .start(
            workspace,
            start,
            "rawphp/softfac".to_owned(),
            first,
            stopped,
        )
        .await;
    assert_eq!(started, Err("the round was stopped".to_owned()));
    let opened: Vec<AnyRecord> = daemon
            .records()
            .into_iter()
            .filter(|record| {
                matches!(record, AnyRecord::Session(session) if session.body.workspace == workspace)
            })
            .collect();
    assert!(opened.is_empty(), "{opened:?}");
    assert_eq!(daemon.sessions.factory_ends(workspace), 0);
}

#[tokio::test]
async fn a_live_review_host_start_whose_round_stops_while_it_starts_ends_the_session_it_opened() {
    use super::super::review_round::{LiveHost, RoundHost as _};
    let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "gate").await;
    let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
    let start = crate::sessions::factory::GateStart {
        project,
        model: MODEL.into(),
        effort: "high".into(),
        run: None,
    };
    let first = crate::factory::messages::review_session_first(".factory/review-out/report.md");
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
        .start(
            workspace,
            start,
            "rawphp/softfac".to_owned(),
            first,
            stopped,
        )
        .await;
    assert!(flip.await.unwrap(), "the start was never seen in flight");
    assert_eq!(started, Err("the round was stopped".to_owned()));
    let opened: Vec<AnyRecord> = daemon
            .records()
            .into_iter()
            .filter(|record| {
                matches!(record, AnyRecord::Session(session) if session.body.workspace == workspace)
            })
            .collect();
    assert!(!opened.is_empty(), "{opened:?}");
    assert_eq!(daemon.sessions.factory_ends(workspace), 1);
}

#[tokio::test]
async fn a_live_review_round_whose_workspace_is_unknown_says_the_fixed_sentence_only() {
    use super::super::review_round::{LiveHost, RoundHost as _, Rounds, Unprepared};
    let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
    let project = daemon.project();
    let unknown = WorkspaceId::random();
    let head = "0123456789abcdef0123456789abcdef01234567";
    let review = crate::workspaces::ReviewSetup {
        head: head.into(),
        token: TOKEN.into(),
        k: 2,
        ..Default::default()
    };
    let host = Arc::new(LiveHost::new(
        daemon.workspaces.clone(),
        daemon.sessions.clone(),
    ));
    let Err(Unprepared::Failed(error)) = host.prepare(unknown, review.clone()).await else {
        panic!("an unknown workspace is not a failed prepare");
    };
    assert!(!error.is_empty());
    let rounds = Rounds::new(host);
    rounds.begin(
        unknown,
        crate::factory::worker::ReviewStart {
            project,
            model: MODEL.into(),
            effort: "high".into(),
            review,
        },
    );
    let mut read = rounds.read(unknown, head);
    for _ in 0..200 {
        if read.state != crate::factory::worker::ReviewState::Running {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        read = rounds.read(unknown, head);
    }
    assert_eq!(read.state, crate::factory::worker::ReviewState::Lost);
    let why = read.why.unwrap();
    assert_eq!(why, "the review request could not be written");
    assert!(!why.contains(&error), "{why}");
    assert!(!why.contains(&unknown.to_string()), "{why}");
    assert!(
        !why.contains(&daemon.data.path().display().to_string()),
        "{why}"
    );
}
