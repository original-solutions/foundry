use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::response::{IntoResponse as _, Response};
use foundry_proto::director_thread::CouncilVote;
use foundry_proto::factory::Provider;
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use futures::FutureExt as _;
use tokio::time::Instant;

use super::council_review::{CouncilHost, Hosted, instructs};
use super::factory::read_fields;
use super::seat_turns::{LOOK_EVERY, NoRun, TURN_LIMIT, Turns, Words, snapshot, unchanged};
use super::session_job::Failed;
use super::{Api, ApiError, carry, unprocessable};
use crate::factory::director_thread::question::{
    self, QuestionAsk, QuestionMember, QuestionRead, QuestionStart,
};
use crate::factory::messages::Message;
use crate::lock::lock;
use crate::seats::{Refused, Seats};
use crate::secrets::redact;
use crate::sessions::factory::CouncilStart;
use crate::workspaces::{Checkout, Setup, Workspaces};

const KEPT: &str = "council-questions";
const NAME: &str = "council-question";
const KEPT_FOR: Duration = Duration::from_secs(24 * 60 * 60);
const CAP_LIMIT: Duration = Duration::from_secs(50 * 60);
const STOPPED: &str = "The question was stopped.";
const BROKE_OFF: &str = "The council broke off inside the daemon; its log says where.";
const NO_MEMBER: &str = "The council has no member.";

const WORDS: Words = Words {
    seat: "member",
    cap: "the council did not answer within 50 minutes",
    retry: "The last turn was cut off by an API error, so its response may be incomplete. Carry on from where it stopped, and end your answer with the CHOICE and WHY lines.",
};

struct Job {
    read: QuestionRead,
    stopped: Arc<AtomicBool>,
    finished: Option<Instant>,
}

#[derive(Clone, Default)]
struct Jobs(Arc<Mutex<HashMap<String, Job>>>);

impl Jobs {
    fn begin<Fut>(&self, key: &str, work: impl FnOnce(Arc<AtomicBool>) -> Fut) -> QuestionRead
    where
        Fut: Future<Output = QuestionRead> + Send + 'static,
    {
        let stopped = Arc::new(AtomicBool::new(false));
        {
            let mut jobs = lock(&self.0);
            jobs.retain(|_, job| job.finished.is_none_or(|at| at.elapsed() < KEPT_FOR));
            if let Some(job) = jobs.get(key)
                && (matches!(job.read, QuestionRead::Answered { .. })
                    || !(matches!(job.read, QuestionRead::Waits { .. })
                        || job.stopped.load(Ordering::Relaxed)))
            {
                return job.read.clone();
            }
            jobs.insert(
                key.to_owned(),
                Job {
                    read: QuestionRead::Running,
                    stopped: stopped.clone(),
                    finished: None,
                },
            );
        }
        let work = AssertUnwindSafe(work(stopped.clone())).catch_unwind();
        let jobs = self.0.clone();
        let key = key.to_owned();
        tokio::spawn(async move {
            let read = work
                .await
                .unwrap_or_else(|_| could(BROKE_OFF.to_owned(), Vec::new()));
            if let Some(job) = lock(&jobs).get_mut(&key)
                && Arc::ptr_eq(&job.stopped, &stopped)
            {
                job.read = read;
                job.finished = Some(Instant::now());
            }
        });
        QuestionRead::Running
    }

    fn read(&self, key: &str) -> QuestionRead {
        lock(&self.0)
            .get(key)
            .map_or(QuestionRead::Unknown, |job| job.read.clone())
    }

    fn stop(&self, key: &str) -> QuestionRead {
        let jobs = lock(&self.0);
        let Some(job) = jobs.get(key) else {
            return QuestionRead::Unknown;
        };
        job.stopped.store(true, Ordering::Relaxed);
        job.read.clone()
    }
}

#[derive(Clone)]
pub(crate) struct Questions {
    workspaces: Arc<Workspaces>,
    host: Arc<dyn CouncilHost>,
    kept: PathBuf,
    jobs: Jobs,
}

