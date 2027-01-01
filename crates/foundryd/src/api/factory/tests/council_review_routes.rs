use axum::http::StatusCode;

use super::super::super::council_review::Councils;
use super::super::super::council_review::test_hosts::{Parked, Unfound};
use super::arbiter::{HEAD, a_repo_in, answer, archive, owned};
use super::*;

const BASE: &str = "89abcdef0123456789abcdef0123456789abcdef";
const RESULT: &str = ".factory/council-result.json";

fn state(run: &str, commit: &str) -> Bytes {
    Bytes::from(serde_json::json!({ "run": run, "commit": commit }).to_string())
}

fn parked(dir: &std::path::Path) -> (Api, WorkspaceId) {
    let (mut api, id) = owned(dir);
    api.councils = Councils::new(Arc::new(Parked));
    (api, id)
}

async fn settled(api: &Api, id: WorkspaceId, head: &str) {
    for _ in 0..500 {
        if !api.councils.has(id, "9-1-a1", head) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the council review did not end");
}

pub(super) fn council(change: impl FnOnce(&mut Value)) -> Bytes {
    let mut body = serde_json::json!({
        "project": uuid::Uuid::from_u128(5).to_string(),
        "repo": "rawphp/softfac",
        "pull_request": 12,
        "run": "9-1-a1",
        "review": 1,
        "base": BASE,
        "head": HEAD,
        "issue_body": "Make the widget turn.",
        "title": "feat: the widget turns",
        "pull_request_body": "Closes #9",
        "findings": [],
        "next_free": 1,
        "seats": [
            {"lens": "correctness", "model": "opus", "effort": "high"},
            {"lens": "shipping_risk", "model": "opus", "effort": "high"},
            {"lens": "intent", "model": "sonnet", "effort": "medium"},
        ],
    });
    change(&mut body);
    Bytes::from(body.to_string())
}

#[tokio::test]
async fn a_start_on_an_owned_workspace_is_202_and_begins_one_review_per_run_and_head() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = parked(dir.path());

    let (status, said) = answer(&api, Worker::Council(id), council(|_| {})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.councils.has(id, "9-1-a1", HEAD));

    let (status, said) = answer(&api, Worker::Council(id), council(|_| {})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.councils.has(id, "9-1-a1", HEAD));
}

#[tokio::test]
async fn a_shadow_run_is_a_council_run_and_no_arbiter_run() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = parked(dir.path());

    let (status, said) = answer(
        &api,
        Worker::Council(id),
        council(|body| body["run"] = "9-1-s1".into()),
    )
    .await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.councils.has(id, "9-1-s1", HEAD));
    assert!(!api.councils.has(id, "9-1-a1", HEAD));
    for refused in ["9-1-s0", "9-1-s01", "9-1-s", "9-1-a1-s1", "9-1-s1-a1"] {
        let (status, said) = answer(
            &api,
            Worker::Council(id),
            council(|body| body["run"] = refused.into()),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{refused}: {said}"
        );
    }
    assert_eq!(
        crate::api::arbiter::run_name("rawphp/softfac", "9-1-s1"),
        None
    );
}

#[tokio::test]
async fn a_council_start_ends_no_factory_session_of_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let ended = api.sessions.factory_ends(id);

    let (status, said) = answer(&api, Worker::Council(id), council(|_| {})).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert_eq!(api.sessions.factory_ends(id), ended);
}

#[tokio::test]
async fn archiving_a_workspace_stops_its_council_review() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = parked(dir.path());
    answer(&api, Worker::Council(id), council(|_| {})).await;
    assert!(api.councils.has(id, "9-1-a1", HEAD));

    assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

    assert!(!api.councils.has(id, "9-1-a1", HEAD));
}

#[tokio::test]
async fn a_workspace_this_machine_does_not_own_is_404_for_each_council_route() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _) = owned(dir.path());
    let other = WorkspaceId::random();

    let (status, said) = answer(&api, Worker::Council(other), council(|_| {})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    let (status, said) = answer(&api, Worker::CouncilStop(other), Bytes::new()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    let (status, said) = answer(&api, Worker::CouncilState(other), state("9-1-a1", HEAD)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
}

#[tokio::test]
async fn a_council_start_with_a_seat_on_codex_is_taken_and_begins_the_review() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = parked(dir.path());
    let body = council(|body| body["seats"][1]["provider"] = "codex".into());

    let (status, said) = answer(&api, Worker::Council(id), body).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.councils.has(id, "9-1-a1", HEAD));
}

