use super::*;

#[tokio::test]
async fn a_call_whose_owner_is_not_known_is_refused_with_the_not_routed_words() {
    let dir = tempfile::tempdir().unwrap();
    let api = super::review_session::api(dir.path());
    let path = format!("/api/workspaces/{}/factory/end", WorkspaceId::random());
    let refused = call(&api, &path, b"").await.unwrap_err();
    let said = refused.to_string();
    assert!(matches!(refused, CallError::Refused(_)), "{said}");
    assert_eq!(
        said,
        format!(
            "the record of what {path} names has not reached this machine yet, so its \
                 owner is not known; nothing was sent"
        )
    );
    assert!(said.contains(NOT_ROUTED), "{said}");
    assert_eq!(NOT_ROUTED, "has not reached this machine yet");
}
