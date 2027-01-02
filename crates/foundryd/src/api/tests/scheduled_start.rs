use foundry_proto::away::TrailEvent;
use foundry_proto::ids::ScheduleId;
use foundry_proto::record::Origin;
use foundry_proto::settings::OnLimit;
use foundry_proto::units::EpochMs;

use super::*;

#[tokio::test]
async fn a_start_with_an_origin_a_limit_and_an_action_stores_its_origin_on_the_session_record() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "nightly").await;
    let origin = Origin::Scheduled {
        schedule: ScheduleId(uuid::Uuid::from_u128(7)),
        slot: EpochMs(1_766_400_000_000),
    };
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({
                "model": MODEL,
                "prompt": "Tidy the backlog.",
                "origin": origin,
                "limit_minutes": 45,
                "on_limit": "notify",
            })),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();
    assert_eq!(session_record(&daemon, session).body.origin, Some(origin));
}

#[tokio::test]
async fn a_scheduled_want_placed_on_this_machine_starts_its_session_with_its_origin_and_limit() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 4, 1.0);
    daemon.sample(daemon.me, 0, 0.1);
    let origin = Origin::Scheduled {
        schedule: ScheduleId(uuid::Uuid::from_u128(7)),
        slot: EpochMs(1_766_400_000_000),
    };
    daemon.placements.wait(
        crate::placement::Want {
            project,
            base: "main".into(),
            name: "nightly".into(),
            model: MODEL.into(),
            prompt: Some("Tidy the backlog.".into()),
            effort: None,
            origin: Some(origin),
            limit_minutes: Some(45),
            on_limit: Some(OnLimit::Notify),
        },
        Vec::new(),
    );

    let queued = tokio::time::Instant::now();
    let session = loop {
        if let Some(made) = daemon.workspace_named("nightly")
            && let Some(session) = daemon.sessions_in(made.id).pop()
        {
            break session;
        }
        assert!(
            queued.elapsed() < Duration::from_secs(10),
            "not placed within 10 seconds: {:?}",
            daemon.placements.list()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(session.origin, Some(origin));

    let started = loop {
        let held = daemon
            .store
            .lock()
            .unwrap()
            .schedule_events_since(EpochMs(0))
            .unwrap();
        if let Some(started) = held.into_iter().find_map(|e| match e.body.event {
            TrailEvent::Started {
                limit_minutes,
                on_limit,
                ..
            } => Some((limit_minutes, on_limit)),
            _ => None,
        }) {
            break started;
        }
        assert!(
            queued.elapsed() < Duration::from_secs(10),
            "no started within 10 seconds"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(started, (45, OnLimit::Notify));
}

mod setup_place {
    use super::*;

    fn told(daemon: &Daemon) -> (ProjectId, PathBuf) {
        let told = daemon.remotes.path().join("place");
        let config = format!(
            "factory:\n  provision:\n    - 'echo $FOUNDRY_PLACE > {0}.new && mv {0}.new {0}'\n",
            told.display()
        );
        let project = daemon.project_with(&[(".dw/config.yml", config.as_str())]);
        (project, told)
    }

    async fn place(told: &std::path::Path) -> String {
        let asked = tokio::time::Instant::now();
        loop {
            if let Ok(place) = std::fs::read_to_string(told) {
                return place.trim().to_owned();
            }
            assert!(
                asked.elapsed() < Duration::from_secs(20),
                "the setup did not run within 20 seconds"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[tokio::test]
    async fn the_setup_of_a_placed_workspace_is_other_for_a_schedule_and_a_persons_without_one() {
        let origin = Origin::Scheduled {
            schedule: ScheduleId(uuid::Uuid::from_u128(7)),
            slot: EpochMs(1_766_400_000_000),
        };
        for (origin, said) in [(Some(origin), "other"), (None, "person")] {
            let daemon = Daemon::new(TURN).await;
            let (project, told) = told(&daemon);
            daemon.list_me("studio");
            daemon.limit(daemon.me, 4, 1.0);
            daemon.sample(daemon.me, 0, 0.1);
            daemon.placements.wait(
                crate::placement::Want {
                    project,
                    base: "main".into(),
                    name: "nightly".into(),
                    model: MODEL.into(),
                    prompt: Some("Tidy the backlog.".into()),
                    effort: None,
                    origin,
                    limit_minutes: None,
                    on_limit: None,
                },
                Vec::new(),
            );
            assert_eq!(place(&told).await, said);
        }
    }

    #[tokio::test]
    async fn the_setup_of_a_carried_create_is_other_only_when_it_says_scheduled() {
        for (scheduled, said) in [(true, "other"), (false, "person")] {
            let daemon = Daemon::new(TURN).await;
            let (project, told) = told(&daemon);
            let mut body = serde_json::json!({
                "project": project,
                "base": "main",
                "name": "nightly",
                "machine": daemon.me,
            });
            if scheduled {
                body["scheduled"] = true.into();
            }
            let reply = carried(&daemon, "/api/workspaces", Some(body)).await;
            assert_eq!(reply.status, 201, "{}", reply.body);
            assert_eq!(place(&told).await, said);
        }
    }

    #[tokio::test]
    async fn a_create_that_takes_a_session_or_a_pull_request_is_not_for_a_scheduled_one() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        for body in [
            serde_json::json!({"project": project, "base": "main", "name": "x", "machine": "choose", "model": MODEL, "scheduled": true}),
            serde_json::json!({"project": project, "base": "main", "name": "x", "machine": "vims", "model": MODEL, "scheduled": true}),
            serde_json::json!({"project": project, "pr": 7, "name": "x", "scheduled": true}),
        ] {
            let reply = daemon
                .call("POST", "/api/workspaces", Some(body.clone()))
                .await;
            assert_eq!(reply.status, 422, "{body}: {}", reply.body);
            assert_eq!(reply.json()["field"], "scheduled", "{body}");
        }
    }
}
