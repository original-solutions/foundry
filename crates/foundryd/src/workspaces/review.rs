use foundry_proto::factory::IssueKey;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsFd as _, IntoRawFd as _, RawFd};
use std::os::unix::process::CommandExt as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::Duration;

use foundryd::clock::{self, Clock};
use foundryd::plain_file::{WHOLE, plain_file};
use foundryd::process::{drain, kill_group};
use foundryd::review_prompts::Prompts;
use foundryd::workspaces::built_in::{Ask, Before, BuiltInSteps, NotDone, Refused};
use foundryd::workspaces::review_result::{
    COMMIT_LINE, EXIT_LINE, FINDING_LINE, LAST_LINE, ReviewExit, STATE_LINE,
};
use foundryd::workspaces::{
    REVIEW_FOUND, REVIEW_LIMIT, REVIEW_PAST, REVIEW_RESULT, REVIEW_REVIEWED, REVIEW_SCRATCH,
    REVIEW_STATE, REVIEW_STATE_READ, REVIEW_TOKEN_VAR, ReviewSettle, SETTLED_BY, stderr_tail,
};
use nix::errno::Errno;
use nix::fcntl::{FcntlArg, FdFlag, fcntl};
use nix::libc;
use nix::unistd::{ForkResult, fork, pipe};
use serde::Deserialize;
use serde_json::Value;

const LIMIT: Duration = REVIEW_LIMIT;
const POST_TIME: Duration = Duration::from_secs(2 * 60);
const REREAD_TIME: Duration = Duration::from_secs(60);
const PREPARE_TIME: Duration = Duration::from_secs(10 * 60);
const ARGUMENT_LIMIT: usize = 128 * 1024 - 1;
const POLL: Duration = Duration::from_millis(10);
const SCRATCH: &str = REVIEW_SCRATCH;
const PYTHON: &str = "python3";
const GIT: &str = "git";
const RESULT: &str = REVIEW_RESULT;
const REVIEWED: &str = REVIEW_REVIEWED;
const STATE: &str = REVIEW_STATE;
const STATE_READ: &str = REVIEW_STATE_READ;
const PAST: &str = REVIEW_PAST;
const FOUND: &str = REVIEW_FOUND;
const OUTPUT_LIMIT: usize = 64 * 1024 * 1024;
const REVIEW_FILE: &str = ".review.md";
const HIDDEN: &str = "[hidden]";

const GRAFT_FILE_VAR: &str = "GIT_GRAFT_FILE";
const NO_GRAFTS: &str = "/dev/null/grafts";

fn clean_repo(folder: &Path) -> PathBuf {
    folder.join("repo")
}

struct Tools {
    python: PathBuf,
    built_in: Option<Arc<dyn BuiltInSteps>>,
    git: PathBuf,
    limit: Duration,
    clock: Arc<dyn Clock>,
    token: Option<String>,
}

impl Tools {
    fn system() -> Self {
        Tools {
            python: PathBuf::from(PYTHON),
            built_in: None,
            git: PathBuf::from(GIT),
            limit: LIMIT,
            clock: clock::system(),
            token: std::env::var(REVIEW_TOKEN_VAR)
                .ok()
                .filter(|token| !token.is_empty()),
        }
    }

    fn tokenless() -> Self {
        Tools {
            token: None,
            ..Tools::system()
        }
    }

    fn hide(&self, text: String) -> String {
        match &self.token {
            Some(token) => text.replace(token.as_str(), HIDDEN),
            None => text,
        }
    }
}

#[derive(Deserialize)]
struct Request {
    repo: String,
    pr: u64,
    issue: IssueKey,
    attempt: u64,
    k: u64,
    base: String,
    #[serde(default)]
    base_sha: String,
    head: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    login: String,
    #[serde(default)]
    checkout: PathBuf,
    out: PathBuf,
    #[serde(default)]
    settles: Vec<ReviewSettle>,
    #[serde(default)]
    built_in: Option<Prompts>,
}

#[derive(Deserialize)]
struct State {
    round: u64,
    head: String,
    #[serde(default)]
    findings: Vec<StateFinding>,
    #[serde(default)]
    score: Option<Value>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    comment: Option<String>,
    #[serde(skip)]
    settled_as_read: Option<u64>,
}

impl State {
    fn settled(&self) -> u64 {
        self.settled_as_read.unwrap_or_else(|| {
            self.findings
                .iter()
                .filter(|finding| finding.status == "settled")
                .count() as u64
        })
    }
}

#[derive(Deserialize)]
struct StateFinding {
    #[serde(default)]
    id: Value,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    fix: Option<String>,
    #[serde(default)]
    sites: Vec<Value>,
}

#[derive(Deserialize)]
struct Verdict {
    status: String,
    round: u64,
    score: Value,
    head: String,
    #[serde(default)]
    counts: Option<Counts>,
    #[serde(default)]
    findings: Vec<Finding>,
}

#[derive(Deserialize)]
struct Counts {
    #[serde(default)]
    blocker: u64,
    #[serde(default)]
    action: u64,
    #[serde(default)]
    settled: Option<u64>,
}

#[derive(Deserialize)]
struct Finding {
    id: Value,
    severity: String,
    status: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    fix: Option<String>,
    #[serde(default)]
    sites: Vec<Value>,
}

struct Ended {
    code: u8,
    state: Option<String>,
    findings: Vec<String>,
    last: Option<String>,
}

impl Ended {
    fn before_state(code: u8) -> Self {
        Ended {
            code,
            state: None,
            findings: Vec::new(),
            last: None,
        }
    }

    fn after(line: String, posted: Result<Posted, u8>) -> Self {
        match posted {
            Ok(posted) => Ended {
                code: posted.code,
                state: Some(line),
                findings: posted.findings,
                last: Some(posted.last),
            },
            Err(code) => Ended {
                code,
                state: Some(line),
                findings: Vec::new(),
                last: None,
            },
        }
    }

    fn render(&self, head: &str) -> String {
        let mut text = format!("{COMMIT_LINE}{head}\n{EXIT_LINE}{}\n", self.code);
        if let Some(state) = &self.state {
            text.push_str(&format!("{STATE_LINE}{state}\n"));
        }
        for finding in &self.findings {
            text.push_str(&format!("{FINDING_LINE}{finding}\n"));
        }
        if let Some(last) = &self.last {
            text.push_str(&format!("{LAST_LINE}{last}\n"));
        }
        text
    }
}

struct Exited {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

static WATCHED: AtomicI32 = AtomicI32::new(-1);

struct Posted {
    code: u8,
    findings: Vec<String>,
    last: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Before,
    Reread,
    Post,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Whole,
    Prepare,
    Review,
    Post,
}

impl Mode {
    fn reserve(self) -> Duration {
        match self {
            Mode::Whole | Mode::Review => POST_TIME + REREAD_TIME,
            Mode::Prepare | Mode::Post => Duration::ZERO,
        }
    }

    fn tools(self) -> Tools {
        let tools = match self {
            Mode::Review => Tools::tokenless(),
            _ => Tools::system(),
        };
        let limit = match self {
            Mode::Whole | Mode::Review => LIMIT,
            Mode::Prepare => PREPARE_TIME,
            Mode::Post => POST_TIME + REREAD_TIME,
        };
        Tools { limit, ..tools }
    }
}

fn parse_args(args: &[String]) -> Result<(Mode, PathBuf, Option<PathBuf>), String> {
    let (mode, request, tree) = match args {
        [request] => return Ok((Mode::Whole, PathBuf::from(request), None)),
        [mode, request] => (mode, request, None),
        [mode, request, tree] => (mode, request, Some(PathBuf::from(tree))),
        _ => {
            return Err(
                "expected a request file, or a mode, a request file and a worktree".to_string(),
            );
        }
    };
    let mode = match mode.as_str() {
        "prepare" => Mode::Prepare,
        "review" => Mode::Review,
        "post" => Mode::Post,
        other => return Err(format!("{other} is not a mode: prepare, review or post")),
    };
    Ok((mode, PathBuf::from(request), tree))
}

pub fn command(args: &[String], built_in: Arc<dyn BuiltInSteps>) -> ExitCode {
    match parse_args(args) {
        Ok((mode, request, tree)) => {
            let tools = Tools {
                built_in: Some(built_in),
                ..mode.tools()
            };
            ExitCode::from(round_here(mode, &request, tree.as_deref(), &tools))
        }
        Err(why) => {
            eprintln!("foundryd review-round: {why}");
            ExitCode::from(u8::from(ReviewExit::NotStarted))
        }
    }
}

fn round_here(mode: Mode, request: &Path, tree: Option<&Path>, tools: &Tools) -> u8 {
    let dir = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(error) => {
            eprintln!("foundryd review-round: the working directory cannot be read: {error}");
            return u8::from(ReviewExit::NotStarted);
        }
    };
    if let Err(error) = watch() {
        eprintln!("foundryd review-round: the watchdog cannot be started: {error}");
        return u8::from(ReviewExit::NotStarted);
    }
    run_mode(
        mode,
        request,
        &dir,
        tree,
        tools,
        &mut std::io::stdout().lock(),
    )
}

fn watch() -> nix::Result<()> {
    let (read, write) = pipe()?;
    for end in [&read, &write] {
        fcntl(end.as_fd(), FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
    }
    let read = read.into_raw_fd();
    let write = write.into_raw_fd();
    // SAFETY: the child calls only async-signal-safe functions until it exits (see `watchdog`).
    match unsafe { fork() }? {
        ForkResult::Child => watchdog(read, write),
        ForkResult::Parent { .. } => {
            // SAFETY: `read` is this process's copy of the pipe's read end, closed once here.
            unsafe { libc::close(read) };
            WATCHED.store(write, Ordering::SeqCst);
            Ok(())
        }
    }
}

fn watchdog(read: RawFd, write: RawFd) -> ! {
    let mut group: i32 = 0;
    let mut bytes = [0u8; 4];
    // SAFETY: close, setpgid, read, killpg and _exit are async-signal-safe and take integers
    // and a buffer on this stack.
    unsafe {
        libc::close(write);
        for fd in 0..3 {
            libc::close(fd);
        }
        libc::setpgid(0, 0);
        loop {
            let read = libc::read(read, bytes.as_mut_ptr().cast(), bytes.len());
            if read == 4 {
                group = i32::from_ne_bytes(bytes);
            } else if read == 0 || Errno::last_raw() != libc::EINTR {
                break;
            }
        }
        if group > 0 {
            libc::killpg(group, libc::SIGKILL);
        }
        libc::_exit(0)
    }
}

fn report(group: u32) {
    let fd = WATCHED.load(Ordering::SeqCst);
    let Ok(group) = i32::try_from(group) else {
        return;
    };
    if fd >= 0 {
        let bytes = group.to_ne_bytes();
        // SAFETY: `fd` is the watchdog pipe's write end, open for this process's whole life,
        // and `bytes` is four valid bytes.
        unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    }
}

#[cfg(test)]
fn run(request: &Path, dir: &Path, tools: &Tools, out: &mut dyn Write) -> u8 {
    run_mode(Mode::Whole, request, dir, None, tools, out)
}

fn run_mode(
    mode: Mode,
    request: &Path,
    dir: &Path,
    tree: Option<&Path>,
    tools: &Tools,
    out: &mut dyn Write,
) -> u8 {
    if let Err(error) = plain_dir(dir, Path::new(SCRATCH)) {
        eprintln!("foundryd review-round: {SCRATCH} is not a plain folder: {error}");
        return u8::from(ReviewExit::WriteFailed);
    }
    let result = dir.join(RESULT);
    let reviewed = dir.join(REVIEWED);
    let (past, found) = (dir.join(PAST), dir.join(FOUND));
    let stale: &[&Path] = match mode {
        Mode::Whole => &[&result],
        Mode::Prepare => &[&result, &reviewed, &past, &found],
        Mode::Review => &[&reviewed],
        Mode::Post => &[],
    };
    for path in stale {
        if let Err(error) = remove(path) {
            eprintln!("foundryd review-round: an earlier result cannot be removed: {error}");
            return u8::from(ReviewExit::WriteFailed);
        }
    }
    let request = match read_request(dir, request) {
        Ok(request) => request,
        Err(why) => {
            eprintln!("foundryd review-round: {why}");
            return u8::from(ReviewExit::NotStarted);
        }
    };
    if tree.is_some() == request.base_sha.is_empty() {
        eprintln!("foundryd review-round: a base_sha and a clean worktree come together");
        return u8::from(ReviewExit::NotStarted);
    }
    if tree.is_some_and(|tree| !tree.is_absolute()) {
        eprintln!("foundryd review-round: the clean worktree is not an absolute path");
        return u8::from(ReviewExit::NotStarted);
    }
    if mode == Mode::Whole && tree.is_some() {
        eprintln!(
            "foundryd review-round: a clean worktree needs the prepare, review and post steps"
        );
        return u8::from(ReviewExit::NotStarted);
    }
    if request.built_in.is_some() && matches!(mode, Mode::Whole | Mode::Review) {
        eprintln!("foundryd review-round: a built-in review runs in the daemon's sessions");
        return u8::from(ReviewExit::NotStarted);
    }
    let round = Round {
        request: &request,
        dir,
        tree,
        tools,
        mode,
        started: tools.clock.now(),
    };
    let (code, text, target) = match mode {
        Mode::Whole => {
            let ended = round.steps();
            (ended.code, ended.render(&request.head), Some(&result))
        }
        Mode::Prepare => match round.prepare() {
            Ok(()) => (u8::from(ReviewExit::Done), "ready\n".to_string(), None),
            Err(ended) => (ended.code, ended.render(&request.head), Some(&result)),
        },
        Mode::Review => {
            let code = round.reviewing();
            let text = format!("{COMMIT_LINE}{}\n{EXIT_LINE}{code}\n", request.head);
            (code, text, Some(&reviewed))
        }
        Mode::Post => match round.posting() {
            Ok(ended) => (ended.code, ended.render(&request.head), Some(&result)),
            Err(code) => return code,
        },
    };
    let text = tools.hide(text);
    if let Some(target) = target
        && let Err(error) = write_result(target, &text)
    {
        eprintln!("foundryd review-round: the result cannot be written: {error}");
        return u8::from(ReviewExit::WriteFailed);
    }
    if let Err(error) = out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        eprintln!("foundryd review-round: the result cannot be printed: {error}");
        return u8::from(ReviewExit::WriteFailed);
    }
    code
}

fn read_whole(dir: &Path, path: &Path) -> io::Result<Vec<u8>> {
    let path = dir.join(path);
    let (folder, relative) = match path.strip_prefix(dir) {
        Ok(relative) => (dir, relative),
        Err(_) => (
            path.parent().unwrap_or(dir),
            Path::new(path.file_name().unwrap_or_default()),
        ),
    };
    let relative = relative
        .to_str()
        .ok_or_else(|| io::Error::other("its path is not UTF-8"))?;
    Ok(plain_file(folder, relative, WHOLE)?.head)
}

fn read_request(dir: &Path, path: &Path) -> Result<Request, String> {
    let bytes =
        read_whole(dir, path).map_err(|error| format!("the request cannot be read: {error}"))?;
    let request: Request = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the request does not parse: {error}"))?;
    if !foundryd::workspaces::is_commit_id(&request.head) {
        return Err("the request's head is not a commit id".to_string());
    }
    if !request.base_sha.is_empty() && !foundryd::workspaces::is_commit_id(&request.base_sha) {
        return Err("the request's base_sha is not a commit id".to_string());
    }
    for (name, value) in [
        ("repo", &request.repo),
        ("base", &request.base),
        ("login", &request.login),
    ] {
        if value.is_empty() || value.starts_with('-') || value.contains(char::is_whitespace) {
            return Err(format!("the request's {name} is not a name"));
        }
    }
    if request.built_in.is_none()
        && (!request.checkout.is_absolute() || request.checkout.to_string_lossy().contains(':'))
    {
        return Err("the request's checkout is not one absolute path".to_string());
    }
    let mut parts = request.out.components();
    if !inside(&request.out)
        || parts.next() != Some(Component::Normal(OsStr::new(SCRATCH)))
        || parts.next().is_none()
    {
        return Err(format!(
            "the request's out is not a folder inside {SCRATCH}"
        ));
    }
    for (name, flag, value) in [
        ("title", "--title=", &request.title),
        ("body", "--body=", &request.body),
    ] {
        if value.contains('\0') {
            return Err(format!("the request's {name} holds a NUL"));
        }
        if flag.len() + value.len() > ARGUMENT_LIMIT {
            return Err(format!(
                "the request's {name} is longer than one argument can hold"
            ));
        }
    }
    Ok(request)
}

fn inside(path: &Path) -> bool {
    path.components().next().is_some()
        && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn plain_dir(dir: &Path, relative: &Path) -> io::Result<PathBuf> {
    if !inside(relative) {
        return Err(io::Error::other("not a folder inside the workspace"));
    }
    let mut path = dir.to_path_buf();
    for part in relative.components() {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => {
                return Err(io::Error::other(format!(
                    "{} is not a folder",
                    path.display()
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => fs::create_dir(&path)?,
            Err(error) => return Err(error),
        }
    }
    Ok(path)
}

fn remove(path: &Path) -> io::Result<()> {
    foundryd::removal::gone(fs::remove_file(path))
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    remove(path)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(bytes)
}

fn write_result(path: &Path, text: &str) -> io::Result<()> {
    let partial = path.with_extension("txt.partial");
    write_new(&partial, text.as_bytes())?;
    fs::rename(&partial, path)
}

struct Round<'a> {
    request: &'a Request,
    dir: &'a Path,
    tree: Option<&'a Path>,
    tools: &'a Tools,
    mode: Mode,
    started: Duration,
}

impl Round<'_> {
    fn steps(&self) -> Ended {
        let state = match self.gate() {
            Ok(state) => state,
            Err(ended) => return ended,
        };
        Ended::after(state_line(state.as_ref()), self.after_state(state.as_ref()))
    }

    fn gate(&self) -> Result<Option<State>, Ended> {
        if let Some(tree) = self.tree {
            self.make_clean_repo(tree).map_err(Ended::before_state)?;
        }
        match self.review_file_changed() {
            Ok(false) => {}
            Ok(true) => return Err(Ended::before_state(u8::from(ReviewExit::FileChanged))),
            Err(code) => return Err(Ended::before_state(code)),
        }
        let state = self.pr_state().map_err(Ended::before_state)?;
        if let (Some(tree), Some(state)) = (self.tree, state.as_ref()) {
            self.fetch_stored_head(tree, &state.head);
        }
        Ok(state)
    }

    fn fetch_stored_head(&self, tree: &Path, stored: &str) {
        if !foundryd::workspaces::is_commit_id(stored)
            || self.on_head(stored)
            || stored.eq_ignore_ascii_case(&self.request.base_sha)
        {
            return;
        }
        let Some(repo) = tree.parent().map(clean_repo) else {
            return;
        };
        let mut git = self.git();
        git.args(["cat-file", "-e", &format!("{stored}^{{commit}}")]);
        if matches!(
            self.execute(
                git,
                &repo,
                "git cat-file",
                u8::from(ReviewExit::DiffFailed),
                Step::Before
            ),
            Ok(Exited { code: Some(0), .. })
        ) {
            return;
        }
        if self.clean_fetch(&repo, &[stored]).is_err() {
            eprintln!(
                "foundryd review-round: the fetch of the stored head {stored} from the shared clone failed"
            );
        }
    }

    fn branch(&self) -> String {
        format!(
            "review/{}-{}-{}",
            self.request.issue, self.request.attempt, self.request.k
        )
    }

    fn unchanged(&self, state: Option<&State>) -> Result<(), u8> {
        if let Some(state) = state
            && self.on_head(&state.head)
            && state
                .findings
                .iter()
                .any(|f| open_blocker_or_action(&f.severity, &f.status))
        {
            return Err(u8::from(ReviewExit::NoChange));
        }
        Ok(())
    }

    fn prepare(&self) -> Result<(), Ended> {
        let state = self.gate()?;
        let line = state_line(state.as_ref());
        let lost = |code| Ended::after(line.clone(), Err(code));
        if let Some(saved) = self.step_one(state.as_ref()).map_err(lost)? {
            return Err(Ended::after(line, Ok(saved)));
        }
        self.make_branch(&self.branch()).map_err(lost)
    }

    fn step_one(&self, state: Option<&State>) -> Result<Option<Posted>, u8> {
        if let Err(code) = self.unchanged(state) {
            return state.and_then(unread_round).map(Some).ok_or(code);
        }
        Ok(state.and_then(|state| self.settled_on_head(state)))
    }

    fn on_head(&self, head: &str) -> bool {
        head.eq_ignore_ascii_case(&self.request.head)
    }

    fn settled_on_head(&self, state: &State) -> Option<Posted> {
        let settled = self.on_head(&state.head)
            && state
                .status
                .as_deref()
                .is_some_and(|status| status != "open");
        settled.then(|| saved_summary(state)).flatten()
    }

    fn reviewing(&self) -> u8 {
        let branch = self.branch();
        let outcome = self
            .resolve(&branch, u8::from(ReviewExit::BranchFailed))
            .and_then(|head| {
                if head == self.request.head {
                    Ok(())
                } else {
                    eprintln!(
                        "foundryd review-round: {branch} names something other than the head"
                    );
                    Err(u8::from(ReviewExit::BranchFailed))
                }
            })
            .and_then(|()| self.review(&branch))
            .and_then(|verdict| verdict_code(&verdict));
        outcome.unwrap_or_else(|code| code)
    }

    fn posting(&self) -> Result<Ended, u8> {
        let text = read_whole(self.dir, Path::new(REVIEWED))
            .and_then(|bytes| String::from_utf8(bytes).map_err(io::Error::other))
            .map_err(|error| {
                eprintln!("foundryd review-round: the reviewed file cannot be read: {error}");
                u8::from(ReviewExit::NotStarted)
            })?;
        let reviewed = parse_reviewed(&text, &self.request.head).ok_or_else(|| {
            eprintln!("foundryd review-round: the reviewed file is not for this head");
            u8::from(ReviewExit::NotStarted)
        })?;
        let state = match self.saved_state() {
            Ok(state) => state,
            Err(code) => return Ok(Ended::before_state(code)),
        };
        Ok(Ended::after(
            state_line(state.as_ref()),
            self.after_review(reviewed, state.as_ref()),
        ))
    }

    fn after_review(&self, reviewed: u8, before: Option<&State>) -> Result<Posted, u8> {
        let verdict = if matches!(
            ReviewExit::try_from(reviewed),
            Ok(ReviewExit::Done | ReviewExit::Open)
        ) {
            self.read_verdict()
        } else {
            Err(reviewed)
        };
        self.post_unless_saved(verdict, before)
    }

    fn post_unless_saved(
        &self,
        verdict: Result<Verdict, u8>,
        before: Option<&State>,
    ) -> Result<Posted, u8> {
        let reviewed = verdict.and_then(|verdict| Ok((verdict_code(&verdict)?, verdict)));
        let (code, verdict) = match (reviewed, self.saved_on_head(before)) {
            (_, Ok(Some(saved))) => return Ok(saved),
            (Err(failed), _) => return Err(failed),
            (Ok(_), Err(unread)) => return Err(unread),
            (Ok(reviewed), Ok(None)) => reviewed,
        };
        let (url, moved) = self.post()?;
        Ok(summary(
            &verdict,
            if moved {
                u8::from(ReviewExit::Stale)
            } else {
                code
            },
            &url,
        ))
    }

    fn saved_on_head(&self, before: Option<&State>) -> Result<Option<Posted>, u8> {
        let state = parse_state(&self.read_pr_state(Step::Reread)?)?;
        let Some(state) =
            state.filter(|state| self.on_head(&state.head) && !reviewed_again(before, state))
        else {
            return Ok(None);
        };
        match saved_summary(&state) {
            Some(saved) => Ok(Some(saved)),
            None => {
                eprintln!(
                    "foundryd review-round: pr-state names a round on the head that cannot be written as a result, so the round does not post"
                );
                Err(u8::from(ReviewExit::PostFailed))
            }
        }
    }

    fn saved_state(&self) -> Result<Option<State>, u8> {
        parse_applied(&self.state_file(STATE)?, &self.state_file(STATE_READ)?)
    }

    fn state_file(&self, path: &str) -> Result<Vec<u8>, u8> {
        read_whole(self.dir, Path::new(path)).map_err(|error| {
            eprintln!("foundryd review-round: the state file cannot be read: {error}");
            u8::from(ReviewExit::StateFailed)
        })
    }

    fn after_state(&self, state: Option<&State>) -> Result<Posted, u8> {
        if let Some(saved) = self.step_one(state)? {
            return Ok(saved);
        }
        let branch = self.branch();
        self.make_branch(&branch)?;
        self.post_unless_saved(self.review(&branch), state)
    }

    fn base_ref(&self) -> String {
        if self.request.base_sha.is_empty() {
            format!("origin/{}", self.request.base)
        } else {
            self.request.base_sha.clone()
        }
    }

    fn git(&self) -> Command {
        let mut git = Command::new(&self.tools.git);
        foundryd::git_auth::harden(&mut git);
        git.env(GRAFT_FILE_VAR, NO_GRAFTS)
            .env_remove(REVIEW_TOKEN_VAR)
            .env_remove(foundryd::git_auth::GH_TOKEN_VAR)
            .env_remove(foundryd::git_auth::TOKEN_VAR);
        git
    }

    fn work(&self) -> &Path {
        self.tree.unwrap_or(self.dir)
    }

    fn make_clean_repo(&self, tree: &Path) -> Result<(), u8> {
        let Some(folder) = tree.parent().filter(|folder| folder.is_dir()) else {
            eprintln!("foundryd review-round: the clean worktree's folder is not there");
            return Err(u8::from(ReviewExit::DiffFailed));
        };
        let repo = clean_repo(folder);
        for path in [tree, repo.as_path()] {
            if fs::symlink_metadata(path).is_ok() {
                eprintln!(
                    "foundryd review-round: {} is left from an earlier round",
                    path.display()
                );
                return Err(u8::from(ReviewExit::DiffFailed));
            }
        }
        let mut git = self.git();
        git.args(["init", "--quiet", "--template="]).arg(&repo);
        self.checked(git, folder, "git init")?;
        let mut git = self.git();
        git.args([
            "config",
            "remote.origin.url",
            &foundryd::git_auth::clone_url(&self.request.repo),
        ]);
        self.checked(git, &repo, "git config")?;
        let (base, head) = (&self.request.base_sha, &self.request.head);
        if self.clean_fetch(&repo, &[base, head]).is_err() {
            eprintln!(
                "foundryd review-round: the fetch of {base} and {head} from the shared clone failed"
            );
            return Err(u8::from(ReviewExit::DiffFailed));
        }
        let mut git = self.git();
        git.args(["rev-parse", "--is-shallow-repository"]);
        if self.checked(git, &repo, "git rev-parse")?.trim_ascii() != b"false" {
            eprintln!("foundryd review-round: the clean repo is shallow");
            return Err(u8::from(ReviewExit::DiffFailed));
        }
        let mut git = self.git();
        git.args(["merge-base", base, head]);
        self.checked(git, &repo, "git merge-base")?;
        let mut git = self.git();
        git.args(["worktree", "add", "--detach", "--quiet"])
            .arg(tree)
            .arg(head);
        self.checked(git, &repo, "git worktree add")?;
        Ok(())
    }

    fn clean_fetch(&self, repo: &Path, shas: &[&str]) -> Result<Vec<u8>, u8> {
        let mut git = self.git();
        foundryd::git_auth::only_local_remotes(&mut git);
        git.args(["fetch", "--no-tags"]).arg(self.dir).args(shas);
        self.checked(git, repo, "git fetch")
    }

    fn checked(&self, command: Command, at: &Path, name: &str) -> Result<Vec<u8>, u8> {
        let Exited {
            code,
            stdout,
            stderr,
        } = self.execute(
            command,
            at,
            name,
            u8::from(ReviewExit::DiffFailed),
            Step::Before,
        )?;
        if code != Some(0) {
            self.failed(&format!("{name} exited {code:?}"), &stderr);
            return Err(u8::from(ReviewExit::DiffFailed));
        }
        Ok(stdout)
    }

    fn failed(&self, what: &str, stderr: &[u8]) {
        let said = stderr_tail(
            &self
                .tools
                .hide(foundryd::secrets::redact(&String::from_utf8_lossy(stderr))),
        );
        if said.is_empty() {
            eprintln!("foundryd review-round: {what}");
        } else {
            eprintln!("foundryd review-round: {what}: {said}");
        }
    }

    fn review_file_changed(&self) -> Result<bool, u8> {
        if self.request.base_sha.is_empty() {
            let short = format!("origin/{}", self.request.base);
            let full = format!("refs/remotes/origin/{}", self.request.base);
            if self.resolve(&short, u8::from(ReviewExit::DiffFailed))?
                != self.resolve(&full, u8::from(ReviewExit::DiffFailed))?
            {
                eprintln!("foundryd review-round: {short} names something other than {full}");
                return Err(u8::from(ReviewExit::DiffFailed));
            }
        } else if self.resolve(&self.request.base_sha, u8::from(ReviewExit::DiffFailed))?
            != self.request.base_sha
        {
            eprintln!("foundryd review-round: the base commit is not in this clone");
            return Err(u8::from(ReviewExit::DiffFailed));
        }
        let range = format!("{}...{}", self.base_ref(), self.request.head);
        let mut git = self.git();
        git.args(["diff", "--name-only", "--no-renames", &range, "--"]);
        let Exited {
            code,
            stdout,
            stderr,
        } = self.execute(
            git,
            self.work(),
            "git diff",
            u8::from(ReviewExit::DiffFailed),
            Step::Before,
        )?;
        if code != Some(0) {
            self.failed(&format!("git diff exited {code:?}"), &stderr);
            return Err(u8::from(ReviewExit::DiffFailed));
        }
        Ok(String::from_utf8_lossy(&stdout)
            .lines()
            .any(|path| path == REVIEW_FILE))
    }

    fn pr_state(&self) -> Result<Option<State>, u8> {
        let read = match &self.request.built_in {
            Some(prompts) => {
                let Before { read, past } = self.built_in_before(prompts, Step::Before)?;
                self.keep_past(&past)?;
                read
            }
            None => self.read_pr_state(Step::Before)?,
        };
        let applied = settled_state(&read, &self.request.settles);
        let state = applied.as_ref().unwrap_or(&read);
        for (path, bytes) in [(STATE, state), (STATE_READ, &read)] {
            if let Err(error) = write_new(&self.dir.join(path), bytes) {
                eprintln!("foundryd review-round: the state file cannot be written: {error}");
                return Err(u8::from(ReviewExit::StateFailed));
            }
        }
        parse_applied(state, &read)
    }

    fn keep_past(&self, past: &[u8]) -> Result<(), u8> {
        write_new(&self.dir.join(PAST), past).map_err(|error| {
            eprintln!("foundryd review-round: the past file cannot be written: {error}");
            u8::from(ReviewExit::StateFailed)
        })
    }

    fn on_github<T>(
        &self,
        prompts: &Prompts,
        name: &str,
        failed: ReviewExit,
        step: Step,
        call: impl FnOnce(&dyn BuiltInSteps, &Ask<'_>) -> Result<T, NotDone>,
    ) -> Result<T, u8> {
        let left = self.left(name, step)?;
        let (Some(token), Some(steps)) = (&self.tools.token, &self.tools.built_in) else {
            eprintln!("foundryd review-round: no token for {name}");
            return Err(u8::from(failed));
        };
        let ask = Ask {
            repo: &self.request.repo,
            pr: self.request.pr,
            head: &self.request.head,
            login: &self.request.login,
            token,
            settles: &self.request.settles,
            prompts,
            clock: Arc::clone(&self.tools.clock),
            within: left,
            until: self.tools.clock.now().saturating_add(left),
        };
        call(steps.as_ref(), &ask).map_err(|NotDone { refused, why }| {
            eprintln!(
                "{}",
                self.tools
                    .hide(format!("foundryd review-round: {name}: {why}"))
            );
            u8::from(match refused {
                Refused::HandedOff => ReviewExit::HandedOff,
                Refused::Stale => ReviewExit::Stale,
                Refused::Unreadable => ReviewExit::ReviewFailed,
                Refused::TimedOut => ReviewExit::TimedOut,
                Refused::Failed => failed,
            })
        })
    }

    fn found(&self) -> Result<(Vec<u8>, Vec<u8>), u8> {
        let read = |path: &str| read_whole(self.dir, Path::new(path));
        read(PAST)
            .and_then(|past| Ok((past, read(FOUND)?)))
            .map_err(|error| {
                eprintln!("foundryd review-round: what the review found cannot be read: {error}");
                u8::from(ReviewExit::ReviewFailed)
            })
    }

    fn built_in_before(&self, prompts: &Prompts, step: Step) -> Result<Before, u8> {
        self.on_github(
            prompts,
            "the review's state",
            ReviewExit::StateFailed,
            step,
            |steps, ask| steps.before(ask),
        )
    }

    fn built_in_verdict(&self, prompts: &Prompts) -> Result<Verdict, u8> {
        let (past, found) = self.found()?;
        let verdict = self.on_github(
            prompts,
            "the review's verdict",
            ReviewExit::ReviewFailed,
            Step::Post,
            |steps, ask| steps.verdict(ask, &past, &found),
        )?;
        serde_json::from_slice(&verdict).map_err(|error| {
            eprintln!("foundryd review-round: the verdict does not parse: {error}");
            u8::from(ReviewExit::ReviewFailed)
        })
    }

    fn built_in_post(&self, prompts: &Prompts) -> Result<(String, bool), u8> {
        let (past, found) = self.found()?;
        self.on_github(
            prompts,
            "the post",
            ReviewExit::PostFailed,
            Step::Post,
            |steps, ask| steps.post(ask, &past, &found),
        )
    }

    fn read_pr_state(&self, step: Step) -> Result<Vec<u8>, u8> {
        if let Some(prompts) = &self.request.built_in {
            return self.built_in_before(prompts, step).map(|seen| seen.read);
        }
        let pr = self.request.pr.to_string();
        let command = self.python([
            "pr-state",
            "--repo",
            &self.request.repo,
            "--pr",
            &pr,
            "--poster",
            &self.request.login,
        ]);
        let Exited { code, stdout, .. } = self.execute(
            command,
            self.dir,
            "pr-state",
            u8::from(ReviewExit::StateFailed),
            step,
        )?;
        match code {
            Some(0) => {}
            Some(3) => return Err(u8::from(ReviewExit::HandedOff)),
            _ => {
                eprintln!("foundryd review-round: pr-state exited {code:?}");
                return Err(u8::from(ReviewExit::StateFailed));
            }
        }
        Ok(stdout)
    }

    fn make_branch(&self, branch: &str) -> Result<(), u8> {
        let mut git = self.git();
        git.args(["branch", "--force", branch, &self.request.head]);
        let Exited { code, stderr, .. } = self.execute(
            git,
            self.work(),
            "git branch",
            u8::from(ReviewExit::BranchFailed),
            Step::Before,
        )?;
        if code != Some(0) {
            self.failed(&format!("git branch exited {code:?}"), &stderr);
            return Err(u8::from(ReviewExit::BranchFailed));
        }
        if self.resolve(branch, u8::from(ReviewExit::BranchFailed))? != self.request.head {
            eprintln!("foundryd review-round: {branch} names something other than the head");
            return Err(u8::from(ReviewExit::BranchFailed));
        }
        Ok(())
    }

    fn resolve(&self, name: &str, failed: u8) -> Result<String, u8> {
        let mut git = self.git();
        git.args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{commit}}"),
        ]);
        let Exited {
            code,
            stdout,
            stderr,
        } = self.execute(git, self.work(), "git rev-parse", failed, Step::Before)?;
        if code != Some(0) {
            self.failed(&format!("{name} names no commit"), &stderr);
            return Err(failed);
        }
        Ok(String::from_utf8_lossy(&stdout).trim().to_string())
    }

    fn review(&self, branch: &str) -> Result<Verdict, u8> {
        let ready = plain_dir(self.dir, &self.request.out).and_then(|out| {
            fs::remove_dir_all(&out)?;
            fs::create_dir(&out)?;
            Ok(out.join("verdict.json"))
        });
        let verdict = match ready {
            Ok(verdict) => verdict,
            Err(error) => {
                eprintln!("foundryd review-round: the output folder cannot be made ready: {error}");
                return Err(u8::from(ReviewExit::ReviewFailed));
            }
        };
        let pr = self.request.pr.to_string();
        let base = self.base_ref();
        let out = match self.tree {
            Some(_) => self.dir.join(&self.request.out),
            None => self.request.out.clone(),
        };
        let title = format!("--title={}", self.request.title);
        let body = format!("--body={}", self.request.body);
        let command = self.python([
            OsStr::new("review"),
            OsStr::new("--format"),
            OsStr::new("plain"),
            OsStr::new("--base"),
            OsStr::new(&base),
            OsStr::new("--head"),
            OsStr::new(branch),
            OsStr::new("--pr"),
            OsStr::new(&pr),
            OsStr::new("--state-file"),
            self.dir.join(STATE).as_os_str(),
            OsStr::new("--out"),
            out.as_os_str(),
            OsStr::new(&title),
            OsStr::new(&body),
        ]);
        let Exited { code, .. } = self.execute(
            command,
            self.work(),
            "review",
            u8::from(ReviewExit::ReviewFailed),
            Step::Before,
        )?;
        if !matches!(code, Some(0 | 1)) {
            eprintln!("foundryd review-round: review exited {code:?}");
            return Err(u8::from(ReviewExit::ReviewFailed));
        }
        read_verdict_file(self.dir, &verdict)
    }

    fn read_verdict(&self) -> Result<Verdict, u8> {
        if let Some(prompts) = &self.request.built_in {
            return self.built_in_verdict(prompts);
        }
        let path = plain_dir(self.dir, &self.request.out)
            .map(|out| out.join("verdict.json"))
            .map_err(|error| {
                eprintln!("foundryd review-round: the output folder cannot be read: {error}");
                u8::from(ReviewExit::ReviewFailed)
            })?;
        read_verdict_file(self.dir, &path)
    }

    fn post(&self) -> Result<(String, bool), u8> {
        if let Some(prompts) = &self.request.built_in {
            return self.built_in_post(prompts);
        }
        let pr = self.request.pr.to_string();
        let command = self.python([
            OsStr::new("post"),
            OsStr::new("--repo"),
            OsStr::new(&self.request.repo),
            OsStr::new("--pr"),
            OsStr::new(&pr),
            OsStr::new("--poster"),
            OsStr::new(&self.request.login),
            OsStr::new("--out"),
            self.request.out.as_os_str(),
        ]);
        let Exited { code, stdout, .. } = self.execute(
            command,
            self.dir,
            "post",
            u8::from(ReviewExit::PostFailed),
            Step::Post,
        )?;
        let stdout = String::from_utf8_lossy(&stdout);
        let first = stdout.split_whitespace().next();
        if says_moved(&stdout) {
            return match first {
                Some(url) if is_url(url) && !says_superseded(&stdout) => {
                    Ok((url.to_string(), true))
                }
                _ => Err(u8::from(ReviewExit::Stale)),
            };
        }
        if code != Some(0) {
            eprintln!("foundryd review-round: post exited {code:?}");
            return Err(u8::from(ReviewExit::PostFailed));
        }
        match first {
            Some(url) if is_url(url) => Ok((url.to_string(), false)),
            _ => {
                eprintln!("foundryd review-round: post printed no comment URL");
                Err(u8::from(ReviewExit::PostFailed))
            }
        }
    }

    fn python<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut command = Command::new(&self.tools.python);
        foundryd::git_auth::harden_env(&mut command);
        command
            .env(GRAFT_FILE_VAR, NO_GRAFTS)
            .args(["-P", "-m", "review_gate"])
            .args(args)
            .env("PYTHONPATH", &self.request.checkout);
        command
    }

    fn left(&self, name: &str, step: Step) -> Result<Duration, u8> {
        let budget = match step {
            Step::Before => self.tools.limit.saturating_sub(self.mode.reserve()),
            Step::Reread => self.tools.limit.saturating_sub(POST_TIME),
            Step::Post => self.tools.limit,
        };
        let spent = self.tools.clock.now().saturating_sub(self.started);
        let left = budget.saturating_sub(spent);
        if left.is_zero() {
            eprintln!("foundryd review-round: the round ran out of time before {name}");
            return Err(u8::from(ReviewExit::TimedOut));
        }
        Ok(left)
    }

    fn execute(
        &self,
        mut command: Command,
        at: &Path,
        name: &str,
        failed: u8,
        step: Step,
    ) -> Result<Exited, u8> {
        let left = self.left(name, step)?;
        command
            .current_dir(at)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        if self.mode == Mode::Review {
            command
                .env_remove(REVIEW_TOKEN_VAR)
                .env_remove(foundryd::git_auth::GH_TOKEN_VAR)
                .env_remove(foundryd::git_auth::TOKEN_VAR);
        }
        let child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                eprintln!("foundryd review-round: {name} did not start: {error}");
                return Err(failed);
            }
        };
        report(child.id());
        let waited = wait(child, left, &*self.tools.clock);
        report(0);
        match waited {
            Waited::Exited(exited) => Ok(exited),
            Waited::TooMuch => {
                eprintln!("foundryd review-round: {name} printed too much");
                Err(failed)
            }
            Waited::Lost(error) => {
                eprintln!("foundryd review-round: {name} could not be waited for: {error}");
                Err(failed)
            }
            Waited::TimedOut => {
                eprintln!("foundryd review-round: {name} ran out of time");
                Err(u8::from(ReviewExit::TimedOut))
            }
        }
    }
}