#[test]
fn a_seat_on_codex_is_taken() {
    let seat: crate::factory::worker::CouncilSeatStart =
        serde_json::from_value(serde_json::json!({
            "lens": "intent",
            "model": "gpt-5.5",
            "effort": "high",
            "provider": "codex",
        }))
        .unwrap();
    assert!(check_seat(&seat, SeatsOpen { antigravity: false }).is_ok());
}

mod council_seat_agents {
    use foundry_proto::factory::Provider;

    use super::super::{ApiError, SeatsOpen, check_seat};
    use crate::factory::worker::CouncilSeatStart;

    const SHUT: SeatsOpen = SeatsOpen { antigravity: false };
    const OPEN: SeatsOpen = SeatsOpen { antigravity: true };

    fn refusal(provider: Provider, effort: &str, open: SeatsOpen) -> Option<String> {
        let seat = CouncilSeatStart {
            lens: foundry_proto::settings::CouncilLens::Intent,
            provider,
            model: "a-model".into(),
            effort: effort.into(),
            account: None,
            added: None,
        };
        match check_seat(&seat, open) {
            Ok(()) => None,
            Err(ApiError::Rejected(_, message)) => Some(message),
            Err(_) => panic!("{provider:?} is refused another way"),
        }
    }

    #[test]
    fn only_an_antigravity_seat_waits_for_its_flag() {
        for provider in [Provider::Codex, Provider::Grok] {
            assert_eq!(refusal(provider, "high", SHUT), None, "{provider:?}");
        }
        assert_eq!(refusal(Provider::Antigravity, "high", OPEN), None);
        assert_eq!(
            refusal(Provider::Antigravity, "high", SHUT).as_deref(),
            Some("This build cannot run Antigravity seats yet.")
        );
        assert_eq!(refusal(Provider::Claude, "high", SHUT), None);
        assert!(refusal(Provider::Unknown, "high", OPEN).is_some());
    }

    #[test]
    fn only_an_antigravity_seat_starts_with_no_effort() {
        assert_eq!(refusal(Provider::Antigravity, "", OPEN), None);
        assert!(refusal(Provider::Antigravity, "two words", OPEN).is_some());
        for provider in [Provider::Claude, Provider::Codex, Provider::Grok] {
            assert!(refusal(provider, "", OPEN).is_some(), "{provider:?}");
        }
    }
}

mod unknown_lens {
    use super::*;

    #[tokio::test]
    async fn a_council_with_a_seat_of_a_lens_this_build_does_not_know_is_not_begun() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());

        for lens in ["performance", "6f1c2d3e-4a5b-4071-8293-a4b5c6d7e8f9"] {
            let later = council(|body| body["seats"][1]["lens"] = lens.into());
            let (status, said) = answer(&api, Worker::Council(id), later).await;

            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{lens}");
            assert!(
                said.contains("a council seat names a lens this build does not know"),
                "{lens}: {said}"
            );
            assert!(!api.councils.has(id, "9-1-a1", HEAD), "{lens}");
        }
    }
}

mod grok_seat {
    use super::*;

    #[test]
    fn a_grok_seat_needs_a_model_of_one_word() {
        let seat = |model: &str| -> CouncilSeatStart {
            serde_json::from_value(serde_json::json!({
                "lens": "intent",
                "model": model,
                "effort": "high",
                "provider": "grok",
            }))
            .unwrap()
        };
        assert!(check_seat(&seat("grok-build"), SeatsOpen::BUILT).is_ok());
        assert!(check_seat(&seat("two words"), SeatsOpen::BUILT).is_err());
    }

    #[tokio::test]
    async fn this_build_begins_a_council_that_has_a_grok_seat() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());

        let on_grok = council(|body| body["seats"][1]["provider"] = "grok".into());
        let (status, said) = answer(&api, Worker::Council(id), on_grok).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.councils.has(id, "9-1-a1", HEAD));
    }
}

mod antigravity_seats {
    use foundry_proto::factory::ANTIGRAVITY_SEATS_OPEN;

    use super::*;

    fn seat(change: impl Fn(&mut Value)) -> CouncilSeatStart {
        let mut seat = serde_json::json!({
            "lens": "intent",
            "model": "gemini-4-neon-low",
            "effort": "",
            "provider": "antigravity",
        });
        change(&mut seat);
        serde_json::from_value(seat).unwrap()
    }

