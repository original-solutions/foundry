use super::*;
use crate::factory::github::fake::Op;

const DIRECTOR: &str = "foundry-director";
const TIP: &str = "c0ffee";
const REFUSED_READ: &str =
    "The instructors in .dw/config.yml could not be read, so the Director login was not saved.";

fn instructors(machine: &Served, names: &[&str]) {
    let yaml = format!(
        "factory:\n  instructors: [{}]\n  base: main\n  provision: [cargo fetch]\n  gate:\n    - cargo test\n  limits: {{ minutes: 90, gate_retries: 2 }}\n  autonomy: pr\n",
        names.join(", ")
    );
    machine.hub.set_tip(REPO, "main", TIP);
    machine.hub.put_file(REPO, ".dw/config.yml", TIP, &yaml);
}

fn reads(machine: &Served) -> usize {
    machine
        .hub
        .calls()
        .iter()
        .filter(|(op, _)| *op == Op::FileAt)
        .count()
}

async fn refused(machine: &Served, body: Value, field: &str) -> Value {
    let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
    assert_eq!(status, 422, "{body}: {answer}");
    assert_eq!(answer["field"], json!(field), "{body}: {answer}");
    assert!(answer["error"].is_string(), "{answer}");
    answer
}

async fn saved(machine: &Served, body: Value) -> Value {
    let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
    assert_eq!(status, 200, "{body}: {answer}");
    answer
}

async fn holding(machine: &Served, factory: ProjectFactory) {
    until(|| factory_of(machine).as_ref() == Some(&factory)).await;
}

async fn unchanged(machine: &Served, factory: Option<ProjectFactory>) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(factory_of(machine), factory);
}

