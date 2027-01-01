use super::*;
use foundry_proto::messages::BUILDER_SINCE;

pub(super) fn listed(machine: &Served, n: u128, name: &str, protocol: u16) {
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
    store.note_factory_link(id, protocol).unwrap();
}

fn builder_of(machine: &Served) -> Option<String> {
    factory_of(machine).map(|factory| factory.builder)
}

fn naming(builder: &str) -> Value {
    json!({ "on": false, "paused": false, "builder": builder })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_is_saved_through_either_machine_kept_by_another_edit_and_cleared_by_an_empty_one() {
    let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
    let saved = |builder: &'static str| {
        let fleet = &fleet;
        async move {
            for held in fleet.iter() {
                until(|| builder_of(held).as_deref() == Some(builder)).await;
            }
        }
    };
    for (machine, builder) in [(&fleet[0], "quick-build"), (&fleet[1], "slow-build")] {
        let (status, answer) = machine.post(&project_path(), Some(naming(builder))).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["builder"], builder);
        assert_eq!(answer["factory"].get("needs"), None, "{answer}");
        saved(builder).await;
    }
    let priority = json!({ "on": false, "paused": false, "priority": "high" });
    let (status, answer) = fleet[0].post(&project_path(), Some(priority)).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"]["builder"], "slow-build");
    saved("slow-build").await;
    let (status, answer) = fleet[0].post(&project_path(), Some(naming(""))).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["factory"].get("builder"), None, "{answer}");
    saved("").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_the_hub_cannot_hold_is_refused_on_its_field() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    for name in ["Quick", "quick build", "../quick", "-quick"] {
        let (status, answer) = fleet[0].post(&project_path(), Some(naming(name))).await;
        assert_eq!(
            (status, &answer["field"]),
            (409, &json!("builder")),
            "{answer}"
        );
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains("the skills hub cannot hold")
        );
    }
    assert_eq!(factory_of(&fleet[0]), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_too_old_for_it_is_named_and_the_saved_one_can_still_be_sent_or_cleared() {
    let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
    let alone = &fleet[0];
    let (status, answer) = alone
        .post(&project_path(), Some(naming("quick-build")))
        .await;
    assert_eq!(status, 200, "{answer}");
    listed(alone, 0xA1, "old-one", BUILDER_SINCE - 1);
    listed(alone, 0xA2, "new-one", BUILDER_SINCE);
    let (status, answer) = alone
        .post(&project_path(), Some(naming("slow-build")))
        .await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(answer["error"], "Waits for old-one to update.");
    assert_eq!(answer["field"], "builder");
    for (builder, kept) in [("quick-build", "quick-build"), ("", "")] {
        let (status, answer) = alone.post(&project_path(), Some(naming(builder))).await;
        assert_eq!(status, 200, "{answer}");
        until(|| builder_of(alone).as_deref() == Some(kept)).await;
    }
}