    fn refusal(seat: &CouncilSeatStart, open: bool) -> Option<String> {
        let open = SeatsOpen { antigravity: open };
        match check_seat(seat, open) {
            Ok(()) => None,
            Err(ApiError::Rejected(StatusCode::UNPROCESSABLE_ENTITY, said)) => Some(said),
            Err(_) => panic!("a refused seat is unprocessable"),
        }
    }

    #[test]
    fn a_seat_is_refused_while_antigravity_seats_are_closed() {
        assert_eq!(
            refusal(&seat(|_| {}), false).as_deref(),
            Some("This build cannot run Antigravity seats yet.")
        );
    }

    #[test]
    fn an_open_seat_needs_no_effort() {
        assert_eq!(refusal(&seat(|_| {}), true), None);
        assert_eq!(
            refusal(&seat(|seat| seat["effort"] = "low".into()), true),
            None
        );
    }

    #[test]
    fn an_open_seat_still_names_one_model_and_at_most_one_effort() {
        assert!(refusal(&seat(|seat| seat["model"] = "".into()), true).is_some());
        assert!(refusal(&seat(|seat| seat["model"] = "two words".into()), true).is_some());
        assert!(refusal(&seat(|seat| seat["effort"] = "two words".into()), true).is_some());
    }

    #[test]
    fn a_seat_on_claude_or_codex_still_needs_an_effort() {
        for provider in ["claude", "codex"] {
            let seat = seat(|seat| seat["provider"] = provider.into());
            assert!(refusal(&seat, true).is_some(), "{provider}");
        }
    }

    #[tokio::test]
    async fn a_council_with_a_seat_on_antigravity_follows_the_builds_const() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let body = council(|body| {
            body["seats"][1]["provider"] = "antigravity".into();
            body["seats"][1]["effort"] = "".into();
        });

        let (status, said) = answer(&api, Worker::Council(id), body).await;

        if ANTIGRAVITY_SEATS_OPEN {
            assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        } else {
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
            assert!(
                said.contains("This build cannot run Antigravity seats yet."),
                "{said}"
            );
            assert!(!api.councils.has(id, "9-1-a1", HEAD));
        }
    }
}

#[tokio::test]
async fn a_bad_head_base_run_seat_model_or_effort_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    type Change = Box<dyn Fn(&mut Value)>;
    let bad: Vec<Change> = vec![
        Box::new(|body| body["head"] = "abc123".into()),
        Box::new(|body| body["base"] = "main".into()),
        Box::new(|body| body["run"] = "9-1".into()),
        Box::new(|body| body["run"] = "9-1-g1".into()),
        Box::new(|body| body["seats"] = serde_json::json!([])),
        Box::new(|body| body["seats"][0]["effort"] = "two words".into()),
        Box::new(|body| body["seats"][1]["model"] = "".into()),
        Box::new(|body| body["next_free"] = 0.into()),
    ];
    for change in bad {
        let (status, said) = answer(&api, Worker::Council(id), council(change)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
    }
    assert!(!api.councils.has(id, "9-1-a1", HEAD));
    let (status, _) = answer(
        &api,
        Worker::Council(id),
        council(|body| body["token"] = "ghs_x".into()),
    )
    .await;
    assert!(status.is_client_error());
}

mod council_list {
    use super::*;

    #[tokio::test]
    async fn a_start_with_any_number_of_seats_and_several_on_a_lens_is_taken() {
        for lenses in [
            vec!["correctness"],
            vec!["correctness", "correctness", "intent"],
            vec!["intent"; 12],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = parked(dir.path());
            let seats: Vec<Value> = lenses
                .iter()
                .map(|lens| serde_json::json!({"lens": lens, "model": "opus", "effort": "high"}))
                .collect();
            let body = council(|body| body["seats"] = seats.into());

            let (status, said) = answer(&api, Worker::Council(id), body).await;

            assert_eq!(status, StatusCode::ACCEPTED, "{lenses:?}: {said}");
            assert!(api.councils.has(id, "9-1-a1", HEAD));
        }
    }

