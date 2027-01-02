use std::sync::Arc;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use foundry_proto::factory::{Provider, RunId};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::settings::skill_name_ok;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{body_fits, from_peer, one_word, read, read_fields};
use crate::api::accounts::{can_run, can_start};
use crate::api::actions::conflict;
use crate::api::carry::{self, Owner, Worker};
use crate::api::council_settings::SeatsOpen;
use crate::api::hidden::{self, Unreadable, hide_strings};
use crate::api::{
    Api, ApiError, blocking, council_question, created, director_job, made_without_setup, no_route,
    on_store, unprocessable,
};
use crate::factory::Answering;
use crate::factory::file_read::{Git, ReadError, file_read};
use crate::factory::fleet::{Carrier, NOT_ROUTED, NotSent, Reach, TAIL_LIMIT};
use crate::factory::messages::{LINE_LIMIT, Message};
use crate::factory::worker::{
    CouncilNoRun, CouncilReviewRead, CouncilReviewStart, CouncilSeatStart, DirectorRead,
    DirectorStart, DirectorState, FactoryFile, FileRead, ReleaseManagerRead, ReleaseManagerStart,
    ReleaseManagerState, ReviewRead, ReviewStart, RulingRead, RulingStart, RulingState, RulingStop,
    RulingStopRead,
};
use crate::git_auth::NoToken;
use crate::plain_file::{WHOLE, is_missing_or_a_link, read_plain};
use crate::secrets::{Secrets, redact};
use crate::sessions::FactoryResumed;
use crate::sessions::SessionError;
use crate::sessions::factory::{FactoryStart, GateStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::sync::call::{Answer, CallError, UNANSWERED};
use crate::workspaces::{
    BaseMergeRefused, Checkout, FactoryTag, ReviewSetup, Setup, WorkspaceError, branch_refused,
    is_commit_id,
};

pub fn router() -> Router<Api> {
    Router::new().merge(worker())
}

const THREAD_MESSAGE_ROUTES: [&str; 2] = [
    "/api/machines/{id}/director-thread/start",
    "/api/machines/{id}/director-thread/send",
];

fn worker() -> Router<Api> {
    let mut router = Router::new();
    for path in carry::WORKER_ROUTES
        .into_iter()
        .chain(carry::RELEASE_MANAGER_ROUTES)
        .chain(carry::QUESTION_ROUTES)
        .chain([
            carry::BASE_MERGE_ROUTE,
            carry::LAST_MESSAGES_ROUTE,
            carry::MESSAGE_ROUTE,
        ])
    {
        let served = post(serve).fallback(no_route);
        let served = if THREAD_MESSAGE_ROUTES.contains(&path) {
            served.layer(DefaultBodyLimit::max(carry::CARRIED_FILE))
        } else {
            served
        };
        router = router.route(path, served);
    }
    router.route_layer(middleware::from_fn(only_carried))
}

async fn serve(State(api): State<Api>, uri: Uri, body: Bytes) -> Response {
    match carry::worker(uri.path()) {
        Some(worker) => here(&api, worker, body).await,
        None => no_route().await,
    }
}

async fn here(api: &Api, worker: Worker, body: Bytes) -> Response {
    let answered = match worker {
        Worker::Create => create(api, &body).await,
        Worker::Start(id) => start(api, id, &body).await,
        Worker::End(id) => end(api, id).await,
        Worker::File(id) => file(api, id, &body).await,
        Worker::Review(id) => review(api, id, &body).await,
        Worker::ReviewState(id) => review_state(api, id, &body).await,
        Worker::Arbiter(id) => arbiter(api, id, &body).await,
        Worker::ArbiterState(id) => arbiter_state(api, id, &body).await,
        Worker::ArbiterStop(id) => arbiter_stop(api, id).await,
        Worker::Director(id) => director(api, id, &body).await,
        Worker::DirectorState(id) => director_state(api, id, &body).await,
        Worker::ReleaseManager(id) => release_manager(api, id, &body).await,
        Worker::ReleaseManagerState(id) => release_manager_state(api, id, &body).await,
        Worker::ReleaseManagerStop(id) => release_manager_stop(api, id).await,
        Worker::MergeBase(id) => merge_base(api, id, &body).await,
        Worker::Council(id) => council(api, id, &body).await,
        Worker::CouncilState(id) => council_state(api, id, &body).await,
        Worker::CouncilStop(id) => council_stop(api, id).await,
        Worker::Message(id) => message(api, id, &body).await,
        Worker::Turn(id) => turn(api, id, &body).await,
        Worker::Resume(id) => resume(api, id, &body).await,
        Worker::Resumed(id) => resumed(api, id, &body).await,
        Worker::Tail(id) => tail(api, id).await,
        Worker::ThreadStart(machine) => director_job::start(api, machine, &body).await,
        Worker::ThreadSend(machine) => director_job::send(api, machine, &body).await,
        Worker::ThreadRead(machine) => director_job::read(api, machine, &body).await,
        Worker::ThreadEnd(machine) => director_job::end(api, machine, &body).await,
        Worker::ThreadMessage(machine) => director_job::message(api, machine, &body).await,
        Worker::QuestionStart(machine) => council_question::start(api, machine, &body).await,
        Worker::QuestionRead(machine) => council_question::read(api, machine, &body).await,
        Worker::QuestionStop(machine) => council_question::stop(api, machine, &body).await,
        Worker::ThreadLastMessages(machine) => {
            director_job::last_messages(api, machine, &body).await
        }
    };
    answered.unwrap_or_else(|error| refused(worker, error))
}

fn refused(worker: Worker, error: ApiError) -> Response {
    let (refusal, response) = error.unlogged();
    tracing::warn!(
        "worker route {worker:?} answered {}: {}",
        response.status().as_u16(),
        refusal.error.as_deref().unwrap_or_default()
    );
    response
}

async fn only_carried(request: Request, next: Next) -> Response {
    if from_peer(request.headers()) {
        next.run(request).await
    } else {
        no_route().await
    }
}

pub fn reach(api: &Api) -> Reach {
    Reach {
        store: api.store.clone(),
        peers: api.peers.clone(),
        workspaces: api.workspaces.clone(),
        carrier: Arc::new(api.clone()),
    }
}

impl Carrier for Api {
    fn call<'a>(
        &'a self,
        path: &'a str,
        body: &'a [u8],
    ) -> Answering<'a, Result<Answer, CallError>> {
        Box::pin(call(self, path, body))
    }
}

