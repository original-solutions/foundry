use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use foundry_proto::ids::{SessionId, WorkspaceId};
use serde::Serialize;

use crate::coordinator::CoordinatorError;
use crate::factory::director_thread::acts::NO_LEASE;
use crate::factory::held::SANDBOX_REFUSED;
use crate::placement::Refusal;
use crate::secrets::redact;
use crate::sessions::SessionError;
use crate::store::StoreError;
use crate::terminals::TerminalError;
use crate::workspaces::WorkspaceError;

use super::redacted;

pub(super) enum ApiError {
    NotFound(String),
    Workspace(WorkspaceError),
    Session(SessionError),
    Terminal(TerminalError),
    Store(StoreError),
    Rejected(StatusCode, String),
    MayHaveRun(StatusCode, String),
    NoLease(String),
    Refused {
        status: StatusCode,
        message: String,
        field: Option<String>,
        runs: Vec<foundry_proto::factory::UnendedRun>,
    },
}

pub(super) fn unread_body(taker: &str, error: &serde_json::Error) -> ApiError {
    let status = if error.is_data() {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::BAD_REQUEST
    };
    ApiError::Rejected(
        status,
        format!("the body is not what {taker} takes: {error}"),
    )
}

pub(super) fn made_without_setup(error: WorkspaceError) -> Result<(WorkspaceId, String), ApiError> {
    match error {
        WorkspaceError::SetupNotStarted { workspace, .. }
        | WorkspaceError::SetupNotRecorded { workspace, .. } => {
            let message = redact(&error.to_string());
            tracing::warn!("api: {message}");
            Ok((workspace, message))
        }
        error => Err(error.into()),
    }
}

impl From<JsonRejection> for ApiError {
    fn from(e: JsonRejection) -> Self {
        Self::Rejected(e.status(), e.body_text())
    }
}

impl From<CoordinatorError> for ApiError {
    fn from(e: CoordinatorError) -> Self {
        Self::Rejected(edit_status(&e), e.to_string())
    }
}

impl From<WebSocketUpgradeRejection> for ApiError {
    fn from(e: WebSocketUpgradeRejection) -> Self {
        Self::Rejected(e.status(), e.body_text())
    }
}

pub(super) struct Body<T>(pub(super) T);

impl<T, S> FromRequest<S> for Body<T>
where
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        Ok(Self(Json::<T>::from_request(request, state).await?.0))
    }
}

impl From<WorkspaceError> for ApiError {
    fn from(e: WorkspaceError) -> Self {
        Self::Workspace(e)
    }
}

impl From<SessionError> for ApiError {
    fn from(e: SessionError) -> Self {
        Self::Session(e)
    }
}