    fn a_result_of(seats: usize, words: usize) -> Value {
        let verdict = |seat: usize| {
            let findings: Vec<Value> = (0..20)
                .map(|n| {
                    serde_json::json!({
                        "id": format!("c{}", seat * 20 + n + 1), "text": "x".repeat(words)
                    })
                })
                .collect();
            serde_json::json!({
                "ready": false, "win": "high", "risk": "low", "findings": findings
            })
        };
        let seats: Vec<Value> = (0..seats)
            .map(|seat| {
                serde_json::json!({
                    "lens": "correctness", "model": "opus", "effort": "high",
                    "turn_one": verdict(seat).to_string(),
                    "turn_two": verdict(seat).to_string(),
                    "verdicts": [verdict(seat), verdict(seat)]
                })
            })
            .collect();
        serde_json::json!({
            "state": "done", "clean_pass": false, "seats": seats, "next_free": 241
        })
    }

    async fn read_back(outcome: &Value) -> (usize, Value) {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        let text = format!("head {head}\nrun 9-1-a1\n{outcome}\n");
        std::fs::write(worktree.join(RESULT), &text).unwrap();
        let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        (text.len(), serde_json::from_str(&said).unwrap())
    }

    #[tokio::test]
    async fn a_result_of_many_seats_at_the_finding_limit_is_read_back_whole() {
        for (seats, over) in [(12, 256 * 1024), (60, 2 * 1024 * 1024)] {
            let (size, said) = read_back(&a_result_of(seats, 500)).await;

            assert!(size > over, "{size}");
            assert_eq!(said["state"], "done", "{seats}");
            assert_eq!(said["seats"].as_array().unwrap().len(), seats);
        }
    }

    #[test]
    fn a_kept_result_over_the_carry_limit_could_not_run_and_a_smaller_one_is_unchanged() {
        let saying = |bytes: usize| CouncilReviewRead::CouldNotRun {
            kind: CouncilNoRun::NoVerdict,
            reason: "x".repeat(bytes),
            quoted: None,
            turn: Some(1),
        };
        let limit = crate::api::carry::CARRIED_FILE;

        assert_eq!(carried_whole(saying(limit - 200)), saying(limit - 200));
        assert_eq!(carried_whole(saying(limit)), result_too_large());
    }

    #[tokio::test]
    async fn a_result_too_large_to_read_back_could_not_run_and_is_not_lost() {
        let (_, said) = read_back(&a_result_of(2, 256 * 1024)).await;

        assert_eq!(
            said,
            serde_json::json!({
                "state": "could_not_run", "kind": "unprepared",
                "reason": "the council's result is too large to read back",
                "quoted": ""
            })
        );
    }

    #[tokio::test]
    async fn a_result_kept_in_memory_is_held_to_the_same_size() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());
        let read = async |outcome: Value| {
            let size = outcome.to_string().len();
            let kept = serde_json::from_value(outcome).unwrap();
            api.councils.hold(id, "9-1-a1", HEAD, kept);
            let (status, said) =
                answer(&api, Worker::CouncilState(id), state("9-1-a1", HEAD)).await;
            assert_eq!(status, StatusCode::OK);
            (size, serde_json::from_str::<Value>(&said).unwrap())
        };

        let (size, said) = read(a_result_of(1, 500)).await;
        assert!(size < crate::api::carry::CARRIED_FILE, "{size}");
        assert_eq!(said["state"], "done");

        let (size, said) = read(a_result_of(1, 64 * 1024)).await;
        assert!(size > crate::api::carry::CARRIED_FILE, "{size}");
        assert_eq!(
            said,
            serde_json::json!({
                "state": "could_not_run", "kind": "unprepared",
                "reason": "the council's result is too large to read back",
                "quoted": ""
            })
        );
    }
}

#[tokio::test]
async fn the_state_with_no_review_is_lost_and_a_bad_commit_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (_, head) = a_repo_in(&api, id).await;

    let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap(),
        serde_json::json!({"state": "lost"})
    );
    let (status, _) = answer(&api, Worker::CouncilState(id), state("9-1-a1", "HEAD")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = answer(&api, Worker::CouncilState(id), state("two words", &head)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = answer(
        &api,
        Worker::CouncilState(id),
        Bytes::from(serde_json::json!({ "commit": head }).to_string()),
    )
    .await;
    assert!(status.is_client_error());
}

#[tokio::test]
async fn a_result_that_names_the_head_is_read_back_and_one_for_another_head_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    let outcome = serde_json::json!({
        "state": "could_not_run", "kind": "timed_out", "reason": "turn 1", "turn": 1
    });
    std::fs::write(
        worktree.join(RESULT),
        format!("head {head}\nrun 9-1-a1\n{outcome}\n"),
    )
    .unwrap();

    let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(serde_json::from_str::<Value>(&said).unwrap(), outcome);
    let (_, said) = answer(&api, Worker::CouncilState(id), state("9-1-a2", &head)).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap()["state"],
        "lost"
    );

    std::fs::write(
        worktree.join(RESULT),
        format!("head {BASE}\nrun 9-1-a1\n{outcome}\n"),
    )
    .unwrap();
    let (_, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap()["state"],
        "lost"
    );
}

