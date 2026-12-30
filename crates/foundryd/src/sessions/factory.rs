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

use foundry_proto::factory::{Provider, RunId};
use foundry_proto::ids::{ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::settings::{CouncilLens, LensSeat, SharedSettings};
use foundry_proto::state::SessionState;
use futures::future::BoxFuture;

use super::message::Message;
use super::{
    Inner, Live, Resume, SessionError, Sessions, blocking, claude, codex, grok, has_ended, lock,
    turns,
};
use crate::git_auth::{self, GITHUB_WEB, GitAuth};
use crate::github_http::{Http, Method, Request};
use crate::sandbox::{SANDBOX_REASON, SandboxCheck};
use crate::secrets::redact;
use crate::skills::hub;
use crate::terminals::TerminalError;

/// The name of the mark file in a factory session's folder.
pub(super) const MARK: &str = "factory";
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
}

#[derive(Clone, Debug)]
pub struct GateStart {
    pub project: ProjectId,
    pub model: String,
    pub effort: String,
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
    pub lens: CouncilLens,
    pub label: String,
    pub model: String,
    pub effort: String,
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
                    lens: *lens,
                    label,
                    model,
                    effort,
                }
            })
            .collect()
    }

    #[cfg(test)]
    pub fn for_seat(project: ProjectId, lens: CouncilLens, settings: &SharedSettings) -> Self {
        Self::for_seats(project, settings)
            .into_iter()
            .find(|start| start.lens == lens)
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
}

impl MarkKind {
    const ALL: [Self; 8] = [
        Self::Build,
        Self::Gate,
        Self::Review,
        Self::Draft,
        Self::Ruling,
        Self::HandOff,
        Self::Conversation,
        Self::ReleaseManager,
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
                MarkKind::Build | MarkKind::Gate | MarkKind::Review | MarkKind::ReleaseManager,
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
    pub suite_elsewhere: bool,
}

struct GateKind {
    mark: Mark,
    args: FactoryArgs,
    provider: Provider,
}

impl GateKind {
    fn claude(mark: Mark, args: FactoryArgs) -> Self {
        Self {
            mark,
            args,
            provider: Provider::Claude,
        }
    }

    fn council(provider: Provider, project: ProjectId) -> Self {
        Self {
            mark: Mark {
                owner: MarkOwner::Project(project),
                kind: None,
            },
            args: FactoryArgs::Council,
            provider,
        }
    }

    fn launch(self, effort: String, generation: u64, first_body: Option<String>) -> FactoryLaunch {
        FactoryLaunch {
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
            suite_elsewhere: false,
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
    pub skills_folder: PathBuf,
    pub command: Vec<String>,
}

pub(super) struct BuildPlace {
    pub own: SeatPlace,
    pub listed: BuildListed,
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
        let prompt = codex::build_prompt(&line, self.listed.stage.as_deref(), worktree)?;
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
        Ok(BuildPlace { own, listed })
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
struct Identity {
    name: String,
    email: String,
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

    fn of(&self, login: &str, token: &str) -> Identity {
        if let Some(known) = lock(&self.known).get(login) {
            return known.clone();
        }
        match self.http.get().map(|http| read_account(&**http, token)) {
            Some(Ok(account)) if !account.login.eq_ignore_ascii_case(login) => tracing::warn!(
                "the token of {login} is the GitHub account {}'s, so this build commits as {login}",
                account.login
            ),
            Some(Ok(account)) => {
                let identity = Identity::from(account);
                lock(&self.known).insert(login.to_owned(), identity.clone());
                return identity;
            }
            Some(Err(why)) => tracing::warn!(
                "the GitHub account of {login} was not read, so this build commits as {login}: {why}"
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
    // `git` holds the token: it is read from, and never formatted.
    let get = |name: &str| {
        git.get_envs()
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().into_owned())
    };
    let (Some(askpass), Some(token), Some(protocols)) = (
        get("GIT_ASKPASS"),
        get(git_auth::TOKEN_VAR),
        git_auth::allowed_protocols(&git),
    ) else {
        return Err(SessionError::NoAskpass);
    };
    let Identity { name, email } = identities.of(login, &token);
    let mut env = vec![
        (git_auth::GH_TOKEN_VAR.to_owned(), token.clone()),
        ("GIT_ASKPASS".into(), askpass),
        (git_auth::TOKEN_VAR.into(), token),
        ("GIT_CONFIG_COUNT".into(), "3".into()),
        ("GIT_CONFIG_KEY_0".into(), "credential.helper".into()),
        ("GIT_CONFIG_VALUE_0".into(), String::new()),
        ("GIT_CONFIG_KEY_1".into(), "user.name".into()),
        ("GIT_CONFIG_VALUE_1".into(), name),
        ("GIT_CONFIG_KEY_2".into(), "user.email".into()),
        ("GIT_CONFIG_VALUE_2".into(), email),
        ("GIT_CONFIG_PARAMETERS".into(), OWNER_CONFIG_OFF.into()),
        protocols,
    ];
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
fn git_out(mut git: Command, args: &[&OsStr]) -> Option<Vec<u8>> {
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
    let seat = GateKind::council(resume.provider, project);
    Ok(Some(seat.launch(effort, generation, None)))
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
    let starting = inner.clone();
    may_start(inner, worktree, Some(provider)).await?;
    let (env, hub) = blocking(move || {
        let hub = crate::skills::hub::find(hub_home)
            .filter(|hub| hub.listing.has(crate::skills::hub::FACTORY_BUILD));
        let Some(hub) = hub else {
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
        let kind = GateKind::claude(mark, FactoryArgs::Local);
        self.start_gate_kind(workspace, worktree, start, first, kind)
            .await
    }

    pub async fn start_review_session(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        start: GateStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        let mark = Mark::of(start.project, MarkKind::Review);
        let kind = GateKind::claude(mark, FactoryArgs::Watching);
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
        let provider = start.provider;
        let start = GateStart {
            project: start.project,
            model: start.model,
            effort: start.effort,
        };
        let kind = GateKind::council(provider, start.project);
        let seat = self
            .start_gate_kind(workspace, worktree, start, first, kind)
            .await?;
        if let Err(error) = self.rename(seat, &name).await {
            tracing::warn!(session = %seat, error = %redact(&error.to_string()), "a council seat could not be named");
        }
        Ok(seat)
    }

    pub async fn codex_factory_ready(&self) -> Result<(), SessionError> {
        self.inner
            .login
            .choose_codex_for_factory_work(false)
            .await
            .map(drop)
    }

    pub async fn grok_seat_ready(&self) -> Result<(), SessionError> {
        self.inner.login.choose_grok_for_a_seat().await.map(drop)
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
            let mut launch = kind.launch(start.effort, generation, first_body);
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
        self.factory_sessions_of(|mark| mark.project() == Some(project))
    }

    pub fn factory_sessions_but_seats(&self, project: ProjectId) -> Vec<SessionId> {
        let seats: HashSet<SessionId> = lock(&self.inner.factory).seats.keys().copied().collect();
        self.factory_sessions(project)
            .into_iter()
            .filter(|id| !seats.contains(id))
            .collect()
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
        match self.terminals.input(body.terminal, keys).await {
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
        let data = self.data.clone();
        let ended: Vec<(SessionId, WorkspaceId)> = blocking(move || {
            ended
                .into_iter()
                .filter(|(id, _)| !crate::skills::folder(&data, *id).exists())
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
mod tests {
    use std::net::SocketAddr;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use foundry_holder::protocol::Request;
    use foundry_proto::factory::SessionTurn;
    use foundry_proto::ids::MachineId;
    use foundry_proto::record::{AnyRecord, Record, Session, Workspace};
    use foundry_proto::state::SessionState;
    use futures::StreamExt as _;
    use tempfile::TempDir;

    use super::*;
    use crate::secrets::{GATEWAY, Kept, MemorySecrets, Secrets};
    use crate::sessions::Config;
    use crate::store::{Op, Store};
    use crate::terminals::{Output, Terminals};
    use crate::test_log::Logged;

    const WAIT: Duration = Duration::from_secs(20);
    const MODEL: &str = "test-model";
    const EFFORT: &str = "xhigh";
    const LOGIN: &str = "factory-bot";
    const TOKEN: &str = "ghp_madeUpFactoryToken1234567890abcdEFGH";
    const FIRST_LINE: &str = "/factory-build acme/widgets#7 /data/sessions/x/body.md";

    /// Stands between the daemon and the fake agent: it prints each argument it got, has
    /// `GIT_ASKPASS` answer a password prompt, and runs the agent with the same arguments.
    const SHIM: &str = r#"agent=$1; shift
printf 'ARG=%s\n' "$@"
if [ -n "$GIT_ASKPASS" ]; then
  printf 'ASKPASS=%s\n' "$("$GIT_ASKPASS" "Password for 'https://x-access-token@github.com': ")"
fi
exec "$agent" "$@""#;

    fn built(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let path = exe.parent().and_then(Path::parent).unwrap().join(name);
        assert!(
            path.exists(),
            "{} is not built: run `cargo test --workspace`",
            path.display()
        );
        path
    }

    /// A daemon's worth of sessions: real holder, the fake agent behind [`SHIM`], a store
    /// holding a token for [`LOGIN`], and the hook endpoint on a loopback port.
    struct Fx {
        data: TempDir,
        worktree: TempDir,
        /// Holds Claude Code's state file.
        _home: TempDir,
        /// The home the factory start's check of the owner's git setup reads.
        git_home: TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        terminals: Arc<Terminals>,
        config: Config,
        secrets: Arc<Kept<MemorySecrets>>,
        /// The gateway key `secrets` held at the start.
        key: String,
        sessions: Sessions,
        /// The hook port's socket, held for the fixture's life so a restart serves the same
        /// port with no moment in which another test could bind it.
        listener: std::net::TcpListener,
        server: tokio::task::JoinHandle<()>,
    }

    /// Serves `sessions`' hooks on a clone of `listener`.
    fn serve(listener: &std::net::TcpListener, sessions: &Sessions) -> tokio::task::JoinHandle<()> {
        let listener = tokio::net::TcpListener::from_std(listener.try_clone().unwrap()).unwrap();
        let router = sessions.router();
        tokio::spawn(async move {
            axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap();
        })
    }

    impl Fx {
        async fn new(script: &str) -> Fx {
            Fx::with_prefix(script, "ff").await
        }

        /// A fixture whose data dir's name starts with `prefix`.
        async fn with_prefix(script: &str, prefix: &str) -> Fx {
            let data = tempfile::Builder::new()
                .prefix(prefix)
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            let script_path = data.path().join("script.yaml");
            std::fs::write(&script_path, script).unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(data.path().join("foundry.db")).unwrap(),
            ));
            let terminals = Arc::new(Terminals::new(
                me,
                store.clone(),
                data.path(),
                built("foundry-holder"),
            ));
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let home = tempfile::tempdir().unwrap();
            let config = Config {
                codex: vec![
                    built("foundry-fake-agent").to_string_lossy().into_owned(),
                    "codex".into(),
                    "--script".into(),
                    script_path.to_string_lossy().into_owned(),
                ],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: [
                    "sh",
                    "-c",
                    SHIM,
                    "sh",
                    &built("foundry-fake-agent").to_string_lossy(),
                    "--script",
                    &script_path.to_string_lossy(),
                ]
                .map(str::to_owned)
                .to_vec(),
                claude_json: home.path().join(".claude.json"),
                hook_port: port,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            };
            let key = format!("gw-key-{}", uuid::Uuid::new_v4());
            let secrets = Arc::new(Kept::new(MemorySecrets::default()));
            secrets.set(GATEWAY, &key).unwrap();
            secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
            let git_home = tempfile::tempdir().unwrap();
            let held = git_home.path().join(".claude/skills/factory-build");
            std::fs::create_dir_all(&held).unwrap();
            std::fs::write(held.join("SKILL.md"), "# Factory build").unwrap();
            let sessions = Sessions::new(
                me,
                store.clone(),
                terminals.clone(),
                data.path(),
                config.clone(),
            )
            .with_git_home(git_home.path().to_path_buf())
            .with_secrets(secrets.clone());
            let server = serve(&listener, &sessions);
            Fx {
                data,
                worktree: tempfile::tempdir().unwrap(),
                _home: home,
                git_home,
                me,
                store,
                terminals,
                config,
                secrets,
                key,
                sessions,
                listener,
                server,
            }
        }

        /// Sessions over the same store and terminals, with or without a secret store.
        fn again(&self, with_secrets: bool) -> Sessions {
            self.again_using(with_secrets.then(|| self.secrets.clone() as Arc<dyn Secrets>))
        }

        fn again_checking(&self, sandbox: Option<SandboxCheck>) -> Sessions {
            let config = Config {
                sandbox,
                ..self.config.clone()
            };
            self.again_with(Some(self.secrets.clone()), config)
        }

        /// Sessions over the same store and terminals, with `secrets` as their store.
        fn again_using(&self, secrets: Option<Arc<dyn Secrets>>) -> Sessions {
            self.again_with(secrets, self.config.clone())
        }

        fn again_with(&self, secrets: Option<Arc<dyn Secrets>>, config: Config) -> Sessions {
            let sessions = Sessions::new(
                self.me,
                self.store.clone(),
                self.terminals.clone(),
                self.data.path(),
                config,
            )
            .with_git_home(self.git_home.path().to_path_buf());
            match secrets {
                Some(secrets) => sessions.with_secrets(secrets),
                None => sessions,
            }
        }

        fn sessions_dir(&self) -> PathBuf {
            self.data.path().join("sessions")
        }

        /// The daemon goes away and a new one takes the sessions up, serving the hooks on the
        /// same port.
        async fn restart(&mut self) {
            self.restart_with(true).await;
        }

        /// [`Fx::restart`], with or without a secret store.
        async fn restart_with(&mut self, with_secrets: bool) {
            let secrets = with_secrets.then(|| self.secrets.clone() as Arc<dyn Secrets>);
            self.restart_using(secrets).await;
        }

        /// [`Fx::restart`], with `secrets` as the new daemon's store.
        async fn restart_using(&mut self, secrets: Option<Arc<dyn Secrets>>) {
            self.restart_core(secrets, 0).await;
        }

        /// [`Fx::restart`], where the first `reads` reads of a `session_turn` record fail, adopt's
        /// among them.
        async fn restart_failing_turn_reads(&mut self, reads: usize) {
            let secrets = Some(self.secrets.clone() as Arc<dyn Secrets>);
            self.restart_core(secrets, reads).await;
        }

        async fn restart_core(&mut self, secrets: Option<Arc<dyn Secrets>>, reads: usize) {
            self.server.abort();
            let _ = (&mut self.server).await;
            let sessions = self.again_using(secrets);
            {
                let store = self.store.lock().unwrap();
                store.clear_faults();
                store.fail(Op::SessionTurn, reads);
            }
            drop(std::mem::replace(&mut self.sessions, sessions));
            self.sessions.adopt().await;
            self.server = serve(&self.listener, &self.sessions);
        }

        /// The session's `session_turn` record, as any reader sees it.
        fn turn_of(&self, id: SessionId) -> Option<SessionTurn> {
            self.store.lock().unwrap().session_turn(id).unwrap()
        }

        fn turn_file(&self, id: SessionId, turn: u64) -> PathBuf {
            self.sessions_dir()
                .join(id.to_string())
                .join("turns")
                .join(format!("{turn}.txt"))
        }

        /// Waits until the record shows `turn` and `prompts`.
        async fn until_turn(&self, id: SessionId, turn: u64, prompts: u64) {
            until(&format!("turn {turn} and {prompts} prompts"), || {
                self.turn_of(id)
                    .is_some_and(|t| t.turn == turn && t.prompts == prompts)
            })
            .await;
        }

        /// Types `keys` into the session's terminal, as a person at the keyboard would.
        async fn type_keys(&self, id: SessionId, keys: Vec<u8>) {
            self.terminals
                .input(self.terminal_of(id), bytes::Bytes::from(keys))
                .await
                .unwrap();
        }

        /// Writes this machine's record of `workspace`, archived or not.
        fn archive(&self, workspace: WorkspaceId, project: ProjectId, deleted: bool) {
            let mut store = self.store.lock().unwrap();
            let record = Record {
                owner: self.me,
                version: store.own_next_version().unwrap(),
                deleted,
                body: Workspace {
                    id: workspace,
                    project,
                    name: "w".into(),
                    branch: "w".into(),
                    base: "main".into(),
                    setup: None,
                },
            };
            store.apply(&AnyRecord::Workspace(record), self.me).unwrap();
        }

        /// The next `count` writes of a `session_turn` record fail, as a busy store would.
        fn fail_turn_writes(&self, count: usize) {
            self.store.lock().unwrap().fail(Op::ApplyFactory, count);
        }

        /// Replaces the script a session started from now on runs.
        fn rescript(&self, script: &str) {
            std::fs::write(self.data.path().join("script.yaml"), script).unwrap();
        }

        fn message(line: &str) -> Message {
            Message {
                line: line.into(),
                body: None,
            }
        }

        /// That the file `line` names as its last word holds `body`, is private, and is in the
        /// session's own folder, not in the worktree.
        fn assert_body_file(&self, id: SessionId, line: &str, body: &str) {
            let path = PathBuf::from(line.rsplit(' ').next().unwrap());
            assert!(!line.contains(BODY_PATH), "{line}");
            let folder = self.sessions_dir().join(id.to_string()).join("messages");
            assert!(
                path.starts_with(&folder),
                "{} not in {}",
                path.display(),
                folder.display()
            );
            assert!(!path.starts_with(self.worktree.path()));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(&folder), 0o700);
        }

        fn settings_file(&self, id: SessionId) -> PathBuf {
            self.sessions_dir().join(format!("{id}.json"))
        }

        fn mark_file(&self, id: SessionId) -> PathBuf {
            self.sessions_dir().join(id.to_string()).join("factory")
        }

        fn start_for(&self, project: ProjectId) -> FactoryStart {
            FactoryStart {
                project,
                login: LOGIN.into(),
                model: MODEL.into(),
                effort: EFFORT.into(),
                run: None,
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            }
        }

        fn line(&self) -> Message {
            Message {
                line: FIRST_LINE.into(),
                body: None,
            }
        }

        async fn start_factory(&self, workspace: WorkspaceId, project: ProjectId) -> SessionId {
            self.sessions
                .start_factory(
                    workspace,
                    self.worktree.path(),
                    self.start_for(project),
                    self.line(),
                )
                .await
                .unwrap()
        }

        fn state(&self, id: SessionId) -> Option<SessionState> {
            let store = self.store.lock().unwrap();
            store
                .since(self.me, 0)
                .unwrap()
                .into_iter()
                .filter_map(|record| match record {
                    AnyRecord::Session(r) if r.body.id == id => Some(r),
                    _ => None,
                })
                .next_back()
                .map(|r: Record<Session>| r.body.state)
        }

        fn session_records(&self) -> usize {
            let store = self.store.lock().unwrap();
            store
                .since(self.me, 0)
                .unwrap()
                .into_iter()
                .filter(|record| matches!(record, AnyRecord::Session(_)))
                .count()
        }

        fn terminal_of(&self, id: SessionId) -> foundry_proto::ids::TerminalId {
            let store = self.store.lock().unwrap();
            store
                .since(self.me, 0)
                .unwrap()
                .into_iter()
                .filter_map(|record| match record {
                    AnyRecord::Session(r) if r.body.id == id => Some(r.body.terminal),
                    _ => None,
                })
                .next_back()
                .unwrap()
        }

        /// What the session's terminal showed, read until `done` holds for it.
        async fn shown(&self, id: SessionId, done: impl Fn(&str) -> bool) -> String {
            let terminal = self.terminal_of(id);
            let (snapshot, mut output) = self.terminals.attach(terminal).await.unwrap();
            read_until(&snapshot.bytes, &mut output, done).await
        }

        /// That nothing of a refused start is left: no record, no file, nothing live.
        fn assert_nothing_left(&self, sessions: &Sessions, project: ProjectId) {
            assert_eq!(self.session_records(), 0);
            let left: Vec<_> = std::fs::read_dir(self.sessions_dir())
                .map(|entries| entries.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            assert!(left.is_empty(), "left behind: {left:?}");
            assert!(crate::sessions::lock(&sessions.inner.live).is_empty());
            assert!(
                crate::sessions::lock(&sessions.inner.factory)
                    .marks
                    .is_empty()
            );
            assert!(sessions.factory_sessions(project).is_empty());
        }
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            self.server.abort();
            let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    use std::io::Write as _;
                    let _ = stream.write_all(&Request::Close.encode());
                }
            }
        }
    }

    async fn read_until(
        snapshot: &[u8],
        stream: &mut Output,
        done: impl Fn(&str) -> bool,
    ) -> String {
        let mut seen = snapshot.to_vec();
        let deadline = Instant::now() + WAIT;
        while !done(&String::from_utf8_lossy(&seen)) {
            let left = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(left, stream.next()).await {
                Ok(Some(Ok(bytes))) => seen.extend_from_slice(&bytes),
                other => panic!(
                    "no more output ({:?}); seen: {:?}",
                    other.map(|o| o.is_some()),
                    String::from_utf8_lossy(&seen)
                ),
            }
        }
        String::from_utf8_lossy(&seen).into_owned()
    }

    async fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The `ARG=` lines of what the shim printed.
    fn args(text: &str) -> Vec<String> {
        text.lines()
            .filter_map(|l| l.trim_end().strip_prefix("ARG=").map(str::to_owned))
            .collect()
    }

    /// The value of the line that starts with `name=`, when it is complete.
    fn value(text: &str, name: &str) -> Option<String> {
        let printed = text.rfind('\n').map_or("", |end| &text[..end]);
        printed
            .lines()
            .find_map(|l| l.trim_end().strip_prefix(name).map(str::to_owned))
    }

    /// The values of every complete line that starts with `name`, in order.
    fn all_values(text: &str, name: &str) -> Vec<String> {
        let printed = text.rfind('\n').map_or("", |end| &text[..end]);
        printed
            .lines()
            .filter_map(|l| l.trim_end().strip_prefix(name).map(str::to_owned))
            .collect()
    }

    const ENV_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GIT_CONFIG_COUNT
- print_env: GIT_CONFIG_KEY_0
- print_env: GIT_CONFIG_VALUE_0
- print_env: GITHUB_TOKEN
- print_env: GH_ENTERPRISE_TOKEN
- print_env: GITHUB_ENTERPRISE_TOKEN
- print_env: GIT_CONFIG_PARAMETERS
- print_env: GIT_ALLOW_PROTOCOL
- print_env: GIT_CONFIG_GLOBAL
- print_env: GIT_CONFIG_NOSYSTEM
- print_env: FOUNDRY_GIT_TOKEN
- wait_input
";

    #[tokio::test]
    async fn a_factory_start_gives_claude_the_flags_the_key_the_token_and_an_askpass_and_logs_no_token()
     {
        let _ = Logged::everywhere();
        let f = Fx::new(ENV_SCRIPT).await;
        let project = ProjectId::random();

        let id = f.start_factory(WorkspaceId::random(), project).await;

        let seen = f
            .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
            .await;
        let args = args(&seen);
        let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
        assert!(
            args.contains(&"--dangerously-skip-permissions".to_string()),
            "{args:?}"
        );
        assert_eq!(args[at("--effort") + 1], EFFORT, "{args:?}");
        assert!(
            args.contains(&"--strict-mcp-config".to_string()),
            "{args:?}"
        );
        assert_eq!(
            args[at("--autocompact") + 1],
            claude::FACTORY_AUTOCOMPACT,
            "{args:?}"
        );
        assert_eq!(
            args[at("--setting-sources") + 1],
            "project,local",
            "{args:?}"
        );
        assert!(args.contains(&"--add-dir".to_string()), "{args:?}");
        assert_eq!(args[at("--model") + 1], MODEL, "{args:?}");
        assert_eq!(
            args[at("--settings") + 1],
            f.settings_file(id).to_string_lossy(),
            "{args:?}"
        );
        assert!(!args.iter().any(|a| a.contains(TOKEN)), "{args:?}");

        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
        assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
        assert_eq!(settings["enableAllProjectMcpServers"], false, "{settings}");
        assert_eq!(
            settings["attribution"],
            serde_json::json!({"commit": "", "pr": "", "sessionUrl": false}),
            "{settings}"
        );
        assert!(settings["hooks"]["SessionStart"].is_array(), "{settings}");

        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));
        assert_eq!(value(&seen, "FOUNDRY_GIT_TOKEN=").as_deref(), Some(TOKEN));
        assert_eq!(value(&seen, "ASKPASS=").as_deref(), Some(TOKEN), "{seen}");
        assert_eq!(value(&seen, "GIT_CONFIG_COUNT=").as_deref(), Some("3"));
        assert_eq!(
            value(&seen, "GIT_CONFIG_KEY_0=").as_deref(),
            Some("credential.helper")
        );
        assert_eq!(value(&seen, "GIT_CONFIG_VALUE_0=").as_deref(), Some(""));
        for blank in [
            "GITHUB_TOKEN=",
            "GH_ENTERPRISE_TOKEN=",
            "GITHUB_ENTERPRISE_TOKEN=",
        ] {
            assert_eq!(value(&seen, blank).as_deref(), Some(""), "{blank} {seen}");
        }
        let parameters = value(&seen, "GIT_CONFIG_PARAMETERS=").unwrap();
        assert!(parameters.starts_with("'author.name=' "), "{seen}");
        assert_eq!(
            value(&seen, "GIT_ALLOW_PROTOCOL=").as_deref(),
            Some("https")
        );
        // The owner's config is kept: we give the session no isolation. The test process's own
        // environment is inherited, so the session sees exactly the value the test process has,
        // which a factory gate's terminal sets to `/dev/null` and `1`, and nothing we set.
        for name in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM"] {
            assert_eq!(
                value(&seen, &format!("{name}=")),
                std::env::var(name).ok(),
                "{name} {seen}"
            );
        }

        let mark = f.mark_file(id);
        assert_eq!(
            std::fs::read_to_string(&mark).unwrap(),
            format!("{project}\nbuild\n")
        );
        assert_eq!(
            std::fs::metadata(&mark).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(mark.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(f.sessions.is_factory(id), Some(project));
        assert_eq!(f.sessions.factory_sessions(project), [id]);
        assert!(f.sessions.factory_sessions(ProjectId::random()).is_empty());

        // A refusal before the token is read: this holds the token only if it leaked earlier.
        // The failure after the read is checked in the folder test below.
        let refused = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                FactoryStart {
                    login: "nobody".into(),
                    ..f.start_for(project)
                },
                f.line(),
            )
            .await
            .unwrap_err();
        assert!(!format!("{refused} {refused:?}").contains(TOKEN));
        assert!(!Logged::everywhere().text().contains(TOKEN));
    }

    #[tokio::test]
    async fn a_local_factory_start_lists_the_hub_once_for_the_check_and_the_stage() {
        let f = Fx::new(ENV_SCRIPT).await;
        let hub = f.git_home.path().join(".claude/skills");
        let skill = hub.join(crate::skills::hub::FACTORY_BUILD);
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
        let before = crate::skills::hub::times_listed(&hub);

        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        let seen = f
            .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
            .await;

        assert!(args(&seen).iter().any(|a| a == "--add-dir"), "{seen}");
        assert_eq!(crate::skills::hub::times_listed(&hub) - before, 1);
    }

    #[tokio::test]
    async fn a_factory_start_passes_the_hub_stage_and_trusts_it() {
        let f = Fx::new(ENV_SCRIPT).await;
        let skill = f.git_home.path().join(".claude/skills/factory-build");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();

        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        let seen = f
            .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
            .await;
        let args = args(&seen);
        let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
        assert_eq!(
            args[at("--setting-sources") + 1],
            "project,local",
            "{args:?}"
        );
        let expected_stage = std::fs::canonicalize(f.data.path().join("hub-stage")).unwrap();
        assert_eq!(
            args[at("--add-dir") + 1],
            expected_stage.to_string_lossy(),
            "{args:?}"
        );
        assert_eq!(
            std::fs::read_link(expected_stage.join(".claude/skills")).unwrap(),
            f.git_home.path().join(".claude/skills")
        );
        assert_eq!(
            std::fs::read_to_string(expected_stage.join(".claude/skills/factory-build/SKILL.md"))
                .unwrap(),
            "# Factory build"
        );
        let state: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&f.config.claude_json).unwrap()).unwrap();
        let key = expected_stage.to_string_lossy();
        assert_eq!(
            state["projects"][key.as_ref()]["hasTrustDialogAccepted"],
            true,
            "{state}"
        );
    }

    #[tokio::test]
    async fn a_factory_start_whose_hub_link_cannot_be_placed_fails_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let skill = f.git_home.path().join(".claude/skills/factory-build");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
        let skills = f.data.path().join("hub-stage/.claude/skills");
        std::fs::create_dir_all(&skills).unwrap();
        std::fs::write(skills.join("kept"), "").unwrap();

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::Io { .. }), "{error}");
        assert!(
            error.to_string().contains("replace the hub link"),
            "{error}"
        );
        f.assert_nothing_left(&f.sessions, project);
        let terminals: Vec<_> = std::fs::read_dir(f.data.path().join("terminals"))
            .map(|entries| entries.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        assert!(
            terminals.is_empty(),
            "a terminal was launched: {terminals:?}"
        );
        let mut staged: Vec<_> = std::fs::read_dir(&skills)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        staged.sort();
        assert_eq!(staged, ["kept"]);
    }

    #[tokio::test]
    async fn a_factory_start_whose_hub_stage_cannot_be_trusted_fails_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let skill = f.git_home.path().join(".claude/skills/factory-build");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
        let stage = std::fs::canonicalize(f.data.path())
            .unwrap()
            .join("hub-stage");
        let stage = stage.to_string_lossy().into_owned();
        let mut projects = serde_json::Map::new();
        projects.insert(stage.clone(), "not an object".into());
        let state = serde_json::json!({ "projects": projects });
        std::fs::write(&f.config.claude_json, state.to_string()).unwrap();

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::ClaudeState { .. }), "{error}");
        f.assert_nothing_left(&f.sessions, project);
        let terminals: Vec<_> = std::fs::read_dir(f.data.path().join("terminals"))
            .map(|entries| entries.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        assert!(
            terminals.is_empty(),
            "a terminal was launched: {terminals:?}"
        );
        let after: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&f.config.claude_json).unwrap()).unwrap();
        assert_eq!(
            after["projects"][stage.as_str()],
            "not an object",
            "{after}"
        );
    }

    #[tokio::test]
    async fn the_first_messages_line_is_typed_as_the_first_prompt() {
        let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;

        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        assert_eq!(typed, FIRST_LINE);

        // The token is in one file only, this session's given file, which is `0600` and lives
        // as long as the session: in no other file under the data dir, nor in Claude Code's
        // state file.
        let given = f.sessions_dir().join(format!("{id}.given"));
        assert_eq!(
            std::fs::metadata(&given).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(std::fs::read_to_string(&given).unwrap().contains(TOKEN));
        let mut files = vec![f.config.claude_json.clone()];
        let mut dirs = vec![f.data.path().to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    dirs.push(entry.path());
                } else if kind.is_file() && entry.path() != given {
                    files.push(entry.path());
                }
            }
        }
        assert!(files.len() > 3, "{files:?}");
        for file in files {
            let bytes = std::fs::read(&file).unwrap_or_default();
            assert!(
                !bytes.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()),
                "the token is in {}",
                file.display()
            );
        }
    }

    #[tokio::test]
    async fn each_start_reads_the_token_again() {
        let f = Fx::new("- print_env: GH_TOKEN\n- wait_input\n").await;
        let other = "ghp_anotherMadeUpToken0987654321zyxwvuTSRQ";

        let first = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        let seen = f.shown(first, |t| value(t, "GH_TOKEN=").is_some()).await;
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));

        f.secrets.set(&format!("github:{LOGIN}"), other).unwrap();
        let second = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        let seen = f.shown(second, |t| value(t, "GH_TOKEN=").is_some()).await;
        assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(other));
    }

    #[tokio::test]
    async fn end_factory_is_ok_when_one_terminal_is_already_closed_and_ends_the_other() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let w = WorkspaceId::random();
        let first = f.start_factory(w, project).await;
        let second = f.start_factory(w, project).await;

        f.terminals.close(f.terminal_of(first)).await.unwrap();
        f.sessions.end_factory(w).await.unwrap();

        until("the second session to end", || {
            f.state(second).is_some_and(SessionState::is_ended)
        })
        .await;
        assert_eq!(f.state(second), Some(SessionState::Finished));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn end_factory_ends_a_start_that_is_still_in_flight() {
        let f = Arc::new(Fx::new("- wait_input\n").await);
        let project = ProjectId::random();
        let w = WorkspaceId::random();
        let held = f.sessions.inner.launch_gate.lock().await;
        let start = tokio::spawn({
            let f = f.clone();
            async move { f.start_factory(w, project).await }
        });
        until("the start to be live", || {
            !crate::sessions::lock(&f.sessions.inner.live).is_empty()
        })
        .await;
        let end = tokio::spawn({
            let f = f.clone();
            async move { f.sessions.end_factory(w).await }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!start.is_finished() && !end.is_finished());
        drop(held);

        let id = start.await.unwrap();
        end.await.unwrap().unwrap();
        until("the session in flight to end", || {
            f.state(id).is_some_and(SessionState::is_ended)
        })
        .await;
        assert_eq!(f.state(id), Some(SessionState::Finished));
    }

    /// `git` run as a factory session's child would, with HOME and XDG_CONFIG_HOME at `home`
    /// (where the owner's `.gitconfig` is), and over a `GIT_CONFIG_PARAMETERS` that names a
    /// helper, as an inherited one could. The test keeps the box's own `/etc/gitconfig` out.
    fn factory_git(home: &Path, args: &[&str], identities: &Identities) -> Command {
        let data = tempfile::tempdir().unwrap();
        let secrets = MemorySecrets::default();
        secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
        let own = data.path().join("own");
        let env = factory_env(&secrets, LOGIN, data.path(), &own, identities).unwrap();
        let mut git = Command::new("git");
        git.args(args)
            .current_dir(home)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_CONFIG_GLOBAL")
            .env("GIT_SSH_COMMAND", "false");
        git.env("GIT_CONFIG_PARAMETERS", "'credential.helper'='store'");
        git.envs(env);
        git
    }

    fn out(mut git: Command) -> String {
        let out = git.output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn the_session_keeps_the_owners_git_config_and_has_no_credential_helper() {
        let home = tempfile::tempdir().unwrap();
        let hooks = home.path().join("hooks");
        std::fs::write(home.path().join("ignore"), ".env\n").unwrap();
        std::fs::write(
            home.path().join(".gitconfig"),
            format!(
                "[user]\n\tname = Owner Name\n\temail = owner@example.com\n\
                 [core]\n\texcludesFile = {}\n\thooksPath = {}\n\
                 [credential]\n\thelper = store\n",
                home.path().join("ignore").display(),
                hooks.display()
            ),
        )
        .unwrap();
        let repo = tempfile::tempdir().unwrap();
        let (_, identities) = commit_identity::octocat();
        let git = |args: &[&str]| {
            let mut git = factory_git(home.path(), args, &identities);
            git.current_dir(repo.path());
            git
        };
        assert!(git(&["init", "-q"]).output().unwrap().status.success());

        assert_eq!(
            out(git(&["config", "user.name"])).trim(),
            commit_identity::NAME
        );
        assert_eq!(
            out(git(&["config", "user.email"])).trim(),
            commit_identity::EMAIL
        );
        assert_eq!(
            out(git(&["check-ignore", ".env"])).trim(),
            ".env",
            "the owner's global ignore file applies"
        );
        assert_eq!(
            out(git(&["config", "core.hooksPath"])).trim(),
            hooks.to_string_lossy()
        );
        // The last value git reads is the empty one: no helper is in effect.
        let helpers = out(git(&["config", "--get-all", "credential.helper"]));
        assert_eq!(helpers.lines().last(), Some(""), "{helpers:?}");
        let protocol = git(&["--version"])
            .get_envs()
            .find(|(k, _)| *k == "GIT_ALLOW_PROTOCOL")
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()));
        assert_eq!(protocol.as_deref(), Some("https"));
        let ssh = git(&["ls-remote", "ssh://localhost/x"]).output().unwrap();
        assert!(
            String::from_utf8_lossy(&ssh.stderr).contains("not allowed"),
            "{}",
            String::from_utf8_lossy(&ssh.stderr)
        );
    }

    #[tokio::test]
    async fn a_start_for_a_login_with_no_token_is_refused_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let start = FactoryStart {
            login: "nobody".into(),
            ..f.start_for(project)
        };

        let error = f
            .sessions
            .start_factory(WorkspaceId::random(), f.worktree.path(), start, f.line())
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::NoToken(_)), "{error}");
        f.assert_nothing_left(&f.sessions, project);
    }

    #[tokio::test]
    async fn a_start_with_no_secret_store_is_refused_as_no_token_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let bare = f.again(false);

        let error = bare
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::NoToken(_)), "{error}");
        f.assert_nothing_left(&bare, project);
    }

    /// A store that holds the factory token and cannot list what it holds, so nothing can be
    /// hidden.
    struct Unlistable;

    impl Secrets for Unlistable {
        fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
            Ok(match name {
                GATEWAY => Some("gw-key".to_owned()),
                name => (name == format!("github:{LOGIN}")).then(|| TOKEN.to_owned()),
            })
        }

        fn set(&self, _: &str, _: &str) -> Result<(), crate::secrets::SecretsError> {
            Ok(())
        }

        fn update(
            &self,
            _: &str,
            _: crate::secrets::Edit<'_>,
        ) -> Result<(), crate::secrets::SecretsError> {
            Ok(())
        }
    }

    const IDLE: &str = "- hook: {event: SessionStart}\n";

    #[tokio::test(flavor = "multi_thread")]
    async fn the_turn_file_is_on_disk_before_a_reader_sees_the_new_turn() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"all done\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        let terminal = f.terminal_of(id);
        // Another thread holds the store: no record can be written while the Stop is applied,
        // so a turn file that is there now was written first.
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn({
            let store = f.store.clone();
            move || {
                let _held = crate::sessions::lock(&store);
                held_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }
        });
        held_rx.recv().unwrap();
        f.terminals
            .input(terminal, bytes::Bytes::from_static(b"\n"))
            .await
            .unwrap();
        until("the turn file", || f.turn_file(id, 1).exists()).await;
        assert_eq!(
            std::fs::read_to_string(f.turn_file(id, 1)).unwrap(),
            "all done"
        );
        release_tx.send(()).unwrap();
        holder.join().unwrap();

        f.until_turn(id, 1, 0).await;
        assert_eq!(
            std::fs::read_to_string(f.turn_file(id, 1)).unwrap(),
            "all done"
        );
    }

    #[tokio::test]
    async fn a_final_message_of_8000_characters_is_kept_whole_and_a_github_token_in_it_is_hidden() {
        let url = "https://github.com/acme/widgets/pull/123";
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let mut text = format!("FACTORY-DONE: {url} at {sha} with {TOKEN} ");
        while text.len() < 8000 {
            text.push_str("abcdefghi jklmno\npqrst ");
        }
        text.truncate(8000);
        assert_eq!(text.chars().count(), 8000);
        let script = format!(
            "{IDLE}- stop: {{last_assistant_message: {}}}\n- wait_input\n",
            serde_json::Value::from(text.as_str())
        );
        let f = Fx::new(&script).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 0).await;

        let kept = f.sessions.turn_text(id, 1).await.unwrap().message;
        assert_eq!(kept, text.replace(TOKEN, "***"));
        assert!(kept.contains(url) && kept.contains(sha) && !kept.contains(TOKEN));
        let mode = std::fs::metadata(f.turn_file(id, 1))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[tokio::test]
    async fn the_gateway_key_and_a_live_sessions_token_in_a_final_message_are_hidden() {
        let f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
        let other = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        // Idle says the agent read its script, so the next write cannot reach it half done.
        until("the other session to be idle", || {
            f.state(other) == Some(SessionState::Idle)
        })
        .await;
        let token = crate::sessions::lock(&f.sessions.inner.live)[&other]
            .token
            .clone();
        let message = format!("key {} and token {token} end", f.key);
        std::fs::write(
            f.data.path().join("script.yaml"),
            format!("{IDLE}- stop: {{last_assistant_message: \"{message}\"}}\n- wait_input\n"),
        )
        .unwrap();
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 0).await;

        assert_eq!(
            f.sessions.turn_text(id, 1).await.unwrap().message,
            "key *** and token *** end"
        );
    }

    #[tokio::test]
    async fn after_a_restart_the_old_key_and_gh_token_stay_hidden_in_a_brief_and_a_turn_file() {
        let mut f = Fx::new("- wait_input\n").await;
        f.rescript(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"key {} token {TOKEN} end\"}}\n\
             - wait_input\n",
            f.key
        ));
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        let given = f.sessions_dir().join(format!("{id}.given"));
        assert_eq!(
            std::fs::metadata(&given).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let held = std::fs::read_to_string(&given).unwrap();
        assert!(held.contains(&f.key) && held.contains(TOKEN), "{held}");

        // The key was replaced and the login's token too, and the daemon restarted: its store
        // holds neither, and nothing but the given file remembers them.
        let fresh = Arc::new(Kept::new(MemorySecrets::default()));
        fresh.set(GATEWAY, "gw-key-the-newer-one").unwrap();
        fresh
            .set(&format!("github:{LOGIN}"), "ghp_the_newer_one")
            .unwrap();
        f.restart_using(Some(fresh.clone() as Arc<dyn Secrets>))
            .await;
        assert!(fresh.hidden().unwrap().contains(&f.key), "held again");
        assert!(fresh.hidden().unwrap().contains(&TOKEN.to_owned()));

        f.type_keys(id, b"\n".to_vec()).await;
        until("the turn", || f.turn_of(id).is_some_and(|t| t.turn >= 1)).await;

        assert_eq!(
            f.sessions.turn_text(id, 1).await.unwrap().message,
            "key *** token *** end"
        );
        let said = f.sessions.briefs()[&id].said.clone().unwrap();
        assert!(!said.contains(&f.key) && !said.contains(TOKEN), "{said}");
    }

    #[tokio::test]
    async fn a_session_adopted_with_no_given_file_gets_one_from_the_stores_gateway_key() {
        let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        // What a session started by the release before this one has: no given file.
        let given = f.sessions_dir().join(format!("{id}.given"));
        std::fs::remove_file(&given).unwrap();

        let inner = Arc::new(MemorySecrets::default());
        let fresh = Arc::new(Kept::new(inner.clone()));
        fresh.set(GATEWAY, "gw-key-the-store-has-now").unwrap();
        f.restart_using(Some(fresh.clone() as Arc<dyn Secrets>))
            .await;

        assert_eq!(
            std::fs::metadata(&given).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let held = std::fs::read_to_string(&given).unwrap();
        assert!(held.contains("gw-key-the-store-has-now"), "{held}");
        // Replaced behind Kept's back, so only what the session holds hides it.
        inner.set(GATEWAY, "gw-key-after-that").unwrap();
        assert!(
            fresh
                .hidden()
                .unwrap()
                .contains(&"gw-key-the-store-has-now".to_owned())
        );
    }

    #[tokio::test]
    async fn a_given_file_that_cannot_be_read_is_warned_of_by_session_and_never_by_value() {
        let logged = Logged::everywhere();
        let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        let given = f.sessions_dir().join(format!("{id}.given"));
        std::fs::write(&given, "not json, gw-key-in-a-broken-file").unwrap();

        f.restart().await;

        let text = logged.text();
        let warned = text
            .lines()
            .any(|line| line.contains(&id.to_string()) && line.contains("given file"));
        assert!(warned, "{text}");
        assert!(!text.contains("gw-key-in-a-broken-file"), "{text}");
        assert_eq!(
            std::fs::read_to_string(&given).unwrap(),
            "not json, gw-key-in-a-broken-file",
            "left as it was"
        );
    }

    #[tokio::test]
    async fn a_message_is_not_kept_when_there_is_no_secret_store() {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"plain words\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        f.restart_with(false).await;

        f.type_keys(id, b"\n".to_vec()).await;

        f.until_turn(id, 1, 0).await;
        assert_eq!(
            f.sessions.turn_text(id, 1).await.unwrap().message,
            crate::secrets::HIDDEN_UNREADABLE
        );
    }

    #[tokio::test]
    async fn a_stop_while_already_idle_still_raises_turn() {
        let f = Fx::new(&format!(
            "{IDLE}- stop: {{last_assistant_message: \"first message\"}}\n\
             - stop: {{last_assistant_message: \"second message\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 2, 0).await;

        assert_eq!(f.state(id), Some(SessionState::Idle));
        let text = |n| f.sessions.turn_text(id, n);
        assert_eq!(text(1).await.unwrap().message, "first message");
        assert_eq!(text(2).await.unwrap().message, "second message");
        assert_eq!(text(0).await.unwrap().message, "");
        assert_eq!(text(3).await, None);
        assert_eq!(f.sessions.turn_text(SessionId::random(), 1).await, None);
    }

    #[tokio::test]
    async fn each_prompt_adds_one_to_prompts() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"two\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;

        let before = f
            .sessions
            .send_factory(id, Fx::message("go on"), None)
            .await;

        assert_eq!(before, Ok(1));
        f.until_turn(id, 2, 2).await;
        assert!(!f.turn_of(id).unwrap().question);
    }

    /// When a permission dialog shows after all, the question names what it asks about: the tool
    /// and its command, from the `PermissionRequest` posted just before it. Claude Code
    /// 2.1.332's own notice says only "Claude needs your permission".
    #[tokio::test]
    async fn a_permission_prompt_names_the_tool_and_command_its_request_asked_about() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: PreToolUse, tool_name: Bash}}\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, agent_type: general-purpose, \
             tool_input: {{command: \"cd $W; rm -rf .factory/warp-run/*\"}}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(
            asked.question.as_deref(),
            Some(
                "Claude needs your permission\n\nTool: Bash\nCommand: cd $W; rm -rf \
                 .factory/warp-run/*\nAsked by: a general-purpose subagent"
            )
        );
        assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
    }

    /// The `PreToolUse` of the call a request asks about does not drop it, whichever of the two
    /// Claude Code posts first: the question still names the call.
    #[tokio::test]
    async fn a_permission_prompt_names_its_call_when_the_calls_pre_tool_use_comes_after_the_request()
     {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: PreToolUse, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(
            asked.question.as_deref(),
            Some("Claude needs your permission\n\nTool: Bash\nCommand: rm -rf \"$(cat x)\"")
        );
    }

    /// A refused request is over once the agent makes its next call: a dialog that shows later
    /// in the same turn, for a call whose request was never posted, does not name it.
    #[tokio::test]
    async fn a_refused_permission_request_is_not_named_by_a_question_after_the_next_call() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: PreToolUse, tool_name: Read}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(
            asked.question.as_deref(),
            Some("Claude needs your permission")
        );
    }

    /// A prompt that comes with no `Stop` before it, as after an interrupted turn, drops a
    /// refused request too: a question in the new turn does not name it.
    #[tokio::test]
    async fn a_refused_permission_request_is_not_named_by_a_question_after_a_new_prompt() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: UserPromptSubmit, prompt: \"go on\"}}\n\
             - notify: \"Which branch?\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("Which branch?"));
    }

    /// A turn that ends while a background agent works still drops a refused request: the
    /// session goes on working, and a dialog the agent raises later does not name it.
    #[tokio::test]
    async fn a_refused_permission_request_is_not_named_by_a_question_after_the_turn_ends() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - hook: {{event: Stop, last_assistant_message: \"waiting on the agent\", \
             background_tasks: {AGENT_IN_FLIGHT}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(
            asked.question.as_deref(),
            Some("Claude needs your permission")
        );
    }

    /// A token or the gateway key in the command a request asks about is hidden in the question
    /// that names it, which the factory posts on the issue.
    #[tokio::test]
    async fn a_permission_prompt_names_its_command_with_the_gateway_key_and_a_token_hidden() {
        let f = Fx::new("- wait_input\n").await;
        f.rescript(&format!(
            "- hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"git push https://x:{TOKEN}@github.com/o/r --key {}\"}}}}\n\
             - notify: \"Claude needs your permission\"\n- wait_input\n",
            f.key
        ));
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let question = f.sessions.turn_text(id, 0).await.unwrap().question.unwrap();
        assert_eq!(
            question,
            "Claude needs your permission\n\nTool: Bash\n\
             Command: git push https://***@github.com/o/r --key ***"
        );
        let file =
            std::fs::read_to_string(f.sessions_dir().join(id.to_string()).join("question.txt"))
                .unwrap();
        assert!(!file.contains(TOKEN) && !file.contains(&f.key), "{file}");
    }

    /// What a request asked about is kept on disk with the same secrets hidden, before any
    /// question names it.
    #[tokio::test]
    async fn a_permission_request_is_kept_with_the_gateway_key_and_a_token_hidden() {
        let f = Fx::new("- wait_input\n").await;
        f.rescript(&format!(
            "- hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"git push https://x:{TOKEN}@github.com/o/r --key {}\"}}}}\n\
             - wait_input\n",
            f.key
        ));
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        let asked = f.sessions_dir().join(id.to_string()).join("asked.txt");

        until("the asked file", || asked.exists()).await;

        assert_eq!(
            std::fs::read_to_string(&asked).unwrap(),
            "Tool: Bash\nCommand: git push https://***@github.com/o/r --key ***"
        );
    }

    /// A request the hook refused asks nothing, and what it asked about is not put on a later
    /// question once the turn has ended and a new prompt has come.
    #[tokio::test]
    async fn a_refused_permission_request_asks_nothing_and_names_no_later_question() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: PermissionRequest, tool_name: Bash, \
             tool_input: {{command: \"rm -rf \\\"$(cat x)\\\"\"}}}}\n\
             - stop: {{last_assistant_message: \"it was refused\"}}\n\
             - wait_prompt\n- notify: \"Which branch?\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;
        assert!(!f.turn_of(id).unwrap().question);
        assert_eq!(f.sessions.turn_text(id, 1).await.unwrap().question, None);
        assert_eq!(f.state(id), Some(SessionState::Idle));

        f.sessions
            .send_factory(id, Fx::message("go on"), None)
            .await
            .unwrap();
        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("Which branch?"));
    }

    #[tokio::test]
    async fn a_notification_writes_the_question_and_the_next_prompt_clears_it() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- notify: \"May I delete the repo?\"\n- wait_prompt\n\
             - stop: {{last_assistant_message: \"ok\"}}\n- notify: \"idle for a minute\"\n\
             - stop: {{last_assistant_message: \"again\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;
        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("May I delete the repo?"));
        assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
        let question = f.sessions_dir().join(id.to_string()).join("question.txt");
        let mode = std::fs::metadata(&question).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        f.type_keys(id, claude::typed_prompt("yes, go ahead")).await;

        // The notification after the first stop asks nothing: the session is idle.
        f.until_turn(id, 2, 2).await;
        let record = f.turn_of(id).unwrap();
        assert!(!record.question);
        assert_eq!(f.sessions.turn_text(id, 2).await.unwrap().question, None);
        assert!(!question.exists());
    }

    #[tokio::test]
    async fn send_factory_to_a_working_session_is_not_idle() {
        let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the prompt", || {
            f.turn_of(id).is_some_and(|t| t.prompts == 1)
        })
        .await;
        assert_eq!(f.state(id), Some(SessionState::Working));

        let sent = f
            .sessions
            .send_factory(
                id,
                Message::new(format!("never typed {BODY_PATH}"), "body".into()),
                None,
            )
            .await;

        assert_eq!(sent, Err(SendRefused::NotIdle));
        let folder = f.sessions_dir().join(id.to_string());
        assert!(!folder.join("messages").exists());
    }

    #[tokio::test]
    async fn send_factory_to_a_session_that_waits_on_a_question_is_not_idle_and_types_nothing() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- notify: \"May I?\"\n- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the question", || {
            f.state(id) == Some(SessionState::WaitingForYou)
        })
        .await;

        let sent = f
            .sessions
            .send_factory(
                id,
                Message::new(format!("/continue {BODY_PATH}"), "body".into()),
                None,
            )
            .await;

        assert_eq!(sent, Err(SendRefused::NotIdle));
        let folder = f.sessions_dir().join(id.to_string());
        assert!(!folder.join("messages").exists());
        // The first line the agent reads after the question is the marker, so the refused one
        // was never typed into the prompt that asked.
        f.type_keys(id, claude::typed_prompt("marker")).await;
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE=")[0], "\"marker\"");
        assert!(!seen.contains("/continue"), "{seen}");
    }

    #[tokio::test]
    async fn a_send_with_only_if_prompts_below_the_count_is_count_rose_and_types_nothing() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;

        let refused = f
            .sessions
            .send_factory(
                id,
                Message::new("refused-line {body}".into(), "refused-body".into()),
                Some(0),
            )
            .await;

        assert_eq!(refused, Err(SendRefused::CountRose { now: 1 }));
        assert!(
            !f.sessions_dir()
                .join(id.to_string())
                .join("messages")
                .exists()
        );
        // A probe goes through and is the only line the agent reads, so the refused one never
        // reached the terminal, which echoes what is typed.
        let sent = f
            .sessions
            .send_factory(id, Fx::message("probe"), Some(1))
            .await;
        assert_eq!(sent, Ok(1));
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
        assert!(!seen.contains("refused"), "{seen}");
    }

    #[tokio::test]
    async fn a_first_prompt_typed_and_not_yet_counted_refuses_a_resend_by_count_as_count_rose() {
        let f = Fx::new(&format!(
            "{IDLE}- print: \"\\x1b[?2004h\"\n- wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
        assert_eq!(
            all_values(&seen, "LINE="),
            [serde_json::Value::from(FIRST_LINE).to_string()]
        );
        let live = f.sessions.inner.live(id).unwrap();
        until("the first prompt is typed", || {
            f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
        })
        .await;
        assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 0);

        let again = f.sessions.send_factory(id, f.line(), Some(0)).await;

        assert_eq!(again, Err(SendRefused::CountRose { now: 1 }));
        let probe = f
            .sessions
            .send_factory(id, Fx::message("probe"), None)
            .await;
        assert_eq!(probe, Ok(1));
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
        assert_eq!(
            all_values(&seen, "LINE="),
            [
                serde_json::Value::from(FIRST_LINE).to_string(),
                "\"probe\"".to_owned()
            ]
        );
    }

    #[tokio::test]
    async fn a_first_prompt_whose_typing_got_no_answer_refuses_a_resend_by_count_as_count_rose() {
        let f = Fx::new(&format!(
            "- print: \"\\x1b[?2004h\"\n- wait_input\n{IDLE}- wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.shown(id, |t| t.contains("\x1b[?2004h")).await;
        f.type_keys(id, b"go\n".to_vec()).await;
        let stopped = HolderStopped::of(f.terminal_of(id));
        let live = f.sessions.inner.live(id).unwrap();
        until("the first prompt's typing fails", || {
            f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
        })
        .await;
        drop(stopped);
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
        assert_eq!(
            all_values(&seen, "LINE="),
            [serde_json::Value::from(FIRST_LINE).to_string()]
        );
        assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 0);

        let again = f.sessions.send_factory(id, f.line(), Some(0)).await;

        assert_eq!(again, Err(SendRefused::CountRose { now: 1 }));
        let probe = f
            .sessions
            .send_factory(id, Fx::message("probe"), None)
            .await;
        assert_eq!(probe, Ok(1));
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
        assert_eq!(
            all_values(&seen, "LINE="),
            [
                serde_json::Value::from(FIRST_LINE).to_string(),
                "\"probe\"".to_owned()
            ]
        );
    }

    #[tokio::test]
    async fn a_first_prompt_whose_holder_could_not_be_connected_to_is_typed_by_a_resend_by_count() {
        let f = Fx::new(&format!(
            "- print: \"\\x1b[?2004h\"\n- sleep_ms: 1500\n{IDLE}- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.shown(id, |t| t.contains("\x1b[?2004h")).await;
        let socket = f
            .data
            .path()
            .join("terminals")
            .join(format!("{}.sock", f.terminal_of(id)));
        let mode = std::fs::metadata(&socket).unwrap().permissions().mode();
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o000)).unwrap();
        let live = f.sessions.inner.live(id).unwrap();
        until("the first prompt's connection fails", || {
            f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
        })
        .await;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(mode)).unwrap();
        assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 0);

        let again = f.sessions.send_factory(id, f.line(), Some(0)).await;

        assert_eq!(again, Ok(0));
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
        assert_eq!(
            all_values(&seen, "LINE="),
            [serde_json::Value::from(FIRST_LINE).to_string()]
        );
    }

    #[tokio::test]
    async fn a_lost_line_sent_again_with_the_same_count_is_typed_once_more() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;

        let first = f.sessions.send_factory(id, Fx::message("lost"), None).await;
        let count = first.unwrap();
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"lost\""]);
        // The agent never reported a prompt: the session is idle and the count has not moved.
        assert_eq!(f.state(id), Some(SessionState::Idle));
        let again = f
            .sessions
            .send_factory(id, Fx::message("lost"), Some(count))
            .await;

        assert_eq!(again, Ok(count));
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"lost\"", "\"lost\""]);
    }

    use crate::test_holder::HolderStopped;

    /// Sends `line` to `id` while its holder is stopped, so the terminal takes the line and
    /// gives no answer, and lets the holder go on once the send has failed.
    async fn send_unanswered(f: &Fx, id: SessionId, line: &str) -> Result<u64, SendRefused> {
        let stopped = HolderStopped::of(f.terminal_of(id));
        let sent = f.sessions.send_factory(id, Fx::message(line), None).await;
        drop(stopped);
        sent
    }

    #[tokio::test]
    async fn a_send_whose_answer_fails_after_its_line_was_typed_carries_the_count_and_a_resend_is_count_rose()
     {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"b\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;

        let sent = send_unanswered(&f, id, "typed").await;

        let Err(SendRefused::Failed { reason, prompts }) = sent else {
            panic!("not Failed: {sent:?}");
        };
        assert_eq!(prompts, Some(1), "{reason}");
        // The line was typed after all: the agent takes it as a prompt once the holder goes on.
        f.until_turn(id, 2, 2).await;
        let again = f
            .sessions
            .send_factory(id, Fx::message("typed"), prompts)
            .await;
        assert_eq!(again, Err(SendRefused::CountRose { now: 2 }));
        let probe = f
            .sessions
            .send_factory(id, Fx::message("probe"), Some(2))
            .await;
        assert_eq!(probe, Ok(2));
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
        assert_eq!(
            all_values(&seen, "PROMPT=")
                .iter()
                .filter(|p| *p == "\"typed\"")
                .count(),
            1,
            "{seen}"
        );
    }

    #[tokio::test]
    async fn a_send_whose_answer_fails_and_whose_line_never_became_a_prompt_is_typed_once_more() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;

        let sent = send_unanswered(&f, id, "lost").await;

        let Err(SendRefused::Failed { reason, prompts }) = sent else {
            panic!("not Failed: {sent:?}");
        };
        assert_eq!(prompts, Some(1), "{reason}");
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 1).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"lost\""]);
        assert_eq!(f.state(id), Some(SessionState::Idle));
        let again = f
            .sessions
            .send_factory(id, Fx::message("lost"), prompts)
            .await;
        assert_eq!(again, Ok(1));
        let seen = f.shown(id, |t| all_values(t, "LINE=").len() == 2).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"lost\"", "\"lost\""]);
    }

    #[tokio::test]
    async fn a_send_whose_count_cannot_be_read_fails_with_no_count_and_types_nothing() {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        // The new daemon holds no counts for the session, and every read of them fails.
        f.restart_failing_turn_reads(1000).await;

        let sent = f
            .sessions
            .send_factory(id, Fx::message("unread"), None)
            .await;

        let Err(SendRefused::Failed { reason, prompts }) = sent else {
            panic!("not Failed: {sent:?}");
        };
        assert_eq!(prompts, None, "{reason}");
        f.store.lock().unwrap().fail(Op::SessionTurn, 0);
        let probe = f
            .sessions
            .send_factory(id, Fx::message("probe"), Some(1))
            .await;
        assert_eq!(probe, Ok(1));
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
        assert!(!seen.contains("unread"), "{seen}");
    }

    #[tokio::test]
    async fn a_body_that_cannot_be_written_fails_with_the_count_and_types_nothing() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        // A file where the folder of bodies goes, so no body can be written into it.
        std::fs::write(f.sessions_dir().join(id.to_string()).join("messages"), "").unwrap();

        let sent = f
            .sessions
            .send_factory(
                id,
                Message::new("unwritten {body}".into(), "the body".into()),
                None,
            )
            .await;

        let Err(SendRefused::Failed { reason, prompts }) = sent else {
            panic!("not Failed: {sent:?}");
        };
        assert_eq!(prompts, Some(1), "{reason}");
        let probe = f
            .sessions
            .send_factory(id, Fx::message("probe"), Some(1))
            .await;
        assert_eq!(probe, Ok(1));
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
        assert!(!seen.contains("unwritten"), "{seen}");
    }

    #[tokio::test]
    async fn after_a_restart_turn_and_prompts_carry_on() {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"two\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;

        f.restart().await;

        let before = f
            .sessions
            .send_factory(id, Fx::message("after the restart"), None)
            .await;
        assert_eq!(before, Ok(1));
        f.until_turn(id, 2, 2).await;
        assert_eq!(f.sessions.turn_text(id, 1).await.unwrap().message, "one");
        assert_eq!(f.sessions.turn_text(id, 2).await.unwrap().message, "two");
    }

    #[tokio::test]
    async fn a_session_taken_up_before_it_started_refuses_a_send_until_it_takes_input() {
        let mut f = Fx::new(&format!(
            "- wait_input\n{IDLE}- wait_input\n- wait_prompt\n\
             - stop: {{last_assistant_message: \"a\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        assert_eq!(f.state(id), Some(SessionState::Starting));

        f.restart().await;
        f.type_keys(id, b"start\n".to_vec()).await;
        until("the session starts", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;

        refuses_a_send_until_its_box_takes_keys(&f, id).await;
    }

    #[tokio::test]
    async fn a_session_taken_up_idle_before_its_first_prompt_refuses_a_send_until_it_takes_input() {
        taken_up_idle_before_its_first_prompt(false).await;
    }

    #[tokio::test]
    async fn a_session_taken_up_idle_while_its_count_is_busy_still_waits_for_its_input_box() {
        taken_up_idle_before_its_first_prompt(true).await;
    }

    async fn taken_up_idle_before_its_first_prompt(busy: bool) {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_input\n- wait_prompt\n\
             - stop: {{last_assistant_message: \"a\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session starts", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;

        f.restart_failing_turn_reads(if busy { 1000 } else { 0 })
            .await;
        if busy {
            let unread = f.sessions.send_factory(id, f.line(), Some(0)).await;
            assert!(
                matches!(unread, Err(SendRefused::Failed { prompts: None, .. })),
                "{unread:?}"
            );
            f.store.lock().unwrap().fail(Op::SessionTurn, 0);
        }
        refuses_a_send_until_its_box_takes_keys(&f, id).await;
    }

    async fn refuses_a_send_until_its_box_takes_keys(f: &Fx, id: SessionId) {
        let early = f.sessions.send_factory(id, f.line(), Some(0)).await;

        assert_eq!(early, Err(SendRefused::NotIdle));
        f.type_keys(id, b"box\n".to_vec()).await;
        let live = f.sessions.inner.live(id).unwrap();
        until("the input box takes keys", || {
            !live.first_pending.load(Ordering::Acquire)
        })
        .await;
        let sent = f.sessions.send_factory(id, f.line(), Some(0)).await;
        assert_eq!(sent, Ok(0));
        f.until_turn(id, 1, 1).await;
        let seen = f.shown(id, |t| !all_values(t, "PROMPT=").is_empty()).await;
        assert_eq!(
            all_values(&seen, "PROMPT="),
            [serde_json::Value::from(FIRST_LINE).to_string()]
        );
    }

    #[tokio::test]
    async fn a_session_taken_up_with_its_box_drawn_before_it_started_takes_a_send_after_the_grace()
    {
        let mut f = Fx::new(&format!(
            "- print: \"\\x1b[?2004h\"\n- wait_input\n{IDLE}- wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.shown(id, |t| t.contains("\x1b[?2004h")).await;

        f.restart().await;
        f.type_keys(id, b"start\n".to_vec()).await;
        let live = f.sessions.inner.live(id).unwrap();
        until("the grace after the start runs out", || {
            f.state(id) == Some(SessionState::Idle) && !live.first_pending.load(Ordering::Acquire)
        })
        .await;
        let sent = f.sessions.send_factory(id, f.line(), Some(0)).await;

        assert_eq!(sent, Ok(0));
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(
            all_values(&seen, "LINE="),
            [serde_json::Value::from(FIRST_LINE).to_string()]
        );
    }

    #[test]
    fn a_body_path_is_typed_as_it_is_unless_it_holds_a_space_or_a_quote() {
        let line = "/factory-build acme/widgets#7 {body}";
        assert_eq!(
            with_body_path(line, Path::new("/home/a/.local/share/foundry/m.md")),
            "/factory-build acme/widgets#7 /home/a/.local/share/foundry/m.md"
        );
        assert_eq!(
            with_body_path(line, Path::new("/a b/m.md")),
            "/factory-build acme/widgets#7 '/a b/m.md'"
        );
        assert_eq!(
            with_body_path(line, Path::new("/a\tb/m.md")),
            "/factory-build acme/widgets#7 '/a\tb/m.md'"
        );
        assert_eq!(
            with_body_path(line, Path::new("/it's/m.md")),
            "/factory-build acme/widgets#7 '/it'\\''s/m.md'"
        );
        assert_eq!(
            with_body_path(line, Path::new("/say\"hi\"/m.md")),
            "/factory-build acme/widgets#7 '/say\"hi\"/m.md'"
        );
    }

    /// The word a POSIX shell reads from `quoted`, a path [`with_body_path`] typed.
    fn unquoted(quoted: &str) -> String {
        let inner = quoted
            .strip_prefix('\'')
            .and_then(|q| q.strip_suffix('\''))
            .unwrap_or_else(|| panic!("not quoted: {quoted}"));
        inner.replace("'\\''", "'")
    }

    #[tokio::test]
    async fn a_body_in_a_data_dir_with_a_space_and_a_quote_is_named_by_one_quoted_word() {
        let f = Fx::with_prefix(
            &format!(
                "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
                 - wait_line: \"\"\n- wait_input\n"
            ),
            "f s'q ",
        )
        .await;
        let first = Message::new(
            format!("/factory-build acme/widgets#7 {BODY_PATH}"),
            "the first rules".into(),
        );
        let id = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                first,
            )
            .await
            .unwrap();
        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        let path = unquoted(
            typed
                .strip_prefix("/factory-build acme/widgets#7 ")
                .unwrap(),
        );
        assert!(path.contains(" s'q "), "{typed}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "the first rules");
        f.until_turn(id, 1, 1).await;

        f.sessions
            .send_factory(
                id,
                Message::new(format!("/continue {BODY_PATH} now"), "more rules".into()),
                None,
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        let line: String = serde_json::from_str(&all_values(&seen, "LINE=")[0]).unwrap();
        let path = line
            .strip_prefix("/continue ")
            .and_then(|l| l.strip_suffix(" now"))
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(unquoted(path)).unwrap(),
            "more rules"
        );
    }

    #[tokio::test]
    async fn the_body_file_is_private_and_outside_the_worktree() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let first = Message::new(
            format!("/factory-build acme/widgets#7 {BODY_PATH}"),
            "the first rules".into(),
        );
        let id = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                first,
            )
            .await
            .unwrap();
        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        assert!(
            typed.starts_with("/factory-build acme/widgets#7 /"),
            "{typed}"
        );
        f.assert_body_file(id, &typed, "the first rules");
        f.until_turn(id, 1, 1).await;

        let before = f
            .sessions
            .send_factory(
                id,
                Message::new(format!("/continue {BODY_PATH}"), "more rules".into()),
                None,
            )
            .await;

        assert_eq!(before, Ok(1));
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        let line: String = serde_json::from_str(&all_values(&seen, "LINE=")[0]).unwrap();
        assert!(line.starts_with("/continue /"), "{line}");
        f.assert_body_file(id, &line, "more rules");
    }

    #[tokio::test]
    async fn send_factory_to_a_p1_session_or_an_unknown_one_is_no_such_session() {
        let f = Fx::new("- wait_input\n").await;
        let p1 = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap();

        for id in [p1, SessionId::random()] {
            let sent = f
                .sessions
                .send_factory(id, Fx::message("hello"), None)
                .await;
            assert_eq!(sent, Err(SendRefused::NoSuchSession));
        }
    }

    #[tokio::test]
    async fn a_factory_sessions_files_go_when_its_workspace_is_archived() {
        let f = Fx::new(&format!(
            "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
        ))
        .await;
        let project = ProjectId::random();
        let (archived, kept, live) = (
            WorkspaceId::random(),
            WorkspaceId::random(),
            WorkspaceId::random(),
        );
        let gone = f.start_factory(archived, project).await;
        let stays = f.start_factory(kept, project).await;
        let running = f.start_factory(live, project).await;
        for id in [gone, stays, running] {
            f.until_turn(id, 1, 0).await;
        }
        for workspace in [archived, kept] {
            f.sessions.end_factory(workspace).await.unwrap();
        }
        for id in [gone, stays] {
            until("the session to end", || {
                matches!(
                    f.state(id),
                    Some(SessionState::Finished | SessionState::Failed)
                )
            })
            .await;
        }
        f.archive(kept, project, false);
        f.archive(live, project, true);
        let folder = |id: SessionId| f.sessions_dir().join(id.to_string());
        assert!(folder(gone).exists());
        assert!(f.sessions.turn_text(gone, 1).await.is_some());

        f.archive(archived, project, true);

        until("the folder to go", || !folder(gone).exists()).await;
        tokio::time::sleep(SWEEP_EVERY * 2).await;
        assert!(folder(stays).exists());
        assert!(folder(running).exists());
        assert_eq!(f.sessions.is_factory(gone), Some(project));
        assert_eq!(f.sessions.turn_text(gone, 1).await, None);
    }

    #[tokio::test]
    async fn a_workspace_archived_after_a_restart_still_clears_the_folder_of_an_ended_session() {
        let mut f = Fx::new(&format!(
            "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
        ))
        .await;
        let project = ProjectId::random();
        let (before, after, kept) = (
            WorkspaceId::random(),
            WorkspaceId::random(),
            WorkspaceId::random(),
        );
        let gone_before = f.start_factory(before, project).await;
        let gone_after = f.start_factory(after, project).await;
        let stays = f.start_factory(kept, project).await;
        for workspace in [before, after, kept] {
            f.sessions.end_factory(workspace).await.unwrap();
        }
        for id in [gone_before, gone_after, stays] {
            until("the session to end", || {
                matches!(
                    f.state(id),
                    Some(SessionState::Finished | SessionState::Failed)
                )
            })
            .await;
        }
        f.archive(before, project, true);
        f.restart().await;

        f.archive(after, project, true);

        let folder = |id: SessionId| f.sessions_dir().join(id.to_string());
        until("the folders to go", || {
            !folder(gone_before).exists() && !folder(gone_after).exists()
        })
        .await;
        tokio::time::sleep(SWEEP_EVERY * 2).await;
        assert!(folder(stays).exists());
        assert_eq!(f.sessions.is_factory(gone_after), Some(project));
    }

    #[tokio::test]
    async fn a_stop_whose_record_cannot_be_written_once_gives_turn_one_not_two() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"the message\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        f.fail_turn_writes(1);

        f.type_keys(id, b"\n".to_vec()).await;

        f.until_turn(id, 1, 0).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(f.turn_of(id).unwrap().turn, 1);
        assert_eq!(
            std::fs::read_to_string(f.turn_file(id, 1)).unwrap(),
            "the message"
        );
        assert!(!f.turn_file(id, 2).exists());
    }

    #[tokio::test]
    async fn a_prompt_whose_record_cannot_be_written_once_adds_exactly_one() {
        let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
        f.fail_turn_writes(1);
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the prompt", || {
            f.turn_of(id).is_some_and(|t| t.prompts == 1)
        })
        .await;

        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(f.turn_of(id).unwrap().prompts, 1);
    }

    #[tokio::test]
    async fn a_notification_whose_record_cannot_be_written_once_still_ends_with_the_question() {
        let f = Fx::new("- notify: \"May I?\"\n- wait_input\n").await;
        f.fail_turn_writes(1);
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("May I?"));
        assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
    }

    #[tokio::test]
    async fn a_record_that_cannot_be_written_past_the_hooks_time_is_stored_by_the_sweeper() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"late\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        f.fail_turn_writes(8);

        f.type_keys(id, b"\n".to_vec()).await;

        f.until_turn(id, 1, 0).await;
        assert_eq!(std::fs::read_to_string(f.turn_file(id, 1)).unwrap(), "late");
    }

    #[tokio::test]
    async fn a_notification_while_the_session_is_starting_sets_the_question() {
        let f = Fx::new("- notify: \"Trust this folder?\"\n- wait_input\n").await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("Trust this folder?"));
    }

    #[tokio::test]
    async fn a_question_holding_the_gateway_key_and_a_token_is_kept_with_both_hidden() {
        let f = Fx::new("- wait_input\n").await;
        f.rescript(&format!(
            "- notify: \"key {} token {TOKEN} end\"\n- wait_input\n",
            f.key
        ));
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        let question = f.sessions.turn_text(id, 0).await.unwrap().question.unwrap();
        assert_eq!(question, "key *** token *** end");
        let file =
            std::fs::read_to_string(f.sessions_dir().join(id.to_string()).join("question.txt"))
                .unwrap();
        assert!(!file.contains(TOKEN) && !file.contains(&f.key));
    }

    #[tokio::test]
    async fn a_body_holding_a_token_and_the_gateway_key_is_written_with_both_hidden() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let body = format!("key {} token {TOKEN} end", f.key);
        let id = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(ProjectId::random()),
                Message::new(format!("/factory-build {BODY_PATH}"), body.clone()),
            )
            .await
            .unwrap();
        let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
        let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
        f.assert_body_file(id, &typed, "key *** token *** end");
        f.until_turn(id, 1, 1).await;

        f.sessions
            .send_factory(
                id,
                Message::new(format!("/continue {BODY_PATH}"), body),
                None,
            )
            .await
            .unwrap();

        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        let line: String = serde_json::from_str(&all_values(&seen, "LINE=")[0]).unwrap();
        f.assert_body_file(id, &line, "key *** token *** end");
    }

    #[tokio::test]
    async fn a_body_whose_line_names_no_file_is_refused_and_nothing_is_written_or_typed() {
        let f = Fx::new(&format!("{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n- wait_line: \"\"\n- wait_input\n")).await;
        let project = ProjectId::random();
        let refused = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                Message::new("/factory-build no placeholder".into(), "body".into()),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(refused, SessionError::BodyWithoutPath),
            "{refused}"
        );
        f.assert_nothing_left(&f.sessions, project);

        let id = f.start_factory(WorkspaceId::random(), project).await;
        f.until_turn(id, 1, 1).await;
        let sent = f
            .sessions
            .send_factory(
                id,
                Message::new("no placeholder".into(), "body".into()),
                None,
            )
            .await;

        assert_eq!(sent, Err(SendRefused::BodyWithoutPath));
        assert!(
            !f.sessions_dir()
                .join(id.to_string())
                .join("messages")
                .exists()
        );
    }

    #[tokio::test]
    async fn a_send_before_the_first_message_is_typed_is_not_idle_and_types_nothing() {
        // The agent never turns bracketed paste on, so the first prompt stays waiting.
        let f = Fx::new(&format!("{IDLE}- wait_line: \"\"\n")).await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;

        let sent = f
            .sessions
            .send_factory(id, Fx::message("too soon"), None)
            .await;

        assert_eq!(sent, Err(SendRefused::NotIdle));
        // The first line the agent reads is the marker, so the refused one was never typed.
        f.type_keys(id, claude::typed_prompt("marker")).await;
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE=")[0], "\"marker\"");
        assert!(!seen.contains("too soon"), "{seen}");
    }

    #[tokio::test]
    async fn wait_line_with_an_argument_skips_lines_that_do_not_start_with_it() {
        let f = Fx::new(
            "- print: \"LISTENING\"\n- wait_line: \"/factory-build\"\n- print: \"MATCHED\"\n- wait_input\n",
        )
        .await;
        let id = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap();
        f.shown(id, |t| !all_values(t, "LISTENING").is_empty())
            .await;

        f.type_keys(id, claude::typed_prompt("something else"))
            .await;
        f.type_keys(id, claude::typed_prompt("/factory-build x"))
            .await;

        let seen = f.shown(id, |t| !all_values(t, "MATCHED").is_empty()).await;
        assert_eq!(
            all_values(&seen, "LINE="),
            ["\"something else\"", "\"/factory-build x\""]
        );
        let second = seen.find("LINE=\"/factory-build x\"").unwrap();
        assert!(seen.find("MATCHED").unwrap() > second, "{seen}");
    }

    #[tokio::test]
    async fn a_record_that_cannot_be_written_when_the_session_exits_is_still_stored() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"last words\"}}\n- exit: 0\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        f.fail_turn_writes(6);

        f.type_keys(id, b"\n".to_vec()).await;

        until("the session to end", || {
            matches!(
                f.state(id),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
        f.until_turn(id, 1, 0).await;
    }

    #[tokio::test]
    async fn records_that_could_not_be_written_are_stored_after_a_restart_and_the_next_turn_carries_on()
     {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"two\"}}\n\
             - wait_prompt\n- stop: {{last_assistant_message: \"three\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        f.fail_turn_writes(1000);

        f.sessions
            .send_factory(id, Fx::message("go on"), None)
            .await
            .unwrap();

        until("turn 2 on disk", || f.turn_file(id, 2).exists()).await;
        // The state is written before the record is tried, so the new daemon reads it.
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        assert_eq!(f.turn_of(id).unwrap().turn, 1);

        f.restart().await;

        f.until_turn(id, 2, 2).await;
        let before = f
            .sessions
            .send_factory(id, Fx::message("and again"), None)
            .await;
        assert_eq!(before, Ok(2));
        f.until_turn(id, 3, 3).await;
        assert_eq!(f.sessions.turn_text(id, 3).await.unwrap().message, "three");
    }

    #[tokio::test]
    async fn a_second_notification_while_the_session_waits_leaves_the_first_question() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- notify: \"Which branch?\"\n\
             - notify: \"Claude is waiting for your input\"\n\
             - stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        assert!(f.turn_of(id).unwrap().question);
        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("Which branch?"));
    }

    /// The last words of a turn that reports its pull request.
    const DONE: &str = "built it\nFACTORY-DONE: https://github.com/o/r/pull/1";

    #[tokio::test]
    async fn the_idle_notice_while_the_session_works_asks_nothing_and_the_turn_ends_done() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- hook: {{event: PreToolUse, tool_name: Bash}}\n\
             - notify: \"Claude is waiting for your input\"\n\
             - hook: {{event: PostToolUse, tool_name: Bash}}\n\
             - stop: {{last_assistant_message: {DONE:?}}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        assert!(!f.turn_of(id).unwrap().question);
        let ended = f.sessions.turn_text(id, 1).await.unwrap();
        assert_eq!(ended.question, None);
        assert!(
            ended
                .message
                .ends_with("FACTORY-DONE: https://github.com/o/r/pull/1")
        );
        assert_eq!(f.state(id), Some(SessionState::Idle));
        let question = f.sessions_dir().join(id.to_string()).join("question.txt");
        assert!(!question.exists());
    }

    #[tokio::test]
    async fn an_idle_notice_is_known_by_its_kind_whatever_its_words() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: Notification, notification_type: idle_prompt, message: \"Idle.\"}}\n\
             - stop: {{last_assistant_message: {DONE:?}}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        assert!(!f.turn_of(id).unwrap().question);
        assert_eq!(f.sessions.turn_text(id, 1).await.unwrap().question, None);
    }

    #[tokio::test]
    async fn a_notification_that_asks_while_the_session_works_still_waits_with_its_question() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- notify: \"Which branch?\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        until("the question", || f.turn_of(id).is_some_and(|t| t.question)).await;

        assert_eq!(f.state(id), Some(SessionState::WaitingForYou));
        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("Which branch?"));
    }

    /// What Claude Code 2.1.322's `Stop` says of a turn that ended while a background agent of
    /// the session worked.
    const AGENT_IN_FLIGHT: &str =
        "[{id: a1, type: subagent, status: running, agent_type: general-purpose}]";

    /// Claude Code 2.1.322 starts an `Agent` in the background unless told otherwise, and ends
    /// the main thread's turn while it works, with the agent in the `Stop`'s `background_tasks`.
    /// When the agent ends, Claude Code prompts the main thread, whose next `Stop` lists nothing.
    #[tokio::test]
    async fn a_turn_that_ends_while_its_own_background_work_runs_leaves_the_session_working() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: Stop, last_assistant_message: \"The worker is still running.\", \
             background_tasks: {AGENT_IN_FLIGHT}}}\n\
             - wait_line: \"\"\n\
             - hook: {{event: UserPromptSubmit, prompt: \"<task-notification>\"}}\n\
             - hook: {{event: Stop, last_assistant_message: {DONE:?}, background_tasks: []}}\n\
             - wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        // The record of a turn is written after the state its `Stop` gives. The agent is quiet
        // now, as one is through a long test run.
        f.until_turn(id, 1, 1).await;

        // The turn is written, with what Claude said, but the session is still at its own work:
        // nothing can be sent.
        assert_eq!(
            f.sessions.turn_text(id, 1).await.unwrap().message,
            "The worker is still running."
        );
        assert!(!f.turn_of(id).unwrap().question);
        assert_eq!(f.state(id), Some(SessionState::Working));
        let sent = f
            .sessions
            .send_factory(id, Fx::message("end with a result line"), None)
            .await;
        assert_eq!(sent, Err(SendRefused::NotIdle));

        f.type_keys(id, claude::typed_prompt("marker")).await;

        f.until_turn(id, 2, 2).await;
        assert_eq!(f.state(id), Some(SessionState::Idle));
        let ended = f.sessions.turn_text(id, 2).await.unwrap();
        assert!(
            ended
                .message
                .ends_with("FACTORY-DONE: https://github.com/o/r/pull/1")
        );
    }

    /// A turn that ends on its result line is the session's last word, whatever it left running:
    /// the factory reads it.
    #[tokio::test]
    async fn a_turn_that_ends_on_its_result_line_with_background_work_running_is_idle() {
        for last in [DONE, "Nothing to build.\nFACTORY-STOP: needs-info"] {
            let f = Fx::new(&format!(
                "{IDLE}- wait_prompt\n\
                 - hook: {{event: Stop, last_assistant_message: {last:?}, \
                 background_tasks: {AGENT_IN_FLIGHT}}}\n- wait_input\n"
            ))
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            f.until_turn(id, 1, 1).await;

            assert_eq!(f.state(id), Some(SessionState::Idle), "{last}");
        }
    }

    /// A dev server left running in the background never ends and wakes no one: the turn that
    /// started it has ended, and the session is ready for the next prompt.
    #[tokio::test]
    async fn a_turn_that_ends_with_only_a_background_shell_running_is_idle() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n\
             - hook: {{event: Stop, last_assistant_message: \"The server is up on :3000.\", \
             background_tasks: [{{id: b1, type: shell, status: running, command: npm run dev}}]}}\n\
             - wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        assert_eq!(f.state(id), Some(SessionState::Idle));
    }

    /// The idle notice no longer reaches this guard, so a second notice that asks does.
    #[tokio::test]
    async fn a_second_question_while_the_session_waits_leaves_the_first_question() {
        let f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- notify: \"Which branch?\"\n\
             - notify: \"Claude needs your permission to use Bash\"\n\
             - stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        f.until_turn(id, 1, 1).await;

        assert!(f.turn_of(id).unwrap().question);
        let asked = f.sessions.turn_text(id, 0).await.unwrap();
        assert_eq!(asked.question.as_deref(), Some("Which branch?"));
    }

    #[tokio::test]
    async fn a_body_is_not_written_or_typed_when_the_secret_store_cannot_be_read() {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        f.restart_using(Some(Arc::new(Unlistable))).await;

        let sent = f
            .sessions
            .send_factory(
                id,
                Message::new(format!("/continue {BODY_PATH}"), "the rules".into()),
                None,
            )
            .await;

        assert_eq!(sent, Err(SendRefused::SecretsUnreadable));
        assert!(
            !f.sessions_dir()
                .join(id.to_string())
                .join("messages")
                .exists()
        );
        // A line with no body goes through, and is the only one the agent reads.
        f.sessions
            .send_factory(id, Fx::message("probe"), None)
            .await
            .unwrap();
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
        assert!(!seen.contains("/continue"), "{seen}");
    }

    #[tokio::test]
    async fn a_start_with_a_body_fails_and_leaves_nothing_when_the_secret_store_cannot_be_read() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let sessions = f.again_using(Some(Arc::new(Unlistable)));

        let error = sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                Message::new(format!("/factory-build {BODY_PATH}"), "rules".into()),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::SecretsUnreadable), "{error}");
        f.assert_nothing_left(&sessions, project);
    }

    /// A session that ends with its record behind: its counts file says turn 1, its record
    /// says nothing, and the daemon restarts with its first `reads` reads of the record failing.
    async fn ended_with_a_record_behind(
        f: &mut Fx,
        workspace: WorkspaceId,
        archive: bool,
        reads: usize,
    ) -> SessionId {
        let project = ProjectId::random();
        let id = f.start_factory(workspace, project).await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        f.fail_turn_writes(1000);
        f.type_keys(id, b"\n".to_vec()).await;
        until("the session to end", || {
            matches!(
                f.state(id),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
        assert!(f.turn_file(id, 1).exists());
        assert_eq!(f.turn_of(id), None);
        if archive {
            f.archive(workspace, project, true);
        }
        f.restart_failing_turn_reads(reads).await;
        id
    }

    const STOPS_THEN_EXITS: &str = "- hook: {event: SessionStart}\n- wait_input\n- stop: {last_assistant_message: \"last\"}\n- exit: 0\n";

    #[tokio::test]
    async fn a_record_behind_whose_first_read_after_a_restart_fails_is_still_stored() {
        let mut f = Fx::new(STOPS_THEN_EXITS).await;

        let id = ended_with_a_record_behind(&mut f, WorkspaceId::random(), false, 1).await;

        f.until_turn(id, 1, 0).await;
    }

    #[tokio::test]
    async fn the_folder_of_an_archived_workspace_stays_until_its_record_is_stored() {
        let mut f = Fx::new(STOPS_THEN_EXITS).await;

        let id = ended_with_a_record_behind(&mut f, WorkspaceId::random(), true, 2).await;

        let folder = f.sessions_dir().join(id.to_string());
        until("the folder to go", || !folder.exists()).await;
        assert_eq!(f.turn_of(id).map(|t| t.turn), Some(1));
    }

    #[tokio::test]
    async fn prompt_and_question_records_that_failed_are_stored_after_a_restart_and_a_send_sees_the_count()
     {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- notify: \"Which?\"\n- wait_input\n\
             - stop: {{last_assistant_message: \"two\"}}\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        f.fail_turn_writes(1000);
        f.sessions
            .send_factory(id, Fx::message("go on"), None)
            .await
            .unwrap();
        until("the question", || {
            f.state(id) == Some(SessionState::WaitingForYou)
        })
        .await;
        assert_eq!(f.turn_of(id).unwrap().prompts, 1);

        f.restart().await;

        until("the record to catch up", || {
            f.turn_of(id).is_some_and(|t| t.prompts == 2 && t.question)
        })
        .await;
        f.type_keys(id, b"\n".to_vec()).await;
        f.until_turn(id, 2, 2).await;
        assert!(f.turn_of(id).unwrap().question);
        let sent = f
            .sessions
            .send_factory(id, Fx::message("late"), Some(1))
            .await;
        assert_eq!(sent, Err(SendRefused::CountRose { now: 2 }));
    }

    #[tokio::test]
    async fn a_tally_that_cannot_be_read_is_warned_of_once_in_a_row_not_at_every_look() {
        let mut f = Fx::new(STOPS_THEN_EXITS).await;
        let logs = Logged::everywhere();

        let id = ended_with_a_record_behind(&mut f, WorkspaceId::random(), false, 1000).await;
        tokio::time::sleep(SWEEP_EVERY * 3 + Duration::from_secs(1)).await;

        // One from adopt and one from the first look of the sweeper, not one per look.
        let warned = logs
            .warnings()
            .into_iter()
            .filter(|line| line.contains("counts were not read") && line.contains(&id.to_string()))
            .count();
        assert_eq!(warned, 2, "{:?}", logs.warnings());
    }

    #[tokio::test]
    async fn a_prompt_whose_record_failed_is_stored_after_a_restart_with_no_further_hook() {
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"one\"}}\n\
             - wait_prompt\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        f.fail_turn_writes(1000);
        f.sessions
            .send_factory(id, Fx::message("go on"), None)
            .await
            .unwrap();
        let counts = f.sessions_dir().join(id.to_string()).join("counts");
        until("the counts file to say prompts 2", || {
            std::fs::read_to_string(&counts).is_ok_and(|text| text == "1 2 0")
        })
        .await;
        until("the session to be working", || {
            f.state(id) == Some(SessionState::Working)
        })
        .await;
        assert_eq!(f.turn_of(id).unwrap().prompts, 1);

        f.restart().await;

        until("the record to catch up", || {
            f.turn_of(id).is_some_and(|t| t.prompts == 2)
        })
        .await;
        let sent = f
            .sessions
            .send_factory(id, Fx::message("late"), Some(1))
            .await;
        assert!(
            matches!(
                sent,
                Err(SendRefused::CountRose { .. } | SendRefused::NotIdle)
            ),
            "{sent:?}"
        );
    }

    #[tokio::test]
    async fn a_folder_goes_once_a_look_at_the_workspaces_that_failed_is_tried_again() {
        let f = Fx::new(&format!(
            "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
        ))
        .await;
        let project = ProjectId::random();
        let (archived, kept, live) = (
            WorkspaceId::random(),
            WorkspaceId::random(),
            WorkspaceId::random(),
        );
        let gone = f.start_factory(archived, project).await;
        let stays = f.start_factory(kept, project).await;
        let running = f.start_factory(live, project).await;
        for id in [gone, stays, running] {
            f.until_turn(id, 1, 0).await;
        }
        for workspace in [archived, kept] {
            f.sessions.end_factory(workspace).await.unwrap();
        }
        for id in [gone, stays] {
            until("the session to end", || {
                matches!(
                    f.state(id),
                    Some(SessionState::Finished | SessionState::Failed)
                )
            })
            .await;
        }
        f.store.lock().unwrap().fail(Op::Workspace, 9);
        f.archive(kept, project, false);
        f.archive(live, project, true);
        f.archive(archived, project, true);
        let folder = |id: SessionId| f.sessions_dir().join(id.to_string());

        until("the folder to go", || !folder(gone).exists()).await;

        assert_eq!(f.store.lock().unwrap().failing(Op::Workspace), 0);
        tokio::time::sleep(SWEEP_EVERY * 2).await;
        assert!(folder(stays).exists());
        assert!(folder(running).exists());
    }

    #[tokio::test]
    async fn a_body_is_not_written_or_typed_when_there_is_no_secret_store() {
        // A start with no store is refused as having no token before its body is looked at, so
        // only a send reaches this: a session started with a store, then taken up by a daemon
        // that has none.
        let mut f = Fx::new(&format!(
            "{IDLE}- wait_prompt\n- stop: {{last_assistant_message: \"a\"}}\n\
             - wait_line: \"\"\n- wait_input\n"
        ))
        .await;
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        f.until_turn(id, 1, 1).await;
        f.restart_with(false).await;

        let sent = f
            .sessions
            .send_factory(
                id,
                Message::new(format!("/continue {BODY_PATH}"), "the rules".into()),
                None,
            )
            .await;

        assert_eq!(sent, Err(SendRefused::SecretsUnreadable));
        assert!(
            !f.sessions_dir()
                .join(id.to_string())
                .join("messages")
                .exists()
        );
        f.sessions
            .send_factory(id, Fx::message("probe"), None)
            .await
            .unwrap();
        let seen = f.shown(id, |t| !all_values(t, "LINE=").is_empty()).await;
        assert_eq!(all_values(&seen, "LINE="), ["\"probe\""]);
        assert!(!seen.contains("/continue"), "{seen}");
    }

    #[tokio::test]
    async fn the_folder_of_an_ended_session_stays_while_its_tally_is_in_memory_and_behind() {
        let f = Fx::new(STOPS_THEN_EXITS).await;
        let project = ProjectId::random();
        let workspace = WorkspaceId::random();
        let id = f.start_factory(workspace, project).await;
        until("the session to be idle", || {
            f.state(id) == Some(SessionState::Idle)
        })
        .await;
        f.fail_turn_writes(1_000_000);
        f.type_keys(id, b"\n".to_vec()).await;
        until("the session to end", || {
            matches!(
                f.state(id),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
        assert_eq!(f.turn_of(id), None);
        let folder = f.sessions_dir().join(id.to_string());

        f.archive(workspace, project, true);

        // Several looks pass, and the record cannot be written at any of them.
        tokio::time::sleep(SWEEP_EVERY * 3 + Duration::from_secs(1)).await;
        assert!(folder.exists());
        assert_eq!(f.turn_of(id), None);
        f.fail_turn_writes(0);
        f.until_turn(id, 1, 0).await;
        until("the folder to go", || !folder.exists()).await;
    }

    #[tokio::test]
    async fn a_p1_sessions_stop_writes_no_turn_file_and_no_factory_record() {
        let f = Fx::new(&format!(
            "{IDLE}- stop: {{last_assistant_message: \"p1 done\"}}\n\
             - hook: {{event: UserPromptSubmit}}\n- wait_input\n"
        ))
        .await;
        std::fs::remove_dir_all(f.git_home.path().join(".claude")).unwrap();
        let id = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap();

        until("the later hook", || {
            f.state(id) == Some(SessionState::Working)
        })
        .await;

        assert!(!f.sessions_dir().join(id.to_string()).exists());
        assert_eq!(f.turn_of(id), None);
        assert_eq!(f.sessions.turn_text(id, 1).await, None);
        let store = f.store.lock().unwrap();
        assert!(store.factory_since(f.me, 0, 100).unwrap().is_empty());
    }

    #[tokio::test]
    async fn after_adopt_a_factory_session_is_still_one_and_a_p1_session_is_not() {
        let mut f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let id = f.start_factory(WorkspaceId::random(), project).await;
        let p1 = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap();
        // A mark nobody can read is skipped, not taken.
        let junk = SessionId::random();
        let junk_dir = f.sessions_dir().join(junk.to_string());
        std::fs::create_dir_all(&junk_dir).unwrap();
        std::fs::write(junk_dir.join("factory"), "not a project").unwrap();

        let again = f.again(true);
        drop(std::mem::replace(&mut f.sessions, again));
        f.sessions.adopt().await;

        assert_eq!(f.sessions.is_factory(id), Some(project));
        assert_eq!(f.sessions.factory_sessions(project), [id]);
        assert_eq!(f.sessions.is_factory(p1), None);
        assert_eq!(f.sessions.is_factory(junk), None);
    }

    #[tokio::test]
    async fn end_factory_ends_only_factory_sessions_of_that_workspace() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let (a, b) = (WorkspaceId::random(), WorkspaceId::random());
        let in_a = f.start_factory(a, project).await;
        let in_b = f.start_factory(b, project).await;
        let p1_in_a = f.sessions.start(a, f.worktree.path(), MODEL).await.unwrap();

        f.sessions.end_factory(a).await.unwrap();

        until("the factory session of A to end", || {
            matches!(
                f.state(in_a),
                Some(SessionState::Finished | SessionState::Failed)
            )
        })
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        for other in [in_b, p1_in_a] {
            assert!(
                !matches!(
                    f.state(other),
                    Some(SessionState::Finished | SessionState::Failed)
                ),
                "{other} ended: {:?}",
                f.state(other)
            );
        }
        assert_eq!(f.sessions.factory_sessions(project), [in_b]);
        assert_eq!(f.sessions.is_factory(in_a), Some(project));
        // Ending a workspace with none, or twice, is no error.
        f.sessions.end_factory(a).await.unwrap();
        f.sessions.end_factory(WorkspaceId::random()).await.unwrap();
    }

    /// A build session runs this suite in the shell a factory start gave it, so every git and
    /// token variable `factory_env` gives it is one the test binaries drop as they load (#601).
    /// The gateway variables a start adds beside them are dropped as well, and tests set them.
    #[test]
    fn every_variable_factory_env_gives_is_one_the_test_binaries_drop() {
        let data = tempfile::tempdir().unwrap();
        let secrets = MemorySecrets::default();
        secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
        let own = data.path().join("own");
        let env = factory_env(&secrets, LOGIN, data.path(), &own, &Identities::default()).unwrap();
        assert!(
            env.iter().any(|(name, _)| name == "GH_TOKEN"),
            "{:?}",
            names(&env)
        );
        let cached = local_env(data.path(), &data.path().join("own"));
        let kept: Vec<&str> = names(&env)
            .into_iter()
            .filter(|name| *name != "GH_CONFIG_DIR" && !cached.iter().any(|(own, _)| own == name))
            .filter(|name| !crate::test_env::carried(std::ffi::OsStr::new(name)))
            .collect();
        assert!(kept.is_empty(), "the test binaries keep {kept:?}");

        fn names(env: &[(String, String)]) -> Vec<&str> {
            env.iter().map(|(name, _)| name.as_str()).collect()
        }
    }

    #[tokio::test]
    async fn a_p1_start_has_no_factory_flag_key_token_or_folder() {
        let f = Fx::new("- print_env: GH_TOKEN\n- wait_input\n").await;

        std::fs::remove_dir_all(f.git_home.path().join(".claude")).unwrap();
        let id = f
            .sessions
            .start(WorkspaceId::random(), f.worktree.path(), MODEL)
            .await
            .unwrap();

        let seen = f
            .shown(id, |t| {
                value(t, "GH_TOKEN=").is_some()
                    || t.lines().any(|l| l.trim_end() == "GH_TOKEN unset")
            })
            .await;
        let args = args(&seen);
        assert!(args.contains(&"--model".to_string()), "{args:?}");
        let factory_flags: Vec<String> = claude::local_factory_args("high")
            .into_iter()
            .filter(|a| a.starts_with("--") && a != "--dangerously-skip-permissions")
            .collect();
        assert!(!args.iter().any(|a| factory_flags.contains(a)), "{args:?}");
        let unasked = args
            .iter()
            .filter(|a| *a == "--dangerously-skip-permissions");
        assert_eq!(unasked.count(), 1, "{args:?}");
        let settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
        assert_eq!(settings["skipDangerousModePermissionPrompt"], true);
        assert_eq!(settings["enableAllProjectMcpServers"], true, "{settings}");
        assert_eq!(
            settings["attribution"],
            serde_json::json!({"commit": "", "pr": "", "sessionUrl": false}),
            "{settings}"
        );
        assert!(
            value(&seen, "ASKPASS=").is_none_or(|a| a.is_empty()),
            "{seen}"
        );
        // The test process may hold a GH_TOKEN of its own; the session must not hold ours.
        assert_ne!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));
        assert!(!f.sessions_dir().join(id.to_string()).exists());
        assert_eq!(f.sessions.is_factory(id), None);
    }

    #[tokio::test]
    async fn a_start_that_fails_after_its_folder_is_written_removes_the_folder_too() {
        let logged = Logged::everywhere();
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        std::fs::write(&f.config.claude_json, "not json").unwrap();

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        // The token was read before this failure, so this is a check that it did not leak.
        assert!(matches!(error, SessionError::ClaudeState { .. }), "{error}");
        assert!(!format!("{error} {error:?}").contains(TOKEN));
        assert!(!logged.text().contains(TOKEN));
        f.assert_nothing_left(&f.sessions, project);
        assert_eq!(f.sessions.is_factory(SessionId::random()), None);
    }

    /// Holds the trust lock on another thread, so a start stops after its files are written.
    /// Dropping the returned sender (or sending) releases it.
    fn hold_trust(f: &Fx) -> (std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let inner = f.sessions.inner.clone();
        let holder = std::thread::spawn(move || {
            let _held = crate::sessions::lock(&inner.trust);
            held_tx.send(()).unwrap();
            let _ = release_rx.recv();
        });
        held_rx.recv().unwrap();
        (release_tx, holder)
    }

    fn settings_files(f: &Fx) -> usize {
        std::fs::read_dir(f.sessions_dir())
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                    .count()
            })
            .unwrap_or(0)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_end_that_comes_while_a_start_waits_for_the_trust_lock_wins() {
        let f = Arc::new(Fx::new("- wait_input\n").await);
        let project = ProjectId::random();
        let w = WorkspaceId::random();
        let (release, holder) = hold_trust(&f);
        let start = tokio::spawn({
            let f = f.clone();
            async move {
                f.sessions
                    .start_factory(w, f.worktree.path(), f.start_for(project), f.line())
                    .await
            }
        });
        until("the start's settings file", || settings_files(&f) == 1).await;

        f.sessions.end_factory(w).await.unwrap();
        release.send(()).unwrap();
        holder.join().unwrap();

        let result = start.await.unwrap();
        assert!(matches!(result, Err(SessionError::Ended)), "{result:?}");
        f.assert_nothing_left(&f.sessions, project);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_end_for_one_workspace_leaves_a_start_for_another_alone() {
        let f = Arc::new(Fx::new("- wait_input\n").await);
        let project = ProjectId::random();
        let (w, other) = (WorkspaceId::random(), WorkspaceId::random());
        let (release, holder) = hold_trust(&f);
        let starts = [w, other].map(|workspace| {
            tokio::spawn({
                let f = f.clone();
                async move {
                    f.sessions
                        .start_factory(workspace, f.worktree.path(), f.start_for(project), f.line())
                        .await
                }
            })
        });
        until("both settings files", || settings_files(&f) == 2).await;

        f.sessions.end_factory(w).await.unwrap();
        release.send(()).unwrap();
        holder.join().unwrap();

        let [ended, kept] = starts;
        let ended = ended.await.unwrap();
        assert!(matches!(ended, Err(SessionError::Ended)), "{ended:?}");
        let kept = kept.await.unwrap().unwrap();
        assert_eq!(f.sessions.factory_sessions(project), [kept]);
        assert_eq!(f.session_records(), 1);
        // Started after the end, a start for the same workspace is not refused.
        f.start_factory(w, project).await;
    }

    #[tokio::test]
    async fn a_factory_start_whose_record_cannot_be_written_errs_and_leaves_nothing() {
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        f.store.lock().unwrap().fail(Op::Apply("session"), 1);

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::Store(_)), "{error}");
        f.assert_nothing_left(&f.sessions, project);
    }

    // The start-time refusal of an owner's setup that would answer github.com before the askpass.

    const SECRET: &str = "SECRETPW-4f9a1c";

    /// The owner's git: HOME and XDG_CONFIG_HOME at `home`, no system config, none of the
    /// session's own overrides.
    fn owner_git(home: &Path) -> impl Fn() -> Command + '_ {
        move || {
            let git = Command::new("git");
            check_git(git, Some(home))
        }
    }

    /// A made-up home whose `.gitconfig` holds `global`, and a fresh repository.
    fn setup(global: &str) -> (TempDir, TempDir) {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".gitconfig"), global).unwrap();
        let repo = tempfile::tempdir().unwrap();
        run(owner_git(home.path()), repo.path(), &["init", "-q"]);
        (home, repo)
    }

    fn run(git: impl Fn() -> Command, repo: &Path, args: &[&str]) {
        let out = git().args(args).current_dir(repo).output().unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The production check, over the made-up `home`.
    fn check(home: &Path, repo: &Path) -> Result<(), SessionError> {
        owner_setup_refusal(Some(home), repo)
    }

    /// What the refusal says, Display and Debug, when `result` is one.
    fn said(result: Result<(), SessionError>) -> String {
        let error = result.expect_err("the start should be refused");
        assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
        format!("{error} | {error:?}")
    }

    #[test]
    fn a_global_insteadof_that_rewrites_github_refuses_and_names_the_key_and_file() {
        let (home, repo) = setup(&format!(
            "[url \"https://other:{SECRET}@mirror.example/\"]\n\tinsteadOf = https://github.com/\n"
        ));

        let said = said(check(home.path(), repo.path()));

        assert!(
            said.contains("url.https://***@mirror.example/.insteadof"),
            "{said}"
        );
        assert!(said.contains(".gitconfig"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn a_global_pushinsteadof_that_rewrites_github_refuses() {
        let (home, repo) =
            setup("[url \"https://push.example/\"]\n\tpushInsteadOf = https://github.com/org/\n");

        let said = said(check(home.path(), repo.path()));

        assert!(
            said.contains("url.https://push.example/.pushinsteadof"),
            "{said}"
        );
        assert!(said.contains(".gitconfig"), "{said}");
    }

    #[test]
    fn a_system_insteadof_that_rewrites_github_refuses() {
        let (home, repo) = setup("");
        let system = home.path().join("system-gitconfig");
        std::fs::write(
            &system,
            "[url \"https://sys.example/\"]\n\tinsteadOf = https://\n",
        )
        .unwrap();
        let git = || {
            let mut git = owner_git(home.path())();
            git.env_remove("GIT_CONFIG_NOSYSTEM")
                .env("GIT_CONFIG_SYSTEM", &system);
            git
        };

        let said = said(git_refusal(git, None, repo.path()));

        assert!(
            said.contains("url.https://sys.example/.insteadof"),
            "{said}"
        );
        assert!(said.contains("system-gitconfig"), "{said}");
    }

    #[test]
    fn a_repo_insteadof_that_rewrites_github_refuses() {
        let (home, repo) = setup("");
        run(
            owner_git(home.path()),
            repo.path(),
            &[
                "config",
                "url.https://repo.example/.insteadOf",
                "https://github.com",
            ],
        );

        let said = said(check(home.path(), repo.path()));

        assert!(
            said.contains("url.https://repo.example/.insteadof"),
            "{said}"
        );
        assert!(said.contains(".git/config"), "{said}");
    }

    #[test]
    fn an_insteadof_in_an_included_file_refuses_and_names_that_file() {
        let home = tempfile::tempdir().unwrap();
        let extra = home.path().join("extra-config");
        std::fs::write(
            &extra,
            "[url \"https://inc.example/\"]\n\tinsteadOf = https://github.com/\n",
        )
        .unwrap();
        let (home_with, repo) = {
            std::fs::write(
                home.path().join(".gitconfig"),
                format!("[include]\n\tpath = {}\n", extra.display()),
            )
            .unwrap();
            let repo = tempfile::tempdir().unwrap();
            run(owner_git(home.path()), repo.path(), &["init", "-q"]);
            (home, repo)
        };

        let said = said(check(home_with.path(), repo.path()));

        assert!(
            said.contains("url.https://inc.example/.insteadof"),
            "{said}"
        );
        assert!(said.contains("extra-config"), "{said}");
    }

    #[test]
    fn a_global_extraheader_refuses_and_does_not_print_it() {
        let (home, repo) = setup(&format!(
            "[http]\n\textraHeader = Authorization: Basic {SECRET}\n"
        ));

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains("http.extraheader"), "{said}");
        assert!(said.contains(".gitconfig"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn an_extraheader_for_github_com_refuses_and_does_not_print_it() {
        let (home, repo) = setup(&format!(
            "[http \"https://github.com/\"]\n\textraHeader = Authorization: Basic {SECRET}\n"
        ));

        let said = said(check(home.path(), repo.path()));

        assert!(
            said.contains("http.https://github.com/.extraheader"),
            "{said}"
        );
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn an_origin_url_with_a_password_refuses_and_does_not_print_it() {
        let (home, repo) = setup("");
        run(
            owner_git(home.path()),
            repo.path(),
            &[
                "remote",
                "add",
                "origin",
                &format!("https://bob:{SECRET}@example.com/o/r.git"),
            ],
        );

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains("remote.origin.url"), "{said}");
        assert!(!said.contains("remote.origin.pushurl"), "{said}");
        assert!(said.contains(".git/config"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn an_origin_rewritten_to_carry_a_user_name_names_the_rewrite_key() {
        let (home, repo) = setup(&format!(
            "[url \"https://bob:{SECRET}@github.com/\"]\n\tinsteadOf = gh:\n"
        ));
        run(
            owner_git(home.path()),
            repo.path(),
            &["remote", "add", "origin", "gh:o/r.git"],
        );

        let said = said(check(home.path(), repo.path()));

        assert!(
            said.contains("url.https://***@github.com/.insteadof"),
            "{said}"
        );
        assert!(said.contains(".gitconfig"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn an_origin_scp_url_with_a_user_name_refuses() {
        let (home, repo) = setup("");
        run(
            owner_git(home.path()),
            repo.path(),
            &["remote", "add", "origin", "bob@example.com:o/r.git"],
        );

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains("remote.origin.url"), "{said}");
        assert!(!said.contains("bob"), "{said}");
    }

    #[test]
    fn an_extraheader_for_a_url_that_covers_github_com_in_another_spelling_refuses() {
        for section in [
            "https://github.com:443/",
            "https://GitHub.com/",
            "https://bob@github.com/",
        ] {
            let (home, repo) = setup(&format!(
                "[http \"{section}\"]\n\textraHeader = Authorization: Basic {SECRET}\n"
            ));

            let said = said(check(home.path(), repo.path()));

            assert!(said.contains(".extraheader"), "{section} {said}");
            assert!(said.contains(".gitconfig"), "{section} {said}");
            assert!(!said.contains(SECRET), "{section} {said}");
        }
    }

    #[test]
    fn an_empty_insteadof_refuses() {
        let (home, repo) = setup("[url \"https://rewrite.example/\"]\n\tinsteadOf =\n");

        let said = said(check(home.path(), repo.path()));

        assert!(
            said.contains("url.https://rewrite.example/.insteadof"),
            "{said}"
        );
    }

    #[test]
    fn a_netrc_that_cannot_be_read_refuses_naming_the_file() {
        let (home, repo) = setup("");
        std::fs::create_dir(home.path().join(".netrc")).unwrap();

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains(".netrc"), "{said}");
    }

    #[test]
    fn a_netrc_that_names_github_com_or_default_anywhere_refuses() {
        for netrc in [
            format!("MACHINE github.com LOGIN bob PASSWORD {SECRET}\n"),
            format!("machine \"github.com\" login bob password {SECRET}\n"),
            format!("Machine GITHUB.COM login bob password {SECRET}\n"),
            format!("Default login bob password {SECRET}\n"),
            format!("machine example.com login a\\ machine github.com password {SECRET}\n"),
            format!("machine example.com login machine github.com password {SECRET}\n"),
            format!("machine example.com password machine github.com login {SECRET}\n"),
            format!("machine example.com account machine github.com password {SECRET}\n"),
            format!("# GitHub login\nmachine github.com login bob password {SECRET}\n"),
            format!("machine example.com\n  login a\nmachine\ngithub.com password {SECRET}\n"),
            format!("machine macdef login a\nmachine github.com password {SECRET}\n"),
            format!("\"machine\"Xgithub.com password {SECRET}\n"),
            format!("machine example.com login \"a\\\"\" machine github.com password {SECRET}\n"),
            format!("machine \"git\\hub.com\" password {SECRET}\n"),
            format!("machine \"github.com\"x login bob password {SECRET}\n"),
            format!("# machine github.com login u password {SECRET}\n"),
            format!("machine example.com password {SECRET}\n# default\n"),
            format!("machine example.com password {SECRET}\n\"default\"\n"),
            format!(
                "machine example.com login a\nmacdef init\nmachine github.com\n\nmachine other.example password {SECRET}\n"
            ),
        ] {
            let (home, repo) = setup("");
            std::fs::write(home.path().join(".netrc"), &netrc).unwrap();

            let said = said(check(home.path(), repo.path()));

            assert!(said.contains(".netrc"), "{netrc:?} {said}");
            assert!(!said.contains(SECRET), "{said}");
        }
    }

    #[test]
    fn a_netrc_that_names_neither_github_com_nor_default_is_not_refused() {
        for netrc in [
            format!("machine example.com login u password {SECRET}\n"),
            format!("machine gitlab.com login a password {SECRET}\n"),
            format!("machine api.github.com login u password {SECRET}\n"),
            format!("machine gist.github.com login u password {SECRET}\n"),
            format!("machine github.com.example login u password {SECRET}\n"),
        ] {
            let (home, repo) = setup("");
            std::fs::write(home.path().join(".netrc"), &netrc).unwrap();

            check(home.path(), repo.path()).unwrap_or_else(|e| panic!("{netrc:?}: {e}"));
        }
    }

    #[test]
    fn a_git_config_variable_in_the_environment_does_not_hide_the_owners_config() {
        let (home, repo) =
            setup("[url \"https://rewrite.example/\"]\n\tinsteadOf = https://github.com/\n");
        let empty = home.path().join("empty-config");
        std::fs::write(&empty, "").unwrap();
        let git = || {
            let mut base = Command::new("git");
            base.env("GIT_CONFIG", &empty);
            let mut git = check_git(base, Some(home.path()));
            git.env("HOME", home.path());
            git
        };

        let said = said(git_refusal(git, None, repo.path()));

        assert!(
            said.contains("url.https://rewrite.example/.insteadof"),
            "{said}"
        );
    }

    #[test]
    fn the_netrc_is_in_the_test_home_or_the_env_home_or_the_passwd_home() {
        let some = |p: &str| Some(PathBuf::from(p));
        let os = |p: &str| Some(std::ffi::OsString::from(p));
        assert_eq!(
            owner_netrc(None, os("/home/o"), None),
            some("/home/o/.netrc")
        );
        assert_eq!(
            owner_netrc(Some(Path::new("/t")), os("/home/o"), some("/pw")),
            some("/t/.netrc")
        );
        assert_eq!(
            owner_netrc(None, os("/home/o"), some("/pw")),
            some("/home/o/.netrc")
        );
        assert_eq!(owner_netrc(None, None, some("/pw")), some("/pw/.netrc"));
        assert_eq!(owner_netrc(None, os(""), some("/pw")), some("/pw/.netrc"));
        assert_eq!(owner_netrc(None, None, None), None);
    }

    #[test]
    fn a_legacy_remote_file_with_a_user_name_refuses_and_names_the_file() {
        let (home, repo) = setup("");
        let remotes = repo.path().join(".git/remotes");
        std::fs::create_dir_all(&remotes).unwrap();
        std::fs::write(
            remotes.join("origin"),
            format!("URL: https://bob:{SECRET}@github.com/o/r.git\n"),
        )
        .unwrap();

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains("remotes/origin"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
        assert!(!said.contains("after a URL rewrite"), "{said}");
    }

    #[test]
    fn a_legacy_branches_file_with_a_user_name_refuses_and_names_the_file() {
        let (home, repo) = setup("");
        let dir = repo.path().join(".git/branches");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("origin"),
            format!("https://bob:{SECRET}@github.com/o/r.git#main\n"),
        )
        .unwrap();

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains("branches/origin"), "{said}");
        assert!(said.contains("the file's URL"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn a_legacy_remote_file_is_found_from_a_linked_worktree() {
        let (home, repo) = setup("");
        let git = owner_git(home.path());
        run(
            &git,
            repo.path(),
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@e",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
        );
        let linked = tempfile::tempdir().unwrap();
        let tree = linked.path().join("tree");
        run(
            &git,
            repo.path(),
            &["worktree", "add", "-q", tree.to_str().unwrap()],
        );
        let remotes = repo.path().join(".git/remotes");
        std::fs::create_dir_all(&remotes).unwrap();
        std::fs::write(
            remotes.join("origin"),
            format!("URL: https://bob:{SECRET}@github.com/o/r.git\n"),
        )
        .unwrap();

        let said = said(check(home.path(), &tree));

        assert!(said.contains(".git/remotes/origin"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn a_legacy_file_without_a_user_name_is_not_named_when_a_rewrite_adds_one() {
        let (home, repo) =
            setup("[url \"https://bob@github.com/\"]\n\tinsteadOf = https://gh.example/\n");
        let remotes = repo.path().join(".git/remotes");
        std::fs::create_dir_all(&remotes).unwrap();
        std::fs::write(remotes.join("origin"), "URL: https://gh.example/o/r.git\n").unwrap();

        let said = said(check(home.path(), repo.path()));

        assert!(!said.contains("remotes/origin"), "{said}");
        assert!(said.contains("git remote get-url origin"), "{said}");
    }

    #[tokio::test]
    async fn a_start_with_a_netrc_entry_for_github_com_is_refused_and_leaves_nothing() {
        let logged = Logged::everywhere();
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        std::fs::write(
            f.git_home.path().join(".netrc"),
            format!("machine github.com login x password {SECRET}\n"),
        )
        .unwrap();

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
        let said = format!("{error} {error:?}");
        assert!(said.contains(".netrc"), "{said}");
        assert!(!said.contains(TOKEN) && !said.contains(SECRET), "{said}");
        assert!(!logged.text().contains(SECRET) && !logged.text().contains(TOKEN));
        f.assert_nothing_left(&f.sessions, project);
    }

    #[tokio::test]
    async fn a_start_in_a_worktree_whose_origin_carries_a_password_is_refused_and_leaves_nothing() {
        let logged = Logged::everywhere();
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        let git = owner_git(f.git_home.path());
        run(&git, f.worktree.path(), &["init", "-q"]);
        run(
            &git,
            f.worktree.path(),
            &[
                "remote",
                "add",
                "origin",
                &format!("https://bob:{SECRET}@github.com/o/r.git"),
            ],
        );

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
        let said = format!("{error} {error:?}");
        assert!(said.contains("remote.origin.url"), "{said}");
        assert!(!said.contains(TOKEN) && !said.contains(SECRET), "{said}");
        assert!(!logged.text().contains(SECRET) && !logged.text().contains(TOKEN));
        f.assert_nothing_left(&f.sessions, project);
    }

    #[test]
    fn an_origin_push_url_with_a_user_name_refuses() {
        let (home, repo) = setup("");
        let git = owner_git(home.path());
        run(
            &git,
            repo.path(),
            &["remote", "add", "origin", "https://example.com/o/r.git"],
        );
        run(
            &git,
            repo.path(),
            &[
                "remote",
                "set-url",
                "--push",
                "origin",
                "https://bob@example.com/o/r.git",
            ],
        );

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains("remote.origin.pushurl"), "{said}");
        assert!(!said.contains("bob"), "{said}");
    }

    #[test]
    fn a_netrc_entry_for_github_com_refuses_and_does_not_print_the_password() {
        let (home, repo) = setup("");
        std::fs::write(
            home.path().join(".netrc"),
            format!("machine example.com login a password b\nmachine GitHub.com login bob password {SECRET}\n"),
        )
        .unwrap();

        let said = said(check(home.path(), repo.path()));

        assert!(
            said.contains("a netrc entry for github.com (github.com in "),
            "{said}"
        );
        assert!(said.contains(".netrc"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn a_netrc_default_entry_refuses() {
        let (home, repo) = setup("");
        std::fs::write(
            home.path().join(".netrc"),
            format!("default login bob password {SECRET}\n"),
        )
        .unwrap();

        let said = said(check(home.path(), repo.path()));

        assert!(said.contains("default"), "{said}");
        assert!(said.contains(".netrc"), "{said}");
        assert!(!said.contains(SECRET), "{said}");
    }

    #[test]
    fn a_git_that_cannot_read_the_config_refuses() {
        let (home, _repo) = setup("");
        let missing = home.path().join("no-such-worktree");

        let said = said(check(home.path(), &missing));

        assert!(said.contains("could not be read"), "{said}");
    }

    #[test]
    fn setups_that_do_not_answer_github_com_are_not_refused() {
        let hooks = tempfile::tempdir().unwrap();
        let (home, repo) = setup(&format!(
            "[user]\n\tname = Owner\n\temail = o@example.com\n\
             [core]\n\texcludesFile = ~/ignore\n\thooksPath = {}\n\
             [url \"https://github.com/\"]\n\tinsteadOf = git@github.com:\n\
             [url \"http://plain.example/\"]\n\tinsteadOf = http://\n\
             [http \"https://example.com/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [http \"http://github.com/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [http \"https://github.com:8443/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [http \"https://*.github.com/\"]\n\textraHeader = X-Other: {SECRET}\n\
             [credential]\n\thelper = store\n",
            hooks.path().display()
        ));
        std::fs::write(
            home.path().join(".netrc"),
            "machine example.com login u password pw\n",
        )
        .unwrap();
        run(
            owner_git(home.path()),
            repo.path(),
            &["remote", "add", "origin", "https://github.com/o/r.git"],
        );

        check(home.path(), repo.path()).unwrap();
    }

    #[test]
    fn a_wildcard_extraheader_url_that_covers_github_com_refuses() {
        let (home, repo) = setup("[http \"https://*.com/\"]\n\textraHeader = X: y\n");
        assert!(said(check(home.path(), repo.path())).contains("http.https://*.com/.extraheader"));
    }

    #[tokio::test]
    async fn a_start_whose_owner_setup_would_answer_github_com_is_refused_and_leaves_nothing() {
        let logged = Logged::everywhere();
        let f = Fx::new("- wait_input\n").await;
        let project = ProjectId::random();
        std::fs::write(
            f.git_home.path().join(".gitconfig"),
            format!(
                "[url \"https://other:{SECRET}@github.com/\"]\n\tinsteadOf = https://github.com/\n"
            ),
        )
        .unwrap();

        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();

        assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
        let said = format!("{error} {error:?}");
        assert!(!said.contains(TOKEN) && !said.contains(SECRET), "{said}");
        assert!(!logged.text().contains(TOKEN));
        assert!(!logged.text().contains(SECRET));
        f.assert_nothing_left(&f.sessions, project);
    }

    mod stop_failure {
        use super::*;

        #[tokio::test]
        async fn a_turn_that_ends_on_an_api_error_is_written_with_its_error_and_the_session_idles()
        {
            let f = Fx::new(&format!(
                "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}}\n\
                 - wait_input\n"
            ))
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            f.until_turn(id, 1, 1).await;

            let turn = f.sessions.turn_text(id, 1).await.unwrap();
            assert_eq!(turn.message, "API Error: Request rejected (429)");
            assert_eq!(turn.api_error.as_deref(), Some("rate_limit"));
            assert_eq!(f.state(id), Some(SessionState::Idle));
        }

        #[tokio::test]
        async fn its_turn_is_not_read_while_the_turns_error_file_cannot_be_read() {
            let f = Fx::new(&format!(
                "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}}\n\
                 - wait_input\n"
            ))
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            f.until_turn(id, 1, 1).await;
            let error = f.turn_file(id, 1).with_extension("error");
            std::fs::remove_file(&error).unwrap();
            std::fs::create_dir(&error).unwrap();

            assert!(f.sessions.turn_text(id, 1).await.is_none());
            std::fs::remove_dir(&error).unwrap();
            let turn = f.sessions.turn_text(id, 1).await.unwrap();
            assert_eq!(turn.api_error, None);
        }

        #[tokio::test]
        async fn one_that_leaves_a_background_agent_at_work_is_written_with_no_error_and_the_session_works()
         {
            let f = Fx::new(&format!(
                "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: 500\", error: server_error, \
                 background_tasks: {AGENT_IN_FLIGHT}}}\n\
                 - wait_input\n"
            ))
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            f.until_turn(id, 1, 1).await;

            let turn = f.sessions.turn_text(id, 1).await.unwrap();
            assert_eq!(turn.message, "API Error: 500");
            assert_eq!(turn.api_error, None);
            assert_eq!(f.state(id), Some(SessionState::Working));
        }

        #[tokio::test]
        async fn a_turn_that_ends_on_a_stop_has_no_api_error() {
            let f = Fx::new(&format!(
                "{IDLE}- hook: {{event: UserPromptSubmit, prompt: go}}\n\
                 - stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
            ))
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            f.until_turn(id, 1, 1).await;

            let turn = f.sessions.turn_text(id, 1).await.unwrap();
            assert_eq!(turn.message, "done");
            assert_eq!(turn.api_error, None);
        }

        #[tokio::test]
        async fn its_turn_is_not_counted_while_the_turns_error_cannot_be_written() {
            let f = Fx::new(&format!(
                "{IDLE}- wait_input\n\
                 - hook: {{event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}}\n\
                 - wait_input\n"
            ))
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;
            let error = f.turn_file(id, 1).with_extension("error");
            std::fs::create_dir_all(&error).unwrap();
            let tried = f.turn_file(id, 1).with_extension("error.new");

            f.type_keys(id, b"\n".to_vec()).await;
            until("a try at the turn's error file", || tried.exists()).await;

            let counts = turns::counts_file(&f.sessions_dir().join(id.to_string()));
            let counted = std::fs::read_to_string(&counts)
                .ok()
                .and_then(|text| turns::Counts::parse(&text))
                .map(|counts| counts.turn);
            assert!(!f.turn_file(id, 1).exists());
            assert_ne!(counted, Some(1));
            assert_ne!(f.turn_of(id).map(|turn| turn.turn), Some(1));
        }

        #[tokio::test]
        async fn a_stop_drops_an_error_left_for_its_turn_by_a_failure_that_was_not_counted() {
            let f = Fx::new(&format!(
                "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
            ))
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;
            let left = f.turn_file(id, 1).with_extension("error");
            std::fs::create_dir_all(left.parent().unwrap()).unwrap();
            std::fs::write(&left, "rate_limit").unwrap();

            f.type_keys(id, b"\n".to_vec()).await;
            f.until_turn(id, 1, 0).await;

            let turn = f.sessions.turn_text(id, 1).await.unwrap();
            assert_eq!(turn.message, "done");
            assert_eq!(turn.api_error, None);
        }
    }

    mod optional_gateway {
        use super::*;

        const LOGGED_OUT: &str = "sessions cannot start: Claude Code is not logged in on this machine (run `claude auth login` as the user foundryd runs as)";

        async fn own_login(script: &str, answer: &str) -> Fx {
            let mut f = Fx::new(script).await;
            let seen = f.data.path().join("auth-gh-token");
            let check = format!(
                "case \"$*\" in *\"auth status --json\") echo \"${{GH_TOKEN-unset}}\" > '{}'; {answer} ;; esac\nexec \"$@\"",
                seen.display()
            );
            f.config.claude = ["sh".to_owned(), "-c".to_owned(), check, "sh".to_owned()]
                .into_iter()
                .chain(f.config.claude.clone())
                .collect();
            f.config.gateway_url = None;
            f.restart().await;
            f
        }

        async fn logged_in(script: &str) -> Fx {
            own_login(script, "printf '{\"loggedIn\": true}'; exit 0").await
        }

        fn given(f: &Fx, id: SessionId) -> serde_json::Value {
            let given = f.sessions_dir().join(format!("{id}.given"));
            serde_json::from_str(&std::fs::read_to_string(given).unwrap()).unwrap()
        }

        #[tokio::test]
        async fn a_start_with_no_gateway_gives_only_gh_token_and_a_final_message_still_hides_it() {
            let f = logged_in(&format!(
                "{IDLE}- print_env: ANTHROPIC_AUTH_TOKEN\n- stop: {{last_assistant_message: \"token {TOKEN} end\"}}\n- wait_input\n"
            ))
            .await;

            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
            f.until_turn(id, 1, 0).await;
            assert_eq!(
                f.sessions.turn_text(id, 1).await.unwrap().message,
                "token *** end"
            );
            let seen = f.shown(id, |t| t.contains("ANTHROPIC_AUTH_TOKEN")).await;
            assert!(seen.contains("ANTHROPIC_AUTH_TOKEN unset"), "{seen}");
            let checked = std::fs::read_to_string(f.data.path().join("auth-gh-token")).unwrap();
            assert_eq!(checked.trim(), "unset");
        }

        #[tokio::test]
        async fn a_refused_login_ends_the_start_as_a_missing_gateway_key_does() {
            let f = own_login("- wait_input\n", "printf '{\"loggedIn\": false}'; exit 1").await;

            let error = f
                .sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(ProjectId::random()),
                    f.line(),
                )
                .await
                .unwrap_err();

            let SessionError::Refused(said) = error else {
                panic!("{error:?}");
            };
            assert_eq!(said, LOGGED_OUT);
            assert_eq!(f.session_records(), 0);
            let left = std::fs::read_dir(f.sessions_dir())
                .map(|dir| dir.flatten().count())
                .unwrap_or(0);
            assert_eq!(left, 0);
        }

        #[tokio::test]
        async fn a_session_started_with_no_gateway_and_adopted_holds_its_given_values_and_no_key() {
            let mut f = logged_in(&format!("{IDLE}- wait_input\n")).await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;

            f.restart().await;

            let held = crate::sessions::lock(&f.sessions.inner.live)[&id]
                .given
                .clone();
            assert_eq!(held, [TOKEN.to_owned()]);
            assert!(!held.contains(&f.key));
            assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
        }

        mod inherited_credentials {
            use super::*;

            const AUTH: &str = "sk-ant-oat-inherited-auth-7716";
            const API: &str = "sk-ant-api-inherited-key-3094";

            #[tokio::test]
            async fn a_start_with_no_gateway_hides_the_inherited_auth_token_in_a_final_message() {
                let f = logged_in(&format!(
                    "{IDLE}- stop: {{last_assistant_message: \"auth {AUTH} end\"}}\n- wait_input\n"
                ))
                .await;
                f.sessions.set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH)]);

                let id = f
                    .start_factory(WorkspaceId::random(), ProjectId::random())
                    .await;

                assert_eq!(
                    given(&f, id),
                    serde_json::json!({
                        "ANTHROPIC_AUTH_TOKEN": AUTH,
                        "GH_TOKEN": TOKEN,
                        "auth_token_inherited": true,
                    })
                );
                f.until_turn(id, 1, 0).await;
                assert_eq!(
                    f.sessions.turn_text(id, 1).await.unwrap().message,
                    "auth *** end"
                );
            }

            #[tokio::test]
            async fn a_session_started_with_inherited_credentials_and_adopted_holds_them_again() {
                let mut f = logged_in(&format!("{IDLE}- wait_input\n")).await;
                f.sessions
                    .set_inherited(&[("ANTHROPIC_AUTH_TOKEN", AUTH), ("ANTHROPIC_API_KEY", API)]);
                let id = f
                    .start_factory(WorkspaceId::random(), ProjectId::random())
                    .await;
                until("the session to be idle", || {
                    f.state(id) == Some(SessionState::Idle)
                })
                .await;

                let fresh = Arc::new(Kept::new(MemorySecrets::default()));
                f.restart_using(Some(fresh.clone() as Arc<dyn Secrets>))
                    .await;

                let mut held = crate::sessions::lock(&f.sessions.inner.live)[&id]
                    .given
                    .clone();
                held.sort();
                let mut want = [API.to_owned(), AUTH.to_owned(), TOKEN.to_owned()];
                want.sort();
                assert_eq!(held, want);
                let hidden = fresh.hidden().unwrap();
                assert!(
                    hidden.contains(&AUTH.to_owned()),
                    "auth token not held again"
                );
                assert!(hidden.contains(&API.to_owned()), "api key not held again");
            }
        }
    }

    mod account_at_start {
        use foundry_proto::factory::{
            AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
        };
        use foundry_proto::ids::AccountId;
        use foundry_proto::settings::ProviderAccounts;

        use super::*;

        const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000005";
        const SCRIPT: &str =
            "- print_env: CLAUDE_CONFIG_DIR\n- print_env: DONE_PRINTING\n- wait_input\n";

        pub(super) async fn held(f: &mut Fx) -> PathBuf {
            let default = f.data.path().join("default-login");
            std::fs::create_dir_all(&default).unwrap();
            let asked = f.data.path().join("auth-asked");
            let check = format!(
                "case \"$*\" in *\"auth status --json\") at=\"${{CLAUDE_CONFIG_DIR:-{}}}\"; echo \"$at\" >> '{}'; if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi; printf '{{\"loggedIn\": false}}'; exit 1 ;; esac\nexec \"$@\"",
                default.display(),
                asked.display()
            );
            f.config.claude = ["sh".to_owned(), "-c".to_owned(), check, "sh".to_owned()]
                .into_iter()
                .chain(f.config.claude.clone())
                .collect();
            f.config.gateway_url = None;
            f.restart().await;
            f.sessions
                .login()
                .hold(f.me, f.store.clone(), Some(default));
            asked
        }

        fn signed_in(email: &str) -> String {
            format!(
                r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{email}","orgId":"{ORG}","subscriptionType":"max"}}"#
            )
        }

        pub(super) fn account(f: &Fx, email: &str, status: AccountStatus) -> AccountRecord {
            let id = AccountId::random();
            let directory = f.data.path().join("accounts").join(id.to_string());
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(directory.join("status.json"), signed_in(email)).unwrap();
            let record = AccountRecord {
                kind: foundry_proto::factory::AccountKind::Subscription,
                id,
                owner: f.me,
                provider: Provider::Claude,
                identity: IdentityKey::new(ORG, email),
                email: email.into(),
                plan: Plan::default(),
                directory: directory.display().to_string(),
                default_login: false,
                status,
                at_limit: None,
                removed: false,
            };
            f.store
                .lock()
                .unwrap()
                .write_own_factory(f.me, FactoryBody::Account(record.clone()))
                .unwrap();
            record
        }

        fn changed(f: &Fx, change: impl FnOnce(&mut ProviderAccounts)) {
            let mut store = f.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            change(
                settings
                    .accounts
                    .providers
                    .entry(Provider::Claude)
                    .or_default(),
            );
            store.apply_settings(settings).unwrap();
        }

        fn ordered(f: &Fx, order: &[&AccountRecord]) {
            changed(f, |accounts| {
                accounts.order = order.iter().map(|r| r.identity.clone()).collect();
            });
        }

        fn gate(project: ProjectId) -> GateStart {
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        async fn refused_at_limit_first(gate_start: bool) {
            let mut f = Fx::new(SCRIPT).await;
            let asked = held(&mut f).await;
            let first = account(&f, "a@example.com", AccountStatus::AtLimit);
            let second = account(&f, "b@example.com", AccountStatus::Ready);
            ordered(&f, &[&first, &second]);
            let project = ProjectId::random();

            let error = if gate_start {
                f.sessions
                    .start_gate_session(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        gate(project),
                        f.line(),
                    )
                    .await
                    .unwrap_err()
            } else {
                f.sessions
                    .start_factory(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        f.start_for(project),
                        f.line(),
                    )
                    .await
                    .unwrap_err()
            };

            let SessionError::Account { reason, said } = error else {
                panic!("{error:?}");
            };
            assert_eq!(reason, "account_at_limit");
            assert!(
                said.starts_with("a@example.com hit its usage limit on "),
                "{said}"
            );
            let checked = std::fs::read_to_string(&asked).unwrap_or_default();
            assert!(!checked.contains(&second.directory), "{checked}");
            f.assert_nothing_left(&f.sessions, project);
        }

        mod on_a_key {
            use foundry_proto::factory::AccountKind;

            use crate::secrets::GATEWAY_URL;

            use super::*;

            pub(super) fn key(f: &Fx, status: AccountStatus) -> AccountRecord {
                let record = account(f, "Team key", status);
                let record = AccountRecord {
                    kind: AccountKind::ApiKey,
                    identity: IdentityKey::new("key", &record.id.to_string()),
                    ..record
                };
                f.store
                    .lock()
                    .unwrap()
                    .write_own_factory(f.me, FactoryBody::Account(record.clone()))
                    .unwrap();
                f.secrets
                    .set(&format!("provider-key:{}", record.id), "a-stored-key")
                    .unwrap();
                record
            }

            fn default_login(f: &Fx) -> PathBuf {
                f.data.path().join("default-login")
            }

            fn default_answers(f: &Fx, text: &str) {
                std::fs::write(default_login(f).join("status.json"), text).unwrap();
            }

            fn checks(asked: &Path) -> String {
                std::fs::read_to_string(asked).unwrap_or_default()
            }

            fn only_the_default_asked(f: &Fx, asked: &Path) {
                let checks = checks(asked);
                let default = default_login(f).display().to_string();
                assert!(!checks.is_empty());
                assert!(checks.lines().all(|dir| dir == default), "{checks}");
            }

            async fn starts_on(f: &Fx, account: Option<&AccountRecord>) {
                let id = f
                    .start_factory(WorkspaceId::random(), ProjectId::random())
                    .await;
                let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
                let there = account.map_or_else(
                    || "CLAUDE_CONFIG_DIR unset".to_owned(),
                    |record| format!("CLAUDE_CONFIG_DIR={}", record.directory),
                );
                assert!(seen.contains(&there), "{there} is not in {seen}");
            }

            async fn is_held(f: &Fx) -> (&'static str, String) {
                let project = ProjectId::random();
                let error = f
                    .sessions
                    .start_factory(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        f.start_for(project),
                        f.line(),
                    )
                    .await
                    .unwrap_err();
                f.assert_nothing_left(&f.sessions, project);
                match error {
                    SessionError::Account { reason, said } => (reason, said),
                    other => panic!("not an account refusal: {other}"),
                }
            }

            #[tokio::test]
            async fn a_factory_start_on_a_failed_key_is_held_and_leaves_nothing_behind() {
                let mut f = Fx::new(SCRIPT).await;
                let asked = held(&mut f).await;
                let key = key(&f, AccountStatus::Failed);

                let (reason, said) = is_held(&f).await;

                assert_eq!(reason, "account_turn_failed");
                assert!(
                    said.starts_with("Team key has completed no turn on "),
                    "{said}"
                );
                assert!(!checks(&asked).contains(&key.directory));
            }

            #[tokio::test]
            async fn a_factory_start_on_a_key_at_limit_is_held() {
                let mut f = Fx::new(SCRIPT).await;
                let asked = held(&mut f).await;
                let key = key(&f, AccountStatus::AtLimit);

                let (reason, said) = is_held(&f).await;

                assert_eq!(reason, "account_at_limit");
                assert!(
                    said.starts_with("Team key hit its usage limit on "),
                    "{said}"
                );
                assert!(!checks(&asked).contains(&key.directory));
            }

            #[tokio::test]
            async fn a_factory_start_asks_for_a_default_login_with_no_record_and_uses_it_not_the_key()
             {
                let mut f = Fx::new(SCRIPT).await;
                let asked = held(&mut f).await;
                key(&f, AccountStatus::Ready);
                default_answers(&f, &signed_in("d@example.com"));

                starts_on(&f, None).await;

                only_the_default_asked(&f, &asked);
                let found = f.store.lock().unwrap().accounts().unwrap();
                assert!(
                    found
                        .iter()
                        .any(|record| record.default_login && record.email == "d@example.com"),
                    "{found:?}"
                );
            }

            #[tokio::test]
            async fn a_factory_start_uses_the_key_when_nobody_is_signed_in_and_checks_no_key() {
                let mut f = Fx::new(SCRIPT).await;
                let asked = held(&mut f).await;
                let key = key(&f, AccountStatus::Ready);

                starts_on(&f, Some(&key)).await;

                only_the_default_asked(&f, &asked);
            }

            const ENVIRONMENT: &str = "
- print_env: ANTHROPIC_API_KEY
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- print_env: SSH_AUTH_SOCK
- print_env: GPG_AGENT_INFO
- print_env: DONE_PRINTING
- wait_input
";

            #[test]
            fn a_daemon_that_holds_other_credentials_starts_a_keys_factory_session_without_them() {
                let probe = concat!(
                    "sessions::factory::tests::account_at_start::on_a_key::",
                    "a_factory_session_on_a_key_gets_that_key_and_neither_set_of_dropped_variables"
                );
                let out = Command::new(std::env::current_exe().unwrap())
                    .args([probe, "--exact", "--test-threads=1"])
                    .env("ANTHROPIC_API_KEY", "daemon-api-key-value")
                    .env("ANTHROPIC_AUTH_TOKEN", "daemon-auth-token-value")
                    .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/inherited")
                    .env("SSH_AUTH_SOCK", "/run/ssh")
                    .env("GPG_AGENT_INFO", "/run/gpg")
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&out.stdout);
                assert!(
                    out.status.success() && stdout.contains("1 passed"),
                    "{stdout}{}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }

            #[tokio::test]
            async fn a_factory_session_on_a_key_gets_that_key_and_neither_set_of_dropped_variables()
            {
                let mut f = Fx::new(ENVIRONMENT).await;
                held(&mut f).await;
                key(&f, AccountStatus::Ready);

                let id = f
                    .start_factory(WorkspaceId::random(), ProjectId::random())
                    .await;

                let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
                assert_eq!(
                    value(&seen, "ANTHROPIC_API_KEY=").as_deref(),
                    Some("a-stored-key"),
                    "{seen}"
                );
                for name in [
                    "ANTHROPIC_AUTH_TOKEN",
                    "ANTHROPIC_BASE_URL",
                    "SSH_AUTH_SOCK",
                    "GPG_AGENT_INFO",
                ] {
                    assert!(seen.contains(&format!("{name} unset")), "{name} {seen}");
                }
            }

            #[tokio::test]
            async fn a_factory_start_uses_the_key_when_the_login_it_finds_is_disabled_or_removed() {
                for removed in [false, true] {
                    let mut f = Fx::new(SCRIPT).await;
                    held(&mut f).await;
                    let key = key(&f, AccountStatus::Ready);
                    default_answers(&f, &signed_in("d@example.com"));
                    let login = IdentityKey::new(ORG, "d@example.com");
                    changed(&f, |accounts| {
                        if removed {
                            accounts.removed.insert(login);
                        } else {
                            accounts.disabled.insert(login);
                        }
                    });

                    starts_on(&f, Some(&key)).await;
                }
            }

            #[tokio::test]
            async fn a_factory_start_runs_on_a_sign_in_with_no_identity_and_not_on_the_key() {
                let mut f = Fx::new(SCRIPT).await;
                held(&mut f).await;
                key(&f, AccountStatus::Ready);
                default_answers(&f, r#"{"loggedIn":true,"authMethod":"oauth_token"}"#);

                starts_on(&f, None).await;
            }

            #[tokio::test]
            async fn a_factory_start_whose_login_check_did_not_run_is_held_and_not_put_on_the_key()
            {
                let mut f = Fx::new(SCRIPT).await;
                held(&mut f).await;
                key(&f, AccountStatus::Ready);
                default_answers(&f, "not json");

                assert_eq!(is_held(&f).await.0, "no_account");
            }

            #[tokio::test]
            async fn a_factory_start_just_after_the_gateway_is_cleared_uses_the_login_not_the_key()
            {
                let mut f = Fx::new(SCRIPT).await;
                let asked = held(&mut f).await;
                key(&f, AccountStatus::Ready);
                default_answers(&f, &signed_in("d@example.com"));
                f.secrets
                    .set(GATEWAY_URL, "http://stored.test/gateway")
                    .unwrap();
                starts_on(&f, None).await;
                assert_eq!(checks(&asked), "");

                f.secrets.set(GATEWAY_URL, "").unwrap();
                starts_on(&f, None).await;

                only_the_default_asked(&f, &asked);
            }

            #[tokio::test]
            async fn a_factory_start_beside_the_machines_own_login_uses_the_key_once_the_order_does()
             {
                for key_first in [true, false] {
                    let mut f = Fx::new(SCRIPT).await;
                    held(&mut f).await;
                    default_answers(&f, &signed_in("d@example.com"));
                    let key = if key_first {
                        let key = key(&f, AccountStatus::Ready);
                        f.sessions.login().round().await;
                        key
                    } else {
                        starts_on(&f, None).await;
                        key(&f, AccountStatus::Ready)
                    };

                    starts_on(&f, None).await;

                    ordered(&f, &[&key]);
                    starts_on(&f, Some(&key)).await;
                }
            }

            #[tokio::test]
            async fn a_factory_start_passes_a_failed_key_for_the_sign_in_outside_the_order() {
                let mut f = Fx::new(SCRIPT).await;
                held(&mut f).await;
                key(&f, AccountStatus::Failed);
                let sign_in = account(&f, "z@example.com", AccountStatus::Ready);

                let id = f
                    .start_factory(WorkspaceId::random(), ProjectId::random())
                    .await;

                let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
                assert!(
                    seen.contains(&format!("CLAUDE_CONFIG_DIR={}", sign_in.directory)),
                    "{seen}"
                );
            }
        }

        #[tokio::test]
        async fn a_factory_start_with_the_first_account_at_limit_is_refused_and_not_moved() {
            refused_at_limit_first(false).await;
        }

        #[tokio::test]
        async fn a_gate_start_with_the_first_account_at_limit_is_refused_and_not_moved() {
            refused_at_limit_first(true).await;
        }

        #[tokio::test]
        async fn a_factory_start_runs_on_the_first_ready_account_in_the_order() {
            let mut f = Fx::new(SCRIPT).await;
            held(&mut f).await;
            let first = account(&f, "a@example.com", AccountStatus::Ready);
            let second = account(&f, "b@example.com", AccountStatus::Ready);
            ordered(&f, &[&second, &first]);

            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
            assert!(
                seen.contains(&format!("CLAUDE_CONFIG_DIR={}", second.directory)),
                "{seen}"
            );
        }

        #[tokio::test]
        async fn a_gate_start_runs_on_the_first_ready_account_in_the_order() {
            let mut f = Fx::new(SCRIPT).await;
            held(&mut f).await;
            let first = account(&f, "a@example.com", AccountStatus::Ready);

            let id = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(ProjectId::random()),
                    f.line(),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
            assert!(
                seen.contains(&format!("CLAUDE_CONFIG_DIR={}", first.directory)),
                "{seen}"
            );
        }

        #[tokio::test]
        async fn a_factory_session_is_refused_the_logins_of_every_account_folder() {
            let mut f = Fx::new(SCRIPT).await;
            let _ = held(&mut f).await;
            let first = account(&f, "a@x.com", AccountStatus::Ready);
            let second = account(&f, "b@x.com", AccountStatus::Ready);
            let key = on_a_key::key(&f, AccountStatus::Ready);
            ordered(&f, &[&first, &second]);

            let id = f
                .sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(ProjectId::random()),
                    f.line(),
                )
                .await
                .unwrap();

            let text = std::fs::read_to_string(f.settings_file(id)).unwrap();
            let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
            let denied = settings["permissions"]["deny"].as_array().unwrap();
            let default = f.data.path().join("default-login").display().to_string();
            for directory in [
                &first.directory,
                &second.directory,
                &key.directory,
                &default,
            ] {
                for entry in [".credentials.json", ".claude.json", "projects/**/*.jsonl"] {
                    let rule = format!("Read(/{directory}/{entry})");
                    assert!(
                        denied.contains(&serde_json::Value::from(rule.as_str())),
                        "{rule} {denied:?}"
                    );
                }
            }
        }
    }

    mod long_prompts {
        use super::*;

        fn settings_of(f: &Fx, id: SessionId) -> serde_json::Value {
            let mut settings: serde_json::Value =
                serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
            settings.as_object_mut().unwrap().remove("permissions");
            settings.as_object_mut().unwrap().remove("sandbox");
            settings
        }

        fn curl_of(f: &Fx, id: SessionId) -> PathBuf {
            f.sessions_dir().join(format!("{id}.curl"))
        }

        #[tokio::test]
        async fn a_factory_sessions_long_first_line_is_typed_as_it_is_with_its_settings_unchanged()
        {
            let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
            let line = format!("/factory-build {}", "a".repeat(600));
            let id = f
                .sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(ProjectId::random()),
                    Message {
                        line: line.clone(),
                        body: None,
                    },
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
            assert_eq!(typed, line);
            assert_eq!(
                settings_of(&f, id),
                claude::factory_settings_json(&curl_of(&f, id), None)
            );
            assert!(!crate::sessions::prompt_file(&f.sessions_dir(), id).exists());
        }

        #[tokio::test]
        async fn a_factory_sessions_first_message_with_a_body_names_its_own_file() {
            let f = Fx::new(&format!("{IDLE}- wait_prompt\n- wait_input\n")).await;
            let body = format!("/x {}\nmore", "b".repeat(600));
            let id = f
                .sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(ProjectId::random()),
                    Message::new(
                        format!("/factory-build acme/widgets#7 {BODY_PATH}"),
                        body.clone(),
                    ),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
            let path = typed
                .strip_prefix("/factory-build acme/widgets#7 ")
                .unwrap();
            assert!(
                path.starts_with(&*f.sessions_dir().join(id.to_string()).to_string_lossy()),
                "{typed}"
            );
            assert_eq!(std::fs::read_to_string(path).unwrap(), body);
            assert_eq!(
                settings_of(&f, id),
                claude::factory_settings_json(&curl_of(&f, id), None)
            );
            assert!(!crate::sessions::prompt_file(&f.sessions_dir(), id).exists());
        }
    }

    mod skill_delivery {
        use super::*;
        const BYE: &str = "- print_args\n- print: args-done\n- hook: {event: SessionStart}\n- stop: {last_assistant_message: \"bye\"}\n- wait_input\n";

        fn skills_of(f: &Fx, id: SessionId) -> PathBuf {
            crate::skills::folder(f.data.path(), id)
        }

        async fn ended(f: &Fx, id: SessionId) {
            until("the session to end", || {
                matches!(
                    f.state(id),
                    Some(SessionState::Finished | SessionState::Failed)
                )
            })
            .await;
        }

        #[tokio::test]
        async fn an_ended_factory_session_loses_its_skills_folder_and_keeps_its_own() {
            let f = Fx::new(BYE).await;
            let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
            let id = f.start_factory(workspace, project).await;
            f.until_turn(id, 1, 0).await;
            assert!(skills_of(&f, id).is_dir());

            f.sessions.end_factory(workspace).await.unwrap();

            ended(&f, id).await;
            until("the skills folder to go", || !skills_of(&f, id).exists()).await;
            assert!(
                f.mark_file(id).is_file(),
                "the session's own folder went too"
            );
        }

        #[tokio::test]
        async fn the_sweeper_leaves_a_session_whose_skills_folder_is_still_there() {
            let f = Fx::new(BYE).await;
            let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
            let id = f.start_factory(workspace, project).await;
            f.until_turn(id, 1, 0).await;
            f.sessions.end_factory(workspace).await.unwrap();
            ended(&f, id).await;
            until("the skills folder to go", || !skills_of(&f, id).exists()).await;
            std::fs::create_dir_all(skills_of(&f, id).join("foundry")).unwrap();

            f.archive(workspace, project, true);

            tokio::time::sleep(SWEEP_EVERY * 3).await;
            let folder = f.sessions_dir().join(id.to_string());
            assert!(
                folder.is_dir(),
                "the sweeper removed a folder with skills in it"
            );
            std::fs::remove_dir_all(skills_of(&f, id)).unwrap();
            until("the folder to go", || !folder.exists()).await;
        }
    }

    mod field_lessons {
        use super::*;
        use crate::lessons::Queue;
        use crate::lessons::fixture::Recorder;
        #[tokio::test]
        async fn a_factory_turn_end_harvest_hides_the_hook_token_and_the_given_values() {
            let f = Fx::new(&format!(
                "{IDLE}- wait_input\n- stop: {{last_assistant_message: \"done\"}}\n- wait_input\n"
            ))
            .await;
            let skill = f.git_home.path().join(".claude/skills/triage");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(skill.join("SKILL.md"), "# Triage").unwrap();
            let queue = Queue::new();
            assert!(f.sessions.inner.lessons.set(queue.sender()).is_ok());
            let recorder = Arc::new(Recorder::default());
            tokio::spawn(queue.run(recorder.clone()));
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;
            let (_, curl, _) = f.sessions.inner.files(id);
            let hook = claude::curl_token(&curl).unwrap();
            let file =
                crate::lessons::lessons_file(&crate::skills::folder(f.data.path(), id), "triage");
            let now = std::fs::read_to_string(&file).unwrap();
            std::fs::write(
                &file,
                format!("{now}- hook {hook} key {} token {TOKEN} end\n", f.key),
            )
            .unwrap();

            f.type_keys(id, b"\n".to_vec()).await;

            until("the lesson to be sent", || !recorder.texts().is_empty()).await;
            assert_eq!(recorder.texts(), ["- hook *** key *** token *** end"]);
        }
    }

    mod ended_on_purpose {
        use super::*;

        async fn ended(f: &Fx, id: SessionId) -> Option<SessionState> {
            until("the session to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;
            f.state(id)
        }

        #[tokio::test]
        async fn a_factory_session_end_factory_closes_ends_finished() {
            let f = Fx::new("- wait_input\n").await;
            let w = WorkspaceId::random();
            let id = f.start_factory(w, ProjectId::random()).await;

            f.sessions.end_factory(w).await.unwrap();

            assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
        }

        #[tokio::test]
        async fn a_factory_session_whose_child_exits_non_zero_still_fails() {
            let f = Fx::new("- wait_input\n- exit: 3\n").await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            f.type_keys(id, b"\n".to_vec()).await;

            assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
        }

        #[tokio::test]
        async fn a_factory_session_whose_terminal_closes_without_end_factory_still_fails() {
            let f = Fx::new("- wait_input\n").await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            f.terminals.close(f.terminal_of(id)).await.unwrap();

            assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
        }

        #[tokio::test]
        async fn a_session_ended_on_purpose_whose_child_reports_a_non_zero_code_reads_finished() {
            let f = Fx::new("- wait_input\n- exit: 3\n").await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            f.sessions
                .inner
                .live(id)
                .unwrap()
                .ended_on_purpose
                .store(true, Ordering::Release);

            f.type_keys(id, b"\n".to_vec()).await;

            assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
        }

        #[tokio::test]
        async fn an_exit_read_while_a_close_on_purpose_is_in_flight_reads_finished() {
            let f = Fx::new("- wait_input\n").await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            f.sessions
                .inner
                .live(id)
                .unwrap()
                .ending_on_purpose
                .fetch_add(1, Ordering::SeqCst);

            f.terminals.close(f.terminal_of(id)).await.unwrap();

            assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
        }

        #[tokio::test]
        async fn a_terminal_closed_by_hand_before_end_factory_still_fails() {
            let f = Fx::new("- wait_input\n").await;
            let w = WorkspaceId::random();
            let id = f.start_factory(w, ProjectId::random()).await;

            f.terminals.close(f.terminal_of(id)).await.unwrap();
            f.sessions.end_factory(w).await.unwrap();

            assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
        }

        #[tokio::test]
        async fn a_child_that_exited_badly_before_end_factory_still_fails() {
            let f = Fx::new("- wait_input\n- exit: 3\n").await;
            let w = WorkspaceId::random();
            let id = f.start_factory(w, ProjectId::random()).await;
            let terminal = f.terminal_of(id);

            f.type_keys(id, b"\n".to_vec()).await;
            until("the terminal's exit to be recorded", || {
                f.store
                    .lock()
                    .unwrap()
                    .terminal(terminal)
                    .unwrap()
                    .is_some_and(|r| r.body.state == foundry_proto::state::TerminalState::Exited)
            })
            .await;
            f.sessions.end_factory(w).await.unwrap();

            assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
        }

        #[tokio::test]
        async fn a_close_end_factory_could_not_record_leaves_the_session_to_fail() {
            let f = Fx::new("- wait_input\n").await;
            let w = WorkspaceId::random();
            let id = f.start_factory(w, ProjectId::random()).await;

            f.store.lock().unwrap().refuse_writes(true);
            let refused = f.sessions.end_factory(w).await;
            f.store.lock().unwrap().refuse_writes(false);

            assert!(refused.is_err(), "{refused:?}");
            assert_eq!(ended(&f, id).await, Some(SessionState::Failed));
        }

        #[tokio::test]
        async fn an_end_factory_dropped_mid_close_still_lowers_the_count_and_ends_finished() {
            let f = Fx::new("- wait_input\n").await;
            let w = WorkspaceId::random();
            let id = f.start_factory(w, ProjectId::random()).await;
            let live = f.sessions.inner.live(id).unwrap();
            let (entered, keeping) = tokio::sync::oneshot::channel::<()>();
            let (release, held) = tokio::sync::oneshot::channel::<()>();
            let kept = tokio::spawn({
                let terminals = f.terminals.clone();
                let terminal = f.terminal_of(id);
                async move {
                    terminals
                        .keep_file(terminal, move |folder| async move {
                            entered.send(()).unwrap();
                            held.await.unwrap();
                            Ok(folder)
                        })
                        .await
                }
            });
            keeping.await.unwrap();

            let mut end = Box::pin(f.sessions.end_factory(w));
            let mut raised = false;
            for _ in 0..2000 {
                let polled =
                    std::future::poll_fn(|cx| std::task::Poll::Ready(end.as_mut().poll(cx))).await;
                assert!(
                    polled.is_pending(),
                    "end_factory ended while its close was held"
                );
                if live.ending_on_purpose.load(Ordering::SeqCst) > 0 {
                    raised = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            assert!(raised, "end_factory never raised the count");
            drop(end);
            assert_eq!(live.ending_on_purpose.load(Ordering::SeqCst), 1);
            release.send(()).unwrap();
            kept.await.unwrap().unwrap().unwrap();

            assert_eq!(ended(&f, id).await, Some(SessionState::Finished));
            until("the count to fall back", || {
                live.ending_on_purpose.load(Ordering::SeqCst) == 0
            })
            .await;
        }

        #[tokio::test]
        async fn end_factory_ends_on_purpose_only_the_sessions_of_its_workspace() {
            let f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let (w1, w2) = (WorkspaceId::random(), WorkspaceId::random());
            let mine = f.start_factory(w1, project).await;
            let other = f.start_factory(w2, project).await;

            f.sessions.end_factory(w1).await.unwrap();
            f.terminals.close(f.terminal_of(other)).await.unwrap();

            assert_eq!(ended(&f, mine).await, Some(SessionState::Finished));
            assert_eq!(ended(&f, other).await, Some(SessionState::Failed));
        }
    }

    mod sandbox {
        use super::*;
        use crate::sandbox::{SANDBOX_REASON, SandboxCheck};

        fn script(path: &Path, text: &str) -> PathBuf {
            std::fs::write(path, format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.to_path_buf()
        }

        fn sandboxed(f: &Fx, bwrap: &str) -> Sessions {
            let check = SandboxCheck {
                bwrap: script(&f.data.path().join("bwrap"), bwrap),
                socat: script(&f.data.path().join("socat"), "exit 0"),
            };
            f.again_checking(Some(check))
        }

        fn gate(project: ProjectId) -> GateStart {
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        fn refused_for_the_sandbox(error: &SessionError) {
            assert!(matches!(error, SessionError::Sandbox(_)), "{error:?}");
            assert!(error.to_string().starts_with(SANDBOX_REASON), "{error}");
        }

        #[tokio::test]
        async fn a_build_start_is_refused_with_the_reason_and_leaves_nothing() {
            let f = Fx::new("- wait_input\n").await;
            let sessions = sandboxed(&f, "echo no namespaces >&2; exit 1");
            let project = ProjectId::random();
            let error = sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(project),
                    f.line(),
                )
                .await
                .unwrap_err();
            refused_for_the_sandbox(&error);
            assert!(error.to_string().contains("no namespaces"), "{error}");
            f.assert_nothing_left(&sessions, project);
        }

        #[tokio::test]
        async fn a_resumed_build_start_is_refused_with_the_reason_and_leaves_nothing() {
            let f = Fx::new("- wait_input\n").await;
            let sessions = sandboxed(&f, "exit 1");
            let project = ProjectId::random();
            let resume = crate::sessions::Resume {
                workspace: WorkspaceId::random(),
                model: MODEL.into(),
                from: SessionId::random(),
                name: None,
                folder: None,
                conversation: "conv-a".into(),
                transcript: None,
                account: None,
                provider: foundry_proto::factory::Provider::Claude,
            };
            let error = sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume,
                    f.start_for(project),
                    f.line(),
                    None,
                )
                .await
                .unwrap_err();
            refused_for_the_sandbox(&error);
            f.assert_nothing_left(&sessions, project);
        }

        #[tokio::test]
        async fn a_gate_session_start_is_refused_with_the_reason_and_leaves_nothing() {
            let f = Fx::new("- wait_input\n").await;
            let sessions = sandboxed(&f, "exit 1");
            let project = ProjectId::random();
            let error = sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap_err();
            refused_for_the_sandbox(&error);
            f.assert_nothing_left(&sessions, project);
        }

        #[tokio::test]
        async fn a_review_a_council_seat_an_arbiter_a_director_and_a_release_manager_start_without_it()
         {
            let f = Fx::new("- wait_input\n").await;
            let sessions = sandboxed(&f, "exit 1");
            let project = ProjectId::random();
            let arbiter = || ArbiterStart {
                project,
                effort: EFFORT.into(),
            };
            sessions
                .start_review_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
            sessions
                .start_council_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    CouncilStart {
                        provider: Provider::Claude,
                        project,
                        lens: foundry_proto::settings::CouncilLens::Correctness,
                        label: "correctness".into(),
                        model: "opus".into(),
                        effort: EFFORT.into(),
                    },
                    f.line(),
                )
                .await
                .unwrap();
            sessions
                .start_arbiter_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    arbiter(),
                    f.line(),
                )
                .await
                .unwrap();
            sessions
                .start_director_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    arbiter(),
                    f.line(),
                )
                .await
                .unwrap();
            sessions
                .start_release_manager_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    arbiter(),
                    f.line(),
                )
                .await
                .unwrap();
        }

        #[tokio::test]
        async fn a_build_and_a_gate_session_start_where_the_check_passes() {
            let f = Fx::new("- wait_input\n").await;
            let sessions = sandboxed(&f, "exit 0");
            let project = ProjectId::random();
            sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(project),
                    f.line(),
                )
                .await
                .unwrap();
            sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
        }
    }

    mod credential_links {
        use std::os::unix::fs::symlink;

        use super::*;
        use crate::sandbox::{CREDENTIALS_REASON, SANDBOX_REASON, SandboxCheck};

        fn linked(f: &Fx) -> PathBuf {
            let home = f.git_home.path();
            std::fs::create_dir_all(home.join(".aws")).unwrap();
            std::fs::create_dir_all(home.join("dotfiles")).unwrap();
            std::fs::write(home.join("dotfiles/hidden-name"), "made-up").unwrap();
            let link = home.join(".aws/credentials");
            symlink(home.join("dotfiles/hidden-name"), &link).unwrap();
            link
        }

        fn gate(project: ProjectId) -> GateStart {
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        fn refused_for_the_link(error: &SessionError) {
            assert!(matches!(error, SessionError::Sandbox(_)), "{error:?}");
            assert_eq!(
                error.to_string(),
                format!(
                    "{CREDENTIALS_REASON}: the link ~/.aws/credentials leads out to a place the sandbox does not close"
                )
            );
        }

        #[tokio::test]
        async fn a_build_start_is_refused_for_a_link_made_after_the_last_start_until_it_is_gone() {
            let f = Fx::new("- wait_input\n").await;
            let start = |project| {
                f.sessions.start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(project),
                    f.line(),
                )
            };
            start(ProjectId::random()).await.unwrap();

            let link = linked(&f);
            let project = ProjectId::random();
            refused_for_the_link(&start(project).await.unwrap_err());
            assert_eq!(f.session_records(), 1);
            assert_eq!(crate::sessions::lock(&f.sessions.inner.live).len(), 1);
            assert!(f.sessions.factory_sessions(project).is_empty());

            std::fs::remove_file(link).unwrap();
            start(project).await.unwrap();
        }

        #[tokio::test]
        async fn a_resumed_build_start_is_refused_and_leaves_nothing() {
            let f = Fx::new("- wait_input\n").await;
            linked(&f);
            let project = ProjectId::random();
            let resume = crate::sessions::Resume {
                workspace: WorkspaceId::random(),
                model: MODEL.into(),
                from: SessionId::random(),
                name: None,
                folder: None,
                conversation: "conv-a".into(),
                transcript: None,
                account: None,
                provider: foundry_proto::factory::Provider::Claude,
            };
            let error = f
                .sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume,
                    f.start_for(project),
                    f.line(),
                    None,
                )
                .await
                .unwrap_err();
            refused_for_the_link(&error);
            f.assert_nothing_left(&f.sessions, project);
        }

        #[tokio::test]
        async fn a_gate_session_start_is_refused_and_leaves_nothing() {
            let f = Fx::new("- wait_input\n").await;
            linked(&f);
            let project = ProjectId::random();
            let error = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap_err();
            refused_for_the_link(&error);
            f.assert_nothing_left(&f.sessions, project);
        }

        #[tokio::test]
        async fn a_sandbox_that_cannot_start_is_the_reason_before_a_link() {
            let f = Fx::new("- wait_input\n").await;
            linked(&f);
            let missing = f.data.path().join("missing");
            let sessions = f.again_checking(Some(SandboxCheck {
                bwrap: missing.clone(),
                socat: missing,
            }));
            let error = sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(ProjectId::random()),
                    f.line(),
                )
                .await
                .unwrap_err();
            assert!(error.to_string().starts_with(SANDBOX_REASON), "{error}");
        }

        #[tokio::test]
        async fn a_review_a_council_seat_an_arbiter_and_a_director_start_beside_a_link() {
            let f = Fx::new("- wait_input\n").await;
            linked(&f);
            let project = ProjectId::random();
            let arbiter = || ArbiterStart {
                project,
                effort: EFFORT.into(),
            };
            let (at, line) = (f.worktree.path(), || f.line());
            f.sessions
                .start_review_session(WorkspaceId::random(), at, gate(project), line())
                .await
                .unwrap();
            f.sessions
                .start_council_session(
                    WorkspaceId::random(),
                    at,
                    CouncilStart {
                        provider: Provider::Claude,
                        project,
                        lens: foundry_proto::settings::CouncilLens::Correctness,
                        label: "correctness".into(),
                        model: "opus".into(),
                        effort: EFFORT.into(),
                    },
                    line(),
                )
                .await
                .unwrap();
            f.sessions
                .start_arbiter_session(WorkspaceId::random(), at, arbiter(), line())
                .await
                .unwrap();
            f.sessions
                .start_director_session(WorkspaceId::random(), at, arbiter(), line())
                .await
                .unwrap();
        }
    }

    mod gate_session {
        use super::*;

        const GATE_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- wait_input
";

        fn gate(project: ProjectId) -> GateStart {
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        #[tokio::test]
        async fn a_gate_start_with_a_netrc_entry_for_github_com_is_refused_and_leaves_nothing() {
            let logged = Logged::everywhere();
            let f = Fx::new(GATE_SCRIPT).await;
            let project = ProjectId::random();
            std::fs::write(
                f.git_home.path().join(".netrc"),
                format!("machine github.com login x password {SECRET}\n"),
            )
            .unwrap();

            let error = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap_err();

            assert!(matches!(error, SessionError::GitSetup(_)), "{error}");
            let said = format!("{error} {error:?}");
            assert!(said.contains(".netrc"), "{said}");
            assert!(!said.contains(SECRET), "{said}");
            assert!(!logged.text().contains(SECRET));
            f.assert_nothing_left(&f.sessions, project);
            assert!(
                crate::sessions::lock(&f.sessions.inner.factory)
                    .gate
                    .is_empty()
            );
        }

        #[tokio::test]
        async fn a_gate_start_has_blank_github_tokens_and_still_has_the_model_access() {
            let f = Fx::new(GATE_SCRIPT).await;
            let project = ProjectId::random();

            let id = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();

            let seen = f
                .shown(id, |t| value(t, "ANTHROPIC_BASE_URL=").is_some())
                .await;
            assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
            assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
            assert!(!seen.contains(TOKEN), "{seen}");
            assert!(
                seen.contains(&format!("ANTHROPIC_AUTH_TOKEN={}", f.key)),
                "{seen}"
            );
            assert!(seen.contains("ANTHROPIC_BASE_URL=http"), "{seen}");
            assert_eq!(f.sessions.is_factory(id), Some(project));
        }

        #[tokio::test]
        async fn a_review_session_has_only_the_read_tool_and_no_project_settings_and_a_gate_session_keeps_them()
         {
            let f = Fx::new(GATE_SCRIPT).await;
            let project = ProjectId::random();
            let review = f
                .sessions
                .start_review_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
            let gated = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
            for (id, sources, tools) in [(review, "", Some("Read")), (gated, "project,local", None)]
            {
                let seen = f
                    .shown(id, |t| value(t, "ANTHROPIC_BASE_URL=").is_some())
                    .await;
                let args = args(&seen);
                let at = |flag: &str| args.iter().position(|a| a == flag);
                assert_eq!(
                    at("--setting-sources").map(|i| args[i + 1].as_str()),
                    Some(sources),
                    "{args:?}"
                );
                assert_eq!(
                    at("--tools").map(|i| args[i + 1].as_str()),
                    tools,
                    "{args:?}"
                );
                assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
                assert!(f.sessions.is_gate_session(id));
            }
        }

        #[tokio::test]
        async fn the_gate_mark_is_written_with_the_other_session_files_before_any_launch() {
            let f = Fx::new("- wait_input\n").await;
            let dir = tempfile::tempdir().unwrap();
            let (gated, logged) = (dir.path().join("gated"), dir.path().join("logged"));

            for (folder, gate) in [(&gated, true), (&logged, false)] {
                write_files(
                    folder,
                    Mark {
                        owner: MarkOwner::Project(ProjectId::random()),
                        kind: Some(MarkKind::Gate),
                    },
                    WorkspaceId::random(),
                    None,
                    &f.sessions.inner.hider(),
                    gate,
                )
                .unwrap();
            }

            assert!(gated.join(GATE).is_file() && gated.join(MARK).is_file());
            assert!(!logged.join(GATE).exists() && logged.join(MARK).is_file());
        }

        #[tokio::test]
        async fn a_gate_session_is_a_gate_session_and_a_login_session_is_not() {
            let f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let gated = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
            let logged = f.start_factory(WorkspaceId::random(), project).await;

            assert!(f.sessions.is_gate_session(gated));
            assert!(!f.sessions.is_gate_session(logged));
            assert!(!f.sessions.is_gate_session(SessionId::random()));
            assert!(f.mark_file(gated).with_file_name("gate").is_file());
            assert!(!f.mark_file(logged).with_file_name("gate").exists());
        }

        #[tokio::test]
        async fn the_gate_kind_is_still_known_after_adopt_and_a_login_session_stays_a_login_one() {
            let mut f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let gated = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
            let logged = f.start_factory(WorkspaceId::random(), project).await;

            let again = f.again(true);
            drop(std::mem::replace(&mut f.sessions, again));
            f.sessions.adopt().await;

            assert!(f.sessions.is_gate_session(gated));
            assert!(!f.sessions.is_gate_session(logged));
            assert_eq!(f.sessions.is_factory(gated), Some(project));
        }

        #[test]
        fn forgetting_a_session_drops_its_gate_kind() {
            let mut state = FactoryState::default();
            let id = SessionId::random();
            state.marks.insert(
                id,
                Mark {
                    owner: MarkOwner::Project(ProjectId::random()),
                    kind: Some(MarkKind::Gate),
                },
            );
            state.gate.insert(id);

            state.forget(id);

            assert!(!state.gate.contains(&id));
        }
    }

    mod arbiter {
        use super::*;

        const ARBITER_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";
        const ARBITER_LINE: &str = "Rule on f1 and f3 as the body file says.";

        fn arbiter(project: ProjectId) -> ArbiterStart {
            ArbiterStart {
                project,
                effort: EFFORT.into(),
            }
        }

        fn review(project: ProjectId) -> GateStart {
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        fn flag(args: &[String], name: &str) -> Option<String> {
            args.iter()
                .position(|a| a == name)
                .map(|i| args[i + 1].clone())
        }

        #[tokio::test]
        async fn an_arbiter_starts_on_fable_with_read_grep_and_glob_no_settings_and_model_access_only()
         {
            let f = Fx::new(ARBITER_SCRIPT).await;
            let project = ProjectId::random();

            let id = f
                .sessions
                .start_arbiter_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    arbiter(project),
                    Fx::message(ARBITER_LINE),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let args = args(&seen);
            assert_eq!(flag(&args, "--model").as_deref(), Some("fable"), "{args:?}");
            assert_eq!(
                flag(&args, "--tools").as_deref(),
                Some("Read,Grep,Glob"),
                "{args:?}"
            );
            assert_eq!(
                flag(&args, "--setting-sources").as_deref(),
                Some(""),
                "{args:?}"
            );
            assert_eq!(flag(&args, "--effort").as_deref(), Some(EFFORT), "{args:?}");
            assert!(!args.iter().any(|a| a == "--add-dir"), "{args:?}");
            assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
            assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
            assert!(!seen.contains(TOKEN), "{seen}");
            assert!(
                seen.contains(&format!("ANTHROPIC_AUTH_TOKEN={}", f.key)),
                "{seen}"
            );
            assert!(seen.contains("ANTHROPIC_BASE_URL=http"), "{seen}");
            let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
            assert_eq!(typed, ARBITER_LINE);
            assert_eq!(f.sessions.is_factory(id), Some(project));
            assert!(f.sessions.is_gate_session(id));
        }

        #[test]
        fn only_the_release_manager_reads_on_opus() {
            assert_eq!(reader_model(MarkKind::ReleaseManager), "opus");
            assert_eq!(reader_model(MarkKind::Ruling), "fable");
            assert_eq!(reader_model(MarkKind::Draft), "fable");
        }

        #[tokio::test]
        async fn a_release_manager_starts_on_opus_read_only_with_no_settings_and_no_github_token() {
            let f = Fx::new(ARBITER_SCRIPT).await;
            let project = ProjectId::random();

            let id = f
                .sessions
                .start_release_manager_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    arbiter(project),
                    Fx::message("Order what waits."),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let args = args(&seen);
            for (name, given) in [
                ("--model", "opus"),
                ("--tools", "Read,Grep,Glob"),
                ("--setting-sources", ""),
                ("--effort", EFFORT),
            ] {
                assert_eq!(flag(&args, name).as_deref(), Some(given), "{args:?}");
            }
            for absent in ["--add-dir", "--plugin-dir", "--append-system-prompt"] {
                assert!(!args.iter().any(|a| a == absent), "{args:?}");
            }
            assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
            assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
            assert!(!seen.contains(TOKEN), "{seen}");
            let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
            assert_eq!(typed, "Order what waits.");
            assert_eq!(f.sessions.is_factory(id), Some(project));
            assert!(f.sessions.is_gate_session(id));
        }

        #[tokio::test]
        async fn an_arbiter_on_a_machine_with_no_gateway_uses_its_own_login_and_holds_no_github_token()
         {
            let mut f = Fx::new(ARBITER_SCRIPT).await;
            f.config.claude = [
                "sh".to_owned(),
                "-c".to_owned(),
                "case \"$*\" in *\"auth status --json\") printf '{\"loggedIn\": true}'; exit 0 ;; esac\nexec \"$@\"".to_owned(),
                "sh".to_owned(),
            ]
            .into_iter()
            .chain(f.config.claude.clone())
            .collect();
            f.config.gateway_url = None;
            f.restart().await;

            let id = f
                .sessions
                .start_arbiter_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    arbiter(ProjectId::random()),
                    Fx::message(ARBITER_LINE),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            assert_eq!(flag(&args(&seen), "--model").as_deref(), Some("fable"));
            assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
            assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
            assert!(seen.contains("ANTHROPIC_AUTH_TOKEN unset"), "{seen}");
            assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
            assert!(!seen.contains(TOKEN), "{seen}");
            assert!(!seen.contains(&f.key), "{seen}");
        }

        #[tokio::test]
        async fn a_review_session_beside_an_arbiter_keeps_the_fleet_model_and_the_read_tool() {
            let f = Fx::new(ARBITER_SCRIPT).await;
            let project = ProjectId::random();

            let id = f
                .sessions
                .start_review_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    review(project),
                    f.line(),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let args = args(&seen);
            assert_eq!(flag(&args, "--model").as_deref(), Some(MODEL), "{args:?}");
            assert_eq!(flag(&args, "--tools").as_deref(), Some("Read"), "{args:?}");
        }
    }

    mod director {
        use super::*;

        const DIRECTOR_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";

        fn flag(args: &[String], name: &str) -> Option<String> {
            args.iter()
                .position(|a| a == name)
                .map(|i| args[i + 1].clone())
        }

        #[tokio::test]
        async fn a_director_starts_as_an_arbiter_does_with_its_own_first_message() {
            let f = Fx::new(DIRECTOR_SCRIPT).await;
            let project = ProjectId::random();
            let line = crate::factory::director::first_message();

            let id = f
                .sessions
                .start_director_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    ArbiterStart {
                        project,
                        effort: EFFORT.into(),
                    },
                    Fx::message(&line),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let args = args(&seen);
            assert_eq!(flag(&args, "--model").as_deref(), Some("fable"), "{args:?}");
            assert_eq!(
                flag(&args, "--tools").as_deref(),
                Some("Read,Grep,Glob"),
                "{args:?}"
            );
            assert_eq!(
                flag(&args, "--setting-sources").as_deref(),
                Some(""),
                "{args:?}"
            );
            assert_eq!(flag(&args, "--effort").as_deref(), Some(EFFORT), "{args:?}");
            assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
            assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
            assert!(!seen.contains(TOKEN), "{seen}");
            let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
            assert_eq!(typed, line);
            assert_eq!(f.sessions.is_factory(id), Some(project));
            assert!(f.sessions.is_gate_session(id));
        }
    }

    mod director_thread {
        use super::*;

        const DIRECTOR_HOOKS: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionEnd, reason: clear, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: SessionStart, source: clear, session_id: conv-b, transcript_path: /t/b.jsonl}
- hook: {event: Notification, message: odd, transcript_path: ''}
- hook: {event: Stop, last_assistant_message: done}
- wait_input
";

        fn started(project: ProjectId) -> ArbiterStart {
            ArbiterStart {
                project,
                effort: EFFORT.into(),
            }
        }

        fn gate(project: ProjectId) -> GateStart {
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        fn council(project: ProjectId) -> CouncilStart {
            CouncilStart {
                provider: Provider::Claude,
                project,
                lens: CouncilLens::Intent,
                label: "intent".into(),
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        async fn draft(f: &Fx, project: ProjectId) -> SessionId {
            f.sessions
                .start_director_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    started(project),
                    f.line(),
                )
                .await
                .unwrap()
        }

        async fn ruling(f: &Fx, project: ProjectId) -> SessionId {
            f.sessions
                .start_arbiter_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    started(project),
                    f.line(),
                )
                .await
                .unwrap()
        }

        fn written(f: &Fx, id: SessionId) -> String {
            std::fs::read_to_string(f.mark_file(id)).unwrap()
        }

        fn mark(f: &Fx, id: SessionId, text: &str) {
            let folder = f.sessions_dir().join(id.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(MARK), text).unwrap();
        }

        fn held(f: &Fx, id: SessionId) -> Option<Mark> {
            crate::sessions::lock(&f.sessions.inner.factory)
                .marks
                .get(&id)
                .copied()
        }

        #[test]
        fn a_mark_names_its_owner_and_kind_and_reads_back() {
            let project = ProjectId::random();
            let kinds = [
                (MarkKind::Build, "build"),
                (MarkKind::Gate, "gate"),
                (MarkKind::Review, "review"),
                (MarkKind::Draft, "draft"),
                (MarkKind::Ruling, "ruling"),
                (MarkKind::HandOff, "hand-off"),
                (MarkKind::Conversation, "conversation"),
                (MarkKind::ReleaseManager, "release-manager"),
            ];
            for (kind, word) in kinds {
                for (owner, named) in [
                    (MarkOwner::Project(project), project.to_string()),
                    (MarkOwner::Director, "director".to_owned()),
                ] {
                    let mark = Mark {
                        owner,
                        kind: Some(kind),
                    };
                    let dir = tempfile::tempdir().unwrap();
                    mark.write(dir.path()).unwrap();
                    let text = std::fs::read_to_string(dir.path().join(MARK)).unwrap();
                    assert_eq!(text, format!("{named}\n{word}\n"));
                    assert_eq!(Mark::read(&text), Some(mark));
                }
            }
        }

        #[test]
        fn a_mark_with_only_a_project_or_a_later_kind_reads_as_the_projects_and_junk_as_none() {
            let project = ProjectId::random();
            let plain = Some(Mark {
                owner: MarkOwner::Project(project),
                kind: None,
            });
            for rest in ["", "\n", "\n\n", "\nseance\n"] {
                assert_eq!(Mark::read(&format!("{project}{rest}")), plain, "{rest:?}");
            }
            for junk in ["", "\n", "draft", "not a project\ndraft\n"] {
                assert_eq!(Mark::read(junk), None, "{junk:?}");
            }
        }

        #[tokio::test]
        async fn each_start_writes_the_kind_it_is_and_a_draft_and_a_ruling_differ() {
            let f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let (ws, tree) = (WorkspaceId::random, f.worktree.path());
            let build = f.start_factory(ws(), project).await;
            let gated = f
                .sessions
                .start_gate_session(ws(), tree, gate(project), f.line())
                .await
                .unwrap();
            let review = f
                .sessions
                .start_review_session(ws(), tree, gate(project), f.line())
                .await
                .unwrap();
            let (draft, ruling) = (draft(&f, project).await, ruling(&f, project).await);
            let release = f
                .sessions
                .start_release_manager_session(
                    ws(),
                    tree,
                    ArbiterStart {
                        project,
                        effort: EFFORT.into(),
                    },
                    f.line(),
                )
                .await
                .unwrap();

            for (id, kind, word) in [
                (build, MarkKind::Build, "build"),
                (gated, MarkKind::Gate, "gate"),
                (review, MarkKind::Review, "review"),
                (draft, MarkKind::Draft, "draft"),
                (ruling, MarkKind::Ruling, "ruling"),
                (release, MarkKind::ReleaseManager, "release-manager"),
            ] {
                let mark = Mark {
                    owner: MarkOwner::Project(project),
                    kind: Some(kind),
                };
                assert_eq!(written(&f, id), format!("{project}\n{word}\n"));
                assert_eq!(held(&f, id), Some(mark));
                assert_eq!(f.sessions.is_factory(id), Some(project));
            }
            assert_ne!(written(&f, draft), written(&f, ruling));
        }

        #[tokio::test]
        async fn a_council_seats_mark_names_its_project_and_no_kind() {
            let f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();

            let seat = f
                .sessions
                .start_council_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    council(project),
                    f.line(),
                )
                .await
                .unwrap();

            assert_eq!(written(&f, seat), project.to_string());
            assert_eq!(f.sessions.is_factory(seat), Some(project));
        }

        #[tokio::test]
        async fn after_adopt_an_old_mark_is_its_projects_and_a_new_one_keeps_its_owner_and_kind() {
            let mut f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let drafted = draft(&f, project).await;
            let old = f.start_factory(WorkspaceId::random(), project).await;
            std::fs::write(f.mark_file(old), project.to_string()).unwrap();
            let own = SessionId::random();
            mark(&f, own, "director\nconversation\n");

            f.restart().await;

            assert_eq!(
                held(&f, old),
                Some(Mark {
                    owner: MarkOwner::Project(project),
                    kind: None
                })
            );
            assert_eq!(f.sessions.is_factory(old), Some(project));
            assert_eq!(
                held(&f, drafted),
                Some(Mark {
                    owner: MarkOwner::Project(project),
                    kind: Some(MarkKind::Draft)
                })
            );
            assert_eq!(
                held(&f, own),
                Some(Mark {
                    owner: MarkOwner::Director,
                    kind: Some(MarkKind::Conversation)
                })
            );
            assert_eq!(f.sessions.is_factory(own), None);
            let mut both = [drafted, old];
            both.sort();
            assert_eq!(f.sessions.factory_sessions(project), both);
        }

        #[tokio::test]
        async fn a_draft_and_a_ruling_keep_the_newest_transcript_of_any_hook_past_a_clear() {
            let f = Fx::new(DIRECTOR_HOOKS).await;
            let project = ProjectId::random();
            for id in [draft(&f, project).await, ruling(&f, project).await] {
                f.until_turn(id, 1, 0).await;
                assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/b.jsonl"));
            }
        }

        #[tokio::test]
        async fn a_build_a_gate_and_a_review_session_keep_no_transcript() {
            let f = Fx::new(DIRECTOR_HOOKS).await;
            let project = ProjectId::random();
            let (ws, tree) = (WorkspaceId::random, f.worktree.path());
            let build = f.start_factory(ws(), project).await;
            let gated = f
                .sessions
                .start_gate_session(ws(), tree, gate(project), f.line())
                .await
                .unwrap();
            let review = f
                .sessions
                .start_review_session(ws(), tree, gate(project), f.line())
                .await
                .unwrap();
            for id in [build, gated, review] {
                f.until_turn(id, 1, 0).await;
                assert_eq!(f.sessions.transcript(id), None);
            }
        }

        #[tokio::test]
        async fn a_session_the_director_owns_takes_the_factory_path_with_no_projects_record() {
            let f = Fx::new(
                "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/a.jsonl}
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- hook: {event: Stop, last_assistant_message: the answer}
- wait_input
",
            )
            .await;
            let id = draft(&f, ProjectId::random()).await;
            until("the first hook", || f.sessions.transcript(id).is_some()).await;
            crate::sessions::lock(&f.sessions.inner.factory)
                .marks
                .insert(
                    id,
                    Mark {
                        owner: MarkOwner::Director,
                        kind: Some(MarkKind::Conversation),
                    },
                );

            f.type_keys(id, b"\r".to_vec()).await;
            until("the turn's file", || f.turn_file(id, 1).is_file()).await;
            until("the session to rest", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;

            let turn = f.sessions.turn_text(id, 1).await.unwrap();
            assert_eq!(turn.message, "the answer");
            assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/b.jsonl"));
            assert_eq!(f.turn_of(id), None);
            assert_eq!(f.sessions.all_factory_sessions(), [id]);
        }

        #[tokio::test]
        async fn a_session_the_director_owns_is_swept_though_its_turns_were_never_recorded() {
            let f = Fx::new(&format!(
                "{IDLE}- stop: {{last_assistant_message: \"bye\"}}\n- wait_input\n"
            ))
            .await;
            let project = ProjectId::random();
            let id = draft(&f, project).await;
            let workspace = {
                let mut state = crate::sessions::lock(&f.sessions.inner.factory);
                state.marks.insert(
                    id,
                    Mark {
                        owner: MarkOwner::Director,
                        kind: Some(MarkKind::Conversation),
                    },
                );
                state.workspaces[&id]
            };
            until("the turn's file", || f.turn_file(id, 1).is_file()).await;
            f.sessions.end_factory(workspace).await.unwrap();
            until("the session to end", || {
                matches!(
                    f.state(id),
                    Some(SessionState::Finished | SessionState::Failed)
                )
            })
            .await;
            let behind = f.sessions.inner.tally(id).await.unwrap();
            assert_ne!(behind.want, behind.stored);
            let folder = f.sessions_dir().join(id.to_string());
            assert!(folder.exists());

            f.archive(workspace, project, true);

            until("the folder to go", || !folder.exists()).await;
            assert_eq!(f.turn_of(id), None);
        }

        #[test]
        fn forgetting_a_session_drops_its_transcript() {
            let mut state = FactoryState::default();
            let id = SessionId::random();
            state.transcripts.insert(id, "/t/a.jsonl".to_owned());

            state.forget(id);

            assert!(state.transcripts.is_empty());
        }
    }

    mod thread_start {
        use super::*;

        const SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_env: DISABLE_AUTO_COMPACT
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";
        const READS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: record.md}}
- print: inside-done
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: outside-done
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: refused-again
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: record.md}}
- print: after-restart
- wait_input
"#;
        const TURN: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: Stop, last_assistant_message: the answer}
- wait_input
";
        const LINE: &str = "Read record.md and answer.";
        const ALLOW: &str = r#""permissionDecision":"allow""#;
        const DENY: &str = r#""permissionDecision":"deny""#;

        fn thread(kind: ThreadSessionKind) -> ThreadSessionStart {
            ThreadSessionStart {
                kind,
                effort: EFFORT.into(),
            }
        }

        fn own_folder(f: &Fx) -> PathBuf {
            let folder = f.data.path().join("director/conversation");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("record.md"), "a record").unwrap();
            folder
        }

        async fn start(f: &Fx, workspace: WorkspaceId, kind: ThreadSessionKind) -> SessionId {
            f.sessions
                .start_thread_session(workspace, &own_folder(f), thread(kind), LINE)
                .await
                .unwrap()
        }

        fn flag(args: &[String], name: &str) -> Option<String> {
            args.iter()
                .position(|a| a == name)
                .map(|i| args[i + 1].clone())
        }

        fn held(f: &Fx, id: SessionId) -> Option<Mark> {
            crate::sessions::lock(&f.sessions.inner.factory)
                .marks
                .get(&id)
                .copied()
        }

        #[tokio::test]
        async fn it_starts_read_only_on_the_arbiters_model_with_no_autocompact_and_no_token() {
            let f = Fx::new(SCRIPT).await;

            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let args = args(&seen);
            for (name, wanted) in [
                ("--model", claude::ARBITER_MODEL),
                ("--effort", EFFORT),
                ("--tools", "Read,Grep,Glob"),
                ("--setting-sources", ""),
            ] {
                assert_eq!(flag(&args, name).as_deref(), Some(wanted), "{args:?}");
            }
            for absent in [
                "--autocompact",
                "--add-dir",
                "--plugin-dir",
                "--append-system-prompt",
            ] {
                assert!(!args.iter().any(|a| a == absent), "{absent}: {args:?}");
            }
            for name in ["GH_TOKEN=", "GITHUB_TOKEN="] {
                assert_eq!(value(&seen, name).as_deref(), Some(""), "{seen}");
            }
            assert!(
                value(&seen, "FOUNDRY_GIT_TOKEN=").is_none_or(|v| v.is_empty()),
                "{seen}"
            );
            assert_eq!(
                value(&seen, "DISABLE_AUTO_COMPACT=").as_deref(),
                Some("1"),
                "{seen}"
            );
            assert!(!seen.contains(TOKEN), "{seen}");
            let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
            assert_eq!(typed, LINE);

            let settings: serde_json::Value =
                serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap();
            assert_eq!(settings["autoCompactEnabled"], false, "{settings}");
            assert_eq!(
                settings["hooks"],
                claude::thread_settings_json(
                    &f.sessions_dir().join(format!("{id}.curl")),
                    &seat_refusals(&folder(&f.sessions_dir(), id))
                )["hooks"],
                "{settings}"
            );
        }

        #[tokio::test]
        async fn its_mark_names_the_director_and_its_kind_and_it_is_a_gate_session_of_no_project() {
            let f = Fx::new("- wait_input\n").await;
            for (kind, mark, word) in [
                (
                    ThreadSessionKind::Conversation,
                    MarkKind::Conversation,
                    "conversation",
                ),
                (ThreadSessionKind::HandOff, MarkKind::HandOff, "hand-off"),
            ] {
                let id = start(&f, WorkspaceId::random(), kind).await;

                assert_eq!(
                    std::fs::read_to_string(f.mark_file(id)).unwrap(),
                    format!("director\n{word}\n")
                );
                assert_eq!(
                    held(&f, id),
                    Some(Mark {
                        owner: MarkOwner::Director,
                        kind: Some(mark),
                    })
                );
                assert_eq!(f.sessions.is_factory(id), None);
                assert!(f.sessions.is_gate_session(id));
            }
        }

        #[tokio::test]
        async fn it_starts_where_an_owners_git_setup_refuses_a_projects_session() {
            let f = Fx::new("- wait_input\n").await;
            std::fs::write(
                f.git_home.path().join(".netrc"),
                "machine github.com login someone password x\n",
            )
            .unwrap();
            let refused = f
                .sessions
                .start_director_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    ArbiterStart {
                        project: ProjectId::random(),
                        effort: EFFORT.into(),
                    },
                    Fx::message(LINE),
                )
                .await;
            assert!(refused.is_err(), "{refused:?}");

            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::HandOff).await;

            assert_eq!(f.sessions.all_factory_sessions(), [id]);
        }

        #[tokio::test]
        async fn it_reads_its_own_folder_and_nothing_else_before_and_after_a_restart() {
            let mut f = Fx::new(READS).await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;

            let seen = f.shown(id, |t| t.contains("outside-done")).await;
            let (inside, outside) = seen.split_once("inside-done").unwrap();
            assert!(inside.contains(ALLOW), "{seen}");
            assert!(!inside.contains(DENY), "{seen}");
            assert!(outside.contains("/etc/passwd is outside"), "{seen}");

            f.restart().await;
            f.type_keys(id, b"\n".to_vec()).await;

            let seen = f.shown(id, |t| t.contains("after-restart")).await;
            let (_, later) = seen.split_once("outside-done").unwrap();
            let (refused, read) = later.split_once("refused-again").unwrap();
            assert!(refused.contains("/etc/passwd is outside"), "{seen}");
            assert!(read.contains(ALLOW), "{seen}");
            assert!(!read.contains(DENY), "{seen}");
        }

        #[tokio::test]
        async fn its_session_folder_is_no_second_place_it_may_read() {
            let f = Fx::new(SCRIPT).await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let own = folder(&f.sessions_dir(), id);
            let mark = f.mark_file(id);
            let ask = |path: PathBuf| {
                let inner = f.sessions.inner.clone();
                async move {
                    let live = inner.live(id).unwrap();
                    let call = serde_json::json!({
                        "hook_event_name": "PreToolUse",
                        "tool_name": "Read",
                        "tool_input": {"file_path": path},
                    });
                    let answer = crate::sessions::hooks::answered(
                        inner,
                        live,
                        crate::sessions::state::Hook::PreToolUse,
                        call,
                        Instant::now(),
                    )
                    .await;
                    let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
                        .await
                        .unwrap();
                    String::from_utf8(body.to_vec()).unwrap()
                }
            };

            assert!(own.is_dir());
            assert!(ask(mark).await.contains(DENY));
            assert!(ask(own.join("messages/x.md")).await.contains(DENY));
            let record = f.data.path().join("director/conversation/record.md");
            assert!(ask(record).await.contains(ALLOW));
        }

        #[tokio::test]
        async fn a_skills_inline_command_is_refused_and_it_keeps_no_roots_of_a_project() {
            let f = Fx::new(SCRIPT).await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::HandOff).await;
            f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let inner = f.sessions.inner.clone();
            let live = inner.live(id).unwrap();
            let call = serde_json::json!({
                "hook_event_name": "PreSkillShellCommand",
                "tool_name": "Bash",
                "tool_input": {"command": "git status"},
            });

            let answer = crate::sessions::hooks::answered(
                inner,
                live,
                crate::sessions::state::Hook::PreSkillShellCommand,
                call,
                Instant::now(),
            )
            .await;

            let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
                .await
                .unwrap();
            let said = String::from_utf8(body.to_vec()).unwrap();
            assert!(said.contains(DENY), "{said}");
            let own = folder(&f.sessions_dir(), id);
            assert_eq!(claude::read_reach(&own).unwrap(), None);
        }

        #[tokio::test]
        async fn its_turns_are_files_and_no_record_and_a_projects_session_still_gets_one() {
            let f = Fx::new(TURN).await;
            let project = ProjectId::random();
            let theirs = f
                .sessions
                .start_director_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    ArbiterStart {
                        project,
                        effort: EFFORT.into(),
                    },
                    Fx::message(LINE),
                )
                .await
                .unwrap();
            f.until_turn(theirs, 1, 1).await;

            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            until("the turn's file", || f.turn_file(id, 1).is_file()).await;
            until("the session to rest", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;

            assert_eq!(
                f.sessions.turn_text(id, 1).await.unwrap().message,
                "the answer"
            );
            assert_eq!(f.turn_of(id), None);
            assert_eq!(f.turn_of(theirs).unwrap().project, project);
            assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/a.jsonl"));
        }

        #[tokio::test]
        async fn end_factory_ends_it_by_its_workspace() {
            let f = Fx::new("- wait_input\n").await;
            let workspace = WorkspaceId::random();
            let id = start(&f, workspace, ThreadSessionKind::HandOff).await;
            assert_eq!(
                crate::sessions::lock(&f.sessions.inner.factory).workspaces[&id],
                workspace
            );

            f.sessions.end_factory(workspace).await.unwrap();

            until("the session to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;
            assert_eq!(f.sessions.factory_ends(workspace), 1);
        }

        #[tokio::test]
        async fn a_forgotten_ones_own_folder_goes_once_it_has_ended_and_another_ones_stays() {
            let f = Fx::new("- wait_input\n").await;
            let workspace = WorkspaceId::random();
            let (gone, kept) = (
                start(&f, workspace, ThreadSessionKind::Conversation).await,
                start(&f, workspace, ThreadSessionKind::Conversation).await,
            );
            let own = |id: SessionId| f.sessions_dir().join(id.to_string());

            f.sessions.end_thread_session(gone).await.unwrap();

            until("the folder to go", || !own(gone).exists()).await;
            assert!(own(kept).is_dir());
            assert!(f.state(kept).is_some_and(|state| !state.is_ended()));
        }

        #[tokio::test]
        async fn the_end_of_a_workspace_forgets_its_sessions_and_leaves_another_workspaces() {
            let f = Fx::new("- wait_input\n").await;
            let (ending, other) = (WorkspaceId::random(), WorkspaceId::random());
            let gone = [
                start(&f, ending, ThreadSessionKind::HandOff).await,
                start(&f, ending, ThreadSessionKind::HandOff).await,
            ];
            let kept = start(&f, other, ThreadSessionKind::HandOff).await;
            let own = |id: SessionId| f.sessions_dir().join(id.to_string());

            f.sessions.end_threads_in(ending).await.unwrap();

            until("both folders to go", || {
                gone.iter().all(|id| !own(*id).exists())
            })
            .await;
            assert!(own(kept).is_dir());
            assert!(f.state(kept).is_some_and(|state| !state.is_ended()));
        }

        #[tokio::test]
        async fn one_ended_again_after_its_folder_went_brings_no_folder_back() {
            let f = Fx::new("- wait_input\n").await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            let own = folder(&f.sessions_dir(), id);
            let forgotten = || {
                let state = crate::sessions::lock(&f.sessions.inner.factory);
                !state.workspaces.contains_key(&id) && !state.done_with.contains(&id)
            };
            f.sessions.end_thread_session(id).await.unwrap();
            until("the session to be swept", || !own.exists() && forgotten()).await;
            assert!(f.sessions.holds_thread(id).await.unwrap());

            f.sessions.end_thread_session(id).await.unwrap();

            assert!(!own.exists());
            assert!(forgotten());
        }

        #[tokio::test]
        async fn nothing_is_kept_for_one_whose_folder_is_gone() {
            let f = Fx::new("- wait_input\n").await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            f.sessions.end_factory_session(id).await.unwrap();
            until("the session to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;
            let own = folder(&f.sessions_dir(), id);
            std::fs::remove_dir_all(&own).unwrap();

            f.sessions.inner.keep_transcript(id, "/t/late.jsonl").await;
            assert!(!own.exists());

            f.sessions.end_thread_session(id).await.unwrap();
            assert!(!own.exists());
        }

        #[tokio::test]
        async fn one_forgotten_before_a_restart_is_still_forgotten_after_it() {
            let mut f = Fx::new("- wait_input\n").await;
            let (alone, together) = (WorkspaceId::random(), WorkspaceId::random());
            let by_itself = start(&f, alone, ThreadSessionKind::Conversation).await;
            let by_workspace = start(&f, together, ThreadSessionKind::HandOff).await;
            f.sessions.end_thread_session(by_itself).await.unwrap();
            f.sessions.end_threads_in(together).await.unwrap();
            crate::sessions::lock(&f.sessions.inner.factory)
                .done_with
                .clear();

            f.restart().await;

            until("both folders to go", || {
                [by_itself, by_workspace]
                    .iter()
                    .all(|id| !folder(&f.sessions_dir(), *id).exists())
            })
            .await;
        }

        #[tokio::test]
        async fn a_restarted_daemon_still_knows_its_transcript() {
            let mut f = Fx::new(TURN).await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            until("the session to rest", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;
            assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/a.jsonl"));

            f.restart().await;

            assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/a.jsonl"));
        }

        const OPENED: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/-x-director-conversation/a.jsonl}
- wait_input
";
        const CLEARED: &str = "
- hook: {event: SessionStart, session_id: conv-a, transcript_path: /t/-x-director-conversation/a.jsonl}
- hook: {event: SessionStart, source: clear, session_id: conv-b, transcript_path: /t/-x-director-conversation/b.jsonl}
- wait_input
";

        #[tokio::test]
        async fn its_record_names_the_newest_transcript_and_nothing_a_person_could_resume() {
            for (script, newest) in [
                (OPENED, "/t/-x-director-conversation/a.jsonl"),
                (CLEARED, "/t/-x-director-conversation/b.jsonl"),
            ] {
                for kind in [ThreadSessionKind::Conversation, ThreadSessionKind::HandOff] {
                    let f = Fx::new(script).await;
                    let id = start(&f, WorkspaceId::random(), kind).await;
                    let record = || f.store.lock().unwrap().session(id).unwrap().unwrap().body;

                    until("the newest transcript", || {
                        record().transcript.as_deref() == Some(newest)
                    })
                    .await;

                    let kept = record();
                    assert!(kept.director_thread, "{kind:?}");
                    assert_eq!((kept.conversation, kept.folder), (None, None), "{kind:?}");
                }
            }
        }

        #[tokio::test]
        async fn the_page_finds_a_started_conversation_by_its_record() {
            use crate::factory::director_thread::conversation::running;
            let f = Fx::new(OPENED).await;

            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;

            until("the conversation to be found", || {
                let found = running(&f.store.lock().unwrap(), &[]).unwrap();
                found.is_some_and(|record| record.body.id == id)
            })
            .await;
        }

        #[tokio::test]
        async fn a_newer_transcript_is_the_one_a_restart_finds() {
            let mut f = Fx::new(TURN).await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            until("the turn's file", || f.turn_file(id, 1).is_file()).await;
            f.sessions.inner.keep_transcript(id, "/t/b.jsonl").await;

            f.restart().await;

            assert_eq!(f.sessions.transcript(id).as_deref(), Some("/t/b.jsonl"));
        }

        #[tokio::test]
        async fn only_a_session_with_no_project_says_so_in_its_record() {
            let f = Fx::new(TURN).await;
            let ours = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            let theirs = f
                .sessions
                .start_director_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    ArbiterStart {
                        project: ProjectId::random(),
                        effort: EFFORT.into(),
                    },
                    Fx::message(LINE),
                )
                .await
                .unwrap();
            until("both to rest", || {
                [ours, theirs]
                    .iter()
                    .all(|id| f.state(*id) == Some(SessionState::Idle))
            })
            .await;

            let says_so = |id| {
                let kept = f.store.lock().unwrap().session(id).unwrap();
                kept.unwrap().body.director_thread
            };
            assert!(says_so(ours));
            assert!(!says_so(theirs));
        }

        async fn look(f: &Fx, id: SessionId) -> ThreadLook {
            f.sessions.thread_look(id).await.unwrap().unwrap()
        }

        #[tokio::test]
        async fn a_running_turn_is_working_and_a_finished_one_rests_with_its_number_and_text() {
            let f = Fx::new(
                "- hook: {event: SessionStart}\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - wait_input\n\
                 - hook: {event: Stop, last_assistant_message: the answer}\n\
                 - wait_input\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - wait_input\n",
            )
            .await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            until("the turn to run", || {
                f.state(id) == Some(SessionState::Working)
            })
            .await;
            assert_eq!(
                look(&f, id).await,
                ThreadLook {
                    standing: ThreadStanding::Working,
                    turn: 0,
                    text: None,
                }
            );

            f.type_keys(id, b"\n".to_vec()).await;
            until("the session to rest", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;
            assert_eq!(
                look(&f, id).await,
                ThreadLook {
                    standing: ThreadStanding::Rest,
                    turn: 1,
                    text: Some("the answer".into()),
                }
            );

            f.type_keys(id, b"\n".to_vec()).await;
            until("the next turn to run", || {
                f.state(id) == Some(SessionState::Working)
            })
            .await;
            assert_eq!(
                look(&f, id).await,
                ThreadLook {
                    standing: ThreadStanding::Working,
                    turn: 1,
                    text: Some("the answer".into()),
                }
            );
        }

        #[tokio::test]
        async fn a_live_sessions_last_turn_that_cannot_be_read_is_an_error_and_it_can_still_end() {
            let f = Fx::new(TURN).await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while look(&f, id).await.turn == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            std::fs::remove_file(f.turn_file(id, 1)).unwrap();

            assert!(f.sessions.thread_look(id).await.is_err());
            assert!(f.sessions.holds_thread(id).await.unwrap());
        }

        #[tokio::test]
        async fn a_session_that_waits_for_its_first_turn_is_working() {
            let f = Fx::new("- hook: {event: SessionStart}\n- wait_input\n").await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;
            assert_eq!(look(&f, id).await.standing, ThreadStanding::Working);
        }

        #[tokio::test]
        async fn a_turn_that_failed_is_ended_with_its_error() {
            let f = Fx::new(
                "- hook: {event: SessionStart}\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - hook: {event: StopFailure, last_assistant_message: \"API Error: Request rejected (429)\", error: rate_limit}\n\
                 - wait_input\n",
            )
            .await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::Conversation).await;
            let deadline = Instant::now() + WAIT;
            let mut seen = look(&f, id).await;
            while seen.standing == ThreadStanding::Working && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
                seen = look(&f, id).await;
            }
            let ThreadStanding::Ended(reason) = &seen.standing else {
                panic!("{seen:?}");
            };
            assert!(reason.contains("rate_limit"), "{reason}");
            assert_eq!(seen.turn, 1);
        }

        #[tokio::test]
        async fn a_session_that_exited_is_ended_and_stays_so_once_it_is_forgotten() {
            let f = Fx::new(
                "- hook: {event: SessionStart}\n\
                 - hook: {event: UserPromptSubmit}\n\
                 - hook: {event: Stop, last_assistant_message: the answer}\n\
                 - exit: 0\n",
            )
            .await;
            let id = start(&f, WorkspaceId::random(), ThreadSessionKind::HandOff).await;
            until("the session to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;
            assert_eq!(
                look(&f, id).await,
                ThreadLook {
                    standing: ThreadStanding::Ended("the session ended".into()),
                    turn: 1,
                    text: Some("the answer".into()),
                }
            );

            f.sessions.end_thread_session(id).await.unwrap();
            until("the session's folder to go", || {
                !f.sessions_dir().join(id.to_string()).exists()
            })
            .await;
            until("the session to be forgotten", || {
                !crate::sessions::lock(&f.sessions.inner.factory)
                    .workspaces
                    .contains_key(&id)
            })
            .await;
            let after = look(&f, id).await;
            assert_eq!(
                after.standing,
                ThreadStanding::Ended("the session ended".into())
            );
            assert_eq!(after.text, None);
        }

        #[tokio::test]
        async fn a_session_of_a_project_is_never_looked_at_as_one_with_no_project() {
            let f = Fx::new(TURN).await;
            let theirs = f
                .sessions
                .start_director_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    ArbiterStart {
                        project: ProjectId::random(),
                        effort: EFFORT.into(),
                    },
                    Fx::message(LINE),
                )
                .await
                .unwrap();
            assert_eq!(f.sessions.thread_look(theirs).await.unwrap(), None);
            let ended = SessionId::random();
            assert_eq!(
                f.sessions.thread_look(ended).await.unwrap(),
                Some(ThreadLook {
                    standing: ThreadStanding::Ended("the session is not here".into()),
                    turn: 0,
                    text: None,
                })
            );
        }
    }

    mod agent_credit {
        use super::*;

        fn credit_once(f: &Fx, id: SessionId) {
            let text = std::fs::read_to_string(f.settings_file(id)).unwrap();
            assert_eq!(text.matches("\"attribution\"").count(), 1, "{text}");
            let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                settings["attribution"],
                serde_json::json!({"commit": "", "pr": "", "sessionUrl": false}),
                "{settings}"
            );
        }

        #[tokio::test]
        async fn a_manual_start_writes_settings_that_credit_no_agent_once() {
            let f = Fx::new("- wait_input\n").await;

            let id = f
                .sessions
                .start(WorkspaceId::random(), f.worktree.path(), MODEL)
                .await
                .unwrap();

            credit_once(&f, id);
        }

        #[tokio::test]
        async fn a_scheduled_start_writes_settings_that_credit_no_agent_once() {
            let f = Fx::new("- wait_input\n").await;

            let id = f
                .sessions
                .start_with(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    MODEL,
                    Some("update the dependencies"),
                )
                .await
                .unwrap();

            credit_once(&f, id);
        }

        #[tokio::test]
        async fn a_factory_start_writes_settings_that_credit_no_agent_once() {
            let f = Fx::new("- wait_input\n").await;

            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            credit_once(&f, id);
        }
    }

    mod settled_sessions {
        use super::*;

        fn bodies(f: &Fx, id: SessionId) -> Vec<Session> {
            let store = f.store.lock().unwrap();
            store
                .since(f.me, 0)
                .unwrap()
                .into_iter()
                .filter_map(|record| match record {
                    AnyRecord::Session(r) if r.body.id == id => Some(r.body),
                    _ => None,
                })
                .collect()
        }

        fn kept(f: &Fx, id: SessionId) -> Session {
            f.store.lock().unwrap().session(id).unwrap().unwrap().body
        }

        fn run() -> RunId {
            RunId::new("acme/widgets", 2056, 1).unwrap()
        }

        async fn start_build(f: &Fx) -> SessionId {
            f.sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    FactoryStart {
                        run: Some(run()),
                        ..f.start_for(ProjectId::random())
                    },
                    f.line(),
                )
                .await
                .unwrap()
        }

        fn worktree(f: &Fx) -> String {
            f.worktree.path().to_string_lossy().into_owned()
        }

        #[tokio::test]
        async fn a_factory_session_with_no_run_records_no_folder_and_no_conversation() {
            let f = Fx::new(
                "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- exit: 0
",
            )
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            until("the session to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;

            let bodies = bodies(&f, id);
            assert!(!bodies.is_empty());
            for body in bodies {
                assert_eq!(
                    (body.folder, body.conversation, body.transcript, body.run),
                    (None, None, None, None)
                );
            }
        }

        #[tokio::test]
        async fn a_build_sessions_first_record_names_its_run_and_its_worktree() {
            let f = Fx::new("- wait_input\n").await;

            let id = start_build(&f).await;

            let first = bodies(&f, id).into_iter().next().unwrap();
            assert_eq!(
                (first.run, first.folder, first.conversation),
                (Some(run()), Some(worktree(&f)), None)
            );
        }

        #[tokio::test]
        async fn a_build_session_records_its_newest_conversation_and_keeps_it_past_exit_and_a_restart()
         {
            let mut f = Fx::new(
                "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- hook: {event: UserPromptSubmit, session_id: '', transcript_path: /t/c.jsonl}
- hook: {event: UserPromptSubmit, session_id: '-x', transcript_path: /t/d.jsonl}
- exit: 0
",
            )
            .await;
            let id = start_build(&f).await;

            until("the session to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;

            let ended = kept(&f, id);
            assert_eq!(
                (
                    ended.conversation.as_deref(),
                    ended.transcript.as_deref(),
                    ended.folder.clone(),
                    ended.run.clone()
                ),
                (
                    Some("conv-b"),
                    Some("/t/b.jsonl"),
                    Some(worktree(&f)),
                    Some(run())
                )
            );

            f.restart().await;

            let after = kept(&f, id);
            assert_eq!(
                (
                    after.conversation,
                    after.transcript,
                    after.folder,
                    after.run
                ),
                (
                    Some("conv-b".to_owned()),
                    Some("/t/b.jsonl".to_owned()),
                    Some(worktree(&f)),
                    Some(run())
                )
            );
        }

        #[tokio::test]
        async fn a_build_sessions_prompt_is_written_when_its_state_stays_and_keeps_its_since() {
            let f = Fx::new(
                "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- wait_input
",
            )
            .await;
            let id = start_build(&f).await;
            f.shown(id, |text| text.contains("SAW-A")).await;
            until("the first prompt's conversation", || {
                kept(&f, id).conversation.as_deref() == Some("conv-a")
            })
            .await;
            let a = kept(&f, id);

            f.terminals
                .input(f.terminal_of(id), bytes::Bytes::from_static(b"\n"))
                .await
                .unwrap();
            until("the second prompt's conversation", || {
                kept(&f, id).conversation.as_deref() == Some("conv-b")
            })
            .await;

            let b = kept(&f, id);
            assert_eq!(
                (b.state, b.since, b.transcript.as_deref()),
                (a.state, a.since, Some("/t/b.jsonl"))
            );
        }

        #[tokio::test]
        async fn a_build_sessions_prompt_whose_capture_cannot_be_written_at_first_is_written_on_the_next_try_after_one_step()
         {
            let f = Fx::new(
                "
- hook: {event: SessionStart}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-b, transcript_path: /t/b.jsonl}
- wait_input
",
            )
            .await;
            let id = start_build(&f).await;
            f.shown(id, |text| text.contains("SAW-A")).await;
            until("the first prompt's conversation and turn", || {
                kept(&f, id).conversation.as_deref() == Some("conv-a")
                    && f.turn_of(id).is_some_and(|t| t.prompts == 1)
            })
            .await;
            let a = kept(&f, id);
            f.store.lock().unwrap().fail(Op::Apply("session"), 1);

            f.terminals
                .input(f.terminal_of(id), bytes::Bytes::from_static(b"\n"))
                .await
                .unwrap();
            until("the second prompt's conversation and turn", || {
                kept(&f, id).conversation.as_deref() == Some("conv-b")
                    && f.turn_of(id).is_some_and(|t| t.prompts == 2)
            })
            .await;

            assert_eq!(f.store.lock().unwrap().failing(Op::Apply("session")), 0);
            let b = kept(&f, id);
            assert_eq!(
                (b.state, b.since, b.transcript.as_deref()),
                (a.state, a.since, Some("/t/b.jsonl"))
            );
            assert_eq!(f.turn_of(id).unwrap().prompts, 2);
            assert_eq!(f.sessions.inner.tally(id).await.unwrap().want.prompts, 2);
        }

        #[tokio::test]
        async fn a_build_sessions_prompt_that_starts_its_turn_writes_one_record_with_its_state_and_conversation()
         {
            let f = Fx::new(
                "
- hook: {event: SessionStart}
- print: READY
- wait_input
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: /t/a.jsonl}
- print: SAW-A
- wait_input
",
            )
            .await;
            let id = start_build(&f).await;
            f.shown(id, |text| text.contains("READY")).await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;
            let before = f
                .store
                .lock()
                .unwrap()
                .session(id)
                .unwrap()
                .unwrap()
                .version;

            f.terminals
                .input(f.terminal_of(id), bytes::Bytes::from_static(b"\n"))
                .await
                .unwrap();
            f.shown(id, |text| text.contains("SAW-A")).await;
            until("the prompt's conversation", || {
                kept(&f, id).conversation.as_deref() == Some("conv-a")
            })
            .await;

            let after = f.store.lock().unwrap().session(id).unwrap().unwrap();
            assert_eq!(
                (
                    after.version,
                    after.body.state,
                    after.body.transcript.as_deref()
                ),
                (before + 1, SessionState::Working, Some("/t/a.jsonl"))
            );
        }
    }

    mod skills_hub {
        use super::*;

        const SCRIPT: &str = "- print_env: GH_TOKEN\n- wait_input\n";

        fn gate(project: ProjectId) -> GateStart {
            GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        fn arbiter(project: ProjectId) -> ArbiterStart {
            ArbiterStart {
                project,
                effort: EFFORT.into(),
            }
        }

        fn stage_of(f: &Fx) -> PathBuf {
            std::fs::canonicalize(f.data.path())
                .unwrap()
                .join("hub-stage")
        }

        fn settings_of(f: &Fx, id: SessionId) -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
        }

        fn trusted(f: &Fx, path: &Path) -> bool {
            let Ok(bytes) = std::fs::read(&f.config.claude_json) else {
                return false;
            };
            let state: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            state["projects"][path.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true
        }

        fn rules(settings: &serde_json::Value, key: &str) -> Vec<String> {
            settings["permissions"][key]
                .as_array()
                .map(|all| all.iter().map(|r| r.as_str().unwrap().to_owned()).collect())
                .unwrap_or_default()
        }

        fn no_hub_edit_denied(f: &Fx, settings: &serde_json::Value) -> bool {
            let mut foundry = serde_json::json!({});
            claude::deny_foundry(&mut foundry, f.data.path());
            let foundry = rules(&foundry, "deny");
            let denied = rules(settings, "deny");
            !denied.is_empty()
                && denied
                    .iter()
                    .all(|rule| rule.starts_with("Read(") || foundry.contains(rule))
        }

        async fn seen(f: &Fx, id: SessionId) -> Vec<String> {
            args(&f.shown(id, |t| value(t, "GH_TOKEN=").is_some()).await)
        }

        #[tokio::test]
        async fn a_factory_build_and_a_gate_session_get_the_stage_trusted_with_rules_and_a_review_and_an_arbiter_get_none()
         {
            let f = Fx::new(SCRIPT).await;
            let project = ProjectId::random();
            let stage = stage_of(&f);
            let hub = f.git_home.path().join(".claude/skills");
            let built = f.start_factory(WorkspaceId::random(), project).await;
            let gated = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
            for id in [built, gated] {
                let args = seen(&f, id).await;
                let at = args.iter().position(|a| a == "--add-dir").unwrap();
                assert_eq!(args[at + 1], stage.to_string_lossy(), "{args:?}");
                let settings = settings_of(&f, id);
                assert!(
                    rules(&settings, "allow").contains(&format!("Read(/{}/**)", stage.display())),
                    "{settings}"
                );
                assert!(
                    rules(&settings, "deny").contains(&format!("Edit(/{}/**)", hub.display())),
                    "{settings}"
                );
            }
            assert!(
                trusted(&f, &stage),
                "{:?}",
                std::fs::read_to_string(&f.config.claude_json)
            );

            let g = Fx::new(SCRIPT).await;
            let review = g
                .sessions
                .start_review_session(
                    WorkspaceId::random(),
                    g.worktree.path(),
                    gate(project),
                    g.line(),
                )
                .await
                .unwrap();
            let ruled = g
                .sessions
                .start_arbiter_session(
                    WorkspaceId::random(),
                    g.worktree.path(),
                    arbiter(project),
                    g.line(),
                )
                .await
                .unwrap();
            for id in [review, ruled] {
                let args = seen(&g, id).await;
                assert!(!args.iter().any(|a| a == "--add-dir"), "{args:?}");
                let settings = settings_of(&g, id);
                assert!(no_hub_edit_denied(&g, &settings), "{settings}");
                assert!(
                    !rules(&settings, "allow")
                        .iter()
                        .any(|rule| rule.contains("hub-stage") || rule.contains(".claude/skills")),
                    "{settings}"
                );
            }
            assert!(!trusted(&g, &stage_of(&g)));
            assert!(!stage_of(&g).exists());
        }

        #[tokio::test]
        async fn a_factory_build_whose_hub_lost_factory_build_fails_with_the_text_and_starts_nothing()
         {
            let f = Fx::new(SCRIPT).await;
            let project = ProjectId::random();
            std::fs::remove_dir_all(f.git_home.path().join(".claude/skills/factory-build"))
                .unwrap();

            let error = f
                .sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(project),
                    f.line(),
                )
                .await
                .unwrap_err();

            assert_eq!(
                error.to_string(),
                "this machine's skills hub has no factory-build; to install it, run this as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh"
            );
            f.assert_nothing_left(&f.sessions, project);
            let terminals: Vec<_> = std::fs::read_dir(f.data.path().join("terminals"))
                .map(|entries| entries.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            assert!(terminals.is_empty(), "{terminals:?}");
        }

        #[tokio::test]
        async fn a_factory_build_on_a_machine_with_no_hub_fails_the_same_way_and_a_gate_session_starts_without_the_flag()
         {
            let f = Fx::new(SCRIPT).await;
            let project = ProjectId::random();
            std::fs::remove_dir_all(f.git_home.path().join(".claude")).unwrap();

            let error = f
                .sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(project),
                    f.line(),
                )
                .await
                .unwrap_err();
            assert_eq!(
                error.to_string(),
                "this machine's skills hub has no factory-build; to install it, run this as the user foundryd runs as: git clone https://github.com/rawphp/skills ~/rawphp-skills; cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh"
            );

            let gated = f
                .sessions
                .start_gate_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    gate(project),
                    f.line(),
                )
                .await
                .unwrap();
            let args = seen(&f, gated).await;
            assert!(!args.iter().any(|a| a == "--add-dir"), "{args:?}");
            assert!(!stage_of(&f).exists());
            assert!(no_hub_edit_denied(&f, &settings_of(&f, gated)));
        }

        #[tokio::test]
        async fn ending_a_factory_session_leaves_the_stage_the_hub_and_its_source_folders() {
            let f = Fx::new(SCRIPT).await;
            let project = ProjectId::random();
            let workspace = WorkspaceId::random();
            let id = f.start_factory(workspace, project).await;
            seen(&f, id).await;

            f.sessions.end_factory(workspace).await.unwrap();

            let stage = stage_of(&f);
            assert_eq!(
                std::fs::read_link(stage.join(".claude/skills")).unwrap(),
                f.git_home.path().join(".claude/skills")
            );
            assert_eq!(
                std::fs::read_to_string(stage.join(".claude/skills/factory-build/SKILL.md"))
                    .unwrap(),
                "# Factory build"
            );
        }

        mod lessons {
            use super::*;

            const ARGS: &str = "- print_args\n- print: args-done\n- wait_input\n";

            async fn argv(f: &Fx, id: SessionId) -> Vec<String> {
                args(&f.shown(id, |t| t.contains("args-done")).await)
            }

            fn values(args: &[String], flag: &str) -> Vec<String> {
                args.windows(2)
                    .filter(|pair| pair[0] == flag)
                    .map(|pair| pair[1].clone())
                    .collect()
            }

            fn lessons_dir(f: &Fx, id: SessionId) -> PathBuf {
                crate::skills::folder(f.data.path(), id).join("lessons")
            }

            #[tokio::test]
            async fn a_factory_build_and_a_gate_session_get_the_lessons_files_prompt_and_grant() {
                let f = Fx::new(ARGS).await;
                let project = ProjectId::random();
                let built = f.start_factory(WorkspaceId::random(), project).await;
                let gated = f
                    .sessions
                    .start_gate_session(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        gate(project),
                        f.line(),
                    )
                    .await
                    .unwrap();
                for id in [built, gated] {
                    let args = argv(&f, id).await;
                    let folder =
                        std::fs::canonicalize(crate::skills::folder(f.data.path(), id)).unwrap();
                    let mut prompts = values(&args, "--append-system-prompt");
                    prompts.dedup();
                    assert_eq!(prompts, [crate::lessons::lessons_prompt(&folder)]);
                    assert!(values(&args, "--plugin-dir").is_empty(), "{args:?}");
                    assert!(
                        crate::lessons::lessons_file(&folder, "factory-build").is_file(),
                        "{folder:?}"
                    );
                    let settings = settings_of(&f, id);
                    assert!(
                        rules(&settings, "allow")
                            .contains(&format!("Edit(/{}/lessons/*.md)", folder.display())),
                        "{settings}"
                    );
                    assert!(
                        rules(&settings, "additionalDirectories")
                            .contains(&folder.join("lessons").to_string_lossy().into_owned()),
                        "{settings}"
                    );
                }
            }

            #[tokio::test]
            async fn a_review_session_and_an_arbiter_session_get_no_lessons_files_prompt_or_grant()
            {
                let f = Fx::new(ARGS).await;
                let project = ProjectId::random();
                let review = f
                    .sessions
                    .start_review_session(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        gate(project),
                        f.line(),
                    )
                    .await
                    .unwrap();
                let ruled = f
                    .sessions
                    .start_arbiter_session(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        arbiter(project),
                        f.line(),
                    )
                    .await
                    .unwrap();
                for id in [review, ruled] {
                    let args = argv(&f, id).await;
                    assert!(
                        values(&args, "--append-system-prompt").is_empty(),
                        "{args:?}"
                    );
                    assert!(values(&args, "--plugin-dir").is_empty(), "{args:?}");
                    assert!(!lessons_dir(&f, id).exists());
                    let settings = settings_of(&f, id);
                    assert!(
                        !rules(&settings, "allow")
                            .iter()
                            .any(|rule| rule.contains("lessons")),
                        "{settings}"
                    );
                    assert!(
                        rules(&settings, "additionalDirectories").is_empty(),
                        "{settings}"
                    );
                }
            }
        }
    }

    mod sandboxed {
        use serde_json::{Value, json};

        use super::*;

        const SEEN: [&str; 14] = [
            "GH_TOKEN",
            "GH_CONFIG_DIR",
            "TMPDIR",
            "CARGO_HOME",
            "npm_config_cache",
            "GOMODCACHE",
            "GOCACHE",
            "PIP_CACHE_DIR",
            "POETRY_CACHE_DIR",
            "XDG_CACHE_HOME",
            "SSH_AUTH_SOCK",
            "GPG_AGENT_INFO",
            "FOUNDRY_GIT_TOKEN",
            "SSH_ASKPASS",
        ];

        const HELD: &str = "- hook: {event: SessionStart}\n- wait_input\n";

        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Start {
            Build,
            Resumed,
            Gate,
            Review,
            Arbiter,
            Director,
            Council,
            Plain,
        }

        fn script() -> String {
            let mut script: String = SEEN
                .iter()
                .map(|name| format!("- print_env: {name}\n"))
                .collect();
            script.push_str("- print: env-done\n- wait_input\n");
            script
        }

        async fn start(f: &Fx, kind: Start) -> Result<SessionId, SessionError> {
            let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
            let gate = || GateStart {
                project,
                model: MODEL.into(),
                effort: EFFORT.into(),
            };
            let arbiter = || ArbiterStart {
                project,
                effort: EFFORT.into(),
            };
            let (tree, line) = (f.worktree.path(), f.line());
            let sessions = &f.sessions;
            match kind {
                Start::Build => {
                    sessions
                        .start_factory(workspace, tree, f.start_for(project), line)
                        .await
                }
                Start::Resumed => {
                    let resume = factory_resume::resume_of(workspace, SessionId::random());
                    sessions
                        .start_factory_resumed(tree, &resume, f.start_for(project), line, None)
                        .await
                        .map(|(id, _)| id)
                }
                Start::Gate => {
                    sessions
                        .start_gate_session(workspace, tree, gate(), line)
                        .await
                }
                Start::Review => {
                    sessions
                        .start_review_session(workspace, tree, gate(), line)
                        .await
                }
                Start::Arbiter => {
                    sessions
                        .start_arbiter_session(workspace, tree, arbiter(), line)
                        .await
                }
                Start::Director => {
                    sessions
                        .start_director_session(workspace, tree, arbiter(), line)
                        .await
                }
                Start::Council => {
                    let seat = CouncilStart {
                        provider: Provider::Claude,
                        project,
                        lens: CouncilLens::Correctness,
                        label: "correctness".into(),
                        model: MODEL.into(),
                        effort: EFFORT.into(),
                    };
                    sessions
                        .start_council_session(workspace, tree, seat, line)
                        .await
                }
                Start::Plain => sessions.start(workspace, tree, MODEL).await,
            }
        }

        fn settings(f: &Fx, id: SessionId) -> Value {
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
        }

        fn denies(settings: &Value) -> Vec<&str> {
            settings["permissions"]["deny"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|rule| rule.as_str().unwrap())
                .collect()
        }

        fn paths<'a>(settings: &'a Value, list: &str) -> Vec<&'a str> {
            settings["sandbox"]["filesystem"][list]
                .as_array()
                .unwrap_or_else(|| panic!("no {list}: {settings}"))
                .iter()
                .map(|path| path.as_str().unwrap())
                .collect()
        }

        fn real(path: &Path) -> String {
            std::fs::canonicalize(path)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned()
        }

        #[tokio::test]
        async fn only_the_build_and_the_gate_session_run_bash_in_the_sandbox() {
            let f = Fx::new(HELD).await;
            for kind in [
                Start::Build,
                Start::Resumed,
                Start::Gate,
                Start::Review,
                Start::Arbiter,
                Start::Director,
                Start::Council,
                Start::Plain,
            ] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let held = matches!(kind, Start::Build | Start::Resumed | Start::Gate);
                assert_eq!(settings["sandbox"].is_object(), held, "{kind:?} {settings}");
                if held {
                    assert_eq!(settings["sandbox"]["enabled"], json!(true), "{kind:?}");
                    assert_eq!(
                        settings["sandbox"]["failIfUnavailable"],
                        json!(true),
                        "{kind:?}"
                    );
                }
            }
        }

        #[tokio::test]
        async fn every_factory_kind_is_refused_the_credentials_and_a_plain_session_is_not() {
            let f = Fx::new(HELD).await;
            let ssh = format!("Read(/{}/**)", f.git_home.path().join(".ssh").display());
            let claude = format!(
                "Read(/{})",
                f.git_home
                    .path()
                    .join(".claude/.credentials.json")
                    .display()
            );
            for kind in [
                Start::Build,
                Start::Resumed,
                Start::Gate,
                Start::Review,
                Start::Arbiter,
                Start::Director,
                Start::Council,
                Start::Plain,
            ] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let denied = denies(&settings);
                for rule in [ssh.as_str(), claude.as_str()] {
                    assert_eq!(
                        denied.contains(&rule),
                        kind != Start::Plain,
                        "{kind:?} {rule} {denied:?}"
                    );
                }
            }
        }

        #[tokio::test]
        async fn every_factory_kind_is_refused_foundrys_own_files_and_a_plain_session_is_not() {
            let f = Fx::new(HELD).await;
            let data = real(f.data.path());
            let wanted = [
                format!("Read(/{data}/secrets.json*)"),
                format!("Read(/{data}/sessions/*.given)"),
                format!("Edit(/{data}/clones/*/hooks/**)"),
            ];
            for kind in [
                Start::Build,
                Start::Resumed,
                Start::Gate,
                Start::Review,
                Start::Arbiter,
                Start::Director,
                Start::Council,
                Start::Plain,
            ] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let denied = denies(&settings);
                for rule in &wanted {
                    assert_eq!(
                        denied.contains(&rule.as_str()),
                        kind != Start::Plain,
                        "{kind:?} {rule} {denied:?}"
                    );
                }
            }
        }

        #[tokio::test]
        async fn a_factory_session_is_refused_the_other_projects_folders_and_not_its_own() {
            let f = Fx::new(HELD).await;
            let projects = f.git_home.path().join(".claude/projects");
            let own: String = real(f.worktree.path())
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            for name in [own.as_str(), "other"] {
                std::fs::create_dir_all(projects.join(name)).unwrap();
            }
            let start_of = format!("Read(/{}/", real(&projects));
            for kind in [
                Start::Build,
                Start::Resumed,
                Start::Gate,
                Start::Review,
                Start::Arbiter,
            ] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let ends: Vec<&str> = denies(&settings)
                    .into_iter()
                    .filter_map(|rule| rule.strip_prefix(&start_of))
                    .collect();
                assert_eq!(ends, ["**/*.jsonl)", "o*/**)"], "{kind:?}");
            }
        }

        #[tokio::test]
        async fn a_sandboxed_session_may_write_its_own_folders_and_read_what_pushing_needs() {
            let f = Fx::new(HELD).await;
            for kind in [Start::Build, Start::Resumed, Start::Gate] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let own = folder(&f.sessions_dir(), id);
                let data = real(f.data.path());

                let mut expected = vec![
                    real(f.worktree.path()),
                    real(&own.join("gh")),
                    real(&own.join("tmp")),
                    format!("{data}/cache"),
                ];
                expected.sort();
                let mut writes = paths(&settings, "allowWrite");
                writes.sort_unstable();
                assert_eq!(writes, expected, "{kind:?}");

                assert!(paths(&settings, "denyRead").contains(&data.as_str()));
                let reads = paths(&settings, "allowRead");
                for path in [
                    real(f.worktree.path()),
                    real(&own),
                    format!("{data}/cache"),
                    format!("{data}/git-askpass"),
                ] {
                    assert!(reads.contains(&path.as_str()), "{kind:?} {path} {reads:?}");
                }
                assert!(f.worktree.path().join(".claude").is_dir());
            }
        }

        #[tokio::test]
        async fn the_look_for_links_knows_each_part_of_foundrys_home_a_session_may_read() {
            let mut f = Fx::new(HELD).await;
            let workspace = foundry_proto::record::Workspace {
                id: WorkspaceId::random(),
                project: ProjectId::random(),
                name: "a".into(),
                branch: "a".into(),
                base: "main".into(),
                setup: None,
            };
            let trees = crate::workspaces::folder_in(f.data.path(), &workspace);
            std::fs::create_dir_all(&trees).unwrap();
            f.worktree = tempfile::tempdir_in(&trees).unwrap();
            let data = PathBuf::from(real(f.data.path()));
            let mut known = crate::sessions::links::OPENED;
            known.sort_unstable();
            for kind in [Start::Build, Start::Resumed, Start::Gate] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let mut parts: Vec<&str> = paths(&settings, "allowRead")
                    .into_iter()
                    .filter_map(|path| Path::new(path).strip_prefix(&data).ok())
                    .map(|part| part.iter().next().unwrap().to_str().unwrap())
                    .collect();
                parts.sort_unstable();
                parts.dedup();
                assert_eq!(parts, known, "{kind:?} {settings}");
            }
        }

        #[tokio::test]
        async fn a_sandboxed_session_is_given_the_credentials_to_refuse_and_the_hub_to_read() {
            let f = Fx::new(HELD).await;
            let home = PathBuf::from(real(f.git_home.path()));
            let account = PathBuf::from(real(f.data.path())).join("default-login");
            f.sessions
                .login()
                .hold(f.me, f.store.clone(), Some(account.clone()));
            let hub = real(&home.join(".claude/skills"));
            for kind in [Start::Build, Start::Resumed, Start::Gate] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let refused = paths(&settings, "denyRead");
                for path in [
                    home.join(".ssh"),
                    home.join(".claude/.credentials.json"),
                    home.join(".claude/projects"),
                    account.join(".credentials.json"),
                ] {
                    let path = path.to_str().unwrap();
                    assert!(refused.contains(&path), "{kind:?} {path} {refused:?}");
                }
                for list in ["allowRead", "denyWrite"] {
                    let held = paths(&settings, list);
                    assert!(held.contains(&hub.as_str()), "{kind:?} {list} {held:?}");
                }
            }
        }

        #[tokio::test]
        async fn a_hub_skill_kept_in_codexs_folder_is_not_denied_to_a_session_that_sees_the_hub() {
            let f = Fx::new(HELD).await;
            let home = PathBuf::from(real(f.git_home.path()));
            let codex = home.join(".codex");
            let skill = codex.join("skills/kept");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(codex.join("auth.json"), "made-up").unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: kept\ndescription: d\n---\n",
            )
            .unwrap();
            std::os::unix::fs::symlink(&skill, home.join(".claude/skills/kept")).unwrap();
            let rule = |path: &Path, end: &str| format!("Read(/{}{end})", path.display());
            for kind in [Start::Build, Start::Resumed, Start::Gate, Start::Review] {
                let id = start(&f, kind).await.unwrap();
                let settings = settings(&f, id);
                let denied = denies(&settings);
                let is_denied = |path: &Path, end: &str| denied.contains(&rule(path, end).as_str());
                let sees_hub = kind != Start::Review;
                assert_eq!(
                    is_denied(&codex.join("auth.json"), ""),
                    sees_hub,
                    "{kind:?}"
                );
                for shut in [&codex, &skill] {
                    let whole = !sees_hub && shut == &codex;
                    for end in ["", "/**"] {
                        assert_eq!(is_denied(shut, end), whole, "{kind:?} {shut:?} {denied:?}");
                    }
                }
            }
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn a_long_temporary_folder_is_the_sessions_own_under_a_short_name() {
            let f = Fx::with_prefix(&script(), &"f".repeat(24)).await;
            for kind in [Start::Build, Start::Resumed, Start::Gate] {
                let id = start(&f, kind).await.unwrap();
                let seen = f.shown(id, |t| t.contains("env-done")).await;
                let short = format!("/tmp/foundry-{id}");
                assert_eq!(value(&seen, "TMPDIR="), Some(short.clone()), "{seen}");
                let own = folder(&f.sessions_dir(), id);
                assert_eq!(
                    std::fs::canonicalize(&short).unwrap(),
                    std::fs::canonicalize(own.join("tmp")).unwrap()
                );
                let settings = settings(&f, id);
                assert!(!paths(&settings, "allowWrite").contains(&short.as_str()));
                remove_folder(&own).unwrap();
                assert!(std::fs::symlink_metadata(&short).is_err());
            }
        }

        #[test]
        fn a_daemon_that_holds_an_agent_socket_starts_sandboxed_sessions_without_it() {
            let probe = concat!(
                "sessions::factory::tests::sandboxed::",
                "a_sandboxed_session_s_environment_is_its_own_folders_and_the_shared_cache"
            );
            let out = Command::new(std::env::current_exe().unwrap())
                .args([probe, "--exact", "--test-threads=1"])
                .env("SSH_AUTH_SOCK", "/run/ssh")
                .env("GPG_AGENT_INFO", "/run/gpg")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success() && stdout.contains("1 passed"),
                "{stdout}{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        #[tokio::test]
        async fn a_sandboxed_session_s_environment_is_its_own_folders_and_the_shared_cache() {
            let f = Fx::new(&script()).await;
            for kind in [Start::Build, Start::Resumed, Start::Gate] {
                let id = start(&f, kind).await.unwrap();
                let seen = f.shown(id, |t| t.contains("env-done")).await;
                let own = folder(&f.sessions_dir(), id);
                let text = |path: PathBuf| path.to_str().unwrap().to_owned();
                let gh = match kind {
                    Start::Build | Start::Resumed => text(own.join("gh")),
                    _ => "/dev/null".to_owned(),
                };
                assert_eq!(value(&seen, "GH_CONFIG_DIR="), Some(gh), "{kind:?} {seen}");
                assert_eq!(
                    value(&seen, "TMPDIR="),
                    Some(text(own.join("tmp"))),
                    "{seen}"
                );
                let cache = text(f.data.path().join("cache"));
                let mut folders = Vec::new();
                for name in &SEEN[3..10] {
                    let held = value(&seen, &format!("{name}=")).unwrap();
                    assert_eq!(
                        Path::new(&held).parent(),
                        Some(Path::new(&cache)),
                        "{name} {held}"
                    );
                    folders.push(held);
                }
                folders.sort();
                folders.dedup();
                assert_eq!(folders.len(), 7, "{folders:?}");
                for name in ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"] {
                    assert!(seen.contains(&format!("{name} unset")), "{name} {seen}");
                }
                assert_eq!(
                    seen.contains(TOKEN),
                    matches!(kind, Start::Build | Start::Resumed),
                    "{kind:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_session_that_runs_no_bash_keeps_its_own_temporary_folder_and_caches() {
            let f = Fx::new(&script()).await;
            for kind in [Start::Review, Start::Arbiter, Start::Director, Start::Plain] {
                let id = start(&f, kind).await.unwrap();
                let seen = f.shown(id, |t| t.contains("env-done")).await;
                let data = f.data.path().to_str().unwrap();
                for name in &SEEN[2..10] {
                    let held = value(&seen, &format!("{name}=")).unwrap_or_default();
                    assert!(!held.starts_with(data), "{kind:?} {name} {held}");
                }
                assert!(!folder(&f.sessions_dir(), id).join("tmp").exists());
            }
        }

        #[test]
        fn an_agent_socket_the_daemon_holds_does_not_reach_the_command() {
            let show = "echo \"[${SSH_AUTH_SOCK-unset}][${GPG_AGENT_INFO-unset}][$KEPT]\"";
            let argv = claude::without(
                &claude::AGENTS,
                ["sh", "-c", show].map(str::to_owned).to_vec(),
            );
            let out = Command::new(&argv[0])
                .args(&argv[1..])
                .env("SSH_AUTH_SOCK", "/run/ssh")
                .env("GPG_AGENT_INFO", "/run/gpg")
                .env("KEPT", "kept")
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8(out.stdout).unwrap().trim(),
                "[unset][unset][kept]"
            );
        }

        #[tokio::test]
        async fn a_worktree_of_another_clone_is_refused_and_leaves_no_session_folder() {
            let f = Fx::new(HELD).await;
            let other = tempfile::tempdir().unwrap();
            let own = other.path().join("worktrees/wt");
            std::fs::create_dir_all(own.parent().unwrap()).unwrap();
            let made = Command::new("git")
                .args(["init", "-q", "--separate-git-dir"])
                .args([&own, f.worktree.path()])
                .status()
                .unwrap();
            assert!(made.success());

            let error = start(&f, Start::Build).await.unwrap_err();

            assert!(matches!(error, SessionError::Refused(_)), "{error}");
            let left: Vec<_> = std::fs::read_dir(f.sessions_dir())
                .into_iter()
                .flatten()
                .map(|entry| entry.unwrap().path())
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }

        fn list_a_machine(f: &Fx) {
            let machine = foundry_proto::settings::Machine {
                id: MachineId::random(),
                name: "worker-one".into(),
                address: "100.64.0.9".into(),
                key: foundry_proto::hex::Hex::default(),
            };
            let mut store = f.store.lock().unwrap();
            let mut shared = store.settings().unwrap();
            shared.seq += 1;
            shared.machines = vec![machine];
            store.apply_settings(shared).unwrap();
        }

        fn tailscale(f: &Fx, body: &str) -> PathBuf {
            use std::os::unix::fs::PermissionsExt as _;
            let cli = f.data.path().join("tailscale");
            std::fs::write(&cli, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
            cli
        }

        #[tokio::test]
        async fn a_renamed_machine_is_denied_by_the_names_tailscale_gives_it_too() {
            let mut f = Fx::new(HELD).await;
            list_a_machine(&f);
            let status = r#"{"Self": {}, "Peer": {"k": {"DNSName": "box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.9"]}}}"#;
            let cli = tailscale(&f, &format!("echo '{status}'"));
            f.sessions = f.again(true).with_tailscale(cli);

            let id = start(&f, Start::Build).await.unwrap();

            assert_eq!(
                settings(&f, id)["sandbox"]["network"]["deniedDomains"],
                json!(["100.64.0.9", "worker-one", "box", "box.tail1.ts.net"])
            );
        }

        #[tokio::test]
        async fn a_codex_builds_check_is_given_what_a_start_is_given() {
            let mut f = Fx::new(HELD).await;
            list_a_machine(&f);
            let status = r#"{"Self": {}, "Peer": {"k": {"DNSName": "box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.9"]}}}"#;
            let cli = tailscale(&f, &format!("echo '{status}'"));
            f.sessions = f.again(true).with_tailscale(cli);
            let default = f.data.path().join("default-login");
            let login = f.sessions.login();
            login.hold(f.me, f.store.clone(), Some(default.clone()));
            let account = account_at_start::account(
                &f,
                "a@x.com",
                foundry_proto::factory::AccountStatus::Ready,
            );
            let read = f.sessions.build_sources();

            let given = read().await.unwrap();

            assert_eq!(given.names, ["box", "box.tail1.ts.net"]);
            assert_eq!(given.shared.machines[0].address, "100.64.0.9");
            assert_eq!(given.accounts, [PathBuf::from(account.directory), default]);
            let home = hub::service_home(f.sessions.inner.hub_home());
            assert_eq!(given.user_home, home);

            {
                let mut store = f.store.lock().unwrap();
                let mut shared = store.settings().unwrap();
                shared.seq += 1;
                shared.machines.clear();
                store.apply_settings(shared).unwrap();
            }
            let given = read().await.unwrap();
            assert!(given.shared.machines.is_empty(), "read anew each time");
            assert!(given.names.is_empty());
        }

        #[tokio::test]
        async fn a_start_tailscale_cannot_answer_denies_the_list_alone() {
            let mut f = Fx::new(HELD).await;
            list_a_machine(&f);
            let cli = tailscale(&f, "exit 1");
            f.sessions = f.again(true).with_tailscale(cli);

            let id = start(&f, Start::Build).await.unwrap();

            assert_eq!(
                settings(&f, id)["sandbox"]["network"]["deniedDomains"],
                json!(["100.64.0.9", "worker-one"])
            );
        }

        #[tokio::test]
        async fn a_machine_on_the_list_is_a_domain_the_sandbox_denies() {
            let f = Fx::new(HELD).await;
            list_a_machine(&f);

            let id = start(&f, Start::Build).await.unwrap();

            assert_eq!(
                settings(&f, id)["sandbox"]["network"],
                json!({"deniedDomains": ["100.64.0.9", "worker-one"], "allowLocalBinding": true})
            );
        }
    }

    mod factory_resume {
        use foundry_proto::factory::{
            AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
            RunId,
        };
        use foundry_proto::ids::AccountId;
        use foundry_proto::record::SessionAccount;

        use super::*;
        use crate::accounts::key_name;
        use crate::sessions::Resume;

        pub(super) fn resume_of(workspace: WorkspaceId, from: SessionId) -> Resume {
            Resume {
                workspace,
                model: "old-model".into(),
                from,
                name: Some("kept".into()),
                folder: Some("/work/folder".into()),
                conversation: "conv-a".into(),
                transcript: None,
                account: None,
                provider: Provider::Claude,
            }
        }

        #[tokio::test(flavor = "multi_thread")]
        async fn an_end_that_comes_while_a_resumed_start_waits_for_the_trust_lock_wins() {
            let f = Arc::new(Fx::new("- wait_input\n").await);
            let project = ProjectId::random();
            let resume = resume_of(WorkspaceId::random(), SessionId::random());
            let (release, holder) = hold_trust(&f);
            let start = tokio::spawn({
                let (f, resume) = (f.clone(), resume.clone());
                async move {
                    f.sessions
                        .start_factory_resumed(
                            f.worktree.path(),
                            &resume,
                            f.start_for(project),
                            f.line(),
                            None,
                        )
                        .await
                }
            });
            until("the start's settings file", || settings_files(&f) == 1).await;

            f.sessions.end_factory(resume.workspace).await.unwrap();
            release.send(()).unwrap();
            holder.join().unwrap();

            let result = start.await.unwrap();
            assert!(matches!(result, Err(SessionError::Ended)), "{result:?}");
            f.assert_nothing_left(&f.sessions, project);
        }

        #[tokio::test]
        async fn an_antigravity_session_is_not_resumed_as_a_build_session() {
            let f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let resume = Resume {
                provider: Provider::Antigravity,
                account: None,
                ..resume_of(WorkspaceId::random(), SessionId::random())
            };

            let refused = f
                .sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume,
                    f.start_for(project),
                    f.line(),
                    None,
                )
                .await;

            let Err(SessionError::Refused(said)) = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(
                said,
                "this build cannot start or resume a session on this agent here."
            );
            f.assert_nothing_left(&f.sessions, project);
            assert!(!f.data.path().join("agy").exists());
            let written = f.store.lock().unwrap().since(f.me, 0).unwrap();
            assert!(
                !written
                    .iter()
                    .any(|record| matches!(record, AnyRecord::Session(_) | AnyRecord::Terminal(_)))
            );
        }

        #[tokio::test]
        async fn a_grok_session_is_not_resumed_as_a_build_session() {
            let f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let resume = Resume {
                provider: Provider::Grok,
                account: None,
                ..resume_of(WorkspaceId::random(), SessionId::random())
            };

            let refused = f
                .sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume,
                    f.start_for(project),
                    f.line(),
                    None,
                )
                .await;

            let Err(SessionError::Refused(said)) = refused else {
                panic!("{refused:?}");
            };
            assert_eq!(said, "This build cannot run Grok yet.");
            f.assert_nothing_left(&f.sessions, project);
            let written = f.store.lock().unwrap().since(f.me, 0).unwrap();
            assert!(
                !written
                    .iter()
                    .any(|record| matches!(record, AnyRecord::Session(_) | AnyRecord::Terminal(_)))
            );
        }

        #[tokio::test]
        async fn a_codex_build_is_resumed_on_its_agent_and_account() {
            let f = Fx::new("- hook: {event: SessionStart}\n- print_args\n- wait_input\n").await;
            f.sessions.login().hold(f.me, f.store.clone(), None);
            let home = tempfile::tempdir().unwrap();
            let id = AccountId::random();
            let key = AccountRecord {
                kind: AccountKind::ApiKey,
                id,
                owner: f.me,
                provider: Provider::Codex,
                identity: IdentityKey::new("key", &id.to_string()),
                email: "Work key".into(),
                plan: Plan::default(),
                directory: home.path().display().to_string(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            };
            f.store
                .lock()
                .unwrap()
                .write_own_factory(f.me, FactoryBody::Account(key.clone()))
                .unwrap();
            f.secrets.set(&key_name(id), "a-stored-key").unwrap();
            let project = ProjectId::random();
            let resume = Resume {
                provider: Provider::Codex,
                account: Some(SessionAccount {
                    identity: key.identity.clone(),
                    directory: key.directory.clone(),
                }),
                ..resume_of(WorkspaceId::random(), SessionId::random())
            };

            let (id, _) = f
                .sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume,
                    f.start_for(project),
                    f.line(),
                    Some(31),
                )
                .await
                .unwrap();

            let session = f.store.lock().unwrap().session(id).unwrap().unwrap().body;
            assert_eq!(session.provider, Provider::Codex);
            assert_eq!(session.account, resume.account);
            assert_eq!(f.sessions.factory_sessions(project), [id]);
            assert!(codex::is_a_builds(&codex::profile_path(home.path(), id)));
            assert_eq!(asking_comment(&folder(&f.sessions.inner.dir, id)), Some(31));
        }

        #[tokio::test]
        async fn an_end_that_comes_before_a_resumed_start_has_its_launch_wins() {
            let f = Fx::new("- wait_input\n").await;
            let project = ProjectId::random();
            let resume = resume_of(WorkspaceId::random(), SessionId::random());
            let start = f.sessions.start_factory_resumed(
                f.worktree.path(),
                &resume,
                f.start_for(project),
                f.line(),
                None,
            );
            tokio::pin!(start);
            assert!(futures::poll!(&mut start).is_pending());
            assert_eq!(settings_files(&f), 0);

            f.sessions.end_factory(resume.workspace).await.unwrap();

            let result = start.await;
            assert!(matches!(result, Err(SessionError::Ended)), "{result:?}");
            f.assert_nothing_left(&f.sessions, project);
        }

        #[tokio::test]
        async fn a_resumed_build_session_reopens_its_conversation_with_the_factory_flags_as_the_named_attempt()
         {
            let f = Fx::new(ENV_SCRIPT).await;
            let project = ProjectId::random();
            let workspace = WorkspaceId::random();
            let from = SessionId::random();
            let attempt = RunId::new("acme/widgets", 2057, 2).unwrap();

            let (id, terminal) = f
                .sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume_of(workspace, from),
                    FactoryStart {
                        run: Some(attempt.clone()),
                        ..f.start_for(project)
                    },
                    Fx::message("You were stopped as stuck. A person has resumed you."),
                    Some(31),
                )
                .await
                .unwrap();

            let seen = f
                .shown(id, |t| value(t, "FOUNDRY_GIT_TOKEN=").is_some())
                .await;
            let args = args(&seen);
            let at = |flag: &str| args.iter().position(|a| a == flag).unwrap();
            assert_eq!(args[at("--resume") + 1], "conv-a", "{args:?}");
            assert_eq!(args[at("--model") + 1], "old-model", "{args:?}");
            assert_eq!(args[at("--effort") + 1], EFFORT, "{args:?}");
            assert!(
                args.contains(&"--dangerously-skip-permissions".to_string()),
                "{args:?}"
            );
            assert!(args.contains(&"--add-dir".to_string()), "{args:?}");
            assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(TOKEN));
            assert_eq!(value(&seen, "ASKPASS=").as_deref(), Some(TOKEN), "{seen}");

            assert_eq!(
                std::fs::read_to_string(f.mark_file(id)).unwrap(),
                format!("{project}\nbuild\n")
            );
            assert_eq!(asking_comment(f.mark_file(id).parent().unwrap()), Some(31));
            assert_eq!(f.sessions.is_factory(id), Some(project));
            let record = f.store.lock().unwrap().session(id).unwrap().unwrap();
            assert_eq!(record.body.terminal, terminal);
            assert_eq!(record.body.workspace, workspace);
            assert_eq!(record.body.run, Some(attempt));
            assert_eq!(record.body.resumed_from, Some(from));
            assert_eq!(record.body.conversation.as_deref(), Some("conv-a"));
            assert_eq!(record.body.model, "old-model");
        }

        #[tokio::test]
        async fn a_resumed_build_session_is_refused_without_the_token_and_leaves_nothing() {
            let f = Fx::new(ENV_SCRIPT).await;
            let project = ProjectId::random();

            let refused = f
                .sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume_of(WorkspaceId::random(), SessionId::random()),
                    FactoryStart {
                        login: "nobody".into(),
                        run: Some(RunId::new("acme/widgets", 2057, 2).unwrap()),
                        ..f.start_for(project)
                    },
                    Fx::message("You were stopped as stuck."),
                    None,
                )
                .await
                .unwrap_err();

            assert!(!format!("{refused} {refused:?}").contains(TOKEN));
            f.assert_nothing_left(&f.sessions, project);
        }
    }

    mod council_seat {
        use foundry_proto::factory::FactorySettings;
        use foundry_proto::settings::{CouncilLens, CouncilSeat, SharedSettings};

        use super::*;

        const SEAT_MODEL: &str = "seat-model";
        const SEAT_LINE: &str = "Review the change through your lens.";
        const SEAT_SCRIPT: &str = r"
- print_env: GH_TOKEN
- print_env: GITHUB_TOKEN
- print_env: FOUNDRY_GIT_TOKEN
- print_args
- hook: {event: SessionStart}
- wait_prompt
- wait_input
";
        const READS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: inside-done
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: outside-done
- wait_input
"#;
        const AFTER_RESTART: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- print: before-restart
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: refused-done
- hook: {event: PreToolUse, tool_name: Glob, tool_input: {pattern: "**/*.rs"}}
- print: after-restart
- wait_input
"#;
        const ACROSS_A_RESTART: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/passwd}}
- print: before-restart
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: /etc/hostname}}
- print: after-restart
- wait_input
"#;
        const ALLOW: &str = r#""permissionDecision":"allow""#;
        const DENY: &str = r#""permissionDecision":"deny""#;

        mod on_codex {
            use foundry_proto::factory::{AgentModel, Provider};

            use super::*;

            fn settings(codex: Option<AgentModel>) -> SharedSettings {
                let mut settings = SharedSettings::default();
                settings.council = settings.council.clone().with(
                    foundry_proto::settings::CouncilLens::Intent,
                    CouncilSeat {
                        agent: None,
                        model: Some("sonnet".into()),
                        effort: Some("low".into()),
                        codex,
                    },
                );
                settings
            }

            fn started(settings: &SharedSettings, lens: CouncilLens) -> (Provider, String, String) {
                let start = CouncilStart::for_seat(ProjectId::random(), lens, settings);
                (start.provider, start.model, start.effort)
            }

            #[test]
            fn a_seat_with_codex_runs_its_codex_model_and_effort_and_no_other_seat_does() {
                let settings = settings(Some(AgentModel {
                    model: "gpt-5.5-codex".into(),
                    effort: "xhigh".into(),
                }));

                assert_eq!(
                    started(&settings, CouncilLens::Intent),
                    (Provider::Codex, "gpt-5.5-codex".into(), "xhigh".into())
                );
                for lens in [CouncilLens::Correctness, CouncilLens::ShippingRisk] {
                    assert_eq!(started(&settings, lens).0, Provider::Claude);
                }
            }

            #[test]
            fn a_seat_whose_codex_is_cleared_runs_the_claude_model_beside_it() {
                assert_eq!(
                    started(&settings(None), CouncilLens::Intent),
                    (Provider::Claude, "sonnet".into(), "low".into())
                );
            }

            #[test]
            fn a_follow_ups_path_is_the_one_a_codex_seats_profile_grants() {
                let data = tempfile::tempdir().unwrap();
                let real = data.path().canonicalize().unwrap().join("real");
                std::fs::create_dir(&real).unwrap();
                let link = data.path().join("link");
                std::os::unix::fs::symlink(&real, &link).unwrap();

                assert_eq!(messages_home(link.clone(), Provider::Codex).unwrap(), real);
                assert_eq!(messages_home(link.clone(), Provider::Claude).unwrap(), link);
            }

            #[test]
            fn a_seats_messages_folder_is_made_for_this_user_only_also_with_no_message() {
                use std::os::unix::fs::PermissionsExt as _;
                let data = tempfile::tempdir().unwrap();
                let worktree = tempfile::tempdir().unwrap();
                for body in [None, Some("the brief")] {
                    let id = SessionId::random();
                    let seat = SeatFiles {
                        folder: folder(data.path(), id),
                        mark: Mark {
                            owner: MarkOwner::Project(ProjectId::random()),
                            kind: None,
                        },
                        workspace: WorkspaceId::random(),
                        body: body.map(str::to_owned),
                        hider: turns::Hider {
                            memory: Vec::new(),
                            secrets: Some(Arc::new(crate::secrets::MemorySecrets::default())),
                        },
                    };

                    let place = seat.write(worktree.path()).unwrap();

                    let messages = std::fs::canonicalize(data.path())
                        .unwrap()
                        .join(id.to_string())
                        .join("messages");
                    assert_eq!(place.messages, messages);
                    let mode = std::fs::metadata(&messages).unwrap().permissions().mode();
                    assert_eq!(mode & 0o777, 0o700);
                    match body {
                        None => assert_eq!(place.body, None),
                        Some(body) => {
                            let file = place.body.unwrap();
                            assert_eq!(file.parent(), Some(&*messages));
                            assert_eq!(std::fs::read_to_string(file).unwrap(), body);
                        }
                    }
                }
            }
        }

        mod on_antigravity {
            use std::io::Write as _;
            use std::process::{Command, Stdio};

            use foundry_proto::factory::Provider;
            use serde_json::json;

            use super::super::factory_resume::resume_of;
            use super::*;

            const STAND_IN: &str = r#"case "$*" in
  *--version) echo 1.6.4; exit ;;
  *"login --status") exit "$(cat "$0.signed-in")" ;;
esac
printf 'CWD=%s\n' "$(pwd -P)"
for name in GH_TOKEN GITHUB_TOKEN FOUNDRY_GIT_TOKEN GEMINI_API_KEY; do
  eval "printf '%s=%s\n' $name \"\${$name-unset}\""
done
printf 'ARG=%s\n' "$@"
echo READY=yes
exec cat
"#;
            const DENIED: &str = "/etc/passwd is outside this seat's workspace and its message files, so this read was refused.";

            async fn machine(signed_in: &str) -> Fx {
                let mut f = Fx::new("- wait_input\n").await;
                let stand_in = f.data.path().join("agy.sh");
                std::fs::write(&stand_in, STAND_IN).unwrap();
                std::fs::write(f.data.path().join("agy.sh.signed-in"), signed_in).unwrap();
                f.config.agy = vec!["sh".into(), stand_in.to_string_lossy().into_owned()];
                f.config.foundryd = built("foundryd");
                f.restart().await;
                f
            }

            async fn seated(f: &Fx) -> Result<SessionId, SessionError> {
                seated_in(f, WorkspaceId::random(), ProjectId::random()).await
            }

            async fn seated_in(
                f: &Fx,
                workspace: WorkspaceId,
                project: ProjectId,
            ) -> Result<SessionId, SessionError> {
                let start = CouncilStart {
                    provider: Provider::Antigravity,
                    effort: String::new(),
                    ..seat(project)
                };
                f.sessions
                    .start_council_session(
                        workspace,
                        f.worktree.path(),
                        start,
                        Message {
                            line: format!("{SEAT_LINE} The change is in {BODY_PATH}."),
                            body: Some("the diff".into()),
                        },
                    )
                    .await
            }

            fn folder_of(f: &Fx, id: SessionId) -> PathBuf {
                std::fs::canonicalize(folder(&f.sessions_dir(), id)).unwrap()
            }

            fn written(f: &Fx, id: SessionId, name: &str) -> serde_json::Value {
                let path = folder_of(f, id).join(name);
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
            }

            fn hooks_of(f: &Fx, id: SessionId) -> serde_json::Value {
                written(f, id, ".agents/hooks.json")["foundry"].clone()
            }

            async fn posted(command: &serde_json::Value, payload: serde_json::Value) -> String {
                let command = command.as_str().unwrap().to_owned();
                tokio::task::spawn_blocking(move || {
                    let mut child = Command::new("sh")
                        .args(["-c", &command])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::piped())
                        .spawn()
                        .unwrap();
                    let mut stdin = child.stdin.take().unwrap();
                    stdin.write_all(payload.to_string().as_bytes()).unwrap();
                    drop(stdin);
                    let output = child.wait_with_output().unwrap();
                    assert!(output.status.success(), "{output:?}");
                    String::from_utf8(output.stdout).unwrap()
                })
                .await
                .unwrap()
            }

            async fn asked_to_read(f: &Fx, id: SessionId, path: &Path) -> serde_json::Value {
                let check = &hooks_of(f, id)["PreToolUse"][0]["hooks"][0]["command"];
                let payload = json!({
                    "hookEventName": "PreToolUse",
                    "conversationId": "conversation-one",
                    "toolCall": {"id": "1", "name": "read_file", "args": {"Path": path}},
                });
                serde_json::from_str(&posted(check, payload).await).unwrap()
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seat_starts_in_its_messages_folder_in_plan_mode_with_no_github_token() {
                let f = machine("0").await;

                let id = seated(&f).await.unwrap();

                let seen = f.shown(id, |t| value(t, "READY=").is_some()).await;
                let folder = folder_of(&f, id);
                let messages = folder.join("messages");
                let at = |path: &Path| path.to_string_lossy().into_owned();
                assert_eq!(value(&seen, "CWD="), Some(at(&messages)), "{seen}");
                for name in ["GH_TOKEN=", "GITHUB_TOKEN=", "GEMINI_API_KEY="] {
                    assert_eq!(value(&seen, name).as_deref(), Some("unset"), "{seen}");
                }
                assert!(
                    value(&seen, "FOUNDRY_GIT_TOKEN=")
                        .is_some_and(|token| ["", "unset"].contains(&&*token)),
                    "{seen}"
                );
                assert!(!seen.contains(TOKEN), "{seen}");
                let args = args(&seen);
                let settings = at(&folder.join("settings.json"));
                let worktree = at(&std::fs::canonicalize(f.worktree.path()).unwrap());
                assert_eq!(
                    args[..13],
                    [
                        "--mode",
                        "plan",
                        "--sandbox",
                        "--no-server",
                        "--model",
                        SEAT_MODEL,
                        "--settings",
                        &settings,
                        "--add-dir",
                        &at(&folder),
                        "--add-dir",
                        &worktree,
                        "-i",
                    ],
                    "{args:?}"
                );
                assert!(args[13].starts_with(SEAT_LINE), "{args:?}");
                assert_eq!(args.len(), 14, "{args:?}");
                let denied = rules(&written(&f, id, "settings.json"), "deny");
                for rule in ["write_file(*)", "command(*)", "read_url(*)"] {
                    assert!(denied.contains(&rule.to_owned()), "{rule}: {denied:?}");
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seats_hook_answers_as_antigravity_reads_it_also_after_a_restart() {
                let mut f = machine("0").await;
                let id = seated(&f).await.unwrap();
                f.shown(id, |t| value(t, "READY=").is_some()).await;
                let inside = f.worktree.path().join("lib.rs");
                std::fs::write(&inside, "fn main() {}").unwrap();

                for refused in 1..=2 {
                    assert_eq!(
                        asked_to_read(&f, id, &inside).await,
                        json!({"decision": "allow"})
                    );
                    assert_eq!(
                        asked_to_read(&f, id, Path::new("/etc/passwd")).await,
                        json!({"decision": "deny", "reason": DENIED})
                    );
                    assert_eq!(f.sessions.seat_reads_refused(id), refused);
                    f.restart().await;
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seats_state_comes_from_its_hooks() {
                let f = machine("0").await;
                let id = seated(&f).await.unwrap();
                f.shown(id, |t| value(t, "READY=").is_some()).await;
                let hooks = hooks_of(&f, id);
                let of = |event: &str| hooks[event][0]["command"].clone();
                let named = |event: &str| json!({"hookEventName": event, "conversationId": "one"});

                assert_eq!(
                    posted(&of("PreInvocation"), named("PreInvocation")).await,
                    "{}"
                );
                until("the seat to work", || {
                    f.state(id) == Some(SessionState::Working)
                })
                .await;
                assert_eq!(posted(&of("Stop"), named("Stop")).await, "{}");
                until("the seat's turn to end", || {
                    f.state(id) != Some(SessionState::Working)
                })
                .await;
                assert!(!f.state(id).unwrap().is_ended());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn an_idle_status_that_starts_after_the_prompt_ends_the_turn() {
                let f = machine("0").await;
                let id = seated(&f).await.unwrap();
                f.shown(id, |t| value(t, "READY=").is_some()).await;
                let prompt = &hooks_of(&f, id)["PreInvocation"][0]["command"];
                let status = &written(&f, id, "settings.json")["statusLine"]["command"];

                let prompted = json!({"hookEventName": "PreInvocation", "conversationId": "one"});
                posted(prompt, prompted).await;
                until("the seat to work", || {
                    f.state(id) == Some(SessionState::Working)
                })
                .await;
                tokio::time::sleep(Duration::from_millis(50)).await;
                posted(status, json!({"agent_state": "idle", "session_id": "one"})).await;

                until("the seat's turn to end", || {
                    f.state(id) != Some(SessionState::Working)
                })
                .await;
                assert!(!f.state(id).unwrap().is_ended());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seats_last_message_is_its_turns_text_and_a_missing_transcript_is_an_empty_one()
             {
                let f = machine("0").await;
                let id = seated(&f).await.unwrap();
                f.shown(id, |t| value(t, "READY=").is_some()).await;
                let hooks = hooks_of(&f, id);
                let of = |event: &str| hooks[event][0]["command"].clone();
                let answer = format!("The verdict.\n{}\nThe end.", "word ".repeat(400));
                let last = json!({
                    "type": "PLANNER_RESPONSE",
                    "source": "MODEL",
                    "status": "DONE",
                    "content": answer,
                });
                let told = f.data.path().join("transcript_full.jsonl");
                std::fs::write(&told, format!("{}\n{last}\n", json!({"type": "USER"}))).unwrap();
                let missing = f.data.path().join("none").join("transcript_full.jsonl");

                for (turn, transcript, message) in [(1, told, answer.as_str()), (2, missing, "")] {
                    let named = |event: &str| {
                        json!({
                            "hookEventName": event,
                            "conversationId": "one",
                            "transcriptPath": transcript,
                        })
                    };
                    posted(&of("PreInvocation"), named("PreInvocation")).await;
                    until("the seat to work", || {
                        f.state(id) == Some(SessionState::Working)
                    })
                    .await;
                    posted(&of("Stop"), named("Stop")).await;
                    until("the seat's turn to end", || {
                        f.turn_of(id).is_some_and(|held| held.turn == turn)
                    })
                    .await;

                    let text = f.sessions.turn_text(id, turn).await.unwrap();
                    assert_eq!(text.message, message, "turn {turn}");
                    assert_eq!(text.api_error, None, "turn {turn}");
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seat_whose_council_file_is_gone_reads_nothing_after_a_restart() {
                let mut f = machine("0").await;
                let id = seated(&f).await.unwrap();
                f.shown(id, |t| value(t, "READY=").is_some()).await;
                let inside = f.worktree.path().join("lib.rs");
                std::fs::write(&inside, "fn main() {}").unwrap();
                assert_eq!(
                    asked_to_read(&f, id, &inside).await,
                    json!({"decision": "allow"})
                );
                std::fs::remove_file(folder_of(&f, id).join(COUNCIL)).unwrap();

                f.restart().await;

                for path in [inside.as_path(), Path::new("/etc/passwd")] {
                    assert_eq!(
                        asked_to_read(&f, id, path).await,
                        json!({"decision": "deny", "reason": claude::SEAT_UNCHECKED}),
                        "{path:?}"
                    );
                }
                let noted_by_the_hook_alone = std::fs::read(seat_refusals(&folder_of(&f, id)));
                assert_eq!(noted_by_the_hook_alone.unwrap(), b"");
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seat_does_not_start_where_antigravitys_version_cannot_be_read() {
                let f = machine("0").await;
                let silent = STAND_IN.replace("echo 1.6.4", "echo unknown");
                assert_ne!(silent, STAND_IN);
                std::fs::write(f.data.path().join("agy.sh"), silent).unwrap();

                let refused = seated(&f).await;

                let Err(SessionError::Refused(said)) = refused else {
                    panic!("{refused:?}");
                };
                assert_eq!(said, "Antigravity's version could not be read.");
                assert!(f.sessions.antigravity_factory_ready().await.is_err());
                f.assert_nothing_left(&f.sessions, ProjectId::random());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seat_does_not_start_where_antigravity_is_signed_out_or_unchecked() {
                for signed_in in ["1", "7"] {
                    let f = machine(signed_in).await;

                    let refused = seated(&f).await;

                    let Err(SessionError::Refused(said)) = refused else {
                        panic!("{refused:?}");
                    };
                    assert!(said.contains("signed in on"), "{said}");
                    assert!(f.sessions.antigravity_factory_ready().await.is_err());
                    f.assert_nothing_left(&f.sessions, ProjectId::random());
                }
                let f = machine("0").await;
                assert!(f.sessions.antigravity_factory_ready().await.is_ok());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_branch_that_commits_antigravity_hooks_starts_no_seat() {
                let f = machine("0").await;
                let hooks = f.worktree.path().join(".agents/hooks.json");
                std::fs::create_dir_all(hooks.parent().unwrap()).unwrap();
                std::fs::write(hooks, "{}").unwrap();

                let refused = seated(&f).await;

                let Err(SessionError::Refused(said)) = refused else {
                    panic!("{refused:?}");
                };
                assert!(said.contains(".agents/hooks.json"), "{said}");
                f.assert_nothing_left(&f.sessions, ProjectId::random());
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seat_is_never_resumed() {
                let f = machine("0").await;
                let id = seated(&f).await.unwrap();
                let resume = Resume {
                    provider: Provider::Antigravity,
                    ..resume_of(WorkspaceId::random(), id)
                };

                let refused = resumed_seat(&f.sessions.inner, f.worktree.path(), &resume).await;

                let Err(SessionError::Refused(said)) = refused else {
                    panic!("an Antigravity seat was resumed");
                };
                assert_eq!(said, "an Antigravity council seat cannot be resumed.");
                let manual = Resume {
                    from: SessionId::random(),
                    ..resume
                };
                let allowed = resumed_seat(&f.sessions.inner, f.worktree.path(), &manual).await;
                assert!(matches!(allowed, Ok(None)));
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seat_whose_workspace_was_archived_is_still_never_resumed() {
                let mut f = machine("0").await;
                let (workspace, project) = (WorkspaceId::random(), ProjectId::random());
                let id = seated_in(&f, workspace, project).await.unwrap();
                let own = folder(&f.sessions_dir(), id);
                f.sessions.end_factory(workspace).await.unwrap();
                f.archive(workspace, project, true);
                until("the seat's folder to go", || !own.exists()).await;
                let resume = Resume {
                    provider: Provider::Antigravity,
                    ..resume_of(workspace, id)
                };

                for restarted in [false, true] {
                    if restarted {
                        f.restart().await;
                        tokio::time::sleep(SWEEP_EVERY * 2).await;
                    }
                    let refused = resumed_seat(&f.sessions.inner, f.worktree.path(), &resume).await;

                    let Err(SessionError::Refused(said)) = refused else {
                        panic!("restarted: {restarted}, a swept Antigravity seat was resumed");
                    };
                    assert_eq!(said, "an Antigravity council seat cannot be resumed.");
                }
            }

            #[tokio::test(flavor = "multi_thread")]
            async fn a_seat_that_cannot_be_marked_does_not_start() {
                let f = machine("0").await;
                std::fs::write(f.data.path().join("agy"), "").unwrap();

                let refused = seated(&f).await;

                assert!(
                    matches!(refused, Err(SessionError::Io { .. })),
                    "{refused:?}"
                );
                f.assert_nothing_left(&f.sessions, ProjectId::random());
            }

            #[test]
            fn a_follow_ups_path_is_the_one_an_antigravity_seats_settings_allow() {
                let data = tempfile::tempdir().unwrap();
                let real = data.path().canonicalize().unwrap().join("real");
                std::fs::create_dir(&real).unwrap();
                let link = data.path().join("link");
                std::os::unix::fs::symlink(&real, &link).unwrap();

                assert_eq!(messages_home(link, Provider::Antigravity).unwrap(), real);
            }
        }

        fn seat(project: ProjectId) -> CouncilStart {
            CouncilStart {
                provider: Provider::Claude,
                project,
                lens: CouncilLens::Correctness,
                label: "correctness".into(),
                model: SEAT_MODEL.into(),
                effort: EFFORT.into(),
            }
        }

        fn flag(args: &[String], name: &str) -> Option<String> {
            args.iter()
                .position(|a| a == name)
                .map(|i| args[i + 1].clone())
        }

        async fn start_seat(f: &Fx, workspace: WorkspaceId, project: ProjectId) -> SessionId {
            f.sessions
                .start_council_session(
                    workspace,
                    f.worktree.path(),
                    seat(project),
                    Fx::message(SEAT_LINE),
                )
                .await
                .unwrap()
        }

        fn settings_of(f: &Fx, id: SessionId) -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(f.settings_file(id)).unwrap()).unwrap()
        }

        fn rules(settings: &serde_json::Value, key: &str) -> Vec<String> {
            settings["permissions"][key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|rule| rule.as_str().map(str::to_owned))
                .collect()
        }

        async fn ended(f: &Fx, id: SessionId) -> Option<SessionState> {
            until("the seat to end", || {
                f.state(id).is_some_and(SessionState::is_ended)
            })
            .await;
            f.state(id)
        }

        #[test]
        fn a_refusal_the_check_noted_in_its_own_file_is_counted_with_the_daemons() {
            let kept = tempfile::tempdir().unwrap();
            let folder = kept.path().join("seat");
            std::fs::create_dir(&folder).unwrap();
            let by_check = kept.path().join("by-check");
            note_refusal(&seat_refusals(&folder)).unwrap();
            assert_eq!(all_refusals_in(&folder), 1);
            let named = folder.join(SEAT_REFUSALS_OF_CHECK);
            std::fs::write(named, by_check.as_os_str().as_bytes()).unwrap();
            std::fs::write(&by_check, "").unwrap();
            assert_eq!(all_refusals_in(&folder), 1);
            note_refusal(&by_check).unwrap();
            note_refusal(&by_check).unwrap();
            assert_eq!(all_refusals_in(&folder), 3);
        }

        #[test]
        fn a_check_whose_own_file_is_no_plain_file_counts_as_refused() {
            let kept = tempfile::tempdir().unwrap();
            let folder = kept.path().join("seat");
            std::fs::create_dir(&folder).unwrap();
            let by_check = kept.path().join("by-check");
            let named = folder.join(SEAT_REFUSALS_OF_CHECK);
            std::fs::write(&named, by_check.as_os_str().as_bytes()).unwrap();
            assert_eq!(all_refusals_in(&folder), u32::MAX);
            let empty = kept.path().join("empty");
            std::fs::write(&empty, "").unwrap();
            std::os::unix::fs::symlink(&empty, &by_check).unwrap();
            assert_eq!(all_refusals_in(&folder), u32::MAX);
            std::fs::remove_file(&by_check).unwrap();
            std::fs::create_dir(&by_check).unwrap();
            assert_eq!(all_refusals_in(&folder), u32::MAX);
            std::fs::remove_file(&named).unwrap();
            std::fs::create_dir(&named).unwrap();
            assert_eq!(all_refusals_in(&folder), u32::MAX);
        }

        #[tokio::test]
        async fn a_seats_refusals_file_is_made_empty_and_this_users_only_when_it_starts() {
            use std::os::unix::fs::PermissionsExt as _;
            let f = Fx::new(SEAT_SCRIPT).await;

            let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;

            let path = seat_refusals(&folder(&f.sessions_dir(), id));
            let made = std::fs::metadata(&path).unwrap();
            assert_eq!(made.permissions().mode() & 0o777, 0o600);
            assert_eq!(made.len(), 0);
            assert_eq!(f.sessions.seat_reads_refused(id), 0);
            note_refusal(&path).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), SEAT_REFUSAL);
        }

        #[tokio::test]
        async fn a_seat_starts_read_only_on_its_own_model_with_no_github_token_hub_or_lessons() {
            let f = Fx::new(SEAT_SCRIPT).await;
            let project = ProjectId::random();

            let id = start_seat(&f, WorkspaceId::random(), project).await;

            let seen = f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let args = args(&seen);
            assert_eq!(
                flag(&args, "--model").as_deref(),
                Some(SEAT_MODEL),
                "{args:?}"
            );
            assert_eq!(flag(&args, "--effort").as_deref(), Some(EFFORT), "{args:?}");
            assert_eq!(
                flag(&args, "--tools").as_deref(),
                Some("Read,Grep,Glob"),
                "{args:?}"
            );
            assert_eq!(
                flag(&args, "--setting-sources").as_deref(),
                Some(""),
                "{args:?}"
            );
            assert!(
                args.contains(&"--dangerously-skip-permissions".to_owned()),
                "{args:?}"
            );
            for absent in ["--add-dir", "--plugin-dir", "--append-system-prompt"] {
                assert!(!args.iter().any(|a| a == absent), "{absent}: {args:?}");
            }
            assert_eq!(value(&seen, "GH_TOKEN=").as_deref(), Some(""), "{seen}");
            assert_eq!(value(&seen, "GITHUB_TOKEN=").as_deref(), Some(""), "{seen}");
            assert!(
                value(&seen, "FOUNDRY_GIT_TOKEN=").is_none_or(|v| v.is_empty()),
                "{seen}"
            );
            assert!(!seen.contains(TOKEN), "{seen}");

            let settings = settings_of(&f, id);
            assert!(
                !rules(&settings, "allow")
                    .iter()
                    .any(|rule| rule.contains("lessons")),
                "{settings}"
            );
            assert!(
                rules(&settings, "additionalDirectories").is_empty(),
                "{settings}"
            );
            let curl = f.sessions_dir().join(format!("{id}.curl"));
            assert_eq!(
                settings["hooks"]["PreToolUse"],
                claude::council_settings_json(
                    &curl,
                    &seat_refusals(&folder(&f.sessions_dir(), id))
                )["hooks"]["PreToolUse"],
                "{settings}"
            );
            assert!(
                !crate::skills::folder(f.data.path(), id)
                    .join("lessons")
                    .exists()
            );
            let typed: String = serde_json::from_str(&value(&seen, "PROMPT=").unwrap()).unwrap();
            assert_eq!(typed, SEAT_LINE);
            assert_eq!(f.sessions.is_factory(id), Some(project));
            assert!(f.sessions.is_gate_session(id));
        }

        #[tokio::test]
        async fn a_seats_read_inside_its_worktree_is_allowed_and_one_outside_is_denied_and_counted()
        {
            let f = Fx::new(READS).await;
            let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;

            let seen = f.shown(id, |t| t.contains("outside-done")).await;

            let (inside, outside) = seen.split_once("inside-done").unwrap();
            assert!(inside.contains(ALLOW), "{seen}");
            assert!(!inside.contains(DENY), "{seen}");
            assert!(outside.contains(DENY), "{seen}");
            assert!(outside.contains("/etc/passwd is outside"), "{seen}");
            assert_eq!(f.sessions.seat_reads_refused(id), 1);
        }

        #[tokio::test]
        async fn a_seat_reads_its_own_message_files_in_its_session_folder() {
            let f = Fx::new(IDLE_SEAT).await;
            let id = idle_seat(&f).await;
            let messages = folder(&f.sessions_dir(), id).join(MESSAGES);
            std::fs::create_dir_all(&messages).unwrap();
            let file = messages.join("brief.md");
            std::fs::write(&file, "the brief").unwrap();

            let answer = asked(
                &f,
                id,
                "Read",
                serde_json::json!({"file_path": file}),
                Duration::ZERO,
            )
            .await;

            assert_eq!(answer.status, 200, "{}", answer.body);
            assert!(answer.body.contains(ALLOW), "{}", answer.body);
            assert_eq!(f.sessions.seat_reads_refused(id), 0);
        }

        #[tokio::test]
        async fn a_daemon_that_adopts_a_seat_still_answers_its_reads() {
            let mut f = Fx::new(AFTER_RESTART).await;
            let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;
            f.shown(id, |t| t.contains("before-restart")).await;

            f.restart().await;
            f.type_keys(id, b"\n".to_vec()).await;

            let seen = f.shown(id, |t| t.contains("after-restart")).await;
            let (refused, globbed) = seen.split_once("refused-done").unwrap();
            assert!(refused.contains("/etc/passwd is outside"), "{seen}");
            assert!(globbed.contains(ALLOW), "{seen}");
            assert!(!globbed.contains(DENY), "{seen}");
            assert_eq!(f.sessions.seat_reads_refused(id), 1);
            assert!(f.sessions.is_gate_session(id));
        }

        #[tokio::test]
        async fn a_read_refused_before_a_restart_is_still_counted_after_it() {
            let mut f = Fx::new(ACROSS_A_RESTART).await;
            let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;
            f.shown(id, |t| t.contains("before-restart")).await;
            assert_eq!(f.sessions.seat_reads_refused(id), 1);

            f.restart().await;
            assert_eq!(f.sessions.seat_reads_refused(id), 1);
            f.type_keys(id, b"\n".to_vec()).await;

            let seen = f.shown(id, |t| t.contains("after-restart")).await;
            assert!(seen.contains("/etc/hostname is outside"), "{seen}");
            assert_eq!(f.sessions.seat_reads_refused(id), 2);
        }

        #[tokio::test]
        async fn a_refusal_count_that_cannot_be_read_is_the_most_there_is() {
            let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;
            let id = start_seat(&f, WorkspaceId::random(), ProjectId::random()).await;
            f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            assert_eq!(f.sessions.seat_reads_refused(id), 0);

            let refusals = seat_refusals(&folder(&f.sessions_dir(), id));
            std::fs::remove_file(&refusals).unwrap();
            std::fs::create_dir(&refusals).unwrap();

            assert_eq!(f.sessions.seat_reads_refused(id), u32::MAX);
        }

        const IDLE_SEAT: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";

        struct Answer {
            status: axum::http::StatusCode,
            body: String,
            after: Duration,
        }

        async fn asked(
            f: &Fx,
            id: SessionId,
            tool: &str,
            input: serde_json::Value,
            ago: Duration,
        ) -> Answer {
            let inner = f.sessions.inner.clone();
            let live = inner.live(id).unwrap();
            let started = Instant::now().checked_sub(ago).unwrap();
            let call = serde_json::json!({
                "hook_event_name": "PreToolUse",
                "tool_name": tool,
                "tool_input": input,
            });
            let response = crate::sessions::hooks::answered(
                inner,
                live,
                crate::sessions::state::Hook::PreToolUse,
                call,
                started,
            )
            .await;
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            Answer {
                status,
                body: String::from_utf8(body.to_vec()).unwrap(),
                after: started.elapsed(),
            }
        }

        async fn idle_seat(f: &Fx) -> SessionId {
            let id = start_seat(f, WorkspaceId::random(), ProjectId::random()).await;
            f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            id
        }

        fn check_gives_up() -> Duration {
            Duration::from_secs(claude::SEAT_CHECK_SECONDS)
        }

        #[tokio::test]
        async fn a_valid_read_is_allowed_before_the_check_gives_up_while_the_store_takes_no_write()
        {
            let f = Fx::new(IDLE_SEAT).await;
            let id = idle_seat(&f).await;
            {
                let store = f.store.lock().unwrap();
                store.fail(Op::Apply("session"), usize::MAX);
                store.fail(Op::ApplyFactory, usize::MAX);
            }

            let answer = asked(
                &f,
                id,
                "Read",
                serde_json::json!({"file_path": "src/lib.rs"}),
                Duration::from_millis(2800),
            )
            .await;

            assert_eq!(answer.status, 200, "{}", answer.body);
            assert!(answer.body.contains(ALLOW), "{}", answer.body);
            assert!(answer.after < check_gives_up(), "{:?}", answer.after);
            assert_eq!(f.sessions.seat_reads_refused(id), 0);
        }

        #[tokio::test]
        async fn a_read_outside_is_refused_and_counted_while_the_store_takes_no_write() {
            let f = Fx::new(IDLE_SEAT).await;
            let id = idle_seat(&f).await;
            {
                let store = f.store.lock().unwrap();
                store.fail(Op::Apply("session"), usize::MAX);
                store.fail(Op::ApplyFactory, usize::MAX);
            }

            let answer = asked(
                &f,
                id,
                "Read",
                serde_json::json!({"file_path": "/etc/passwd"}),
                Duration::from_millis(2800),
            )
            .await;

            assert_eq!(answer.status, 200, "{}", answer.body);
            assert!(answer.body.contains(DENY), "{}", answer.body);
            assert!(answer.after < check_gives_up(), "{:?}", answer.after);
            assert_eq!(f.sessions.seat_reads_refused(id), 1);
        }

        #[tokio::test]
        async fn a_stop_after_a_read_answered_before_it_was_recorded_leaves_the_seat_at_rest() {
            let f = Fx::new(IDLE_SEAT).await;
            let id = idle_seat(&f).await;
            {
                let store = f.store.lock().unwrap();
                store.fail(Op::Apply("session"), usize::MAX);
                store.fail(Op::ApplyFactory, usize::MAX);
            }
            let answer = asked(
                &f,
                id,
                "Read",
                serde_json::json!({"file_path": "src/lib.rs"}),
                Duration::from_millis(3800),
            )
            .await;
            assert!(answer.body.contains(ALLOW), "{}", answer.body);
            assert!(!f.sessions.at_rest(id));
            f.store.lock().unwrap().clear_faults();

            let inner = f.sessions.inner.clone();
            let live = inner.live(id).unwrap();
            let stopped = crate::sessions::hooks::answered(
                inner,
                live,
                crate::sessions::state::Hook::Stop,
                serde_json::json!({"hook_event_name": "Stop", "background_tasks": []}),
                Instant::now(),
            )
            .await;
            assert_eq!(stopped.status(), axum::http::StatusCode::NO_CONTENT);
            tokio::time::sleep(Duration::from_secs(3)).await;

            assert!(f.sessions.at_rest(id));
        }

        #[tokio::test]
        async fn a_wildcard_check_that_runs_out_of_time_is_refused_in_time_and_not_counted() {
            let f = Fx::new(IDLE_SEAT).await;
            let id = idle_seat(&f).await;
            std::fs::create_dir_all(f.worktree.path().join("crate/tests")).unwrap();

            let answer = asked(
                &f,
                id,
                "Glob",
                serde_json::json!({"pattern": "**/tests/*.rs"}),
                check_gives_up() - Duration::from_millis(500),
            )
            .await;

            assert_eq!(answer.status, 200, "{}", answer.body);
            assert!(answer.body.contains(DENY), "{}", answer.body);
            assert!(
                answer.body.contains("took too long to check"),
                "{}",
                answer.body
            );
            assert!(answer.after < check_gives_up(), "{:?}", answer.after);
            assert_eq!(f.sessions.seat_reads_refused(id), 0);
        }

        #[tokio::test]
        async fn a_refusal_answered_after_the_check_gave_up_adds_no_line_to_the_refusals() {
            let f = Fx::new(IDLE_SEAT).await;
            let id = idle_seat(&f).await;
            let outside = serde_json::json!({"file_path": "/etc/passwd"});

            let late = asked(&f, id, "Read", outside.clone(), check_gives_up()).await;
            assert!(late.body.contains(DENY), "{}", late.body);
            assert_eq!(f.sessions.seat_reads_refused(id), 0);

            let in_time = asked(&f, id, "Read", outside, Duration::ZERO).await;
            assert!(in_time.body.contains(DENY), "{}", in_time.body);
            assert_eq!(f.sessions.seat_reads_refused(id), 1);
        }

        #[tokio::test]
        async fn ending_one_seat_leaves_the_gate_session_and_the_other_seat_running() {
            let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;
            let workspace = WorkspaceId::random();
            let project = ProjectId::random();
            let gate = f
                .sessions
                .start_gate_session(
                    workspace,
                    f.worktree.path(),
                    GateStart {
                        project,
                        model: MODEL.into(),
                        effort: EFFORT.into(),
                    },
                    f.line(),
                )
                .await
                .unwrap();
            let one = start_seat(&f, workspace, project).await;
            let two = start_seat(&f, workspace, project).await;
            for id in [gate, one, two] {
                f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            }

            f.sessions.end_factory_session(one).await.unwrap();

            assert_eq!(ended(&f, one).await, Some(SessionState::Finished));
            tokio::time::sleep(Duration::from_millis(200)).await;
            for id in [gate, two] {
                assert!(
                    !f.state(id).is_some_and(SessionState::is_ended),
                    "{:?}",
                    f.state(id)
                );
            }
            let mut running = vec![gate, two];
            running.sort();
            assert_eq!(f.sessions.factory_sessions(project), running);
        }

        #[tokio::test]
        async fn a_begin_looks_among_the_sessions_but_the_seats() {
            let f = Fx::new("- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n").await;
            let workspace = WorkspaceId::random();
            let project = ProjectId::random();
            let seat = start_seat(&f, workspace, project).await;
            f.shown(seat, |t| value(t, "PROMPT=").is_some()).await;

            assert_eq!(f.sessions.factory_sessions(project), [seat]);
            assert!(f.sessions.factory_sessions_but_seats(project).is_empty());

            let gate = f
                .sessions
                .start_gate_session(
                    workspace,
                    f.worktree.path(),
                    GateStart {
                        project,
                        model: MODEL.into(),
                        effort: EFFORT.into(),
                    },
                    f.line(),
                )
                .await
                .unwrap();
            f.shown(gate, |t| value(t, "PROMPT=").is_some()).await;

            assert_eq!(f.sessions.factory_sessions_but_seats(project), [gate]);
            assert!(
                f.sessions
                    .factory_sessions_but_seats(ProjectId::random())
                    .is_empty()
            );
            let mut both = vec![seat, gate];
            both.sort();
            assert_eq!(f.sessions.factory_sessions(project), both);
        }

        #[tokio::test]
        async fn ending_a_session_the_daemon_does_not_know_is_not_an_error() {
            let f = Fx::new("- wait_input\n").await;

            f.sessions
                .end_factory_session(SessionId::random())
                .await
                .unwrap();

            assert_eq!(f.sessions.seat_reads_refused(SessionId::random()), 0);
        }

        fn factory_settings(model: &str, effort: &str) -> FactorySettings {
            FactorySettings {
                model: model.into(),
                effort: effort.into(),
                ..FactorySettings::default()
            }
        }

        #[test]
        fn every_seat_of_the_list_starts_on_its_own_agent_under_its_own_name() {
            use foundry_proto::settings::{CouncilSettings, LensSeat, SeatAgent};
            let on = |lens, provider| LensSeat {
                lens,
                seat: CouncilSeat {
                    agent: Some(SeatAgent {
                        provider,
                        model: "a-model".into(),
                        effort: Some("low".into()),
                    }),
                    ..CouncilSeat::default()
                },
            };
            let settings = SharedSettings {
                factory: Some(factory_settings("opus", "high")),
                council: CouncilSettings::of(vec![
                    on(CouncilLens::ShippingRisk, Provider::Grok),
                    LensSeat {
                        lens: CouncilLens::Intent,
                        seat: CouncilSeat::default(),
                    },
                    on(CouncilLens::ShippingRisk, Provider::Codex),
                ]),
                ..SharedSettings::default()
            };

            let starts = CouncilStart::for_seats(ProjectId::random(), &settings);
            let said: Vec<_> = starts
                .iter()
                .map(|start| (start.label.as_str(), start.provider, start.model.as_str()))
                .collect();

            assert_eq!(
                said,
                [
                    ("shipping_risk 1", Provider::Grok, "a-model"),
                    ("intent", Provider::Claude, "opus"),
                    ("shipping_risk 2", Provider::Codex, "a-model"),
                ]
            );
        }

        #[test]
        fn a_seat_with_no_model_of_its_own_takes_the_fleets_whatever_its_project_sets() {
            let project = ProjectId::random();
            let own = foundry_proto::factory::ProjectFactory {
                model: "sonnet".into(),
                effort: "low".into(),
                ..Default::default()
            };
            let settings = SharedSettings {
                factory: Some(factory_settings("opus", "high")),
                project_factory: [(project, own)].into(),
                ..SharedSettings::default()
            };
            let starts = CouncilStart::for_seats(project, &settings);
            assert!(!starts.is_empty());
            for start in starts {
                assert_eq!((&*start.model, &*start.effort), ("opus", "high"));
            }
        }

        #[test]
        fn a_seat_with_its_model_and_effort_set_runs_on_both() {
            let project = ProjectId::random();
            let mut settings = SharedSettings {
                factory: Some(factory_settings("opus", "high")),
                ..SharedSettings::default()
            };
            settings.council = settings.council.clone().with(
                foundry_proto::settings::CouncilLens::ShippingRisk,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some("sonnet".into()),
                    effort: Some("low".into()),
                },
            );

            let start = CouncilStart::for_seat(project, CouncilLens::ShippingRisk, &settings);

            assert_eq!(start.project, project);
            assert_eq!(start.lens, CouncilLens::ShippingRisk);
            assert_eq!(
                (start.model.as_str(), start.effort.as_str()),
                ("sonnet", "low")
            );
        }

        #[test]
        fn a_seat_with_only_a_model_takes_its_effort_from_the_factory() {
            let mut settings = SharedSettings {
                factory: Some(factory_settings("opus", "medium")),
                ..SharedSettings::default()
            };
            settings.council = settings.council.clone().with(
                foundry_proto::settings::CouncilLens::Intent,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some("sonnet".into()),
                    effort: None,
                },
            );

            let start = CouncilStart::for_seat(ProjectId::random(), CouncilLens::Intent, &settings);

            assert_eq!(start.lens, CouncilLens::Intent);
            assert_eq!(
                (start.model.as_str(), start.effort.as_str()),
                ("sonnet", "medium")
            );
        }

        #[test]
        fn a_seat_with_neither_set_takes_both_from_the_factory_or_its_defaults() {
            let mut settings = SharedSettings {
                factory: Some(factory_settings("haiku", "max")),
                ..SharedSettings::default()
            };
            settings.council = settings.council.clone().with(
                foundry_proto::settings::CouncilLens::ShippingRisk,
                CouncilSeat {
                    agent: None,
                    codex: None,
                    model: Some("sonnet".into()),
                    effort: Some("low".into()),
                },
            );

            let set =
                CouncilStart::for_seat(ProjectId::random(), CouncilLens::Correctness, &settings);
            settings.factory = None;
            let unset =
                CouncilStart::for_seat(ProjectId::random(), CouncilLens::Correctness, &settings);

            assert_eq!((set.model.as_str(), set.effort.as_str()), ("haiku", "max"));
            let defaults = FactorySettings::default();
            assert_eq!(
                (unset.model, unset.effort),
                (defaults.model, defaults.effort)
            );
        }
    }

    mod seat_saved_output {
        use foundry_proto::factory::AccountStatus;
        use foundry_proto::settings::CouncilLens;

        use super::*;

        const IDLE: &str = "- hook: {event: SessionStart}\n- wait_prompt\n- wait_input\n";
        const OWN: &str = "0b7f3c52-6a0e-4a53-9a39-0a1b2c3d4e5f";
        const OTHER: &str = "9d2e8f10-1c4b-4c57-8f0e-6f7a8b9c0d1e";
        const ALLOW: &str = r#""permissionDecision":"allow""#;
        const DENY: &str = r#""permissionDecision":"deny""#;

        async fn seat(f: &Fx) -> SessionId {
            let start = CouncilStart {
                project: ProjectId::random(),
                lens: CouncilLens::Correctness,
                label: "correctness".into(),
                provider: Provider::Claude,
                model: MODEL.into(),
                effort: EFFORT.into(),
            };
            let line = Fx::message("Review the change.");
            let id = f
                .sessions
                .start_council_session(WorkspaceId::random(), f.worktree.path(), start, line)
                .await
                .unwrap();
            f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            id
        }

        fn saved(config: &Path, worktree: &Path, conversation: &str) -> PathBuf {
            let project = std::fs::canonicalize(worktree)
                .unwrap()
                .to_str()
                .unwrap()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            let folder = config
                .join("projects")
                .join(project)
                .join(conversation)
                .join("tool-results");
            std::fs::create_dir_all(&folder).unwrap();
            let file = folder.join("toolu_1.txt");
            std::fs::write(&file, "kept").unwrap();
            file
        }

        fn hold_default(f: &Fx, config: &Path) {
            f.sessions
                .login()
                .hold(f.me, f.store.clone(), Some(config.to_path_buf()));
        }

        async fn read(f: &Fx, id: SessionId, file: &Path) -> String {
            read_since(f, id, file, Instant::now()).await
        }

        async fn read_since(f: &Fx, id: SessionId, file: &Path, started: Instant) -> String {
            let inner = f.sessions.inner.clone();
            let live = inner.live(id).unwrap();
            let call = serde_json::json!({
                "hook_event_name": "PreToolUse",
                "session_id": OWN,
                "tool_name": "Read",
                "tool_input": {"file_path": file},
            });
            let response = crate::sessions::hooks::answered(
                inner,
                live,
                crate::sessions::state::Hook::PreToolUse,
                call,
                started,
            )
            .await;
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            String::from_utf8(body.to_vec()).unwrap()
        }

        async fn allows(f: &Fx, id: SessionId, file: &Path) {
            let before = f.sessions.seat_reads_refused(id);
            let answer = read(f, id, file).await;
            assert!(answer.contains(ALLOW), "{answer}");
            assert_eq!(f.sessions.seat_reads_refused(id), before);
        }

        async fn refuses(f: &Fx, id: SessionId, file: &Path) {
            let before = f.sessions.seat_reads_refused(id);
            let answer = read(f, id, file).await;
            assert!(answer.contains(DENY), "{answer}");
            assert_eq!(f.sessions.seat_reads_refused(id), before + 1);
        }

        #[tokio::test]
        async fn a_seat_reads_its_own_under_the_daemons_default_folder_before_and_after_a_restart()
        {
            let mut f = Fx::new(IDLE).await;
            let config = f.data.path().join("claude-config");
            hold_default(&f, &config);
            let id = seat(&f).await;
            let own = saved(&config, f.worktree.path(), OWN);
            let other = saved(&config, f.worktree.path(), OTHER);
            let home = saved(&f.git_home.path().join(".claude"), f.worktree.path(), OWN);

            allows(&f, id, &own).await;
            refuses(&f, id, &other).await;
            refuses(&f, id, &home).await;
            f.restart().await;
            hold_default(&f, &config);
            allows(&f, id, &own).await;
            refuses(&f, id, &other).await;
            refuses(&f, id, &home).await;
        }

        #[tokio::test]
        async fn a_seat_on_an_account_reads_its_own_under_that_accounts_folder_only() {
            let mut f = Fx::new(IDLE).await;
            account_at_start::held(&mut f).await;
            let account = account_at_start::account(&f, "a@example.com", AccountStatus::Ready);
            let id = seat(&f).await;
            let default = f.data.path().join("default-login");
            let directory = Path::new(&account.directory);
            let own = saved(directory, f.worktree.path(), OWN);
            let other = saved(directory, f.worktree.path(), OTHER);
            let at_default = saved(&default, f.worktree.path(), OWN);

            allows(&f, id, &own).await;
            refuses(&f, id, &other).await;
            refuses(&f, id, &at_default).await;
            f.restart().await;
            hold_default(&f, &default);
            allows(&f, id, &own).await;
            refuses(&f, id, &other).await;
            refuses(&f, id, &at_default).await;
        }

        #[tokio::test]
        async fn a_read_is_answered_while_the_sessions_record_is_being_written() {
            let f = Fx::new(IDLE).await;
            let config = f.data.path().join("claude-config");
            hold_default(&f, &config);
            let id = seat(&f).await;
            let own = saved(&config, f.worktree.path(), OWN);
            let in_worktree = f.worktree.path().join("a.rs");
            std::fs::write(&in_worktree, "kept").unwrap();
            let live = f.sessions.inner.live(id).unwrap();
            let _written = live.body.lock().await;
            let almost_over = Instant::now()
                .checked_sub(Duration::from_millis(3500))
                .unwrap();

            for file in [&in_worktree, &own] {
                let answer = tokio::time::timeout(
                    Duration::from_secs(10),
                    read_since(&f, id, file, almost_over),
                )
                .await
                .expect("the read waits for the record's lock");
                assert!(answer.contains(ALLOW), "{answer}");
            }
            assert_eq!(f.sessions.seat_reads_refused(id), 0);
        }

        #[tokio::test]
        async fn a_director_thread_reads_its_own_and_no_other_sessions() {
            let f = Fx::new(IDLE).await;
            let folder = f.data.path().join("director/conversation");
            std::fs::create_dir_all(&folder).unwrap();
            let start = ThreadSessionStart {
                kind: ThreadSessionKind::Conversation,
                effort: EFFORT.into(),
            };
            let id = f
                .sessions
                .start_thread_session(WorkspaceId::random(), &folder, start, "Read and answer.")
                .await
                .unwrap();
            f.shown(id, |t| value(t, "PROMPT=").is_some()).await;
            let config = f.data.path().join("claude-config");
            hold_default(&f, &config);
            let own = saved(&config, &folder, OWN);
            let other = saved(&config, &folder, OTHER);

            allows(&f, id, &own).await;
            refuses(&f, id, &other).await;
        }
    }

    mod issued_keys {
        use foundry_proto::factory::KeysMode;

        use super::*;
        use crate::sessions::tests::issued_keys::{Keyed, NoGatewayReads, get_key, keyed};

        const REVOKED: &str = "sessions cannot start: the gateway has revoked this machine";

        async fn in_mode(f: &mut Fx, mode: KeysMode, secrets: Arc<dyn Secrets>) -> Keyed {
            f.server.abort();
            let _ = (&mut f.server).await;
            let keyed = keyed(mode, f.data.path());
            let sessions = f
                .again_using(Some(secrets))
                .with_session_keys(mode, keyed.keys.clone());
            drop(std::mem::replace(&mut f.sessions, sessions));
            f.server = serve(&f.listener, &f.sessions);
            keyed
        }

        async fn adopted(f: &mut Fx, mode: KeysMode, secrets: Arc<dyn Secrets>) -> Keyed {
            f.server.abort();
            let _ = (&mut f.server).await;
            let keyed = keyed(mode, f.data.path());
            let sessions = f
                .again_using(Some(secrets))
                .with_session_keys(mode, keyed.keys.clone());
            drop(std::mem::replace(&mut f.sessions, sessions));
            f.sessions.adopt().await;
            f.server = serve(&f.listener, &f.sessions);
            keyed
        }

        fn given(f: &Fx, id: SessionId) -> serde_json::Value {
            let given = f.sessions_dir().join(format!("{id}.given"));
            serde_json::from_str(&std::fs::read_to_string(given).unwrap()).unwrap()
        }

        #[tokio::test]
        async fn a_factory_start_in_issued_mode_gives_gh_token_and_no_model_key() {
            let mut f = Fx::new(&format!(
                "{IDLE}- print_env: ANTHROPIC_AUTH_TOKEN\n- print_env: GH_TOKEN\n- wait_input\n"
            ))
            .await;
            let secrets = f.secrets.clone();
            let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;

            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
            let seen = f.shown(id, |t| value(t, "GH_TOKEN=").is_some()).await;
            assert_eq!(value(&seen, "ANTHROPIC_AUTH_TOKEN=").as_deref(), Some(""));
            assert!(!seen.contains(&f.key), "{seen}");
            assert_eq!(keyed.issuer.issues(), 1);
            let settings: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(f.sessions_dir().join(format!("{id}.json"))).unwrap(),
            )
            .unwrap();
            assert!(settings["apiKeyHelper"].is_string(), "{settings}");
        }

        #[tokio::test]
        async fn a_factory_session_adopted_in_issued_mode_holds_gh_token_and_no_model_key() {
            let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
            let secrets = f.secrets.clone();
            let before = in_mode(&mut f, KeysMode::Issued, secrets).await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            until("the session to be idle", || {
                f.state(id) == Some(SessionState::Idle)
            })
            .await;

            let secrets = f.secrets.clone();
            let after = adopted(&mut f, KeysMode::Issued, secrets).await;

            assert_eq!(given(&f, id), serde_json::json!({ "GH_TOKEN": TOKEN }));
            assert!(
                !std::fs::read_to_string(f.sessions_dir().join(format!("{id}.given")))
                    .unwrap()
                    .contains(&f.key)
            );
            assert_eq!(before.issuer.issues(), 1);
            assert_eq!(before.issuer.revokes(), 0);
            assert_eq!(after.issuer.urls(), Vec::<String>::new());
            assert!(f.secrets.hidden().unwrap().contains(&TOKEN.to_owned()));
        }

        #[tokio::test]
        async fn a_held_session_key_in_a_final_message_is_hidden() {
            let mut f = Fx::new(&format!("{IDLE}- wait_input\n")).await;
            let secrets = f.secrets.clone();
            let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;
            let other = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            until("the other session to be idle", || {
                f.state(other) == Some(SessionState::Idle)
            })
            .await;
            let held = keyed.issuer.minted()[0].clone();
            f.rescript(&format!(
                "{IDLE}- stop: {{last_assistant_message: \"key {held} end\"}}\n- wait_input\n"
            ));
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            f.until_turn(id, 1, 0).await;

            assert_eq!(keyed.issuer.issues(), 2);
            assert_eq!(
                f.sessions.turn_text(id, 1).await.unwrap().message,
                "key *** end"
            );
        }

        #[tokio::test]
        async fn a_store_that_cannot_read_the_gateway_keys_still_starts_a_factory_session() {
            let mut f = Fx::new(&format!(
                "{IDLE}- print_env: ANTHROPIC_AUTH_TOKEN\n- wait_input\n"
            ))
            .await;
            let secrets = Arc::new(NoGatewayReads(f.secrets.clone()));
            let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;

            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            let seen = f
                .shown(id, |t| value(t, "ANTHROPIC_AUTH_TOKEN=").is_some())
                .await;
            assert_eq!(value(&seen, "ANTHROPIC_AUTH_TOKEN=").as_deref(), Some(""));
            assert_eq!(keyed.issuer.issues(), 1);
        }

        #[tokio::test]
        async fn a_refused_issue_ends_a_factory_start_as_a_missing_gateway_key_does() {
            let mut f = Fx::new("- wait_input\n").await;
            let secrets = f.secrets.clone();
            let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;
            keyed.issuer.queue(403, r#"{"error":"revoked"}"#);

            let error = f
                .sessions
                .start_factory(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    f.start_for(ProjectId::random()),
                    f.line(),
                )
                .await
                .unwrap_err();

            let SessionError::Refused(said) = error else {
                panic!("{error:?}");
            };
            assert_eq!(said, REVOKED);
            assert_eq!(f.session_records(), 0);
            let left = std::fs::read_dir(f.sessions_dir())
                .map(|dir| dir.flatten().count())
                .unwrap_or(0);
            assert_eq!(left, 0);
        }

        mod a_factory_attempt_resumed {
            use foundry_proto::factory::RunId;

            use super::*;
            use crate::sessions::FactoryResumed;

            fn attempt(n: u32) -> RunId {
                RunId::new("acme/widgets", 2007, n).unwrap()
            }

            async fn restore_panics(
                _: WorkspaceId,
                _: Option<String>,
            ) -> Result<Result<(), String>, SessionError> {
                panic!("nothing is restored");
            }

            fn curl_token(f: &Fx, id: SessionId) -> String {
                let config =
                    std::fs::read_to_string(f.sessions_dir().join(format!("{id}.curl"))).unwrap();
                let after = config.split("Bearer ").nth(1).unwrap();
                after.split('"').next().unwrap().to_owned()
            }

            fn key_route(f: &Fx, id: SessionId) -> String {
                format!(
                    "http://127.0.0.1:{}/hooks/{id}/key",
                    f.listener.local_addr().unwrap().port()
                )
            }

            #[tokio::test]
            async fn the_new_attempt_gets_its_own_issued_key_helper_and_key_route() {
                let mut f = Fx::new("").await;
                let transcript = f.data.path().join("conv-a.jsonl");
                std::fs::write(&transcript, "{}\n").unwrap();
                f.rescript(&format!(
                    "
- hook: {{event: SessionStart}}
- hook: {{event: UserPromptSubmit, session_id: conv-a, transcript_path: '{}'}}
- wait_input
- exit: 0
",
                    transcript.to_string_lossy()
                ));
                let secrets = f.secrets.clone();
                let keyed = in_mode(&mut f, KeysMode::Issued, secrets).await;
                let project = ProjectId::random();
                let old = f
                    .sessions
                    .start_factory(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        FactoryStart {
                            run: Some(attempt(1)),
                            ..f.start_for(project)
                        },
                        f.line(),
                    )
                    .await
                    .unwrap();
                until("the old attempt's conversation", || {
                    f.store
                        .lock()
                        .unwrap()
                        .session(old)
                        .unwrap()
                        .is_some_and(|r| r.body.conversation.is_some())
                })
                .await;
                f.type_keys(old, b"\n".to_vec()).await;
                until("the old attempt to end", || {
                    f.state(old).is_some_and(SessionState::is_ended)
                })
                .await;
                until("the old attempt's one revoke", || {
                    keyed.issuer.revokes() == 1
                })
                .await;
                assert_eq!(keyed.issuer.issued_for(), [old.to_string()]);
                assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
                f.rescript(&format!("{IDLE}- wait_input\n"));

                let worktree = f.worktree.path().to_path_buf();
                let outcome = f
                    .sessions
                    .resume_factory(old, attempt(2), restore_panics, |resume| {
                        let (f, worktree) = (&f, worktree.clone());
                        async move {
                            f.sessions
                                .start_factory_resumed(
                                    &worktree,
                                    &resume,
                                    FactoryStart {
                                        run: Some(attempt(2)),
                                        ..f.start_for(project)
                                    },
                                    Fx::message("carry on"),
                                    None,
                                )
                                .await
                        }
                    })
                    .await
                    .unwrap();

                let FactoryResumed::Started { session: id, .. } = outcome else {
                    panic!("{outcome:?}");
                };
                assert_ne!(id, old);
                let record = f.store.lock().unwrap().session(id).unwrap().unwrap();
                assert_eq!(record.body.resumed_from, Some(old));
                assert_eq!(record.body.run, Some(attempt(2)));
                assert_eq!(keyed.issuer.issued_for(), [old.to_string(), id.to_string()]);
                let keycurl = f.sessions_dir().join(format!("{id}.keycurl"));
                let settings: serde_json::Value = serde_json::from_str(
                    &std::fs::read_to_string(f.sessions_dir().join(format!("{id}.json"))).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    settings["apiKeyHelper"],
                    format!(
                        "curl -q -sS -f -m 10 --retry 3 --retry-connrefused -K {}",
                        crate::sessions::claude::shell_quote(&keycurl.to_string_lossy())
                    )
                );
                let token = curl_token(&f, id);
                let text = std::fs::read_to_string(&keycurl).unwrap();
                assert!(
                    text.contains(&format!("header = \"Authorization: Bearer {token}\"")),
                    "{text}"
                );
                assert!(
                    text.contains(&format!("url = \"{}\"", key_route(&f, id))),
                    "{text}"
                );
                let minted = keyed.issuer.minted();
                assert_eq!(minted.len(), 2);
                assert_eq!(
                    get_key(key_route(&f, id), Some(token)).await,
                    (200, minted[1].clone())
                );
                assert_eq!(keyed.issuer.revoked_for(), [old.to_string()]);
            }
        }
    }

    mod commit_identity {
        use std::collections::VecDeque;

        use super::*;
        use crate::github_http::{Method, Reply, Request as Call};

        pub const NAME: &str = "Mona Octocat";
        pub const EMAIL: &str = "583231+Factory-Bot@users.noreply.github.com";
        const FALLBACK_EMAIL: &str = "factory-bot@users.noreply.github.com";
        const NAMED: &str = r#"{"id":583231,"login":"Factory-Bot","name":"Mona Octocat"}"#;

        const IDENTITY_SCRIPT: &str = r"
- print_env: GIT_CONFIG_COUNT
- print_env: GIT_CONFIG_KEY_0
- print_env: GIT_CONFIG_VALUE_0
- print_env: GIT_CONFIG_KEY_1
- print_env: GIT_CONFIG_VALUE_1
- print_env: GIT_CONFIG_KEY_2
- print_env: GIT_CONFIG_VALUE_2
- wait_input
";

        type Answer = Result<(u16, String), String>;

        pub struct Scripted {
            answers: Mutex<VecDeque<Answer>>,
            asked: Mutex<Vec<(Method, String, String)>>,
        }

        impl Scripted {
            fn new(answers: impl IntoIterator<Item = Answer>) -> Arc<Scripted> {
                Arc::new(Scripted {
                    answers: Mutex::new(answers.into_iter().collect()),
                    asked: Mutex::default(),
                })
            }

            fn calls(&self) -> usize {
                self.asked.lock().unwrap().len()
            }
        }

        impl Http for Scripted {
            fn send(&self, call: &Call) -> Result<Reply, String> {
                self.asked.lock().unwrap().push((
                    call.method,
                    call.path.clone(),
                    call.bearer.clone(),
                ));
                self.answers
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("a call no answer was scripted for")
                    .map(|(status, body)| Reply { status, body })
            }

            fn api(&self) -> &str {
                "https://scripted.invalid"
            }
        }

        fn ok(body: &str) -> Answer {
            Ok((200, body.into()))
        }

        fn reading(answers: impl IntoIterator<Item = Answer>) -> (Arc<Scripted>, Identities) {
            let http = Scripted::new(answers);
            let identities = Identities::default();
            identities.read_with(http.clone());
            (http, identities)
        }

        pub fn octocat() -> (Arc<Scripted>, Identities) {
            reading([ok(NAMED)])
        }

        fn env_of(identities: &Identities) -> Vec<(String, String)> {
            let data = tempfile::tempdir().unwrap();
            let secrets = MemorySecrets::default();
            secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
            let own = data.path().join("own");
            factory_env(&secrets, LOGIN, data.path(), &own, identities).unwrap()
        }

        fn injected(identities: &Identities) -> (String, String) {
            let env = env_of(identities);
            let get = |name: &str| {
                let mut found = env.iter().filter(|(key, _)| key == name);
                let value = found.next().map(|(_, value)| value.clone());
                assert!(found.next().is_none(), "{name} is set twice");
                value.unwrap_or_else(|| panic!("no {name}"))
            };
            assert_eq!(get("GIT_CONFIG_COUNT"), "3");
            assert_eq!(get("GIT_CONFIG_KEY_0"), "credential.helper");
            assert_eq!(get("GIT_CONFIG_VALUE_0"), "");
            assert_eq!(get("GIT_CONFIG_KEY_1"), "user.name");
            assert_eq!(get("GIT_CONFIG_KEY_2"), "user.email");
            (get("GIT_CONFIG_VALUE_1"), get("GIT_CONFIG_VALUE_2"))
        }

        fn pair(name: &str, email: &str) -> (String, String) {
            (name.into(), email.into())
        }

        #[test]
        fn an_account_with_a_name_gives_its_name_and_its_noreply_address() {
            let (http, identities) = octocat();

            assert_eq!(injected(&identities), pair(NAME, EMAIL));

            assert_eq!(
                *http.asked.lock().unwrap(),
                [(Method::Get, "/user".to_owned(), TOKEN.to_owned())]
            );
        }

        #[test]
        fn an_account_with_no_usable_name_gives_its_login_as_github_spells_it() {
            for name in [
                r#","name":null"#,
                "",
                r#","name":"""#,
                r#","name":"  \t ""#,
                r#","name":"...""#,
                r#","name":"Mo\u0000na""#,
            ] {
                let body = format!(r#"{{"id":583231,"login":"Factory-Bot"{name}}}"#);
                let (_, identities) = reading([ok(&body)]);

                assert_eq!(injected(&identities), pair("Factory-Bot", EMAIL), "{body}");
            }
        }

        #[test]
        fn a_read_that_fails_gives_the_login_and_one_warning_and_a_later_start_reads_again() {
            for (failed, why) in [
                (Err("timeout: global".into()), "timeout: global"),
                (Ok((401, r#"{"message":"Bad credentials"}"#.into())), "401"),
                (Ok((503, NAMED.into())), "503"),
                (ok("<html>secret-body"), "could not be read"),
                (ok(r#"{"login":"Factory-Bot"}"#), "could not be read"),
            ] {
                let (http, identities) = reading([failed, ok(NAMED)]);
                let logged = Logged::default();
                let capture = logged.capture();

                assert_eq!(injected(&identities), pair(LOGIN, FALLBACK_EMAIL), "{why}");
                let warnings = logged.warnings();
                assert_eq!(warnings.len(), 1, "{why}: {}", logged.text());
                assert!(warnings[0].contains(LOGIN), "{warnings:?}");
                assert!(warnings[0].contains(why), "{warnings:?}");

                assert_eq!(injected(&identities), pair(NAME, EMAIL), "{why}");
                drop(capture);
                assert_eq!(http.calls(), 2, "{why}");
                assert_eq!(logged.warnings().len(), 1, "{}", logged.text());
                assert!(!logged.text().contains(TOKEN), "{}", logged.text());
                assert!(!logged.text().contains("secret-body"), "{}", logged.text());
            }
        }

        #[test]
        fn a_token_of_another_account_gives_the_login_and_one_warning_until_it_is_corrected() {
            let (http, identities) =
                reading([ok(r#"{"id":7,"login":"alice","name":"Alice"}"#), ok(NAMED)]);
            let logged = Logged::default();
            let capture = logged.capture();

            assert_eq!(injected(&identities), pair(LOGIN, FALLBACK_EMAIL));
            let warnings = logged.warnings();
            assert_eq!(warnings.len(), 1, "{}", logged.text());
            assert!(warnings[0].contains(LOGIN), "{warnings:?}");
            assert!(warnings[0].contains("alice"), "{warnings:?}");

            assert_eq!(injected(&identities), pair(NAME, EMAIL));
            drop(capture);
            assert_eq!(http.calls(), 2);
            assert_eq!(logged.warnings().len(), 1, "{}", logged.text());
            assert!(!logged.text().contains(TOKEN), "{}", logged.text());
        }

        #[test]
        fn an_account_read_once_is_kept_for_its_login_alone() {
            let (http, identities) = reading([
                ok(NAMED),
                ok(r#"{"id":7,"login":"other-bot","name":"Other"}"#),
            ]);

            assert_eq!(injected(&identities), pair(NAME, EMAIL));
            assert_eq!(injected(&identities), pair(NAME, EMAIL));
            assert_eq!(http.calls(), 1);

            let other = identities.of("other-bot", "ghp_other");
            assert_eq!(other.name, "Other");
            assert_eq!(other.email, "7+other-bot@users.noreply.github.com");
            assert_eq!(injected(&identities), pair(NAME, EMAIL));
            assert_eq!(http.calls(), 2);
        }

        #[test]
        fn the_session_gets_no_author_or_committer_variable() {
            let (_, identities) = octocat();
            let env = env_of(&identities);
            let named: Vec<&str> = env
                .iter()
                .map(|(name, _)| name.as_str())
                .filter(|name| name.starts_with("GIT_AUTHOR") || name.starts_with("GIT_COMMITTER"))
                .collect();
            assert!(named.is_empty(), "{named:?}");
        }

        struct Repo {
            home: TempDir,
            repo: TempDir,
            identities: Identities,
        }

        impl Repo {
            fn new() -> Repo {
                let repo = Repo {
                    home: tempfile::tempdir().unwrap(),
                    repo: tempfile::tempdir().unwrap(),
                    identities: octocat().1,
                };
                repo.ran(repo.git(&["init", "-q"]));
                repo
            }

            fn git(&self, args: &[&str]) -> Command {
                let mut git = factory_git(self.home.path(), args, &self.identities);
                git.current_dir(self.repo.path());
                for name in ["GIT_AUTHOR", "GIT_COMMITTER"] {
                    git.env_remove(format!("{name}_NAME"))
                        .env_remove(format!("{name}_EMAIL"));
                }
                git.env_remove("EMAIL");
                git
            }

            fn ran(&self, mut git: Command) -> String {
                let out = git.output().unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                String::from_utf8(out.stdout).unwrap().trim().to_owned()
            }

            fn head(&self) -> String {
                self.ran(self.git(&["log", "-1", "--format=%an <%ae> | %cn <%ce>"]))
            }

            fn commit(&self) -> Command {
                self.git(&["commit", "-q", "--allow-empty", "-m", "a build's commit"])
            }
        }

        fn both(who: &str) -> String {
            format!("{who} | {who}")
        }

        #[test]
        fn a_commit_on_a_machine_with_no_identity_is_authored_and_committed_as_the_account() {
            let repo = Repo::new();
            assert_eq!(std::fs::read_dir(repo.home.path()).unwrap().count(), 0);

            repo.ran(repo.commit());

            assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
        }

        #[test]
        fn a_commit_is_the_accounts_over_an_identity_in_the_global_and_the_repos_config() {
            let repo = Repo::new();
            std::fs::write(
                repo.home.path().join(".gitconfig"),
                "[user]\n\tname = Owner Name\n\temail = owner@example.com\n",
            )
            .unwrap();
            repo.ran(repo.commit());
            assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));

            repo.ran(repo.git(&["config", "--local", "user.name", "Repo Name"]));
            repo.ran(repo.git(&["config", "--local", "user.email", "repo@example.com"]));
            repo.ran(repo.commit());
            assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
        }

        const AUTHOR_AND_COMMITTER: &str = "[author]\n\tname = Owner Author\n\temail = author@owner\n\
             [committer]\n\tname = Owner Committer\n\temail = committer@owner\n";

        #[test]
        fn a_commit_is_the_accounts_over_an_author_and_a_committer_in_the_config() {
            let repo = Repo::new();
            std::fs::write(repo.home.path().join(".gitconfig"), AUTHOR_AND_COMMITTER).unwrap();
            repo.ran(repo.commit());
            assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));

            for key in ["author", "committer"] {
                let (name, email) = (format!("{key}.name"), format!("{key}.email"));
                repo.ran(repo.git(&["config", "--local", &name, "Repo Name"]));
                repo.ran(repo.git(&["config", "--local", &email, "repo@example.com"]));
            }
            repo.ran(repo.commit());
            assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
        }

        #[test]
        fn a_commit_and_a_tag_are_not_signed_by_the_owners_config() {
            let repo = Repo::new();
            std::fs::write(
                repo.home.path().join(".gitconfig"),
                "[commit]\n\tgpgsign = true\n[tag]\n\tgpgsign = true\n\tforceSignAnnotated = true\n\
                 [gpg]\n\tprogram = /nonexistent/gpg\n",
            )
            .unwrap();

            repo.ran(repo.commit());
            repo.ran(repo.git(&["tag", "-m", "a build's tag", "v1"]));
            repo.ran(repo.git(&["tag", "-a", "-m", "a build's tag", "v2"]));

            assert_eq!(repo.head(), both(&format!("{NAME} <{EMAIL}>")));
            assert_eq!(repo.ran(repo.git(&["tag"])), "v1\nv2");
        }

        #[test]
        fn an_identity_a_command_names_itself_still_wins() {
            let repo = Repo::new();
            std::fs::write(repo.home.path().join(".gitconfig"), AUTHOR_AND_COMMITTER).unwrap();
            repo.ran(repo.git(&[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "a test's commit",
            ]));
            assert_eq!(repo.head(), both("Test <test@example.com>"));

            let mut commit = repo.commit();
            commit
                .env("GIT_AUTHOR_NAME", "Author")
                .env("GIT_AUTHOR_EMAIL", "author@example.com");
            repo.ran(commit);
            assert_eq!(
                repo.head(),
                format!("Author <author@example.com> | {NAME} <{EMAIL}>")
            );
        }

        #[tokio::test]
        async fn a_build_session_is_started_with_the_identity_and_a_second_start_makes_no_call() {
            let f = Fx::new(IDENTITY_SCRIPT).await;
            let http = Scripted::new([Err("no route".into()), ok(NAMED)]);
            let sessions = f.again(true).with_github(http.clone());

            for (name, email, calls) in [
                (LOGIN, FALLBACK_EMAIL, 1),
                (NAME, EMAIL, 2),
                (NAME, EMAIL, 2),
            ] {
                let id = sessions
                    .start_factory(
                        WorkspaceId::random(),
                        f.worktree.path(),
                        f.start_for(ProjectId::random()),
                        f.line(),
                    )
                    .await
                    .unwrap();
                let seen = f
                    .shown(id, |t| value(t, "GIT_CONFIG_VALUE_2=").is_some())
                    .await;
                for (variable, expected) in [
                    ("GIT_CONFIG_COUNT=", "3"),
                    ("GIT_CONFIG_KEY_0=", "credential.helper"),
                    ("GIT_CONFIG_VALUE_0=", ""),
                    ("GIT_CONFIG_KEY_1=", "user.name"),
                    ("GIT_CONFIG_VALUE_1=", name),
                    ("GIT_CONFIG_KEY_2=", "user.email"),
                    ("GIT_CONFIG_VALUE_2=", email),
                ] {
                    assert_eq!(value(&seen, variable).as_deref(), Some(expected), "{seen}");
                }
                assert_eq!(http.calls(), calls);
            }
        }

        #[tokio::test]
        async fn a_resumed_build_session_is_started_with_the_identity() {
            let f = Fx::new(IDENTITY_SCRIPT).await;
            let sessions = f.again(true).with_github(Scripted::new([ok(NAMED)]));
            let resume = crate::sessions::Resume {
                workspace: WorkspaceId::random(),
                model: MODEL.into(),
                from: SessionId::random(),
                name: None,
                folder: None,
                conversation: "conv-a".into(),
                transcript: None,
                account: None,
                provider: foundry_proto::factory::Provider::Claude,
            };

            let (id, _) = sessions
                .start_factory_resumed(
                    f.worktree.path(),
                    &resume,
                    f.start_for(ProjectId::random()),
                    f.line(),
                    None,
                )
                .await
                .unwrap();

            let seen = f
                .shown(id, |t| value(t, "GIT_CONFIG_VALUE_2=").is_some())
                .await;
            assert_eq!(value(&seen, "GIT_CONFIG_VALUE_1=").as_deref(), Some(NAME));
            assert_eq!(value(&seen, "GIT_CONFIG_VALUE_2=").as_deref(), Some(EMAIL));
        }

        #[tokio::test]
        async fn a_gate_session_and_a_persons_session_get_no_user_name_and_read_no_account() {
            let f = Fx::new(IDENTITY_SCRIPT).await;
            let http = Scripted::new([]);
            let sessions = f.again(true).with_github(http.clone());
            let gate = GateStart {
                project: ProjectId::random(),
                model: MODEL.into(),
                effort: EFFORT.into(),
            };

            let gated = sessions
                .start_gate_session(WorkspaceId::random(), f.worktree.path(), gate, f.line())
                .await
                .unwrap();
            let persons = sessions
                .start(WorkspaceId::random(), f.worktree.path(), MODEL)
                .await
                .unwrap();

            for id in [gated, persons] {
                let seen = f
                    .shown(id, |t| t.contains("GIT_CONFIG_VALUE_2 unset"))
                    .await;
                assert!(!seen.contains("user.name"), "{seen}");
                assert!(!seen.contains("user.email"), "{seen}");
            }
            assert_eq!(http.calls(), 0);
        }
    }

    mod whole_suite_elsewhere {
        use super::*;

        const ALLOW: &str = r#""permissionDecision":"allow""#;
        const DENY: &str = r#""permissionDecision":"deny""#;
        const REASON: &str = "This session does not run the whole suite: it runs outside the \
                              session after you push. Run only the tests that cover what you \
                              changed, with `-p <crate> -E 'test(<name>)'`.";
        const RUNS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: "cargo nextest run --workspace > full.log 2>&1"}}
- print: asked-whole
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: "cargo nextest run -p foundryd -E 'test(x)'"}}
- print: asked-narrowed
- wait_input
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: "cargo nextest run --workspace > full.log 2>&1"}}
- print: asked-again
- wait_input
"#;

        fn between<'a>(seen: &'a str, from: &str, to: &str) -> &'a str {
            let (_, rest) = seen.split_once(from).unwrap();
            rest.split_once(to).unwrap().0
        }

        fn refused(answer: &str) {
            assert!(answer.contains(DENY), "{answer}");
            assert!(answer.contains(REASON), "{answer}");
            assert!(!answer.contains(ALLOW), "{answer}");
        }

        fn allowed(answer: &str) {
            assert!(answer.contains(ALLOW), "{answer}");
            assert!(!answer.contains(DENY), "{answer}");
        }

        fn build(f: &Fx, suite_elsewhere: bool) -> FactoryStart {
            FactoryStart {
                suite_elsewhere,
                ..f.start_for(ProjectId::random())
            }
        }

        async fn started(f: &Fx, suite_elsewhere: bool) -> SessionId {
            let start = build(f, suite_elsewhere);
            f.sessions
                .start_factory(WorkspaceId::random(), f.worktree.path(), start, f.line())
                .await
                .unwrap()
        }

        #[tokio::test]
        async fn a_build_told_so_is_refused_the_whole_suite_before_and_after_a_restart() {
            let mut f = Fx::new(RUNS).await;
            let id = started(&f, true).await;

            let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
            refused(between(&seen, "PROMPT=", "asked-whole"));
            allowed(between(&seen, "asked-whole", "asked-narrowed"));
            assert_eq!(f.state(id), Some(SessionState::Working));

            f.restart().await;
            f.type_keys(id, b"\n".to_vec()).await;
            let seen = f.shown(id, |t| t.contains("asked-again")).await;
            refused(between(&seen, "asked-narrowed", "asked-again"));
        }

        #[tokio::test]
        async fn a_resumed_build_told_so_is_refused_the_whole_suite() {
            let f = Fx::new(RUNS).await;
            let resume = factory_resume::resume_of(WorkspaceId::random(), SessionId::random());
            let start = build(&f, true);
            let (id, _) = f
                .sessions
                .start_factory_resumed(f.worktree.path(), &resume, start, f.line(), None)
                .await
                .unwrap();

            let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
            refused(between(&seen, "PROMPT=", "asked-whole"));
            allowed(between(&seen, "asked-whole", "asked-narrowed"));
        }

        #[tokio::test]
        async fn a_build_whose_suite_is_its_own_is_allowed_it() {
            let f = Fx::new(RUNS).await;
            let id = started(&f, false).await;

            let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
            allowed(between(&seen, "PROMPT=", "asked-whole"));
        }

        #[tokio::test]
        async fn a_gate_session_is_allowed_it() {
            let f = Fx::new(RUNS).await;
            let gate = GateStart {
                project: ProjectId::random(),
                model: MODEL.into(),
                effort: EFFORT.into(),
            };
            let id = f
                .sessions
                .start_gate_session(WorkspaceId::random(), f.worktree.path(), gate, f.line())
                .await
                .unwrap();

            let seen = f.shown(id, |t| t.contains("asked-narrowed")).await;
            allowed(between(&seen, "PROMPT=", "asked-whole"));
        }
    }

    mod ran_model {
        use super::*;

        #[tokio::test]
        async fn a_factory_session_records_the_version_that_ran_and_never_a_subagents() {
            let f = Fx::new(
                "
- hook: {event: SessionStart}
- hook: {event: PostToolUse, tool_name: Bash}
- wait_input
- hook: {event: PostToolUse, tool_name: Bash, model: claude-opus-5-6}
- wait_input
- hook: {event: PostToolUse, tool_name: Bash, model: claude-sonnet-5-6, agent_id: a2b86f9ab36581028}
- hook: {event: Stop, last_assistant_message: done, model: claude-opus-5-6}
- wait_input
",
            )
            .await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            let body = || {
                let store = f.store.lock().unwrap();
                let mine = store.sessions_of(f.me).unwrap();
                mine.into_iter().find(|r| r.body.id == id).unwrap().body
            };
            until("the first tool", || body().state == SessionState::Working).await;
            let since = body().since;
            assert_eq!(body().ran_model, None);

            f.type_keys(id, b"\r".to_vec()).await;
            until("the version", || body().ran_model.is_some()).await;
            assert_eq!(body().ran_model.as_deref(), Some("claude-opus-5-6"));
            assert_eq!(body().state, SessionState::Working);
            assert_eq!(body().since, since);

            f.type_keys(id, b"\r".to_vec()).await;
            until("the turn to end", || body().state == SessionState::Idle).await;
            assert_eq!(body().ran_model.as_deref(), Some("claude-opus-5-6"));
            assert_eq!(body().model, MODEL);
        }
    }

    mod factory_session_tools {
        use super::*;

        const ALLOW: &str = r#""permissionDecision":"allow""#;
        const DENY: &str = r#""permissionDecision":"deny""#;
        const CALLS: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: read-inside
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: ls}}
- print: ran
- hook: {event: PreToolUse, tool_name: Write, tool_input: {file_path: ../sibling.rs}}
- print: wrote-outside
- hook: {event: PreToolUse, tool_name: Teleport, tool_input: {}}
- print: unknown-tool
- hook: {event: PreSkillShellCommand, tool_name: Bash, tool_input: {command: ls}}
- print: skill-command
- wait_input
- hook: {event: PreToolUse, tool_name: Write, tool_input: {file_path: ../sibling.rs}}
- print: after-restart
- wait_input
"#;

        fn after<'a>(seen: &'a str, from: &str, to: &str) -> &'a str {
            let rest = seen.split_once(from).map_or(seen, |(_, rest)| rest);
            rest.split_once(to).map_or(rest, |(before, _)| before)
        }

        #[tokio::test]
        async fn a_builds_calls_are_answered_through_its_own_hook_and_after_a_restart() {
            let mut f = Fx::new(CALLS).await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            let seen = f.shown(id, |t| t.contains("skill-command")).await;
            for (from, to) in [
                ("PROMPT=", "read-inside"),
                ("read-inside", "ran"),
                ("unknown-tool", "skill-command"),
            ] {
                let printed = after(&seen, from, to);
                assert!(printed.contains(ALLOW), "{to}: {seen}");
                assert!(!printed.contains(DENY), "{to}: {seen}");
            }
            let wrote = after(&seen, "ran", "wrote-outside");
            assert!(wrote.contains(DENY), "{seen}");
            assert!(wrote.contains("../sibling.rs"), "{seen}");
            let unknown = after(&seen, "wrote-outside", "unknown-tool");
            assert!(unknown.contains(DENY), "{seen}");
            assert!(unknown.contains("Teleport"), "{seen}");
            assert_eq!(f.sessions.seat_reads_refused(id), 0);

            f.restart().await;
            f.type_keys(id, b"\n".to_vec()).await;
            let seen = f.shown(id, |t| t.contains("after-restart")).await;
            let wrote = after(&seen, "skill-command", "after-restart");
            assert!(wrote.contains(DENY), "{seen}");
        }

        #[tokio::test]
        async fn a_review_session_reads_its_worktree_and_runs_and_writes_nothing() {
            let f = Fx::new(CALLS).await;
            let id = f
                .sessions
                .start_review_session(
                    WorkspaceId::random(),
                    f.worktree.path(),
                    GateStart {
                        project: ProjectId::random(),
                        model: MODEL.into(),
                        effort: EFFORT.into(),
                    },
                    f.line(),
                )
                .await
                .unwrap();

            let seen = f.shown(id, |t| t.contains("skill-command")).await;
            assert!(
                after(&seen, "PROMPT=", "read-inside").contains(ALLOW),
                "{seen}"
            );
            let refused = after(&seen, "read-inside", "skill-command");
            assert_eq!(refused.matches(DENY).count(), 4, "{seen}");
            assert!(!refused.contains(ALLOW), "{seen}");
            assert!(refused.contains("inline shell command"), "{seen}");
        }

        const FETCHES: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://127.0.0.1/", prompt: p}}
- print: by-loopback
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://localhost/", prompt: p}}
- print: by-localhost
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://worker-one/", prompt: p}}
- print: by-fleet-name
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://192.0.2.7/", prompt: p}}
- print: by-fleet-address
- hook: {event: PreToolUse, tool_name: WebFetch, tool_input: {url: "http://198.51.100.4/", prompt: p}}
- print: by-outside
- wait_input
"#;

        #[tokio::test]
        async fn a_builds_fetch_of_the_fleet_or_this_machine_is_refused_and_an_outside_one_allowed()
        {
            let f = Fx::new(FETCHES).await;
            {
                let mut store = f.store.lock().unwrap();
                let mut shared = store.settings().unwrap();
                shared.seq += 1;
                shared.machines = vec![foundry_proto::settings::Machine {
                    id: MachineId::random(),
                    name: "worker-one".into(),
                    address: "192.0.2.7".into(),
                    key: foundry_proto::hex::Hex::default(),
                }];
                store.apply_settings(shared).unwrap();
            }
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;

            let seen = f.shown(id, |t| t.contains("by-outside")).await;
            for (from, to, host) in [
                ("PROMPT=", "by-loopback", "127.0.0.1 is this machine"),
                ("by-loopback", "by-localhost", "localhost is this machine"),
                (
                    "by-localhost",
                    "by-fleet-name",
                    "worker-one is this machine",
                ),
                (
                    "by-fleet-name",
                    "by-fleet-address",
                    "192.0.2.7 is this machine",
                ),
            ] {
                let printed = after(&seen, from, to);
                assert!(printed.contains(DENY), "{to}: {seen}");
                assert!(printed.contains(host), "{to}: {seen}");
                assert!(!printed.contains(ALLOW), "{to}: {seen}");
            }
            let outside = after(&seen, "by-fleet-address", "by-outside");
            assert!(outside.contains(ALLOW), "{seen}");
            assert!(!outside.contains(DENY), "{seen}");
        }

        const UNCHECKED: &str = r#"
- hook: {event: SessionStart}
- wait_prompt
- print: started
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: read-damaged
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: ls}}
- print: ran-damaged
- wait_input
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: src/lib.rs}}
- print: read-missing
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: ls}}
- print: ran-missing
- wait_input
"#;

        #[tokio::test]
        async fn a_build_whose_roots_are_damaged_or_gone_is_allowed_nothing() {
            let f = Fx::new(UNCHECKED).await;
            let id = f
                .start_factory(WorkspaceId::random(), ProjectId::random())
                .await;
            f.shown(id, |t| t.contains("started")).await;
            let roots = folder(&f.sessions_dir(), id).join(claude::REACH);

            std::fs::write(&roots, r#"{"worktree":"#).unwrap();
            f.type_keys(id, b"\n".to_vec()).await;
            let seen = f.shown(id, |t| t.contains("ran-damaged")).await;
            for (from, to) in [("started", "read-damaged"), ("read-damaged", "ran-damaged")] {
                let printed = after(&seen, from, to);
                assert!(printed.contains(DENY), "{to}: {seen}");
                assert!(
                    printed.contains("could not read this session's roots"),
                    "{to}: {seen}"
                );
                assert!(!printed.contains(ALLOW), "{to}: {seen}");
            }

            std::fs::remove_file(&roots).unwrap();
            f.type_keys(id, b"\n".to_vec()).await;
            let seen = f.shown(id, |t| t.contains("ran-missing")).await;
            for (from, to) in [
                ("ran-damaged", "read-missing"),
                ("read-missing", "ran-missing"),
            ] {
                let printed = after(&seen, from, to);
                assert!(printed.contains(DENY), "{to}: {seen}");
                assert!(!printed.contains(ALLOW), "{to}: {seen}");
            }
        }
    }

    mod the_starts_provider {
        use super::*;
        use foundry_proto::factory::Provider;

        #[tokio::test]
        async fn a_launch_carries_the_agent_its_start_named() {
            let dir = tempfile::tempdir().unwrap();
            let at = |name: &str| dir.path().join(name);
            let skill = at("home/.claude/skills/factory-build");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::create_dir_all(at("work")).unwrap();
            std::fs::write(skill.join("SKILL.md"), "# Factory build").unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(Store::open(at("foundry.db")).unwrap()));
            let terminals = Terminals::new(me, store.clone(), dir.path(), "no-holder".into());
            let config = Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: at("home/.claude.json"),
                hook_port: 0,
                gateway_url: None,
                sandbox: None,
            };
            let secrets = Arc::new(Kept::new(MemorySecrets::default()));
            secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
            let sessions = Sessions::new(me, store, Arc::new(terminals), dir.path(), config)
                .with_git_home(at("home"))
                .with_secrets(secrets);
            for provider in [Provider::Codex, Provider::Claude] {
                let start = FactoryStart {
                    project: ProjectId::random(),
                    login: LOGIN.into(),
                    model: MODEL.into(),
                    effort: EFFORT.into(),
                    run: None,
                    suite_elsewhere: false,
                    provider,
                };
                let launch = local_launch(&sessions.inner, &at("work"), start, 0, None)
                    .await
                    .unwrap();
                assert_eq!(launch.provider, provider);
            }
        }
    }

    mod codex_builds {
        use std::os::unix::fs::symlink;

        use foundry_proto::factory::{
            AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
        };
        use foundry_proto::ids::AccountId;
        use foundry_proto::record::SessionAccount;
        use foundry_proto::settings::Machine;

        use super::*;
        use crate::accounts::{key_name, url_name};
        use crate::sandbox::{CREDENTIALS_REASON, SandboxCheck};
        use crate::sessions::{Agent, PLAIN, Parts, Prepared, Resume};

        const KEY: &str = "sk-made-up-build-key";
        const ENDPOINT: &str = "https://own.example/v1";
        const FLEET: &str = "100.64.0.9";
        const BRIEF: &str = "the brief of issue 7";
        const LINE: &str = "/factory-build acme/widgets#7 {body}";
        const OLD: &str = "conv-a";

        struct Build {
            _dir: TempDir,
            root: PathBuf,
            sessions: Sessions,
            project: ProjectId,
            workspace: WorkspaceId,
            account: AccountRecord,
        }

        struct Ready {
            env: Vec<(String, String)>,
            given: Vec<String>,
            launch: codex::Launch,
        }

        impl Build {
            fn new(endpoint: Option<&str>) -> Build {
                Self::new_in(tempfile::tempdir().unwrap(), endpoint, "data")
            }

            fn new_in(dir: TempDir, endpoint: Option<&str>, named: &str) -> Build {
                let root = dir.path().canonicalize().unwrap();
                let (data, home) = (root.join("data"), root.join("home"));
                let (me, project) = (MachineId::random(), ProjectId::random());
                let id = AccountId::random();
                let account = AccountRecord {
                    kind: match endpoint {
                        Some(_) => AccountKind::Endpoint,
                        None => AccountKind::ApiKey,
                    },
                    id,
                    owner: me,
                    provider: Provider::Codex,
                    identity: IdentityKey::new("key", &id.to_string()),
                    email: "Work key".into(),
                    plan: Plan::default(),
                    directory: data
                        .join("accounts")
                        .join(id.to_string())
                        .display()
                        .to_string(),
                    default_login: false,
                    status: AccountStatus::Ready,
                    at_limit: None,
                    removed: false,
                };
                let clone = data.join("clones").join(format!("{project}.git"));
                let own = clone.join("worktrees/tree");
                let worktree = data.join("worktrees/p/tree");
                let skill = home.join(".claude/skills/factory-build");
                for made in [
                    Path::new(&account.directory),
                    &own,
                    &worktree,
                    &clone.join("objects"),
                    &clone.join("refs"),
                    &skill,
                    &root.join("codex-program"),
                ] {
                    std::fs::create_dir_all(made).unwrap();
                }
                std::fs::write(
                    worktree.join(".git"),
                    format!("gitdir: {}\n", own.display()),
                )
                .unwrap();
                std::fs::write(own.join("commondir"), "../..\n").unwrap();
                std::fs::write(own.join("gitdir"), "x\n").unwrap();
                std::fs::write(own.join("HEAD"), "ref: refs/heads/main\n").unwrap();
                std::fs::write(clone.join("HEAD"), "ref: refs/heads/main\n").unwrap();
                std::fs::write(
                    skill.join("SKILL.md"),
                    "---\nname: factory-build\ndescription: d\n---\n",
                )
                .unwrap();
                let program = root.join("codex-program/codex");
                std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
                std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

                let store = Arc::new(Mutex::new(Store::open(data.join("foundry.db")).unwrap()));
                {
                    let mut store = store.lock().unwrap();
                    store
                        .write_own_factory(me, FactoryBody::Account(account.clone()))
                        .unwrap();
                    let mut shared = store.settings().unwrap();
                    shared.seq += 1;
                    shared.machines = vec![Machine {
                        id: MachineId::random(),
                        name: "worker-one".into(),
                        address: FLEET.into(),
                        key: foundry_proto::hex::Hex::default(),
                    }];
                    store.apply_settings(shared).unwrap();
                }
                let secrets = Arc::new(Kept::new(MemorySecrets::default()));
                secrets.set(&format!("github:{LOGIN}"), TOKEN).unwrap();
                secrets.set(&key_name(id), KEY).unwrap();
                if let Some(url) = endpoint {
                    secrets.set(&url_name(id), url).unwrap();
                }
                let data = root.join(named);
                if !data.exists() {
                    symlink("data", &data).unwrap();
                }
                let terminals = Terminals::new(me, store.clone(), &data, "no-holder".into());
                let missing = root.join("no-such-program");
                let config = Config {
                    codex: vec![program.display().to_string()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["claude".into()],
                    claude_json: home.join(".claude.json"),
                    hook_port: 0,
                    gateway_url: None,
                    sandbox: Some(SandboxCheck {
                        bwrap: missing.clone(),
                        socat: missing,
                    }),
                };
                let sessions = Sessions::new(me, store.clone(), Arc::new(terminals), &data, config)
                    .with_git_home(home)
                    .with_secrets(secrets.clone());
                sessions.login().hold(me, store, None);
                Build {
                    _dir: dir,
                    root,
                    sessions,
                    project,
                    workspace: WorkspaceId::random(),
                    account,
                }
            }

            fn at(&self, path: &str) -> PathBuf {
                self.root.join(path)
            }

            fn worktree(&self) -> PathBuf {
                self.at("data/worktrees/p/tree")
            }

            fn clone(&self) -> PathBuf {
                self.at("data/clones").join(format!("{}.git", self.project))
            }

            fn own(&self, id: SessionId) -> PathBuf {
                self.at("data/sessions").join(id.to_string())
            }

            fn bound(&self) -> SessionAccount {
                SessionAccount {
                    identity: self.account.identity.clone(),
                    directory: self.account.directory.clone(),
                }
            }

            fn resume(&self) -> Resume {
                Resume {
                    provider: Provider::Codex,
                    account: Some(self.bound()),
                    conversation: OLD.into(),
                    ..super::factory_resume::resume_of(self.workspace, SessionId::random())
                }
            }

            async fn local(&self, provider: Provider) -> Result<FactoryLaunch, SessionError> {
                let start = FactoryStart {
                    project: self.project,
                    login: LOGIN.into(),
                    model: MODEL.into(),
                    effort: EFFORT.into(),
                    run: None,
                    suite_elsewhere: true,
                    provider,
                };
                local_launch(
                    &self.sessions.inner,
                    &self.worktree(),
                    start,
                    0,
                    Some(BRIEF.into()),
                )
                .await
            }

            async fn prepare(
                &self,
                resume: Option<&Resume>,
                line: &str,
            ) -> Result<Ready, SessionError> {
                let factory = self.local(Provider::Codex).await?;
                let prepared = self
                    .sessions
                    .inner
                    .prepare_codex(
                        factory.id,
                        self.workspace,
                        &self.worktree(),
                        MODEL,
                        Some(line),
                        Parts {
                            factory: Some(&factory),
                            gate: false,
                            resume,
                            choice: &PLAIN,
                        },
                    )
                    .await?;
                let Prepared {
                    given,
                    bound,
                    prompt: None,
                    agent: Agent::Codex(launch),
                    ..
                } = prepared
                else {
                    panic!("not a Codex launch");
                };
                assert_eq!(bound, Some(self.bound()));
                assert_eq!(launch.id, factory.id);
                Ok(Ready {
                    env: factory.env,
                    given,
                    launch,
                })
            }

            async fn ready(&self, resumed: bool) -> Ready {
                let resume = self.resume();
                self.prepare(resumed.then_some(&resume), LINE)
                    .await
                    .unwrap()
            }
        }

        fn said(ready: &Ready) -> String {
            let first = ready.launch.first.clone().unwrap();
            let file = first
                .strip_prefix("Read the file ")
                .and_then(|rest| rest.strip_suffix(" and follow it."));
            match file {
                Some(file) => {
                    let file = Path::new(file);
                    assert_eq!(file.parent(), ready.launch.start_in.as_deref());
                    std::fs::read_to_string(file).unwrap()
                }
                None => first,
            }
        }

        fn body(messages: &Path) -> PathBuf {
            let mut bodies: Vec<PathBuf> = std::fs::read_dir(messages)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| std::fs::read_to_string(path).is_ok_and(|text| text == BRIEF))
                .collect();
            assert_eq!(bodies.len(), 1, "{bodies:?}");
            bodies.remove(0)
        }

        fn profile(ready: &Ready) -> toml::Table {
            let text = std::fs::read_to_string(ready.launch.profile()).unwrap();
            for secret in [KEY, TOKEN] {
                assert!(!text.contains(secret));
            }
            text.parse().unwrap()
        }

        fn files(profile: &toml::Table) -> Vec<(PathBuf, String)> {
            profile["permissions"]["foundry-build"]["filesystem"]
                .as_table()
                .unwrap()
                .iter()
                .map(|(path, access)| (path.into(), access.as_str().unwrap().to_owned()))
                .collect()
        }

        fn access(files: &[(PathBuf, String)], path: &Path) -> Option<String> {
            files
                .iter()
                .filter(|(root, _)| path.starts_with(root))
                .max_by_key(|(root, _)| root.components().count())
                .map(|(_, access)| access.clone())
        }

        async fn each(check: impl AsyncFn(&Build, &Ready, bool, Option<&str>)) {
            for endpoint in [None, Some(ENDPOINT)] {
                for resumed in [false, true] {
                    let build = Build::new(endpoint);
                    let ready = build.ready(resumed).await;
                    check(&build, &ready, resumed, endpoint).await;
                }
            }
        }

        #[tokio::test]
        async fn it_starts_on_its_own_profile_in_its_own_messages() {
            each(async |build, ready, resumed, _| {
                let id = ready.launch.id;
                let messages = build.own(id).join("messages");
                let mut wanted = vec![];
                if resumed {
                    wanted.push("resume".to_owned());
                }
                wanted.extend(
                    [
                        "-p",
                        &format!("foundry-{id}"),
                        "-m",
                        MODEL,
                        "--no-daemon",
                        "--dangerously-bypass-hook-trust",
                    ]
                    .map(str::to_owned),
                );
                if resumed {
                    wanted.push(OLD.to_owned());
                }
                wanted.extend(["--".to_owned(), ready.launch.first.clone().unwrap()]);
                let argv = ready.launch.argv(&["codex".into()]);
                let at = argv.iter().position(|part| part == "codex").unwrap();
                assert_eq!(argv[at + 1..], wanted);
                for name in ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"] {
                    assert!(
                        argv[..at].windows(2).any(|pair| pair == ["-u", name]),
                        "{argv:?}"
                    );
                }
                assert_eq!(ready.launch.folder(&build.worktree()), messages);
                assert_eq!(
                    ready.launch.profile().parent(),
                    Some(Path::new(&build.account.directory))
                );
            })
            .await;
        }

        #[tokio::test]
        async fn its_first_message_names_the_skill_by_its_real_path_and_a_brief_it_can_read() {
            each(async |build, ready, _, _| {
                let messages = build.own(ready.launch.id).join("messages");
                let body = body(&messages);
                let skill = build.at("data/hub-stage/.claude/skills/factory-build/SKILL.md");
                let skill = std::fs::canonicalize(skill).unwrap();
                assert_eq!(
                    said(ready),
                    format!(
                        "Read {} and follow it with these arguments: acme/widgets#7 {}. If {} has an AGENTS.md, read it first and follow it.",
                        skill.display(),
                        body.display(),
                        build.worktree().display(),
                    )
                );
                assert!(skill.is_file());
                let files = files(&profile(ready));
                for path in [&skill, &body] {
                    assert_eq!(access(&files, path).as_deref(), Some("read"), "{path:?}");
                }
            })
            .await;
        }

        #[tokio::test]
        async fn a_build_reads_its_skill_when_the_claude_folder_is_a_link() {
            let build = Build::new(None);
            let real = build.at("home/dotfiles/claude");
            std::fs::create_dir_all(build.at("home/dotfiles")).unwrap();
            std::fs::rename(build.at("home/.claude"), &real).unwrap();
            std::fs::create_dir_all(real.join("projects")).unwrap();
            symlink(&real, build.at("home/.claude")).unwrap();

            let ready = build.ready(false).await;

            let skill = real.join("skills/factory-build/SKILL.md");
            let skill = std::fs::canonicalize(skill).unwrap();
            let said = said(&ready);
            assert!(
                said.starts_with(&format!("Read {} and follow it", skill.display())),
                "{said}"
            );
            let files = files(&profile(&ready));
            assert_eq!(access(&files, &skill).as_deref(), Some("read"));
        }

        #[tokio::test]
        async fn a_resume_whose_line_starts_no_build_is_passed_on_as_it_is() {
            let build = Build::new(None);
            let resume = build.resume();
            let line = "The factory gate failed, fix it.";
            let ready = build.prepare(Some(&resume), line).await.unwrap();
            assert!(said(&ready).starts_with(line), "{}", said(&ready));
            assert!(!said(&ready).contains("SKILL.md"));
        }

        #[tokio::test]
        async fn its_profile_asks_no_one_and_trusts_only_its_messages() {
            each(async |build, ready, _, endpoint| {
                let profile = profile(ready);
                let messages = build.own(ready.launch.id).join("messages");
                let text = |name: &str| profile[name].as_str().unwrap().to_owned();
                assert_eq!(text("default_permissions"), "foundry-build");
                assert_eq!(text("approval_policy"), "never");
                assert_eq!(text("web_search"), "disabled");
                assert_eq!(text("model_reasoning_effort"), EFFORT);
                assert!(!profile.contains_key("mcp_servers"));
                assert!(!profile.contains_key("sandbox_mode"));
                assert_eq!(profile["tui"]["resume_cwd"].as_str(), Some("current"));
                let trusted: Vec<&String> =
                    profile["projects"].as_table().unwrap().keys().collect();
                assert_eq!(trusted, [messages.to_str().unwrap()]);
                let instructions = text("developer_instructions");
                assert!(
                    instructions.contains(build.worktree().to_str().unwrap()),
                    "{instructions}"
                );
                let provider = &profile["model_providers"][&text("model_provider")];
                assert_eq!(
                    provider["base_url"].as_str(),
                    Some(endpoint.unwrap_or("https://api.openai.com/v1"))
                );
                for retries in ["request_max_retries", "stream_max_retries"] {
                    assert_eq!(provider[retries].as_integer(), Some(0), "{retries}");
                }
                let network = &profile["permissions"]["foundry-build"]["network"];
                assert_eq!(network["enabled"].as_bool(), Some(true));
                let domains = network["domains"].as_table().unwrap();
                assert_eq!(domains["*"].as_str(), Some("allow"));
                for denied in [FLEET, "worker-one"] {
                    assert_eq!(domains[denied].as_str(), Some("deny"), "{denied}");
                }
            })
            .await;
        }

        #[tokio::test]
        async fn it_writes_its_roots_and_no_credential_is_open_to_it() {
            each(async |build, ready, _, _| {
                let id = ready.launch.id;
                let (files, own, clone) = (files(&profile(ready)), build.own(id), build.clone());
                let worktree = build.worktree();
                for open in [
                    worktree.join("src/lib.rs"),
                    worktree.join("AGENTS.md"),
                    own.join("gh/hosts.yml"),
                    own.join("tmp/x"),
                    build.at("data/cache/cargo/x"),
                    clone.join("objects/aa"),
                    clone.join("refs/heads/x"),
                    clone.join("logs/x"),
                    clone.join("worktrees/tree/index"),
                ] {
                    assert_eq!(access(&files, &open).as_deref(), Some("write"), "{open:?}");
                }
                for read in [
                    worktree.join(".git"),
                    worktree.join(".codex/config.toml"),
                    worktree.join(".agents/skills/x"),
                    worktree.join(".claude/settings.json"),
                    clone.join("config"),
                    own.join("messages/x.md"),
                    own.join("reach.json"),
                ] {
                    assert_eq!(access(&files, &read).as_deref(), Some("read"), "{read:?}");
                }
                for made in [".codex", ".agents"] {
                    assert!(worktree.join(made).is_dir(), "{made}");
                }
                for closed in [
                    PathBuf::from(&build.account.directory).join("auth.json"),
                    build.at("data/secrets.json"),
                    build.at("data/foundry.db"),
                    build.at("data/sessions").join(format!("{id}.given")),
                    build.at("home/.codex/auth.json"),
                    build.at("home/.ssh/id_ed25519"),
                    build.at("home/.config/gh/hosts.yml"),
                ] {
                    let access = access(&files, &closed);
                    assert!(
                        access.is_none() || access.as_deref() == Some("deny"),
                        "{closed:?}: {access:?}"
                    );
                }
                if cfg!(target_os = "linux") {
                    assert!(files.iter().all(|(path, _)| path != Path::new(":root")));
                }
            })
            .await;
        }

        #[tokio::test]
        async fn every_folder_of_its_environment_is_one_it_may_write() {
            each(async |build, ready, _, endpoint| {
                let files = files(&profile(ready));
                let get = |wanted: &str| {
                    ready
                        .env
                        .iter()
                        .find(|(name, _)| name == wanted)
                        .map(|(_, value)| value.as_str())
                };
                for name in [
                    "TMPDIR",
                    "GH_CONFIG_DIR",
                    "CARGO_HOME",
                    "npm_config_cache",
                    "GOMODCACHE",
                    "GOCACHE",
                    "PIP_CACHE_DIR",
                    "POETRY_CACHE_DIR",
                    "XDG_CACHE_HOME",
                ] {
                    let folder = Path::new(get(name).unwrap_or_else(|| panic!("no {name}")));
                    let folder = folder.canonicalize().unwrap_or_else(|_| folder.into());
                    assert_eq!(access(&files, &folder).as_deref(), Some("write"), "{name}");
                }
                assert_eq!(get("GH_TOKEN"), Some(TOKEN));
                assert!(Path::new(get("GIT_ASKPASS").unwrap()).is_file());
                for name in ["SSH_AUTH_SOCK", "GPG_AGENT_INFO"] {
                    assert_eq!(get(name), None);
                }
                assert_eq!(
                    ready.launch.env(),
                    [
                        ("CODEX_HOME".to_owned(), build.account.directory.clone()),
                        ("FOUNDRY_PROVIDER_KEY".to_owned(), KEY.to_owned()),
                    ]
                );
                let key = ready.launch.account.key.as_ref().unwrap();
                assert_eq!(key.base_url.as_deref(), endpoint);
            })
            .await;
        }

        #[tokio::test]
        async fn its_environment_names_what_its_profile_opens_when_the_data_folder_is_a_link() {
            let build = Build::new_in(tempfile::tempdir().unwrap(), None, "linked");
            assert!(build.at("linked").is_symlink());
            let ready = build.ready(false).await;
            let files = files(&profile(&ready));
            for (name, wanted) in [
                ("GH_CONFIG_DIR", "write"),
                ("CARGO_HOME", "write"),
                ("npm_config_cache", "write"),
                ("GOMODCACHE", "write"),
                ("GOCACHE", "write"),
                ("PIP_CACHE_DIR", "write"),
                ("POETRY_CACHE_DIR", "write"),
                ("XDG_CACHE_HOME", "write"),
                ("GIT_ASKPASS", "read"),
            ] {
                let (_, path) = ready.env.iter().find(|(held, _)| held == name).unwrap();
                let access = access(&files, Path::new(path));
                assert_eq!(access.as_deref(), Some(wanted), "{name} {path}");
            }
            let (_, tmp) = ready.env.iter().find(|(held, _)| held == "TMPDIR").unwrap();
            let own = build.own(ready.launch.id).join("tmp");
            let short = claude::short_tmp(&build.own(ready.launch.id));
            assert_eq!(Path::new(tmp), short.as_ref().unwrap_or(&own));
            assert_eq!(access(&files, &own).as_deref(), Some("write"));
            remove_folder(&build.own(ready.launch.id)).unwrap();
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn the_short_name_of_its_temporary_folder_is_one_it_may_follow_and_write() {
            let long = "a-data-folder-far-from-tmp-".repeat(4);
            let dir = tempfile::Builder::new()
                .prefix(&long)
                .tempdir_in("/var/tmp")
                .unwrap();
            let build = Build::new_in(dir, None, "data");
            let ready = build.ready(false).await;
            let id = ready.launch.id;
            let tmp = ready.env.iter().find(|(name, _)| name == "TMPDIR");
            let short = PathBuf::from(&tmp.unwrap().1);
            let real = short.canonicalize();
            let link = tempfile::tempdir().unwrap();
            let data = link.path().join("data");
            symlink(build.at("data"), &data).unwrap();
            let named = folder(&data.join("sessions"), id);
            assert_eq!(claude::short_tmp(&named), None);
            remove_folder(&named).unwrap();
            assert!(std::fs::symlink_metadata(&short).is_err());

            assert_eq!(short, Path::new(&format!("/tmp/foundry-{id}")));
            assert_eq!(real.unwrap(), build.own(id).join("tmp"));
            let files = files(&profile(&ready));
            assert_eq!(access(&files, &short).as_deref(), Some("read"));
            let real = access(&files, &build.own(id).join("tmp"));
            assert_eq!(real.as_deref(), Some("write"));
        }

        #[cfg(target_os = "linux")]
        #[tokio::test]
        async fn its_start_waits_for_the_folders_another_look_is_listing() {
            let build = Build::new(None);
            let other = build.sessions.inner.walk.hold();
            let mut start = Box::pin(build.ready(false));
            let early = tokio::time::timeout(Duration::from_millis(500), &mut start).await;
            assert!(early.is_err());
            drop(other);
            start.await;
        }

        #[tokio::test]
        async fn its_token_and_its_key_are_held_out_of_every_answer() {
            each(async |build, ready, _, _| {
                assert_eq!(ready.given, [KEY, TOKEN]);
                let (_, _, given) = build.sessions.inner.files(ready.launch.id);
                let text = std::fs::read_to_string(&given).unwrap();
                for secret in [KEY, TOKEN] {
                    assert!(text.contains(secret));
                }
                let mode = std::fs::metadata(&given).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            })
            .await;
        }

        #[tokio::test]
        async fn its_hook_checks_the_folders_its_profile_opens() {
            let build = Build::new(None);
            let ready = build.ready(false).await;
            let own = build.own(ready.launch.id);
            let reach: serde_json::Value =
                serde_json::from_slice(&std::fs::read(own.join("reach.json")).unwrap()).unwrap();
            let files = files(&profile(&ready));
            let writes = reach["write"].as_array().unwrap();
            assert!(!writes.is_empty());
            for root in writes {
                let root = Path::new(root.as_str().unwrap());
                assert_eq!(access(&files, root).as_deref(), Some("write"), "{root:?}");
            }
            assert_eq!(reach["worktree"], *build.worktree().to_str().unwrap());
            assert_eq!(reach["suite_elsewhere"], true);
            assert!(is_a_builds(&own.join(MARK)));
            assert!(reach["lessons"].is_null(), "{reach}");
            let lessons = crate::skills::folder(&build.at("data"), ready.launch.id);
            let lessons = std::fs::canonicalize(lessons)
                .unwrap()
                .join("lessons/factory-build.md");
            assert!(lessons.is_file(), "{lessons:?}");
            assert_eq!(access(&files, &lessons).as_deref(), Some("read"));
        }

        #[tokio::test]
        async fn claudes_own_sandbox_is_asked_of_a_claude_build_alone() {
            let build = Build::new(None);
            build.local(Provider::Codex).await.unwrap();
            let refused = build.local(Provider::Claude).await.err().unwrap();
            assert!(matches!(refused, SessionError::Sandbox(_)), "{refused:?}");
        }

        #[tokio::test]
        async fn a_link_out_of_a_credential_folder_refuses_it() {
            let build = Build::new(None);
            let folder = build.at("home/.aws");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::create_dir_all(build.at("home/dotfiles")).unwrap();
            std::fs::write(build.at("home/dotfiles/hidden"), "made-up").unwrap();
            symlink(build.at("home/dotfiles/hidden"), folder.join("credentials")).unwrap();
            let refused = build.local(Provider::Codex).await.err().unwrap();
            assert!(
                refused.to_string().starts_with(CREDENTIALS_REASON),
                "{refused}"
            );
        }

        #[tokio::test]
        async fn a_build_with_no_skill_to_follow_leaves_no_file_behind() {
            let build = Build::new(None);
            std::fs::remove_dir_all(build.at("home/.claude/skills")).unwrap();
            let refused = build.prepare(None, LINE).await.err().unwrap();
            assert!(
                refused
                    .to_string()
                    .starts_with("this machine's skills hub has no factory-build"),
                "{refused}"
            );
            assert_eq!(left(&build), Vec::<PathBuf>::new());
        }

        #[tokio::test]
        async fn a_build_refused_after_its_folder_was_made_leaves_no_file_behind() {
            let build = Build::new(None);
            std::fs::remove_file(build.at("codex-program/codex")).unwrap();
            let refused = build.prepare(None, LINE).await.err().unwrap();
            assert!(
                refused
                    .to_string()
                    .starts_with("the folder of this machine's Codex is not found"),
                "{refused}"
            );
            assert_eq!(left(&build), Vec::<PathBuf>::new());
        }

        fn left(build: &Build) -> Vec<PathBuf> {
            [
                build.account.directory.clone().into(),
                build.at("data/sessions"),
            ]
            .iter()
            .flat_map(|folder: &PathBuf| std::fs::read_dir(folder).into_iter().flatten())
            .map(|entry| entry.unwrap().path())
            .collect()
        }

        #[tokio::test]
        async fn a_persons_resume_of_an_ended_build_is_not_a_seats() {
            let build = Build::new(None);
            let ready = build.ready(false).await;
            let resume = Resume {
                from: ready.launch.id,
                ..build.resume()
            };
            let seat = |resume: Resume| {
                let build = &build;
                async move {
                    resumed_seat(&build.sessions.inner, &build.worktree(), &resume)
                        .await
                        .map(|launch| launch.is_some())
                }
            };
            assert!(!seat(resume.clone()).await.unwrap());
            std::fs::remove_file(ready.launch.profile()).unwrap();
            assert!(!seat(resume).await.unwrap());
        }
    }
}