fn with_director(director: &str) -> ProjectFactory {
    ProjectFactory {
        director: director.into(),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_naming_a_director_stores_it_one_leaving_it_out_keeps_it_and_a_blank_clears_it() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    instructors(alone, &["tomkaczocha"]);
    let answer = saved(
        alone,
        json!({ "on": false, "paused": false, "director": format!(" {DIRECTOR} ") }),
    )
    .await;
    assert_eq!(answer["factory"]["director"], DIRECTOR);
    holding(alone, with_director(DIRECTOR)).await;

    let answer = saved(alone, json!({ "on": false, "paused": true })).await;
    assert_eq!(answer["factory"]["director"], DIRECTOR);
    until(|| factory_of(alone).is_some_and(|f| f.paused)).await;
    assert_eq!(factory_of(alone).unwrap().director, DIRECTOR);

    let (_, view) = alone.get("/api/factory").await;
    assert_eq!(view["projects"][0]["factory"]["director"], DIRECTOR);

    let answer = saved(
        alone,
        json!({ "on": false, "paused": true, "director": "" }),
    )
    .await;
    assert!(answer["factory"].get("director").is_none(), "{answer}");
    until(|| factory_of(alone).is_some_and(|f| f.director.is_empty())).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_instructors_are_read_only_when_the_save_changes_the_director_to_a_login() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    instructors(alone, &["tomkaczocha"]);
    saved(
        alone,
        json!({ "on": false, "paused": false, "director": DIRECTOR }),
    )
    .await;
    assert_eq!(reads(alone), 1);
    holding(alone, with_director(DIRECTOR)).await;

    saved(alone, json!({ "on": false, "paused": true })).await;
    saved(
        alone,
        json!({ "on": false, "paused": true, "director": DIRECTOR }),
    )
    .await;
    saved(
        alone,
        json!({ "on": false, "paused": true, "arbiter": "foundry-arbiter" }),
    )
    .await;
    assert_eq!(reads(alone), 1);

    saved(
        alone,
        json!({ "on": false, "paused": true, "director": "" }),
    )
    .await;
    assert_eq!(reads(alone), 1);

    saved(
        alone,
        json!({ "on": false, "paused": true, "director": "other-director" }),
    )
    .await;
    assert_eq!(reads(alone), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_that_is_no_login_is_refused_naming_director_and_changes_nothing() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    instructors(alone, &["tomkaczocha"]);
    for director in [
        json!("foundry-app[bot]"),
        json!("Foundry-App[BOT]"),
        json!("bad/name"),
        json!("x".repeat(40)),
        json!(7),
    ] {
        let body = json!({ "on": false, "paused": false, "director": director });
        let (status, answer) = alone.post(&project_path(), Some(body.clone())).await;
        assert_eq!(status, 422, "{body}: {answer}");
    }
    refused(
        alone,
        json!({ "on": false, "paused": false, "director": "foundry-app[bot]" }),
        "director",
    )
    .await;
    assert_eq!(reads(alone), 0);
    unchanged(alone, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_equal_to_a_login_the_save_stores_in_any_case_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    instructors(alone, &["tomkaczocha"]);
    for body in [
        json!({ "on": true, "paused": false, "logins": ["Builder-Bot"], "director": "builder-bot" }),
        json!({ "on": true, "paused": false, "logins": ["first", "second"], "director": "SECOND" }),
        json!({ "on": true, "paused": false, "login": "solo-bot", "director": "Solo-Bot" }),
    ] {
        refused(alone, body, "director").await;
    }
    unchanged(alone, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_equal_to_the_coordinators_default_login_it_takes_is_refused() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    instructors(coordinator, &["tomkaczocha"]);
    instructors(other, &["tomkaczocha"]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    refused(
        other,
        json!({ "on": true, "paused": false, "director": "COORD-BOT" }),
        "director",
    )
    .await;
    unchanged(coordinator, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_equal_to_the_stored_arbiter_in_any_case_is_saved() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    instructors(alone, &["tomkaczocha"]);
    {
        let mut store = alone.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.project_factory.insert(
            project_id(),
            ProjectFactory {
                arbiter: "foundry-arbiter".into(),
                ..Default::default()
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }
    let answer = saved(
                alone,
                json!({ "on": false, "paused": false, "arbiter": "foundry-arbiter", "director": "FOUNDRY-ARBITER" }),
            )
            .await;
    assert_eq!(answer["factory"]["director"], "FOUNDRY-ARBITER", "{answer}");
    holding(
        alone,
        ProjectFactory {
            arbiter: "foundry-arbiter".into(),
            director: "FOUNDRY-ARBITER".into(),
            ..Default::default()
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_director_equal_to_an_instructor_in_any_case_is_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    instructors(alone, &["tomkaczocha", "Foundry-Director"]);
    let answer = refused(
        alone,
        json!({ "on": false, "paused": false, "director": DIRECTOR }),
        "director",
    )
    .await;
    assert!(
        answer["error"].as_str().unwrap().contains("instructor"),
        "{answer}"
    );
    unchanged(alone, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_instructor_read_refuses_the_save_naming_director() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let body = json!({ "on": false, "paused": false, "director": DIRECTOR });

    let answer = refused(alone, body.clone(), "director").await;
    assert_eq!(answer["error"], REFUSED_READ, "a missing config: {answer}");

    instructors(alone, &["tomkaczocha"]);
    alone.hub.fail(Op::FileAt, 1);
    let answer = refused(alone, body.clone(), "director").await;
    assert_eq!(answer["error"], REFUSED_READ, "a failed read: {answer}");

    *alone.tracker.lock().unwrap() = None;
    let answer = refused(alone, body.clone(), "director").await;
    assert_eq!(answer["error"], REFUSED_READ, "no token: {answer}");
    unchanged(alone, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logins_that_clash_with_the_held_director_are_refused_and_a_sent_arbiter_is_not_stored() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    instructors(alone, &["tomkaczocha"]);
    saved(
        alone,
        json!({ "on": false, "paused": false, "director": DIRECTOR }),
    )
    .await;
    let stored = with_director(DIRECTOR);
    holding(alone, stored.clone()).await;
    refused(
        alone,
        json!({ "on": true, "paused": false, "logins": ["Foundry-Director"] }),
        "director",
    )
    .await;
    saved(
        alone,
        json!({ "on": false, "paused": false, "arbiter": "FOUNDRY-director" }),
    )
    .await;
    unchanged(alone, Some(stored)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_turn_on_taking_the_coordinators_default_equal_to_the_held_director_is_refused() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let (coordinator, other) = (&fleet[0], &fleet[1]);
    instructors(coordinator, &["tomkaczocha"]);
    instructors(other, &["tomkaczocha"]);
    coordinator
        .secrets
        .set(GITHUB_DEFAULT, "coord-bot")
        .unwrap();
    saved(
        other,
        json!({ "on": false, "paused": false, "director": "coord-bot" }),
    )
    .await;
    let stored = with_director("coord-bot");
    holding(coordinator, stored.clone()).await;
    holding(other, stored.clone()).await;
    refused(other, json!({ "on": true, "paused": false }), "director").await;
    unchanged(coordinator, Some(stored.clone())).await;
    unchanged(other, Some(stored)).await;
}
