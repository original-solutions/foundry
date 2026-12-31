use super::*;
use foundry_proto::factory::{Follows, ProjectDefaults};

fn with_defaults(login: &str, on: bool, priority: &str) -> Value {
    fleet_body(|body| {
        body.insert(
            "project_defaults".into(),
            json!({ "login": login, "on": on, "priority": priority }),
        );
    })
}

fn seed(fleet: &[Served]) {
    for machine in fleet {
        let mut store = machine.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.factory = Some(FactorySettings {
            project_defaults: Some(ProjectDefaults::default()),
            ..FactorySettings::default()
        });
        assert!(store.apply_settings(settings).unwrap());
    }
}

fn defaults_of(machine: &Served) -> Option<ProjectDefaults> {
    machine
        .settings()
        .factory
        .and_then(|factory| factory.project_defaults)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fleet_route_saves_the_defaults_moves_their_followers_and_keeps_them_when_left_out() {
    let follower = ProjectFactory {
        follows: Follows::ALL,
        ..Default::default()
    };
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), Some(follower)).await;
    seed(&fleet);
    let saver = &fleet[0];
    let (status, answer) = saver
        .post(
            "/api/factory/settings",
            Some(with_defaults("softfac-bot", false, "high")),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["settings"]["project_defaults"],
        json!({ "login": "softfac-bot", "on": false, "priority": "high" })
    );
    let wanted = ProjectDefaults {
        login: "softfac-bot".into(),
        on: false,
        priority: Priority::High,
    };
    for machine in &fleet {
        until(|| defaults_of(machine).as_ref() == Some(&wanted)).await;
        until(|| {
            factory_of(machine).is_some_and(|factory| {
                factory.logins == ["softfac-bot"]
                    && factory.priority == Priority::High
                    && factory.paused
            })
        })
        .await;
    }
    let (_, view) = saver.get("/api/factory").await;
    assert_eq!(
        view["settings"]["project_defaults"]["login"],
        json!("softfac-bot")
    );
    assert_eq!(
        view["projects"][0]["factory"]["follows"],
        json!({ "login": true, "on": true, "priority": true })
    );

    for body in [
        fleet_body(|body| {
            body.insert("max_runs".into(), json!(4));
        }),
        fleet_body(|body| {
            body.insert("project_defaults".into(), Value::Null);
        }),
    ] {
        let (status, answer) = saver.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["settings"]["project_defaults"]["login"],
            json!("softfac-bot")
        );
    }

    for body in [
        with_defaults("not a login", true, "normal"),
        with_defaults("bot", true, "urgent"),
    ] {
        let (status, answer) = saver
            .post("/api/factory/settings", Some(body.clone()))
            .await;
        assert_eq!(status, 422, "{body}: {answer}");
        assert_eq!(answer["field"], json!("project_defaults"), "{answer}");
    }
    assert_eq!(defaults_of(saver), Some(wanted));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_of_a_follower_of_a_blank_default_login_takes_the_coordinators_and_keeps_it() {
    let follower = ProjectFactory {
        follows: Follows::ALL,
        ..Default::default()
    };
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), Some(follower)).await;
    seed(&fleet);
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    let (status, answer) = other
        .post(
            "/api/factory/settings",
            Some(with_defaults("", false, "normal")),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| fleet.iter().all(|machine| defaults_of(machine).is_some())).await;
    let (status, answer) = other
        .post(
            &project_path(),
            Some(json!({
                "on": true,
                "paused": false,
                "logins": [],
                "follows": { "login": true, "on": false, "priority": true },
            })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["factory"]["logins"],
        json!(["coord-bot"]),
        "{answer}"
    );
    assert_eq!(
        answer["factory"]["follows"],
        json!({ "login": false, "on": false, "priority": true })
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_of_a_follower_that_names_no_login_takes_the_default_it_follows() {
    for follows in [
        json!({ "login": true, "on": false }),
        json!({ "on": false }),
    ] {
        let follower = ProjectFactory {
            follows: Follows::ALL,
            ..Default::default()
        };
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(follower)).await;
        seed(&fleet);
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                "/api/factory/settings",
                Some(with_defaults("bot", false, "normal")),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let turn_on = json!({ "on": true, "paused": false, "follows": follows });
        let (status, answer) = alone.post(&project_path(), Some(turn_on)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["logins"], json!(["bot"]), "{answer}");
        assert_eq!(answer["factory"]["follows"]["login"], json!(true));
    }
}

async fn alone_with(stored: ProjectFactory) -> Vec<Served> {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
    seed(&fleet);
    fleet[0].secrets.set(GITHUB_DEFAULT, "ops").unwrap();
    let defaults = Some(with_defaults("bot", false, "normal"));
    let (status, answer) = fleet[0].post("/api/factory/settings", defaults).await;
    assert_eq!(status, 200, "{answer}");
    fleet
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_of_a_project_with_no_login_that_does_not_follow_takes_the_coordinators() {
    let fleet = alone_with(ProjectFactory {
        logins: vec!["mine".into()],
        ..Default::default()
    })
    .await;
    let off = json!({ "on": false, "paused": false });
    let (status, answer) = fleet[0].post(&project_path(), Some(off)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["logins"], json!([]), "{answer}");
    let on = json!({ "on": true, "paused": false });
    let (status, answer) = fleet[0].post(&project_path(), Some(on)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["logins"], json!(["ops"]), "{answer}");
    assert!(!factory_of(&fleet[0]).unwrap().follows.login);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_off_that_names_no_login_leaves_a_follower_on_the_default_login() {
    let fleet = alone_with(ProjectFactory {
        follows: Follows::ALL,
        ..Default::default()
    })
    .await;
    for on in [true, false, true] {
        let edit = json!({ "on": on, "paused": false });
        let (status, answer) = fleet[0].post(&project_path(), Some(edit)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["factory"]["logins"],
            json!(["bot"]),
            "{on}: {answer}"
        );
        assert_eq!(answer["factory"]["follows"]["login"], json!(true), "{on}");
    }
    let clear = json!({ "on": false, "paused": false, "logins": [] });
    let (status, answer) = fleet[0].post(&project_path(), Some(clear)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["logins"], json!([]), "{answer}");
    assert!(!factory_of(&fleet[0]).unwrap().follows.login);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_already_on_that_is_put_on_the_default_login_takes_it_with_no_login_named() {
    let stored = ProjectFactory {
        on: true,
        logins: vec!["mine".into()],
        ..Default::default()
    };
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
    seed(&fleet);
    let alone = &fleet[0];
    let defaults = Some(with_defaults("ops", true, "normal"));
    let (status, answer) = alone.post("/api/factory/settings", defaults).await;
    assert_eq!(status, 200, "{answer}");
    let edit = |follows: Value| json!({ "on": true, "paused": false, "follows": follows });
    let (status, answer) = alone.post(&project_path(), Some(edit(json!({})))).await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(answer["field"], json!("logins"), "{answer}");
    let follow = edit(json!({ "login": true }));
    let (status, answer) = alone.post(&project_path(), Some(follow)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["logins"], json!(["ops"]), "{answer}");
    assert_eq!(answer["factory"]["follows"]["login"], json!(true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_does_not_follow_a_default_login_that_is_its_director() {
    let stored = ProjectFactory {
        logins: vec!["bot".into()],
        director: "Boss".into(),
        ..Default::default()
    };
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
    seed(&fleet);
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            "/api/factory/settings",
            Some(with_defaults("boss", true, "normal")),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let before = factory_of(alone);
    assert_eq!(before.as_ref().unwrap().logins, ["bot"]);
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({
                "on": false,
                "paused": false,
                "logins": ["bot"],
                "follows": { "login": true, "on": false, "priority": false },
            })),
        )
        .await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(answer["field"], json!("director"), "{answer}");
    assert_eq!(factory_of(alone), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_project_edit_turning_a_flag_on_takes_the_default_and_one_leaving_follows_out_keeps_it() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    seed(&fleet);
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            "/api/factory/settings",
            Some(with_defaults("softfac-bot", false, "high")),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({
                "on": false,
                "paused": false,
                "priority": "low",
                "follows": { "login": false, "on": false, "priority": true },
            })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["priority"], json!("high"));
    assert_eq!(
        answer["factory"]["follows"],
        json!({ "login": false, "on": false, "priority": true })
    );

    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": true })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["follows"]["priority"], json!(true));
    until(|| factory_of(alone).is_some_and(|factory| factory.paused && factory.follows.priority))
        .await;

    let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(
                        json!({ "on": false, "paused": false, "priority": "high", "follows": { "login": false, "on": false, "priority": false } }),
                    ),
                )
                .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"].get("follows"), None, "{answer}");
    assert_eq!(answer["factory"]["priority"], json!("high"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn defaults_sent_in_part_and_follows_with_an_unknown_key_are_refused() {
    let follower = ProjectFactory {
        follows: Follows::ALL,
        ..Default::default()
    };
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(follower)).await;
    seed(&fleet);
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(
            "/api/factory/settings",
            Some(with_defaults("softfac-bot", true, "normal")),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    until(|| factory_of(alone).is_some_and(|factory| factory.on)).await;
    let (defaults, factory) = (defaults_of(alone), factory_of(alone));
    for sent in [
        json!({ "login": "softfac-bot", "priority": "low" }),
        json!({}),
        json!({ "login": "softfac-bot", "on": true, "priority": "low", "model": "opus" }),
    ] {
        let body = fleet_body(|body| {
            body.insert("project_defaults".into(), sent.clone());
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 422, "{sent}: {answer}");
        assert_eq!(answer["field"], json!("project_defaults"), "{answer}");
    }
    for follows in [
        json!({ "login": true, "on": true, "priority": true, "model": true }),
        json!({ "priority": "yes" }),
    ] {
        let sent =
            json!({ "on": true, "paused": false, "logins": ["softfac-bot"], "follows": follows });
        let (status, answer) = alone.post(&project_path(), Some(sent.clone())).await;
        assert_eq!(status, 422, "{sent}: {answer}");
    }
    assert_eq!(defaults_of(alone), defaults);
    assert_eq!(factory_of(alone), factory);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_save_that_names_one_flag_keeps_the_others() {
    let follower = ProjectFactory {
        follows: Follows::ALL,
        ..Default::default()
    };
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(follower)).await;
    seed(&fleet);
    let alone = &fleet[0];
    for (follows, kept) in [
        (
            json!({ "login": true, "on": true, "priority": true }),
            json!({ "login": true, "on": true, "priority": true }),
        ),
        (
            json!({ "priority": false }),
            json!({ "login": true, "on": true, "priority": false }),
        ),
        (
            json!({}),
            json!({ "login": true, "on": true, "priority": false }),
        ),
        (
            json!({ "priority": true, "login": null }),
            json!({ "login": true, "on": true, "priority": true }),
        ),
    ] {
        let sent =
            json!({ "on": false, "paused": false, "priority": "normal", "follows": follows });
        let (status, answer) = alone.post(&project_path(), Some(sent.clone())).await;
        assert_eq!(status, 200, "{sent}: {answer}");
        assert_eq!(answer["factory"]["follows"], kept, "{sent}: {answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_followed_default_that_would_turn_on_a_project_that_cannot_be_on_is_refused() {
    for (repo, login, field) in [
        ("/srv/repos/local".to_owned(), "softfac-bot", "on"),
        (format!("https://github.com/{REPO}"), "", "logins"),
    ] {
        let fleet = fleet(1, &repo, Some(ProjectFactory::default())).await;
        let alone = &fleet[0];
        {
            let mut store = alone.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.factory = Some(FactorySettings {
                project_defaults: Some(ProjectDefaults {
                    login: login.into(),
                    on: true,
                    priority: Priority::Normal,
                }),
                ..FactorySettings::default()
            });
            assert!(store.apply_settings(settings).unwrap());
        }
        let before = factory_of(alone);
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({
                    "on": false,
                    "paused": false,
                    "follows": { "login": true, "on": true, "priority": true },
                })),
            )
            .await;
        assert_eq!(status, 422, "{repo}: {answer}");
        assert_eq!(answer["field"], json!(field), "{repo}: {answer}");
        assert_eq!(factory_of(alone), before);
    }
}