fn same_round(before: Option<&State>, state: &State) -> bool {
    before.is_some_and(|before| {
        before.round == state.round && before.head.eq_ignore_ascii_case(&state.head)
    })
}

fn reviewed_again(before: Option<&State>, state: &State) -> bool {
    same_round(before, state)
        && state
            .status
            .as_deref()
            .is_none_or(|status| status == "open")
}

fn settled_state(read: &[u8], settles: &[ReviewSettle]) -> Option<Vec<u8>> {
    if settles.is_empty() {
        return None;
    }
    let mut state: Value = serde_json::from_slice(read).ok()?;
    let mut changed = false;
    for finding in state.get_mut("findings")?.as_array_mut()? {
        let Some(settle) = finding["id"].as_str().and_then(|id| {
            settles
                .iter()
                .find(|settle| settle.id.eq_ignore_ascii_case(id))
        }) else {
            continue;
        };
        if finding["status"] == "open" {
            finding["status"] = "settled".into();
            finding["settled_reason"] = format!("{SETTLED_BY}: {}", settle.reason).into();
            changed = true;
        }
    }
    changed.then(|| state.to_string().into_bytes())
}

fn parse_state(stdout: &[u8]) -> Result<Option<State>, u8> {
    if stdout.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice::<Option<State>>(stdout).map_err(|error| {
        eprintln!("foundryd review-round: the state does not parse: {error}");
        u8::from(ReviewExit::StateFailed)
    })
}

fn parse_applied(state: &[u8], read: &[u8]) -> Result<Option<State>, u8> {
    let settled_as_read = parse_state(read)?.map(|read| read.settled());
    Ok(parse_state(state)?.map(|state| State {
        settled_as_read,
        ..state
    }))
}

fn read_verdict_file(dir: &Path, path: &Path) -> Result<Verdict, u8> {
    let bytes = read_whole(dir, path).map_err(|error| {
        eprintln!("foundryd review-round: review wrote no verdict: {error}");
        u8::from(ReviewExit::ReviewFailed)
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        eprintln!("foundryd review-round: the verdict does not parse: {error}");
        u8::from(ReviewExit::ReviewFailed)
    })
}

fn verdict_code(verdict: &Verdict) -> Result<u8, u8> {
    if let Some(code) = round_code(&verdict.status, &scalar(&verdict.score)) {
        return Ok(code);
    }
    match verdict.status.as_str() {
        "incomplete" => Err(u8::from(ReviewExit::Incomplete)),
        _ => {
            eprintln!(
                "foundryd review-round: review wrote a status that is neither done at 5/5, open nor incomplete"
            );
            Err(u8::from(ReviewExit::ReviewFailed))
        }
    }
}

fn round_code(status: &str, score: &str) -> Option<u8> {
    match status {
        "done" if score == "5" => Some(u8::from(ReviewExit::Done)),
        "open" => Some(u8::from(ReviewExit::Open)),
        _ => None,
    }
}

fn state_line(state: Option<&State>) -> String {
    match state {
        Some(state) => format!(
            "round {} head {} settled {}",
            state.round,
            one_line(&state.head),
            state.settled()
        ),
        None => "none".to_string(),
    }
}

fn parse_reviewed(text: &str, head: &str) -> Option<u8> {
    let rest = text.strip_prefix(&format!("{COMMIT_LINE}{head}\n{EXIT_LINE}"))?;
    let code = rest.strip_suffix('\n')?;
    if code.is_empty() || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    code.parse().ok()
}

enum Waited {
    Exited(Exited),
    TooMuch,
    Lost(io::Error),
    TimedOut,
}

fn wait(mut child: Child, limit: Duration, clock: &dyn Clock) -> Waited {
    let started = clock.now();
    let stdout = drain(child.stdout.take(), OUTPUT_LIMIT);
    let stderr = drain(child.stderr.take(), OUTPUT_LIMIT);
    let mut status = None;
    loop {
        if status.is_none() {
            let found = match exited(&child) {
                Ok(true) => {
                    kill_group(&mut child);
                    child.try_wait()
                }
                Ok(false) => Ok(None),
                Err(error) => Err(error),
            };
            match found {
                Ok(found) => status = found,
                Err(error) => {
                    kill_group(&mut child);
                    return Waited::Lost(error);
                }
            }
        }
        if status.is_some() && stdout.is_finished() && stderr.is_finished() {
            break;
        }
        if clock.now().saturating_sub(started) >= limit {
            kill_group(&mut child);
            return Waited::TimedOut;
        }
        thread::sleep(POLL);
    }
    let (stdout, over_out) = stdout.join().unwrap_or_default();
    let (stderr, over_err) = stderr.join().unwrap_or_default();
    if over_out || over_err {
        return Waited::TooMuch;
    }
    Waited::Exited(Exited {
        code: status.and_then(|status| status.code()),
        stdout,
        stderr,
    })
}

fn exited(child: &Child) -> io::Result<bool> {
    let pid = libc::id_t::from(child.id());
    // SAFETY: `siginfo_t` is plain data, and all zeroes is a valid value of it.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
        // SAFETY: `info` is a valid `siginfo_t` on this stack, and WNOWAIT leaves the child unreaped.
        if unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) } == 0 {
            // SAFETY: waitid returned 0, so `info` holds what it wrote, or the zeroes when nothing exited.
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn open_blocker_or_action(severity: &str, status: &str) -> bool {
    status == "open" && matches!(severity, "blocker" | "action")
}

struct View<'a> {
    id: &'a Value,
    severity: &'a str,
    status: &'a str,
    sites: &'a [Value],
    title: Option<&'a str>,
    fix: Option<&'a str>,
}

impl Finding {
    fn view(&self) -> View<'_> {
        View {
            id: &self.id,
            severity: &self.severity,
            status: &self.status,
            sites: &self.sites,
            title: self.title.as_deref(),
            fix: self.fix.as_deref(),
        }
    }
}

impl StateFinding {
    fn view(&self) -> View<'_> {
        View {
            id: &self.id,
            severity: &self.severity,
            status: &self.status,
            sites: &self.sites,
            title: self.title.as_deref(),
            fix: self.fix.as_deref(),
        }
    }
}

#[derive(Default)]
struct Tally {
    findings: Vec<String>,
    blockers: u64,
    actions: u64,
    settled: u64,
}

impl Tally {
    fn of<'a>(views: impl Iterator<Item = View<'a>>) -> Tally {
        let mut tally = Tally::default();
        for view in views {
            if view.status == "settled" {
                tally.settled += 1;
            }
            if !open_blocker_or_action(view.severity, view.status) {
                continue;
            }
            if view.severity == "blocker" {
                tally.blockers += 1;
            } else {
                tally.actions += 1;
            }
            tally.findings.push(finding_line(&view));
        }
        tally
    }

    fn posted(self, code: u8, round: Line<'_>) -> Posted {
        let last = format!(
            "review-gate: {} round {} score {}/5 head {} open {}/{} settled {} comment {}",
            one_line(round.status),
            round.round,
            round.score,
            one_line(round.head),
            self.blockers,
            self.actions,
            self.settled,
            one_line(round.url)
        );
        Posted {
            code,
            findings: self.findings,
            last,
        }
    }
}

struct Line<'a> {
    status: &'a str,
    round: u64,
    score: &'a str,
    head: &'a str,
    url: &'a str,
}

fn summary(verdict: &Verdict, code: u8, url: &str) -> Posted {
    let mut tally = Tally::of(verdict.findings.iter().map(Finding::view));
    if let Some(counts) = &verdict.counts {
        tally.blockers = counts.blocker;
        tally.actions = counts.action;
        if let Some(settled) = counts.settled {
            tally.settled = settled;
        }
    }
    let score = scalar(&verdict.score);
    tally.posted(
        code,
        Line {
            status: &verdict.status,
            round: verdict.round,
            score: &score,
            head: &verdict.head,
            url,
        },
    )
}

fn finding_line(view: &View<'_>) -> String {
    format!(
        "{} | {} | {} | {} | fix: {}",
        scalar(view.id),
        one_line(view.severity),
        site(view.sites.first()),
        one_line(view.title.unwrap_or("")),
        one_line(view.fix.unwrap_or(""))
    )
}

fn saved_summary(state: &State) -> Option<Posted> {
    let url = state.comment.as_deref().filter(|url| is_url(url))?;
    let status = state.status.as_deref().filter(|status| is_word(status))?;
    let score = state
        .score
        .as_ref()
        .map(scalar)
        .filter(|score| is_word(score))?;
    let tally = Tally {
        settled: state.settled(),
        ..Tally::of(state.findings.iter().map(StateFinding::view))
    };
    let code = match round_code(status, &score) {
        Some(code) if code == u8::from(ReviewExit::Open) && tally.blockers + tally.actions == 0 => {
            return None;
        }
        Some(code) => code,
        None => u8::from(ReviewExit::PostFailed),
    };
    Some(tally.posted(
        code,
        Line {
            status,
            round: state.round,
            score: &score,
            head: &state.head,
            url,
        },
    ))
}

fn unread_round(state: &State) -> Option<Posted> {
    let posted = saved_summary(state).filter(|posted| posted.code == u8::from(ReviewExit::Open))?;
    Some(Posted {
        code: u8::from(ReviewExit::NoChange),
        ..posted
    })
}

fn is_word(text: &str) -> bool {
    !text.is_empty() && !text.contains(char::is_whitespace)
}

fn site(site: Option<&Value>) -> String {
    let Some(site) = site else {
        return "-".to_string();
    };
    if let Value::Object(fields) = site {
        let file = fields.get("file").or_else(|| fields.get("path"));
        return match (file, fields.get("line")) {
            (Some(file), Some(line)) if !line.is_null() => {
                format!("{}:{}", scalar(file), scalar(line))
            }
            (Some(file), _) => scalar(file),
            (None, _) => "-".to_string(),
        };
    }
    scalar(site)
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(text) => one_line(text),
        other => one_line(&other.to_string()),
    }
}

fn one_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

fn is_url(word: &str) -> bool {
    word.starts_with("https://") || word.starts_with("http://")
}

fn moved_word(stdout: &str) -> Option<&str> {
    let mut words = stdout.lines().next().unwrap_or("").split_whitespace();
    let word = match words.next() {
        Some(url) if is_url(url) => words.next(),
        first => first,
    };
    word.map(|word| word.trim_matches(|c: char| !c.is_ascii_alphanumeric()))
}

fn says_moved(stdout: &str) -> bool {
    moved_word(stdout).is_some_and(|word| {
        word.eq_ignore_ascii_case("stale") || word.eq_ignore_ascii_case("superseded")
    })
}

fn says_superseded(stdout: &str) -> bool {
    moved_word(stdout).is_some_and(|word| word.eq_ignore_ascii_case("superseded"))
        || stdout
            .lines()
            .next()
            .unwrap_or("")
            .contains("a newer round is already posted")
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command;

    use clap::{CommandFactory as _, Parser as _};
    use nix::sys::signal::{Signal, killpg};
    use nix::unistd::Pid;
    use serde_json::json;

    use super::*;

    const STUB: &str = r#"#!/bin/sh
d='@STUB@'
n=0
while [ -e "$d/calls/$n.argv" ]; do n=$((n + 1)); done
trap ': > "$d/calls/$n.done"' EXIT
printf '%s\0' "$@" > "$d/calls/$n.argv"
printf '%s' "$PYTHONPATH" > "$d/calls/$n.pythonpath"
printf '%s' "${GITHUB_TOKEN-unset}" > "$d/calls/$n.token"
printf '%s' "${GH_TOKEN-unset}" > "$d/calls/$n.ghtoken"
[ -e "$d/record-gitenv" ] && env | grep -E '^GIT_' | sort > "$d/calls/$n.gitenv"
echo $$ > "$d/calls/$n.pid"
pwd -P > "$d/calls/$n.pwd"
[ -e .factory/review-result.txt ] && : > "$d/calls/$n.result-present"
prev=
out=
state=
base=
head=
for a in "$@"; do
  [ "$prev" = --out ] && out=$a
  [ "$prev" = --state-file ] && state=$a
  [ "$prev" = --base ] && base=$a
  [ "$prev" = --head ] && head=$a
  prev=$a
done
word() { word=; { IFS= read -r word || :; } < "$1"; }
[ "$4" = review ] && [ -f "$d/review.diff" ] && git diff "$base...$head" > "$d/calls/$n.diff" 2>&1
[ "$4" = review ] && [ -e "$d/record-origin" ] && git remote get-url origin > "$d/calls/$n.origin" 2>/dev/null
[ -n "$state" ] && [ -f "$state" ] && : > "$d/calls/$n.state-exists"
[ -n "$state" ] && cat "$state" > "$d/calls/$n.state"
[ -f "$d/$4.orphan" ] && { sleep 60 & echo $! > "$d/calls/$n.orphan"; }
[ -f "$d/$4.quiet" ] && { sleep 60 >/dev/null 2>&1 & echo $! > "$d/calls/$n.quiet"; }
[ -f "$d/$4.sleep" ] && word "$d/$4.sleep" && sleep "$word"
[ -f "$d/$4.out" ] && cat "$d/$4.out"
[ -f "$d/$4.err" ] && cat "$d/$4.err" >&2
[ "$4" = review ] && [ -f "$d/verdict.json" ] && cp "$d/verdict.json" "$out/verdict.json"
[ "$4" = review ] && [ -f "$d/review.write" ] && word "$d/review.write" && echo written > "$out/$word"
[ "$4" = review ] && for next in "$d"/next.*; do [ -f "$next" ] && mv "$next" "$d/${next##*/next.}"; done
[ -f "$d/$4.touch" ] && word "$d/$4.touch" && touch "$word"
if [ -f "$d/$4.code" ]; then word "$d/$4.code"; exit "$word"; fi
[ "$4" = review ] && exit 1
exit 0
"#;

    const URL: &str = "https://github.com/o/r/pull/7#issuecomment-1";
    const CHILD_RUN: &str = "FOUNDRY_REVIEW_ROUND_CHILD";
    const CHILD_LIMIT: &str = "FOUNDRY_REVIEW_ROUND_CHILD_LIMIT_MS";
    const CHILD_TEST: &str = "review::tests::review_round::a_round_in_a_child_process";

    struct Fixture {
        _root: tempfile::TempDir,
        ws: PathBuf,
        stub: PathBuf,
        python: PathBuf,
        checkout: PathBuf,
        head: String,
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_string()
    }

    fn fixture_with(base: &[(&str, &str)], change: impl FnOnce(&Path)) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let ws = root.path().join("ws");
        fs::create_dir_all(&ws).unwrap();
        git(&ws, &["init", "-q"]);
        fs::write(ws.join("a.txt"), "a\n").unwrap();
        for (path, text) in base {
            fs::write(ws.join(path), text).unwrap();
        }
        git(&ws, &["add", "-A"]);
        git(&ws, &["commit", "-q", "-m", "base"]);
        git(&ws, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        change(&ws);
        git(&ws, &["add", "-A"]);
        git(&ws, &["commit", "-q", "-m", "head"]);
        let head = git(&ws, &["rev-parse", "HEAD"]);
        git(&ws, &["checkout", "-q", "--detach"]);
        Fixture::around(root, head)
    }

    thread_local! {
        static PLAIN: std::cell::OnceCell<Fixture> = const { std::cell::OnceCell::new() };
    }

    fn fixture() -> Fixture {
        PLAIN.with(|plain| {
            plain
                .get_or_init(|| fixture_with(&[], |ws| fs::write(ws.join("b.txt"), "b\n").unwrap()))
                .copy()
        })
    }

    fn copy_tree(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), &target).unwrap();
            }
        }
    }

    fn common_dir(f: &Fixture) -> PathBuf {
        let common = PathBuf::from(git(&f.ws, &["rev-parse", "--git-common-dir"]));
        if common.is_absolute() {
            common
        } else {
            f.ws.join(common)
        }
    }

    fn real_git() -> String {
        let found = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap()
            .stdout;
        String::from_utf8(found).unwrap().trim().to_string()
    }

    impl Fixture {
        fn around(root: tempfile::TempDir, head: String) -> Fixture {
            let ws = root.path().join("ws");
            let stub = root.path().join("stub");
            fs::create_dir_all(stub.join("calls")).unwrap();
            fs::create_dir_all(stub.join("bin")).unwrap();
            let python = stub.join("bin").join("python3");
            fs::write(&python, STUB.replace("@STUB@", stub.to_str().unwrap())).unwrap();
            fs::set_permissions(&python, fs::Permissions::from_mode(0o755)).unwrap();
            let checkout = root.path().join("checkout");
            fs::create_dir_all(&checkout).unwrap();
            Fixture {
                _root: root,
                ws,
                stub,
                python,
                checkout,
                head,
            }
        }

        fn copy(&self) -> Fixture {
            let root = tempfile::tempdir().unwrap();
            copy_tree(&self.ws, &root.path().join("ws"));
            Fixture::around(root, self.head.clone())
        }

        fn request(&self) -> serde_json::Value {
            json!({
                "repo": "o/r",
                "pr": 7,
                "issue": 954,
                "attempt": 1,
                "k": 2,
                "base": "main",
                "head": self.head,
                "title": "feat: a change",
                "body": "the body",
                "login": "factory-bot",
                "checkout": self.checkout,
                "out": ".factory/review-out",
            })
        }

        fn canned(&self, name: &str, text: &str) {
            fs::write(self.stub.join(name), text).unwrap();
        }

        fn verdict(&self, verdict: serde_json::Value) {
            self.canned("verdict.json", &verdict.to_string());
        }

        fn tools(&self) -> Tools {
            Tools {
                python: self.python.clone(),
                built_in: None,
                git: PathBuf::from(GIT),
                limit: LIMIT,
                clock: clock::system(),
                token: None,
            }
        }

        fn run_with(&self, request: serde_json::Value, tools: &Tools) -> (u8, String) {
            let path = self.ws.join(".factory").join("review-request.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, request.to_string()).unwrap();
            let mut out = Vec::new();
            let code = run(
                Path::new(".factory/review-request.json"),
                &self.ws,
                tools,
                &mut out,
            );
            (code, String::from_utf8(out).unwrap())
        }

        fn run(&self) -> (u8, String) {
            self.run_with(self.request(), &self.tools())
        }

        fn run_outside_scratch(&self) -> (u8, String) {
            fs::write(self.ws.join("request.json"), self.request().to_string()).unwrap();
            let mut out = Vec::new();
            let code = run(Path::new("request.json"), &self.ws, &self.tools(), &mut out);
            (code, String::from_utf8(out).unwrap())
        }

        fn child(&self, token: Option<&str>, limit: Option<Duration>) -> std::process::Child {
            fs::write(self.ws.join("request.json"), self.request().to_string()).unwrap();
            let path = format!(
                "{}:{}",
                self.python.parent().unwrap().display(),
                std::env::var("PATH").unwrap_or_default()
            );
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([CHILD_TEST, "--exact", "--nocapture", "--test-threads=1"])
                .current_dir(&self.ws)
                .env(CHILD_RUN, "1")
                .env("PATH", path)
                .process_group(0)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            match token {
                Some(token) => command.env("GITHUB_TOKEN", token),
                None => command.env_remove("GITHUB_TOKEN"),
            };
            if let Some(limit) = limit {
                command.env(CHILD_LIMIT, limit.as_millis().to_string());
            }
            command.spawn().unwrap()
        }

        fn jumping(&self, limit: Duration, jumps: &[(usize, Duration)]) -> Tools {
            Tools {
                limit,
                clock: Arc::new(Jumps {
                    calls: self.stub.join("calls"),
                    jumps: jumps.to_vec(),
                }),
                ..self.tools()
            }
        }

        fn subs(&self) -> Vec<String> {
            self.calls().iter().map(|c| sub(c).to_string()).collect()
        }

        fn result_file(&self) -> String {
            fs::read_to_string(self.ws.join(".factory/review-result.txt")).unwrap()
        }

        fn calls(&self) -> Vec<Vec<String>> {
            let mut calls = Vec::new();
            for n in 0.. {
                let Ok(bytes) = fs::read(self.stub.join("calls").join(format!("{n}.argv"))) else {
                    break;
                };
                let text = String::from_utf8(bytes).unwrap();
                let mut args: Vec<String> = text.split('\0').map(str::to_string).collect();
                args.pop();
                calls.push(args);
            }
            calls
        }

        fn call_file(&self, n: usize, ext: &str) -> Option<String> {
            fs::read_to_string(self.stub.join("calls").join(format!("{n}.{ext}"))).ok()
        }

        fn state_file(&self) -> String {
            self.ws
                .join(".factory/review-state.json")
                .to_str()
                .unwrap()
                .to_string()
        }

        fn done(&self) {
            self.verdict(json!({
                "status": "done",
                "round": 1,
                "score": 5,
                "head": self.head,
                "counts": {"blocker": 0, "action": 0, "nit": 0},
                "findings": [],
            }));
            self.canned("review.code", "0");
            self.canned("post.out", &format!("{URL}\nposted\n"));
        }
    }

    struct Jumps {
        calls: PathBuf,
        jumps: Vec<(usize, Duration)>,
    }

    const JUMP_AFTER: Duration = Duration::from_millis(50);

    impl Jumps {
        fn jumped(&self, n: usize) -> bool {
            self.calls.join(format!("{n}.done")).exists()
                || fs::metadata(self.calls.join(format!("{n}.argv")))
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|at| at.elapsed().is_ok_and(|age| age >= JUMP_AFTER))
        }
    }

    impl Clock for Jumps {
        fn now(&self) -> Duration {
            let jumped: Duration = self
                .jumps
                .iter()
                .filter(|(n, _)| self.jumped(*n))
                .map(|(_, jump)| *jump)
                .sum();
            clock::SystemClock.now() + jumped
        }
    }

    fn sub(call: &[String]) -> &str {
        call.get(3).map(String::as_str).unwrap_or("")
    }

    fn saved_round(head: &str, status: &str, score: u64, findings: Value) -> String {
        json!({
            "round": 1,
            "head": head,
            "tool_version": "1",
            "findings": findings,
            "reopened": [],
            "score": score,
            "status": status,
            "comment": URL,
        })
        .to_string()
    }

    fn gone(pid: &str) -> bool {
        let output = Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&output.stdout);
        let stat = stat.trim();
        stat.is_empty() || stat.starts_with('Z')
    }

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let started = std::time::Instant::now();
        while !done() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "waited 30s for {what}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    mod built_in_review {
        use super::*;
        use foundryd::review_gate::finding::{Finding as Found, Severity, Site};
        use foundryd::review_gate::on_github::OnGitHub;
        use foundryd::review_gate::rules::Held;
        use foundryd::review_gate::run::Reviewed;
        use foundryd::review_gate::state::Past;
        use foundryd::workspaces::{REVIEW_FOUND, REVIEW_PAST};

        const TOKEN: &str = "ghs_reviewtoken0123456789";
        const COMMENT: &str = "https://github.com/o/r/pull/7#issuecomment-900";
        const GH: &str = r#"#!/bin/sh