impl Questions {
    pub(crate) fn new(workspaces: Arc<Workspaces>, host: Arc<dyn CouncilHost>) -> Self {
        let questions = Self {
            kept: workspaces.data_dir().join(KEPT),
            workspaces,
            host,
            jobs: Jobs::default(),
        };
        let left = left_over(&questions.kept);
        if !left.is_empty()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let questions = questions.clone();
            runtime.spawn(async move {
                for workspace in left {
                    questions.put_away(workspace).await;
                }
            });
        }
        questions
    }

    fn begin(&self, start: QuestionStart) -> QuestionRead {
        let questions = self.clone();
        let key = start.key.clone();
        self.jobs.begin(&key, |stopped| async move {
            questions.run(start, stopped).await
        })
    }

    async fn run(&self, start: QuestionStart, stopped: Arc<AtomicBool>) -> QuestionRead {
        let changes = match self.changes(&start).await {
            Ok(changes) => changes,
            Err(why) => return could(why, Vec::new()),
        };
        let workspace = match self.workspace(&start).await {
            Ok(workspace) => workspace,
            Err(why) => return could(why, Vec::new()),
        };
        let worktree = self
            .workspaces
            .start_in(
                workspace,
                |worktree| async move { Ok::<_, Failed>(worktree) },
            )
            .await;
        let read = match worktree {
            Ok(worktree) => {
                let asking = Asking {
                    workspace,
                    start,
                    host: self.host.clone(),
                    look_every: LOOK_EVERY,
                    turn_limit: TURN_LIMIT,
                    cap: CAP_LIMIT,
                };
                match followed(&worktree, changes).await {
                    Ok(()) => asking.run(&worktree, &stopped).await,
                    Err(why) => could(why, Vec::new()),
                }
            }
            Err(failed) => could(failed.said(STOPPED), Vec::new()),
        };
        self.put_away(workspace).await;
        read
    }

    async fn changes(&self, start: &QuestionStart) -> Result<Option<Changes>, String> {
        let follows = start
            .members
            .iter()
            .any(|member| member.provider == Provider::Antigravity);
        let Some(head) = start.commit.clone().filter(|_| follows) else {
            return Ok(None);
        };
        let base = self
            .workspaces
            .head_commit(start.project)
            .await
            .map_err(|error| uncopied(&error.to_string()))?;
        Ok(Some(Changes { base, head }))
    }

    async fn workspace(&self, start: &QuestionStart) -> Result<WorkspaceId, String> {
        let said = |error: String| uncopied(&error);
        let sha = match &start.commit {
            Some(commit) => commit.clone(),
            None => self
                .workspaces
                .head_commit(start.project)
                .await
                .map_err(|error| said(error.to_string()))?,
        };
        let workspace = self
            .workspaces
            .create_with(
                start.project,
                NAME,
                Checkout::Commit { sha },
                Setup::Commands {
                    commands: Vec::new(),
                    limit_secs: 0,
                },
                None,
            )
            .await
            .map_err(|error| said(error.to_string()))?;
        if let Err(error) = keep(&self.kept, workspace).await {
            self.put_away(workspace).await;
            return Err(said(error.to_string()));
        }
        Ok(workspace)
    }

    async fn put_away(&self, workspace: WorkspaceId) {
        if let Err(error) = self.workspaces.archive(workspace, true).await
            && !matches!(error, crate::workspaces::WorkspaceError::Unknown(_))
        {
            tracing::warn!(%workspace, error = %redact(&error.to_string()), "a council question's workspace was not archived");
            return;
        }
        let file = self.kept.join(workspace.0.to_string());
        if let Err(error) = crate::removal::gone(tokio::fs::remove_file(file).await) {
            tracing::warn!(%workspace, error = %redact(&error.to_string()), "a council question's mark was not removed");
        }
    }
}

struct Changes {
    base: String,
    head: String,
}

async fn followed(worktree: &Path, changes: Option<Changes>) -> Result<(), String> {
    let Some(Changes { base, head }) = changes else {
        return Ok(());
    };
    match instructs(worktree, worktree, &base, &head).await {
        Ok(None) => Ok(()),
        Ok(Some(path)) => Err(redact(&format!(
            "The pull request changes {path}, which Antigravity would follow as an instruction, so an Antigravity member cannot vote on this finding."
        ))),
        Err(error) => Err(redact(&format!(
            "The pull request's files could not be checked for instructions Antigravity would follow: {error}"
        ))),
    }
}