impl From<TerminalError> for ApiError {
    fn from(e: TerminalError) -> Self {
        Self::Terminal(e)
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

fn terminal_status(e: &TerminalError) -> StatusCode {
    match e {
        TerminalError::Unknown(_) => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Blockers {
    pub(super) error: String,
    pub(super) uncommitted: Vec<String>,
    pub(super) unpushed: Vec<String>,
    pub(super) submodules: Vec<String>,
    pub(super) detached: bool,
    pub(super) factory_sessions: Vec<SessionId>,
}

impl ApiError {
    pub(crate) fn refusal(&self) -> Refusal {
        self.answer().1
    }

    fn answer(&self) -> (StatusCode, Refusal) {
        let (status, refusal) = self.said();
        if status.is_server_error() {
            tracing::warn!("api: {}", refusal.error.as_deref().unwrap_or_default());
        }
        (status, refusal)
    }

    pub(super) fn unlogged(self) -> (Refusal, Response) {
        let (status, refusal) = self.said();
        let response = self.respond(status, refusal.clone());
        (refusal, response)
    }

    fn said(&self) -> (StatusCode, Refusal) {
        let (status, message) = match self {
            Self::Workspace(WorkspaceError::Dirty(dirty)) => {
                (StatusCode::CONFLICT, dirty.to_string())
            }
            Self::Workspace(e) => (
                match e {
                    WorkspaceError::Unknown(_)
                    | WorkspaceError::UnknownCommit(_)
                    | WorkspaceError::Detached(_) => StatusCode::NOT_FOUND,
                    WorkspaceError::UnknownProject(_)
                    | WorkspaceError::UnknownBase(_)
                    | WorkspaceError::NoDefaultBase
                    | WorkspaceError::BranchRefused(_)
                    | WorkspaceError::NotACommitId(_)
                    | WorkspaceError::LoginRefused(_)
                    | WorkspaceError::UnknownCommitId(_)
                    | WorkspaceError::CheckoutUnread { .. } => StatusCode::UNPROCESSABLE_ENTITY,
                    WorkspaceError::NoToken(crate::git_auth::NoToken::Unset { .. }) => {
                        StatusCode::UNPROCESSABLE_ENTITY
                    }
                    WorkspaceError::BranchExists(_)
                    | WorkspaceError::BranchCheckedOut(_)
                    | WorkspaceError::CommitsOnlyHere { .. } => StatusCode::CONFLICT,
                    WorkspaceError::Terminal(e) => terminal_status(e),
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                },
                e.to_string(),
            ),
            Self::Session(e) => (
                match e {
                    SessionError::Terminal(e) => terminal_status(e),
                    SessionError::Refused(_)
                    | SessionError::Sandbox(_)
                    | SessionError::Account { .. } => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                },
                e.to_string(),
            ),
            Self::NotFound(message) => (StatusCode::NOT_FOUND, message.clone()),
            Self::Terminal(e) => (terminal_status(e), e.to_string()),
            Self::Store(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            Self::Rejected(status, message) | Self::MayHaveRun(status, message) => {
                (*status, message.clone())
            }
            Self::NoLease(message) => (StatusCode::CONFLICT, message.clone()),
            Self::Refused {
                status, message, ..
            } => (*status, message.clone()),
        };
        let message = redact(&message);
        let (reason, field) = match self {
            Self::Workspace(WorkspaceError::Git {
                command: "fetch", ..
            }) => (Some("git_fetch".to_owned()), None),
            Self::Workspace(WorkspaceError::GitWithStoredToken {
                command: "fetch", ..
            }) => (Some("git_fetch_token".to_owned()), None),
            Self::Session(SessionError::Account { reason, .. }) => {
                (Some((*reason).to_owned()), None)
            }
            Self::Session(SessionError::Sandbox(_)) => (Some(SANDBOX_REFUSED.to_owned()), None),
            Self::MayHaveRun(..) => (Some("may_have_run".to_owned()), None),
            Self::NoLease(..) => (Some(NO_LEASE.to_owned()), None),
            Self::Refused {
                field: Some(field), ..
            } => (None, Some(field.clone())),
            _ => (None, None),
        };
        (
            status,
            Refusal {
                error: Some(message),
                reason,
                field,
            },
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, refusal) = self.answer();
        self.respond(status, refusal)
    }
}

impl ApiError {
    fn respond(self, status: StatusCode, refusal: Refusal) -> Response {
        if let Self::Workspace(WorkspaceError::Dirty(dirty)) = &self {
            let body = Blockers {
                error: refusal.error.unwrap_or_default(),
                uncommitted: redacted(&dirty.uncommitted),
                unpushed: redacted(&dirty.unpushed),
                submodules: redacted(&dirty.submodules),
                detached: dirty.detached,
                factory_sessions: dirty.factory_sessions.clone(),
            };
            return (status, Json(body)).into_response();
        }
        let message = refusal.error.unwrap_or_default();
        match (refusal.reason, refusal.field) {
            (Some(reason), _) => (
                status,
                Json(serde_json::json!({ "error": message, "reason": reason })),
            )
                .into_response(),
            (None, Some(field)) => {
                let mut body = serde_json::json!({ "error": message, "field": field });
                if let Self::Refused { runs, .. } = &self
                    && !runs.is_empty()
                {
                    body["runs"] = serde_json::json!(runs);
                }
                (status, Json(body)).into_response()
            }
            (None, None) => error(status, message),
        }
    }
}

pub(super) fn error(status: StatusCode, message: String) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

pub(crate) fn edit_status(error: &CoordinatorError) -> StatusCode {
    match error {
        CoordinatorError::Refused { .. }
        | CoordinatorError::RefusedInFull {
            conflict: false, ..
        } => StatusCode::BAD_GATEWAY,
        CoordinatorError::Conflict { .. }
        | CoordinatorError::RefusedInFull { conflict: true, .. } => StatusCode::CONFLICT,
        CoordinatorError::NoAnswer { .. } => StatusCode::GATEWAY_TIMEOUT,
        CoordinatorError::NotLinked(_)
        | CoordinatorError::Older { .. }
        | CoordinatorError::Unsettled { .. } => StatusCode::SERVICE_UNAVAILABLE,
        CoordinatorError::Unwritable(_) | CoordinatorError::Store(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod account_refusal {
    use super::*;

    async fn answered(error: ApiError) -> (StatusCode, serde_json::Value) {
        let response = error.into_response();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn a_start_refused_for_its_account_is_503_with_the_sentence_and_the_reason() {
        for reason in [
            "account_signed_out",
            "account_at_limit",
            "account_failed",
            "no_account",
        ] {
            let said = format!("said for {reason}");
            let (status, body) = answered(ApiError::Session(SessionError::Account {
                reason,
                said: said.clone(),
            }))
            .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{reason}");
            assert_eq!(
                body,
                serde_json::json!({ "error": said, "reason": reason }),
                "{reason}"
            );
        }
    }

    #[tokio::test]
    async fn a_start_refused_for_the_sandbox_is_503_with_the_sentence_and_the_reason() {
        let (status, body) = answered(ApiError::Session(SessionError::Sandbox("no".into()))).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            body,
            serde_json::json!({ "error": "no", "reason": "sandbox_refused" })
        );
    }

    #[tokio::test]
    async fn a_plain_refusal_still_has_no_reason() {
        let (status, body) = answered(ApiError::Session(SessionError::Refused("no".into()))).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body, serde_json::json!({ "error": "no" }));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod typed_refusal {
    use super::*;
    use crate::placement::Refusal;
    use crate::workspaces::Dirty;

    async fn written(error: ApiError) -> (Refusal, Refusal) {
        let refusal = error.refusal();
        let response = error.into_response();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        (super::super::actions::read_refusal(&body), refusal)
    }

    fn said(error: &str, reason: Option<&str>, field: Option<&str>) -> Refusal {
        Refusal {
            error: Some(error.to_owned()),
            reason: reason.map(str::to_owned),
            field: field.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn a_refusal_is_what_the_route_writes_for_the_error() {
        let cases = [
            (
                ApiError::Workspace(WorkspaceError::Git {
                    command: "fetch",
                    stderr: "denied".into(),
                }),
                said("git fetch failed: denied", Some("git_fetch"), None),
            ),
            (
                ApiError::Workspace(WorkspaceError::GitWithStoredToken {
                    command: "fetch",
                    stderr: "denied".into(),
                }),
                said("git fetch failed: denied", Some("git_fetch_token"), None),
            ),
            (
                ApiError::Workspace(WorkspaceError::GitWithStoredToken {
                    command: "merge",
                    stderr: "denied".into(),
                }),
                said("git merge failed: denied", None, None),
            ),
            (
                ApiError::Session(SessionError::Account {
                    reason: "account_at_limit",
                    said: "the account is at its limit".into(),
                }),
                said(
                    "the account is at its limit",
                    Some("account_at_limit"),
                    None,
                ),
            ),
            (
                ApiError::MayHaveRun(StatusCode::BAD_GATEWAY, "it may have run".into()),
                said("it may have run", Some("may_have_run"), None),
            ),
            (
                ApiError::NoLease("no machine holds it".into()),
                said("no machine holds it", Some("no_lease"), None),
            ),
            (
                ApiError::Refused {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    message: "a model is needed".into(),
                    field: Some("model".into()),
                    runs: Vec::new(),
                },
                said("a model is needed", None, Some("model")),
            ),
            (
                ApiError::Rejected(StatusCode::BAD_REQUEST, "no".into()),
                said("no", None, None),
            ),
            (
                ApiError::Workspace(WorkspaceError::Dirty(Dirty {
                    uncommitted: vec!["a.txt".into()],
                    ..Dirty::default()
                })),
                said(
                    &redact(
                        &Dirty {
                            uncommitted: vec!["a.txt".into()],
                            ..Dirty::default()
                        }
                        .to_string(),
                    ),
                    None,
                    None,
                ),
            ),
        ];
        for (error, want) in cases {
            let (read, refusal) = written(error).await;
            assert_eq!(refusal, want);
            assert_eq!(read, refusal);
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod refusal_log {
    use super::*;
    use crate::test_log::Logged;

    #[test]
    fn a_5xx_answered_off_a_worker_route_still_logs_one_api_line_and_a_4xx_none() {
        let logged = Logged::default();
        let _capture = logged.capture();

        let refused =
            ApiError::Rejected(StatusCode::UNPROCESSABLE_ENTITY, "not this".into()).into_response();
        assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert!(logged.warnings().is_empty(), "{}", logged.text());

        let failed = ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, "it broke".into())
            .into_response();
        assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("api: it broke"), "{warnings:?}");
    }
}