cd '@GH@' || exit 9
echo "$*" | head -n 1 >> calls
[ "$GH_TOKEN" = '@TOKEN@' ] || { echo 'no token' >&2; exit 4; }
case "$*" in
*--method*)
  for arg in "$@"; do case "$arg" in body=*) printf %s "${arg#body=}" > "body" ;; esac; done
  echo 900 ;;
*issues/7/comments*) cat comments.json ;;
*pulls/7/comments*) echo '[]' ;;
*collaborators/tomkaczocha/permission*) echo admin ;;
*) cat head ;;
esac
echo done >> done
"#;

        struct Rig {
            f: Fixture,
            gh: PathBuf,
        }

        impl Rig {
            fn new() -> Rig {
                let f = fixture();
                let gh = f.stub.join("gh");
                fs::create_dir_all(&gh).unwrap();
                fs::write(
                    gh.join("gh"),
                    GH.replace("@GH@", gh.to_str().unwrap())
                        .replace("@TOKEN@", TOKEN),
                )
                .unwrap();
                fs::set_permissions(gh.join("gh"), fs::Permissions::from_mode(0o755)).unwrap();
                fs::write(gh.join("comments.json"), "[]").unwrap();
                fs::write(gh.join("head"), &f.head).unwrap();
                Rig { f, gh }
            }

            fn request(&self) -> Value {
                let mut request = self.f.request();
                let fields = request.as_object_mut().unwrap();
                fields.remove("checkout");
                fields.insert(
                    "built_in".to_string(),
                    serde_json::to_value(Prompts::built_in()).unwrap(),
                );
                request
            }

            fn tools(&self) -> Tools {
                Tools {
                    built_in: Some(Arc::new(OnGitHub::new(
                        self.gh.join("gh"),
                        Arc::new(|text: &str| text.to_string()),
                    ))),
                    token: Some(TOKEN.to_string()),
                    ..self.f.tools()
                }
            }

            fn go_with(&self, mode: Mode, request: &Value, tools: &Tools) -> (u8, String) {
                let path = self.f.ws.join(".factory/review-request.json");
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, request.to_string()).unwrap();
                let mut out = Vec::new();
                let code = run_mode(
                    mode,
                    Path::new(".factory/review-request.json"),
                    &self.f.ws,
                    None,
                    tools,
                    &mut out,
                );
                (code, String::from_utf8(out).unwrap())
            }

            fn go(&self, mode: Mode) -> (u8, String) {
                self.go_with(mode, &self.request(), &self.tools())
            }

            fn file(&self, path: &str) -> String {
                fs::read_to_string(self.f.ws.join(path)).unwrap()
            }

            fn past(&self) -> Past {
                serde_json::from_str(&self.file(REVIEW_PAST)).unwrap()
            }

            fn finds(&self, reviewed: &Reviewed) {
                fs::write(
                    self.f.ws.join(REVIEW_FOUND),
                    serde_json::to_vec(reviewed).unwrap(),
                )
                .unwrap();
                self.ends(u8::from(if reviewed.score == 5 {
                    ReviewExit::Done
                } else {
                    ReviewExit::Open
                }));
            }

            fn ends(&self, code: u8) {
                fs::write(
                    self.f.ws.join(REVIEWED),
                    format!("commit: {}\nexit: {code}\n", self.f.head),
                )
                .unwrap();
            }

            fn says(&self, id: u64, login: &str, body: &str) {
                let path = self.gh.join("comments.json");
                let mut all: Vec<Value> =
                    serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
                all.retain(|one| one["id"] != id);
                all.push(json!({"id": id, "user": {"login": login}, "body": body}));
                fs::write(path, Value::from(all).to_string()).unwrap();
            }

            fn keep_posted(&self) {
                let body = fs::read_to_string(self.gh.join("body")).unwrap();
                self.says(900, "factory-bot", &body);
            }

            fn wrote(&self) -> bool {
                self.gh.join("body").exists()
            }

            fn posts(&self, reviewed: &Reviewed) -> (u8, String) {
                assert_eq!(self.go(Mode::Prepare), (0, "ready\n".to_string()));
                self.finds(reviewed);
                let ended = self.go(Mode::Post);
                assert!(self.wrote(), "{ended:?}");
                self.keep_posted();
                ended
            }
        }

        fn clean() -> Reviewed {
            Reviewed {
                personas: Vec::new(),
                checked: true,
                did: Vec::new(),
                open: Vec::new(),
                fixed: Vec::new(),
                binary: Vec::new(),
                earlier: Vec::new(),
                whole: None,
                ran: String::new(),
                score: 5,
            }
        }

        fn one_action() -> Reviewed {
            Reviewed {
                open: vec![Held {
                    id: "f1".to_string(),
                    finding: Found {
                        title: "b.txt is never read".to_string(),
                        scenario: "a caller waits for it".to_string(),
                        severity: Severity::Action,
                        fix: "read it".to_string(),
                        sites: vec![Site::parse("b.txt:1").unwrap()],
                        evidence: String::new(),
                        ruled_out: String::new(),
                        personas: vec!["security".to_string()],
                        joined: Vec::new(),
                    },
                }],
                score: 4,
                ..clean()
            }
        }

        #[test]
        fn a_review_with_no_open_finding_ends_as_one_of_the_program_does() {
            let rig = Rig::new();
            let (code, printed) = rig.posts(&clean());
            let expected = format!(
                "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {COMMENT}\n",
                head = rig.f.head
            );
            assert_eq!((code, printed.as_str()), (0, expected.as_str()));
            assert_eq!(rig.f.result_file(), expected);
            assert!(rig.f.calls().is_empty(), "no Python program runs");
        }

        #[test]
        fn an_open_finding_is_a_finding_line_and_the_next_prepare_reads_it_back() {
            let rig = Rig::new();
            let (code, printed) = rig.posts(&one_action());
            assert_eq!(code, u8::from(ReviewExit::Open));
            assert!(
                printed.contains("f1 | action | b.txt:1 | b.txt is never read | fix: read it"),
                "{printed}"
            );
            assert!(printed.contains("open round 1 score 4/5"), "{printed}");
            assert!(printed.contains("open 0/1 settled 0"), "{printed}");

            let (code, again) = rig.go(Mode::Prepare);
            assert_eq!(code, u8::from(ReviewExit::NoChange), "{again}");
            assert!(again.contains("f1 | action | b.txt:1"), "{again}");
            assert!(again.contains(COMMENT), "{again}");
        }

        #[test]
        fn a_director_settle_reaches_the_personas_and_the_state_but_not_the_state_as_read() {
            let rig = Rig::new();
            rig.posts(&one_action());
            let mut request = rig.request();
            request["settles"] = json!([{"id": "f1", "reason": "it is read"}]);
            let (code, printed) = rig.go_with(Mode::Prepare, &request, &rig.tools());
            assert_eq!((code, printed.as_str()), (0, "ready\n"));
            let past = rig.past();
            assert_eq!(past.findings[0].earlier.id, "f1");
            assert_eq!(past.findings[0].reason, format!("{SETTLED_BY}: it is read"));
            let state: Value = serde_json::from_str(&rig.file(REVIEW_STATE)).unwrap();
            let read: Value = serde_json::from_str(&rig.file(REVIEW_STATE_READ)).unwrap();
            assert_eq!(state["findings"][0]["status"], "settled");
            assert_eq!(read["findings"][0]["status"], "open");

            rig.finds(&clean());
            let (code, printed) = rig.go_with(Mode::Post, &request, &rig.tools());
            assert_eq!(code, 0, "{printed}");
            assert!(printed.contains("done round 2 score 5/5"), "{printed}");
            assert!(printed.contains("settled 1"), "{printed}");
        }

        #[test]
        fn a_writers_settle_line_is_in_the_state_as_read() {
            let rig = Rig::new();
            rig.posts(&one_action());
            rig.says(901, "tomkaczocha", "settle f1: it is read by hand");
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            let read: Value = serde_json::from_str(&rig.file(REVIEW_STATE_READ)).unwrap();
            assert_eq!(read["findings"][0]["status"], "settled");
            assert_eq!(
                rig.past().findings[0].reason,
                "@tomkaczocha: it is read by hand"
            );
        }

        #[test]
        fn findings_of_the_python_program_keep_their_ids_and_states() {
            let rig = Rig::new();
            let comments: Vec<Value> = serde_json::from_str(include_str!(
                "../review_gate/tests/fixtures/pr-2735-comments.json"
            ))
            .unwrap();
            rig.says(900, "factory-bot", comments[0]["body"].as_str().unwrap());
            assert_eq!(rig.go(Mode::Prepare), (0, "ready\n".to_string()));
            let past = rig.past();
            assert!(!past.findings.is_empty());
            let state: Value = serde_json::from_str(&rig.file(REVIEW_STATE_READ)).unwrap();
            let ids: Vec<&str> = state["findings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|one| one["id"].as_str().unwrap())
                .collect();
            let kept: Vec<&str> = past
                .findings
                .iter()
                .map(|one| one.earlier.id.as_str())
                .collect();
            assert_eq!(ids, kept);
            assert_eq!(state["round"], past.round);

            rig.finds(&clean());
            let (_, printed) = rig.go(Mode::Post);
            assert!(
                printed.contains(&format!("round {} ", past.round + 1)),
                "{printed}"
            );
            rig.keep_posted();
            rig.go(Mode::Prepare);
            let after: Vec<String> = rig
                .past()
                .findings
                .iter()
                .map(|one| one.earlier.id.clone())
                .collect();
            assert_eq!(after, kept);
        }

        #[test]
        fn an_incomplete_review_posts_nothing_and_is_exit_eleven() {
            let rig = Rig::new();
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            rig.ends(u8::from(ReviewExit::Incomplete));
            let (code, printed) = rig.go(Mode::Post);
            assert_eq!(code, 11, "{printed}");
            assert_eq!(rig.f.result_file(), printed);
            assert!(!rig.wrote());
        }

        #[test]
        fn a_head_that_moved_before_the_post_is_stale_and_posts_nothing() {
            let rig = Rig::new();
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            rig.finds(&clean());
            fs::write(rig.gh.join("head"), "a".repeat(40)).unwrap();
            assert_eq!(rig.go(Mode::Post).0, u8::from(ReviewExit::Stale));
            assert!(!rig.wrote());
        }

        #[test]
        fn a_comment_handed_to_a_person_stops_the_prepare() {
            let rig = Rig::new();
            rig.says(
                900,
                "factory-bot",
                &format!(
                    "{}\n{}\n",
                    foundryd::factory::review::POSTED_MARKER,
                    "<!-- review-gate-v2:handed-off -->"
                ),
            );
            assert_eq!(rig.go(Mode::Prepare).0, u8::from(ReviewExit::HandedOff));
        }

        fn too_many_to_fit() -> Reviewed {
            let mut reviewed = one_action();
            for one in 2..=21 {
                let mut held = reviewed.open[0].clone();
                held.id = format!("f{one}");
                held.finding.title = format!("b.txt is never read, {one}");
                held.finding.scenario = "w".repeat(4_000);
                reviewed.open.push(held);
            }
            reviewed
        }

        #[test]
        fn a_first_review_that_does_not_fit_is_handed_to_a_person() {
            let rig = Rig::new();
            let (code, printed) = rig.posts(&too_many_to_fit());
            assert_eq!(code, u8::from(ReviewExit::HandedOff), "{printed}");
            assert_eq!(rig.f.result_file(), printed);
            assert_eq!(rig.go(Mode::Prepare).0, u8::from(ReviewExit::HandedOff));
        }

        #[test]
        fn a_later_review_that_does_not_fit_is_handed_over_and_leaves_the_earlier_comment() {
            let rig = Rig::new();
            rig.posts(&one_action());
            rig.says(901, "tomkaczocha", "settle f1: it is read by hand");
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            fs::remove_file(rig.gh.join("body")).unwrap();
            let mut reviewed = too_many_to_fit();
            reviewed.open.remove(0);
            rig.finds(&reviewed);
            let (code, printed) = rig.go(Mode::Post);
            assert_eq!(code, u8::from(ReviewExit::HandedOff), "{printed}");
            assert_eq!(rig.f.result_file(), printed);
            assert!(!rig.wrote());
        }

        #[test]
        fn github_failing_is_a_state_that_could_not_be_read_or_a_post_that_failed() {
            let rig = Rig::new();
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            rig.finds(&clean());
            let head = rig.gh.join("head");
            fs::remove_file(&head).unwrap();
            assert_eq!(rig.go(Mode::Post).0, u8::from(ReviewExit::PostFailed));
            fs::remove_file(rig.gh.join("comments.json")).unwrap();
            assert_eq!(rig.go(Mode::Prepare).0, u8::from(ReviewExit::StateFailed));
        }

        #[test]
        fn prepare_removes_what_an_earlier_review_found() {
            let rig = Rig::new();
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            rig.finds(&clean());
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            assert!(!rig.f.ws.join(REVIEW_FOUND).exists());
            rig.ends(0);
            assert_eq!(rig.go(Mode::Post).0, u8::from(ReviewExit::ReviewFailed));
            assert!(!rig.wrote());
        }

        #[test]
        fn the_program_never_runs_the_personas_itself() {
            let rig = Rig::new();
            for mode in [Mode::Whole, Mode::Review] {
                let (code, _) = rig.go(mode);
                assert_eq!(code, u8::from(ReviewExit::NotStarted));
            }
            assert!(rig.f.calls().is_empty());
        }

        #[test]
        fn a_spent_limit_calls_github_no_more() {
            let rig = Rig::new();
            let tools = Tools {
                limit: Duration::ZERO,
                ..rig.tools()
            };
            let (code, _) = rig.go_with(Mode::Prepare, &rig.request(), &tools);
            assert_eq!(code, u8::from(ReviewExit::TimedOut));
            assert!(!rig.gh.join("calls").exists());
        }

        struct Spent {
            done: PathBuf,
            after: usize,
        }

        impl Clock for Spent {
            fn now(&self) -> Duration {
                let now = clock::SystemClock.now();
                if lines(&self.done) < self.after {
                    return now;
                }
                now + Duration::from_hours(24)
            }
        }

        fn lines(path: &Path) -> usize {
            fs::read_to_string(path).map_or(0, |text| text.lines().count())
        }

        #[test]
        fn a_limit_that_passes_between_two_calls_ends_the_step_there() {
            let rig = Rig::new();
            let calls = || lines(&rig.gh.join("calls"));
            let spent_after = |more: usize| {
                let done = rig.gh.join("done");
                Tools {
                    clock: Arc::new(Spent {
                        after: lines(&done) + more,
                        done,
                    }),
                    ..rig.tools()
                }
            };
            let (code, _) = rig.go_with(Mode::Prepare, &rig.request(), &spent_after(1));
            assert_eq!(code, u8::from(ReviewExit::TimedOut));
            assert_eq!(calls(), 1);

            assert_eq!(rig.go(Mode::Prepare).0, 0);
            rig.finds(&one_action());
            let before = calls();
            let (code, _) = rig.go(Mode::Post);
            assert_eq!(code, u8::from(ReviewExit::Open));
            let whole = calls() - before;
            assert!(whole > 3, "{whole}");
            for made in 1..whole {
                rig.finds(&one_action());
                let before = calls();
                let (code, _) = rig.go_with(Mode::Post, &rig.request(), &spent_after(made));
                assert_eq!(code, u8::from(ReviewExit::TimedOut), "after {made}");
                assert_eq!(calls() - before, made);
            }
        }

        #[test]
        fn a_stored_value_a_finding_quotes_is_hidden_from_the_comment_and_the_result() {
            let rig = Rig::new();
            let mut reviewed = one_action();
            reviewed.open[0].finding.title = "b.txt holds plain-stored-value".to_string();
            assert_eq!(rig.go(Mode::Prepare).0, 0);
            rig.finds(&reviewed);
            let tools = Tools {
                built_in: Some(Arc::new(OnGitHub::new(
                    rig.gh.join("gh"),
                    Arc::new(|text: &str| text.replace("plain-stored-value", "[gone]")),
                ))),
                ..rig.tools()
            };
            let (code, printed) = rig.go_with(Mode::Post, &rig.request(), &tools);
            assert_eq!(code, u8::from(ReviewExit::Open));
            let body = fs::read_to_string(rig.gh.join("body")).unwrap();
            assert!(body.contains("b.txt holds [gone]"), "{body}");
            let state = foundryd::review_gate::state::read(&body).unwrap();
            assert_eq!(
                state.findings[0].earlier.finding.title,
                "b.txt holds [gone]"
            );
            for text in [body, rig.f.result_file(), printed] {
                assert!(!text.contains("plain-stored-value"), "{text}");
            }
        }

        #[test]
        fn the_token_is_in_no_file_and_no_comment() {
            let rig = Rig::new();
            let mut reviewed = one_action();
            reviewed.open[0].finding.title = format!("it prints {TOKEN}");
            let (_, printed) = rig.posts(&reviewed);
            assert!(!printed.contains(TOKEN), "{printed}");
            assert!(
                !fs::read_to_string(rig.gh.join("body"))
                    .unwrap()
                    .contains(TOKEN)
            );
            fs::remove_file(rig.f.ws.join(REVIEW_FOUND)).unwrap();
            for file in fs::read_dir(rig.f.ws.join(".factory")).unwrap() {
                let path = file.unwrap().path();
                if path.is_file() {
                    let text = fs::read(&path).unwrap();
                    assert!(
                        !String::from_utf8_lossy(&text).contains(TOKEN),
                        "{}",
                        path.display()
                    );
                }
            }
        }
    }

    mod review_round {
        use super::*;

        #[test]
        fn a_done_round_runs_each_program_once_and_writes_what_it_prints() {
            let f = fixture();
            f.done();
            let (code, printed) = f.run();
            assert_eq!(code, 0);
            let expected = format!(
                "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                head = f.head
            );
            assert_eq!(printed, expected);
            assert_eq!(f.result_file(), expected);
            let state = f.state_file();
            let out = ".factory/review-out".to_string();
            let calls = f.calls();
            let expected_calls: Vec<Vec<String>> = vec![
                vec![
                    "-P",
                    "-m",
                    "review_gate",
                    "pr-state",
                    "--repo",
                    "o/r",
                    "--pr",
                    "7",
                    "--poster",
                    "factory-bot",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                vec![
                    "-P",
                    "-m",
                    "review_gate",
                    "review",
                    "--format",
                    "plain",
                    "--base",
                    "origin/main",
                    "--head",
                    "review/954-1-2",
                    "--pr",
                    "7",
                    "--state-file",
                    &state,
                    "--out",
                    &out,
                    "--title=feat: a change",
                    "--body=the body",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                vec![
                    "-P",
                    "-m",
                    "review_gate",
                    "pr-state",
                    "--repo",
                    "o/r",
                    "--pr",
                    "7",
                    "--poster",
                    "factory-bot",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                vec![
                    "-P",
                    "-m",
                    "review_gate",
                    "post",
                    "--repo",
                    "o/r",
                    "--pr",
                    "7",
                    "--poster",
                    "factory-bot",
                    "--out",
                    &out,
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
            ];
            assert_eq!(calls, expected_calls);
            for n in 0..calls.len() {
                assert_eq!(
                    f.call_file(n, "pythonpath").as_deref(),
                    f.checkout.to_str(),
                    "call {n}"
                );
            }
            assert_eq!(
                git(&f.ws, &["rev-parse", "refs/heads/review/954-1-2"]),
                f.head
            );
        }

        #[test]
        fn the_real_programs_are_python3_and_git_and_a_round_stops_after_fifty_minutes() {
            let tools = Tools::system();
            assert_eq!(tools.python, PathBuf::from("python3"));
            assert_eq!(tools.git, PathBuf::from("git"));
            assert_eq!(tools.limit, Duration::from_secs(50 * 60));
        }

        #[test]
        fn a_round_past_its_limit_is_stopped_and_says_so() {
            let f = fixture();
            f.done();
            f.canned("review.sleep", "30");
            let mut tools = f.tools();
            tools.limit = POST_TIME + REREAD_TIME + Duration::from_secs(2);
            let started = std::time::Instant::now();
            let (code, printed) = f.run_with(f.request(), &tools);
            assert!(started.elapsed() < Duration::from_secs(20));
            assert_eq!(code, u8::from(ReviewExit::TimedOut));
            assert_eq!(
                printed,
                format!(
                    "commit: {}\nexit: {}\nreview-gate-state: none\n",
                    f.head,
                    u8::from(ReviewExit::TimedOut)
                )
            );
            assert_eq!(f.result_file(), printed);
            assert!(!f.calls().iter().any(|call| sub(call) == "post"));
        }

        #[test]
        fn the_rounds_own_token_is_hidden_in_what_it_prints_and_writes() {
            let f = fixture();
            let token = "ghs_PLANTEDREVIEWTOKEN0001";
            f.verdict(json!({
                "status": "open",
                "round": 2,
                "score": 3,
                "head": f.head,
                "counts": {"blocker": 1, "action": 0},
                "findings": [
                    {"id": "F1", "severity": "blocker", "status": "open", "title": format!("leaks {token}"), "fix": format!("rotate {token}"), "sites": ["src/a.rs:1"]},
                ],
            }));
            f.canned("post.out", &format!("{URL}\n"));
            let tools = Tools {
                token: Some(token.to_string()),
                ..f.tools()
            };
            let (code, printed) = f.run_with(f.request(), &tools);
            assert_eq!(code, 10);
            assert!(!printed.contains(token), "{printed}");
            assert!(!f.result_file().contains(token));
            assert!(
                printed.contains(
                    "finding: F1 | blocker | src/a.rs:1 | leaks [hidden] | fix: rotate [hidden]\n"
                ),
                "{printed}"
            );
        }

        #[test]
        fn open_findings_exit_ten_with_one_line_each_for_blockers_and_actions_only() {
            let f = fixture();
            f.verdict(json!({
                "status": "open",
                "round": 3,
                "score": 3,
                "head": f.head,
                "counts": {"blocker": 1, "action": 2, "nit": 1},
                "findings": [
                    {"id": "F1", "severity": "blocker", "status": "open", "title": "two\nlines", "fix": "do\nthis", "sites": [{"file": "src/a.rs", "line": 12}, {"file": "src/b.rs", "line": 1}]},
                    {"id": "F2", "severity": "action", "status": "open", "title": "no site", "fix": "add one", "sites": []},
                    {"id": "F3", "severity": "nit", "status": "open", "title": "a nit", "fix": "x", "sites": ["src/c.rs:3"]},
                    {"id": "F4", "severity": "blocker", "status": "fixed", "title": "fixed", "fix": "x", "sites": ["src/d.rs:4"]},
                    {"id": "F5", "severity": "action", "status": "open", "title": "string site", "fix": "y", "sites": ["src/e.rs:5"]},
                ],
            }));
            f.canned("post.out", &format!("{URL}\n"));
            let (code, printed) = f.run();
            assert_eq!(code, 10);
            assert_eq!(
                printed,
                format!(
                    concat!(
                        "commit: {head}\n",
                        "exit: 10\n",
                        "review-gate-state: none\n",
                        "finding: F1 | blocker | src/a.rs:12 | two lines | fix: do this\n",
                        "finding: F2 | action | - | no site | fix: add one\n",
                        "finding: F5 | action | src/e.rs:5 | string site | fix: y\n",
                        "last: review-gate: open round 3 score 3/5 head {head} open 1/2 settled 0 comment {url}\n",
                    ),
                    head = f.head,
                    url = URL
                )
            );
            assert_eq!(f.result_file(), printed);
        }

        #[test]
        fn a_title_and_a_body_reach_review_as_text_and_nothing_runs_them() {
            let f = fixture();
            f.done();
            let mut request = f.request();
            request["title"] = json!("$(touch x)");
            request["body"] = json!("-rf `touch y`; touch z\n\n## Issue #954\n\n- [ ] item");
            let (code, _) = f.run_with(request, &f.tools());
            assert_eq!(code, 0);
            let review = f
                .calls()
                .into_iter()
                .find(|call| sub(call) == "review")
                .unwrap();
            assert!(review.contains(&"--title=$(touch x)".to_string()));
            assert!(review.contains(
                &"--body=-rf `touch y`; touch z\n\n## Issue #954\n\n- [ ] item".to_string()
            ));
            for name in ["x", "y", "z"] {
                assert!(!f.ws.join(name).exists(), "{name}");
                assert!(!f.stub.join(name).exists(), "{name}");
            }
        }

        #[test]
        fn the_state_file_is_passed_every_round_and_is_empty_on_the_first() {
            let f = fixture();
            f.done();
            let (code, _) = f.run();
            assert_eq!(code, 0);
            let review = f
                .calls()
                .iter()
                .position(|call| sub(call) == "review")
                .unwrap();
            assert_eq!(f.call_file(review, "state").as_deref(), Some(""));
            assert!(f.call_file(review, "state-exists").is_some());
            assert_eq!(fs::read(f.state_file()).unwrap(), b"");

            let g = fixture();
            g.done();
            let state = json!({"round": 1, "head": "0".repeat(40), "findings": []}).to_string();
            g.canned("pr-state.out", &state);
            let (code, printed) = g.run();
            assert_eq!(code, 0);
            let calls = g.calls();
            let review = calls.iter().position(|call| sub(call) == "review").unwrap();
            assert!(calls[review].contains(&g.state_file()));
            assert_eq!(g.call_file(review, "state"), Some(state));
            assert!(printed.contains(&format!(
                "\nreview-gate-state: round 1 head {} settled 0\n",
                "0".repeat(40)
            )));
        }

        #[test]
        fn a_changed_review_file_exits_thirteen_before_pr_state() {
            let added = fixture_with(&[], |ws| fs::write(ws.join(".review.md"), "x\n").unwrap());
            let renamed = fixture_with(&[(".review.md", "rules\n")], |ws| {
                git(ws, &["mv", ".review.md", "docs.md"]);
            });
            let renamed_in = fixture_with(&[("rules.md", "rules\n")], |ws| {
                git(ws, &["mv", "rules.md", ".review.md"]);
            });
            for f in [added, renamed, renamed_in] {
                f.done();
                let (code, printed) = f.run();
                assert_eq!(code, 13);
                assert_eq!(printed, format!("commit: {}\nexit: 13\n", f.head));
                assert_eq!(f.result_file(), printed);
                assert!(f.calls().is_empty());
            }
        }

        #[test]
        fn a_base_sha_with_no_clean_worktree_exits_two_and_runs_nothing() {
            let f = fixture();
            let base = git(&f.ws, &["rev-parse", &format!("{}^", f.head)]);
            f.done();
            let mut request = f.request();
            request["base_sha"] = json!(base);
            let (code, printed) = f.run_with(request, &f.tools());
            assert_eq!(code, u8::from(ReviewExit::NotStarted));
            assert_eq!(printed, "");
            assert!(f.calls().is_empty(), "{:?}", f.calls());
            assert!(!f.ws.join(".factory/review-result.txt").exists());
        }

        #[test]
        fn a_base_sha_that_is_not_a_commit_id_or_not_in_the_clone_runs_nothing() {
            for base in ["main", "0123456789abcdef0123456789abcdef01234567"] {
                let f = fixture();
                f.done();
                let mut request = f.request();
                request["base_sha"] = json!(base);
                let (code, _) = f.run_with(request, &f.tools());
                assert_ne!(code, 0, "{base}");
                assert!(f.calls().is_empty(), "{base}");
            }
        }

        #[test]
        fn the_request_takes_a_head_and_base_sha_by_the_one_commit_id_rule() {
            let f = fixture();
            let upper = f.head.to_ascii_uppercase();
            let long = "a".repeat(64);
            for field in ["head", "base_sha"] {
                for (value, ok) in [(upper.as_str(), false), (long.as_str(), true)] {
                    let mut request = f.request();
                    request[field] = json!(value);
                    let path = f.ws.join("check.json");
                    fs::write(&path, request.to_string()).unwrap();
                    assert_eq!(read_request(&f.ws, &path).is_ok(), ok, "{field} {value}");
                    assert_eq!(foundryd::workspaces::is_commit_id(value), ok, "{value}");
                }
            }
        }

        #[test]
        fn pr_state_exit_three_exits_twelve_with_no_state_line() {
            let f = fixture();
            f.done();
            f.canned("pr-state.code", "3");
            let (code, printed) = f.run();
            assert_eq!(code, 12);
            assert_eq!(printed, format!("commit: {}\nexit: 12\n", f.head));
            assert_eq!(f.calls().len(), 1);
        }

        #[test]
        fn an_open_finding_on_the_gated_head_exits_fourteen_read_from_findings_not_counts() {
            for severity in ["blocker", "action"] {
                let f = fixture();
                f.done();
                f.canned(
                    "pr-state.out",
                    &json!({
                        "round": 2,
                        "head": f.head,
                        "counts": {"blocker": 0, "action": 0},
                        "findings": [
                            {"id": "F1", "severity": "nit", "status": "open"},
                            {"id": "F2", "severity": severity, "status": "open"},
                        ],
                    })
                    .to_string(),
                );
                let (code, printed) = f.run();
                assert_eq!(code, 14);
                assert_eq!(
                    printed,
                    format!(
                        "commit: {head}\nexit: 14\nreview-gate-state: round 2 head {head} settled 0\n",
                        head = f.head
                    )
                );
                assert_eq!(f.calls().len(), 1);
            }
        }

        #[test]
        fn every_open_finding_settled_on_the_gated_head_runs_review() {
            let f = fixture();
            f.done();
            f.canned(
                "pr-state.out",
                &json!({
                    "round": 2,
                    "head": f.head,
                    "counts": {"blocker": 1, "action": 1},
                    "findings": [
                        {"id": "F1", "severity": "blocker", "status": "settled"},
                        {"id": "F2", "severity": "action", "status": "settled"},
                        {"id": "F3", "severity": "nit", "status": "open"},
                        {"id": "F4", "severity": "blocker", "status": "fixed"},
                    ],
                })
                .to_string(),
            );
            let (code, printed) = f.run();
            assert_eq!(code, 0);
            let subs: Vec<String> = f.calls().iter().map(|c| sub(c).to_string()).collect();
            assert_eq!(subs, ["pr-state", "review", "pr-state", "post"]);
            assert!(
                printed.contains(&format!(
                    "\nreview-gate-state: round 2 head {} settled 2\n",
                    f.head
                )),
                "{printed}"
            );
        }

        #[test]
        fn an_incomplete_review_exits_eleven_and_posts_nothing() {
            let f = fixture();
            f.done();
            f.verdict(json!({
                "status": "incomplete",
                "round": 1,
                "score": 0,
                "head": f.head,
                "counts": {"blocker": 0, "action": 0},
                "findings": [],
            }));
            let (code, printed) = f.run();
            assert_eq!(code, 11);
            assert_eq!(
                printed,
                format!("commit: {}\nexit: 11\nreview-gate-state: none\n", f.head)
            );
            let subs: Vec<String> = f.calls().iter().map(|c| sub(c).to_string()).collect();
            assert_eq!(subs, ["pr-state", "review", "pr-state"]);
        }

        #[test]
        fn post_saying_stale_or_superseded_exits_fifteen() {
            for (said, code) in [("stale", "0"), ("superseded", "1"), ("Stale,", "0")] {
                let f = fixture();
                f.done();
                f.canned("post.out", &format!("{said} the head moved\n"));
                f.canned("post.code", code);
                let (exit, printed) = f.run();
                assert_eq!(exit, 15, "{said}");
                assert_eq!(
                    printed,
                    format!("commit: {}\nexit: 15\nreview-gate-state: none\n", f.head)
                );
            }
        }

        #[test]
        fn stale_anywhere_but_after_the_comment_url_is_not_a_moved_head() {
            for (out, err) in [
                (format!("{URL}\nthreads: f1 stale doc, 0 skipped\n"), ""),
                (format!("{URL}\n"), "post: thread for f2 failed: stale\n"),
                (format!("{URL} +superseded-label\n"), ""),
            ] {
                let f = fixture();
                f.done();
                f.canned("post.out", &out);
                f.canned("post.err", err);
                let (exit, printed) = f.run();
                assert_eq!(exit, 0, "{out:?} {err:?}");
                assert!(printed.ends_with(&format!(" comment {URL}\n")), "{printed}");
            }
        }

        #[test]
        fn a_stale_post_that_names_its_comment_keeps_the_findings_and_the_last_line() {
            let said = "stale, labels unchanged";
            let f = fixture();
            f.verdict(json!({
                "status": "open",
                "round": 2,
                "score": 3,
                "head": f.head,
                "counts": {"blocker": 0, "action": 1},
                "findings": [{
                    "id": "f1",
                    "severity": "action",
                    "status": "open",
                    "title": "a title",
                    "fix": "a fix",
                    "sites": ["src/a.rs:3"],
                }],
            }));
            f.canned("post.out", &format!("{URL} {said}\n"));
            let (exit, printed) = f.run();
            assert_eq!(exit, 15, "{said}");
            let expected = format!(
                "commit: {head}\nexit: 15\nreview-gate-state: none\nfinding: f1 | action | src/a.rs:3 | a title | fix: a fix\nlast: review-gate: open round 2 score 3/5 head {head} open 0/1 settled 0 comment {URL}\n",
                head = f.head
            );
            assert_eq!(printed, expected, "{said}");
            assert_eq!(f.result_file(), expected, "{said}");
        }

        #[test]
        fn a_superseded_post_that_wrote_nothing_exits_fifteen_with_no_findings_or_last_line() {
            for said in [
                "stale, a newer round is already posted; nothing changed",
                "superseded",
            ] {
                let f = fixture();
                f.verdict(json!({
                    "status": "done",
                    "round": 2,
                    "score": 5,
                    "head": f.head,
                    "counts": {"blocker": 0, "action": 0},
                    "findings": [],
                }));
                f.canned("post.out", &format!("{URL} {said}\n"));
                let (exit, printed) = f.run();
                assert_eq!(exit, 15, "{said}");
                let expected = format!("commit: {}\nexit: 15\nreview-gate-state: none\n", f.head);
                assert_eq!(printed, expected, "{said}");
                assert_eq!(f.result_file(), expected, "{said}");
            }
        }

        #[test]
        fn a_comment_url_that_holds_the_word_stale_is_not_stale() {
            let f = fixture();
            f.done();
            let url = "https://github.com/o/stale/pull/7#issuecomment-1";
            f.canned("post.out", &format!("{url}\n"));
            let (code, printed) = f.run();
            assert_eq!(code, 0);
            assert!(printed.ends_with(&format!(" comment {url}\n")));
        }

        #[test]
        fn the_result_is_written_after_every_program_has_exited() {
            struct AfterPost(PathBuf, Vec<u8>);
            impl Write for AfterPost {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    assert!(self.0.exists(), "printed before post exited");
                    self.1.extend_from_slice(buf);
                    Ok(buf.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let f = fixture();
            f.done();
            let marker = f.stub.join("post-exited");
            f.canned("post.sleep", "1");
            f.canned("post.touch", marker.to_str().unwrap());
            let path = f.ws.join("request.json");
            fs::write(&path, f.request().to_string()).unwrap();
            let mut out = AfterPost(marker, Vec::new());
            assert_eq!(run(&path, &f.ws, &f.tools(), &mut out), 0);
            assert_eq!(String::from_utf8(out.1).unwrap(), f.result_file());
        }

        #[test]
        fn a_result_left_by_an_earlier_round_is_gone_before_the_first_program_runs() {
            let f = fixture();
            f.done();
            fs::create_dir_all(f.ws.join(".factory")).unwrap();
            fs::write(f.ws.join(".factory/review-result.txt"), "commit: old\n").unwrap();
            let (code, _) = f.run();
            assert_eq!(code, 0);
            assert!(f.call_file(0, "result-present").is_none());
        }

        #[test]
        fn a_request_that_does_not_parse_exits_two_and_writes_no_result() {
            let f = fixture();
            let with = |key: &str, value: serde_json::Value| {
                let mut r = f.request();
                r[key] = value;
                r
            };
            for request in [
                json!({"repo": "o/r"}),
                with("head", json!("HEAD")),
                with("repo", json!("--help")),
                with("repo", json!("")),
                with("base", json!("a b")),
                with("login", json!("-x")),
                with("checkout", json!("checkout")),
                with("checkout", json!("/a:/b")),
                with("out", json!("../out")),
                with("out", json!("/tmp/out")),
                with("out", json!("")),
                with("title", json!("a\u{0}b")),
                with("body", json!("a\u{0}b")),
                with(
                    "title",
                    json!("x".repeat(ARGUMENT_LIMIT - "--title=".len() + 1)),
                ),
                with(
                    "body",
                    json!("x".repeat(ARGUMENT_LIMIT - "--body=".len() + 1)),
                ),
                with("out", json!("review-out")),
                with("out", json!(".factory")),
            ] {
                fs::create_dir_all(f.ws.join(".factory")).unwrap();
                fs::write(f.ws.join(".factory/review-result.txt"), "commit: old\n").unwrap();
                let (code, printed) = f.run_with(request, &f.tools());
                assert_eq!(code, u8::from(ReviewExit::NotStarted));
                assert_eq!(printed, "");
                assert!(!f.ws.join(".factory/review-result.txt").exists());
                assert!(f.calls().is_empty());
            }
        }

        #[test]
        fn a_round_in_a_child_process() {
            if std::env::var_os(CHILD_RUN).is_none() {
                return;
            }
            let mut tools = Tools::system();
            if let Some(ms) = std::env::var(CHILD_LIMIT)
                .ok()
                .and_then(|ms| ms.parse().ok())
            {
                tools.limit = Duration::from_millis(ms);
            }
            std::process::exit(i32::from(round_here(
                Mode::Whole,
                Path::new("request.json"),
                None,
                &tools,
            )));
        }

        #[test]
        fn git_runs_with_no_token_no_hook_and_the_hardened_config_and_the_cli_with_hooks_off() {
            let f = fixture();
            f.done();
            f.canned("record-gitenv", "");
            let real = real_git();
            let log = f.stub.join("git.log");
            let wrapper = f.stub.join("bin").join("git");
            fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s|%s|%s\\n' \"${{GITHUB_TOKEN-unset}}\" \"${{GH_TOKEN-unset}}\" \"${{GIT_NO_REPLACE_OBJECTS-unset}}\" \"${{GIT_GRAFT_FILE-unset}}\" \"$*\" >> '{}'\nexec '{real}' \"$@\"\n",
                    log.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
            let ran = f.stub.join("hook.ran");
            let hooks = common_dir(&f).join("hooks");
            fs::create_dir_all(&hooks).unwrap();
            let hook = hooks.join("reference-transaction");
            fs::write(
                &hook,
                format!(
                    "#!/bin/sh\nprintf '%s' \"$GITHUB_TOKEN\" >> '{}'\n",
                    ran.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
            let status = f.child(Some("token-from-the-caller"), None).wait().unwrap();
            assert_eq!(status.code(), Some(0));
            assert!(!ran.exists(), "{:?}", fs::read_to_string(&ran));
            let calls = fs::read_to_string(&log).unwrap();
            assert!(
                calls.lines().any(|line| line.contains(" branch --force ")),
                "{calls}"
            );
            for line in calls
                .lines()
                .filter(|line| !line.ends_with("|remote get-url origin"))
            {
                assert!(
                    line.starts_with("unset|unset|1|/dev/null/grafts|"),
                    "{line}"
                );
                assert!(line.contains("-c core.hooksPath=/dev/null"), "{line}");
                assert!(line.contains("-c core.fsmonitor=false"), "{line}");
            }
            for n in 0..3 {
                let text = f.call_file(n, "gitenv").unwrap();
                let env: std::collections::BTreeMap<&str, &str> = text
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .collect();
                for (key, value) in [
                    ("GIT_NO_REPLACE_OBJECTS", "1"),
                    ("GIT_GRAFT_FILE", "/dev/null/grafts"),
                    ("GIT_CONFIG_NOSYSTEM", "1"),
                    ("GIT_CONFIG_GLOBAL", "/dev/null"),
                ] {
                    assert_eq!(env.get(key).copied(), Some(value), "{key}: {text}");
                }
                let count: usize = env["GIT_CONFIG_COUNT"].parse().unwrap();
                let config: Vec<(&str, &str)> = (0..count)
                    .map(|i| {
                        (
                            env[format!("GIT_CONFIG_KEY_{i}").as_str()],
                            env.get(format!("GIT_CONFIG_VALUE_{i}").as_str())
                                .copied()
                                .unwrap_or(""),
                        )
                    })
                    .collect();
                for want in [("core.hooksPath", "/dev/null"), ("core.fsmonitor", "false")] {
                    assert!(config.contains(&want), "{want:?}: {text}");
                }
            }
        }

        fn the_round_in_the_clone_sees_the_true_diff(tamper: impl Fn(&Fixture)) {
            let f = fixture();
            let truth = git(
                &f.ws,
                &["diff", &format!("refs/remotes/origin/main...{}", f.head)],
            );
            assert!(truth.contains("+b"), "{truth}");
            tamper(&f);
            f.done();
            f.canned("review.diff", "");
            let (code, _) = f.run();
            assert_eq!(code, 0);
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            assert_eq!(f.call_file(1, "diff").unwrap().trim(), truth);

            let g = fixture_with(&[], |ws| fs::write(ws.join(REVIEW_FILE), "x\n").unwrap());
            tamper(&g);
            g.done();
            let (code, _) = g.run();
            assert_eq!(code, u8::from(ReviewExit::FileChanged));
            assert!(g.calls().is_empty(), "{:?}", g.calls());
        }

        #[test]
        fn a_replace_ref_in_the_clone_is_ignored_and_the_round_runs_on_the_true_diff() {
            the_round_in_the_clone_sees_the_true_diff(|f| {
                let base = git(&f.ws, &["rev-parse", "refs/remotes/origin/main"]);
                let tree = format!("{}^{{tree}}", f.head);
                let same = git(&f.ws, &["commit-tree", &tree, "-m", "base"]);
                git(&f.ws, &["replace", &base, &same]);
            });
        }

        #[test]
        fn a_grafts_file_in_the_clone_is_ignored_and_the_round_runs_on_the_true_diff() {
            the_round_in_the_clone_sees_the_true_diff(|f| {
                let info = common_dir(f).join("info");
                fs::create_dir_all(&info).unwrap();
                fs::write(info.join("grafts"), format!("{}\n", f.head)).unwrap();
            });
        }

        #[test]
        fn every_program_runs_with_the_environment_the_caller_passed() {
            let f = fixture();
            f.done();
            let status = f.child(Some("token-from-the-caller"), None).wait().unwrap();
            assert_eq!(status.code(), Some(0));
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            for n in 0..4 {
                assert_eq!(
                    f.call_file(n, "token").as_deref(),
                    Some("token-from-the-caller")
                );
            }
            let g = fixture();
            g.done();
            let status = g.child(None, None).wait().unwrap();
            assert_eq!(status.code(), Some(0));
            for n in 0..4 {
                assert_eq!(g.call_file(n, "token").as_deref(), Some("unset"));
            }
        }

        fn review_pid(f: &Fixture) -> String {
            let pid_file = f.stub.join("calls").join("1.pid");
            wait_for("review to start", || {
                pid_file.exists() && !fs::read_to_string(&pid_file).unwrap().trim().is_empty()
            });
            let pid = fs::read_to_string(&pid_file).unwrap().trim().to_string();
            std::thread::sleep(Duration::from_millis(300));
            pid
        }

        #[test]
        fn a_round_killed_by_any_signal_takes_its_running_program_down_with_it() {
            use std::os::unix::process::ExitStatusExt as _;
            for signal in [
                Signal::SIGTERM,
                Signal::SIGINT,
                Signal::SIGHUP,
                Signal::SIGKILL,
            ] {
                let f = fixture();
                f.done();
                f.canned("review.sleep", "60");
                let mut child = f.child(None, None);
                let pid = review_pid(&f);
                assert!(!gone(&pid), "{signal}");
                nix::sys::signal::kill(Pid::from_raw(i32::try_from(child.id()).unwrap()), signal)
                    .unwrap();
                let status = child.wait().unwrap();
                assert_eq!(status.signal(), Some(signal as i32));
                wait_for("review to be stopped", || gone(&pid));
                assert!(!f.subs().contains(&"post".to_string()), "{signal}");
            }
        }

        #[test]
        fn killing_the_rounds_group_takes_its_running_program_down_with_it() {
            let f = fixture();
            f.done();
            f.canned("review.sleep", "60");
            let mut child = f.child(None, None);
            let pid = review_pid(&f);
            killpg(
                Pid::from_raw(i32::try_from(child.id()).unwrap()),
                Signal::SIGKILL,
            )
            .unwrap();
            let status = child.wait().unwrap();
            assert!(!status.success());
            wait_for("review to be stopped", || gone(&pid));
        }

        #[test]
        fn a_program_past_the_limit_is_stopped_with_what_it_started() {
            let f = fixture();
            f.done();
            f.canned("review.sleep", "60");
            f.canned("review.orphan", "");
            let mut child = f.child(None, Some(POST_TIME + REREAD_TIME + Duration::from_secs(2)));
            let pid = review_pid(&f);
            let orphan_file = f.stub.join("calls").join("1.orphan");
            wait_for("the orphan to start", || {
                orphan_file.exists() && !fs::read_to_string(&orphan_file).unwrap().trim().is_empty()
            });
            let orphan = fs::read_to_string(&orphan_file).unwrap().trim().to_string();
            let status = child.wait().unwrap();
            assert_eq!(
                status.code(),
                Some(i32::from(u8::from(ReviewExit::TimedOut)))
            );
            wait_for("review to be stopped", || gone(&pid));
            wait_for("what review started to be stopped", || gone(&orphan));
        }

        #[test]
        fn what_a_program_leaves_running_is_stopped_when_it_exits() {
            for kind in ["orphan", "quiet"] {
                let f = fixture();
                f.done();
                f.canned(&format!("post.{kind}"), "");
                let started = std::time::Instant::now();
                let (code, printed) = f.run();
                assert_eq!(code, 0, "{kind}");
                assert!(
                    printed.ends_with(&format!(" comment {URL}\n")),
                    "{kind}: {printed}"
                );
                assert!(started.elapsed() < Duration::from_secs(30), "{kind}");
                let left = f.call_file(3, kind).unwrap();
                wait_for("what post left running to be stopped", || gone(left.trim()));
            }
        }

        #[test]
        fn the_limit_counts_the_whole_round_not_each_program() {
            let f = fixture();
            f.done();
            f.canned("review.sleep", "0.3");
            let tools = f.jumping(
                POST_TIME + REREAD_TIME + Duration::from_secs(8),
                &[(0, Duration::from_secs(4)), (1, Duration::from_secs(5))],
            );
            let (code, printed) = f.run_with(f.request(), &tools);
            assert_eq!(code, u8::from(ReviewExit::TimedOut));
            assert_eq!(
                printed,
                format!(
                    "commit: {}\nexit: {}\nreview-gate-state: none\n",
                    f.head,
                    u8::from(ReviewExit::TimedOut)
                )
            );
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
        }

        #[test]
        fn a_state_on_another_head_with_open_findings_runs_review() {
            let f = fixture();
            f.done();
            let other = "0".repeat(40);
            f.canned(
                "pr-state.out",
                &json!({
                    "round": 4,
                    "head": other,
                    "findings": [{"id": "F1", "severity": "blocker", "status": "open"}],
                })
                .to_string(),
            );
            let (code, printed) = f.run();
            assert_eq!(code, 0);
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            assert!(printed.contains(&format!(
                "\nreview-gate-state: round 4 head {other} settled 0\n"
            )));
        }

        #[test]
        fn a_first_round_empties_a_state_file_an_earlier_round_left() {
            let f = fixture();
            f.done();
            fs::create_dir_all(f.ws.join(".factory")).unwrap();
            fs::write(f.state_file(), "{\"round\": 9}").unwrap();
            let (code, _) = f.run();
            assert_eq!(code, 0);
            assert_eq!(fs::read(f.state_file()).unwrap(), b"");
            assert_eq!(f.call_file(1, "state").as_deref(), Some(""));
        }

        #[test]
        fn a_review_branch_left_by_an_earlier_round_is_replaced() {
            let f = fixture();
            f.done();
            git(
                &f.ws,
                &["branch", "review/954-1-2", "refs/remotes/origin/main"],
            );
            let (code, _) = f.run();
            assert_eq!(code, 0);
            assert_eq!(
                git(&f.ws, &["rev-parse", "refs/heads/review/954-1-2"]),
                f.head
            );
        }

        #[test]
        fn open_counts_come_from_the_findings_when_the_verdict_has_none() {
            let f = fixture();
            f.verdict(json!({
                "status": "open",
                "round": 2,
                "score": 4,
                "head": f.head,
                "findings": [
                    {"id": "F1", "severity": "blocker", "status": "open", "title": "a", "fix": "b"},
                    {"id": "F2", "severity": "action", "status": "open", "title": "c", "fix": "d"},
                    {"id": "F3", "severity": "action", "status": "open", "title": "e", "fix": "f"},
                    {"id": "F4", "severity": "nit", "status": "open", "title": "g", "fix": "h"},
                ],
            }));
            f.canned("post.out", &format!("{URL}\n"));
            let (code, printed) = f.run();
            assert_eq!(code, 10);
            assert!(printed.ends_with(&format!(
                "last: review-gate: open round 2 score 4/5 head {} open 1/2 settled 0 comment {URL}\n",
                f.head
            )));
        }

        #[test]
        fn the_last_line_names_the_settled_count_from_the_verdict_counts_or_its_findings() {
            for (counts, settled) in [
                (json!({"blocker": 1, "action": 0, "settled": 4}), 4),
                (json!({"blocker": 1, "action": 0}), 2),
            ] {
                let f = fixture();
                f.verdict(json!({
                    "status": "open",
                    "round": 2,
                    "score": 3,
                    "head": f.head,
                    "counts": counts,
                    "findings": [
                        {"id": "F1", "severity": "blocker", "status": "open", "title": "a", "fix": "b"},
                        {"id": "F2", "severity": "action", "status": "settled", "title": "c", "fix": "d"},
                        {"id": "F3", "severity": "nit", "status": "settled", "title": "e", "fix": "f"},
                    ],
                }));
                f.canned("post.out", &format!("{URL}\n"));
                let (code, printed) = f.run();
                assert_eq!(code, 10);
                assert!(
                    printed.ends_with(&format!(
                        "last: review-gate: open round 2 score 3/5 head {} open 1/0 settled {settled} comment {URL}\n",
                        f.head
                    )),
                    "{printed}"
                );
            }
        }

        #[test]
        fn open_counts_come_from_the_verdict_counts_when_it_has_them() {
            let f = fixture();
            f.verdict(json!({
                "status": "open",
                "round": 2,
                "score": 3,
                "head": f.head,
                "counts": {"blocker": 2, "action": 3},
                "findings": [
                    {"id": "F1", "severity": "blocker", "status": "open", "title": "a", "fix": "b"},
                ],
            }));
            f.canned("post.out", &format!("{URL}\n"));
            let (code, printed) = f.run();
            assert_eq!(code, 10);
            assert!(printed.ends_with(&format!(
                "last: review-gate: open round 2 score 3/5 head {} open 2/3 settled 0 comment {URL}\n",
                f.head
            )));
        }

        #[test]
        fn a_post_whose_first_word_is_not_a_url_fails() {
            for out in ["warning: rate limited\n", "posted\n"] {
                let f = fixture();
                f.done();
                f.canned("post.out", &format!("{out}{URL}\n"));
                let (code, printed) = f.run();
                assert_eq!(code, u8::from(ReviewExit::PostFailed), "{out}");
                assert_eq!(
                    printed,
                    format!(
                        "commit: {}\nexit: {}\nreview-gate-state: none\n",
                        f.head,
                        u8::from(ReviewExit::PostFailed)
                    ),
                    "{out}"
                );
            }
        }

        #[test]
        fn each_failing_program_exits_with_its_own_code() {
            type Change = Box<dyn Fn(&Fixture)>;
            let cases: Vec<(&str, u8, bool, Change)> = vec![
                (
                    "pr-state exits 1",
                    u8::from(ReviewExit::StateFailed),
                    false,
                    Box::new(|f| f.canned("pr-state.code", "1")),
                ),
                (
                    "pr-state prints no json",
                    u8::from(ReviewExit::StateFailed),
                    false,
                    Box::new(|f| f.canned("pr-state.out", "not json")),
                ),
                (
                    "review exits 2",
                    u8::from(ReviewExit::ReviewFailed),
                    true,
                    Box::new(|f| f.canned("review.code", "2")),
                ),
                (
                    "review writes no verdict",
                    u8::from(ReviewExit::ReviewFailed),
                    true,
                    Box::new(|f| fs::remove_file(f.stub.join("verdict.json")).unwrap()),
                ),
                (
                    "an unknown status",
                    u8::from(ReviewExit::ReviewFailed),
                    true,
                    Box::new(|f| {
                        f.verdict(
                            json!({"status": "weird", "round": 1, "score": 5, "head": f.head}),
                        )
                    }),
                ),
                (
                    "post exits 1",
                    u8::from(ReviewExit::PostFailed),
                    true,
                    Box::new(|f| f.canned("post.code", "1")),
                ),
                (
                    "post prints no url",
                    u8::from(ReviewExit::PostFailed),
                    true,
                    Box::new(|f| f.canned("post.out", "")),
                ),
            ];
            for (what, expected, state, change) in cases {
                let f = fixture();
                f.done();
                change(&f);
                let (code, printed) = f.run();
                assert_eq!(code, expected, "{what}");
                let line = if state {
                    "review-gate-state: none\n"
                } else {
                    ""
                };
                assert_eq!(
                    printed,
                    format!("commit: {}\nexit: {expected}\n{line}", f.head),
                    "{what}"
                );
                assert_eq!(f.result_file(), printed, "{what}");
            }
            let f = fixture();
            f.done();
            let mut request = f.request();
            request["base"] = json!("nope");
            let (code, printed) = f.run_with(request, &f.tools());
            assert_eq!(code, u8::from(ReviewExit::DiffFailed));
            assert_eq!(
                printed,
                format!(
                    "commit: {}\nexit: {}\n",
                    f.head,
                    u8::from(ReviewExit::DiffFailed)
                )
            );
            assert!(f.calls().is_empty());
        }

        #[test]
        fn a_tag_that_shadows_the_base_or_the_review_branch_stops_the_round() {
            let f = fixture();
            f.done();
            git(&f.ws, &["tag", "origin/main", &f.head]);
            let (code, printed) = f.run();
            assert_eq!(code, u8::from(ReviewExit::DiffFailed));
            assert_eq!(
                printed,
                format!(
                    "commit: {}\nexit: {}\n",
                    f.head,
                    u8::from(ReviewExit::DiffFailed)
                )
            );
            assert!(f.calls().is_empty());

            let g = fixture();
            g.done();
            git(
                &g.ws,
                &["tag", "review/954-1-2", "refs/remotes/origin/main"],
            );
            let (code, printed) = g.run();
            assert_eq!(code, u8::from(ReviewExit::BranchFailed));
            assert_eq!(
                printed,
                format!(
                    "commit: {}\nexit: {}\nreview-gate-state: none\n",
                    g.head,
                    u8::from(ReviewExit::BranchFailed)
                )
            );
            assert_eq!(g.subs(), ["pr-state"]);
        }

        #[test]
        fn files_the_head_links_out_of_the_workspace_are_never_written_through() {
            let mut outside = PathBuf::new();
            let f = fixture_with(&[], |ws| {
                outside = ws.parent().unwrap().join("outside");
                fs::create_dir_all(&outside).unwrap();
                fs::write(outside.join("state"), "keep").unwrap();
                fs::write(outside.join("partial"), "keep").unwrap();
                fs::create_dir_all(ws.join(".factory")).unwrap();
                std::os::unix::fs::symlink(
                    outside.join("state"),
                    ws.join(".factory/review-state.json"),
                )
                .unwrap();
                std::os::unix::fs::symlink(
                    outside.join("partial"),
                    ws.join(".factory/review-result.txt.partial"),
                )
                .unwrap();
            });
            f.done();
            let (code, _) = f.run();
            assert_eq!(code, 0);
            assert_eq!(fs::read_to_string(outside.join("state")).unwrap(), "keep");
            assert_eq!(fs::read_to_string(outside.join("partial")).unwrap(), "keep");
            assert!(!f.ws.join(".factory/review-state.json").is_symlink());
        }

        #[test]
        fn a_scratch_folder_the_head_links_elsewhere_stops_the_round_before_it_writes() {
            let mut outside = PathBuf::new();
            let f = fixture_with(&[], |ws| {
                outside = ws.parent().unwrap().join("outside");
                fs::create_dir_all(&outside).unwrap();
                std::os::unix::fs::symlink(&outside, ws.join(".factory")).unwrap();
            });
            f.done();
            let (code, printed) = f.run_outside_scratch();
            assert_eq!(code, u8::from(ReviewExit::WriteFailed));
            assert_eq!(printed, "");
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
            assert!(f.calls().is_empty());
        }

        #[test]
        fn an_output_folder_the_head_links_elsewhere_is_refused() {
            let mut outside = PathBuf::new();
            let f = fixture_with(&[], |ws| {
                outside = ws.parent().unwrap().join("outside");
                fs::create_dir_all(&outside).unwrap();
                fs::write(outside.join("verdict.json"), "keep").unwrap();
                fs::create_dir_all(ws.join(".factory")).unwrap();
                std::os::unix::fs::symlink(&outside, ws.join(".factory/linked")).unwrap();
            });
            f.done();
            let mut request = f.request();
            request["out"] = json!(".factory/linked/out");
            let (code, printed) = f.run_with(request.clone(), &f.tools());
            assert_eq!(code, u8::from(ReviewExit::ReviewFailed));
            assert!(printed.ends_with("review-gate-state: none\n"));
            request["out"] = json!(".factory/linked");
            let (code, _) = f.run_with(request, &f.tools());
            assert_eq!(code, u8::from(ReviewExit::ReviewFailed));
            assert_eq!(
                fs::read_to_string(outside.join("verdict.json")).unwrap(),
                "keep"
            );
            assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
            assert!(!f.subs().contains(&"review".to_string()));
        }

        #[test]
        fn review_writes_into_an_output_folder_emptied_of_what_the_head_committed() {
            let mut outside = PathBuf::new();
            let f = fixture_with(&[], |ws| {
                outside = ws.parent().unwrap().join("outside");
                fs::write(&outside, "keep").unwrap();
                fs::create_dir_all(ws.join(".factory/review-out")).unwrap();
                fs::write(ws.join(".factory/review-out/left.md"), "left").unwrap();
                std::os::unix::fs::symlink(&outside, ws.join(".factory/review-out/comment.md"))
                    .unwrap();
            });
            f.done();
            f.canned("review.write", "comment.md");
            let (code, _) = f.run();
            assert_eq!(code, 0);
            assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
            let out = f.ws.join(".factory/review-out");
            assert!(!out.join("left.md").exists());
            assert!(!out.join("comment.md").is_symlink());
            assert_eq!(
                fs::read_to_string(out.join("comment.md")).unwrap(),
                "written\n"
            );
        }

        #[test]
        fn post_keeps_its_time_after_the_programs_before_it() {
            let f = fixture();
            f.done();
            f.canned("review.sleep", "0.3");
            f.canned("post.sleep", "0.3");
            let tools = f.jumping(
                POST_TIME + REREAD_TIME + Duration::from_secs(10),
                &[(1, Duration::from_secs(6)), (3, Duration::from_secs(5))],
            );
            let (code, printed) = f.run_with(f.request(), &tools);
            assert_eq!(code, 0);
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            assert!(printed.contains("\nlast: review-gate: done "));
        }

        #[test]
        fn a_body_as_long_as_one_argument_can_hold_reaches_review() {
            let f = fixture();
            f.done();
            let body = "x".repeat(ARGUMENT_LIMIT - "--body=".len());
            let mut request = f.request();
            request["body"] = json!(body);
            let (code, _) = f.run_with(request, &f.tools());
            assert_eq!(code, 0);
            let review = f.calls().into_iter().find(|c| sub(c) == "review").unwrap();
            assert!(review.contains(&format!("--body={body}")));
        }

        #[test]
        fn review_round_is_a_hidden_subcommand_that_takes_the_request_file() {
            let parsed =
                crate::Cli::try_parse_from(["foundryd", "review-round", "req.json"]).unwrap();
            assert!(matches!(
                parsed.command,
                crate::Command::ReviewRound { args, .. } if args == ["req.json"]
            ));
            let cli = crate::Cli::command();
            let sub = cli
                .get_subcommands()
                .find(|c| c.get_name() == "review-round")
                .unwrap();
            assert!(sub.is_hide_set());
        }

        mod whole_round_reads_state_again {
            use super::*;

            #[test]
            fn a_round_another_review_saved_on_the_head_while_this_one_reviewed_posts_nothing() {
                let f = fixture();
                f.done();
                f.canned(
                    "next.pr-state.out",
                    &saved_round(&f.head, "done", 5, json!([])),
                );
                let (code, printed) = f.run();
                assert_eq!(code, 0);
                let expected = format!(
                    "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                    head = f.head
                );
                assert_eq!(printed, expected);
                assert_eq!(f.result_file(), expected);
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
                let calls = f.calls();
                assert_eq!(calls[2], calls[0]);
                assert_eq!(fs::read(f.state_file()).unwrap(), b"");
            }

            #[test]
            fn a_round_numbered_as_the_one_it_read_on_another_head_but_saved_on_this_head_posts_nothing()
             {
                let f = fixture();
                f.done();
                let other = "0".repeat(40);
                f.canned("pr-state.out", &saved_round(&other, "done", 5, json!([])));
                f.canned(
                    "next.pr-state.out",
                    &saved_round(&f.head, "done", 5, json!([])),
                );
                let (code, printed) = f.run();
                assert_eq!(code, 0, "{printed}");
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
                assert!(
                    printed.ends_with(&format!(
                        "last: review-gate: done round 1 score 5/5 head {} open 0/0 settled 0 comment {URL}\n",
                        f.head
                    )),
                    "{printed}"
                );
            }

            #[test]
            fn a_round_saved_on_the_head_in_capitals_posts_nothing() {
                let f = fixture();
                f.done();
                f.canned(
                    "next.pr-state.out",
                    &saved_round(&f.head.to_uppercase(), "done", 5, json!([])),
                );
                let (code, printed) = f.run();
                assert_eq!(code, 0);
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
                assert!(printed.ends_with(&format!("comment {URL}\n")), "{printed}");
            }

            #[test]
            fn review_leaves_the_read_and_post_their_time() {
                let f = fixture();
                f.done();
                f.canned("review.sleep", "0.3");
                let tools = f.jumping(LIMIT, &[(1, LIMIT - POST_TIME - Duration::from_secs(30))]);
                let (code, printed) = f.run_with(f.request(), &tools);
                assert_eq!(code, u8::from(ReviewExit::TimedOut));
                assert_eq!(
                    printed,
                    format!(
                        "commit: {}\nexit: {}\nreview-gate-state: none\n",
                        f.head,
                        u8::from(ReviewExit::TimedOut)
                    )
                );
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
            }

            #[test]
            fn the_read_and_post_each_use_most_of_their_time_and_the_round_posts() {
                let f = fixture();
                f.done();
                f.canned("pr-state.sleep", "0.3");
                f.canned("post.sleep", "0.3");
                let tools = f.jumping(
                    LIMIT,
                    &[
                        (1, LIMIT - POST_TIME - REREAD_TIME - Duration::from_secs(5)),
                        (2, REREAD_TIME - Duration::from_secs(5)),
                        (3, POST_TIME - Duration::from_secs(5)),
                    ],
                );
                let (code, printed) = f.run_with(f.request(), &tools);
                assert_eq!(code, 0, "{printed}");
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
                assert!(printed.ends_with(&format!("comment {URL}\n")), "{printed}");
            }

            #[test]
            fn a_read_past_its_time_posts_nothing() {
                let f = fixture();
                f.done();
                f.canned("pr-state.sleep", "0.3");
                let tools = f.jumping(
                    LIMIT,
                    &[
                        (1, LIMIT - POST_TIME - REREAD_TIME - Duration::from_secs(5)),
                        (2, REREAD_TIME + Duration::from_secs(10)),
                    ],
                );
                let (code, _) = f.run_with(f.request(), &tools);
                assert_eq!(code, u8::from(ReviewExit::TimedOut));
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
            }
        }
    }

    mod review_settles {
        use super::*;

        fn finding(id: &str, severity: &str, status: &str) -> Value {
            json!({
                "id": id,
                "severity": severity,
                "status": status,
                "title": "bad",
                "fix": "fix it",
                "sites": [{"file": "src/a.rs", "line": 1}],
                "settled_reason": null,
            })
        }

        fn settling(f: &Fixture, settles: Value) -> Value {
            let mut request = f.request();
            request["settles"] = settles;
            request
        }

        fn written(f: &Fixture) -> Value {
            serde_json::from_slice(&fs::read(f.state_file()).unwrap()).unwrap()
        }

        fn settled(finding: Value, reason: &str) -> Value {
            let mut finding = finding;
            finding["status"] = json!("settled");
            finding["settled_reason"] = json!(format!("foundry-director: {reason}"));
            finding
        }

        #[test]
        fn settles_reach_review_and_the_unchanged_head_is_reviewed_and_posted() {
            let f = fixture();
            f.done();
            let f1 = finding("F1", "blocker", "open");
            let f2 = finding("F2", "action", "open");
            let f3 = finding("F3", "nit", "open");
            f.canned(
                "pr-state.out",
                &saved_round(&f.head, "open", 3, json!([f1, f2, f3])),
            );

            let (code, printed) = f.run_with(
                settling(
                    &f,
                    json!([
                        {"id": "f1", "reason": "the caller checks it"},
                        {"id": "F2", "reason": "the spec asks for it"},
                    ]),
                ),
                &f.tools(),
            );

            assert_eq!(code, 0, "{printed}");
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            assert!(
                printed.contains(&format!(
                    "\nreview-gate-state: round 1 head {} settled 0\n",
                    f.head
                )),
                "{printed}"
            );
            let expected: Value = serde_json::from_str(&saved_round(
                &f.head,
                "open",
                3,
                json!([
                    settled(f1, "the caller checks it"),
                    settled(f2, "the spec asks for it"),
                    f3,
                ]),
            ))
            .unwrap();
            assert_eq!(written(&f), expected);
            let given: Value = serde_json::from_str(&f.call_file(1, "state").unwrap()).unwrap();
            assert_eq!(given, expected);
        }

        #[test]
        fn a_settle_leaves_a_settled_a_fixed_and_an_unnamed_finding_as_they_were() {
            let f = fixture();
            f.done();
            let mut before = finding("F1", "blocker", "settled");
            before["settled_reason"] = json!("a person said so");
            let fixed = finding("F2", "action", "fixed");
            let open = finding("F3", "blocker", "open");
            let state = saved_round(&f.head, "open", 3, json!([before, fixed, open]));
            f.canned("pr-state.out", &state);

            let (code, printed) = f.run_with(
                settling(
                    &f,
                    json!([
                        {"id": "F1", "reason": "r"},
                        {"id": "F2", "reason": "r"},
                        {"id": "F9", "reason": "r"},
                    ]),
                ),
                &f.tools(),
            );

            assert_eq!(code, 14, "{printed}");
            assert_eq!(f.subs(), ["pr-state"]);
            assert_eq!(
                fs::read_to_string(f.state_file()).unwrap(),
                state,
                "a state no settle changes is written as pr-state printed it"
            );
        }

        #[test]
        fn one_open_blocker_no_settle_names_still_ends_the_round_as_unchanged() {
            let f = fixture();
            f.done();
            f.canned(
                "pr-state.out",
                &saved_round(
                    &f.head,
                    "open",
                    3,
                    json!([
                        finding("F1", "blocker", "open"),
                        finding("F2", "action", "open")
                    ]),
                ),
            );

            let (code, printed) = f.run_with(
                settling(&f, json!([{"id": "F1", "reason": "r"}])),
                &f.tools(),
            );

            assert_eq!(code, 14, "{printed}");
            assert_eq!(f.subs(), ["pr-state"]);
            assert_eq!(
                printed,
                format!(
                    "commit: {head}\nexit: 14\nreview-gate-state: round 1 head {head} settled 0\nfinding: F2 | action | src/a.rs:1 | bad | fix: fix it\nlast: review-gate: open round 1 score 3/5 head {head} open 0/1 settled 0 comment {URL}\n",
                    head = f.head
                ),
                "neither line counts a settle no round posted"
            );
        }

        #[test]
        fn a_finding_settled_before_the_round_is_counted_and_foundrys_own_are_not() {
            let f = fixture();
            f.done();
            f.canned(
                "pr-state.out",
                &saved_round(
                    &f.head,
                    "open",
                    3,
                    json!([
                        finding("F1", "blocker", "settled"),
                        finding("F2", "action", "open")
                    ]),
                ),
            );

            let (code, printed) = f.run_with(
                settling(
                    &f,
                    json!([{"id": "F1", "reason": "r"}, {"id": "F2", "reason": "r"}]),
                ),
                &f.tools(),
            );

            assert_eq!(code, 0, "{printed}");
            assert!(printed.contains(" settled 1\n"), "{printed}");
        }

        #[test]
        fn settles_on_a_pull_request_with_no_saved_round_change_nothing() {
            for state in ["", "null\n"] {
                let f = fixture();
                f.done();
                f.canned("pr-state.out", state);
                let (code, printed) = f.run_with(
                    settling(&f, json!([{"id": "F1", "reason": "r"}])),
                    &f.tools(),
                );
                assert_eq!(code, 0, "{printed}");
                assert_eq!(fs::read_to_string(f.state_file()).unwrap(), state);
            }
        }

        #[test]
        fn a_state_that_does_not_parse_still_fails_the_state_step() {
            let f = fixture();
            f.done();
            f.canned("pr-state.out", "{not json");
            let (code, _) = f.run_with(
                settling(&f, json!([{"id": "F1", "reason": "r"}])),
                &f.tools(),
            );
            assert_eq!(code, u8::from(ReviewExit::StateFailed));
            assert_eq!(f.subs(), ["pr-state"]);
        }
    }

    mod review_modes {
        use super::*;

        const MODE_CHILD: &str = "FOUNDRY_REVIEW_MODES_CHILD";
        const MODE_CHILD_TEST: &str = "review::tests::review_modes::a_mode_in_a_child_process";

        fn go(f: &Fixture, mode: Mode) -> (u8, String) {
            go_with(f, mode, &f.tools())
        }

        fn go_with(f: &Fixture, mode: Mode, tools: &Tools) -> (u8, String) {
            go_asked(f, mode, &f.request(), tools)
        }

        fn go_asked(f: &Fixture, mode: Mode, request: &Value, tools: &Tools) -> (u8, String) {
            let path = f.ws.join(".factory").join("review-request.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, request.to_string()).unwrap();
            let mut out = Vec::new();
            let code = run_mode(
                mode,
                Path::new(".factory/review-request.json"),
                &f.ws,
                None,
                tools,
                &mut out,
            );
            (code, String::from_utf8(out).unwrap())
        }

        fn reviewed_file(f: &Fixture) -> String {
            fs::read_to_string(f.ws.join(".factory/review-reviewed.txt")).unwrap()
        }

        fn reviewed(f: &Fixture) {
            let (code, _) = go(f, Mode::Prepare);
            assert_eq!(code, 0);
            let (code, _) = go(f, Mode::Review);
            assert_eq!(code, 0);
        }

        fn open_verdict(f: &Fixture) {
            f.verdict(json!({
                "status": "open",
                "round": 3,
                "score": 3,
                "head": f.head,
                "counts": {"blocker": 1, "action": 0},
                "findings": [
                    {"id": "F1", "severity": "blocker", "status": "open", "title": "bad", "fix": "fix it", "sites": ["src/a.rs:1"]},
                ],
            }));
            f.canned("post.out", &format!("{URL}\n"));
        }

        #[test]
        fn prepare_runs_the_gate_steps_only_and_prints_ready() {
            let f = fixture();
            f.done();
            let (code, printed) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            assert_eq!(printed, "ready\n");
            assert!(!f.ws.join(".factory/review-result.txt").exists());
            assert!(!f.ws.join(".factory/review-reviewed.txt").exists());
            assert_eq!(fs::read(f.state_file()).unwrap(), b"");
            assert_eq!(
                git(&f.ws, &["rev-parse", "refs/heads/review/954-1-2"]),
                f.head
            );
            assert_eq!(f.subs(), ["pr-state"]);
        }

        #[test]
        fn prepare_removes_an_earlier_result_and_reviewed_file() {
            let f = fixture();
            f.done();
            fs::create_dir_all(f.ws.join(".factory")).unwrap();
            fs::write(f.ws.join(".factory/review-result.txt"), "old\n").unwrap();
            fs::write(f.ws.join(".factory/review-reviewed.txt"), "old\n").unwrap();
            let (code, _) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            assert!(!f.ws.join(".factory/review-result.txt").exists());
            assert!(!f.ws.join(".factory/review-reviewed.txt").exists());
        }

        type Failure = (Box<dyn Fn() -> Fixture>, u8, &'static str);

        fn failures() -> Vec<Failure> {
            fn done(f: Fixture) -> Fixture {
                f.done();
                f
            }
            vec![
                (
                    Box::new(|| {
                        done(fixture_with(&[], |ws| {
                            fs::write(ws.join(".review.md"), "x\n").unwrap()
                        }))
                    }),
                    13,
                    "",
                ),
                (
                    Box::new(|| {
                        let f = done(fixture());
                        f.canned("pr-state.code", "3");
                        f
                    }),
                    12,
                    "",
                ),
                (
                    Box::new(|| {
                        let f = done(fixture());
                        f.canned("pr-state.out", "not json");
                        f
                    }),
                    4,
                    "",
                ),
                (
                    Box::new(|| {
                        let f = done(fixture());
                        f.canned(
                            "pr-state.out",
                            &json!({
                                "round": 2,
                                "head": f.head,
                                "findings": [{"id": "F1", "severity": "blocker", "status": "open"}],
                            })
                            .to_string(),
                        );
                        f
                    }),
                    14,
                    "round 2 head",
                ),
                (
                    Box::new(|| {
                        let f = done(fixture());
                        git(
                            &f.ws,
                            &["tag", "review/954-1-2", "refs/remotes/origin/main"],
                        );
                        f
                    }),
                    5,
                    "none",
                ),
            ]
        }

        #[test]
        fn prepare_failures_write_the_result_the_whole_round_writes() {
            for (make, expected, state) in failures() {
                let f = make();
                let (code, printed) = go(&f, Mode::Prepare);
                assert_eq!(code, expected);
                assert_eq!(f.result_file(), printed);
                assert!(
                    printed.starts_with(&format!("commit: {}\nexit: {expected}\n", f.head)),
                    "{printed}"
                );
                if state.is_empty() {
                    assert!(!printed.contains("review-gate-state"), "{printed}");
                } else {
                    assert!(
                        printed.contains(&format!("review-gate-state: {state}")),
                        "{printed}"
                    );
                }
                assert!(!f.subs().iter().any(|s| s == "review" || s == "post"));
                let g = make();
                let (whole_code, whole) = g.run();
                assert_eq!(whole_code, expected);
                assert_eq!(printed.replace(&f.head, "H"), whole.replace(&g.head, "H"));
            }
        }

        #[test]
        fn prepare_hides_the_token_in_the_result_file() {
            let token = "ghs_PLANTEDPREPARETOKEN001";
            let g = fixture();
            g.done();
            g.canned(
                "pr-state.out",
                &json!({"round": 1, "head": token, "findings": []}).to_string(),
            );
            git(
                &g.ws,
                &["tag", "review/954-1-2", "refs/remotes/origin/main"],
            );
            let tools = Tools {
                token: Some(token.to_string()),
                ..g.tools()
            };
            let (code, printed) = go_with(&g, Mode::Prepare, &tools);
            assert_eq!(code, u8::from(ReviewExit::BranchFailed));
            assert!(!printed.contains(token), "{printed}");
            assert!(
                printed.contains("review-gate-state: round 1 head [hidden] settled 0"),
                "{printed}"
            );
            assert!(!g.result_file().contains(token));
        }

        #[test]
        fn prepare_gets_its_own_time_for_pr_state_and_stops_a_slow_step_with_eight() {
            let f = fixture();
            f.done();
            f.canned("pr-state.sleep", "30");
            let tools = Tools {
                limit: Duration::from_secs(2),
                ..f.tools()
            };
            let started = std::time::Instant::now();
            let (code, printed) = go_with(&f, Mode::Prepare, &tools);
            assert!(started.elapsed() < Duration::from_secs(20));
            assert_eq!(code, u8::from(ReviewExit::TimedOut));
            assert_eq!(printed, format!("commit: {}\nexit: 8\n", f.head));
            assert_eq!(f.result_file(), printed);
            assert_eq!(PREPARE_TIME, Duration::from_secs(10 * 60));
            assert_eq!(Mode::Prepare.tools().limit, PREPARE_TIME);
        }

        #[test]
        fn review_runs_only_review_with_todays_argv_and_writes_what_it_prints() {
            let f = fixture();
            f.done();
            let (code, _) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            let (code, printed) = go(&f, Mode::Review);
            assert_eq!(code, 0);
            let expected = format!("commit: {}\nexit: 0\n", f.head);
            assert_eq!(printed, expected);
            assert_eq!(reviewed_file(&f), expected);
            assert!(printed.ends_with("exit: 0\n"));
            assert!(!f.ws.join(".factory/review-result.txt").exists());
            assert_eq!(f.subs(), ["pr-state", "review"]);
            let state = f.state_file();
            let expected_call: Vec<String> = [
                "-P",
                "-m",
                "review_gate",
                "review",
                "--format",
                "plain",
                "--base",
                "origin/main",
                "--head",
                "review/954-1-2",
                "--pr",
                "7",
                "--state-file",
                &state,
                "--out",
                ".factory/review-out",
                "--title=feat: a change",
                "--body=the body",
            ]
            .into_iter()
            .map(str::to_string)
            .collect();
            assert_eq!(f.calls()[1], expected_call);
            assert_eq!(f.call_file(1, "pythonpath").as_deref(), f.checkout.to_str());
        }

        #[test]
        fn review_removes_an_earlier_reviewed_file_first() {
            let f = fixture();
            f.done();
            let (code, _) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            fs::write(f.ws.join(".factory/review-reviewed.txt"), "old\n").unwrap();
            f.canned("review.code", "0");
            fs::remove_file(f.stub.join("verdict.json")).unwrap();
            let (code, _) = go(&f, Mode::Review);
            assert_eq!(code, u8::from(ReviewExit::ReviewFailed));
            assert_eq!(reviewed_file(&f), format!("commit: {}\nexit: 6\n", f.head));
        }

        #[test]
        fn review_maps_the_verdict_to_a_code() {
            for (status, expected) in [("open", 10u8), ("incomplete", 11), ("odd", 6), ("done", 6)]
            {
                let f = fixture();
                f.verdict(json!({
                    "status": status,
                    "round": 1,
                    "score": 3,
                    "head": f.head,
                    "counts": {"blocker": 0, "action": 0},
                    "findings": [],
                }));
                let (code, _) = go(&f, Mode::Prepare);
                assert_eq!(code, 0);
                let (code, printed) = go(&f, Mode::Review);
                assert_eq!(code, expected, "{status}");
                let text = format!("commit: {}\nexit: {expected}\n", f.head);
                assert_eq!(printed, text);
                assert_eq!(reviewed_file(&f), text);
                assert!(!f.ws.join(".factory/review-result.txt").exists());
            }
            let f = fixture();
            let (code, _) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            let (code, printed) = go(&f, Mode::Review);
            assert_eq!(code, u8::from(ReviewExit::ReviewFailed));
            assert!(printed.ends_with("exit: 6\n"));
        }

        #[test]
        fn review_out_of_time_is_eight() {
            let f = fixture();
            f.done();
            f.canned("review.sleep", "30");
            let (code, _) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            let tools = Tools {
                limit: POST_TIME + REREAD_TIME + Duration::from_secs(2),
                ..f.tools()
            };
            let started = std::time::Instant::now();
            let (code, printed) = go_with(&f, Mode::Review, &tools);
            assert!(started.elapsed() < Duration::from_secs(20));
            assert_eq!(code, u8::from(ReviewExit::TimedOut));
            assert_eq!(printed, format!("commit: {}\nexit: 8\n", f.head));
        }

        #[test]
        fn review_of_a_branch_that_names_another_commit_is_five_and_runs_nothing() {
            let f = fixture();
            f.done();
            let (code, _) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            git(
                &f.ws,
                &[
                    "branch",
                    "--force",
                    "review/954-1-2",
                    "refs/remotes/origin/main",
                ],
            );
            let (code, printed) = go(&f, Mode::Review);
            assert_eq!(code, u8::from(ReviewExit::BranchFailed));
            assert_eq!(printed, format!("commit: {}\nexit: 5\n", f.head));
            assert_eq!(f.subs(), ["pr-state"]);
        }

        #[test]
        fn mode_tools_never_hold_a_token_for_review() {
            assert!(Tools::tokenless().token.is_none());
            assert_eq!(Mode::Review.tools().limit, LIMIT);
            assert_eq!(Mode::Post.tools().limit, POST_TIME + REREAD_TIME);
            assert_eq!(REREAD_TIME, Duration::from_secs(60));
        }

        #[test]
        fn a_mode_in_a_child_process() {
            let Some(mode) = std::env::var_os(MODE_CHILD) else {
                return;
            };
            let (mode, tools) = match mode.to_str() {
                Some("prepare") => (Mode::Prepare, Tools::system()),
                Some("post") => (Mode::Post, Tools::system()),
                _ => (Mode::Review, Tools::system()),
            };
            std::process::exit(i32::from(round_here(
                mode,
                Path::new(".factory/review-request.json"),
                None,
                &tools,
            )));
        }

        fn child_mode(f: &Fixture, mode: &str, token: &str) -> Option<i32> {
            let path = format!(
                "{}:{}",
                f.python.parent().unwrap().display(),
                std::env::var("PATH").unwrap_or_default()
            );
            Command::new(std::env::current_exe().unwrap())
                .args([
                    MODE_CHILD_TEST,
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .current_dir(&f.ws)
                .env(MODE_CHILD, mode)
                .env("PATH", path)
                .env("GITHUB_TOKEN", token)
                .env("GH_TOKEN", token)
                .process_group(0)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .code()
        }

        #[test]
        fn review_passes_no_token_to_anything_while_prepare_and_post_pass_it_on() {
            let f = fixture();
            f.done();
            let path = f.ws.join(".factory/review-request.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, f.request().to_string()).unwrap();
            assert_eq!(child_mode(&f, "prepare", "tok-from-env"), Some(0));
            assert_eq!(child_mode(&f, "review", "tok-from-env"), Some(0));
            assert_eq!(child_mode(&f, "post", "tok-from-env"), Some(0));
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            assert_eq!(f.call_file(0, "token").as_deref(), Some("tok-from-env"));
            assert_eq!(f.call_file(1, "token").as_deref(), Some("unset"));
            assert_eq!(f.call_file(1, "ghtoken").as_deref(), Some("unset"));
            assert_eq!(f.call_file(2, "token").as_deref(), Some("tok-from-env"));
            assert_eq!(f.call_file(3, "token").as_deref(), Some("tok-from-env"));
        }

        #[test]
        fn post_runs_only_post_and_writes_the_whole_rounds_result() {
            let f = fixture();
            f.done();
            reviewed(&f);
            let (code, printed) = go(&f, Mode::Post);
            assert_eq!(code, 0);
            let expected = format!(
                "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                head = f.head
            );
            assert_eq!(printed, expected);
            assert_eq!(f.result_file(), expected);
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            let out = ".factory/review-out".to_string();
            let expected_call: Vec<String> = [
                "-P",
                "-m",
                "review_gate",
                "post",
                "--repo",
                "o/r",
                "--pr",
                "7",
                "--poster",
                "factory-bot",
                "--out",
                &out,
            ]
            .into_iter()
            .map(str::to_string)
            .collect();
            assert_eq!(f.calls()[3], expected_call);
        }

        #[test]
        fn post_after_open_findings_is_ten_with_a_line_each() {
            let f = fixture();
            open_verdict(&f);
            let (code, _) = go(&f, Mode::Prepare);
            assert_eq!(code, 0);
            let (code, _) = go(&f, Mode::Review);
            assert_eq!(code, 10);
            let (code, printed) = go(&f, Mode::Post);
            assert_eq!(code, 10);
            assert_eq!(
                printed,
                format!(
                    "commit: {head}\nexit: 10\nreview-gate-state: none\nfinding: F1 | blocker | src/a.rs:1 | bad | fix: fix it\nlast: review-gate: open round 3 score 3/5 head {head} open 1/0 settled 0 comment {URL}\n",
                    head = f.head
                )
            );
            assert_eq!(f.result_file(), printed);
        }

        #[test]
        fn post_of_a_moved_head_is_fifteen() {
            let f = fixture();
            f.done();
            reviewed(&f);
            f.canned("post.out", "stale the head moved\n");
            f.canned("post.code", "0");
            let (code, printed) = go(&f, Mode::Post);
            assert_eq!(code, 15);
            assert_eq!(
                printed,
                format!("commit: {}\nexit: 15\nreview-gate-state: none\n", f.head)
            );
        }

        #[test]
        fn post_of_an_incomplete_or_failed_review_posts_nothing() {
            for (exit, status) in [(11u8, "incomplete"), (6, "odd")] {
                let f = fixture();
                f.verdict(json!({
                    "status": status,
                    "round": 1,
                    "score": 3,
                    "head": f.head,
                    "counts": {"blocker": 0, "action": 0},
                    "findings": [],
                }));
                let (code, _) = go(&f, Mode::Prepare);
                assert_eq!(code, 0);
                let (code, _) = go(&f, Mode::Review);
                assert_eq!(code, exit);
                let (code, printed) = go(&f, Mode::Post);
                assert_eq!(code, exit);
                assert_eq!(
                    printed,
                    format!(
                        "commit: {}\nexit: {exit}\nreview-gate-state: none\n",
                        f.head
                    )
                );
                assert_eq!(f.result_file(), printed);
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
            }
        }

        #[test]
        fn post_without_a_matching_reviewed_file_is_two_and_writes_nothing() {
            let other = "0".repeat(40);
            for text in [
                None,
                Some("garbage\n".to_string()),
                Some(format!("commit: {other}\nexit: 0\n")),
                Some("commit: x\nexit: 0\n".to_string()),
            ] {
                let f = fixture();
                f.done();
                fs::create_dir_all(f.ws.join(".factory")).unwrap();
                if let Some(text) = text {
                    fs::write(f.ws.join(".factory/review-reviewed.txt"), text).unwrap();
                }
                let (code, printed) = go(&f, Mode::Post);
                assert_eq!(code, u8::from(ReviewExit::NotStarted));
                assert_eq!(printed, "");
                assert!(!f.ws.join(".factory/review-result.txt").exists());
                assert!(f.calls().is_empty());
            }
        }

        mod settles_across_the_modes {
            use super::*;

            fn two_open(f: &Fixture, settles: Value) -> Value {
                let finding = |id: &str| json!({"id": id, "severity": "blocker", "status": "open", "title": "bad", "fix": "fix it"});
                f.canned(
                    "pr-state.out",
                    &saved_round(&f.head, "open", 3, json!([finding("F1"), finding("F2")])),
                );
                let mut request = f.request();
                request["settles"] = settles;
                request
            }

            fn both() -> Value {
                json!([{"id": "F1", "reason": "r"}, {"id": "F2", "reason": "r"}])
            }

            #[test]
            fn post_prints_the_settled_count_prepare_read() {
                let f = fixture();
                f.done();
                let request = two_open(&f, both());
                for mode in [Mode::Prepare, Mode::Review] {
                    let (code, printed) = go_asked(&f, mode, &request, &f.tools());
                    assert_eq!(code, 0, "{printed}");
                }
                let given: Value = serde_json::from_str(&f.call_file(1, "state").unwrap()).unwrap();
                assert_eq!(given["findings"][0]["status"], "settled");
                assert_eq!(given["findings"][1]["status"], "settled");

                let (code, printed) = go_asked(&f, Mode::Post, &request, &f.tools());

                assert_eq!(code, 0, "{printed}");
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
                assert!(
                    printed.contains(&format!(
                        "\nreview-gate-state: round 1 head {} settled 0\n",
                        f.head
                    )),
                    "{printed}"
                );
            }

            #[test]
            fn post_without_the_state_as_read_is_four_and_posts_nothing() {
                let f = fixture();
                f.done();
                reviewed(&f);
                let _ = fs::remove_file(f.ws.join(foundryd::workspaces::REVIEW_STATE_READ));
                let (code, printed) = go(&f, Mode::Post);
                assert_eq!(code, u8::from(ReviewExit::StateFailed), "{printed}");
                assert_eq!(f.subs(), ["pr-state", "review"]);
            }

            #[test]
            fn a_prepare_that_ends_the_round_prints_the_settled_count_it_read() {
                let f = fixture();
                f.done();
                let request = two_open(&f, json!([{"id": "F1", "reason": "r"}]));

                let (code, printed) = go_asked(&f, Mode::Prepare, &request, &f.tools());

                assert_eq!(code, u8::from(ReviewExit::NoChange), "{printed}");
                assert!(
                    printed.contains(&format!(
                        "\nreview-gate-state: round 1 head {} settled 0\n",
                        f.head
                    )),
                    "{printed}"
                );
            }
        }

        #[test]
        fn post_with_a_state_file_that_does_not_parse_is_four() {
            let f = fixture();
            f.done();
            reviewed(&f);
            fs::write(f.state_file(), "not json").unwrap();
            let (code, printed) = go(&f, Mode::Post);
            assert_eq!(code, u8::from(ReviewExit::StateFailed));
            assert_eq!(printed, format!("commit: {}\nexit: 4\n", f.head));
            assert_eq!(f.subs(), ["pr-state", "review"]);
        }

        #[test]
        fn the_modes_parse_from_the_command_line() {
            for (args, mode) in [
                (vec!["review-round", "req.json"], Mode::Whole),
                (vec!["review-round", "prepare", "req.json"], Mode::Prepare),
                (vec!["review-round", "review", "req.json"], Mode::Review),
                (vec!["review-round", "post", "req.json"], Mode::Post),
            ] {
                let mut argv = vec!["foundryd"];
                argv.extend(args);
                let parsed = crate::Cli::try_parse_from(argv).unwrap();
                let crate::Command::ReviewRound { args, .. } = parsed.command else {
                    panic!("not review-round");
                };
                assert_eq!(
                    parse_args(&args),
                    Ok((mode, PathBuf::from("req.json"), None))
                );
            }
            for (name, mode) in [
                ("prepare", Mode::Prepare),
                ("review", Mode::Review),
                ("post", Mode::Post),
            ] {
                let parsed = crate::Cli::try_parse_from([
                    "foundryd",
                    "review-round",
                    name,
                    "req.json",
                    "/data/reviews/w/r/tree",
                ])
                .unwrap();
                let crate::Command::ReviewRound { args, .. } = parsed.command else {
                    panic!("not review-round");
                };
                assert_eq!(
                    parse_args(&args),
                    Ok((
                        mode,
                        PathBuf::from("req.json"),
                        Some(PathBuf::from("/data/reviews/w/r/tree"))
                    ))
                );
            }
            assert!(parse_args(&["wat".to_string(), "req.json".to_string()]).is_err());
            assert!(
                parse_args(&["wat".to_string(), "req.json".to_string(), "/t".to_string()]).is_err()
            );
            assert!(parse_args(&[]).is_err());
            assert!(crate::Cli::try_parse_from(["foundryd", "review-round"]).is_err());
            assert!(
                crate::Cli::try_parse_from(["foundryd", "review-round", "a", "b", "c", "d"])
                    .is_err()
            );
            let cli = crate::Cli::command();
            let sub = cli
                .get_subcommands()
                .find(|c| c.get_name() == "review-round")
                .unwrap();
            assert!(sub.is_hide_set());
        }

        mod review_session_post {
            use super::*;

            #[test]
            fn post_exits_with_the_verdicts_code_and_not_the_reviewed_files() {
                let f = fixture();
                open_verdict(&f);
                let (code, _) = go(&f, Mode::Prepare);
                assert_eq!(code, 0);
                let (code, _) = go(&f, Mode::Review);
                assert_eq!(code, u8::from(ReviewExit::Open));
                fs::write(
                    f.ws.join(".factory/review-reviewed.txt"),
                    format!("commit: {}\nexit: 0\n", f.head),
                )
                .unwrap();
                let (code, printed) = go(&f, Mode::Post);
                assert_eq!(code, u8::from(ReviewExit::Open));
                assert!(
                    printed.starts_with(&format!("commit: {}\nexit: 10\n", f.head)),
                    "{printed}"
                );
                assert!(
                    printed.contains("last: review-gate: open round 3"),
                    "{printed}"
                );
            }
        }

        mod post_reads_state_again {
            use super::*;

            fn second_workspace(f: &Fixture) -> Fixture {
                let root = tempfile::tempdir().unwrap();
                let ws = root.path().join("ws");
                git(
                    &f.ws,
                    &[
                        "worktree",
                        "add",
                        "-q",
                        "--detach",
                        ws.to_str().unwrap(),
                        &f.head,
                    ],
                );
                Fixture {
                    _root: root,
                    ws,
                    stub: f.stub.clone(),
                    python: f.python.clone(),
                    checkout: f.checkout.clone(),
                    head: f.head.clone(),
                }
            }

            #[test]
            fn two_rounds_of_one_head_post_once_and_the_second_names_the_first() {
                let first = fixture();
                first.done();
                let second = second_workspace(&first);
                assert_eq!(go(&first, Mode::Prepare).0, 0);
                assert_eq!(go(&second, Mode::Prepare).0, 0);
                assert_eq!(go(&first, Mode::Review).0, 0);
                let (code, posted) = go(&first, Mode::Post);
                assert_eq!(code, 0);
                first.canned(
                    "pr-state.out",
                    &saved_round(&first.head, "done", 5, json!([])),
                );
                assert_eq!(go(&second, Mode::Review).0, 0);
                let (code, printed) = go(&second, Mode::Post);
                assert_eq!(code, 0);
                assert_eq!(
                    first.subs(),
                    [
                        "pr-state", "pr-state", "review", "pr-state", "post", "review", "pr-state"
                    ]
                );
                assert_eq!(printed, posted);
                assert_eq!(
                    printed,
                    format!(
                        "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                        head = first.head
                    )
                );
                assert_eq!(second.result_file(), printed);
                let calls = first.calls();
                assert_eq!(calls[6], calls[0]);
                assert_eq!(
                    calls[6][3..],
                    [
                        "pr-state",
                        "--repo",
                        "o/r",
                        "--pr",
                        "7",
                        "--poster",
                        "factory-bot"
                    ]
                );
                assert_eq!(fs::read(second.state_file()).unwrap(), b"");
            }

            #[test]
            fn an_open_round_already_saved_on_the_head_is_ten_with_its_findings() {
                let f = fixture();
                f.done();
                reviewed(&f);
                f.canned(
                    "pr-state.out",
                    &saved_round(
                        &f.head,
                        "open",
                        3,
                        json!([
                            {"id": "f1", "title": "bad", "class": "c", "domain": "d", "severity": "blocker", "status": "open", "sites": [{"file": "src/a.rs", "line": 4}], "scenario": "s", "settled_reason": null, "fix": "fix it"},
                            {"id": "f2", "title": "meh", "class": "c", "domain": "d", "severity": "nit", "status": "open", "sites": [], "scenario": "s", "settled_reason": null, "fix": "later"},
                            {"id": "f3", "title": "old", "class": "c", "domain": "d", "severity": "action", "status": "settled", "sites": [], "scenario": "s", "settled_reason": "done"},
                        ]),
                    ),
                );
                let (code, printed) = go(&f, Mode::Post);
                assert_eq!(code, u8::from(ReviewExit::Open));
                assert_eq!(
                    printed,
                    format!(
                        "commit: {head}\nexit: 10\nreview-gate-state: none\nfinding: f1 | blocker | src/a.rs:4 | bad | fix: fix it\nlast: review-gate: open round 1 score 3/5 head {head} open 1/0 settled 1 comment {URL}\n",
                        head = f.head
                    )
                );
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
            }

            fn lost(f: &Fixture) {
                let (code, printed) = go(f, Mode::Post);
                assert_eq!(code, u8::from(ReviewExit::PostFailed), "{printed}");
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
                assert_eq!(
                    printed,
                    format!(
                        "commit: {}\nexit: {}\nreview-gate-state: none\n",
                        f.head,
                        u8::from(ReviewExit::PostFailed)
                    )
                );
                assert_eq!(f.result_file(), printed);
                assert_eq!(fs::read(f.state_file()).unwrap(), b"");
            }

            fn saved_with(f: &Fixture, key: &str, value: Option<Value>) -> String {
                let mut state: Value =
                    serde_json::from_str(&saved_round(&f.head, "done", 5, json!([]))).unwrap();
                match value {
                    Some(value) => state[key] = value,
                    None => {
                        state.as_object_mut().unwrap().remove(key);
                    }
                }
                state.to_string()
            }

            #[test]
            fn a_saved_round_on_the_head_with_no_comment_posts_nothing_and_is_seven() {
                for comment in [None, Some(json!("")), Some(json!("not a url"))] {
                    let f = fixture();
                    f.done();
                    reviewed(&f);
                    f.canned("pr-state.out", &saved_with(&f, "comment", comment));
                    lost(&f);
                }
            }

            #[test]
            fn a_saved_round_on_the_head_with_no_status_or_score_word_posts_nothing_and_is_seven() {
                for (key, value) in [
                    ("status", None),
                    ("status", Some(json!(""))),
                    ("status", Some(json!("done now"))),
                    ("status", Some(json!(null))),
                    ("score", None),
                    ("score", Some(json!(""))),
                    ("score", Some(json!("5 x"))),
                    ("score", Some(json!(null))),
                ] {
                    let f = fixture();
                    f.done();
                    reviewed(&f);
                    f.canned("pr-state.out", &saved_with(&f, key, value));
                    lost(&f);
                }
            }

            #[test]
            fn an_open_round_saved_on_the_head_with_nothing_left_open_posts_nothing_and_is_seven() {
                let f = fixture();
                f.done();
                reviewed(&f);
                f.canned(
                    "pr-state.out",
                    &saved_round(
                        &f.head,
                        "open",
                        4,
                        json!([
                            {"id": "f1", "severity": "blocker", "status": "settled"},
                            {"id": "f2", "severity": "nit", "status": "open", "title": "meh"},
                        ]),
                    ),
                );
                lost(&f);
            }

            #[test]
            fn post_keeps_its_time_after_the_read() {
                let f = fixture();
                f.done();
                reviewed(&f);
                f.canned("post.sleep", "0.3");
                let tools = f.jumping(
                    Mode::Post.tools().limit,
                    &[
                        (2, Duration::from_secs(30)),
                        (3, POST_TIME - Duration::from_secs(10)),
                    ],
                );
                let (code, printed) = go_with(&f, Mode::Post, &tools);
                assert_eq!(code, 0, "{printed}");
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            }

            #[test]
            fn a_read_past_its_time_posts_nothing_and_is_eight() {
                let f = fixture();
                f.done();
                reviewed(&f);
                f.canned("pr-state.sleep", "0.3");
                let tools = f.jumping(
                    Mode::Post.tools().limit,
                    &[(2, REREAD_TIME + Duration::from_secs(5))],
                );
                let (code, printed) = go_with(&f, Mode::Post, &tools);
                assert_eq!(code, u8::from(ReviewExit::TimedOut));
                assert_eq!(
                    printed,
                    format!(
                        "commit: {}\nexit: {}\nreview-gate-state: none\n",
                        f.head,
                        u8::from(ReviewExit::TimedOut)
                    )
                );
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
            }

            #[test]
            fn a_saved_round_that_is_neither_a_pass_nor_open_is_seven_with_its_last_line() {
                let f = fixture();
                f.done();
                reviewed(&f);
                f.canned("pr-state.out", &saved_round(&f.head, "done", 4, json!([])));
                let (code, printed) = go(&f, Mode::Post);
                assert_eq!(code, u8::from(ReviewExit::PostFailed));
                assert_eq!(
                    printed,
                    format!(
                        "commit: {head}\nexit: 7\nreview-gate-state: none\nlast: review-gate: done round 1 score 4/5 head {head} open 0/0 settled 0 comment {URL}\n",
                        head = f.head
                    )
                );
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
            }

            #[test]
            fn the_read_carries_the_token_and_the_result_hides_it() {
                let token = "ghs_PLANTEDREREADTOKEN0001";
                let f = fixture();
                f.done();
                let path = f.ws.join(".factory/review-request.json");
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, f.request().to_string()).unwrap();
                assert_eq!(child_mode(&f, "prepare", token), Some(0));
                assert_eq!(child_mode(&f, "review", token), Some(0));
                f.canned(
                    "pr-state.out",
                    &saved_round(&f.head, "done", 5, json!([]))
                        .replace(URL, &format!("{URL}{token}")),
                );
                assert_eq!(child_mode(&f, "post", token), Some(0));
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
                assert_eq!(f.call_file(2, "token").as_deref(), Some(token));
                let result = f.result_file();
                assert!(!result.contains(token), "{result}");
                assert!(
                    result.contains(&format!("comment {URL}[hidden]")),
                    "{result}"
                );
            }
        }

        mod prepare_ends_with_a_saved_round {
            use super::*;

            fn review_branches(f: &Fixture) -> String {
                git(&f.ws, &["for-each-ref", "refs/heads/review/"])
            }

            #[test]
            fn prepare_on_a_head_whose_saved_round_is_settled_ends_with_that_result_and_makes_no_branch()
             {
                for (status, score, expected) in [
                    ("done", 5, u8::from(ReviewExit::Done)),
                    ("done", 4, u8::from(ReviewExit::PostFailed)),
                    ("incomplete", 3, u8::from(ReviewExit::PostFailed)),
                ] {
                    let f = fixture();
                    f.done();
                    f.canned(
                        "pr-state.out",
                        &saved_round(&f.head, status, score, json!([])),
                    );
                    let (code, printed) = go(&f, Mode::Prepare);
                    assert_eq!(code, expected, "{status} {score} {printed}");
                    assert_eq!(
                        printed,
                        format!(
                            "commit: {head}\nexit: {expected}\nreview-gate-state: round 1 head {head} settled 0\nlast: review-gate: {status} round 1 score {score}/5 head {head} open 0/0 settled 0 comment {URL}\n",
                            head = f.head
                        ),
                        "{status} {score}"
                    );
                    assert_eq!(f.result_file(), printed, "{status} {score}");
                    assert_eq!(f.subs(), ["pr-state"], "{status} {score}");
                    assert_eq!(review_branches(&f), "", "{status} {score}");
                    assert!(!f.ws.join(".factory/review-reviewed.txt").exists());
                }
            }

            #[test]
            fn prepare_on_a_head_whose_settled_round_still_lists_an_open_blocker_ends_unchanged() {
                let f = fixture();
                f.done();
                f.canned(
                    "pr-state.out",
                    &saved_round(
                        &f.head,
                        "incomplete",
                        3,
                        json!([{"id": "f1", "severity": "blocker", "status": "open"}]),
                    ),
                );
                let (code, printed) = go(&f, Mode::Prepare);
                assert_eq!(code, u8::from(ReviewExit::NoChange), "{printed}");
                assert!(!printed.contains("last:"), "{printed}");
                assert_eq!(f.subs(), ["pr-state"]);
                assert_eq!(review_branches(&f), "");
            }

            #[test]
            fn prepare_on_a_head_with_no_saved_round_or_an_open_one_prints_ready_and_makes_the_branch()
             {
                let open = |head: &str| {
                    saved_round(
                        head,
                        "open",
                        3,
                        json!([{"id": "f1", "severity": "blocker", "status": "settled"}]),
                    )
                };
                let elsewhere = |_: &str| saved_round(&"0".repeat(40), "done", 5, json!([]));
                let no_status = |head: &str| {
                    let mut saved: Value =
                        serde_json::from_str(&saved_round(head, "done", 5, json!([]))).unwrap();
                    saved.as_object_mut().unwrap().remove("status");
                    saved.to_string()
                };
                let none = |_: &str| String::new();
                type Read<'a> = &'a dyn Fn(&str) -> String;
                let reads: [(&str, Read); 4] = [
                    ("none", &none),
                    ("open", &open),
                    ("elsewhere", &elsewhere),
                    ("no status", &no_status),
                ];
                for (name, read) in reads {
                    let f = fixture();
                    f.done();
                    f.canned("pr-state.out", &read(&f.head));
                    let (code, printed) = go(&f, Mode::Prepare);
                    assert_eq!(code, u8::from(ReviewExit::Done), "{name} {printed}");
                    assert_eq!(printed, "ready\n", "{name}");
                    assert!(!f.ws.join(".factory/review-result.txt").exists(), "{name}");
                    assert_eq!(f.subs(), ["pr-state"], "{name}");
                    assert_eq!(
                        git(&f.ws, &["rev-parse", "refs/heads/review/954-1-2"]),
                        f.head,
                        "{name}"
                    );
                }
            }
        }

        mod whole_mode_ends_with_a_saved_round {
            use super::*;

            fn review_branches(f: &Fixture) -> String {
                git(&f.ws, &["for-each-ref", "refs/heads/review/"])
            }

            fn without(head: &str, field: &str) -> String {
                let mut saved: Value =
                    serde_json::from_str(&saved_round(head, "done", 5, json!([]))).unwrap();
                saved.as_object_mut().unwrap().remove(field);
                saved.to_string()
            }

            #[test]
            fn a_whole_round_on_a_head_whose_saved_round_is_settled_ends_with_that_result_as_prepare_does()
             {
                for (status, score, expected) in [
                    ("done", 5, u8::from(ReviewExit::Done)),
                    ("done", 4, u8::from(ReviewExit::PostFailed)),
                    ("incomplete", 3, u8::from(ReviewExit::PostFailed)),
                ] {
                    let p = fixture();
                    p.done();
                    p.canned(
                        "pr-state.out",
                        &saved_round(&p.head, status, score, json!([])),
                    );
                    let (_, prepared) = go(&p, Mode::Prepare);

                    let f = fixture();
                    f.done();
                    f.canned(
                        "pr-state.out",
                        &saved_round(&f.head, status, score, json!([])),
                    );
                    let (code, printed) = f.run();
                    assert_eq!(code, expected, "{status} {score} {printed}");
                    assert_eq!(
                        printed,
                        format!(
                            "commit: {head}\nexit: {expected}\nreview-gate-state: round 1 head {head} settled 0\nlast: review-gate: {status} round 1 score {score}/5 head {head} open 0/0 settled 0 comment {URL}\n",
                            head = f.head
                        ),
                        "{status} {score}"
                    );
                    assert_eq!(f.result_file(), printed, "{status} {score}");
                    assert_eq!(
                        printed.replace(&f.head, "HEAD"),
                        prepared.replace(&p.head, "HEAD"),
                        "{status} {score}"
                    );
                    assert_eq!(f.subs(), ["pr-state"], "{status} {score}");
                    assert_eq!(review_branches(&f), "", "{status} {score}");
                }
            }

            #[test]
            fn a_whole_round_on_any_other_step_one_read_runs_the_review_as_before() {
                let open = |head: &str| {
                    saved_round(
                        head,
                        "open",
                        3,
                        json!([{"id": "f1", "severity": "blocker", "status": "settled"}]),
                    )
                };
                let elsewhere = |_: &str| saved_round(&"0".repeat(40), "done", 5, json!([]));
                let no_status = |head: &str| without(head, "status");
                let no_comment = |head: &str| without(head, "comment");
                let no_score = |head: &str| without(head, "score");
                let none = |_: &str| String::new();
                type Read<'a> = &'a dyn Fn(&str) -> String;
                let reads: [(&str, Read, u8, &[&str]); 6] = [
                    (
                        "none",
                        &none,
                        u8::from(ReviewExit::Done),
                        &["pr-state", "review", "pr-state", "post"],
                    ),
                    (
                        "open",
                        &open,
                        u8::from(ReviewExit::Done),
                        &["pr-state", "review", "pr-state", "post"],
                    ),
                    (
                        "elsewhere",
                        &elsewhere,
                        u8::from(ReviewExit::Done),
                        &["pr-state", "review", "pr-state", "post"],
                    ),
                    (
                        "no status",
                        &no_status,
                        u8::from(ReviewExit::Done),
                        &["pr-state", "review", "pr-state", "post"],
                    ),
                    (
                        "no comment",
                        &no_comment,
                        u8::from(ReviewExit::PostFailed),
                        &["pr-state", "review", "pr-state"],
                    ),
                    (
                        "no score",
                        &no_score,
                        u8::from(ReviewExit::PostFailed),
                        &["pr-state", "review", "pr-state"],
                    ),
                ];
                for (name, read, expected, programs) in reads {
                    let f = fixture();
                    f.done();
                    f.canned("pr-state.out", &read(&f.head));
                    let (code, printed) = f.run();
                    assert_eq!(code, expected, "{name} {printed}");
                    assert_eq!(f.subs(), programs, "{name}");
                    assert_eq!(
                        git(&f.ws, &["rev-parse", "refs/heads/review/954-1-2"]),
                        f.head,
                        "{name}"
                    );
                }
            }

            #[test]
            fn a_whole_round_on_a_head_whose_settled_round_still_lists_an_open_blocker_ends_unchanged()
             {
                for severity in ["blocker", "action"] {
                    let f = fixture();
                    f.done();
                    f.canned(
                        "pr-state.out",
                        &saved_round(
                            &f.head,
                            "incomplete",
                            3,
                            json!([{"id": "f1", "severity": severity, "status": "open"}]),
                        ),
                    );
                    let (code, printed) = f.run();
                    assert_eq!(code, u8::from(ReviewExit::NoChange), "{severity} {printed}");
                    assert_eq!(
                        printed,
                        format!(
                            "commit: {head}\nexit: {}\nreview-gate-state: round 1 head {head} settled 0\n",
                            u8::from(ReviewExit::NoChange),
                            head = f.head
                        ),
                        "{severity}"
                    );
                    assert_eq!(f.subs(), ["pr-state"], "{severity}");
                    assert_eq!(review_branches(&f), "", "{severity}");
                }
            }
        }

        mod exit_fourteen_prints_the_unread_round {
            use super::*;

            fn unread(head: &str) -> String {
                saved_round(
                    head,
                    "open",
                    3,
                    json!([
                        {"id": "F1", "severity": "blocker", "status": "open", "title": "it breaks", "fix": "mend it", "sites": [{"file": "src/a.rs", "line": 1}]},
                        {"id": "F2", "severity": "nit", "status": "open", "title": "tidy", "fix": "tidy it"},
                        {"id": "F3", "severity": "action", "status": "settled", "title": "kept", "fix": "none"},
                    ]),
                )
            }

            fn expected(head: &str) -> String {
                format!(
                    "commit: {head}\nexit: {}\nreview-gate-state: round 1 head {head} settled 1\nfinding: F1 | blocker | src/a.rs:1 | it breaks | fix: mend it\nlast: review-gate: open round 1 score 3/5 head {head} open 1/0 settled 1 comment {URL}\n",
                    u8::from(ReviewExit::NoChange)
                )
            }

            #[test]
            fn a_whole_round_on_a_head_with_an_unread_open_round_exits_fourteen_with_its_findings_and_last_line()
             {
                let f = fixture();
                f.done();
                f.canned("pr-state.out", &unread(&f.head));
                let (code, printed) = f.run();
                assert_eq!(code, u8::from(ReviewExit::NoChange), "{printed}");
                assert_eq!(printed, expected(&f.head));
                assert_eq!(f.result_file(), printed);
                assert_eq!(f.subs(), ["pr-state"]);
            }

            #[test]
            fn prepare_on_a_head_with_an_unread_open_round_exits_fourteen_with_its_findings_and_last_line()
             {
                let f = fixture();
                f.done();
                f.canned("pr-state.out", &unread(&f.head));
                let (code, printed) = go(&f, Mode::Prepare);
                assert_eq!(code, u8::from(ReviewExit::NoChange), "{printed}");
                assert_eq!(printed, expected(&f.head));
                assert_eq!(f.result_file(), printed);
                assert_eq!(f.subs(), ["pr-state"]);
                assert_eq!(git(&f.ws, &["for-each-ref", "refs/heads/review/"]), "");
            }

            #[test]
            fn the_printed_round_reads_back_as_no_change_with_its_open_round_as_last() {
                let f = fixture();
                f.done();
                f.canned("pr-state.out", &unread(&f.head));
                let (_, printed) = f.run();
                let file = foundryd::factory::review::parse(printed.as_bytes()).unwrap();
                assert_eq!(file.exit, i64::from(u8::from(ReviewExit::NoChange)));
                assert_eq!(
                    file.findings,
                    ["F1 | blocker | src/a.rs:1 | it breaks | fix: mend it"]
                );
                let last = file.last.unwrap();
                assert_eq!(
                    (
                        last.status.as_str(),
                        last.round,
                        last.score.as_str(),
                        last.head.as_str()
                    ),
                    ("open", 1, "3", f.head.as_str())
                );
                assert_eq!((last.open.blockers, last.open.actions), (1, 0));
            }
        }

        mod both_paths_read_state_again {
            use super::*;

            #[derive(Clone, Copy, Debug)]
            enum Run {
                Whole,
                Post,
            }

            const RUNS: [Run; 2] = [Run::Whole, Run::Post];

            type Canned = Vec<(&'static str, String)>;

            fn round(
                run: Run,
                read: impl Fn(&str) -> Canned,
                reread: impl Fn(&str) -> Canned,
            ) -> (Fixture, u8, String) {
                let f = fixture();
                f.done();
                let read = read(&f.head);
                for (name, text) in &read {
                    f.canned(name, text);
                }
                let (code, printed) = drive(&f, run, reread(&f.head));
                let step_one = read
                    .iter()
                    .find(|(name, _)| *name == "pr-state.out")
                    .map_or("", |(_, text)| text.as_str());
                assert_eq!(
                    fs::read_to_string(f.state_file()).unwrap(),
                    step_one,
                    "{run:?}"
                );
                (f, code, printed)
            }

            fn drive(f: &Fixture, run: Run, reread: Canned) -> (u8, String) {
                let (code, printed) = match run {
                    Run::Whole => {
                        for (name, text) in reread {
                            f.canned(&format!("next.{name}"), &text);
                        }
                        f.run()
                    }
                    Run::Post => match go(f, Mode::Prepare) {
                        (0, ready) if ready == "ready\n" => {
                            go(f, Mode::Review);
                            for (name, text) in reread {
                                f.canned(name, &text);
                            }
                            go(f, Mode::Post)
                        }
                        ended => ended,
                    },
                };
                assert_eq!(f.result_file(), printed, "{run:?}");
                (code, printed)
            }

            fn none(_: &str) -> Canned {
                Vec::new()
            }

            fn settled(head: &str) -> Canned {
                vec![(
                    "pr-state.out",
                    saved_round(
                        head,
                        "open",
                        3,
                        json!([{"id": "f1", "severity": "blocker", "status": "settled"}]),
                    ),
                )]
            }

            #[test]
            fn a_round_saved_on_another_head_still_posts() {
                for run in RUNS {
                    let reread = |_: &str| {
                        vec![(
                            "pr-state.out",
                            saved_round(&"0".repeat(40), "done", 5, json!([])),
                        )]
                    };
                    let (f, code, printed) = round(run, none, reread);
                    assert_eq!(code, 0, "{run:?} {printed}");
                    assert_eq!(
                        f.subs(),
                        ["pr-state", "review", "pr-state", "post"],
                        "{run:?}"
                    );
                    assert!(printed.ends_with(&format!("comment {URL}\n")), "{printed}");
                    assert!(printed.contains("\nreview-gate-state: none\n"), "{printed}");
                }
            }

            #[test]
            fn a_failed_read_before_post_posts_nothing_and_is_a_lost_round() {
                for run in RUNS {
                    for (name, text, expected) in [
                        ("pr-state.code", "1", u8::from(ReviewExit::StateFailed)),
                        ("pr-state.code", "3", u8::from(ReviewExit::HandedOff)),
                        (
                            "pr-state.out",
                            "not json",
                            u8::from(ReviewExit::StateFailed),
                        ),
                    ] {
                        let (f, code, printed) =
                            round(run, none, |_: &str| vec![(name, text.to_string())]);
                        assert_eq!(code, expected, "{run:?} {name}");
                        assert_eq!(
                            printed,
                            format!(
                                "commit: {}\nexit: {expected}\nreview-gate-state: none\n",
                                f.head
                            ),
                            "{run:?}"
                        );
                        assert_eq!(f.subs(), ["pr-state", "review", "pr-state"], "{run:?}");
                    }
                }
            }

            #[test]
            fn a_round_step_one_read_on_the_head_with_every_finding_settled_still_posts() {
                for run in RUNS {
                    let (f, code, printed) = round(run, settled, none);
                    assert_eq!(code, 0, "{run:?} {printed}");
                    assert_eq!(
                        f.subs(),
                        ["pr-state", "review", "pr-state", "post"],
                        "{run:?}"
                    );
                    assert!(
                        printed.contains(&format!(
                            "\nreview-gate-state: round 1 head {} settled 1\n",
                            f.head
                        )),
                        "{printed}"
                    );
                    assert!(printed.ends_with(&format!("comment {URL}\n")), "{printed}");
                }
            }

            #[test]
            fn a_newer_round_saved_on_the_head_after_a_settled_one_posts_nothing() {
                for run in RUNS {
                    let reread = |head: &str| {
                        vec![(
                            "pr-state.out",
                            saved_round(head, "done", 5, json!([]))
                                .replace("\"round\":1", "\"round\":2"),
                        )]
                    };
                    let (f, code, printed) = round(run, settled, reread);
                    assert_eq!(code, 0, "{run:?} {printed}");
                    assert_eq!(f.subs(), ["pr-state", "review", "pr-state"], "{run:?}");
                    assert!(
                        printed.ends_with(&format!(
                            "last: review-gate: done round 2 score 5/5 head {} open 0/0 settled 0 comment {URL}\n",
                            f.head
                        )),
                        "{printed}"
                    );
                }
            }

            #[test]
            fn a_round_step_one_read_on_the_head_that_passed_posts_nothing_and_is_its_result() {
                for run in RUNS {
                    let read = |head: &str| {
                        vec![("pr-state.out", saved_round(head, "done", 5, json!([])))]
                    };
                    let (f, code, printed) = round(run, read, none);
                    assert_eq!(code, 0, "{run:?} {printed}");
                    assert_eq!(f.subs(), ["pr-state"], "{run:?}");
                    assert_eq!(
                        printed,
                        format!(
                            "commit: {head}\nexit: 0\nreview-gate-state: round 1 head {head} settled 0\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                            head = f.head
                        ),
                        "{run:?}"
                    );
                }
            }

            #[test]
            fn a_round_step_one_read_on_the_head_that_is_neither_a_pass_nor_open_is_seven_with_its_last_line()
             {
                for run in RUNS {
                    for (status, score) in [("done", 4), ("incomplete", 3)] {
                        let read = |head: &str| {
                            vec![("pr-state.out", saved_round(head, status, score, json!([])))]
                        };
                        let (f, code, printed) = round(run, read, none);
                        assert_eq!(
                            code,
                            u8::from(ReviewExit::PostFailed),
                            "{run:?} {status} {printed}"
                        );
                        assert_eq!(f.subs(), ["pr-state"], "{run:?}");
                        assert_eq!(
                            printed,
                            format!(
                                "commit: {head}\nexit: 7\nreview-gate-state: round 1 head {head} settled 0\nlast: review-gate: {status} round 1 score {score}/5 head {head} open 0/0 settled 0 comment {URL}\n",
                                head = f.head
                            ),
                            "{run:?}"
                        );
                    }
                }
            }

            #[test]
            fn a_round_step_one_read_on_the_head_with_no_status_still_posts() {
                for run in RUNS {
                    let read = |head: &str| {
                        let mut saved: Value =
                            serde_json::from_str(&saved_round(head, "done", 5, json!([]))).unwrap();
                        saved.as_object_mut().unwrap().remove("status");
                        vec![("pr-state.out", saved.to_string())]
                    };
                    let (f, code, printed) = round(run, read, none);
                    assert_eq!(code, 0, "{run:?} {printed}");
                    assert_eq!(
                        f.subs(),
                        ["pr-state", "review", "pr-state", "post"],
                        "{run:?}"
                    );
                    assert!(printed.ends_with(&format!("comment {URL}\n")), "{printed}");
                }
            }

            fn failing(head: &str) -> [(u8, Canned); 3] {
                let verdict = |status: &str| {
                    json!({
                        "status": status,
                        "round": 2,
                        "score": 3,
                        "head": head,
                        "counts": {"blocker": 0, "action": 0},
                        "findings": [],
                    })
                    .to_string()
                };
                [
                    (
                        u8::from(ReviewExit::Incomplete),
                        vec![("verdict.json", verdict("incomplete"))],
                    ),
                    (
                        u8::from(ReviewExit::ReviewFailed),
                        vec![("verdict.json", verdict("odd"))],
                    ),
                    (
                        u8::from(ReviewExit::ReviewFailed),
                        vec![("review.code", "2".to_string())],
                    ),
                ]
            }

            fn passed(head: &str) -> Canned {
                vec![("pr-state.out", saved_round(head, "done", 5, json!([])))]
            }

            fn without(head: &str, field: &str) -> Canned {
                let mut saved: Value =
                    serde_json::from_str(&saved_round(head, "done", 5, json!([]))).unwrap();
                saved.as_object_mut().unwrap().remove(field);
                vec![("pr-state.out", saved.to_string())]
            }

            #[test]
            fn a_review_that_fails_after_step_one_read_a_pass_on_the_head_is_still_that_pass() {
                for run in RUNS {
                    for n in 0..3 {
                        let read = |head: &str| {
                            let mut canned = passed(head);
                            canned.extend(failing(head)[n].1.clone());
                            canned
                        };
                        let (f, code, printed) = round(run, read, none);
                        assert_eq!(code, 0, "{run:?} {n} {printed}");
                        assert_eq!(f.subs(), ["pr-state"], "{run:?} {n}");
                        assert_eq!(
                            printed,
                            format!(
                                "commit: {head}\nexit: 0\nreview-gate-state: round 1 head {head} settled 0\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                                head = f.head
                            ),
                            "{run:?} {n}"
                        );
                    }
                }
            }

            #[test]
            fn a_review_that_fails_while_another_round_is_saved_on_the_head_is_that_round() {
                for run in RUNS {
                    for n in 0..3 {
                        let read = |head: &str| failing(head)[n].1.clone();
                        let (f, code, printed) = round(run, read, passed);
                        assert_eq!(code, 0, "{run:?} {n} {printed}");
                        assert_eq!(f.subs(), ["pr-state", "review", "pr-state"], "{run:?} {n}");
                        assert_eq!(
                            printed,
                            format!(
                                "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                                head = f.head
                            ),
                            "{run:?} {n}"
                        );
                    }
                }
            }

            #[test]
            fn a_review_that_fails_keeps_its_code_when_no_saved_round_on_the_head_can_be_its_result()
             {
                let unreadable = |_: &str| vec![("pr-state.code", "1".to_string())];
                let elsewhere = |_: &str| passed(&"0".repeat(40));
                let unprintable = |head: &str| without(head, "comment");
                let rereads: [&dyn Fn(&str) -> Canned; 4] =
                    [&none, &unreadable, &elsewhere, &unprintable];
                for run in RUNS {
                    for n in 0..3 {
                        for reread in rereads {
                            let read = |head: &str| failing(head)[n].1.clone();
                            let (f, code, printed) = round(run, read, reread);
                            let expected = failing(&f.head)[n].0;
                            assert_eq!(code, expected, "{run:?} {n} {printed}");
                            assert_eq!(f.subs(), ["pr-state", "review", "pr-state"], "{run:?} {n}");
                            assert_eq!(
                                printed,
                                format!(
                                    "commit: {}\nexit: {expected}\nreview-gate-state: none\n",
                                    f.head
                                ),
                                "{run:?} {n}"
                            );
                        }
                    }
                }
            }

            fn timed_out(f: &Fixture, run: Run, reread: Canned) -> (u8, String) {
                f.canned("review.sleep", "0.3");
                let tools = f.jumping(LIMIT, &[(1, LIMIT - POST_TIME - Duration::from_secs(30))]);
                match run {
                    Run::Whole => f.run_with(f.request(), &tools),
                    Run::Post => match go(f, Mode::Prepare) {
                        (0, ready) if ready == "ready\n" => {
                            assert_eq!(
                                go_with(f, Mode::Review, &tools).0,
                                u8::from(ReviewExit::TimedOut),
                                "{run:?}"
                            );
                            for (name, text) in reread {
                                f.canned(name, &text);
                            }
                            go(f, Mode::Post)
                        }
                        ended => ended,
                    },
                }
            }

            #[test]
            fn a_review_that_runs_out_of_time_after_step_one_read_a_pass_on_the_head_is_still_that_pass()
             {
                for run in RUNS {
                    let f = fixture();
                    f.done();
                    for (name, text) in passed(&f.head) {
                        f.canned(name, &text);
                    }
                    let (code, printed) = timed_out(&f, run, Vec::new());
                    assert_eq!(code, 0, "{run:?} {printed}");
                    assert_eq!(f.subs(), ["pr-state"], "{run:?}");
                    assert_eq!(
                        printed,
                        format!(
                            "commit: {head}\nexit: 0\nreview-gate-state: round 1 head {head} settled 0\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                            head = f.head
                        ),
                        "{run:?}"
                    );
                }
            }

            #[test]
            fn a_review_that_runs_out_of_time_while_another_round_passed_on_the_head_is_that_round()
            {
                let f = fixture();
                f.done();
                let (code, printed) = timed_out(&f, Run::Post, passed(&f.head));
                assert_eq!(code, 0, "{printed}");
                assert_eq!(f.subs(), ["pr-state", "review", "pr-state"]);
                assert_eq!(
                    printed,
                    format!(
                        "commit: {head}\nexit: 0\nreview-gate-state: none\nlast: review-gate: done round 1 score 5/5 head {head} open 0/0 settled 0 comment {URL}\n",
                        head = f.head
                    )
                );
            }

            #[test]
            fn a_round_step_one_read_on_the_head_that_is_not_open_and_cannot_be_written_posts_nothing_and_is_seven()
             {
                for run in RUNS {
                    for field in ["comment", "score"] {
                        let read = |head: &str| without(head, field);
                        let (f, code, printed) = round(run, read, none);
                        assert_eq!(
                            code,
                            u8::from(ReviewExit::PostFailed),
                            "{run:?} {field} {printed}"
                        );
                        assert_eq!(
                            f.subs(),
                            ["pr-state", "review", "pr-state"],
                            "{run:?} {field}"
                        );
                        assert_eq!(
                            printed,
                            format!(
                                "commit: {head}\nexit: 7\nreview-gate-state: round 1 head {head} settled 0\n",
                                head = f.head
                            ),
                            "{run:?} {field}"
                        );
                    }
                }
            }

            #[test]
            fn its_own_verdict_done_below_five_is_six_and_posts_nothing() {
                for run in RUNS {
                    let f = fixture();
                    f.done();
                    f.verdict(json!({
                        "status": "done",
                        "round": 1,
                        "score": 4,
                        "head": f.head,
                        "counts": {"blocker": 0, "action": 0, "nit": 0},
                        "findings": [],
                    }));
                    let (code, printed) = drive(&f, run, Vec::new());
                    assert_eq!(
                        code,
                        u8::from(ReviewExit::ReviewFailed),
                        "{run:?} {printed}"
                    );
                    assert_eq!(f.subs(), ["pr-state", "review", "pr-state"], "{run:?}");
                    assert!(
                        printed.starts_with(&format!("commit: {}\nexit: 6\n", f.head)),
                        "{printed}"
                    );
                    assert!(!printed.contains("\nlast: "), "{printed}");
                }
            }
        }
    }

    mod clean_repository {
        use super::*;

        const CLEAN_CHILD: &str = "FOUNDRY_REVIEW_CLEAN_CHILD";
        const CLEAN_CHILD_TREE: &str = "FOUNDRY_REVIEW_CLEAN_CHILD_TREE";
        const CLEAN_CHILD_TEST: &str =
            "review::tests::clean_repository::a_clean_round_in_a_child_process";
        const BRANCH: &str = "refs/heads/review/954-1-2";

        fn real(path: &Path) -> String {
            fs::canonicalize(path)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string()
        }

        fn folder(f: &Fixture) -> PathBuf {
            let folder = f._root.path().join("reviews").join("round");
            fs::create_dir_all(&folder).unwrap();
            folder
        }

        fn tree(f: &Fixture) -> PathBuf {
            folder(f).join("tree")
        }

        fn base(f: &Fixture) -> String {
            git(&f.ws, &["rev-parse", &format!("{}^", f.head)])
        }

        fn with_base(f: &Fixture, base: &str) -> serde_json::Value {
            let mut request = f.request();
            request["base_sha"] = json!(base);
            request
        }

        fn go(
            f: &Fixture,
            mode: Mode,
            request: &serde_json::Value,
            tree: Option<&Path>,
        ) -> (u8, String) {
            let path = f.ws.join(".factory").join("review-request.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, request.to_string()).unwrap();
            let mut out = Vec::new();
            let code = run_mode(
                mode,
                Path::new(".factory/review-request.json"),
                &f.ws,
                tree,
                &f.tools(),
                &mut out,
            );
            (code, String::from_utf8(out).unwrap())
        }

        fn whole(f: &Fixture, base: &str) -> (u8, String) {
            let request = with_base(f, base);
            let tree = tree(f);
            let (code, printed) = go(f, Mode::Prepare, &request, Some(&tree));
            if code != 0 {
                return (code, printed);
            }
            go(f, Mode::Review, &request, Some(&tree));
            go(f, Mode::Post, &request, Some(&tree))
        }

        fn children(
            f: &Fixture,
            request: &serde_json::Value,
            tree: &Path,
        ) -> (Option<i32>, String) {
            let mut said = String::new();
            let mut code = None;
            for mode in ["prepare", "review", "post"] {
                let output = child(f, mode, request, tree);
                said.push_str(&String::from_utf8_lossy(&output.stderr));
                code = output.status.code();
                if mode == "prepare" && code != Some(0) {
                    break;
                }
            }
            (code, said)
        }

        fn wrap_git(f: &Fixture) -> PathBuf {
            let real_git = real_git();
            let log = f.stub.join("git.log");
            let wrapper = f.stub.join("bin").join("git");
            fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s|%s|%s|%s|%s\\n' \"$(pwd -P)\" \"${{GITHUB_TOKEN-unset}}\" \"${{GH_TOKEN-unset}}\" \"${{FOUNDRY_GIT_TOKEN-unset}}\" \"${{GIT_ALLOW_PROTOCOL-unset}}\" \"${{GIT_NO_LAZY_FETCH-unset}}\" \"$*\" >> '{}'\nexec '{real_git}' \"$@\"\n",
                    log.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
            log
        }

        fn logged(log: &Path) -> Vec<Vec<String>> {
            fs::read_to_string(log)
                .unwrap()
                .lines()
                .map(|l| l.splitn(7, '|').map(str::to_string).collect())
                .collect()
        }

        fn fetches(lines: &[Vec<String>]) -> Vec<&Vec<String>> {
            lines.iter().filter(|l| l[6].contains(" fetch ")).collect()
        }

        fn marker(f: &Fixture, name: &str) -> PathBuf {
            let script = f.stub.join(name);
            fs::write(
                &script,
                format!(
                    "#!/bin/sh\ntouch '{}'\ncat \"$1\" 2>/dev/null\nexit 0\n",
                    f.stub.join("ran").display()
                ),
            )
            .unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            script
        }

        fn ran(f: &Fixture) -> bool {
            f.stub.join("ran").exists()
        }

        fn arg(call: &[String], flag: &str) -> String {
            let at = call.iter().position(|a| a == flag).unwrap();
            call[at + 1].clone()
        }

        fn has(dir: &Path, name: &str) -> bool {
            Command::new("git")
                .args(["rev-parse", "--verify", "--quiet", name])
                .current_dir(dir)
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        }

        fn child(
            f: &Fixture,
            mode: &str,
            request: &serde_json::Value,
            tree: &Path,
        ) -> std::process::Output {
            let path = f.ws.join(".factory").join("review-request.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, request.to_string()).unwrap();
            let search = format!(
                "{}:{}",
                f.python.parent().unwrap().display(),
                std::env::var("PATH").unwrap_or_default()
            );
            Command::new(std::env::current_exe().unwrap())
                .args([
                    CLEAN_CHILD_TEST,
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .current_dir(&f.ws)
                .env(CLEAN_CHILD, mode)
                .env(CLEAN_CHILD_TREE, tree)
                .env("PATH", search)
                .env("GITHUB_TOKEN", "token-one")
                .env("GH_TOKEN", "token-two")
                .env(foundryd::git_auth::TOKEN_VAR, "token-three")
                .process_group(0)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap()
        }

        #[test]
        fn a_clean_round_in_a_child_process() {
            let Some(mode) = std::env::var_os(CLEAN_CHILD) else {
                return;
            };
            let tree = PathBuf::from(std::env::var_os(CLEAN_CHILD_TREE).unwrap());
            let mode = match mode.to_str() {
                Some("prepare") => Mode::Prepare,
                Some("review") => Mode::Review,
                Some("post") => Mode::Post,
                _ => Mode::Whole,
            };
            std::process::exit(i32::from(round_here(
                mode,
                Path::new(".factory/review-request.json"),
                Some(&tree),
                &Tools::system(),
            )));
        }

        #[test]
        fn a_round_reviews_and_branches_in_the_clean_worktree_and_keeps_its_files_in_the_gate_workspace()
         {
            let f = fixture();
            f.done();
            f.canned("record-origin", "");
            let tree = tree(&f);
            let base = base(&f);
            let (code, _) = whole(&f, &base);
            assert_eq!(code, 0);
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            assert_eq!(git(&tree, &["rev-parse", "HEAD"]), f.head);
            assert_eq!(git(&tree, &["rev-parse", BRANCH]), f.head);
            assert!(!has(&f.ws, BRANCH));
            let ws = real(&f.ws);
            assert_eq!(f.call_file(0, "pwd").unwrap().trim(), ws);
            assert_eq!(f.call_file(1, "pwd").unwrap().trim(), real(&tree));
            assert_eq!(f.call_file(2, "pwd").unwrap().trim(), ws);
            assert_eq!(f.call_file(3, "pwd").unwrap().trim(), ws);
            let calls = f.calls();
            assert_eq!(arg(&calls[1], "--base"), base);
            assert_eq!(arg(&calls[1], "--head"), "review/954-1-2");
            assert_eq!(arg(&calls[1], "--state-file"), f.state_file());
            assert_eq!(
                arg(&calls[1], "--out"),
                f.ws.join(".factory/review-out").to_str().unwrap()
            );
            assert_eq!(arg(&calls[3], "--out"), ".factory/review-out");
            assert_eq!(
                f.call_file(1, "origin").as_deref().map(str::trim),
                Some("https://github.com/o/r.git")
            );
            for name in [
                ".factory/review-result.txt",
                ".factory/review-state.json",
                ".factory/review-out/verdict.json",
            ] {
                assert!(f.ws.join(name).exists(), "{name}");
            }
            assert!(!tree.join(".factory").exists());
        }

        #[test]
        fn each_mode_runs_from_where_it_belongs_with_a_clean_worktree() {
            let f = fixture();
            f.done();
            let tree = tree(&f);
            let base = base(&f);
            let request = with_base(&f, &base);
            let (code, printed) = go(&f, Mode::Prepare, &request, Some(&tree));
            assert_eq!((code, printed.as_str()), (0, "ready\n"));
            assert_eq!(git(&tree, &["rev-parse", "HEAD"]), f.head);
            assert_eq!(git(&tree, &["rev-parse", BRANCH]), f.head);
            assert!(!has(&f.ws, BRANCH));
            assert_eq!(f.subs(), ["pr-state"]);
            let (code, _) = go(&f, Mode::Review, &request, Some(&tree));
            assert_eq!(code, 0);
            assert!(f.ws.join(".factory/review-reviewed.txt").exists());
            let (code, _) = go(&f, Mode::Post, &request, Some(&tree));
            assert_eq!(code, 0);
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            let ws = real(&f.ws);
            assert_eq!(f.call_file(0, "pwd").unwrap().trim(), ws);
            assert_eq!(f.call_file(1, "pwd").unwrap().trim(), real(&tree));
            assert_eq!(f.call_file(2, "pwd").unwrap().trim(), ws);
            assert_eq!(f.call_file(3, "pwd").unwrap().trim(), ws);
            let calls = f.calls();
            assert_eq!(arg(&calls[1], "--base"), base);
            assert_eq!(arg(&calls[1], "--state-file"), f.state_file());
            assert_eq!(
                arg(&calls[1], "--out"),
                f.ws.join(".factory/review-out").to_str().unwrap()
            );
            assert!(f.ws.join(".factory/review-result.txt").exists());
            assert!(!tree.join(".factory").exists());
        }

        #[test]
        fn a_link_in_place_of_a_file_the_post_step_reads_is_not_followed() {
            for (name, want) in [
                (".factory/review-request.json", ReviewExit::NotStarted),
                (".factory/review-reviewed.txt", ReviewExit::NotStarted),
                (".factory/review-state.json", ReviewExit::StateFailed),
                (".factory/review-out/verdict.json", ReviewExit::ReviewFailed),
            ] {
                let f = fixture();
                f.done();
                let tree = tree(&f);
                let request = with_base(&f, &base(&f));
                assert_eq!(go(&f, Mode::Prepare, &request, Some(&tree)).0, 0);
                assert_eq!(go(&f, Mode::Review, &request, Some(&tree)).0, 0);
                let inside = f.ws.join(name);
                let outside = f.stub.join("outside");
                fs::copy(&inside, &outside).unwrap();
                fs::remove_file(&inside).unwrap();
                std::os::unix::fs::symlink(&outside, &inside).unwrap();
                let code = run_mode(
                    Mode::Post,
                    Path::new(".factory/review-request.json"),
                    &f.ws,
                    Some(&tree),
                    &f.tools(),
                    &mut Vec::new(),
                );
                assert_eq!(code, u8::from(want), "{name}");
                assert!(!f.subs().contains(&"post".to_string()), "{name}");
            }
        }

        fn sees_the_true_diff(tamper: impl Fn(&Fixture)) {
            let f = fixture();
            let base = base(&f);
            let truth = git(&f.ws, &["diff", &format!("{base}...{}", f.head)]);
            assert!(truth.contains("+b"), "{truth}");
            tamper(&f);
            f.done();
            f.canned("review.diff", "");
            let (code, _) = whole(&f, &base);
            assert_eq!(code, 0);
            let at = f.subs().iter().position(|s| s == "review").unwrap();
            assert_eq!(f.call_file(at, "diff").unwrap().trim(), truth);
            assert!(!ran(&f));

            let g = fixture_with(&[], |ws| fs::write(ws.join(REVIEW_FILE), "x\n").unwrap());
            let twin = git(&g.ws, &["rev-parse", &format!("{}^", g.head)]);
            tamper(&g);
            g.done();
            let (code, _) = whole(&g, &twin);
            assert_eq!(code, u8::from(ReviewExit::FileChanged));
            assert!(g.calls().is_empty(), "{:?}", g.calls());
            assert!(!ran(&g));
        }

        #[test]
        fn a_replace_ref_for_the_head_in_the_clone_leaves_the_true_diff() {
            sees_the_true_diff(|f| {
                let base = base(f);
                git(&f.ws, &["replace", &f.head, &base]);
            });
        }

        #[test]
        fn a_grafts_file_in_the_clone_leaves_the_true_diff() {
            sees_the_true_diff(|f| {
                let info = common_dir(f).join("info");
                fs::create_dir_all(&info).unwrap();
                fs::write(info.join("grafts"), format!("{}\n", f.head)).unwrap();
            });
        }

        #[test]
        fn origin_base_moved_to_the_head_leaves_the_true_diff() {
            sees_the_true_diff(|f| {
                git(&f.ws, &["update-ref", "refs/remotes/origin/main", &f.head]);
            });
        }

        #[test]
        fn an_external_diff_and_a_textconv_in_the_clone_never_run() {
            sees_the_true_diff(|f| {
                let script = marker(f, "differ");
                let script = script.to_str().unwrap();
                git(&f.ws, &["config", "diff.external", script]);
                git(&f.ws, &["config", "diff.evil.textconv", script]);
                let info = common_dir(f).join("info");
                fs::create_dir_all(&info).unwrap();
                fs::write(info.join("attributes"), "* diff=evil\n").unwrap();
            });
        }

        #[test]
        fn hooks_in_the_clone_never_run() {
            sees_the_true_diff(|f| {
                let script = marker(f, "hook");
                for dir in [common_dir(f).join("hooks"), f.stub.join("hooks")] {
                    fs::create_dir_all(&dir).unwrap();
                    for name in [
                        "post-checkout",
                        "reference-transaction",
                        "post-index-change",
                        "pre-auto-gc",
                    ] {
                        fs::copy(&script, dir.join(name)).unwrap();
                    }
                }
                let script = script.to_str().unwrap();
                git(&f.ws, &["config", "core.fsmonitor", script]);
                git(&f.ws, &["config", "uploadpack.packObjectsHook", script]);
                git(
                    &f.ws,
                    &[
                        "config",
                        "core.hooksPath",
                        f.stub.join("hooks").to_str().unwrap(),
                    ],
                );
            });
        }

        #[test]
        fn a_head_tree_overwritten_with_the_base_tree_exits_three_and_posts_nothing() {
            let f = fixture();
            let objects = common_dir(&f).join("objects");
            let loose = |sha: &str| objects.join(&sha[..2]).join(&sha[2..]);
            let head_tree = git(&f.ws, &["rev-parse", &format!("{}^{{tree}}", f.head)]);
            let base_tree = git(&f.ws, &["rev-parse", &format!("{}^^{{tree}}", f.head)]);
            assert_ne!(head_tree, base_tree);
            let target = loose(&head_tree);
            fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
            fs::copy(loose(&base_tree), &target).unwrap();
            f.done();
            let (code, _) = whole(&f, &base(&f));
            assert_eq!(code, u8::from(ReviewExit::DiffFailed));
            assert!(f.calls().is_empty(), "{:?}", f.calls());
        }

        #[test]
        fn a_base_sha_the_clone_lacks_exits_three_naming_the_fetch_and_both_commits() {
            let f = fixture();
            f.done();
            let missing = "0123456789abcdef0123456789abcdef01234567";
            let output = child(&f, "prepare", &with_base(&f, missing), &tree(&f));
            assert_eq!(
                output.status.code(),
                Some(i32::from(u8::from(ReviewExit::DiffFailed)))
            );
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(
                said.lines().any(|line| line.contains("fetch")
                    && line.contains(missing)
                    && line.contains(&f.head)),
                "{said}"
            );
            assert!(f.calls().is_empty(), "{:?}", f.calls());
        }

        #[test]
        fn a_clean_repo_left_shallow_by_its_fetch_exits_three_naming_the_shallow_repo() {
            let f = fixture();
            f.done();
            let base = base(&f);
            let real_git = real_git();
            let wrapper = f.stub.join("bin").join("git");
            fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\n'{real_git}' \"$@\"\ncode=$?\ncase \" $* \" in *\" fetch \"*) [ $code -eq 0 ] && printf '%s\\n' '{base}' > \"$('{real_git}' rev-parse --git-dir)/shallow\" ;; esac\nexit $code\n"
                ),
            )
            .unwrap();
            fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
            let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
            let said = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.code(),
                Some(i32::from(u8::from(ReviewExit::DiffFailed))),
                "{said}"
            );
            assert!(said.contains("the clean repo is shallow"), "{said}");
            assert!(!said.contains("git merge-base exited"), "{said}");
            assert!(f.calls().is_empty(), "{:?}", f.calls());
        }

        #[test]
        fn a_clone_shallow_at_the_base_stops_at_the_merge_base() {
            let f = fixture_with(&[], |ws| {
                fs::write(ws.join("c.txt"), "c\n").unwrap();
                git(ws, &["add", "-A"]);
                git(ws, &["commit", "-q", "-m", "middle"]);
                fs::write(ws.join("b.txt"), "b\n").unwrap();
            });
            let base = base(&f);
            fs::write(common_dir(&f).join("shallow"), format!("{base}\n")).unwrap();
            f.done();
            let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
            assert_eq!(
                output.status.code(),
                Some(i32::from(u8::from(ReviewExit::DiffFailed)))
            );
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(said.contains("git merge-base exited"), "{said}");
            assert!(!said.contains("from the shared clone failed"), "{said}");
            assert!(f.calls().is_empty(), "{:?}", f.calls());
        }

        #[test]
        fn a_base_with_no_history_in_common_with_the_head_exits_three() {
            let f = fixture();
            let lone = git(
                &f.ws,
                &[
                    "commit-tree",
                    &format!("{}^{{tree}}", base(&f)),
                    "-m",
                    "lone",
                ],
            );
            f.done();
            let output = child(&f, "prepare", &with_base(&f, &lone), &tree(&f));
            assert_eq!(
                output.status.code(),
                Some(i32::from(u8::from(ReviewExit::DiffFailed)))
            );
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(said.contains("git merge-base exited"), "{said}");
            assert!(!said.contains("from the shared clone failed"), "{said}");
            assert!(f.calls().is_empty(), "{:?}", f.calls());
        }

        #[test]
        fn every_git_call_runs_in_the_round_folder_with_no_token_and_one_fetch_reads_the_clone() {
            let f = fixture();
            f.done();
            f.canned("review.diff", "");
            let log = wrap_git(&f);
            let base = base(&f);
            let folder = folder(&f);
            let (code, said) = children(&f, &with_base(&f, &base), &folder.join("tree"));
            assert_eq!(code, Some(0), "{said}");
            assert_eq!(f.subs(), ["pr-state", "review", "pr-state", "post"]);
            let lines = logged(&log);
            let text = fs::read_to_string(&log).unwrap();
            let folder = real(&folder);
            let repo = format!("{folder}/repo");
            for line in &lines {
                assert!(line[0].starts_with(&folder), "{line:?}");
                assert_eq!(line[1..4], ["unset", "unset", "unset"], "{line:?}");
            }
            assert!(
                lines
                    .iter()
                    .any(|l| l[6].starts_with("diff ") && l[0] == format!("{folder}/tree")),
                "{text}"
            );
            let fetches = fetches(&lines);
            assert_eq!(fetches.len(), 1, "{text}");
            let fetch = fetches[0];
            assert_eq!(fetch[0], repo);
            assert_eq!((fetch[4].as_str(), fetch[5].as_str()), ("file", "1"));
            assert!(
                fetch[6].ends_with(&format!(
                    " fetch --no-tags {} {base} {}",
                    real(&f.ws),
                    f.head
                )),
                "{}",
                fetch[6]
            );
            for line in lines.iter().filter(|l| !l[6].contains(" fetch ")) {
                assert_eq!(
                    (line[4].as_str(), line[5].as_str()),
                    ("https", "1"),
                    "{line:?}"
                );
            }
            let init = lines
                .iter()
                .find(|l| l[6].contains(" init "))
                .unwrap_or_else(|| panic!("{text}"));
            assert_eq!(init[0], folder);
            assert!(init[6].contains(" --template= "), "{}", init[6]);
            assert!(
                lines
                    .iter()
                    .any(|l| l[6].contains(" worktree add --detach ")),
                "{text}"
            );
        }

        #[test]
        fn a_stored_head_the_clean_repo_lacks_is_fetched_from_the_clone_by_a_second_fetch() {
            let missing = "0123456789abcdef0123456789abcdef01234567";
            let token = "ghs_storedHeadTokenValue0123456789abcdefXYZ";
            for case in [
                "rebased away",
                "the base",
                "the head",
                "missing",
                "an option",
                "a token",
            ] {
                let f = fixture();
                let base = base(&f);
                let marker = f.stub.join("upload-pack-ran");
                let upload = f.stub.join("upload-pack");
                fs::write(
                    &upload,
                    format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
                )
                .unwrap();
                fs::set_permissions(&upload, fs::Permissions::from_mode(0o755)).unwrap();
                let stored = match case {
                    "rebased away" => git(
                        &f.ws,
                        &[
                            "commit-tree",
                            &format!("{base}^{{tree}}"),
                            "-p",
                            &base,
                            "-m",
                            "the head before a rebase",
                        ],
                    ),
                    "the base" => base.clone(),
                    "the head" => f.head.clone(),
                    "an option" => format!("--upload-pack={}", upload.display()),
                    "a token" => token.to_string(),
                    _ => missing.to_string(),
                };
                let stored = stored.as_str();
                let fetched = matches!(case, "rebased away" | "missing");
                f.done();
                f.canned(
                    "pr-state.out",
                    &json!({"round": 1, "head": stored, "findings": []}).to_string(),
                );
                let log = wrap_git(&f);
                let folder = folder(&f);
                let output = child(&f, "prepare", &with_base(&f, &base), &folder.join("tree"));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(output.status.code(), Some(0), "{stored}: {said}");
                let lines = logged(&log);
                let fetches = fetches(&lines);
                let repo = format!("{}/repo", real(&folder));
                assert!(!marker.exists(), "{stored}");
                assert!(!said.contains(token), "{said}");
                if !fetched {
                    assert_eq!(fetches.len(), 1, "{stored}: {lines:?}");
                    continue;
                }
                assert_eq!(fetches.len(), 2, "{stored}: {lines:?}");
                let second = fetches[1];
                assert_eq!(second[0], repo);
                assert_eq!(second[1..4], ["unset", "unset", "unset"]);
                assert_eq!((second[4].as_str(), second[5].as_str()), ("file", "1"));
                assert!(
                    second[6].ends_with(&format!(" fetch --no-tags {} {stored}", real(&f.ws))),
                    "{}",
                    second[6]
                );
                if stored == missing {
                    assert!(
                        said.lines()
                            .any(|l| l.contains("fetch") && l.contains(missing)),
                        "{said}"
                    );
                } else {
                    assert!(has(&folder.join("tree"), stored), "{stored}");
                }
            }
        }

        #[test]
        fn a_leftover_worktree_or_repo_is_never_reused() {
            for leftover in ["tree", "repo"] {
                let f = fixture();
                f.done();
                let left = folder(&f).join(leftover);
                fs::create_dir_all(&left).unwrap();
                fs::write(left.join("kept"), "x").unwrap();
                let (code, _) = whole(&f, &base(&f));
                assert_eq!(code, u8::from(ReviewExit::DiffFailed), "{leftover}");
                assert!(f.calls().is_empty(), "{leftover}: {:?}", f.calls());
                assert_eq!(
                    fs::read_dir(&left).unwrap().count(),
                    1,
                    "{leftover} was touched"
                );
            }
        }

        #[test]
        fn a_base_sha_and_a_clean_worktree_come_together_or_nothing_runs() {
            for mode in [Mode::Whole, Mode::Prepare, Mode::Review, Mode::Post] {
                let f = fixture();
                f.done();
                let base = base(&f);
                let tree = tree(&f);
                let relative = PathBuf::from("round/tree");
                let mut cases = vec![
                    (with_base(&f, &base), None),
                    (f.request(), Some(tree.as_path())),
                    (with_base(&f, &base), Some(relative.as_path())),
                ];
                if mode == Mode::Whole {
                    cases.push((with_base(&f, &base), Some(tree.as_path())));
                }
                for (request, tree) in cases {
                    let (code, printed) = go(&f, mode, &request, tree);
                    assert_eq!(code, u8::from(ReviewExit::NotStarted), "{mode:?} {tree:?}");
                    assert_eq!(printed, "");
                }
                assert!(f.calls().is_empty(), "{mode:?}: {:?}", f.calls());
                assert!(!tree.exists());
            }
        }

        mod git_stderr_tail {
            use super::*;

            #[test]
            fn a_failed_git_step_logs_the_end_of_its_stderr_redacted() {
                let f = fixture();
                f.done();
                let base = base(&f);
                let real_git = real_git();
                let wrapper = f.stub.join("bin").join("git");
                fs::write(
                    &wrapper,
                    format!(
                        "#!/bin/sh\ncase \" $* \" in *\" fetch \"*) printf '%s\\n' 'fatal: the base went missing at https://someone:hunter2@example.com/x.git' >&2; exit 128 ;; esac\nexec '{real_git}' \"$@\"\n"
                    ),
                )
                .unwrap();
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
                let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(i32::from(u8::from(ReviewExit::DiffFailed))),
                    "{said}"
                );
                assert!(
                    said.lines()
                        .any(|line| line.contains("git fetch exited Some(128)")
                            && line.contains(
                                "fatal: the base went missing at https://***@example.com/x.git"
                            )),
                    "{said}"
                );
                assert!(!said.contains("hunter2"), "{said}");
                assert!(said.contains("the fetch of"), "{said}");
            }

            fn failing(f: &Fixture, step: &str) {
                let real_git = real_git();
                let wrapper = f.stub.join("bin").join("git");
                fs::write(
                    &wrapper,
                    format!(
                        "#!/bin/sh\ncase \" $* \" in *\"{step}\"*) printf '%s\\n' 'warning: first' 'fatal: the step went wrong at https://someone:hunter2@example.com/x.git' >&2; exit 128 ;; esac\nexec '{real_git}' \"$@\"\n"
                    ),
                )
                .unwrap();
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
            }

            fn logged_with_its_stderr(said: &str, start: &str) -> bool {
                said.lines().any(|line| {
                    line.contains(start)
                        && line.contains(
                            "warning: first / fatal: the step went wrong at https://***@example.com/x.git",
                        )
                })
            }

            #[test]
            fn a_failed_git_diff_logs_the_end_of_its_stderr_redacted() {
                let f = fixture();
                f.done();
                let base = base(&f);
                failing(&f, " diff ");
                let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(i32::from(u8::from(ReviewExit::DiffFailed))),
                    "{said}"
                );
                assert!(
                    logged_with_its_stderr(&said, "git diff exited Some(128): "),
                    "{said}"
                );
                assert!(!said.contains("hunter2"), "{said}");
            }

            #[test]
            fn a_failed_git_branch_logs_the_end_of_its_stderr_redacted() {
                let f = fixture();
                f.done();
                let base = base(&f);
                failing(&f, " branch --force ");
                let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(i32::from(u8::from(ReviewExit::BranchFailed))),
                    "{said}"
                );
                assert!(
                    logged_with_its_stderr(&said, "git branch exited Some(128): "),
                    "{said}"
                );
                assert!(!said.contains("hunter2"), "{said}");
            }

            #[test]
            fn a_failed_git_rev_parse_logs_the_end_of_its_stderr_redacted() {
                let f = fixture();
                f.done();
                let base = base(&f);
                failing(
                    &f,
                    &format!(" rev-parse --verify --quiet {base}^{{commit}} "),
                );
                let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(i32::from(u8::from(ReviewExit::DiffFailed))),
                    "{said}"
                );
                assert!(
                    logged_with_its_stderr(&said, &format!("{base} names no commit: ")),
                    "{said}"
                );
                assert!(!said.contains("hunter2"), "{said}");
            }

            #[test]
            fn a_failed_git_step_hides_the_rounds_token_in_its_stderr() {
                let f = fixture();
                f.done();
                let base = base(&f);
                let real_git = real_git();
                let wrapper = f.stub.join("bin").join("git");
                fs::write(
                    &wrapper,
                    format!(
                        "#!/bin/sh\ncase \" $* \" in *\" diff \"*) printf '%s\\n' 'fatal: refused token-one here' >&2; exit 128 ;; esac\nexec '{real_git}' \"$@\"\n"
                    ),
                )
                .unwrap();
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
                let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(i32::from(u8::from(ReviewExit::DiffFailed))),
                    "{said}"
                );
                assert!(
                    said.lines().any(|line| line
                        .contains("git diff exited Some(128): fatal: refused [hidden] here")),
                    "{said}"
                );
                assert!(!said.contains("token-one"), "{said}");
            }

            #[test]
            fn a_failed_second_fetch_of_the_stored_head_logs_the_end_of_its_stderr_redacted_and_the_round_carries_on()
             {
                let f = fixture();
                let base = base(&f);
                let stored = git(
                    &f.ws,
                    &[
                        "commit-tree",
                        &format!("{base}^{{tree}}"),
                        "-p",
                        &base,
                        "-m",
                        "the head before a rebase",
                    ],
                );
                f.done();
                f.canned(
                    "pr-state.out",
                    &json!({"round": 1, "head": stored, "findings": []}).to_string(),
                );
                failing(&f, &format!(" {stored} "));
                let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(output.status.code(), Some(0), "{said}");
                assert!(
                    logged_with_its_stderr(&said, "git fetch exited Some(128): "),
                    "{said}"
                );
                assert!(
                    said.lines().any(|line| line.contains(&format!(
                        "the fetch of the stored head {stored} from the shared clone failed"
                    ))),
                    "{said}"
                );
                assert!(!said.contains("hunter2"), "{said}");
            }

            #[test]
            fn a_rev_parse_that_fails_quietly_keeps_its_plain_line() {
                let f = fixture();
                f.done();
                let base = base(&f);
                let real_git = real_git();
                let wrapper = f.stub.join("bin").join("git");
                fs::write(
                    &wrapper,
                    format!(
                        "#!/bin/sh\ncase \" $* \" in *\" rev-parse --verify --quiet {base}^{{commit}} \"*) exit 1 ;; esac\nexec '{real_git}' \"$@\"\n"
                    ),
                )
                .unwrap();
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
                let output = child(&f, "prepare", &with_base(&f, &base), &tree(&f));
                let said = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(i32::from(u8::from(ReviewExit::DiffFailed))),
                    "{said}"
                );
                assert!(
                    said.lines().any(
                        |line| line == format!("foundryd review-round: {base} names no commit")
                    ),
                    "{said}"
                );
            }
        }
    }

    mod result_file_round_trip {
        use foundryd::factory::gate_spend::Open;
        use foundryd::factory::review::{self as reader, Outcome, Round, Saved};

        use super::*;

        const HEAD: &str = "4f1c2d3e5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d";

        fn exits() -> Vec<ReviewExit> {
            (0..=u8::MAX)
                .filter_map(|n| ReviewExit::try_from(n).ok())
                .collect()
        }

        fn done_round() -> Posted {
            let verdict: Verdict = serde_json::from_value(json!({
                "status": "done",
                "round": 3,
                "score": 5,
                "head": HEAD,
                "counts": {"blocker": 0, "action": 0, "settled": 1},
                "findings": [],
            }))
            .unwrap();
            summary(&verdict, u8::from(ReviewExit::Done), URL)
        }

        fn open_round() -> Posted {
            let verdict: Verdict = serde_json::from_value(json!({
                "status": "open",
                "round": 3,
                "score": 3,
                "head": HEAD,
                "findings": [
                    {"id": "F1", "severity": "blocker", "status": "open", "title": "two lines", "fix": "do this", "sites": [{"file": "src/a.rs", "line": 12}]},
                    {"id": "F2", "severity": "action", "status": "open", "title": "no site", "fix": "add one"},
                    {"id": "F3", "severity": "action", "status": "settled", "title": "kept", "fix": "none"},
                ],
            }))
            .unwrap();
            summary(&verdict, u8::from(ReviewExit::Open), URL)
        }

        fn saved(status: &str, score: &str, open: (u64, u64), ids: &[&str]) -> Saved {
            Saved {
                status: status.to_string(),
                round: 3,
                score: score.to_string(),
                head: HEAD.to_string(),
                open: Open {
                    blockers: open.0,
                    actions: open.1,
                    ids: ids.iter().map(|id| (*id).to_string()).collect(),
                },
                settled: 1,
                comment: URL.to_string(),
            }
        }

        fn states() -> Vec<Option<String>> {
            let state: State = serde_json::from_value(json!({
                "round": 2,
                "head": HEAD,
                "findings": [{"severity": "action", "status": "settled"}],
            }))
            .unwrap();
            vec![None, Some(state_line(None)), Some(state_line(Some(&state)))]
        }

        fn expected(exit: ReviewExit, round: Option<&str>, findings: &[String]) -> Option<Outcome> {
            let last = match round {
                Some("done") => Some(saved("done", "5", (0, 0), &[])),
                Some(_) => Some(saved("open", "3", (1, 1), &["F1", "F2"])),
                None => None,
            };
            match exit {
                ReviewExit::HandedOff => Some(Outcome::HandedOff),
                ReviewExit::FileChanged => Some(Outcome::FileChanged),
                ReviewExit::NoChange => Some(Outcome::NoChange),
                ReviewExit::Done => last.filter(|_| round == Some("done")).map(Outcome::Pass),
                ReviewExit::Open => {
                    last.filter(|_| round == Some("open"))
                        .map(|saved| Outcome::Findings {
                            saved,
                            findings: findings.to_vec(),
                        })
                }
                ReviewExit::NotStarted
                | ReviewExit::DiffFailed
                | ReviewExit::StateFailed
                | ReviewExit::BranchFailed
                | ReviewExit::ReviewFailed
                | ReviewExit::PostFailed
                | ReviewExit::TimedOut
                | ReviewExit::WriteFailed
                | ReviewExit::Incomplete
                | ReviewExit::Stale => Some(Outcome::CouldNotRun { saved: last }),
            }
        }

        #[test]
        fn the_codes_are_one_table_of_fifteen_distinct_values() {
            let mut sorted: Vec<u8> = exits().into_iter().map(u8::from).collect();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), 15);
            assert_eq!(
                (
                    u8::from(ReviewExit::Done),
                    u8::from(ReviewExit::Open),
                    u8::from(ReviewExit::Stale)
                ),
                (0, 10, 15)
            );
        }

        #[test]
        fn every_file_the_writer_renders_is_read_to_the_outcome_its_code_names() {
            let round = Round {
                gated: HEAD,
                head: HEAD,
                state_must_name: None,
                arbiter_settled: 0,
            };
            for exit in exits() {
                let code = u8::from(exit);
                for state in states() {
                    let rounds = [
                        (None, Vec::new(), None),
                        (Some("done"), Vec::new(), Some(done_round().last)),
                        {
                            let open = open_round();
                            assert_eq!(open.findings.len(), 2);
                            (Some("open"), open.findings, Some(open.last))
                        },
                    ];
                    for (status, findings, last) in rounds {
                        let ended = Ended {
                            code,
                            state: state.clone(),
                            findings: findings.clone(),
                            last,
                        };
                        let text = ended.render(HEAD);
                        let file = reader::parse(text.as_bytes())
                            .unwrap_or_else(|| panic!("does not parse: {text}"));
                        assert_eq!(file.exit, i64::from(code), "{text}");
                        assert_eq!(file.findings, findings, "{text}");
                        assert_eq!(
                            reader::verdict(text.as_bytes(), &round),
                            expected(exit, status, &findings),
                            "{text}"
                        );
                    }
                }
            }
        }

        #[test]
        fn the_review_step_writes_what_it_reads_back() {
            for exit in exits() {
                let code = u8::from(exit);
                let text = format!("{COMMIT_LINE}{HEAD}\n{EXIT_LINE}{code}\n");
                assert_eq!(parse_reviewed(&text, HEAD), Some(code));
                assert_eq!(Ended::before_state(code).render(HEAD), text);
                let file = reader::parse(text.as_bytes()).unwrap();
                assert_eq!((file.commit.as_str(), file.exit), (HEAD, i64::from(code)));
            }
        }
    }

    mod review_progress {
        use foundryd::factory::config::Limits;
        use foundryd::factory::gate_spend::{Event, Open, Stuck, Tally};
        use foundryd::factory::review::{self as reader, Outcome, Round};

        use super::*;

        const HEAD: &str = "4f1c2d3e5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d";

        fn limits() -> Limits {
            Limits {
                minutes: 180,
                gate_retries: 2,
                checks_minutes: 30,
                interruption_resumes: 2,
                review_rounds: 10,
                stuck_rounds: 0,
                stuck_window_hours: 24,
            }
        }

        fn finding(id: &str, severity: &str, status: &str, title: &str) -> Value {
            json!({
                "id": id,
                "severity": severity,
                "status": status,
                "title": title,
                "fix": "fix it",
                "sites": [{"file": "crates/foundryd/src/lib.rs", "line": 7}],
            })
        }

        fn opened(round: u64, findings: Value) -> Open {
            let state: State = serde_json::from_value(json!({
                "round": round,
                "head": HEAD,
                "findings": findings,
                "score": 4,
                "status": "open",
                "comment": URL,
            }))
            .unwrap();
            let posted = saved_summary(&state).unwrap();
            assert_eq!(posted.code, u8::from(ReviewExit::Open));
            let text = Ended {
                code: posted.code,
                state: None,
                findings: posted.findings,
                last: Some(posted.last),
            }
            .render(HEAD);
            let round = Round {
                gated: HEAD,
                head: HEAD,
                state_must_name: None,
                arbiter_settled: 0,
            };
            match reader::verdict(text.as_bytes(), &round) {
                Some(Outcome::Findings { saved, .. }) => saved.open,
                other => panic!("{other:?} from {text}"),
            }
        }

        fn second_round(first: Value, second: Value) -> Option<Stuck> {
            rounds_after(first, vec![second])[0]
        }

        fn rounds_after(first: Value, later: Vec<Value>) -> Vec<Option<Stuck>> {
            let mut tally = Tally::default();
            let limits = limits();
            assert_eq!(
                tally
                    .spend(Event::ReviewOpen(opened(1, first)), &limits)
                    .stuck,
                None
            );
            later
                .into_iter()
                .zip(2..)
                .map(|(findings, round)| {
                    tally
                        .spend(Event::ReviewOpen(opened(round, findings)), &limits)
                        .stuck
                })
                .collect()
        }

        #[test]
        fn a_finding_review_gate_rewords_keeps_its_id_and_a_new_one_takes_the_next() {
            let first = opened(
                1,
                json!([
                    finding(
                        "f1",
                        "action",
                        "open",
                        "Orphaned wind-up records session ended and finishes the run without ending an unlisted…"
                    ),
                    finding(
                        "f2",
                        "nit",
                        "open",
                        "A cut-short orphan wind-up leaves reconcile-session-ended that a later stop of the run…"
                    ),
                ]),
            );
            let second = opened(
                2,
                json!([
                    finding(
                        "f1",
                        "action",
                        "open",
                        "Session still recorded as ended with no end call when the fleet doesn't list it yet"
                    ),
                    finding(
                        "f2",
                        "action",
                        "open",
                        "Stale reconcile-session-ended marker skips ending a later session after the run resumes"
                    ),
                    finding(
                        "f3",
                        "action",
                        "open",
                        "No test reaches machine_gone on the unlisted-workspace wind-up branch"
                    ),
                ]),
            );
            assert_eq!(first.ids, ["f1"]);
            assert_eq!(second.ids, ["f1", "f2", "f3"]);
        }

        #[test]
        fn real_second_rounds_that_fixed_findings_and_raised_as_many_new_ones_are_sent_back() {
            let pr_1431 = second_round(
                json!([
                    finding(
                        "f1",
                        "action",
                        "open",
                        "One unreadable account row fails the whole /api/state and closes every events socket"
                    ),
                    finding(
                        "f2",
                        "action",
                        "open",
                        "AccountStatus and Provider have no #[serde(other)] fallback, and no test reads a later…"
                    ),
                    finding(
                        "f3",
                        "nit",
                        "open",
                        "Accounts are re-read and decoded on every uncached store revision, not when factory_at…"
                    ),
                    finding(
                        "f4",
                        "nit",
                        "open",
                        "Spec's account record field list leaves out owner, default_login and at_limit"
                    ),
                ]),
                json!([
                    finding(
                        "f1",
                        "action",
                        "fixed",
                        "One unreadable account row fails the whole /api/state and closes every events socket"
                    ),
                    finding(
                        "f2",
                        "action",
                        "fixed",
                        "AccountStatus and Provider have no #[serde(other)] fallback, and no test reads a later…"
                    ),
                    finding(
                        "f3",
                        "nit",
                        "fixed",
                        "Accounts are re-read and decoded on every uncached store revision, not when factory_at…"
                    ),
                    finding(
                        "f4",
                        "nit",
                        "fixed",
                        "Spec's account record field list leaves out owner, default_login and at_limit"
                    ),
                    finding(
                        "f5",
                        "action",
                        "open",
                        "An incoming account's unknown status/provider is stored as \"unknown\", and the real value…"
                    ),
                    finding(
                        "f6",
                        "action",
                        "open",
                        "accounts() writes the warn memo while its SELECT is still stepping, which the store…"
                    ),
                    finding(
                        "f7",
                        "nit",
                        "open",
                        "warn_unreadable_account copies warn_unreadable_host_run except for the table name and text"
                    ),
                ]),
            );
            let pr_1409 = second_round(
                json!([
                    finding(
                        "f1",
                        "action",
                        "open",
                        "With no GitHub App, the posted-5/5 check trusts any comment by the project login the…"
                    ),
                    finding(
                        "f2",
                        "nit",
                        "open",
                        "Pass check uses the poster named at settle time, not the one that posted the round"
                    ),
                    finding(
                        "f4",
                        "action",
                        "open",
                        "Spec still says ready comes from three artifacts and 'the result file only', yet adds a…"
                    ),
                ]),
                json!([
                    finding(
                        "f1",
                        "action",
                        "open",
                        "With a login poster, a same-user process can post the comment that confirms a forged 5/5"
                    ),
                    finding(
                        "f2",
                        "action",
                        "open",
                        "Expected poster is resolved at settle time, not taken from the round that posted"
                    ),
                    finding(
                        "f4",
                        "action",
                        "fixed",
                        "Spec still says ready comes from three artifacts and 'the result file only', yet adds a…"
                    ),
                ]),
            );
            assert_eq!((pr_1431, pr_1409), (None, None));
        }

        #[test]
        fn the_same_findings_raised_a_third_time_in_new_words_stick_for_no_progress() {
            let first = json!([
                finding(
                    "f1",
                    "action",
                    "open",
                    "With no GitHub App, the posted-5/5 check trusts any comment by the project login the…"
                ),
                finding(
                    "f2",
                    "action",
                    "open",
                    "Pass check uses the poster named at settle time, not the one that posted the round"
                ),
            ]);
            let second = json!([
                finding(
                    "f2",
                    "action",
                    "open",
                    "Expected poster is resolved at settle time, not taken from the round that posted"
                ),
                finding(
                    "f1",
                    "action",
                    "open",
                    "With a login poster, a same-user process can post the comment that confirms a forged 5/5"
                ),
            ]);
            assert_eq!(
                rounds_after(first.clone(), vec![second, first]),
                [None, Some(Stuck::ReviewNoProgress)]
            );
        }
    }
}