fn uncopied(error: &str) -> String {
    format!(
        "The council's copy of the project could not be made: {}",
        redact(error)
    )
}

async fn keep(kept: &Path, workspace: WorkspaceId) -> std::io::Result<()> {
    tokio::fs::create_dir_all(kept).await?;
    tokio::fs::write(kept.join(workspace.0.to_string()), "").await
}

fn left_over(kept: &Path) -> Vec<WorkspaceId> {
    std::fs::read_dir(kept)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok().map(WorkspaceId))
        .collect()
}

fn could(reason: String, votes: Vec<CouncilVote>) -> QuestionRead {
    QuestionRead::CouldNotRun { reason, votes }
}

struct Asking {
    workspace: WorkspaceId,
    start: QuestionStart,
    host: Arc<dyn CouncilHost>,
    look_every: Duration,
    turn_limit: Duration,
    cap: Duration,
}

impl Asking {
    async fn run(&self, worktree: &Path, stopped: &Arc<AtomicBool>) -> QuestionRead {
        let seats = Seats::new(Hosted(self.host.clone()), STOPPED);
        let read = tokio::select! {
            read = self.ask(worktree, &seats, stopped) => read,
            () = stop_of(stopped, self.look_every) => could(STOPPED.to_owned(), Vec::new()),
        };
        seats.close().await;
        read
    }

    async fn ready(&self) -> Result<(), Refused> {
        for provider in [Provider::Codex, Provider::Grok, Provider::Antigravity] {
            let named: BTreeSet<_> = self
                .start
                .members
                .iter()
                .filter(|member| member.provider == provider)
                .map(|member| match provider {
                    Provider::Antigravity => None,
                    _ => member.account.clone(),
                })
                .collect();
            for account in named {
                self.host.provider_ready(provider, account).await?;
            }
        }
        Ok(())
    }

    async fn open(
        &self,
        worktree: &Path,
        seats: &Seats<Hosted>,
        stopped: &Arc<AtomicBool>,
    ) -> Result<Vec<SessionId>, QuestionRead> {
        let whole = tokio::fs::canonicalize(worktree)
            .await
            .map_err(|error| could(format!("The worktree is not resolved: {error}"), Vec::new()))?;
        let mut opening: Vec<(usize, &QuestionMember)> =
            self.start.members.iter().enumerate().collect();
        opening.sort_by_key(|(_, m)| matches!(m.provider, Provider::Codex | Provider::Grok));
        let mut opened = Vec::new();
        for (at, member) in opening {
            let start = CouncilStart {
                provider: member.provider,
                project: self.start.project,
                lens: None,
                added: None,
                label: member.name.clone(),
                model: member.model.clone(),
                effort: member.effort.clone(),
                account: member.account.clone(),
            };
            let brief = question::brief(&self.start, member.provider, &whole);
            let first = Message::new(question::first_line(), brief);
            match seats.open(self.workspace, start, first, stopped).await {
                Ok(session) => opened.push((at, session)),
                Err(Refused::Account(reason)) => return Err(QuestionRead::Waits { reason }),
                Err(Refused::Other(why)) => {
                    return Err(could(
                        format!("{} did not start: {}", member.name, redact(&why)),
                        Vec::new(),
                    ));
                }
            }
        }
        opened.sort_by_key(|(at, _)| *at);
        Ok(opened.into_iter().map(|(_, session)| session).collect())
    }