pub async fn call(api: &Api, path: &str, body: &[u8]) -> Result<Answer, CallError> {
    let Some(worker) = carry::worker(path) else {
        return Err(CallError::Refused(format!(
            "{path:?} is not a worker route"
        )));
    };
    let body = Bytes::copy_from_slice(body);
    let owner = carry::worker_owner(api, worker, &body).await.map_err(|e| {
        CallError::Refused(format!(
            "the owner could not be read: {}",
            redact(&e.to_string())
        ))
    })?;
    match owner {
        Owner::Here => {
            let response = here(api, worker, body).await;
            let status = response.status().as_u16();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap_or_default();
            Ok(Answer { status, body })
        }
        Owner::There(owner) => {
            let content_type = (!body.is_empty()).then_some("application/json");
            api.peers.call(owner, path, content_type, &body).await
        }
        Owner::Unknown => Err(CallError::Refused(format!(
            "the record of what {path} names {NOT_ROUTED}, so its owner is not known; nothing \
             was sent"
        ))),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::api) struct Sent {
    pub(in crate::api) line: String,
    #[serde(default)]
    pub(in crate::api) body: Option<String>,
}

impl Sent {
    pub(in crate::api) fn checked(self) -> Result<Message, ApiError> {
        let Sent { line, body } = self;
        if line.trim().is_empty()
            || line.chars().any(char::is_control)
            || line.chars().count() >= LINE_LIMIT
        {
            return Err(unprocessable(format!(
                "a message's line is one line of text under {LINE_LIMIT} characters, with no \
                 control character"
            )));
        }
        body_fits(body.as_deref())?;
        Ok(Message { line, body })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    machine: MachineId,
    project: ProjectId,
    name: String,
    checkout: Checkout,
    setup: Setup,
    #[serde(default)]
    tag: Option<FactoryTag>,
    #[serde(default)]
    login: Option<String>,
}

async fn create(api: &Api, body: &Bytes) -> Result<Response, ApiError> {
    let create: Create = read(body)?;
    if create.machine != api.peers.me() {
        return Ok(carry::misdirected(create.machine));
    }
    let made = api
        .workspaces
        .create_as(
            create.project,
            &create.name,
            create.checkout,
            create.setup,
            create.tag,
            create.login,
        )
        .await;
    match made {
        Ok(id) => Ok(created(id)),
        Err(e) => {
            let (workspace, message) = made_without_setup(e)?;
            Ok((
                StatusCode::CREATED,
                Json(serde_json::json!({ "id": workspace.to_string(), "error": message })),
            )
                .into_response())
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    project: ProjectId,
    #[serde(default)]
    login: Option<String>,
    model: String,
    effort: String,
    message: Sent,
    #[serde(default)]
    run: Option<RunId>,
    #[serde(default)]
    provider: Provider,
    #[serde(default)]
    comment: Option<u64>,
    #[serde(default)]
    suite_elsewhere: bool,
    #[serde(default)]
    builder: String,
}

impl Start {
    fn begun(self) -> Result<(Message, Begin), ApiError> {
        let first = self.message.checked()?;
        let begin = match self.login {
            Some(login) => Begin::Login(FactoryStart {
                builder: self.builder,
                project: self.project,
                login,
                model: self.model,
                effort: self.effort,
                run: self.run,
                suite_elsewhere: self.suite_elsewhere,
                provider: self.provider,
            }),
            None => Begin::Gate(GateStart {
                project: self.project,
                model: self.model,
                effort: self.effort,
                run: self.run,
            }),
        };
        Ok((first, begin))
    }

    fn taken_up(self) -> Result<(Message, RunId, FactoryStart), ApiError> {
        let first = self.message.checked()?;
        let (Some(login), Some(run)) = (self.login, self.run) else {
            return Err(ApiError::Rejected(
                StatusCode::BAD_REQUEST,
                "a resume names its login and the run it becomes".to_owned(),
            ));
        };
        let factory = FactoryStart {
            builder: self.builder,
            project: self.project,
            login,
            model: self.model,
            effort: self.effort,
            run: Some(run.clone()),
            suite_elsewhere: self.suite_elsewhere,
            provider: self.provider,
        };
        Ok((first, run, factory))
    }
}

fn read_start(body: &Bytes) -> Result<Start, ApiError> {
    let start: Start = read(body)?;
    can_run(start.provider)?;
    one_word("a model", &start.model)?;
    one_word("an effort", &start.effort)?;
    if !start.builder.is_empty() && !skill_name_ok(&start.builder) {
        return Err(ApiError::Rejected(
            StatusCode::BAD_REQUEST,
            "a build workflow is the name of a skill".to_owned(),
        ));
    }
    Ok(start)
}

async fn resume(api: &Api, id: SessionId, body: &Bytes) -> Result<Response, ApiError> {
    let start = read_start(body)?;
    let comment = start.comment;
    let (first, run, factory) = start.taken_up()?;
    let (sessions, workspaces) = (api.sessions.clone(), api.workspaces.clone());
    let resumed = tokio::spawn(async move {
        let starting = sessions.clone();
        let restoring = workspaces.clone();
        sessions
            .resume_factory(
                id,
                run,
                move |workspace, folder| async move {
                    Ok::<_, ApiError>(restoring.restore(workspace, folder).await?.ready())
                },
                move |resume| async move {
                    workspaces
                        .start_in(resume.workspace, move |worktree| async move {
                            can_run(resume.provider)?;
                            agent_ready(&starting, resume.provider).await?;
                            starting
                                .start_factory_resumed(&worktree, &resume, factory, first, comment)
                                .await
                                .map_err(start_refused)
                        })
                        .await
                },
            )
            .await
    })
    .await
    .map_err(SessionError::from)??;
    resume_answer(id, resumed)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskedRun {
    run: RunId,
}

async fn resumed(api: &Api, id: SessionId, body: &Bytes) -> Result<Response, ApiError> {
    let AskedRun { run } = read(body)?;
    let sessions = api.sessions.clone();
    let answer = tokio::spawn(async move { sessions.factory_resumed(id, run).await })
        .await
        .map_err(SessionError::from)??;
    match answer {
        Some(started) => resume_answer(id, started),
        None => Ok(Json(serde_json::json!({ "started": false })).into_response()),
    }
}

fn resume_answer(id: SessionId, resumed: FactoryResumed) -> Result<Response, ApiError> {
    match resumed {
        FactoryResumed::Started {
            session,
            terminal,
            comment,
        } => {
            let mut answer = serde_json::json!({
                "session": session.to_string(),
                "terminal": terminal.to_string(),
            });
            if let Some(comment) = comment {
                answer["comment"] = comment.into();
            }
            Ok(Json(answer).into_response())
        }
        FactoryResumed::Unknown => Err(ApiError::NotFound(format!(
            "no resumable factory session {id} on this machine"
        ))),
        FactoryResumed::Gone => Err(ApiError::Rejected(
            StatusCode::GONE,
            "The conversation is gone".into(),
        )),
        FactoryResumed::Unrestored(reason) => Err(conflict(redact(&reason))),
        FactoryResumed::NotTakenUp(reason) => Ok(ask_again(&reason)),
    }
}

async fn agent_ready(
    sessions: &crate::sessions::Sessions,
    provider: Provider,
) -> Result<(), ApiError> {
    if provider != Provider::Codex {
        return Ok(());
    }
    sessions
        .codex_factory_ready(None)
        .await
        .map_err(start_refused)
}

async fn start(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let start = read_start(body)?;
    let project = start.project;
    let (first, factory) = start.begun()?;
    let (sessions, store, me) = (api.sessions.clone(), api.store.clone(), api.peers.me());
    let arbiters = api.arbiters.clone();
    let started = api
        .workspaces
        .start_in(id, move |worktree| async move {
            if arbiters.busy(id) {
                return Err(conflict("a ruling runs in this workspace".to_owned()));
            }
            let running = sessions.factory_sessions_but_seats(project);
            let found = on_store(&store, move |store| {
                let mut found: Option<(u64, SessionId)> = None;
                for session in running {
                    let Some(record) = store.session(session)? else {
                        continue;
                    };
                    if record.runs_in(me, id)
                        && found.is_none_or(|(version, _)| record.version < version)
                    {
                        found = Some((record.version, record.body.id));
                    }
                }
                Ok(found.map(|(_, session)| session))
            })
            .await?;
            if let Some(session) = found {
                let gated = sessions.is_gate_session(session);
                if gated != matches!(factory, Begin::Gate(_)) {
                    return Err(conflict(
                        "a factory session of another kind already runs in this workspace"
                            .to_owned(),
                    ));
                }
                return Ok(Started::Running(session));
            }
            match factory {
                Begin::Login(factory) => {
                    agent_ready(&sessions, factory.provider).await?;
                    sessions.start_factory(id, &worktree, factory, first).await
                }
                Begin::Gate(gate) => {
                    drop_old_receipt(&worktree).await?;
                    sessions
                        .start_gate_session(id, &worktree, gate, first)
                        .await
                }
            }
            .map(Started::New)
            .map_err(start_refused)
        })
        .await?;
    Ok(match started {
        Started::New(session) => created(session),
        Started::Running(session) => {
            Json(serde_json::json!({ "id": session.to_string() })).into_response()
        }
    })
}

async fn drop_old_receipt(worktree: &std::path::Path) -> Result<(), ApiError> {
    let receipt = FactoryFile::AcReceipt.path();
    let refused = |error: std::io::Error| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{receipt} cannot be removed: {error}"),
        )
    };
    let path = worktree.join(receipt);
    let folder = match tokio::fs::symlink_metadata(path.parent().unwrap_or(worktree)).await {
        Ok(folder) => folder,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(refused(error)),
    };
    if !folder.is_dir() {
        return Ok(());
    }
    crate::removal::gone(tokio::fs::remove_file(path).await).map_err(refused)
}

enum Begin {
    Login(FactoryStart),
    Gate(GateStart),
}

enum Started {
    New(SessionId),
    Running(SessionId),
}

pub(in crate::api) fn start_refused(e: SessionError) -> ApiError {
    let status = match &e {
        SessionError::NoToken(NoToken::Unset { .. }) | SessionError::BodyWithoutPath => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        SessionError::Ended => StatusCode::CONFLICT,
        _ => return e.into(),
    };
    ApiError::Rejected(status, e.to_string())
}

async fn end(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    api.stop_jobs(id);
    api.sessions.end_factory(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewAsk {
    project: ProjectId,
    model: String,
    effort: String,
    review: ReviewSetup,
}

async fn review(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReviewAsk = read_fields(body, "project, model, effort and review")?;
    one_word("a model", &ask.model)?;
    one_word("an effort", &ask.effort)?;
    if ask.review.token.is_empty() {
        return Err(unprocessable(
            "the review came with no GitHub token".to_owned(),
        ));
    }
    if !is_commit_id(&ask.review.head) {
        return Err(unprocessable("review.head is not a commit sha".to_owned()));
    }
    owned_here(api, id).await?;
    if api.rounds.has(id, &ask.review.head, ask.review.k) {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    api.rounds.stop(id);
    api.arbiters.stop(id);
    api.sessions.end_factory(id).await?;
    api.workspaces
        .start_in(id, move |worktree| async move {
            for stale in [
                crate::workspaces::REVIEW_RESULT,
                crate::workspaces::REVIEW_REVIEWED,
            ] {
                if let Err(error) =
                    crate::removal::gone(tokio::fs::remove_file(worktree.join(stale)).await)
                {
                    return Err(ApiError::Rejected(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("{stale} cannot be removed: {error}"),
                    ));
                }
            }
            Ok(())
        })
        .await?;
    api.rounds.begin(
        id,
        ReviewStart {
            project: ask.project,
            model: ask.model,
            effort: ask.effort,
            review: ask.review,
        },
    );
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewStateAsk {
    commit: String,
}

async fn review_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReviewStateAsk = read_fields(body, "commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    let mut read = api.rounds.read(id, &ask.commit);
    if !api.rounds.holds(id, &ask.commit) && posted(api, id, ask.commit).await? {
        read = ReviewRead::from(crate::factory::worker::ReviewState::Done);
    }
    Ok(Json(read).into_response())
}

const RULING_FIELDS: &str = "project, effort, token, login, repo, pull_request, issue_body, \
     title, pull_request_body, findings, message, base, head, run and unseen_commits";

async fn arbiter(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: RulingStart = read_fields(body, RULING_FIELDS)?;
    one_word("an effort", &ask.effort)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if !is_commit_id(&ask.base) {
        return Err(unprocessable("base is not a commit sha".to_owned()));
    }
    if crate::api::arbiter::run_name(&ask.repo, &ask.run).is_none() {
        return Err(unprocessable(
            "run is not an arbiter run of the repo, such as 9-1-a1".to_owned(),
        ));
    }
    if crate::api::arbiter::disputed_ids(&ask.findings).is_none() {
        return Err(unprocessable(
            "findings is not one or more finding lines".to_owned(),
        ));
    }
    owned_here(api, id).await?;
    if api.arbiters.has(id, &ask.run, &ask.head) {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    api.arbiters.stop(id);
    api.rounds.stop(id);
    api.sessions.end_factory(id).await?;
    if !api.arbiters.begin(id, ask) {
        return Err(conflict(crate::factory::arbiter::RULING_STOPPED.to_owned()));
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn arbiter_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReviewStateAsk = read_fields(body, "commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    let running = api.arbiters.running(id, &ask.commit);
    let found = result_in_worktree(api, id, FactoryFile::ArbiterResult, &ask.commit).await?;
    let mut read = RulingRead::from(if running {
        RulingState::Running
    } else {
        RulingState::Lost
    });
    if let Some(found) = found {
        read.head = found.head;
        read.status = found.status;
        if !running
            && let Some(text) = found
                .text
                .filter(|text| crate::api::session_job::names_head(text, &ask.commit))
        {
            let (text, transcript) = crate::api::arbiter::without_transcript(&text);
            read.state = RulingState::Done;
            read.result = Some(text);
            read.transcript = transcript;
        }
    }
    hidden_state(api, read, "the ruling").await
}

async fn arbiter_stop(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    let stop = api.arbiters.stop_ruling(id);
    if stop == RulingStop::BeforePost {
        api.sessions.end_factory(id).await?;
    }
    Ok(Json(RulingStopRead { stop }).into_response())
}

const DIRECTOR_FIELDS: &str = "run, project, effort, head and request";

async fn director(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: DirectorStart = read_fields(body, DIRECTOR_FIELDS)?;
    one_word("an effort", &ask.effort)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if !crate::api::director::director_run(&ask.run) {
        return Err(unprocessable(
            "run is not a director run, such as 9-1-d1".to_owned(),
        ));
    }
    owned_here(api, id).await?;
    if !api.directors.has(id, &ask.run, &ask.head) {
        api.directors.begin(id, ask);
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectorStateAsk {
    run: String,
    commit: String,
}

async fn director_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: DirectorStateAsk = read_fields(body, "run and commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    if !crate::api::director::director_run(&ask.run) {
        return Err(unprocessable(
            "run is not a director run, such as 9-1-d1".to_owned(),
        ));
    }
    let running = api.directors.running(id, &ask.run, &ask.commit);
    let found = result_in_worktree(api, id, FactoryFile::DirectorResult, &ask.commit).await?;
    let mut read = DirectorRead::from(if running {
        DirectorState::Running
    } else {
        DirectorState::Lost
    });
    if let Some(found) = found {
        read.head = found.head;
        read.status = found.status;
        if !running
            && let Some(result) = found
                .text
                .and_then(|text| crate::api::director::read_result(&text, &ask.run, &ask.commit))
        {
            read.state = DirectorState::Done { result };
        }
    }
    hidden_state(api, read, "the director").await
}

const RELEASE_MANAGER_FIELDS: &str = "project, effort, head, waiting, testing and note";

async fn release_manager(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReleaseManagerStart = read_fields(body, RELEASE_MANAGER_FIELDS)?;
    one_word("an effort", &ask.effort)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if ask.waiting.is_empty() && ask.note.is_none() {
        return Err(unprocessable("no pull request is waiting".to_owned()));
    }
    owned_here(api, id).await?;
    if !api.release_managers.has(id, &ask.head) {
        api.release_managers.begin(id, ask);
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BaseMergeAsk {
    base: String,
}

async fn merge_base(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: BaseMergeAsk = read_fields(body, "base")?;
    if branch_refused(&ask.base) {
        return Err(unprocessable("base is not a branch name".to_owned()));
    }
    owned_here(api, id).await?;
    match api.workspaces.merge_base(id, &ask.base).await {
        Ok(merged) => hidden_state(api, merged, "the base merge").await,
        Err(refused) => base_merge_refused(refused),
    }
}

fn base_merge_refused(refused: BaseMergeRefused) -> Result<Response, ApiError> {
    match refused {
        BaseMergeRefused::Again(reason) => Ok(ask_again(&reason)),
        BaseMergeRefused::Failed(reason) => Err(conflict(reason)),
    }
}

fn ask_again(reason: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({ "error": redact(reason), "reason": UNANSWERED })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseManagerStateAsk {
    commit: String,
}

async fn release_manager_state(
    api: &Api,
    id: WorkspaceId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let ask: ReleaseManagerStateAsk = read_fields(body, "commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    let running = api.release_managers.running(id, &ask.commit);
    let found = result_in_worktree(api, id, FactoryFile::ReleaseManagerResult, &ask.commit).await?;
    let mut read = ReleaseManagerRead::from(if running {
        ReleaseManagerState::Running
    } else {
        ReleaseManagerState::Lost
    });
    if let Some(found) = found {
        read.head = found.head;
        read.status = found.status;
        if !running
            && let Some(result) = found
                .text
                .and_then(|text| crate::api::release_manager::read_result(&text, &ask.commit))
        {
            read.state = ReleaseManagerState::Done { result };
        }
    }
    hidden_state(api, read, "the release manager").await
}

async fn release_manager_stop(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    api.release_managers.stop(id);
    api.sessions.end_factory(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

const COUNCIL_FIELDS: &str = "project, repo, pull_request, run, review, base, head, \
     issue_body, title, pull_request_body, findings, closed, next_free and seats";

async fn owned_here(api: &Api, id: WorkspaceId) -> Result<(), ApiError> {
    let me = api.peers.me();
    let owned = on_store(&api.store, move |store| store.workspace(id))
        .await?
        .is_some_and(|record| record.owner == me);
    if !owned {
        return Err(ApiError::NotFound(format!("no workspace {id} here")));
    }
    Ok(())
}

fn check_seat(seat: &CouncilSeatStart, open: SeatsOpen) -> Result<(), ApiError> {
    if !seat.knows_its_lens() {
        return Err(unprocessable(
            "a council seat names a lens this build does not know".to_owned(),
        ));
    }
    if let Some(why) = open.shut(seat.provider) {
        return Err(unprocessable(why.to_owned()));
    }
    can_start(seat.provider)?;
    one_word("a model", &seat.model)?;
    if seat.provider == Provider::Antigravity && seat.effort.is_empty() {
        return Ok(());
    }
    one_word("an effort", &seat.effort)
}

async fn council(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: CouncilReviewStart = read_fields(body, COUNCIL_FIELDS)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if !is_commit_id(&ask.base) {
        return Err(unprocessable("base is not a commit sha".to_owned()));
    }
    if crate::api::council_review::run_name(&ask.repo, &ask.run).is_none() {
        return Err(unprocessable(
            "run is not a review run of the repo, such as 9-1-a1".to_owned(),
        ));
    }
    if ask.seats.is_empty() {
        return Err(unprocessable("seats holds no seat".to_owned()));
    }
    for seat in &ask.seats {
        check_seat(seat, SeatsOpen::BUILT)?;
    }
    if ask.next_free == 0 {
        return Err(unprocessable("next_free is not above 0".to_owned()));
    }
    owned_here(api, id).await?;
    if !api.councils.has(id, &ask.run, &ask.head) {
        api.councils.begin(id, ask);
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CouncilStateAsk {
    run: String,
    commit: String,
}

async fn council_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: CouncilStateAsk = read_fields(body, "run and commit")?;
    one_word("a run", &ask.run)?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    owned_here(api, id).await?;
    let read = if api.councils.running(id, &ask.run, &ask.commit) {
        CouncilReviewRead::Running
    } else if let Some(read) = api.councils.remembered(id, &ask.run, &ask.commit) {
        read
    } else {
        let file = FactoryFile::CouncilResult;
        let found = result_in_worktree(api, id, file, &ask.commit)
            .await?
            .unwrap_or_default();
        if found.too_large.iter().any(|path| path == file.path()) {
            result_too_large()
        } else {
            found
                .text
                .and_then(|text| {
                    crate::api::council_review::read_result(&text, &ask.run, &ask.commit)
                })
                .unwrap_or(CouncilReviewRead::Lost)
        }
    };
    hidden_state(api, carried_whole(read.redacted()), "the council review").await
}

fn result_too_large() -> CouncilReviewRead {
    CouncilReviewRead::CouldNotRun {
        kind: CouncilNoRun::Unprepared,
        reason: "the council's result is too large to read back".to_owned(),
        quoted: Some(String::new()),
        turn: None,
    }
}

fn carried_whole(read: CouncilReviewRead) -> CouncilReviewRead {
    let size = serde_json::to_vec(&read).map_or(usize::MAX, |bytes| bytes.len());
    if size > crate::api::carry::CARRIED_FILE {
        return result_too_large();
    }
    read
}

async fn council_stop(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    api.councils.stop(id);
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn result_in_worktree(
    api: &Api,
    id: WorkspaceId,
    file: FactoryFile,
    commit: &str,
) -> Result<Option<FileRead>, ApiError> {
    let commit = commit.to_owned();
    let found = api
        .workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(file_read(&Git::new(), &worktree, file, &commit, usize::MAX).await)
        })
        .await;
    match found {
        Ok(Ok(found)) => Ok(Some(found)),
        Ok(Err(ReadError::BadCommit)) | Err(ApiError::Workspace(WorkspaceError::Unknown(_))) => {
            Ok(None)
        }
        Ok(Err(ReadError::Failed(why))) => Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            why.to_owned(),
        )),
        Err(error) => Err(error),
    }
}

async fn hidden_state(api: &Api, read: impl Serialize, whose: &str) -> Result<Response, ApiError> {
    let value = serde_json::to_value(read).map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{whose}'s state could not be answered: {e}"),
        )
    })?;
    let secrets = api.secrets.clone();
    let value = blocking(move || hidden_files(value, secrets.as_deref())).await??;
    Ok(Json(value).into_response())
}

async fn posted(api: &Api, id: WorkspaceId, commit: String) -> Result<bool, ApiError> {
    api.workspaces
        .start_in(id, move |worktree| async move {
            let path = crate::workspaces::REVIEW_RESULT;
            match read_plain(&worktree, path, WHOLE).await {
                Ok(plain) => Ok(crate::factory::review::parse(&plain.head)
                    .is_some_and(|file| file.commit.eq_ignore_ascii_case(&commit))),
                Err(error) if is_missing_or_a_link(&error) => Ok(false),
                Err(error) => Err(ApiError::Rejected(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{path} cannot be read: {error}"),
                )),
            }
        })
        .await
        .or_else(|error| match error {
            ApiError::Workspace(WorkspaceError::Unknown(_)) => Ok(false),
            error => Err(error),
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileAsk {
    path: String,
    commit: String,
}

fn factory_file_named(path: &str) -> Option<FactoryFile> {
    [FactoryFile::AcReceipt, FactoryFile::ReviewResult]
        .into_iter()
        .find(|file| file.path() == path)
}

async fn file(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: FileAsk = read(body)?;
    let Some(file) = factory_file_named(&ask.path) else {
        return Err(ApiError::Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            "path is not a factory file this route reads".to_owned(),
        ));
    };
    if !is_commit_id(&ask.commit) {
        return Err(ApiError::Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            "commit is not a commit sha".to_owned(),
        ));
    }
    owned_here(api, id).await?;
    let commit = ask.commit;
    let found = api
        .workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(
                file_read(
                    &Git::new(),
                    &worktree,
                    file,
                    &commit,
                    crate::api::carry::CARRIED_FILE,
                )
                .await,
            )
        })
        .await?
        .map_err(|e| match e {
            ReadError::BadCommit => ApiError::Rejected(
                StatusCode::UNPROCESSABLE_ENTITY,
                "commit is not a commit of this workspace".to_owned(),
            ),
            ReadError::Failed(why) => {
                ApiError::Rejected(StatusCode::SERVICE_UNAVAILABLE, why.to_owned())
            }
        })?;
    let value = serde_json::to_value(found).map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the file read could not be answered: {e}"),
        )
    })?;
    let secrets = api.secrets.clone();
    let value = blocking(move || hidden_files(value, secrets.as_deref())).await??;
    Ok(Json(value).into_response())
}

fn hidden_files(mut value: Value, secrets: Option<&dyn Secrets>) -> Result<Value, ApiError> {
    secrets
        .ok_or(Unreadable)
        .and_then(hidden::hider)
        .and_then(|hider| hide_answer(&mut value, &|text| hider.hide(text)))
        .map(|()| value)
        .map_err(|Unreadable| hidden::not_shown("answer"))
}

fn hide_answer(value: &mut Value, hide: &dyn Fn(&str) -> String) -> Result<(), Unreadable> {
    let keys: Vec<String> = value
        .get("texts")
        .and_then(Value::as_object)
        .map(|texts| texts.keys().cloned().collect())
        .unwrap_or_default();
    let mut shown = Value::Array(keys.iter().cloned().map(Value::String).collect());
    hide_strings(&mut shown, hide)?;
    if let Some(texts) = value.get_mut("texts").and_then(Value::as_object_mut) {
        for (key, hidden) in keys.iter().zip(shown.as_array().into_iter().flatten()) {
            if hidden.as_str() != Some(key.as_str()) {
                texts.remove(key);
            }
        }
    }
    hide_strings(value, hide)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sending {
    message: Sent,
    #[serde(default)]
    only_if_prompts: Option<u64>,
}

async fn message(api: &Api, id: SessionId, body: &Bytes) -> Result<Response, ApiError> {
    let send: Sending = read(body)?;
    let message = send.message.checked()?;
    match api
        .sessions
        .send_factory(id, message, send.only_if_prompts)
        .await
    {
        Ok(prompts) => Ok(Json(serde_json::json!({ "prompts": prompts })).into_response()),
        Err(refused) => Ok(not_sent(&refused)),
    }
}

fn not_sent(refused: &SendRefused) -> Response {
    let answer = NotSent::from(refused);
    if matches!(
        refused,
        SendRefused::SecretsUnreadable | SendRefused::Failed { .. }
    ) {
        tracing::warn!(
            "api: a factory message was refused or failed: {}",
            answer.error
        );
    }
    (StatusCode::CONFLICT, Json(answer)).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    turn: u64,
}

fn turn_answer(text: TurnText) -> serde_json::Value {
    let mut answer = serde_json::json!({ "message": text.message, "question": text.question });
    if let Some(api_error) = text.api_error {
        answer["api_error"] = api_error.into();
    }
    answer
}

async fn turn(api: &Api, id: SessionId, body: &Bytes) -> Result<Response, ApiError> {
    let asked: Turn = read(body)?;
    let answer = |text: TurnText| Json(turn_answer(text)).into_response();
    if let Some(text) = api.sessions.turn_text(id, asked.turn).await {
        return Ok(answer(text));
    }
    let me = api.peers.me();
    let runs = on_store(&api.store, move |store| store.session(id))
        .await?
        .is_some_and(|record| record.runs_on(me));
    if runs {
        return Ok(ApiError::NotFound(format!(
            "turn {} of factory session {id} is not written yet",
            asked.turn
        ))
        .into_response());
    }
    if let Some(text) = api.sessions.turn_text(id, asked.turn).await {
        return Ok(answer(text));
    }
    Err(ApiError::Rejected(
        StatusCode::GONE,
        format!(
            "factory session {id} does not run here, so its turn {} will not be written",
            asked.turn
        ),
    ))
}

async fn tail(api: &Api, id: TerminalId) -> Result<Response, ApiError> {
    let me = api.peers.me();
    let a_setup = on_store(&api.store, move |store| {
        let Some(terminal) = store.terminal(id)?.filter(|record| record.owner == me) else {
            return Ok(false);
        };
        Ok(store
            .workspace(terminal.body.workspace)?
            .is_some_and(|workspace| workspace.owner == me && workspace.body.setup == Some(id)))
    })
    .await?;
    if !a_setup {
        return Err(ApiError::NotFound(format!(
            "terminal {id} is no workspace's setup here: only a setup's tail is read, and a \
             session is read through its turns"
        )));
    }
    let fetched = api.terminals.tail(id, 2 * TAIL_LIMIT).await?;
    let text = shown_tail(&fetched);
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        text,
    )
        .into_response())
}

fn shown_tail(fetched: &str) -> String {
    crate::tail::tail_bytes(&redact(fetched), TAIL_LIMIT).to_owned()
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/review_session.rs"]
pub(in crate::api) mod review_session;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/arbiter.rs"]
mod arbiter;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/director.rs"]
mod director;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/account_refusal.rs"]
mod account_refusal;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/gone_and_not_routed.rs"]
mod gone_and_not_routed;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/workspace_owned_elsewhere.rs"]
mod workspace_owned_elsewhere;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/the_owner_of_a_deleted_session.rs"]
mod the_owner_of_a_deleted_session;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/refusal_log.rs"]
mod refusal_log;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/council_review_routes.rs"]
mod council_review_routes;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/release_manager.rs"]
mod release_manager;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/director_thread_body.rs"]
mod director_thread_body;

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/base_merge.rs"]
mod base_merge;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
