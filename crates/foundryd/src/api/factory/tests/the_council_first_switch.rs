use super::the_project_builder::listed;
use super::*;
use foundry_proto::messages::COUNCIL_FIRST_SINCE;

fn sent(council_first: Option<Value>) -> Value {
    let mut body = json!({ "on": false, "paused": false });
    if let Some(council_first) = council_first {
        body["council_first"] = council_first;
    }
    body
}

async fn holding(n: usize, council_first: bool) -> Vec<Served> {
    let factory = ProjectFactory {
        logins: vec!["softfac-bot".into()],
        council_first,
        ..ProjectFactory::default()
    };
    fleet(n, &format!("https://github.com/{REPO}"), Some(factory)).await
}

fn is_on(served: &Served) -> bool {
    factory_of(served).unwrap().council_first
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_council_first_switch_is_saved_through_either_machine_and_answered() {
    let fleet = holding(2, false).await;
    for (machine, wanted) in [(&fleet[1], true), (&fleet[0], false), (&fleet[0], true)] {
        let (status, answer) = machine
            .post(&project_path(), Some(sent(Some(json!(wanted)))))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer["factory"].get("council_first"),
            wanted.then_some(&json!(true)),
            "off is never written: {answer}"
        );
        for held in &fleet {
            until(|| is_on(held) == wanted).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_council_first_switch_is_kept_by_a_save_that_leaves_it_out_and_only_false_clears_it() {
    let fleet = holding(1, true).await;
    let alone = &fleet[0];
    for kept in [None, Some(json!(null))] {
        let (status, answer) = alone.post(&project_path(), Some(sent(kept.clone()))).await;
        assert_eq!(status, 200, "{kept:?} answered {answer}");
        assert!(is_on(alone), "{kept:?}");
        assert_eq!(answer["factory"]["council_first"], true, "{kept:?}");
    }
    for unread in [json!("off"), json!(0)] {
        let (status, answer) = alone
            .post(&project_path(), Some(sent(Some(unread.clone()))))
            .await;
        assert!((400..500).contains(&status), "{unread} answered {answer}");
        assert!(is_on(alone), "{unread}");
    }
    let (status, answer) = alone
        .post(&project_path(), Some(sent(Some(json!(false)))))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert!(!is_on(alone));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_council_first_switch_waits_for_an_older_machine_and_can_always_be_turned_off() {
    let fleet = holding(1, false).await;
    let alone = &fleet[0];
    listed(alone, 0xA1, "old-one", COUNCIL_FIRST_SINCE - 1);
    listed(alone, 0xA2, "new-one", COUNCIL_FIRST_SINCE);
    let (status, answer) = alone
        .post(&project_path(), Some(sent(Some(json!(true)))))
        .await;
    assert_eq!(status, 422, "{answer}");
    assert_eq!(
        answer["error"],
        "Waits for old-one to update before softfac0 can have its council asked before answering."
    );
    assert_eq!(answer["field"], "council_first");
    assert!(!is_on(alone));

    let fleet = holding(1, true).await;
    let alone = &fleet[0];
    listed(alone, 0xA1, "old-one", COUNCIL_FIRST_SINCE - 1);
    for (asked, left) in [(None, true), (Some(true), true), (Some(false), false)] {
        let (status, answer) = alone
            .post(&project_path(), Some(sent(asked.map(Value::from))))
            .await;
        assert_eq!(status, 200, "{asked:?} answered {answer}");
        assert_eq!(is_on(alone), left, "{asked:?}");
    }
}
