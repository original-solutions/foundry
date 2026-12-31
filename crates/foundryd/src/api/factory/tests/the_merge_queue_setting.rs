use super::*;
use crate::factory::github::fake::Op;
use crate::factory::github::{BranchRules, ChecksRule, RulesetView};
use foundry_proto::factory::MergeQueue;
use foundry_proto::messages::MERGE_QUEUE_SINCE;

const TIP: &str = "c0ffee";
const RULESET: u64 = 7;

fn configured(machine: &Served, autonomy: &str) {
    let yaml = format!(
        "factory:\n  instructors: [tom]\n  base: main\n  provision: [cargo fetch]\n  gate: [cargo test]\n  limits: {{ minutes: 90, gate_retries: 2 }}\n  autonomy: {autonomy}\n"
    );
    machine.hub.set_tip(REPO, "main", TIP);
    machine.hub.put_file(REPO, ".dw/config.yml", TIP, &yaml);
}

fn ruled(machine: &Served, contexts: &[&str], strict: bool, bypass: &str) {
    let checks = ChecksRule {
        ruleset: RULESET,
        contexts: contexts.iter().map(|name| (*name).to_owned()).collect(),
        strict,
    };
    let rules = BranchRules {
        rulesets: vec![RULESET],
        checks: vec![checks],
    };
    machine.hub.put_branch_rules(REPO, "main", rules);
    let ruleset = RulesetView {
        name: "main".to_owned(),
        current_user_can_bypass: Some(bypass.to_owned()),
    };
    machine.hub.put_ruleset(REPO, RULESET, ruleset);
}

fn meets_every_condition(machine: &Served) {
    configured(machine, "pr");
    ruled(machine, &["lint"], false, "never");
}

fn gate_path() -> String {
    format!("/api/projects/{}/merge-queue", project_id())
}

fn listed(machine: &Served, n: u128, name: &str, protocol: Option<u16>) {
    let mut store = machine.store.lock().unwrap();
    let id = MachineId(uuid::Uuid::from_u128(n));
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings.machines.push(foundry_proto::settings::Machine {
        id,
        name: name.to_owned(),
        address: "100.64.0.9".to_owned(),
        key: Default::default(),
    });
    assert!(store.apply_settings(settings).unwrap());
    if let Some(protocol) = protocol {
        store.note_factory_link(id, protocol).unwrap();
    }
}

fn turn_to(mode: &str) -> Value {
    json!({ "on": false, "paused": false, "merge_queue": mode })
}

fn stored(machine: &Served, factory: ProjectFactory) {
    let mut store = machine.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings.project_factory.insert(project_id(), factory);
    assert!(store.apply_settings(settings).unwrap());
}

fn opened() -> ProjectFactory {
    ProjectFactory {
        merge_queue: MergeQueue::Auto,
        release_manager: false,
        ..ProjectFactory::default()
    }
}

