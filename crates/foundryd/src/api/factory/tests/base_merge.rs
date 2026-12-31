use axum::http::StatusCode;

use super::arbiter::{answer, owned};
use super::*;

const TOKEN: &str = "ghs_baseMergeRouteToken0123456789abcdefg";

fn ask(base: &str) -> Bytes {
    Bytes::from(serde_json::json!({ "base": base }).to_string())
}

#[tokio::test]
async fn a_merge_for_a_workspace_this_machine_does_not_own_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _) = owned(dir.path());
    let id = WorkspaceId::random();
    let (status, said) = answer(&api, Worker::MergeBase(id), ask("main")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
}

#[tokio::test]
async fn a_base_that_is_no_branch_name_or_a_body_of_another_shape_is_422_and_quotes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    for body in [
        ask("--upload-pack=x"),
        ask(""),
        ask("a..b"),
        Bytes::from(serde_json::json!({ "base": "main", "token": TOKEN }).to_string()),
        Bytes::from(serde_json::json!({ "base": [TOKEN] }).to_string()),
    ] {
        let (status, said) = answer(&api, Worker::MergeBase(id), body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        assert!(!said.contains(TOKEN), "{said}");
    }
}

#[tokio::test]
async fn a_merge_in_a_workspace_the_factory_did_not_make_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (status, said) = answer(&api, Worker::MergeBase(id), ask("main")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{said}");
    assert!(
        said.contains("the workspace is not the factory's"),
        "{said}"
    );
}

#[tokio::test]
async fn a_merge_that_could_not_be_taken_back_is_answered_as_one_to_ask_for_again() {
    let Ok(again) = base_merge_refused(BaseMergeRefused::Again("half merged".into())) else {
        panic!("the coordinator was told the merge failed");
    };
    assert_eq!(again.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(again.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({ "error": "half merged", "reason": UNANSWERED })
    );
    assert!(matches!(
        base_merge_refused(BaseMergeRefused::Failed("no".into())),
        Err(ApiError::Rejected(StatusCode::CONFLICT, _))
    ));
}