#[tokio::test]
async fn the_state_answer_hides_a_secret_in_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    let outcome = serde_json::json!({
        "state": "waits", "reason": "see https://bot:pw0123@github.com/a"
    });
    std::fs::write(
        worktree.join(RESULT),
        format!("head {head}\nrun 9-1-a1\n{outcome}\n"),
    )
    .unwrap();

    let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    assert!(!said.contains("pw0123"), "{said}");
}

#[tokio::test]
async fn stopping_a_review_forgets_it_and_ends_no_factory_session_of_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = parked(dir.path());
    answer(&api, Worker::Council(id), council(|_| {})).await;
    let ended = api.sessions.factory_ends(id);

    let (status, said) = answer(&api, Worker::CouncilStop(id), Bytes::new()).await;

    assert!(status.is_success(), "{status} {said}");
    assert!(!api.councils.has(id, "9-1-a1", HEAD));
    assert_eq!(api.sessions.factory_ends(id), ended);
}

#[tokio::test]
async fn ending_the_workspace_stops_its_review() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = parked(dir.path());
    answer(&api, Worker::Council(id), council(|_| {})).await;
    assert!(api.councils.has(id, "9-1-a1", HEAD));

    let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    assert!(!api.councils.has(id, "9-1-a1", HEAD));
}

#[tokio::test]
async fn a_review_still_running_answers_running_only_for_its_run_and_head() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = parked(dir.path());
    let (_, head) = a_repo_in(&api, id).await;
    let (status, said) = answer(
        &api,
        Worker::Council(id),
        council(|body| body["head"] = head.clone().into()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");

    let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap(),
        serde_json::json!({"state": "running"})
    );

    for (run, commit) in [("9-1-a2", head.as_str()), ("9-1-a1", BASE)] {
        let (_, said) = answer(&api, Worker::CouncilState(id), state(run, commit)).await;
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap()["state"],
            "lost",
            "{run} {commit}"
        );
    }
}

#[tokio::test]
async fn a_review_the_workspace_could_not_hold_answers_could_not_run_for_its_run_and_head() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    api.councils = Councils::new(Arc::new(Unfound));
    let (_, head) = a_repo_in(&api, id).await;
    let (status, said) = answer(
        &api,
        Worker::Council(id),
        council(|body| body["head"] = head.clone().into()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    settled(&api, id, &head).await;

    let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    let read = serde_json::from_str::<Value>(&said).unwrap();
    assert_eq!(read["state"], "could_not_run", "{said}");
    assert_eq!(read["kind"], "unprepared", "{said}");
    assert_eq!(read["reason"], "no workspace", "{said}");
    let (_, said) = answer(&api, Worker::CouncilState(id), state("9-1-a2", &head)).await;
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap()["state"],
        "lost"
    );
}

mod added_lens {
    use foundry_proto::ids::LensId;
    use foundry_proto::settings::{AddedLens, CouncilLens};

    use super::super::{SeatsOpen, check_seat};
    use crate::factory::worker::CouncilSeatStart;

    #[test]
    fn a_seat_on_an_added_lens_is_taken_only_with_that_lenss_question() {
        let added = |id| AddedLens {
            id,
            name: "Security".into(),
            question: "Can a stranger reach this?".into(),
        };
        let id = LensId::random();
        let seat = |added| CouncilSeatStart {
            lens: CouncilLens::Added(id),
            provider: Default::default(),
            model: "opus".into(),
            effort: "high".into(),
            account: None,
            added,
        };
        let taken = |added| check_seat(&seat(added), SeatsOpen::BUILT).is_ok();

        assert!(taken(Some(added(id))));
        assert!(!taken(Some(added(LensId::random()))));
        assert!(!taken(None));
    }
}