async fn refused(machine: &Served, body: Value) -> Value {
    let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
    assert_eq!(status, 422, "{body}: {answer}");
    answer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_of_the_priority_alone_keeps_both() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    stored(alone, opened());
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(json!({ "on": false, "paused": false, "priority": "high" })),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["merge_queue"], "auto");
    assert_eq!(answer["factory"]["release_manager"], json!(false));
    let kept = ProjectFactory {
        priority: Priority::High,
        ..opened()
    };
    until(|| factory_of(alone).as_ref() == Some(&kept)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn press_and_auto_are_saved_through_either_machine_once_all_speak_it() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    meets_every_condition(&fleet[0]);
    for (machine, mode, saved) in [
        (&fleet[0], "press", MergeQueue::Press),
        (&fleet[1], "auto", MergeQueue::Auto),
    ] {
        let (status, answer) = machine.post(&project_path(), Some(turn_to(mode))).await;
        assert_eq!(status, 200, "{mode}: {answer}");
        assert_eq!(answer["factory"]["merge_queue"], mode);
        for held in fleet.iter() {
            until(|| factory_of(held).is_some_and(|held| held.merge_queue == saved)).await;
        }
    }
    assert_eq!(fleet[1].asked.lock().unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_below_it_or_never_heard_from_is_named_and_nothing_is_saved() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    meets_every_condition(alone);
    listed(alone, 0xA1, "old-one", Some(MERGE_QUEUE_SINCE - 1));
    listed(alone, 0xA2, "new-one", Some(MERGE_QUEUE_SINCE));
    listed(alone, 0xA3, "silent-one", None);
    let waits = "Waits for old-one, silent-one to update.";
    for mode in ["press", "auto"] {
        let answer = refused(alone, turn_to(mode)).await;
        assert_eq!(answer["error"], waits);
        assert_eq!(answer["field"], "merge_queue");
    }
    assert_eq!(factory_of(alone), None);
    let gate = json!({ "open": true, "waits_for": ["old-one", "silent-one"] });
    assert_eq!(alone.get(&gate_path()).await, (200, gate));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_condition_that_fails_or_cannot_be_read_refuses_with_its_reason() {
    type Breaks = fn(&Served);
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let cases: [(Breaks, &str); 5] = [
        (|m| configured(m, "merge"), "`factory.autonomy` is not `pr`"),
        (
            |m| ruled(m, &[], false, "never"),
            "no required check is set",
        ),
        (|m| ruled(m, &["lint"], false, "always"), "bypass"),
        (|m| ruled(m, &["lint"], true, "never"), "to be up to date"),
        (|m| *m.tracker.lock().unwrap() = None, "could not be read"),
    ];
    for (breaks, says) in cases {
        meets_every_condition(alone);
        assert_eq!(
            alone.get(&gate_path()).await,
            (200, json!({ "open": true }))
        );
        breaks(alone);
        let (status, gate) = alone.get(&gate_path()).await;
        assert_eq!(status, 200);
        assert_eq!(gate["open"], json!(true));
        assert_eq!(gate.get("waits_for"), None);
        assert!(gate["refused"].as_str().unwrap().contains(says), "{gate}");
        for mode in ["press", "auto"] {
            let answer = refused(alone, turn_to(mode)).await;
            assert_eq!(answer["error"], gate["refused"]);
            assert_eq!(answer["field"], "merge_queue");
        }
        assert_eq!(factory_of(alone), None);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn github_not_answering_refuses_a_turn_on_and_is_said_in_settings() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    meets_every_condition(alone);
    alone.hub.fail(Op::BranchRules, 2);
    let (_, gate) = alone.get(&gate_path()).await;
    let why = "The queue cannot run: the default branch's rules could not be read.";
    assert_eq!(gate["refused"], why);
    assert_eq!(refused(alone, turn_to("auto")).await["error"], why);
    assert_eq!(factory_of(alone), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_conditions_are_read_as_the_logins_the_edit_leaves_the_project_with() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    meets_every_condition(alone);
    let held = ProjectFactory {
        logins: vec!["held-bot".into()],
        ..ProjectFactory::default()
    };
    stored(alone, held);
    let read_as = || std::mem::take(&mut *alone.asked.lock().unwrap());
    let by = |login: &str| vec![(REPO.to_owned(), vec![login.to_owned()])];
    assert_eq!(alone.get(&gate_path()).await.0, 200);
    assert_eq!(read_as(), by("held-bot"));
    let edits = [
        (json!({}), "press", "held-bot"),
        (json!({ "logins": ["named-bot"] }), "auto", "named-bot"),
    ];
    for (logins, mode, reader) in edits {
        let mut body = turn_to(mode);
        body.as_object_mut()
            .unwrap()
            .extend(logins.as_object().unwrap().clone());
        let (status, answer) = alone.post(&project_path(), Some(body)).await;
        assert_eq!(status, 200, "{mode}: {answer}");
        assert_eq!(read_as(), by(reader), "{mode}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_the_queue_off_is_never_refused() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    stored(alone, opened());
    *alone.tracker.lock().unwrap() = None;
    refused(alone, turn_to("press")).await;
    let (status, answer) = alone.post(&project_path(), Some(turn_to("off"))).await;
    assert_eq!(status, 200, "{answer}");
    until(|| factory_of(alone).is_some_and(|held| held.merge_queue.is_off())).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_with_no_credential_leaves_the_conditions_to_the_coordinator() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    *fleet[1].tracker.lock().unwrap() = None;
    let gate = (200, json!({ "open": true }));
    assert_eq!(fleet[1].get(&gate_path()).await, gate);
    let answer = refused(&fleet[1], turn_to("auto")).await;
    assert!(
        answer["error"].to_string().contains("could not be read"),
        "{answer}"
    );
    assert_eq!(answer["field"], "merge_queue");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mode_no_build_has_is_refused_and_the_stored_one_is_kept() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    stored(alone, opened());
    refused(
        alone,
        json!({ "on": false, "paused": true, "merge_queue": "batched" }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(factory_of(alone), Some(opened()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn off_and_the_release_manager_switch_are_taken() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    stored(
        alone,
        ProjectFactory {
            merge_queue: MergeQueue::Press,
            ..ProjectFactory::default()
        },
    );
    for (edit, merge_queue, release_manager) in [
        (
            json!({ "release_manager": false }),
            MergeQueue::Press,
            false,
        ),
        (json!({ "merge_queue": "off" }), MergeQueue::Off, false),
        (json!({ "release_manager": true }), MergeQueue::Off, true),
    ] {
        let mut body = json!({ "on": false, "paused": false });
        body.as_object_mut()
            .unwrap()
            .extend(edit.as_object().unwrap().clone());
        let asked = std::time::Instant::now();
        let (status, answer) = alone.post(&project_path(), Some(body)).await;
        assert_eq!(status, 200, "{edit}: {answer}");
        assert!(asked.elapsed() < super::super::COPY_WAIT, "{edit}");
        let saved = ProjectFactory {
            merge_queue,
            release_manager,
            ..ProjectFactory::default()
        };
        until(|| factory_of(alone).as_ref() == Some(&saved)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_queue_of_a_project_not_here_is_not_found() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    for id in ["00000000-0000-0000-0000-00000000dead", "not-an-id"] {
        let path = format!("/api/projects/{id}/merge-queue");
        let (status, answer) = fleet[0].get(&path).await;
        assert_eq!(status, 404, "{id}: {answer}");
        assert!(
            answer["error"].to_string().contains("no project"),
            "{id}: {answer}"
        );
    }
}
