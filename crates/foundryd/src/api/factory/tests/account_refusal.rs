use super::*;

#[tokio::test]
async fn a_factory_start_refused_for_its_account_is_503_with_the_sentence_and_the_reason() {
    let said = "a@example.com hit its usage limit on box. Wait for the limit to reset.";
    let response = start_refused(SessionError::Account {
        reason: "account_at_limit",
        said: said.into(),
    })
    .into_response();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "error": said, "reason": "account_at_limit" })
    );
}

#[tokio::test]
async fn a_factory_start_refused_for_the_sandbox_is_503_with_the_sentence_and_the_reason() {
    let response = start_refused(SessionError::Sandbox("no bwrap".into())).into_response();

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body,
        serde_json::json!({ "error": "no bwrap", "reason": "sandbox_refused" })
    );
}