    async fn ask(
        &self,
        worktree: &Path,
        seats: &Seats<Hosted>,
        stopped: &Arc<AtomicBool>,
    ) -> QuestionRead {
        if self.start.members.is_empty() {
            return could(NO_MEMBER.to_owned(), Vec::new());
        }
        let before = match snapshot(worktree).await {
            Ok(seen) => seen,
            Err(why) => return could(redact(&why), Vec::new()),
        };
        match self.ready().await {
            Ok(()) => {}
            Err(Refused::Account(reason)) => return QuestionRead::Waits { reason },
            Err(Refused::Other(why)) => {
                return could(
                    format!("A member's agent is not ready: {}", redact(&why)),
                    Vec::new(),
                );
            }
        }
        let sessions = match self.open(worktree, seats, stopped).await {
            Ok(sessions) => sessions,
            Err(read) => return read,
        };
        let begun = Instant::now();
        let cap = begun + self.cap;
        let mut session_turns = vec![1; sessions.len()];
        let turns = Turns {
            host: self.host.clone(),
            look_every: self.look_every,
            turn_limit: self.turn_limit,
            words: WORDS,
        };
        let mut heard = Vec::new();
        let one = turns
            .turn(&sessions, &mut session_turns, 1, begun, cap, &mut heard)
            .await;
        let first = match self.votes(one, &heard, &[], worktree, &before, 1).await {
            Ok(first) => first,
            Err(read) => return read,
        };
        let said: Vec<(String, String)> = self
            .start
            .members
            .iter()
            .zip(&heard)
            .map(|(member, answer)| {
                let answer = answer.as_deref().unwrap_or_default();
                (member.name.clone(), redact(answer))
            })
            .collect();
        for (at, session) in sessions.iter().enumerate() {
            let body = question::follow_up(&said, at, self.start.choices);
            let message = Message::new(question::follow_up_line(), body);
            if let Err(no) = turns.send(*session, message, cap, at + 1).await {
                return could(redact(&no.reason), first);
            }
        }
        for turn in &mut session_turns {
            *turn += 1;
        }
        let two = turns
            .turn(
                &sessions,
                &mut session_turns,
                2,
                Instant::now(),
                cap,
                &mut heard,
            )
            .await;
        match self.votes(two, &heard, &first, worktree, &before, 2).await {
            Ok(votes) => QuestionRead::Answered { votes },
            Err(read) => read,
        }
    }

    async fn votes(
        &self,
        turn: Result<Vec<String>, NoRun>,
        heard: &[Option<String>],
        earlier: &[CouncilVote],
        worktree: &Path,
        before: &[u8],
        number: u64,
    ) -> Result<Vec<CouncilVote>, QuestionRead> {
        let mut silent = None;
        let mut votes = Vec::new();
        for (at, member) in self.start.members.iter().enumerate() {
            let said = heard.get(at).and_then(Option::as_deref).unwrap_or_default();
            match question::answer(&redact(said), self.start.choices) {
                Some(answer) => votes.push(CouncilVote {
                    member: member.name.clone(),
                    provider: member.provider,
                    model: member.model.clone(),
                    choice: answer.choice,
                    why: answer.why,
                }),
                None => {
                    silent.get_or_insert(&member.name);
                    votes.extend(earlier.get(at).cloned());
                }
            }
        }
        if let Err(no) = turn {
            return Err(could(redact(&no.reason), votes));
        }
        if let Err(no) = unchanged(worktree, before, number).await {
            return Err(could(redact(&no.reason), votes));
        }
        match silent {
            Some(name) => Err(could(
                format!("{name} ended turn {number} without a choice and a reason."),
                votes,
            )),
            None => Ok(votes),
        }
    }
}

async fn stop_of(stopped: &AtomicBool, every: Duration) {
    while !stopped.load(Ordering::Relaxed) {
        tokio::time::sleep(every).await;
    }
}

pub(super) async fn start(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let start: QuestionStart = read_fields(body, "a council question")?;
    if machine != api.peers.me() {
        return Ok(carry::misdirected(machine));
    }
    if start.members.len() < 2 || start.choices < 2 {
        return Err(unprocessable(
            "a council question needs two members and two choices".to_owned(),
        ));
    }
    Ok(Json(api.questions.begin(start)).into_response())
}

pub(super) async fn read(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let ask: QuestionAsk = read_fields(body, "a council question's key")?;
    if machine != api.peers.me() {
        return Ok(carry::misdirected(machine));
    }
    Ok(Json(api.questions.jobs.read(&ask.key)).into_response())
}

pub(super) async fn stop(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let ask: QuestionAsk = read_fields(body, "a council question's key")?;
    if machine != api.peers.me() {
        return Ok(carry::misdirected(machine));
    }
    Ok(Json(api.questions.jobs.stop(&ask.key)).into_response())
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "council_question_tests.rs"]
mod tests;
