use super::the_project_builder::listed;
use super::*;
use foundry_proto::messages::DIRECTOR_RESPONSES_SINCE;
use foundry_proto::settings::{
    DirectorResponses, DisputedFindingMode, ProjectNeedsInfo, StuckRetryMode,
};

fn sent(responses: Option<Value>) -> Value {
    let mut body = json!({ "on": false, "paused": false });
    if let Some(responses) = responses {
        body["director_responses"] = responses;
    }
    body
}

fn all_three() -> DirectorResponses {
    DirectorResponses {
        needs_info: Some(ProjectNeedsInfo::Off),
        stuck_retry: Some(StuckRetryMode::Send),
        disputed_finding: Some(DisputedFindingMode::Rule),
    }
}

async fn holding(n: usize, responses: DirectorResponses) -> Vec<Served> {
    let factory = ProjectFactory {
        logins: vec!["softfac-bot".into()],
        director_responses: responses,
        ..ProjectFactory::default()
    };
    fleet(n, &format!("https://github.com/{REPO}"), Some(factory)).await
}

fn words_of(served: &Served) -> DirectorResponses {
    factory_of(served).unwrap().director_responses
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_word_is_saved_through_either_machine_and_answered() {
    let fleet = holding(2, DirectorResponses::default()).await;
    for (machine, body, wanted) in [
        (
            &fleet[0],
            json!({ "needs_info": "off", "stuck_retry": "send", "disputed_finding": "rule" }),
            all_three(),
        ),
        (
            &fleet[1],
            json!({ "needs_info": "draft", "stuck_retry": "draft", "disputed_finding": "off" }),
            DirectorResponses {
                needs_info: Some(ProjectNeedsInfo::Draft),
                stuck_retry: Some(StuckRetryMode::Draft),
                disputed_finding: Some(DisputedFindingMode::Off),
            },
        ),
    ] {
        let (status, answer) = machine
            .post(&project_path(), Some(sent(Some(body.clone()))))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["director_responses"], body);
        for held in &fleet {
            until(|| words_of(held) == wanted).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_save_leaves_out_is_kept_and_only_a_blank_word_clears() {
    let fleet = holding(1, all_three()).await;
    let alone = &fleet[0];
    for kept in [
        None,
        Some(json!(null)),
        Some(json!({})),
        Some(json!({ "needs_info": null, "stuck_retry": null, "disputed_finding": null })),
    ] {
        let (status, answer) = alone.post(&project_path(), Some(sent(kept.clone()))).await;
        assert_eq!(status, 200, "{kept:?} answered {answer}");
        assert_eq!(words_of(alone), all_three(), "{kept:?}");
    }
    let mut left = all_three();
    for word in ["needs_info", "stuck_retry", "disputed_finding"] {
        match word {
            "needs_info" => left.needs_info = None,
            "stuck_retry" => left.stuck_retry = None,
            _ => left.disputed_finding = None,
        }
        let mut blank = json!({});
        blank[word] = json!("");
        let (status, answer) = alone.post(&project_path(), Some(sent(Some(blank)))).await;
        assert_eq!(status, 200, "{word} answered {answer}");
        assert_eq!(words_of(alone), left, "{word}");
        assert_eq!(
            answer["factory"]["director_responses"].get(word),
            None,
            "{word}"
        );
    }
    assert!(words_of(alone).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_word_a_kind_does_not_have_is_refused_and_nothing_is_saved() {
    let fleet = holding(1, all_three()).await;
    let alone = &fleet[0];
    for (kind, word, words) in [
        ("needs_info", json!("send"), "off or draft"),
        ("needs_info", json!("rule"), "off or draft"),
        ("stuck_retry", json!("rule"), "off, draft or send"),
        ("disputed_finding", json!("draft"), "off or rule"),
        ("disputed_finding", json!("Rule"), "off or rule"),
    ] {
        let mut responses = json!({ "needs_info": "draft" });
        responses[kind] = word.clone();
        let (status, answer) = alone
            .post(&project_path(), Some(sent(Some(responses))))
            .await;
        assert_eq!(status, 422, "{kind} {word} answered {answer}");
        assert_eq!(
            answer["error"],
            format!("A project's {kind} is {words}, or blank to follow the default."),
        );
        assert_eq!(answer["field"], "director_responses");
        assert_eq!(words_of(alone), all_three(), "{kind} {word}");
    }
    for unread in [
        json!({ "needs_info": true }),
        json!({ "compact_at": "off" }),
        json!("off"),
    ] {
        let (status, answer) = alone
            .post(&project_path(), Some(sent(Some(unread.clone()))))
            .await;
        assert!((400..500).contains(&status), "{unread} answered {answer}");
        assert_eq!(words_of(alone), all_three(), "{unread}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_machine_too_old_is_named_with_the_project_and_never_stops_a_clearing() {
    let only_off = DirectorResponses {
        needs_info: Some(ProjectNeedsInfo::Off),
        ..DirectorResponses::default()
    };
    let fleet = holding(1, only_off).await;
    let alone = &fleet[0];
    listed(alone, 0xA1, "old-one", DIRECTOR_RESPONSES_SINCE - 1);
    listed(alone, 0xA2, "new-one", DIRECTOR_RESPONSES_SINCE);
    for asked in [
        json!({ "needs_info": "draft" }),
        json!({ "stuck_retry": "off" }),
        json!({ "needs_info": "", "disputed_finding": "rule" }),
    ] {
        let (status, answer) = alone
            .post(&project_path(), Some(sent(Some(asked.clone()))))
            .await;
        assert_eq!(status, 422, "{asked} answered {answer}");
        assert_eq!(
            answer["error"],
            "Waits for old-one to update before softfac0 can have its own Director responses."
        );
        assert_eq!(answer["field"], "director_responses");
        assert_eq!(words_of(alone), only_off, "{asked}");
    }
    for (asked, left) in [
        (None, only_off),
        (Some(json!({ "needs_info": "off" })), only_off),
        (
            Some(json!({ "needs_info": "" })),
            DirectorResponses::default(),
        ),
    ] {
        let (status, answer) = alone.post(&project_path(), Some(sent(asked.clone()))).await;
        assert_eq!(status, 200, "{asked:?} answered {answer}");
        assert_eq!(words_of(alone), left, "{asked:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_word_is_kept_and_can_be_changed_while_the_director_is_off() {
    let fleet = holding(1, all_three()).await;
    let alone = &fleet[0];
    {
        let mut store = alone.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.director.paused = true;
        assert!(store.apply_settings(settings).unwrap());
    }
    assert_eq!(words_of(alone), all_three());
    let (status, answer) = alone
        .post(
            &project_path(),
            Some(sent(Some(json!({ "stuck_retry": "off" })))),
        )
        .await;
    assert_eq!(status, 200, "{answer}");
    let wanted = DirectorResponses {
        stuck_retry: Some(StuckRetryMode::Off),
        ..all_three()
    };
    assert_eq!(words_of(alone), wanted);
    let settings = alone.store.lock().unwrap().settings().unwrap();
    assert!(settings.director.paused);
    assert_eq!(
        settings.director_of(project_id()).stuck_retry,
        StuckRetryMode::Off
    );
}
