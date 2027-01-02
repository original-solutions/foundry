//! The factory start of a session, messages to it, and ending factory sessions.
//!
//! A factory session is a P1 session started with factory options ([`Inner::start`] does both):
//! Claude Code runs with `--dangerously-skip-permissions` and an `--effort`, its settings file
//! holds `skipDangerousModePermissionPrompt`.
//!
//! A message to a factory session is a line typed into its terminal and, when it has a body, a
//! file in the session's folder that the line names ([`Sessions::send_factory`]). The first
//! message of a start goes the same way. The folder is under the data dir, so a body is never in
//! the worktree. A session's turns are written by [`turns`].
//!
//! A file `factory` in the session's own folder, `<data dir>/sessions/<session>/`, marks the
//! session as a factory session and holds its project. [`Sessions::adopt`] reads the marks
//! again, so a daemon that starts again still knows its factory sessions. The sweeper removes
//! the folder, mark included, once the session has ended and its workspace is archived.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use foundry_proto::factory::{IdentityKey, Provider, RunId};
use foundry_proto::ids::{ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{GatePart, GateSession, ReviewSession};
use foundry_proto::settings::{AddedLens, CouncilLens, LensSeat, SharedSettings};
use foundry_proto::state::SessionState;
use futures::future::BoxFuture;

use super::message::Message;
use super::{
    Inner, Live, Resume, SessionError, Sessions, blocking, claude, codex, grok, has_ended, lock,
    told, turns,
};
use crate::git_auth::{self, GITHUB_WEB, GitAuth};
use crate::github_http::{Http, Method, Request};
use crate::sandbox::{SANDBOX_REASON, SandboxCheck};
use crate::secrets::redact;
use crate::skills::hub;
use crate::terminals::TerminalError;

/// The name of the mark file in a factory session's folder.
pub(super) const MARK: &str = "factory";

pub const REVIEW_EFFORT: &str = "high";
const DIRECTOR_OWNER: &str = "director";

/// The name of the file beside the mark that holds the session's workspace.
pub(super) const WORKSPACE: &str = "workspace";
pub(super) const GATE: &str = "gate";
pub(super) const COUNCIL: &str = "council";
pub(super) const TRANSCRIPT: &str = "transcript";
pub(super) const DONE: &str = "done";
pub(super) const ASKED_BY: &str = "asked-by-comment";
pub(super) const SEAT_REFUSALS: &str = "council-refused";
pub(super) const SEAT_REFUSALS_OF_CHECK: &str = "council-refused-by-check";
pub(super) const SEAT_REFUSAL: &str = "x\n";

/// The folder in a session's folder that holds the files of its messages' bodies.
const MESSAGES: &str = "messages";
const HOOK_CONFIG: &str = "hook.curl";

/// What a caller of [`Sessions::send_factory`] or [`Sessions::start_factory`] gives as the
/// `body_path` of a `messages` builder. The worker replaces every one in the line with the
/// absolute path of the file it wrote the body to, in single quotes when the path holds
/// whitespace or a quote. A message with a body whose line has none is
/// refused, since nothing would name the file. A message with no body writes no file, and its
/// line is typed as it is.
pub const BODY_PATH: &str = "{body}";

/// How often the sweeper looks for factory sessions whose workspace was archived.
pub const SWEEP_EVERY: Duration = Duration::from_secs(2);

/// What a factory session is started for. It holds no secret: the token is read from the
/// secret store at the start.
#[derive(Clone, Debug)]
pub struct FactoryStart {
    /// The project the session works for.
    pub project: ProjectId,
    /// The GitHub login whose token the session acts with.
    pub login: String,
    /// Claude Code's model.
    pub model: String,
    /// Claude Code's `--effort`.
    pub effort: String,
    pub run: Option<RunId>,
    pub suite_elsewhere: bool,
    pub provider: Provider,
    pub builder: String,
}

#[derive(Clone, Debug)]
pub struct GateStart {
    pub project: ProjectId,
    pub model: String,
    pub effort: String,
    pub run: Option<RunId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadSessionKind {
    Conversation,
    HandOff,
}

impl ThreadSessionKind {
    fn mark(self) -> MarkKind {
        match self {
            Self::Conversation => MarkKind::Conversation,
            Self::HandOff => MarkKind::HandOff,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ThreadSessionStart {
    pub kind: ThreadSessionKind,
    pub effort: String,
}

#[derive(Clone, Debug)]
pub struct ArbiterStart {
    pub project: ProjectId,
    pub effort: String,
}

#[derive(Clone, Debug)]
pub struct CouncilStart {
    pub provider: Provider,
    pub project: ProjectId,
    pub lens: Option<CouncilLens>,
    pub added: Option<AddedLens>,
    pub label: String,
    pub model: String,
    pub effort: String,
    pub account: Option<IdentityKey>,
    pub repo: Option<String>,
}

impl CouncilStart {
    pub fn for_seats(project: ProjectId, settings: &SharedSettings) -> Vec<Self> {
        let factory = settings.factory.clone().unwrap_or_default();
        settings
            .council
            .seats()
            .iter()
            .zip(settings.council.labels())
            .map(|(LensSeat { lens, seat }, label)| {
                let (provider, model, effort) = match seat.resolved_agent() {
                    Some((provider, model, effort)) => (
                        provider,
                        model.to_owned(),
                        effort.unwrap_or_default().to_owned(),
                    ),
                    None => {
                        let (model, effort) = seat.model_and_effort(&factory);
                        (Provider::Claude, model, effort)
                    }
                };
                Self {
                    provider,
                    project,
                    lens: Some(*lens),
                    added: settings
                        .council
                        .lenses
                        .iter()
                        .find(|added| CouncilLens::Added(added.id) == *lens)
                        .cloned(),
                    label,
                    model,
                    effort,
                    account: seat.account.clone(),
                    repo: None,
                }
            })
            .collect()
    }

    #[cfg(test)]
    pub fn for_seat(project: ProjectId, lens: CouncilLens, settings: &SharedSettings) -> Self {
        Self::for_seats(project, settings)
            .into_iter()
            .find(|start| start.lens == Some(lens))
            .expect("a seat on the lens")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MarkOwner {
    Project(ProjectId),
    Director,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MarkKind {
    Build,
    Gate,
    Review,
    Draft,
    Ruling,
    HandOff,
    Conversation,
    ReleaseManager,
    ResumedGate,
    ReviewSeat,
}

impl MarkKind {
    const ALL: [Self; 10] = [
        Self::Build,
        Self::Gate,
        Self::Review,
        Self::Draft,
        Self::Ruling,
        Self::HandOff,
        Self::Conversation,
        Self::ReleaseManager,
        Self::ResumedGate,
        Self::ReviewSeat,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Gate => "gate",
            Self::Review => "review",
            Self::Draft => "draft",
            Self::Ruling => "ruling",
            Self::HandOff => "hand-off",
            Self::Conversation => "conversation",
            Self::ReleaseManager => "release-manager",
            Self::ResumedGate => "resumed-gate",
            Self::ReviewSeat => "review-seat",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    pub owner: MarkOwner,
    pub kind: Option<MarkKind>,
}

impl Mark {
    pub(super) fn of(project: ProjectId, kind: MarkKind) -> Self {
        Self {
            owner: MarkOwner::Project(project),
            kind: Some(kind),
        }
    }

    fn read(text: &str) -> Option<Self> {
        let mut lines = text.lines().map(str::trim);
        let owner = match lines.next()? {
            DIRECTOR_OWNER => MarkOwner::Director,
            project => MarkOwner::Project(ProjectId(uuid::Uuid::parse_str(project).ok()?)),
        };
        let word = lines.next();
        let kind = MarkKind::ALL
            .into_iter()
            .find(|kind| Some(kind.word()) == word);
        Some(Self { owner, kind })
    }

    fn write(self, folder: &Path) -> Result<(), SessionError> {
        let text = match self.kind {
            Some(kind) => format!("{}\n{}\n", self.owner, kind.word()),
            None => self.owner.to_string(),
        };
        claude::write_new_private(&folder.join(MARK), text.as_bytes())
    }

    pub fn project(self) -> Option<ProjectId> {
        match self.owner {
            MarkOwner::Project(project) => Some(project),
            MarkOwner::Director => None,
        }
    }

    fn keeps_transcript(self) -> bool {
        match self.kind {
            Some(
                MarkKind::Draft | MarkKind::Ruling | MarkKind::HandOff | MarkKind::Conversation,
            ) => true,
            Some(
                MarkKind::Build
                | MarkKind::Gate
                | MarkKind::Review
                | MarkKind::ReleaseManager
                | MarkKind::ResumedGate
                | MarkKind::ReviewSeat,
            )
            | None => false,
        }
    }
}

impl std::fmt::Display for MarkOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Project(project) => write!(f, "{project}"),
            Self::Director => f.write_str(DIRECTOR_OWNER),
        }
    }
}

pub fn cut_marks_for_an_earlier_build(home: &Path) {
    let entries = match std::fs::read_dir(home.join("sessions")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(%error, "the sessions folder cannot be read, so an earlier version may not take its factory sessions");
            return;
        }
    };
    for entry in entries.flatten() {
        let mark = entry.path().join(MARK);
        if !mark.is_file() {
            continue;
        }
        if let Err(error) = cut_to_its_project(&mark) {
            tracing::warn!(
                folder = %entry.file_name().to_string_lossy(),
                %error,
                "a factory mark cannot be cut, so an earlier version does not take the session as a factory session"
            );
        }
    }
}

fn cut_to_its_project(mark: &Path) -> std::io::Result<()> {
    let text = std::fs::read_to_string(mark)?;
    let owner = text.lines().next().unwrap_or_default();
    if owner.len() == text.len() || uuid::Uuid::parse_str(owner).is_err() {
        return Ok(());
    }
    std::fs::OpenOptions::new()
        .write(true)
        .open(mark)?
        .set_len(owner.len() as u64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FactoryArgs {
    Local,
    Watching,
    Arbiter,
    Council,
    Thread,
}

impl FactoryArgs {
    pub fn reads_checked(self) -> bool {
        matches!(self, Self::Council | Self::Thread)
    }
}

/// The factory sessions, live or ended, and the mark each has, and how many times each
/// workspace's factory sessions were ended.
#[derive(Default)]
pub(super) struct FactoryState {
    /// A session is in it from the moment it is live in its start, is taken out if the start
    /// fails, or was found by adopt.
    pub marks: HashMap<SessionId, Mark>,
    pub transcripts: HashMap<SessionId, String>,
    pub gate: HashSet<SessionId>,
    /// Per workspace, the number of `end_factory` calls so far.
    pub ended: HashMap<WorkspaceId, u64>,
    /// The workspace of each session whose workspace is known: every session this daemon
    /// started, and each one adopt found a `workspace` file for.
    pub workspaces: HashMap<SessionId, WorkspaceId>,
    /// What each session's `session_turn` record holds and should hold.
    pub counts: HashMap<SessionId, turns::Tally>,
    /// The workspaces of `workspaces` that were archived, until their sessions are swept.
    pub archived: HashSet<WorkspaceId>,
    pub done_with: HashSet<SessionId>,
    /// The sweeper task, once started. It holds the daemon's state, so dropping the sessions
    /// aborts it.
    pub sweeper: Option<tokio::task::AbortHandle>,
    pub seats: HashMap<SessionId, Seat>,
}

pub(super) struct Seat {
    pub worktree: PathBuf,
}

impl Seat {
    pub fn new(worktree: PathBuf) -> Self {
        Self { worktree }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadStanding {
    Working,
    Rest,
    Ended(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadLook {
    pub standing: ThreadStanding,
    pub turn: u64,
    pub text: Option<String>,
}

impl ThreadLook {
    fn over(reason: &str) -> Self {
        Self {
            standing: ThreadStanding::Ended(reason.to_owned()),
            turn: 0,
            text: None,
        }
    }
}

impl FactoryState {
    /// Takes a session whose start failed out of everything but the ends asked for.
    pub fn forget(&mut self, id: SessionId) {
        self.marks.remove(&id);
        self.transcripts.remove(&id);
        self.gate.remove(&id);
        self.workspaces.remove(&id);
        self.counts.remove(&id);
        self.seats.remove(&id);
    }
}

/// What [`Inner::start`] adds for a factory session. It holds the token, so it has no `Debug`.
pub(super) struct FactoryLaunch {
    pub provider: Provider,
    pub id: SessionId,
    pub mark: Mark,
    pub effort: String,
    /// The child's extra environment: the token and the askpass.
    pub env: Vec<(String, String)>,
    /// The workspace's end generation when the start began: an `end_factory` since then means
    /// this start must not go on.
    pub generation: u64,
    /// The body of the first message, written to a file in the session's folder.
    pub first_body: Option<String>,
    pub comment: Option<u64>,
    pub args: FactoryArgs,
    pub hub: Option<crate::skills::hub::Listed>,
    pub run: Option<RunId>,
    pub checks: Option<RunId>,
    pub suite_elsewhere: bool,
    pub builder: String,
    pub account: Option<IdentityKey>,
    pub review: Option<ReviewSession>,
    pub gate: Option<GateSession>,
}

struct GateKind {
    mark: Mark,
    args: FactoryArgs,
    provider: Provider,
    account: Option<IdentityKey>,
    review: Option<ReviewSession>,
    judges: Option<(String, GatePart)>,
}

impl GateKind {
    fn claude(mark: Mark, args: FactoryArgs) -> Self {
        Self {
            mark,
            args,
            provider: Provider::Claude,
            account: None,
            review: None,
            judges: None,
        }
    }

    fn judging(self, repo: Option<String>, part: GatePart) -> Self {
        Self {
            judges: repo.map(|repo| (repo, part)),
            ..self
        }
    }

    fn council(provider: Provider, project: ProjectId, account: Option<IdentityKey>) -> Self {
        Self {
            mark: Mark {
                owner: MarkOwner::Project(project),
                kind: None,
            },
            args: FactoryArgs::Council,
            provider,
            account,
            review: None,
            judges: None,
        }
    }

    fn review(project: ProjectId, review: ReviewSession) -> Self {
        Self {
            review: Some(review),
            ..Self::council(Provider::Claude, project, None)
        }
    }

    fn review_seat(project: ProjectId, review: ReviewSession) -> Self {
        Self {
            mark: Mark::of(project, MarkKind::ReviewSeat),
            ..Self::review(project, review)
        }
    }

    fn launch(
        self,
        effort: String,
        generation: u64,
        first_body: Option<String>,
        checks: Option<RunId>,
    ) -> FactoryLaunch {
        FactoryLaunch {
            builder: String::new(),
            provider: self.provider,
            id: SessionId::random(),
            mark: self.mark,
            effort,
            env: git_auth::helpers_off_env(),
            generation,
            first_body,
            comment: None,
            args: self.args,
            hub: None,
            run: None,
            checks,
            suite_elsewhere: false,
            account: self.account,
            review: self.review,
            gate: None,
        }
    }
}

pub(super) struct SeatFiles {
    pub folder: PathBuf,
    pub mark: Mark,
    pub workspace: WorkspaceId,
    pub body: Option<String>,
    pub hider: turns::Hider,
}

pub(super) struct SeatPlace {
    pub messages: PathBuf,
    body: Option<PathBuf>,
}

pub(super) struct SeatStart {
    pub messages: PathBuf,
    pub first: Option<String>,
}

impl SeatFiles {
    pub(super) fn prepare(
        &self,
        worktree: &Path,
        prompt: Option<String>,
        first_message: impl Fn(&str, &Path) -> Result<String, SessionError>,
    ) -> Result<SeatStart, SessionError> {
        let place = self.write(worktree)?;
        let first = prompt
            .map(|line| first_message(&place.with_body(line), &place.messages.join("first.md")));
        Ok(SeatStart {
            first: first.transpose()?,
            messages: place.messages,
        })
    }

    fn write(&self, worktree: &Path) -> Result<SeatPlace, SessionError> {
        let place = self.place(true)?;
        write_seat(place.folder(), worktree)?;
        Ok(place)
    }

    fn place(&self, gate: bool) -> Result<SeatPlace, SessionError> {
        let messages = claude::private_dir(&self.folder.join(MESSAGES))?;
        let folder = messages.parent().unwrap_or(&self.folder);
        let body = write_files(
            folder,
            self.mark,
            self.workspace,
            self.body.as_deref(),
            &self.hider,
            gate,
        )?;
        Ok(SeatPlace { messages, body })
    }
}

impl SeatPlace {
    fn folder(&self) -> &Path {
        self.messages.parent().unwrap_or(&self.messages)
    }

    fn with_body(&self, line: String) -> String {
        match &self.body {
            Some(body) => with_body_path(&line, body),
            None => line,
        }
    }

    fn first_line(&self, prompt: &str) -> Result<String, SessionError> {
        codex::first_line(prompt, &self.messages.join("first.md"))
    }
}

#[derive(Clone, Default)]
pub(crate) struct BuildSources {
    pub(crate) user_home: Option<PathBuf>,
    pub(crate) accounts: Vec<PathBuf>,
    pub(crate) names: Vec<String>,
    pub(crate) shared: SharedSettings,
    pub(crate) walk: super::Walk,
}

pub(crate) type ReadBuildSources =
    Arc<dyn Fn() -> BoxFuture<'static, Result<BuildSources, String>> + Send + Sync>;

pub(super) struct BuildAt<'a> {
    pub worktree: &'a Path,
    pub folder: &'a Path,
    pub data: &'a Path,
    pub clone: &'a Path,
    pub given: &'a Path,
    pub skills_folder: &'a Path,
    pub command: &'a [String],
    pub listed: Option<hub::Listed>,
    pub suite_elsewhere: bool,
    pub walk: Option<&'a super::Walk>,
}

pub(super) struct BuildListed {
    reach: claude::Reach,
    files: codex::Files,
    lessons: Option<String>,
    stage: Option<PathBuf>,
}

impl BuildSources {
    pub(super) fn list(&self, at: BuildAt<'_>) -> Result<BuildListed, SessionError> {
        let refused = |why: &str| SessionError::Refused(why.into());
        let home = claude::known_home(self.user_home.clone())?;
        let credentials = claude::credential_paths(&home, &self.accounts);
        let listed = at.listed.or_else(|| hub::find(Some(home.into())));
        let seen = claude::hub_seen(at.data, listed)?;
        let bounds = claude::Bounds {
            worktree: at.worktree,
            folder: at.folder,
            data: at.data,
            clone: at.clone,
            credentials: &credentials,
            seen: seen.as_ref(),
            machines: &self.shared.machines,
            names: &self.names,
        };
        let sandbox = claude::sandbox(&bounds)?;
        let reach = claude::Reach {
            suite_elsewhere: at.suite_elsewhere,
            lessons: None,
            ..claude::reach(&bounds, Some(&sandbox))
        };
        let search = std::env::var_os("PATH");
        let program = codex::program_folder(at.command, search.as_deref()).ok_or_else(|| {
            refused("the folder of this machine's Codex is not found, so a Codex build cannot be let read it.")
        })?;
        let files = codex::build_files(&codex::BuildPlaces {
            reach: &reach,
            data: at.data,
            given: at.given,
            program: &program,
            walk: at.walk,
        })?;
        let lessons = match &seen {
            Some(seen) => {
                let (folder, _) = super::prepare_lessons(at.skills_folder, seen, &self.shared)?;
                Some(crate::lessons::read_lessons_prompt(&folder))
            }
            None => None,
        };
        Ok(BuildListed {
            reach,
            files,
            lessons,
            stage: seen.map(|seen| seen.stage),
        })
    }
}

pub(super) struct GrokSeat {
    pub files: SeatFiles,
    pub id: SessionId,
    pub resumed: Option<SessionId>,
    pub dir: PathBuf,
    pub home: PathBuf,
    pub worktree: PathBuf,
    pub effort: String,
    pub hook_url: String,
    pub token: String,
}

pub(super) struct GrokPlace {
    pub messages: PathBuf,
    pub first: Option<String>,
    pub env: Vec<(String, String)>,
}

impl GrokSeat {
    pub(super) fn write(&self, prompt: Option<String>) -> Result<GrokPlace, SessionError> {
        let home = std::fs::canonicalize(&self.home).map_err(|source| SessionError::Io {
            what: format!("{}: resolve the account's folder", self.home.display()),
            source,
        })?;
        let worktree = super::resolved_worktree(&self.worktree)?;
        let SeatStart { messages, first } =
            self.files.prepare(&worktree, prompt, grok::first_message)?;
        let own = messages.parent().unwrap_or(&messages);
        let config = hook_config(own);
        claude::write_curl_config(&config, &self.hook_url, &self.token)?;
        grok::write_hooks(&home)?;
        grok::write_seat_hooks(&home)?;
        let begun = match self.resumed {
            Some(from) => grok::Seat::kept(&home, from).map(|seat| seat.first),
            None => Some(self.id),
        };
        let begun = begun.ok_or_else(|| seat_record_gone("Grok record"))?;
        let begun_in = (begun != self.id)
            .then(|| claude::private_dir(&folder(&self.dir, begun).join(MESSAGES)))
            .transpose()?;
        grok::write_seat_profile(&home, self.id, &worktree, &messages, begun_in.as_deref())?;
        grok::Seat {
            effort: self.effort.clone(),
            first: begun,
        }
        .keep(&home, self.id)?;
        let refusals = grok::seat_refusals(&messages);
        claude::write_new_private(
            &own.join(SEAT_REFUSALS_OF_CHECK),
            refusals.as_os_str().as_bytes(),
        )?;
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let mut env = grok::env(&home);
        env.push((grok::HOOK_CONFIG.to_owned(), text(&config)));
        env.push((grok::SEAT.to_owned(), text(&refusals)));
        Ok(GrokPlace {
            first,
            env,
            messages,
        })
    }
}

impl BuildListed {
    pub(super) fn bounds<'a>(&'a self, messages: &'a str) -> codex::Bounds<'a> {
        codex::Bounds::Build {
            messages,
            lessons: self.lessons.as_deref(),
            files: &self.files,
            hosts: &self.reach.hosts,
        }
    }
}

pub(super) struct BuildFiles {
    pub own: SeatFiles,
    pub data: PathBuf,
    pub given: PathBuf,
    pub comment: Option<u64>,
    pub listed: Option<hub::Listed>,
    pub sources: BuildSources,
    pub suite_elsewhere: bool,
    pub builder: String,
    pub skills_folder: PathBuf,
    pub command: Vec<String>,
}

pub(super) struct BuildPlace {
    pub own: SeatPlace,
    pub listed: BuildListed,
    pub builder: String,
}

impl BuildPlace {
    pub(super) fn first(
        &self,
        prompt: Option<String>,
        worktree: &str,
    ) -> Result<Option<String>, SessionError> {
        let Some(line) = prompt else {
            return Ok(None);
        };
        let line = self.own.with_body(line);
        let prompt =
            codex::build_prompt(&line, &self.builder, self.listed.stage.as_deref(), worktree)?;
        self.own.first_line(&prompt).map(Some)
    }
}

impl BuildFiles {
    pub(super) fn write(self, worktree: &Path) -> Result<BuildPlace, SessionError> {
        let project = self.own.mark.project().ok_or_else(|| {
            SessionError::Refused(
                "a Codex build works for a project, and this start names none.".into(),
            )
        })?;
        let clone = crate::workspaces::clone_path(&canonical(&self.data)?, project);
        self.write_in(worktree, &clone)
    }

    pub(super) fn write_in(
        self,
        worktree: &Path,
        clone: &Path,
    ) -> Result<BuildPlace, SessionError> {
        let data = canonical(&self.data)?;
        let own = self.own.place(false)?;
        let folder = own.folder();
        if let Some(comment) = self.comment {
            write_asking_comment(folder, comment)?;
        }
        let given = match (folder.parent(), self.given.file_name()) {
            (Some(sessions), Some(name)) => sessions.join(name),
            _ => self.given,
        };
        let listed = self.sources.list(BuildAt {
            worktree,
            folder,
            data: &data,
            clone,
            given: &given,
            skills_folder: &self.skills_folder,
            command: &self.command,
            listed: self.listed,
            suite_elsewhere: self.suite_elsewhere,
            walk: Some(&self.sources.walk),
        })?;
        claude::write_reach(folder, &listed.reach)?;
        Ok(BuildPlace {
            own,
            listed,
            builder: self.builder,
        })
    }
}

fn canonical(folder: &Path) -> Result<PathBuf, SessionError> {
    std::fs::canonicalize(folder).map_err(|source| SessionError::Io {
        what: format!("{}: resolve the folder", folder.display()),
        source,
    })
}

fn seat_record_gone(record: &str) -> SessionError {
    SessionError::Refused(format!(
        "this council seat's {record} is gone, so it cannot be resumed."
    ))
}

pub(super) fn hook_config(folder: &Path) -> PathBuf {
    folder.join(HOOK_CONFIG)
}

fn messages_home(folder: PathBuf, provider: Provider) -> Result<PathBuf, SessionError> {
    if !matches!(
        provider,
        Provider::Codex | Provider::Grok | Provider::Antigravity
    ) {
        return Ok(folder);
    }
    std::fs::canonicalize(&folder).map_err(|source| SessionError::Io {
        what: format!("{}: resolve the session's folder", folder.display()),
        source,
    })
}

/// Session `id`'s own folder, in the sessions folder `dir`.
pub(super) fn folder(dir: &Path, id: SessionId) -> PathBuf {
    dir.join(id.to_string())
}

pub(super) fn remove_folder(folder: &Path) -> std::io::Result<()> {
    let real = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    if let Some(short) = [folder, &real].into_iter().find_map(claude::short_tmp) {
        claude::remove_short_tmp(&short, &folder.join(claude::TMP))?;
    }
    crate::removal::gone(std::fs::remove_dir_all(folder))
}

fn keep_in(folder: &Path, name: &str, text: &str) -> Result<(), SessionError> {
    if !folder.is_dir() {
        return Ok(());
    }
    turns::write_text(&folder.join(name), text)
}

pub(super) fn seat_refusals(folder: &Path) -> PathBuf {
    folder.join(SEAT_REFUSALS)
}

fn note_refusal(path: &Path) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?
        .write_all(SEAT_REFUSAL.as_bytes())
}

fn refusals_in(path: &Path) -> u32 {
    match std::fs::read(path) {
        Ok(bytes) => {
            let lines = bytes.iter().filter(|&&byte| byte == b'\n').count();
            u32::try_from(lines).unwrap_or(u32::MAX)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(_) => u32::MAX,
    }
}

fn all_refusals_in(folder: &Path) -> u32 {
    refusals_in(&seat_refusals(folder)).saturating_add(refusals_of_check(folder))
}

fn refusals_of_check(folder: &Path) -> u32 {
    let noted = match std::fs::read(folder.join(SEAT_REFUSALS_OF_CHECK)) {
        Ok(named) => PathBuf::from(OsString::from_vec(named)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return 0,
        Err(_) => return u32::MAX,
    };
    match std::fs::symlink_metadata(&noted) {
        Ok(found) if found.is_file() => refusals_in(&noted),
        _ => u32::MAX,
    }
}

/// Writes a factory session's files in its `folder`, which is made readable by this user only:
/// the mark, the workspace, and the body of the first message when there is one, hidden by
/// `hider`, whose path is given.
pub(super) fn write_files(
    folder: &Path,
    mark: Mark,
    workspace: WorkspaceId,
    body: Option<&str>,
    hider: &turns::Hider,
    gate: bool,
) -> Result<Option<PathBuf>, SessionError> {
    if gate {
        claude::write_new_private(&folder.join(GATE), b"gate")?;
    }
    mark.write(folder)?;
    claude::write_new_private(&folder.join(WORKSPACE), workspace.to_string().as_bytes())?;
    body.map(|body| write_body(folder, &hider.hide_body(body)?))
        .transpose()
}

pub(super) fn write_asking_comment(folder: &Path, id: u64) -> Result<(), SessionError> {
    claude::write_new_private(&folder.join(ASKED_BY), id.to_string().as_bytes())
}

pub(super) fn asking_comment(folder: &Path) -> Option<u64> {
    let path = folder.join(ASKED_BY);
    let read = match std::fs::read_to_string(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        read => read.and_then(|text| text.parse().map_err(std::io::Error::other)),
    };
    read.inspect_err(|error| tracing::warn!("{}: not read: {error}", path.display()))
        .ok()
}

pub(super) fn write_seat(folder: &Path, worktree: &Path) -> Result<(), SessionError> {
    claude::write_new_private(&seat_refusals(folder), b"")?;
    claude::write_new_private(&folder.join(COUNCIL), worktree.as_os_str().as_bytes())
}

/// Writes `body` to a new private file in the `messages` folder of session folder `folder`, and
/// gives its path.
fn write_body(folder: &Path, body: &str) -> Result<PathBuf, SessionError> {
    let path = folder
        .join(MESSAGES)
        .join(format!("{}.md", uuid::Uuid::new_v4()));
    claude::write_new_private(&path, body.as_bytes())?;
    Ok(path)
}

/// Refuses a message with a body whose line has no [`BODY_PATH`], which nothing would name.
fn check_body(message: &Message) -> Result<(), SessionError> {
    if message.body.is_some() && !message.line.contains(BODY_PATH) {
        return Err(SessionError::BodyWithoutPath);
    }
    Ok(())
}

/// `line` with every [`BODY_PATH`] replaced by `path`. A path that holds whitespace or a quote,
/// as a data dir under a `HOME` with a space gives, is put in POSIX single quotes, so it stays
/// one word; any other path is typed as it is.
pub(super) fn with_body_path(line: &str, path: &Path) -> String {
    line.replace(BODY_PATH, &claude::quote_path(&path.to_string_lossy()))
}

/// Why [`Sessions::send_factory`] did not send a message. Every refusal but
/// [`SendRefused::Failed`] typed nothing; a `Failed` send may have typed its line.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SendRefused {
    /// The session is not idle.
    #[error("the session is not idle")]
    NotIdle,
    /// The caller named a count of prompts, and the session's count is now above it.
    #[error("the session has had prompts since: its count is now {now}")]
    CountRose {
        /// The session's count of submitted prompts.
        now: u64,
    },
    /// The session is not a live factory session of this daemon.
    #[error("no such live factory session")]
    NoSuchSession,
    /// The message has a body, and its line has no [`BODY_PATH`] to name the file. The same
    /// message is refused again, so it is not one to send again.
    #[error("a message with a body must name its file: its line has no {BODY_PATH}")]
    BodyWithoutPath,
    /// The message has a body, and this machine's secret store cannot be read, so its secrets
    /// cannot be hidden. Nothing was written or typed.
    #[error("the secret store cannot be read, so the body was not written")]
    SecretsUnreadable,
    /// The count of prompts could not be read, the body could not be written, the terminal gave
    /// an error, or the send did not finish. The reason names no secret.
    ///
    /// A terminal error may come after the line was typed: the terminal takes the line, then
    /// its answer does not come in time or the connection breaks. So with `prompts` set, the
    /// coordinator sends the message again only with `only_if_prompts` set to it: a line that
    /// did become a prompt is then refused with [`SendRefused::CountRose`] instead of typed
    /// twice, and one that did not is typed once more. The count stops a second copy only once
    /// the first line's prompt has been counted: a line still on its way to the agent, or taken
    /// and not yet reported, has not raised it, so a resend that comes before then can still
    /// type the line twice.
    #[error("the send failed: {reason}")]
    Failed {
        /// What went wrong.
        reason: String,
        /// The session's count of submitted prompts, read before the body was written or the
        /// line typed. `None` when the send failed before it read the count, and so typed
        /// nothing, or when its task ended before it answered (a panic), which loses what it
        /// read and may come after the line was typed: then there is no count to guard a
        /// resend, and one can type the line twice.
        prompts: Option<u64>,
    },
}

impl From<SessionError> for SendRefused {
    /// `error` from a send that had not read the count.
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::BodyWithoutPath => SendRefused::BodyWithoutPath,
            SessionError::SecretsUnreadable => SendRefused::SecretsUnreadable,
            other => SendRefused::Failed {
                reason: other.to_string(),
                prompts: None,
            },
        }
    }
}

impl SendRefused {
    /// `error` from a send that had read the count `prompts` before it failed.
    fn after_count(error: impl Into<SendRefused>, prompts: u64) -> Self {
        match error.into() {
            SendRefused::Failed { reason, .. } => SendRefused::Failed {
                reason,
                prompts: Some(prompts),
            },
            other => other,
        }
    }
}

#[derive(Clone)]
pub(super) struct Identity {
    pub(super) name: String,
    pub(super) email: String,
}

#[derive(serde::Deserialize)]
struct Account {
    id: u64,
    login: String,
    name: Option<String>,
}

impl From<Account> for Identity {
    fn from(Account { id, login, name }: Account) -> Self {
        Self {
            email: format!("{id}+{login}@users.noreply.github.com"),
            name: name.filter(|name| git_takes(name)).unwrap_or(login),
        }
    }
}

fn git_takes(name: &str) -> bool {
    let dropped = |c: char| c.is_whitespace() || ".,:;<>\"\\'".contains(c);
    !name.contains(char::is_control) && !name.chars().all(dropped)
}

#[derive(Default)]
pub(super) struct Identities {
    http: OnceLock<Arc<dyn Http>>,
    known: Mutex<HashMap<String, Identity>>,
}

impl Identities {
    fn read_with(&self, http: Arc<dyn Http>) {
        let _ = self.http.set(http);
    }

    pub(super) fn of(&self, login: &str, token: &str) -> Identity {
        if let Some(known) = lock(&self.known).get(login) {
            return known.clone();
        }
        match self.http.get().map(|http| read_account(&**http, token)) {
            Some(Ok(account)) if !account.login.eq_ignore_ascii_case(login) => tracing::warn!(
                "the token of {login} is the GitHub account {}'s, so this session commits as {login}",
                account.login
            ),
            Some(Ok(account)) => {
                let identity = Identity::from(account);
                lock(&self.known).insert(login.to_owned(), identity.clone());
                return identity;
            }
            Some(Err(why)) => tracing::warn!(
                "the GitHub account of {login} was not read, so this session commits as {login}: {why}"
            ),
            None => {}
        }
        Identity {
            name: login.to_owned(),
            email: format!("{login}@users.noreply.github.com"),
        }
    }
}

const OWNER_CONFIG_OFF: &str = "'author.name=' 'author.email=' 'committer.name=' \
     'committer.email=' 'commit.gpgsign=false' 'tag.gpgsign=false' 'tag.forcesignannotated=false'";

fn read_account(http: &dyn Http, token: &str) -> Result<Account, String> {
    let reply = http.send(&Request {
        method: Method::Get,
        path: "/user".into(),
        bearer: token.to_owned(),
        body: None,
    })?;
    if reply.status != 200 {
        return Err(format!("GitHub answered {}", reply.status));
    }
    serde_json::from_str(&reply.body).map_err(|_| "GitHub's answer could not be read".into())
}

/// The environment a factory session's child gets for `login`: the token for `gh` and as the
/// askpass's answer, the askpass script, and git's credential helpers emptied. The askpass and
/// the token are read from what [`GitAuth`] gives a git child, so there is one source of them.
///
/// The session's git keeps the machine owner's config: system and global, so the owner's global
/// ignore file and hooks work as in a P1 session. Its commits are the login's account's, from
/// `identities`: `GIT_CONFIG_COUNT` pins `user.name` and `user.email` after one empty
/// `credential.helper`, which resets the list of helpers. `GIT_ALLOW_PROTOCOL=https` is read from
/// [`GitAuth`] so a repository's config cannot reach ssh, an inherited `GIT_CONFIG_PARAMETERS`
/// (read after `GIT_CONFIG_COUNT`) replaced by [`OWNER_CONFIG_OFF`], and the other GitHub tokens
/// that `gh` and git's helpers read blanked, the ones [`git_auth::helpers_off_env`] blanks.
///
/// What the askpass cannot cover is a setup of the owner's that answers github.com before git
/// asks it: a URL rewrite, an `extraHeader`, a user name in the `origin` remote's URL or push URL, a netrc entry. A
/// factory start refuses those, before it reads the token ([`git_refusal`]).
fn factory_env(
    secrets: &dyn crate::secrets::Secrets,
    login: &str,
    data: &Path,
    folder: &Path,
    identities: &Identities,
) -> Result<Vec<(String, String)>, SessionError> {
    let auth = GitAuth::for_login(secrets, login, data)?;
    let mut git = Command::new("git");
    auth.apply(&mut git);
    let Some(protocols) = git_auth::allowed_protocols(&git) else {
        return Err(SessionError::NoAskpass);
    };
    let Identity { name, email } = identities.of(login, auth.token());
    let mut env = Vec::from(auth.session_env());
    env.extend([
        ("GIT_CONFIG_COUNT".into(), "3".into()),
        ("GIT_CONFIG_KEY_0".into(), "credential.helper".into()),
        ("GIT_CONFIG_VALUE_0".into(), String::new()),
        ("GIT_CONFIG_KEY_1".into(), "user.name".into()),
        ("GIT_CONFIG_VALUE_1".into(), name),
        ("GIT_CONFIG_KEY_2".into(), "user.email".into()),
        ("GIT_CONFIG_VALUE_2".into(), email),
        ("GIT_CONFIG_PARAMETERS".into(), OWNER_CONFIG_OFF.into()),
        protocols,
    ]);
    env.extend(
        git_auth::helpers_off_env()
            .into_iter()
            .filter(|(key, value)| {
                key.ends_with("_TOKEN") && key != git_auth::GH_TOKEN_VAR && value.is_empty()
            }),
    );
    env.push((
        "GH_CONFIG_DIR".into(),
        folder.join(claude::GH).to_string_lossy().into_owned(),
    ));
    env.extend(local_env(data, folder));
    Ok(env)
}

fn local_env(data: &Path, folder: &Path) -> Vec<(String, String)> {
    let cache = data.join(claude::CACHE);
    let tmp = claude::short_tmp(folder).unwrap_or_else(|| folder.join(claude::TMP));
    let mut env = vec![("TMPDIR", tmp)];
    env.extend(
        [
            ("CARGO_HOME", "cargo"),
            ("npm_config_cache", "npm"),
            ("GOMODCACHE", "go-mod"),
            ("GOCACHE", "go-build"),
            ("PIP_CACHE_DIR", "pip"),
            ("POETRY_CACHE_DIR", "poetry"),
            ("XDG_CACHE_HOME", "xdg"),
        ]
        .map(|(name, part)| (name, cache.join(part))),
    );
    env.into_iter()
        .map(|(name, path)| (name.to_owned(), path.to_string_lossy().into_owned()))
        .collect()
}

/// The netrc the check reads: `<home>/.netrc`, where home is `test_home` (tests) or else the
/// HOME of the environment, or when that is unset or empty the passwd entry's home, as libcurl
/// does.
fn owner_netrc(
    test_home: Option<&Path>,
    env_home: Option<std::ffi::OsString>,
    passwd_home: Option<PathBuf>,
) -> Option<PathBuf> {
    let home = test_home
        .map(Path::to_path_buf)
        .or_else(|| env_home.filter(|home| !home.is_empty()).map(PathBuf::from))
        .or(passwd_home)?;
    Some(home.join(".netrc"))
}

/// The check's git: `base` with what the session overrides out of it, so it lists the config
/// the session's git reads: `GIT_CONFIG_PARAMETERS` and `GIT_CONFIG_COUNT` (the session sets
/// its own) and `GIT_CONFIG` (`git config` reads only that file when it is set, and `git push`
/// ignores it). With `home` (tests), that folder is HOME and XDG_CONFIG_HOME and there is no
/// system config.
fn check_git(mut git: Command, home: Option<&Path>) -> Command {
    git.env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG");
    at_home(git, home)
}

pub(super) fn at_home(mut git: Command, home: Option<&Path>) -> Command {
    if let Some(home) = home {
        git.env("HOME", home)
            .env("XDG_CONFIG_HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_SYSTEM");
    }
    git
}

/// [`git_refusal`] for the real setup: the process's `git` as [`check_git`] makes it, and
/// `$HOME/.netrc`. With `home` (tests), that folder stands for HOME.
fn owner_setup_refusal(home: Option<&Path>, worktree: &Path) -> Result<(), SessionError> {
    let git = || check_git(Command::new("git"), home);
    let netrc = owner_netrc(
        home,
        std::env::var_os("HOME"),
        nix::unistd::User::from_uid(nix::unistd::geteuid())
            .ok()
            .flatten()
            .map(|user| user.dir),
    );
    git_refusal(git, netrc.as_deref(), worktree)
}

fn sandbox_refusal(check: Option<&SandboxCheck>) -> Result<(), SessionError> {
    check
        .map_or(Ok(()), |check| check.run(&*crate::clock::system()))
        .map_err(|why| SessionError::Sandbox(format!("{SANDBOX_REASON}; {why}")))
}

/// One thing in the owner's git setup that would answer github.com before the askpass: what it
/// is, the config key (or netrc entry) it is in, and the file. No value: a header, a URL's
/// password and a netrc password are secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finding {
    what: &'static str,
    key: String,
    file: String,
}

/// The findings that refuse a factory start. Names only, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRefused(Vec<Finding>);

impl std::fmt::Display for GitRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "sessions: a factory start is refused: the owner's git setup would answer github.com \
             before the askpass is asked: "
        )?;
        for (n, found) in self.0.iter().enumerate() {
            let sep = if n == 0 { "" } else { "; " };
            write!(f, "{sep}{} ({} in {})", found.what, found.key, found.file)?;
        }
        Ok(())
    }
}

impl std::error::Error for GitRefused {}

static URL_REWRITE: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| format!("a URL rewrite of {GITHUB_WEB}"));

/// Runs `git` with `args`, giving its stdout when it succeeds.
pub(super) fn git_out(mut git: Command, args: &[&OsStr]) -> Option<Vec<u8>> {
    let out = git
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// Refuses the start when the owner's git setup would answer github.com before the askpass is
/// asked: in the git config in effect in `worktree` (system, global, repo and included files),
/// a `url.<base>.insteadOf` or `pushInsteadOf` that rewrites `https://github.com/`, an
/// `http.extraHeader` that covers it, a `origin` URL or push URL that carries a user name; and
/// in `netrc`, a `machine github.com` or `default` entry. `git` gives a git command with the
/// session's overrides of config (`GIT_CONFIG_PARAMETERS`) not in it. Git that cannot read the
/// config refuses too. The message names each finding and where, never a value.
fn git_refusal(
    git: impl Fn() -> Command,
    netrc: Option<&Path>,
    worktree: &Path,
) -> Result<(), SessionError> {
    let mut found = Vec::new();
    let listed = git_out(
        git(),
        &[
            OsStr::new("-C"),
            worktree.as_os_str(),
            OsStr::new("config"),
            OsStr::new("--list"),
            OsStr::new("--show-origin"),
            OsStr::new("-z"),
        ],
    );
    let Some(listed) = listed else {
        found.push(Finding {
            what: "the git config could not be read",
            key: "git config --list".into(),
            file: worktree.display().to_string(),
        });
        return Err(GitRefused(found).into());
    };
    let entries = config_entries(&listed);
    for entry in &entries {
        if let Some(what) = config_finding(&entry.key, &entry.value) {
            found.push(Finding {
                what,
                key: mask_user_info(&entry.key),
                file: entry.file.clone(),
            });
        }
    }
    found.extend(origin_findings(&git, &entries, worktree));
    if let Some(netrc) = netrc {
        found.extend(netrc_findings(netrc));
    }
    if found.is_empty() {
        Ok(())
    } else {
        Err(GitRefused(found).into())
    }
}

/// The findings for a user name in the `origin` remote's URL or push URL, named where it is:
/// the `remote.origin.url` or `pushurl` entry that has one, or the `url.<base>.insteadof` whose
/// base has one and whose value starts a raw origin URL. The URL git then uses (rewrites
/// applied) is a safety net: a user name there that none of those explain is one generic
/// finding.
fn origin_findings(git: &impl Fn() -> Command, entries: &[Entry], worktree: &Path) -> Vec<Finding> {
    let mut found = Vec::new();
    let raw: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.key == "remote.origin.url" || e.key == "remote.origin.pushurl")
        .collect();
    for entry in &raw {
        if has_user_name(&entry.value) {
            found.push(Finding {
                what: "a user name in the origin URL",
                key: entry.key.clone(),
                file: entry.file.clone(),
            });
        }
    }
    for entry in entries {
        let Some(base) = rewrite_base(&entry.key) else {
            continue;
        };
        if has_user_name(base)
            && !entry.value.is_empty()
            && raw.iter().any(|url| url.value.starts_with(&entry.value))
        {
            found.push(Finding {
                what: "a user name in the origin URL after a URL rewrite",
                key: mask_user_info(&entry.key),
                file: entry.file.clone(),
            });
        }
    }
    if found.is_empty() {
        for flag in [None, Some("--push")] {
            let mut args: Vec<&OsStr> = vec![
                OsStr::new("-C"),
                worktree.as_os_str(),
                OsStr::new("remote"),
                OsStr::new("get-url"),
            ];
            args.extend(flag.map(OsStr::new));
            args.extend([OsStr::new("--all"), OsStr::new("origin")]);
            let urls = git_out(git(), &args).unwrap_or_default();
            if String::from_utf8_lossy(&urls).lines().any(has_user_name) {
                found.push(legacy_remote_file(git, worktree).unwrap_or(Finding {
                    what: "a user name in the URL git uses for origin",
                    key: "git remote get-url origin".into(),
                    file: "the git config".into(),
                }));
                break;
            }
        }
    }
    found
}

/// The legacy `remotes/origin` or `branches/origin` file of the repository of `worktree`, as a
/// finding, when its own URL has a user name: the `URL:` line of `remotes/origin`, or the URL
/// before any `#` of `branches/origin`. Git reads an origin URL from there when the config has
/// none.
fn legacy_remote_file(git: &impl Fn() -> Command, worktree: &Path) -> Option<Finding> {
    let dir = git_out(
        git(),
        &[
            OsStr::new("-C"),
            worktree.as_os_str(),
            OsStr::new("rev-parse"),
            OsStr::new("--git-common-dir"),
        ],
    )?;
    let dir = worktree.join(String::from_utf8_lossy(&dir).trim_end());
    let found = |kind: &str, key: &str, url_of: fn(&str) -> Vec<&str>| {
        let file = dir.join(kind).join("origin");
        let text = std::fs::read_to_string(&file).ok()?;
        url_of(&text)
            .into_iter()
            .any(has_user_name)
            .then(|| Finding {
                what: "a user name in the origin URL",
                key: key.into(),
                file: file.display().to_string(),
            })
    };
    found("remotes", "URL", |text| {
        text.lines()
            .filter_map(|line| line.strip_prefix("URL:"))
            .map(str::trim)
            .collect()
    })
    .or_else(|| {
        found("branches", "the file's URL", |text| {
            text.lines()
                .next()
                .map(|line| line.split('#').next().unwrap_or("").trim())
                .into_iter()
                .collect()
        })
    })
}

/// One entry of `git config --list --show-origin -z`.
struct Entry {
    file: String,
    key: String,
    value: String,
}

/// The entries of `git config --list --show-origin -z`: `<origin>\0<key>\n<value>\0` each, and
/// just `<key>` for a key with no value.
fn config_entries(listed: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(listed);
    let mut parts = text.split('\0');
    let mut entries = Vec::new();
    while let (Some(origin), Some(entry)) = (parts.next(), parts.next()) {
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        entries.push(Entry {
            file: origin.strip_prefix("file:").unwrap_or(origin).to_owned(),
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }
    entries
}

/// The base `<base>` of a `url.<base>.insteadof` or `url.<base>.pushinsteadof` key, as git
/// lists keys (lower case section and variable).
fn rewrite_base(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("url.")?;
    rest.strip_suffix(".insteadof")
        .or_else(|| rest.strip_suffix(".pushinsteadof"))
}

/// What `key = value` of the config does that is refused, if it does. `key` has its section
/// and variable in lower case, as git lists it.
fn config_finding(key: &str, value: &str) -> Option<&'static str> {
    if rewrite_base(key).is_some() {
        // An empty value is a prefix of every URL: it rewrites them all.
        return (GITHUB_WEB.starts_with(value) || value.starts_with(GITHUB_WEB))
            .then_some(URL_REWRITE.as_str());
    }
    if value.is_empty() {
        return None;
    }
    if key == "http.extraheader" {
        return Some("an extra HTTP header");
    }
    let url = key.strip_prefix("http.")?.strip_suffix(".extraheader")?;
    covers_github(url).then_some("an extra HTTP header for github.com")
}

/// Whether the `http.<url>.` section's `url` covers `https://github.com/`: https, the host
/// `github.com` or a pattern whose `*` stands for a whole label, no port or 443, any user and
/// path.
fn covers_github(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = match host_port.rsplit_once(':') {
        Some((host, port)) if !host.ends_with(']') || host.starts_with('[') => (host, Some(port)),
        _ => (host_port, None),
    };
    if port.is_some_and(|port| port != "443") {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let github = ["github", "com"];
    labels.len() == github.len()
        && labels
            .iter()
            .zip(github)
            .all(|(label, want)| *label == "*" || label.eq_ignore_ascii_case(want))
}

/// Whether the remote URL `url` carries a user name: `scheme://user@host/...` or `user@host:path`.
fn has_user_name(url: &str) -> bool {
    if let Some((_, rest)) = url.split_once("://") {
        return rest
            .split('/')
            .next()
            .is_some_and(|auth| auth.contains('@'));
    }
    match (url.find(':'), url.find('/')) {
        (Some(colon), slash) if slash.is_none_or(|slash| colon < slash) => {
            url[..colon].contains('@')
        }
        _ => false,
    }
}

/// `key` with the user info of a URL in it replaced, so a password in a config key is not
/// printed: everything between `://` and the last `@` after it.
fn mask_user_info(key: &str) -> String {
    let Some(start) = key.find("://").map(|at| at + 3) else {
        return key.to_owned();
    };
    match key[start..].rfind('@') {
        Some(at) => format!("{}***{}", &key[..start], &key[start + at..]),
        None => key.to_owned(),
    }
}

/// Whether `text` (already normalized) holds `github.com` as a host of its own: not after a
/// `.` (`api.github.com`) and not before a letter, digit, `.` or `-` (`github.com.example`).
fn names_github(text: &str) -> bool {
    text.match_indices("github.com").any(|(at, found)| {
        let before = text[..at].chars().next_back();
        let after = text[at + found.len()..].chars().next();
        before != Some('.')
            && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    })
}

/// The findings of the netrc at `path`. It errs toward refusing and does not parse the netrc as
/// any one curl version does, since they differ (comments, `macdef`, quotes, escapes). It looks
/// at the text lower-cased with every `\` removed and every `"` read as a space, since a
/// closing quote can end a host (`"github.com"x`): `github.com` as a host of its own there
/// (not `api.github.com` or `github.com.example`) is a finding, and `default` anywhere is
/// one, in a comment or a value too. The finding names the file, never contents. A netrc
/// that is not there has none; one that cannot be read is refused.
fn netrc_findings(path: &Path) -> Vec<Finding> {
    let file = path.display().to_string();
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(_) => {
            return vec![Finding {
                what: "a netrc that could not be read",
                key: "netrc".into(),
                file,
            }];
        }
    };
    let text: String = String::from_utf8_lossy(&bytes)
        .to_ascii_lowercase()
        .chars()
        .filter(|c| *c != '\\')
        .map(|c| if c == '"' { ' ' } else { c })
        .collect();
    let mut found = Vec::new();
    if names_github(&text) {
        found.push(Finding {
            what: "a netrc entry for github.com",
            key: "github.com".into(),
            file: file.clone(),
        });
    }
    if text.contains("default") {
        found.push(Finding {
            what: "a netrc default entry",
            key: "default".into(),
            file,
        });
    }
    found
}

fn is_a_builds(mark: &Path) -> bool {
    std::fs::read_to_string(mark)
        .ok()
        .and_then(|text| Mark::read(&text))
        .is_some_and(|mark| mark.kind == Some(MarkKind::Build))
}

pub(super) async fn resumed_seat(
    inner: &Arc<Inner>,
    worktree: &Path,
    resume: &Resume,
) -> Result<Option<FactoryLaunch>, SessionError> {
    if resume.provider == Provider::Antigravity {
        let (data, from) = (inner.data.clone(), resume.from);
        let mark = folder(&inner.dir, from).join(MARK);
        let was_a_seat = move || {
            mark.try_exists().unwrap_or(true) || super::antigravity::is_a_seats(&data, from)
        };
        if blocking(was_a_seat).await? {
            return Err(SessionError::Refused(
                "an Antigravity council seat cannot be resumed.".into(),
            ));
        }
    }
    if let Some(review) = &resume.review {
        return resumed_review(inner, worktree, resume.workspace, review.clone()).await;
    }
    if let (Provider::Claude, Some(gate)) = (resume.provider, &resume.gate) {
        return resumed_gate(inner, worktree, resume.workspace, gate.clone()).await;
    }
    let Some(account) = &resume.account else {
        return Ok(None);
    };
    let (provider, from, home) = (
        resume.provider,
        resume.from,
        PathBuf::from(&account.directory),
    );
    let record = match provider {
        Provider::Codex => "Codex profile",
        Provider::Grok => "Grok record",
        _ => return Ok(None),
    };
    let workspace = resume.workspace;
    let generation = inner.ends_so_far(workspace);
    let mark = folder(&inner.dir, from).join(MARK);
    let (seat, effort) = blocking(move || {
        let (seat, build, effort) = if provider == Provider::Grok {
            let kept = grok::Seat::kept(&home, from);
            (
                grok::is_a_seats(&home, from),
                false,
                kept.map(|seat| seat.effort),
            )
        } else {
            let profile = codex::profile_path(&home, from);
            (
                codex::is_a_seats(&profile),
                codex::is_a_builds(&profile) || is_a_builds(&mark),
                codex::effort_of(&profile),
            )
        };
        let seat = seat || (!build && mark.try_exists().unwrap_or(true));
        (seat, effort)
    })
    .await?;
    if !seat {
        return Ok(None);
    }
    may_start(inner, worktree, None).await?;
    let effort = effort.ok_or_else(|| seat_record_gone(record))?;
    let project = inner
        .on_store(move |store| store.workspace(workspace))
        .await?
        .map(|record| record.body.project)
        .ok_or_else(|| {
            SessionError::Refused(
                "this council seat's workspace has no record, so it cannot be resumed.".into(),
            )
        })?;
    let mut seat = GateKind::council(resume.provider, project, None);
    if resume.gate.is_some() {
        seat.mark = Mark::of(project, MarkKind::ResumedGate);
    }
    let mut launch = seat.launch(effort, generation, None, None);
    launch.gate.clone_from(&resume.gate);
    Ok(Some(launch))
}

async fn resumed_gate(
    inner: &Arc<Inner>,
    worktree: &Path,
    workspace: WorkspaceId,
    gate: GateSession,
) -> Result<Option<FactoryLaunch>, SessionError> {
    let generation = inner.ends_so_far(workspace);
    may_start(inner, worktree, None).await?;
    let project = inner
        .on_store(move |store| store.workspace(workspace))
        .await?
        .map(|record| record.body.project)
        .ok_or_else(|| {
            SessionError::Refused(
                "this gate session's workspace has no record, so it cannot be resumed.".into(),
            )
        })?;
    let mut seat = GateKind::council(Provider::Claude, project, None);
    seat.mark = Mark::of(project, MarkKind::ResumedGate);
    let mut launch = seat.launch(REVIEW_EFFORT.to_owned(), generation, None, None);
    launch.gate = Some(gate);
    Ok(Some(launch))
}

async fn gate_judged(
    inner: &Arc<Inner>,
    workspace: WorkspaceId,
    worktree: &Path,
    judges: Option<(String, GatePart)>,
) -> Option<GateSession> {
    let (repo, part) = judges?;
    let record = inner
        .on_store(move |store| store.workspace(workspace))
        .await
        .inspect_err(|error| tracing::warn!(%workspace, %error, "a gate's workspace was not read"))
        .ok()??;
    let (run, k) = crate::gate_number::read(&repo, &record.body.name)?;
    let head = crate::git_copy::head(worktree)
        .await
        .inspect_err(|error| tracing::warn!(%workspace, %error, "a gate's head was not read"))
        .ok()?;
    Some(GateSession { run, k, part, head })
}

async fn resumed_review(
    inner: &Arc<Inner>,
    worktree: &Path,
    workspace: WorkspaceId,
    review: ReviewSession,
) -> Result<Option<FactoryLaunch>, SessionError> {
    let generation = inner.ends_so_far(workspace);
    may_start(inner, worktree, None).await?;
    let project = inner
        .on_store(move |store| store.workspace(workspace))
        .await?
        .map(|record| record.body.project)
        .ok_or_else(|| {
            SessionError::Refused(
                "this review session's workspace has no record, so it cannot be resumed.".into(),
            )
        })?;
    let seat = GateKind::review(project, review);
    Ok(Some(seat.launch(
        REVIEW_EFFORT.to_owned(),
        generation,
        None,
        None,
    )))
}

async fn may_start(
    inner: &Arc<Inner>,
    worktree: &Path,
    sandboxed: Option<Provider>,
) -> Result<(), SessionError> {
    let (home, worktree) = (inner.git_home(), worktree.to_path_buf());
    let claudes = sandboxed.is_some_and(|provider| provider != Provider::Codex);
    let sandbox = inner.config.sandbox.clone().filter(|_| claudes);
    blocking(move || {
        owner_setup_refusal(home.as_deref(), &worktree)?;
        sandbox_refusal(sandbox.as_ref())
    })
    .await??;
    if sandboxed.is_some() {
        inner
            .link_check()
            .run()
            .await
            .map_err(SessionError::Sandbox)?;
    }
    Ok(())
}

async fn local_launch(
    inner: &Arc<Inner>,
    worktree: &Path,
    start: FactoryStart,
    generation: u64,
    first_body: Option<String>,
) -> Result<FactoryLaunch, SessionError> {
    let secrets = inner.secrets.get().cloned();
    let (login, data) = (start.login.clone(), inner.data.clone());
    let hub_home = inner.hub_home();
    let id = SessionId::random();
    let (dir, provider) = (inner.dir.clone(), start.provider);
    let builder = start.builder.clone();
    let starting = inner.clone();
    may_start(inner, worktree, Some(provider)).await?;
    let (env, hub) = blocking(move || {
        let hub = crate::skills::hub::find(hub_home)
            .filter(|hub| hub.listing.has(crate::skills::hub::required(&builder)));
        let Some(hub) = hub else {
            if !builder.is_empty() {
                return Err(SessionError::Refused(crate::skills::hub::no_builder(&builder)));
            }
            return Err(SessionError::Refused(format!(
                "this machine's skills hub has no {}; to install it, run this as the user foundryd runs as: {}",
                crate::skills::hub::FACTORY_BUILD,
                crate::skills::hub::FACTORY_BUILD_INSTALL
            )));
        };
        match secrets {
            Some(secrets) => {
                let identities = &starting.identities;
                let (data, dir) = if provider == Provider::Codex {
                    (canonical(&data)?, claude::private_dir(&dir)?)
                } else {
                    (data, dir)
                };
                let own = folder(&dir, id);
                let env = factory_env(secrets.as_ref(), &login, &data, &own, identities)?;
                Ok((env, hub))
            }
            None => Err(crate::git_auth::NoToken::Unset { login }.into()),
        }
    })
    .await??;
    Ok(FactoryLaunch {
        checks: None,
        builder: start.builder,
        provider: start.provider,
        id,
        mark: Mark::of(start.project, MarkKind::Build),
        effort: start.effort,
        env,
        generation,
        first_body,
        comment: None,
        args: FactoryArgs::Local,
        hub: Some(hub),
        run: start.run,
        suite_elsewhere: start.suite_elsewhere,
        account: None,
        review: None,
        gate: None,
    })
}

fn reader_model(kind: MarkKind) -> &'static str {
    match kind {
        MarkKind::ReleaseManager => claude::RELEASE_MANAGER_MODEL,
        _ => claude::ARBITER_MODEL,
    }
}

impl Sessions {
    pub(crate) fn with_github(self, http: Arc<dyn Http>) -> Self {
        self.inner.identities.read_with(http);
        self
    }

    #[cfg(test)]
    pub(crate) fn github_wiring(&self) -> Option<&str> {
        self.inner.identities.http.get().map(|http| http.api())
    }

    /// Starts Claude Code for a factory session in a new terminal in `worktree`, the worktree
    /// of `workspace`, as [`Sessions::start`] does, with the flags, settings key, environment
    /// and mark of a factory session. `first`'s line is its first prompt, typed as
    /// [`Sessions::start_with`] types one.
    ///
    /// A start is refused with [`SessionError::GitSetup`] when the owner's git setup would
    /// answer github.com before the askpass is asked ([`git_refusal`]); it is checked here, at
    /// the start only. Then the token is read: a login the machine holds no token for is
    /// [`SessionError::NoToken`], and so is a machine with no secret store. A start that fails
    /// leaves no terminal, no file, no folder and no record.
    ///
    /// A first message with a body has it written to a private file in the session's folder,
    /// and each [`BODY_PATH`] in the line is the file's path when the line is typed, quoted as
    /// [`BODY_PATH`] says.
    pub async fn start_factory(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        check_body(&first)?;
        // Before anything is read or written: an `end_factory` from here on beats this start.
        let generation = lock(&self.inner.factory)
            .ended
            .get(&workspace)
            .copied()
            .unwrap_or(0);
        let inner = self.inner.clone();
        let worktree = worktree.to_path_buf();
        let prompt = super::first_prompt(&first.line);
        let first_body = first.body;
        tokio::spawn(async move {
            let model = start.model.clone();
            let launch = local_launch(&inner, &worktree, start, generation, first_body).await?;
            inner
                .start(
                    workspace,
                    &worktree,
                    &model,
                    prompt.as_deref(),
                    Some(&launch),
                )
                .await
        })
        .await?
    }

    pub async fn start_factory_resumed(
        &self,
        worktree: &Path,
        resume: &super::Resume,
        start: FactoryStart,
        first: Message,
        comment: Option<u64>,
    ) -> Result<(SessionId, TerminalId), SessionError> {
        check_body(&first)?;
        let workspace = resume.workspace;
        let generation = lock(&self.inner.factory)
            .ended
            .get(&workspace)
            .copied()
            .unwrap_or(0);
        let inner = self.inner.clone();
        let (worktree, resume) = (worktree.to_path_buf(), resume.clone());
        let start = FactoryStart {
            provider: resume.provider,
            ..start
        };
        let prompt = super::first_prompt(&first.line);
        let first_body = first.body;
        tokio::spawn(async move {
            let launch = FactoryLaunch {
                checks: None,
                comment,
                ..local_launch(&inner, &worktree, start, generation, first_body).await?
            };
            let model = resume.model.clone();
            inner
                .start_kind_with_terminal(
                    workspace,
                    &worktree,
                    &model,
                    prompt.as_deref(),
                    super::Kind::FactoryResume(&launch, &resume),
                )
                .await
        })
        .await?
    }

    pub async fn start_gate_session(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: GateStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        let mark = Mark::of(start.project, MarkKind::Gate);
        let repo = start.run.as_ref().map(|run| run.repo().to_owned());
        let kind = GateKind::claude(mark, FactoryArgs::Local).judging(repo, GatePart::Criteria);
        self.start_gate_kind(workspace, worktree, start, first, kind)
            .await
    }

    pub async fn start_review_session(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: GateStart,
        repo: Option<String>,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        let mark = Mark::of(start.project, MarkKind::Review);
        let kind = GateKind::claude(mark, FactoryArgs::Watching).judging(repo, GatePart::Review);
        self.start_gate_kind(workspace, worktree, start, first, kind)
            .await
    }

    pub async fn start_arbiter_session(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: ArbiterStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        self.start_reader(workspace, worktree, start, first, MarkKind::Ruling)
            .await
    }

    pub async fn start_director_session(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: ArbiterStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        self.start_reader(workspace, worktree, start, first, MarkKind::Draft)
            .await
    }

    pub async fn start_release_manager_session(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: ArbiterStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        self.start_reader(workspace, worktree, start, first, MarkKind::ReleaseManager)
            .await
    }

    async fn start_reader(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: ArbiterStart,
        first: Message,
        kind: MarkKind,
    ) -> Result<SessionId, SessionError> {
        let mark = Mark::of(start.project, kind);
        let start = GateStart {
            project: start.project,
            model: reader_model(kind).into(),
            effort: start.effort,
            run: None,
        };
        let kind = GateKind::claude(mark, FactoryArgs::Arbiter);
        self.start_gate_kind(workspace, worktree, start, first, kind)
            .await
    }

    pub async fn start_council_session(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: CouncilStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        let name = start.label.replace('_', " ");
        let (provider, account, repo) = (start.provider, start.account, start.repo);
        let start = GateStart {
            project: start.project,
            model: start.model,
            effort: start.effort,
            run: None,
        };
        let kind =
            GateKind::council(provider, start.project, account).judging(repo, GatePart::Council);
        self.start_named(workspace, worktree, &name, start, first, kind)
            .await
    }

    pub async fn start_review_seat(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        name: &str,
        start: GateStart,
        first: Message,
        review: ReviewSession,
    ) -> Result<SessionId, SessionError> {
        let kind = GateKind::review_seat(start.project, review);
        self.start_named(workspace, worktree, name, start, first, kind)
            .await
    }

    async fn start_named(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        name: &str,
        start: GateStart,
        first: Message,
        kind: GateKind,
    ) -> Result<SessionId, SessionError> {
        let seat = self
            .start_gate_kind(workspace, worktree, start, first, kind)
            .await?;
        if let Err(error) = self.rename(seat, name).await {
            tracing::warn!(session = %seat, error = %redact(&error.to_string()), "a review session or a council seat could not be named");
        }
        Ok(seat)
    }

    pub async fn codex_factory_ready(
        &self,
        account: Option<&IdentityKey>,
    ) -> Result<(), SessionError> {
        self.inner
            .login
            .choose_codex(account, false)
            .await
            .map(drop)
    }

    pub async fn grok_seat_ready(&self, account: Option<&IdentityKey>) -> Result<(), SessionError> {
        self.inner
            .login
            .choose_grok_for_a_seat(account)
            .await
            .map(drop)
    }

    pub async fn antigravity_factory_ready(&self) -> Result<(), SessionError> {
        self.inner.antigravity_seat_env().await.map(drop)
    }

    pub fn seat_reads_refused(&self, session: SessionId) -> u32 {
        if !lock(&self.inner.factory).seats.contains_key(&session) {
            return 0;
        }
        all_refusals_in(&folder(&self.inner.dir, session))
    }

    pub async fn seat_idle(&self, session: SessionId) -> bool {
        if !lock(&self.inner.factory).marks.contains_key(&session) {
            return false;
        }
        let Some(live) = self.inner.live(session) else {
            return false;
        };
        let body = live.body.lock().await;
        self.inner.is_live(&live) && body.state == SessionState::Idle
    }

    pub async fn end_factory_session(&self, session: SessionId) -> Result<(), SessionError> {
        if !lock(&self.inner.factory).marks.contains_key(&session) {
            return Ok(());
        }
        let Some(live) = self.inner.live(session) else {
            return Ok(());
        };
        let terminal = {
            let body = live.body.lock().await;
            if !self.inner.is_live(&live) || body.terminal.0.is_nil() {
                return Ok(());
            }
            body.terminal
        };
        let inner = self.inner.clone();
        let closed = tokio::spawn(async move { inner.close_on_purpose(&live, terminal).await })
            .await
            .unwrap_or_else(|error| Err(error.into()));
        match closed {
            Ok(()) | Err(TerminalError::Gone(_) | TerminalError::Unknown(_)) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) async fn end_review_seats(&self) {
        for seat in self.factory_sessions_of(|mark| mark.kind == Some(MarkKind::ReviewSeat)) {
            if let Err(error) = self.end_factory_session(seat).await {
                tracing::warn!(session = %seat, error = %redact(&error.to_string()), "a session of a review this daemon no longer runs could not be ended");
            }
        }
    }

    pub async fn start_thread_session(
        &self,
        workspace: WorkspaceId,
        own_folder: &Path,
        start: ThreadSessionStart,
        line: &str,
    ) -> Result<SessionId, SessionError> {
        let generation = self.inner.ends_so_far(workspace);
        let inner = self.inner.clone();
        let own_folder = own_folder.to_path_buf();
        let prompt = super::first_prompt(line);
        tokio::spawn(async move {
            let mut env = git_auth::helpers_off_env();
            env.push((claude::NO_AUTO_COMPACT_VAR.into(), "1".into()));
            let launch = FactoryLaunch {
                checks: None,
                builder: String::new(),
                provider: Provider::Claude,
                id: SessionId::random(),
                mark: Mark {
                    owner: MarkOwner::Director,
                    kind: Some(start.kind.mark()),
                },
                effort: start.effort,
                env,
                generation,
                first_body: None,
                args: FactoryArgs::Thread,
                hub: None,
                run: None,
                comment: None,
                suite_elsewhere: false,
                account: None,
                review: None,
                gate: None,
            };
            inner
                .start_kind(
                    workspace,
                    &own_folder,
                    claude::ARBITER_MODEL,
                    prompt.as_deref(),
                    super::Kind::Gate(&launch),
                )
                .await
        })
        .await?
    }

    pub async fn end_thread_session(&self, session: SessionId) -> Result<(), SessionError> {
        self.end_factory_session(session).await?;
        let of_a_thread = lock(&self.inner.factory)
            .marks
            .get(&session)
            .is_some_and(|mark| mark.project().is_none());
        if of_a_thread {
            self.inner.be_done_with(vec![session]).await;
        }
        Ok(())
    }

    pub async fn end_threads_in(&self, workspace: WorkspaceId) -> Result<(), SessionError> {
        self.end_factory(workspace).await?;
        let over: Vec<SessionId> = {
            let state = lock(&self.inner.factory);
            state
                .workspaces
                .iter()
                .filter(|(id, of)| {
                    **of == workspace
                        && state
                            .marks
                            .get(id)
                            .is_some_and(|mark| mark.project().is_none())
                })
                .map(|(id, _)| *id)
                .collect()
        };
        self.inner.be_done_with(over).await;
        Ok(())
    }

    pub async fn holds_thread(&self, session: SessionId) -> Result<bool, SessionError> {
        let marked = lock(&self.inner.factory)
            .marks
            .get(&session)
            .map(|mark| mark.project().is_none());
        if let Some(of_a_thread) = marked {
            return Ok(of_a_thread);
        }
        let state = match self.inner.live(session) {
            Some(live) if live.ended_on_purpose.load(Ordering::SeqCst) => return Ok(true),
            Some(live) => Some(live.body.lock().await.state),
            None => self.kept_state(session).await?,
        };
        Ok(state.is_none_or(SessionState::is_ended))
    }

    pub async fn thread_look(
        &self,
        session: SessionId,
    ) -> Result<Option<ThreadLook>, SessionError> {
        let kept_here = {
            let state = lock(&self.inner.factory);
            let mark = state.marks.get(&session);
            if mark.is_some_and(|mark| mark.project().is_some()) {
                return Ok(None);
            }
            mark.is_some() && state.workspaces.contains_key(&session)
        };
        let live = self.inner.live(session);
        let (state, turn) = {
            let body = match &live {
                Some(live) => Some(live.body.lock().await),
                None => None,
            };
            let state = match &body {
                Some(body) => Some(body.state),
                None => self.kept_state(session).await?,
            };
            let turn = if kept_here {
                self.inner.tally(session).await?.want.turn
            } else {
                0
            };
            (state, turn)
        };
        let Some(state) = state else {
            return Ok(Some(ThreadLook::over("the session is not here")));
        };
        let closed = live.is_some_and(|live| live.ended_on_purpose.load(Ordering::SeqCst));
        let over = match state {
            _ if closed => Some("the session ended"),
            SessionState::Finished => Some("the session ended"),
            SessionState::Failed => Some("the session failed"),
            _ => None,
        };
        if !kept_here {
            return Ok(over.map(ThreadLook::over));
        }
        let said = if turn == 0 {
            None
        } else {
            self.turn_text(session, turn).await
        };
        if turn > 0 && said.is_none() && over.is_none() {
            return Err(SessionError::Io {
                what: "the session's last turn".into(),
                source: std::io::Error::other("its file cannot be read"),
            });
        }
        let api_error = said.as_ref().and_then(|said| said.api_error.clone());
        let standing = match (over, state, api_error) {
            (Some(reason), _, _) => ThreadStanding::Ended(reason.to_owned()),
            (None, SessionState::Idle, Some(api_error)) => {
                ThreadStanding::Ended(format!("the turn ended in an API error: {api_error}"))
            }
            (None, SessionState::Idle, None) if turn > 0 => ThreadStanding::Rest,
            _ => ThreadStanding::Working,
        };
        Ok(Some(ThreadLook {
            standing,
            turn,
            text: said.map(|said| said.message),
        }))
    }

    async fn kept_state(&self, session: SessionId) -> Result<Option<SessionState>, SessionError> {
        let me = self.inner.me;
        let record = self
            .inner
            .on_store(move |store| store.session(session))
            .await?;
        Ok(record
            .filter(|record| record.owner == me && !record.deleted)
            .map(|record| record.body.state))
    }

    pub async fn hidden_texts(&self, texts: Vec<String>) -> Result<Vec<String>, SessionError> {
        let hider = self.inner.hider();
        blocking(move || texts.iter().map(|text| hider.hide_body(text)).collect()).await?
    }

    pub fn hides(&self) -> impl Fn(&str) -> String + Send + 'static {
        let hider = self.inner.hider();
        move |text| hider.hide(text)
    }

    async fn start_gate_kind(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: GateStart,
        first: Message,
        kind: GateKind,
    ) -> Result<SessionId, SessionError> {
        check_body(&first)?;
        let generation = self.inner.ends_so_far(workspace);
        let inner = self.inner.clone();
        let worktree = worktree.to_path_buf();
        let prompt = super::first_prompt(&first.line);
        let first_body = first.body;
        tokio::spawn(async move {
            let local = kind.args == FactoryArgs::Local;
            may_start(&inner, &worktree, local.then_some(kind.provider)).await?;
            let gate = gate_judged(&inner, workspace, &worktree, kind.judges.clone()).await;
            let mut launch = kind.launch(start.effort, generation, first_body, start.run);
            launch.gate = gate;
            if local {
                let own = local_env(&inner.data, &folder(&inner.dir, launch.id));
                launch.env.extend(own);
            }
            inner
                .start_kind(
                    workspace,
                    &worktree,
                    &start.model,
                    prompt.as_deref(),
                    super::Kind::Gate(&launch),
                )
                .await
        })
        .await?
    }

    pub fn is_gate_session(&self, session: SessionId) -> bool {
        lock(&self.inner.factory).gate.contains(&session)
    }

    pub fn is_factory(&self, session: SessionId) -> Option<ProjectId> {
        lock(&self.inner.factory).marks.get(&session)?.project()
    }

    pub fn transcript(&self, session: SessionId) -> Option<String> {
        lock(&self.inner.factory).transcripts.get(&session).cloned()
    }

    /// The factory sessions of `project` that still run, sorted.
    pub fn factory_sessions(&self, project: ProjectId) -> Vec<SessionId> {
        self.factory_sessions_of(|mark| {
            mark.project() == Some(project) && mark.kind != Some(MarkKind::ResumedGate)
        })
    }

    pub fn factory_sessions_but_seats(&self, project: ProjectId) -> Vec<SessionId> {
        let seats: HashSet<SessionId> = lock(&self.inner.factory).seats.keys().copied().collect();
        self.factory_sessions(project)
            .into_iter()
            .filter(|id| !seats.contains(id))
            .collect()
    }

    pub async fn gate_session_open(&self, workspace: WorkspaceId) -> Result<bool, SessionError> {
        let open: Vec<SessionId> = {
            let state = lock(&self.inner.factory);
            state
                .marks
                .keys()
                .filter(|id| state.workspaces.get(id) == Some(&workspace))
                .filter(|id| self.inner.live(**id).is_some())
                .copied()
                .collect()
        };
        self.inner
            .on_store(move |store| {
                for id in open {
                    let record = store.session(id)?;
                    if record.is_none_or(|record| record.body.resumed_from.is_none()) {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
            .await
    }

    /// The factory sessions of every project that still run, sorted. A start names its project
    /// apart from its workspace, so a session in a workspace can be marked with another project
    /// than the workspace's: what must not miss a session in a workspace reads these.
    pub fn all_factory_sessions(&self) -> Vec<SessionId> {
        self.factory_sessions_of(|_| true)
    }

    fn factory_sessions_of(&self, wanted: impl Fn(Mark) -> bool) -> Vec<SessionId> {
        let mut sessions: Vec<_> = lock(&self.inner.factory)
            .marks
            .iter()
            .filter(|(id, mark)| wanted(**mark) && self.inner.live(**id).is_some())
            .map(|(id, _)| *id)
            .collect();
        sessions.sort();
        sessions
    }

    /// Types `message`'s line into the terminal of factory session `session`, with its body in
    /// a private file in the session's folder when it has one, and each [`BODY_PATH`] in the
    /// line replaced by that file's path, quoted as [`BODY_PATH`] says. It answers with the
    /// session's count of submitted prompts before the send.
    ///
    /// The session must be idle, as the spec's G2 says, or it is [`SendRefused::NotIdle`]: a
    /// question is not answered through this. Nor is one with no prompt yet whose first message is
    /// untyped, or, taken up, whose box takes no keys. A body is hidden as a turn file is: with a
    /// secret store that cannot be read it is [`SendRefused::SecretsUnreadable`]. A body whose line
    /// has no [`BODY_PATH`] is [`SendRefused::BodyWithoutPath`]. With `only_if_prompts`, a count
    /// above it is [`SendRefused::CountRose`], and nothing is written or typed: the line that was
    /// sent before was typed after all. Any other failure is [`SendRefused::Failed`], with the
    /// count read before the send when it got that far, since a terminal error can come after the
    /// line was typed: a resend names that count as `only_if_prompts`, so a line that did become a
    /// prompt is refused with [`SendRefused::CountRose`] instead of typed twice, as
    /// [`SendRefused::Failed`] says. The send finishes even when the caller stops waiting, and is
    /// ordered with the session's hooks.
    pub async fn send_factory(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        let inner = self.inner.clone();
        tokio::spawn(async move { inner.send(session, message, only_if_prompts).await })
            .await
            .map_err(|_| SendRefused::Failed {
                reason: "the send did not finish".into(),
                prompts: None,
            })?
    }

    /// Closes the terminal of each factory session of `workspace` that still runs, and makes a
    /// start of one that has not yet gone live fail with [`SessionError::Ended`]. A P1 session
    /// and another workspace's factory session are left alone. A terminal already gone counts
    /// as ended. Every close is tried; the first other failure is given.
    pub async fn end_factory(&self, workspace: WorkspaceId) -> Result<(), SessionError> {
        self.end_factory_sessions(workspace, true).await
    }

    #[cfg(test)]
    pub(crate) fn factory_ends(&self, workspace: WorkspaceId) -> u64 {
        self.inner.ends_so_far(workspace)
    }

    #[cfg(test)]
    pub(crate) fn hold_factory_ends(&self) -> impl Sized + '_ {
        lock(&self.inner.factory)
    }

    pub async fn cut_off_factory(&self, workspace: WorkspaceId) -> Result<(), SessionError> {
        self.end_factory_sessions(workspace, false).await
    }

    async fn end_factory_sessions(
        &self,
        workspace: WorkspaceId,
        on_purpose: bool,
    ) -> Result<(), SessionError> {
        // One lock for both: a start that has not yet marked its session sees the new
        // generation and gives up, and one that has is in the snapshot.
        let marked: Vec<SessionId> = {
            let mut state = lock(&self.inner.factory);
            *state.ended.entry(workspace).or_insert(0) += 1;
            state.marks.keys().copied().collect()
        };
        let mut terminals = Vec::new();
        for id in marked {
            let Some(live) = self.inner.live(id) else {
                continue;
            };
            let body = live.body.lock().await;
            // A start that failed while this waited is no longer live, and one that has not
            // yet got its terminal has none to close.
            if !self.inner.is_live(&live) || body.terminal.0.is_nil() {
                continue;
            }
            if body.workspace == workspace {
                terminals.push((live.clone(), body.terminal));
            }
        }
        let mut failed = None;
        for (live, terminal) in terminals {
            let closed = if on_purpose {
                let inner = self.inner.clone();
                tokio::spawn(async move { inner.close_on_purpose(&live, terminal).await })
                    .await
                    .unwrap_or_else(|error| Err(error.into()))
            } else {
                self.inner.close_cut_off(&live, terminal).await
            };
            match closed {
                Ok(()) | Err(TerminalError::Gone(_) | TerminalError::Unknown(_)) => {}
                Err(error) => {
                    failed.get_or_insert(error);
                }
            }
        }
        failed.map_or(Ok(()), |error| Err(error.into()))
    }
}

impl Inner {
    pub(super) async fn keep_transcript(&self, id: SessionId, path: &str) {
        {
            let mut state = lock(&self.factory);
            let Some(mark) = state.marks.get(&id).copied() else {
                return;
            };
            if !mark.keeps_transcript() {
                return;
            }
            let before = state.transcripts.insert(id, path.to_owned());
            if mark.project().is_some() || before.as_deref() == Some(path) {
                return;
            }
        }
        let own = folder(&self.dir, id);
        let text = path.to_owned();
        let kept = blocking(move || keep_in(&own, TRANSCRIPT, &text)).await;
        if let Err(error) = kept.and_then(|kept| kept) {
            tracing::warn!(session = %id, %error, "the place of a session's transcript was not kept");
        }
    }

    async fn be_done_with(&self, over: Vec<SessionId>) {
        let over: Vec<SessionId> = {
            let state = lock(&self.factory);
            over.into_iter()
                .filter(|id| state.workspaces.contains_key(id) && !state.done_with.contains(id))
                .collect()
        };
        for id in &over {
            let own = folder(&self.dir, *id);
            let kept = blocking(move || keep_in(&own, DONE, "")).await;
            if let Err(error) = kept.and_then(|kept| kept) {
                tracing::warn!(session = %id, %error, "that a session is done with was not kept");
            }
        }
        lock(&self.factory).done_with.extend(over);
    }

    pub(super) fn seat_roots(&self, id: SessionId) -> Option<(PathBuf, PathBuf)> {
        let state = lock(&self.factory);
        let worktree = state.seats.get(&id)?.worktree.clone();
        let of_the_director = state
            .marks
            .get(&id)
            .is_some_and(|mark| mark.project().is_none());
        let second = if of_the_director {
            worktree.clone()
        } else {
            folder(&self.dir, id)
        };
        Some((worktree, second))
    }

    pub(super) fn seat_read_refused(&self, id: SessionId) {
        if !lock(&self.factory).seats.contains_key(&id) {
            return;
        }
        if let Err(error) = note_refusal(&seat_refusals(&folder(&self.dir, id))) {
            tracing::warn!(session = %id, %error, "a session's refused read was not noted");
        }
    }

    async fn close_cut_off(&self, live: &Live, terminal: TerminalId) -> Result<(), TerminalError> {
        let running = self.runs(terminal).await && !live.body.lock().await.state.is_ended();
        let marked = live.cut_off.fetch_or(running, Ordering::SeqCst);
        let closed = self.terminals.close(terminal).await;
        if let Err(error) = &closed
            && !error.may_have_reached_the_holder()
        {
            live.cut_off.store(marked, Ordering::SeqCst);
        }
        closed
    }

    async fn runs(&self, terminal: TerminalId) -> bool {
        matches!(
            self.on_store(move |store| store.terminal(terminal)).await,
            Ok(Some(record)) if !has_ended(&record)
        )
    }

    pub(super) async fn close_on_purpose(
        &self,
        live: &Live,
        terminal: TerminalId,
    ) -> Result<(), TerminalError> {
        let running = self.runs(terminal).await;
        if running {
            live.ending_on_purpose.fetch_add(1, Ordering::SeqCst);
        }
        let closed = self.terminals.close(terminal).await;
        if running {
            if closed.is_ok() {
                live.ended_on_purpose.store(true, Ordering::SeqCst);
            }
            live.ending_on_purpose.fetch_sub(1, Ordering::SeqCst);
        }
        closed
    }

    /// Tests: the home whose git setup and factory-build skill a factory start reads. Tests only.
    pub(super) fn git_home(&self) -> Option<PathBuf> {
        #[cfg(test)]
        {
            self.git_home.get().cloned()
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    fn ends_so_far(&self, workspace: WorkspaceId) -> u64 {
        lock(&self.factory)
            .ended
            .get(&workspace)
            .copied()
            .unwrap_or(0)
    }

    /// [`Sessions::send_factory`].
    async fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        check_body(&message)?;
        let marked = lock(&self.factory).marks.contains_key(&session);
        let live = self.live(session).filter(|_| marked);
        let Some(live) = live else {
            return Err(SendRefused::NoSuchSession);
        };
        let body = live.body.lock().await;
        if !self.is_live(&live) {
            return Err(SendRefused::NoSuchSession);
        }
        if body.state != SessionState::Idle {
            return Err(SendRefused::NotIdle);
        }
        let counted = self.tally(session).await?.want;
        let prompts = if live.first_typed.load(Ordering::Acquire) {
            counted.prompts.max(1)
        } else {
            counted.prompts
        };
        if prompts == 0 && counted.turn == 0 && live.first_pending.load(Ordering::Acquire) {
            return Err(SendRefused::NotIdle);
        }
        if let Some(wanted) = only_if_prompts
            && prompts > wanted
        {
            return Err(SendRefused::CountRose { now: prompts });
        }
        let folder = folder(&self.dir, session);
        let written = match message.body {
            Some(text) => {
                let hider = self.hider();
                let provider = live.provider;
                let path = blocking(move || {
                    let folder = messages_home(folder, provider)?;
                    write_body(&folder, &hider.hide_body(&text)?)
                })
                .await
                .and_then(|r| r)
                .map_err(|error| SendRefused::after_count(error, prompts))?;
                Some(path)
            }
            None => None,
        };
        let line = match &written {
            Some(path) => with_body_path(&message.line, path),
            None => message.line,
        };
        let keys = bytes::Bytes::from(claude::typed_prompt(&line));
        // A file of a send that was not typed stays: the sweeper removes it with the folder.
        match self.terminals.prompt(body.terminal, keys).await {
            Ok(()) => Ok(prompts),
            Err(TerminalError::Gone(_) | TerminalError::Unknown(_)) => {
                Err(SendRefused::NoSuchSession)
            }
            // The terminal may have taken the line before it failed: the count goes with it.
            Err(other) => Err(SendRefused::Failed {
                reason: other.to_string(),
                prompts: Some(prompts),
            }),
        }
    }

    /// Starts the sweeper unless it runs: a task that, every [`SWEEP_EVERY`], removes the folder
    /// of each factory session that has ended and whose workspace was archived. Archiving
    /// closes the terminals first, so sessions cannot be told about it and look for it.
    pub(super) fn ensure_sweeper(self: &Arc<Self>) {
        let mut state = lock(&self.factory);
        if state.sweeper.is_none() {
            let inner = self.clone();
            state.sweeper = Some(tokio::spawn(sweep(inner)).abort_handle());
        }
    }

    /// One look of the sweeper, which `warned` keeps what it has warned of between looks. It
    /// asks for the record of each workspace that holds a factory session and is not yet known
    /// to be archived, and remembers the archived ones. It writes the record of each session
    /// whose record is behind, live or ended. Then it removes the folder of each ended session
    /// whose workspace was archived. A step that fails is tried again at the next look, and is
    /// logged only the first time in a row.
    async fn sweep_once(&self, warned: &mut Warned) {
        self.load_behind(Some(&mut warned.load)).await;
        let (archived, failed) = self.archived_by_workspace().await;
        self.note_archived(archived);
        match failed {
            Some(error) => {
                if warned.read.first_failure() {
                    tracing::warn!(%error, "a workspace record was not read; trying again");
                }
            }
            None => warned.read.reset(),
        }
        self.flush_behind(warned).await;
        self.sweep_ended(warned).await;
    }

    /// Remembers the archived workspaces among `archived` that hold a factory session.
    fn note_archived(&self, archived: Vec<WorkspaceId>) {
        let mut state = lock(&self.factory);
        let known: HashSet<WorkspaceId> = state.workspaces.values().copied().collect();
        state
            .archived
            .extend(archived.into_iter().filter(|id| known.contains(id)));
    }

    /// The workspaces that hold a factory session and are archived, asked for one by one, so a
    /// look reads only the records of the workspaces it follows. A record that cannot be read
    /// leaves its workspace out, and does not stop the others: the first such error comes back
    /// beside the ones found.
    async fn archived_by_workspace(&self) -> (Vec<WorkspaceId>, Option<SessionError>) {
        let asked: Vec<WorkspaceId> = {
            let state = lock(&self.factory);
            let all: HashSet<WorkspaceId> = state.workspaces.values().copied().collect();
            all.into_iter()
                .filter(|id| !state.archived.contains(id))
                .collect()
        };
        if asked.is_empty() {
            return (Vec::new(), None);
        }
        let read = self
            .on_store(move |store| {
                let mut archived = Vec::new();
                let mut failed = None;
                for id in asked {
                    match store.workspace(id) {
                        Ok(Some(record)) if record.deleted => archived.push(id),
                        Ok(_) => {}
                        Err(error) => {
                            failed.get_or_insert(error);
                        }
                    }
                }
                Ok((archived, failed))
            })
            .await;
        match read {
            Ok((archived, failed)) => (archived, failed.map(SessionError::from)),
            Err(error) => (Vec::new(), Some(error)),
        }
    }

    async fn sweep_ended(&self, warned: &mut Warned) {
        let ended: Vec<(SessionId, WorkspaceId)> = {
            let state = lock(&self.factory);
            state
                .workspaces
                .iter()
                .filter(|(id, ws)| state.archived.contains(ws) || state.done_with.contains(id))
                .filter(|(id, _)| self.live(**id).is_none())
                .filter(|(id, _)| {
                    let projects = state.marks.get(id).is_none_or(|m| m.project().is_some());
                    !projects
                        || state
                            .counts
                            .get(id)
                            .is_none_or(|tally| tally.want == tally.stored)
                })
                .map(|(id, ws)| (*id, *ws))
                .collect()
        };
        // A session with no tally in memory whose `counts` file is there has not been read
        // yet, and may be behind: its folder stays until it is.
        let mut ended = ended;
        let unread: Vec<SessionId> = {
            let state = lock(&self.factory);
            ended
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| !state.counts.contains_key(id))
                .collect()
        };
        for session in unread {
            let file = turns::counts_file(&folder(&self.dir, session));
            if blocking(move || file.is_file()).await.unwrap_or(true) {
                ended.retain(|(id, _)| *id != session);
            }
        }
        let (data, dir, now) = (self.data.clone(), self.dir.clone(), self.wall_now());
        let ended: Vec<(SessionId, WorkspaceId)> = blocking(move || {
            ended
                .into_iter()
                .filter(|(id, _)| !crate::skills::folder(&data, *id).exists())
                .filter(|(id, _)| !told::holds_open(&dir, *id, now))
                .collect()
        })
        .await
        .unwrap_or_default();
        let mut failed = None;
        for (session, workspace) in ended {
            let folder = folder(&self.dir, session);
            let removed = blocking(move || remove_folder(&folder)).await;
            match removed {
                Ok(Ok(())) => {
                    let mut state = lock(&self.factory);
                    state.workspaces.remove(&session);
                    state.counts.remove(&session);
                    state.transcripts.remove(&session);
                    state.done_with.remove(&session);
                    if !state.workspaces.values().any(|ws| *ws == workspace) {
                        state.archived.remove(&workspace);
                    }
                }
                Ok(Err(error)) => failed = Some((session, error.to_string())),
                Err(error) => failed = Some((session, error.to_string())),
            }
        }
        match failed {
            Some((session, error)) => {
                if warned.remove.first_failure() {
                    tracing::warn!(session = %session, %error, "a folder of an archived workspace's session was not removed; trying again");
                }
            }
            None => warned.remove.reset(),
        }
    }

    /// Writes the `session_turn` record of each factory session whose record is behind what
    /// its hooks counted, as a hook that gave up left it. A live session is flushed under its
    /// lock; an ended one needs none, and its workspace and project come from the factory
    /// state.
    async fn flush_behind(&self, warned: &mut Warned) {
        let behind: Vec<(SessionId, WorkspaceId, ProjectId)> = {
            let state = lock(&self.factory);
            state
                .counts
                .iter()
                .filter(|(_, tally)| tally.want != tally.stored)
                .filter_map(|(id, _)| {
                    let project = state.marks.get(id)?.project()?;
                    Some((*id, *state.workspaces.get(id)?, project))
                })
                .collect()
        };
        let mut failed = None;
        for (session, workspace, project) in behind {
            let live = self.live(session);
            let _held = match &live {
                Some(live) => Some(live.body.lock().await),
                None => None,
            };
            if let Err(error) = self.flush_for(session, workspace, project).await {
                failed = Some((session, error));
            }
        }
        match failed {
            Some((session, error)) => {
                if warned.flush.first_failure() {
                    tracing::warn!(session = %session, %error, "a session's turn record was not written; trying again");
                }
            }
            None => warned.flush.reset(),
        }
    }

    /// Reads the marks of the factory sessions an earlier daemon started, so they are still
    /// factory sessions. A mark that cannot be read, or holds no project, is skipped with a
    /// warning that does not show its contents.
    pub(super) async fn adopt_marks(&self) -> bool {
        let dir = self.dir.clone();
        let found = blocking(move || {
            let mut found = Vec::new();
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return found,
                Err(error) => {
                    tracing::warn!(%error, "the sessions folder cannot be read, so no factory mark is taken");
                    return found;
                }
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        tracing::warn!(%error, "an entry of the sessions folder cannot be read");
                        continue;
                    }
                };
                let mark = entry.path().join(MARK);
                if !mark.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let session = uuid::Uuid::parse_str(&name).map(SessionId);
                let gate = entry.path().join(GATE).is_file();
                let mark = std::fs::read_to_string(&mark)
                    .ok()
                    .and_then(|text| Mark::read(&text));
                match (session, mark) {
                    (Ok(session), Some(mark)) => {
                        // Without it the session is simply never swept.
                        let workspace = std::fs::read_to_string(entry.path().join(WORKSPACE))
                            .ok()
                            .and_then(|text| uuid::Uuid::parse_str(text.trim()).ok())
                            .map(WorkspaceId);
                        let seat = std::fs::read(entry.path().join(COUNCIL))
                            .ok()
                            .map(|bytes| PathBuf::from(OsString::from_vec(bytes)));
                        let transcript = mark
                            .project()
                            .is_none()
                            .then(|| std::fs::read_to_string(entry.path().join(TRANSCRIPT)).ok())
                            .flatten();
                        found.push(Adopted {
                            session,
                            mark,
                            workspace,
                            gate,
                            seat,
                            transcript,
                            done: entry.path().join(DONE).is_file(),
                        });
                    }
                    _ => tracing::warn!(
                        folder = %name,
                        "a factory mark cannot be read, so the session is not taken as a factory session"
                    ),
                }
            }
            found
        })
        .await
        .unwrap_or_default();
        let any = !found.is_empty();
        let mut state = lock(&self.factory);
        for Adopted {
            session,
            mark,
            workspace,
            gate,
            seat,
            transcript,
            done,
        } in found
        {
            state.marks.insert(session, mark);
            if let Some(worktree) = seat {
                state.seats.insert(session, Seat::new(worktree));
            }
            if gate {
                state.gate.insert(session);
            }
            if let Some(workspace) = workspace {
                state.workspaces.insert(session, workspace);
            }
            if let Some(transcript) = transcript {
                state.transcripts.insert(session, transcript);
            }
            if done {
                state.done_with.insert(session);
            }
        }
        any
    }
}

struct Adopted {
    session: SessionId,
    mark: Mark,
    workspace: Option<WorkspaceId>,
    gate: bool,
    seat: Option<PathBuf>,
    transcript: Option<String>,
    done: bool,
}

/// The sweeper: looks every [`SWEEP_EVERY`], for as long as the sessions live. It also stores
/// the turn records that hooks could not.
async fn sweep(inner: Arc<Inner>) {
    let mut warned = Warned::new();
    loop {
        tokio::time::sleep(SWEEP_EVERY).await;
        inner.sweep_once(&mut warned).await;
    }
}

/// Which steps of the sweeper failed at the looks before, so each failure in a row is logged
/// once.
struct Warned {
    read: super::Backoff,
    remove: super::Backoff,
    flush: super::Backoff,
    load: super::Backoff,
}

impl Warned {
    fn new() -> Self {
        Self {
            read: super::Backoff::new(),
            remove: super::Backoff::new(),
            flush: super::Backoff::new(),
            load: super::Backoff::new(),
        }
    }
}

#[cfg(test)]
mod tests;
