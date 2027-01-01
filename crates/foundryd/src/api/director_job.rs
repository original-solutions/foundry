use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{BufRead as _, BufReader, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use axum::Json;
use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse as _, Response};
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use serde::Deserialize;
use serde_json::Value;

use super::factory::{Sent, one_word, read_fields, start_refused};
use super::session_job::write_new;
use super::{Api, ApiError, blocking, carry, error, on_store, unprocessable};
use crate::factory::director_thread::message::{MessageAsk, MessageRead, marked};
use crate::factory::director_thread::sessions::{
    LastMessages, ThreadFile, ThreadKind, ThreadRead, ThreadSession, ThreadStart, ThreadState,
    ThreadTranscript, conversation_folder, thread_folder,
};
use crate::factory::messages::Message;
use crate::private_folder;
use crate::secrets::redact;
use crate::sessions::factory::{
    SendRefused, ThreadLook, ThreadSessionKind, ThreadSessionStart, ThreadStanding,
};
use crate::sessions::told::{Heard, Tell};
use crate::tail::tail_bytes;

const WORKSPACE: &str = "workspace";
const WORKSPACE_WRITING: &str = ".workspace.part";
const NAME_LIMIT: usize = 255;
const HIDDEN: &str = "***";
const LAST_MESSAGE_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
struct StartAsk {
    #[serde(default)]
    workspace: Option<WorkspaceId>,
    start: ThreadStart,
}

#[derive(Deserialize)]
struct SendAsk {
    session: ThreadSession,
    files: Vec<ThreadFile>,
    line: String,
}

#[derive(Deserialize)]
struct ReadAsk {
    session: ThreadSession,
}

#[derive(Deserialize)]
struct LastMessagesAsk {
    sessions: Vec<SessionId>,
}

#[derive(Deserialize)]
struct EndAsk {
    kind: ThreadKind,
    workspace: WorkspaceId,
    #[serde(default)]
    session: Option<SessionId>,
}

pub(super) async fn start(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let StartAsk { workspace, start } = read_fields(body, "start and, for a hand-off, workspace")?;
    if machine != api.peers.me() {
        return Ok(carry::misdirected(machine));
    }
    one_word("an effort", &start.effort)?;
    let line = one_line(start.line)?;
    check_files(&start.files)?;
    let effort = start.effort;
    let place = match (start.kind, workspace) {
        (ThreadKind::Conversation, _) => None,
        (ThreadKind::HandOff, Some(workspace)) => Some(workspace),
        (ThreadKind::HandOff, None) => {
            return Err(unprocessable("a hand-off names its workspace".to_owned()));
        }
    };
    let (api, files) = (api.clone(), start.files);
    let session = tokio::spawn(async move {
        let _turn = api.thread_turns.lock().await;
        let files = hidden(&api, files).await?;
        match place {
            None => start_conversation(&api, effort, &files, &line).await,
            Some(workspace) => start_hand_off(&api, workspace, effort, &files, &line).await,
        }
    })
    .await
    .map_err(|_| failed("the start did not finish".to_owned()))??;
    Ok((StatusCode::CREATED, Json(session)).into_response())
}

async fn start_conversation(
    api: &Api,
    effort: String,
    files: &[ThreadFile],
    line: &str,
) -> Result<ThreadSession, ApiError> {
    let folder = conversation(api);
    make_folder(&folder, private_folder::make)
        .await
        .map_err(unwritten)?;
    let workspace = conversation_workspace(&folder).await.map_err(unwritten)?;
    api.sessions.end_threads_in(workspace).await?;
    clear(&folder).await.map_err(unwritten)?;
    write_files(&folder, files).await?;
    open(
        api,
        ThreadKind::Conversation,
        workspace,
        &folder,
        effort,
        line,
    )
    .await
}

async fn start_hand_off(
    api: &Api,
    workspace: WorkspaceId,
    effort: String,
    files: &[ThreadFile],
    line: &str,
) -> Result<ThreadSession, ApiError> {
    let folder = hand_off_folder(api, workspace);
    make_folder(&hand_offs(api), private_folder::make)
        .await
        .map_err(unwritten)?;
    make_folder(&folder, private_folder::make_new)
        .await
        .map_err(unwritten)?;
    let opened = async {
        write_files(&folder, files).await?;
        open(api, ThreadKind::HandOff, workspace, &folder, effort, line).await
    }
    .await;
    if opened.is_err()
        && let Err(error) = remove_folder(&folder).await
    {
        tracing::warn!("director hand-off: the folder of a start that failed stays: {error}");
    }
    opened
}

async fn open(
    api: &Api,
    kind: ThreadKind,
    workspace: WorkspaceId,
    folder: &Path,
    effort: String,
    line: &str,
) -> Result<ThreadSession, ApiError> {
    let start = ThreadSessionStart {
        kind: match kind {
            ThreadKind::Conversation => ThreadSessionKind::Conversation,
            ThreadKind::HandOff => ThreadSessionKind::HandOff,
        },
        effort,
    };
    let session = api
        .sessions
        .start_thread_session(workspace, folder, start, line)
        .await
        .map_err(start_refused)?;
    Ok(ThreadSession {
        kind,
        machine: api.peers.me(),
        workspace,
        session,
    })
}

pub(super) async fn send(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let SendAsk {
        session,
        files,
        line,
    } = read_fields(body, "session, files and line")?;
    if let Some(answer) = elsewhere(api, machine, session.machine) {
        return Ok(answer);
    }
    let line = one_line(line)?;
    check_files(&files)?;
    let _turn = api.thread_turns.lock().await;
    match look(api, session.session).await?.standing {
        ThreadStanding::Rest => {}
        ThreadStanding::Working => {
            return Ok(error(
                StatusCode::CONFLICT,
                "the session is at work".to_owned(),
            ));
        }
        ThreadStanding::Ended(reason) => return Ok(error(StatusCode::GONE, reason)),
    }
    let folder = match session.kind {
        ThreadKind::Conversation => conversation(api),
        ThreadKind::HandOff => hand_off_folder(api, session.workspace),
    };
    let files = hidden(api, files).await?;
    write_files(&folder, &files).await?;
    let sent = api
        .sessions
        .send_factory(session.session, Message { line, body: None }, None)
        .await;
    match sent {
        Ok(_) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(refused @ SendRefused::NotIdle) => Ok(error(StatusCode::CONFLICT, refused.to_string())),
        Err(refused @ SendRefused::NoSuchSession) => {
            Ok(error(StatusCode::GONE, refused.to_string()))
        }
        Err(refused) => Err(failed(refused.to_string())),
    }
}

pub(super) async fn read(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let ReadAsk { session } = read_fields(body, "session")?;
    if let Some(answer) = elsewhere(api, machine, session.machine) {
        return Ok(answer);
    }
    let ThreadLook {
        standing,
        turn,
        text,
    } = look(api, session.session).await?;
    let text = text.unwrap_or_default();
    let held = match standing {
        ThreadStanding::Rest => Held::Last,
        ThreadStanding::Working | ThreadStanding::Ended(_) => Held::Anywhere,
    };
    let path = api.sessions.transcript(session.session);
    let transcript = match path.clone() {
        Some(path) => {
            let (last, hide) = (text.clone(), api.sessions.hides());
            tokio::task::spawn_blocking(move || transcript_at(Path::new(&path), &last, held, &hide))
                .await
                .map_err(|_| failed("the transcript's read did not finish".to_owned()))?
        }
        None => None,
    };
    let state = match standing {
        ThreadStanding::Working => ThreadState::Working,
        ThreadStanding::Rest => ThreadState::Rest { turn, text },
        ThreadStanding::Ended(reason) => ThreadState::Ended { reason },
    };
    Ok(Json(ThreadRead {
        state,
        path,
        transcript,
    })
    .into_response())
}

pub(super) async fn end(api: &Api, machine: MachineId, body: &Bytes) -> Result<Response, ApiError> {
    let EndAsk {
        kind,
        workspace,
        session,
    } = read_fields(body, "kind, workspace and session")?;
    if machine != api.peers.me() {
        return Ok(carry::misdirected(machine));
    }
    if kind == ThreadKind::Conversation && session.is_none() {
        return Err(unprocessable(
            "the end of a conversation names its session".to_owned(),
        ));
    }
    let api = api.clone();
    tokio::spawn(async move {
        let _turn = api.thread_turns.lock().await;
        if let Some(session) = session {
            if !api.sessions.holds_thread(session).await? {
                return Err(no_threads(session));
            }
            api.sessions.end_thread_session(session).await?;
        }
        match kind {
            ThreadKind::Conversation => Ok(()),
            ThreadKind::HandOff => end_hand_off(&api, workspace).await,
        }
    })
    .await
    .map_err(|_| failed("the end did not finish".to_owned()))??;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(super) async fn last_messages(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let LastMessagesAsk { sessions } = read_fields(body, "sessions")?;
    if machine != api.peers.me() {
        return Ok(carry::misdirected(machine));
    }
    let asked = sessions.clone();
    let turns = on_store(&api.store, move |store| {
        let mut turns = BTreeMap::new();
        for session in asked {
            if let Some(turn) = store.session_turn(session)? {
                turns.insert(session, turn.turn);
            }
        }
        Ok(turns)
    })
    .await?;
    let mut briefs = api.sessions.briefs();
    let mut said = BTreeMap::new();
    for session in sessions {
        let turn = match turns.get(&session) {
            Some(turn) => api.sessions.turn_text(session, *turn).await,
            None => None,
        };
        let text = turn
            .map(|turn| turn.message)
            .filter(|text| !text.is_empty())
            .or_else(|| briefs.remove(&session).and_then(|brief| brief.said));
        if let Some(text) = text {
            said.insert(session, text);
        }
    }
    let hide = api.sessions.hides();
    let messages = blocking(move || {
        said.into_iter()
            .map(|(session, text)| (session, end_of(&hide(&text))))
            .collect()
    })
    .await?;
    Ok(Json(LastMessages { messages }).into_response())
}

pub(super) async fn message(
    api: &Api,
    machine: MachineId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let ask: MessageAsk = read_fields(body, "key, session and text")?;
    if machine != api.peers.me() {
        return Ok(carry::misdirected(machine));
    }
    let heard = api
        .sessions
        .tell(Tell {
            key: ask.key,
            session: ask.session,
            text: marked(&ask.text),
            answer: ask.answer,
            send: ask.send,
        })
        .await
        .map_err(|error| failed(error.to_string()))?;
    let read = match heard {
        Heard::Waiting(reason) => MessageRead::Waiting { reason },
        Heard::Typed => MessageRead::Typed,
        Heard::Sent => MessageRead::Sent,
        Heard::Answered(text) => {
            let hide = api.sessions.hides();
            let text = blocking(move || end_of(&hide(&text))).await?;
            MessageRead::Answered { text }
        }
        Heard::Refused(reason) => MessageRead::Refused { reason },
        Heard::Dropped => MessageRead::Dropped,
        Heard::Unsure(reason) => MessageRead::Unsure { reason },
    };
    Ok(Json(read).into_response())
}

fn end_of(text: &str) -> String {
    let kept = tail_bytes(text, LAST_MESSAGE_BYTES);
    match text.len() - kept.len() {
        0 => text.to_owned(),
        left_out => format!("[the first {left_out} bytes are left out]\n{kept}"),
    }
}

async fn end_hand_off(api: &Api, workspace: WorkspaceId) -> Result<(), ApiError> {
    let folder = hand_off_folder(api, workspace);
    if !tokio::fs::try_exists(&folder).await.map_err(unwritten)? {
        return Ok(());
    }
    api.sessions.end_threads_in(workspace).await?;
    remove_folder(&folder).await.map_err(unwritten)
}

async fn look(api: &Api, session: SessionId) -> Result<ThreadLook, ApiError> {
    api.sessions
        .thread_look(session)
        .await?
        .ok_or_else(|| no_threads(session))
}

fn no_threads(session: SessionId) -> ApiError {
    ApiError::NotFound(format!("session {session} is no Director thread's"))
}

fn elsewhere(api: &Api, machine: MachineId, session: MachineId) -> Option<Response> {
    let me = api.peers.me();
    [machine, session]
        .into_iter()
        .find(|named| *named != me)
        .map(carry::misdirected)
}

fn failed(reason: String) -> ApiError {
    ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, redact(&reason))
}

fn unwritten(error: std::io::Error) -> ApiError {
    failed(format!(
        "the session's folder cannot be made ready: {error}"
    ))
}

fn one_line(line: String) -> Result<String, ApiError> {
    Ok(Sent { line, body: None }.checked()?.line)
}

fn check_files(files: &[ThreadFile]) -> Result<(), ApiError> {
    let mut names = HashSet::new();
    for file in files {
        if !is_plain_name(&file.name) || !names.insert(&file.name) {
            return Err(unprocessable(
                "each file has a plain name of its own, with no folder in it".to_owned(),
            ));
        }
        if file.text.contains('\0') {
            return Err(unprocessable("a file's text has no NUL".to_owned()));
        }
    }
    Ok(())
}

fn is_plain_name(name: &str) -> bool {
    (1..=NAME_LIMIT).contains(&name.len())
        && !name.starts_with('.')
        && !name.eq_ignore_ascii_case(WORKSPACE)
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
}

async fn hidden(api: &Api, files: Vec<ThreadFile>) -> Result<Vec<ThreadFile>, ApiError> {
    let (names, texts): (Vec<String>, Vec<String>) =
        files.into_iter().map(|file| (file.name, file.text)).unzip();
    let texts = api.sessions.hidden_texts(texts).await?;
    Ok(names
        .into_iter()
        .zip(texts)
        .map(|(name, text)| ThreadFile { name, text })
        .collect())
}

fn conversation(api: &Api) -> PathBuf {
    conversation_folder(api.workspaces.data_dir())
}

fn hand_offs(api: &Api) -> PathBuf {
    thread_folder(api.workspaces.data_dir()).join("hand-off")
}

fn hand_off_folder(api: &Api, workspace: WorkspaceId) -> PathBuf {
    hand_offs(api).join(workspace.to_string())
}

async fn make_folder(folder: &Path, make: fn(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let folder = folder.to_path_buf();
    tokio::task::spawn_blocking(move || make(&folder)).await?
}

async fn remove_folder(folder: &Path) -> std::io::Result<()> {
    crate::removal::gone(tokio::fs::remove_dir_all(folder).await)
}

async fn conversation_workspace(folder: &Path) -> std::io::Result<WorkspaceId> {
    let path = folder.join(WORKSPACE);
    match tokio::fs::read(&path).await {
        Ok(kept) => {
            let kept = String::from_utf8_lossy(&kept).trim().parse();
            if let Ok(id) = kept {
                return Ok(WorkspaceId(id));
            }
            tracing::warn!("the Director conversation's workspace file holds no id; a new one");
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let made = WorkspaceId::random();
    let writing = folder.join(WORKSPACE_WRITING);
    tokio::task::spawn_blocking(move || {
        let mut file = File::create(&writing)?;
        file.write_all(made.to_string().as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&writing, &path)
    })
    .await??;
    Ok(made)
}

async fn clear(folder: &Path) -> std::io::Result<()> {
    let mut entries = tokio::fs::read_dir(folder).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_name() == WORKSPACE {
            continue;
        }
        if entry.file_type().await?.is_dir() {
            tokio::fs::remove_dir_all(entry.path()).await?;
        } else {
            tokio::fs::remove_file(entry.path()).await?;
        }
    }
    Ok(())
}

async fn write_files(folder: &Path, files: &[ThreadFile]) -> Result<(), ApiError> {
    for file in files {
        write_new(folder, &file.name, file.text.as_bytes())
            .await
            .map_err(failed)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Held {
    Last,
    Anywhere,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    subtype: Option<String>,
    #[serde(default, rename = "isSidechain")]
    sidechain: bool,
}

#[derive(Deserialize)]
struct Said {
    message: SaidMessage,
}

#[derive(Deserialize)]
struct SaidMessage {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    content: Value,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
}

impl Usage {
    fn tokens(&self) -> u64 {
        [
            self.input_tokens,
            self.cache_creation_input_tokens,
            self.cache_read_input_tokens,
            self.output_tokens,
        ]
        .into_iter()
        .flatten()
        .fold(0, u64::saturating_add)
    }
}

#[derive(Default)]
struct Spoken {
    id: Option<String>,
    texts: Vec<String>,
}

impl Spoken {
    fn is(&self, last: &LastTurn, hide: &dyn Fn(&str) -> String) -> bool {
        let whole = self.texts.join("\n\n");
        [Some(whole.as_str()), self.texts.last().map(String::as_str)]
            .into_iter()
            .flatten()
            .any(|text| last.is(text, hide))
    }
}

struct LastTurn {
    text: String,
    before_hidden: Option<String>,
}

impl LastTurn {
    fn new(text: &str) -> Option<Self> {
        let text = unspaced(text);
        let before_hidden = text.split_once(HIDDEN).map(|(before, _)| before.to_owned());
        (!text.is_empty()).then_some(Self {
            text,
            before_hidden,
        })
    }

    fn is(&self, said: &str, hide: &dyn Fn(&str) -> String) -> bool {
        let plain = unspaced(said);
        plain == self.text
            || self
                .before_hidden
                .as_ref()
                .is_some_and(|before| plain.starts_with(before))
                && unspaced(&hide(said)) == self.text
    }
}

fn unspaced(text: &str) -> String {
    text.split_whitespace().collect()
}

fn texts_in(content: &Value) -> impl Iterator<Item = String> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .map(str::to_owned)
}

fn transcript_at(
    path: &Path,
    last: &str,
    held: Held,
    hide: &dyn Fn(&str) -> String,
) -> Option<ThreadTranscript> {
    let last = LastTurn::new(last)?;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut lines = BufReader::new(File::open(path).ok()?);
    let (mut line, mut spoken) = (Vec::new(), Spoken::default());
    let (mut tokens, mut compacted, mut seen) = (None, false, false);
    while lines.read_until(b'\n', &mut line).ok()? > 0 {
        let entry = serde_json::from_slice::<Entry>(&line).ok();
        match entry {
            Some(entry) if entry.sidechain => {}
            Some(entry) if entry.kind == "system" => {
                compacted |= entry.subtype.as_deref() == Some("compact_boundary");
            }
            Some(entry) if entry.kind == "assistant" => {
                if let Ok(Said { message }) = serde_json::from_slice(&line) {
                    if message.id.is_none() || message.id != spoken.id {
                        seen |= held == Held::Anywhere && !seen && spoken.is(&last, hide);
                        spoken = Spoken {
                            id: message.id,
                            texts: Vec::new(),
                        };
                    }
                    spoken.texts.extend(texts_in(&message.content));
                    if message.model.as_deref() != Some("<synthetic>")
                        && let Some(usage) = message.usage
                    {
                        tokens = Some(usage.tokens());
                    }
                }
            }
            _ => {}
        }
        line.clear();
    }
    if !(seen || spoken.is(&last, hide)) {
        return None;
    }
    Some(ThreadTranscript {
        tokens: tokens?,
        compacted,
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director_thread {
    use std::net::SocketAddr;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tempfile::TempDir;

    use crate::api::{Api, factory};
    use crate::factory::director_thread::sessions::{
        ThreadKind, ThreadRead, ThreadSession, ThreadState, ThreadTranscript,
    };
    use crate::factory::messages::{LINE_LIMIT, Message};
    use crate::secrets::{MemorySecrets, Secrets};
    use crate::sessions::factory::ArbiterStart;
    use crate::sessions::{Config, Sessions};
    use crate::store::Store;
    use crate::sync::{Conn, Dialer, Peers};
    use crate::terminals::Terminals;
    use crate::workspaces::Workspaces;

    const WAIT: Duration = Duration::from_secs(20);
    const SECRET: &str = "gw-key-madeUp0123456789";
    const LINE: &str = "Read note-1.txt in this folder and answer it.";
    const NEXT: &str = "Read note-2.txt in this folder and answer it.";
    const ENTRY: &str = r#"{"type":"assistant","isSidechain":false,"message":{"id":"m1","model":"claude-fable-5-2","content":[{"type":"text","text":"the answer"}],"usage":{"input_tokens":3,"cache_creation_input_tokens":40,"cache_read_input_tokens":500,"output_tokens":6000}}}"#;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    fn built(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let path = exe.parent().and_then(Path::parent).unwrap().join(name);
        assert!(path.exists(), "{} is not built", path.display());
        path
    }

    struct Fx {
        data: TempDir,
        _home: TempDir,
        _git_home: TempDir,
        me: MachineId,
        api: Api,
        server: tokio::task::JoinHandle<()>,
    }

    impl Fx {
        async fn new(script: &str) -> Fx {
            Fx::over(script, built("foundry-holder")).await
        }

        async fn over(script: &str, holder: PathBuf) -> Fx {
            let data = tempfile::Builder::new()
                .prefix("dj")
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            let file = data.path().join("script.yaml");
            let transcript = data.path().join("t.jsonl");
            std::fs::write(&file, script.replace("$T", &transcript.to_string_lossy())).unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(data.path().join("foundry.db")).unwrap(),
            ));
            let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder));
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let home = tempfile::tempdir().unwrap();
            let git_home = tempfile::tempdir().unwrap();
            let config = Config {
                claude: [
                    &built("foundry-fake-agent").to_string_lossy(),
                    "--script",
                    &file.to_string_lossy(),
                ]
                .map(str::to_owned)
                .to_vec(),
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude_json: home.path().join(".claude.json"),
                hook_port: listener.local_addr().unwrap().port(),
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                sandbox: None,
            };
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(crate::secrets::GATEWAY, SECRET).unwrap();
            let sessions = Arc::new(
                Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
                    .with_git_home(git_home.path().to_path_buf())
                    .with_secrets(secrets),
            );
            let router = sessions.router();
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let server = tokio::spawn(async move {
                axum::serve(
                    listener,
                    router.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                .unwrap();
            });
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let workspaces = Arc::new(Workspaces::new(
                me,
                store.clone(),
                data.path(),
                terminals.clone(),
            ));
            let api = Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
            Fx {
                data,
                _home: home,
                _git_home: git_home,
                me,
                api,
                server,
            }
        }

        async fn call(&self, call: &str, body: Value) -> (u16, String) {
            let path = format!("/api/machines/{}/director-thread/{call}", self.me);
            let answer = factory::call(&self.api, &path, body.to_string().as_bytes())
                .await
                .unwrap();
            (
                answer.status,
                String::from_utf8_lossy(&answer.body).into_owned(),
            )
        }

        async fn started(&self, body: Value) -> ThreadSession {
            let (status, said) = self.call("start", body).await;
            assert_eq!(status, 201, "{said}");
            serde_json::from_str(&said).unwrap()
        }

        async fn seen(&self, session: &ThreadSession) -> ThreadRead {
            let (status, said) = self.call("read", json!({"session": session})).await;
            assert_eq!(status, 200, "{said}");
            serde_json::from_str(&said).unwrap()
        }

        async fn until(
            &self,
            what: &str,
            session: &ThreadSession,
            holds: impl Fn(&ThreadRead) -> bool,
        ) -> ThreadRead {
            let by = Instant::now() + WAIT;
            loop {
                let seen = self.seen(session).await;
                if holds(&seen) {
                    return seen;
                }
                assert!(Instant::now() < by, "{what} did not come: {seen:?}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }

        async fn until_rest(&self, session: &ThreadSession, wanted: u64) -> ThreadRead {
            self.until(
                "the turn",
                session,
                |seen| matches!(&seen.state, ThreadState::Rest { turn, .. } if *turn == wanted),
            )
            .await
        }

        fn conversation(&self) -> PathBuf {
            self.data.path().join("director/conversation")
        }

        fn hand_offs(&self) -> Vec<String> {
            names(&self.data.path().join("director/hand-off"))
        }
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            use std::io::Write as _;
            self.server.abort();
            let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
                }
            }
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    const TURN: &str = "\
- hook: {event: SessionStart, session_id: conv-a, transcript_path: $T}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: $T}
- hook: {event: Stop, session_id: conv-a, transcript_path: $T, last_assistant_message: the answer}
- wait_line: \"Read note-2.txt\"
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: $T}
- hook: {event: Stop, session_id: conv-a, transcript_path: $T, last_assistant_message: the second answer}
- wait_input
";

    fn asked(kind: &str, files: &[(&str, &str)]) -> Value {
        let files: Vec<Value> = files
            .iter()
            .map(|(name, text)| json!({"name": name, "text": text}))
            .collect();
        json!({"kind": kind, "effort": "high", "files": files, "line": LINE})
    }

    fn conversation(files: &[(&str, &str)]) -> Value {
        json!({"start": asked("conversation", files)})
    }

    fn hand_off(workspace: WorkspaceId, files: &[(&str, &str)]) -> Value {
        json!({"workspace": workspace, "start": asked("hand-off", files)})
    }

    fn note_2(session: &ThreadSession) -> Value {
        json!({"session": session, "files": [{"name": "note-2.txt", "text": "two"}], "line": NEXT})
    }

    mod last_messages {
        use super::super::{LAST_MESSAGE_BYTES, end_of};
        use super::*;

        const SAID: &str = "\
- hook: {event: SessionStart, session_id: conv-a, transcript_path: $T}
- hook: {event: UserPromptSubmit, session_id: conv-a, transcript_path: $T}
- hook: {event: Stop, session_id: conv-a, transcript_path: $T, last_assistant_message: the key is gw-key-madeUp0123456789 here}
- wait_input
";

        #[tokio::test]
        async fn a_session_s_newest_message_is_given_with_a_known_secret_hidden() {
            let f = Fx::new(SAID).await;
            let session = f.started(conversation(&[("note-1.txt", "one")])).await;
            f.until_rest(&session, 1).await;
            let unknown = SessionId::random();
            let (status, said) = f
                .call(
                    "last-messages",
                    json!({"sessions": [session.session, unknown]}),
                )
                .await;
            assert_eq!(status, 200, "{said}");
            assert!(!said.contains(SECRET), "{said}");
            let said: Value = serde_json::from_str(&said).unwrap();
            let messages = said["messages"].as_object().unwrap();
            assert_eq!(messages.len(), 1, "{messages:?}");
            let text = messages[&session.session.to_string()].as_str().unwrap();
            assert!(
                text.starts_with("the key is ") && text.ends_with(" here"),
                "{text}"
            );
        }

        #[tokio::test]
        async fn another_machine_s_call_is_not_answered_here() {
            let f = Fx::new(SAID).await;
            let path = format!(
                "/api/machines/{}/director-thread/last-messages",
                MachineId::random()
            );
            let answer = factory::call(&f.api, &path, br#"{"sessions": []}"#).await;
            assert!(answer.is_err() || answer.unwrap().status != 200);
        }

        #[test]
        fn a_message_past_its_limit_keeps_its_end_and_says_how_much_is_left_out() {
            let whole = "a".repeat(LAST_MESSAGE_BYTES);
            assert_eq!(end_of(&whole), whole);
            assert_eq!(
                end_of(&format!("12345{whole}")),
                format!("[the first 5 bytes are left out]\n{whole}")
            );
        }
    }

    mod message {
        use super::*;

        fn ask(session: SessionId) -> Value {
            json!({"key": "k-1-0", "session": session, "text": "Rebase it.", "send": true})
        }

        #[tokio::test]
        async fn the_director_s_own_session_is_refused_in_the_answer_s_body() {
            let f = Fx::new(TURN).await;
            let session = f.started(conversation(&[("note-1.txt", "one")])).await;
            f.until_rest(&session, 1).await;
            let (status, said) = f.call("message", ask(session.session)).await;
            assert_eq!(status, 200, "{said}");
            let said: Value = serde_json::from_str(&said).unwrap();
            assert_eq!(said["state"], "refused", "{said}");
            assert!(!said["reason"].as_str().unwrap().is_empty(), "{said}");
        }

        #[tokio::test]
        async fn a_call_that_names_no_session_is_not_taken() {
            let f = Fx::new(TURN).await;
            let (status, said) = f.call("message", json!({"key": "k-1-0"})).await;
            assert_eq!(status, 422, "{said}");
        }

        #[tokio::test]
        async fn another_machine_s_call_is_not_answered_here() {
            let f = Fx::new(TURN).await;
            let path = format!(
                "/api/machines/{}/director-thread/message",
                MachineId::random()
            );
            let body = ask(SessionId::random()).to_string();
            let answer = factory::call(&f.api, &path, body.as_bytes()).await;
            assert!(answer.is_err() || answer.unwrap().status != 200);
        }
    }

    #[tokio::test]
    async fn a_machines_conversation_keeps_one_folder_and_one_workspace_id() {
        let f = Fx::new(TURN).await;
        let first = f
            .started(conversation(&[("note-1.txt", "one"), ("old.txt", "old")]))
            .await;
        assert_eq!(first.kind, ThreadKind::Conversation);
        assert_eq!(first.machine, f.me);
        assert_eq!(
            names(&f.conversation()),
            ["note-1.txt", "old.txt", "workspace"]
        );
        assert_eq!(
            std::fs::read_to_string(f.conversation().join("workspace")).unwrap(),
            first.workspace.to_string()
        );
        f.until_rest(&first, 1).await;
        let (status, said) = f
            .call(
                "end",
                json!({"kind": "conversation", "workspace": first.workspace, "session": first.session}),
            )
            .await;
        assert_eq!(status, 204, "{said}");
        assert!(f.conversation().join("workspace").exists());

        let second = f.started(conversation(&[("note-1.txt", "two")])).await;
        assert_eq!(second.workspace, first.workspace);
        assert_ne!(second.session, first.session);
        assert_eq!(names(&f.conversation()), ["note-1.txt", "workspace"]);
        assert_eq!(
            std::fs::read_to_string(f.conversation().join("note-1.txt")).unwrap(),
            "two"
        );
        assert!(
            crate::lock::lock(&f.api.store)
                .workspace(first.workspace)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_second_conversation_ends_the_one_that_still_runs() {
        let f = Fx::new(TURN).await;
        let first = f.started(conversation(&[])).await;
        f.until_rest(&first, 1).await;
        let second = f.started(conversation(&[])).await;
        f.until("the first to end", &first, |seen| {
            matches!(seen.state, ThreadState::Ended { .. })
        })
        .await;
        f.until_rest(&second, 1).await;
    }

    #[tokio::test]
    async fn two_conversations_started_at_once_leave_one_running_with_its_own_files() {
        let f = Fx::new(TURN).await;

        let (one, two) = tokio::join!(
            f.started(conversation(&[("one.txt", "one")])),
            f.started(conversation(&[("two.txt", "two")])),
        );

        assert_ne!(one.session, two.session);
        assert_eq!(one.workspace, two.workspace);
        let runs = |session: SessionId| {
            let store = crate::lock::lock(&f.api.store);
            store
                .session(session)
                .unwrap()
                .is_some_and(|record| record.is_live())
        };
        let by = Instant::now() + WAIT;
        while runs(one.session) == runs(two.session) {
            assert!(Instant::now() < by, "one of them did not end");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let kept = if runs(one.session) {
            "one.txt"
        } else {
            "two.txt"
        };
        assert_eq!(names(&f.conversation()), [kept, "workspace"]);
    }

    async fn queued_in_turn<A, B>(
        f: &Fx,
        first: impl Future<Output = A>,
        second: impl Future<Output = B>,
    ) -> (A, B) {
        let held = f.api.thread_turns.lock().await;
        let (mut first, mut second) = (std::pin::pin!(first), std::pin::pin!(second));
        let waits = Duration::from_millis(300);
        assert!(
            tokio::time::timeout(waits, &mut first).await.is_err(),
            "the first call did not wait its turn"
        );
        assert!(
            tokio::time::timeout(waits, &mut second).await.is_err(),
            "the second call did not wait its turn"
        );
        drop(held);
        tokio::join!(first, second)
    }

    #[tokio::test]
    async fn a_message_queued_behind_a_new_conversation_leaves_its_folder_alone() {
        let f = Fx::new(TURN).await;
        let old = f.started(conversation(&[("note-1.txt", "one")])).await;
        f.until_rest(&old, 1).await;

        let (new, (status, said)) = queued_in_turn(
            &f,
            f.started(conversation(&[("new.txt", "new")])),
            f.call("send", note_2(&old)),
        )
        .await;

        assert_eq!(status, 410, "{said}");
        assert_ne!(new.session, old.session);
        assert_eq!(names(&f.conversation()), ["new.txt", "workspace"]);
        f.until_rest(&new, 1).await;
    }

    #[tokio::test]
    async fn a_new_conversation_queued_behind_a_message_keeps_none_of_its_files() {
        let f = Fx::new(TURN).await;
        let old = f.started(conversation(&[("note-1.txt", "one")])).await;
        f.until_rest(&old, 1).await;

        let ((status, said), new) = queued_in_turn(
            &f,
            f.call("send", note_2(&old)),
            f.started(conversation(&[("new.txt", "new")])),
        )
        .await;

        assert_eq!(status, 204, "{said}");
        assert_ne!(new.session, old.session);
        assert_eq!(names(&f.conversation()), ["new.txt", "workspace"]);
    }

    #[tokio::test]
    async fn a_message_queued_behind_the_end_of_its_part_brings_no_folder_back() {
        let f = Fx::new(TURN).await;
        let part = f
            .started(hand_off(WorkspaceId::random(), &[("part.txt", "the part")]))
            .await;
        f.until_rest(&part, 1).await;
        let ending =
            json!({"kind": "hand-off", "workspace": part.workspace, "session": part.session});

        let ((ended, _), (status, said)) =
            queued_in_turn(&f, f.call("end", ending), f.call("send", note_2(&part))).await;

        assert_eq!(ended, 204);
        assert_eq!(status, 410, "{said}");
        assert!(f.hand_offs().is_empty());
    }

    #[tokio::test]
    async fn a_hand_off_ended_while_it_starts_leaves_no_folder_and_no_session() {
        let f = Fx::new(TURN).await;
        let workspace = WorkspaceId::random();
        let ending = async {
            while f.hand_offs().is_empty() {
                tokio::task::yield_now().await;
            }
            f.call("end", json!({"kind": "hand-off", "workspace": workspace}))
                .await
        };

        let (started, (status, said)) = tokio::join!(
            f.started(hand_off(workspace, &[("part.txt", "the part")])),
            ending,
        );

        assert_eq!(status, 204, "{said}");
        assert!(f.hand_offs().is_empty());
        f.until("the part to end", &started, |seen| {
            matches!(seen.state, ThreadState::Ended { .. })
        })
        .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_folders_are_the_daemons_own() {
        use std::os::unix::fs::PermissionsExt as _;
        let f = Fx::new(TURN).await;
        f.started(conversation(&[])).await;
        let mode = std::fs::metadata(f.conversation())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[tokio::test]
    async fn a_hand_off_part_has_a_new_folder_that_goes_when_it_ends() {
        let f = Fx::new(TURN).await;
        let (one, two) = (WorkspaceId::random(), WorkspaceId::random());
        let first = f.started(hand_off(one, &[("part.txt", "the part")])).await;
        let second = f.started(hand_off(two, &[])).await;
        assert_eq!((first.kind, first.workspace), (ThreadKind::HandOff, one));
        let folder = f
            .data
            .path()
            .join("director/hand-off")
            .join(one.to_string());
        assert_eq!(names(&folder), ["part.txt"]);
        let mut both = vec![one.to_string(), two.to_string()];
        both.sort();
        assert_eq!(f.hand_offs(), both);

        let ending =
            json!({"kind": "hand-off", "workspace": first.workspace, "session": first.session});
        for _ in 0..2 {
            let (status, said) = f.call("end", ending.clone()).await;
            assert_eq!(status, 204, "{said}");
            assert_eq!(f.hand_offs(), [two.to_string()]);
        }
        let seen = f.seen(&first).await;
        assert!(
            matches!(seen.state, ThreadState::Ended { .. }),
            "{:?}",
            seen.state
        );

        let (status, _) = f
            .call(
                "end",
                json!({"kind": "hand-off", "workspace": second.workspace}),
            )
            .await;
        assert_eq!(status, 204);
        assert!(f.hand_offs().is_empty());
        f.until(
            "the part whose session was not named to end",
            &second,
            |seen| matches!(seen.state, ThreadState::Ended { .. }),
        )
        .await;
    }

    #[tokio::test]
    async fn a_part_started_twice_for_one_workspace_leaves_the_first_as_it_was() {
        let f = Fx::new(TURN).await;
        let one = WorkspaceId::random();
        let first = f.started(hand_off(one, &[("part.txt", "the part")])).await;
        let (status, said) = f
            .call("start", hand_off(one, &[("part.txt", "another part")]))
            .await;
        assert_eq!(status, 500, "{said}");
        assert_eq!(f.hand_offs(), [one.to_string()]);
        let part = f
            .data
            .path()
            .join("director/hand-off")
            .join(one.to_string())
            .join("part.txt");
        assert_eq!(std::fs::read_to_string(part).unwrap(), "the part");
        let (status, _) = f
            .call(
                "end",
                json!({"kind": "hand-off", "workspace": first.workspace}),
            )
            .await;
        assert_eq!(status, 204);
    }

    #[tokio::test]
    async fn a_part_whose_last_turn_cannot_be_read_still_ends() {
        let f = Fx::new(TURN).await;
        let session = f
            .started(hand_off(WorkspaceId::random(), &[("part.txt", "the part")]))
            .await;
        f.until_rest(&session, 1).await;
        let own = f
            .data
            .path()
            .join("sessions")
            .join(session.session.to_string());
        let turn = own.join("turns").join("1.txt");
        std::fs::remove_file(&turn).unwrap();
        let (status, _) = f.call("read", json!({"session": session})).await;
        assert_eq!(status, 500);

        let (status, said) = f
            .call(
                "end",
                json!({"kind": "hand-off", "workspace": session.workspace, "session": session.session}),
            )
            .await;

        assert_eq!(status, 204, "{said}");
        assert!(f.hand_offs().is_empty());
        f.until("the part to end", &session, |seen| {
            matches!(seen.state, ThreadState::Ended { .. })
        })
        .await;
    }

    #[tokio::test]
    async fn a_hand_off_that_does_not_start_leaves_no_folder() {
        let f = Fx::over(TURN, PathBuf::from("/no-such-holder")).await;
        let (status, _) = f
            .call("start", hand_off(WorkspaceId::random(), &[("a.txt", "a")]))
            .await;
        assert!(status >= 400, "{status}");
        assert!(f.hand_offs().is_empty());

        let (status, _) = f
            .call(
                "start",
                json!({"start": asked("hand-off", &[("a.txt", "a")])}),
            )
            .await;
        assert_eq!(status, 422);
        assert!(f.hand_offs().is_empty());
    }

    #[tokio::test]
    async fn a_message_writes_its_files_then_types_its_line() {
        let f = Fx::new(TURN).await;
        let session = f.started(conversation(&[("note-1.txt", "one")])).await;
        f.until_rest(&session, 1).await;

        std::fs::create_dir(f.conversation().join("blocked")).unwrap();
        let (status, _) = f
            .call(
                "send",
                json!({"session": session, "files": [{"name": "blocked", "text": "x"}], "line": NEXT}),
            )
            .await;
        assert_eq!(status, 500);
        std::fs::remove_dir(f.conversation().join("blocked")).unwrap();
        assert!(matches!(
            f.seen(&session).await.state,
            ThreadState::Rest { turn: 1, .. }
        ));

        let (status, said) = f
            .call(
                "send",
                json!({"session": session, "files": [{"name": "note-2.txt", "text": "two"}], "line": NEXT}),
            )
            .await;
        assert_eq!(status, 204, "{said}");
        assert_eq!(
            std::fs::read_to_string(f.conversation().join("note-2.txt")).unwrap(),
            "two"
        );
        let seen = f.until_rest(&session, 2).await;
        assert_eq!(
            seen.state,
            ThreadState::Rest {
                turn: 2,
                text: "the second answer".into()
            }
        );
    }

    #[tokio::test]
    async fn a_read_gives_the_transcript_once_it_holds_the_last_turn() {
        let f = Fx::new(TURN).await;
        let session = f.started(conversation(&[])).await;
        let seen = f.until_rest(&session, 1).await;
        let path = f.data.path().join("t.jsonl");
        assert_eq!(
            seen.state,
            ThreadState::Rest {
                turn: 1,
                text: "the answer".into()
            }
        );
        assert_eq!(seen.path.as_deref(), Some(&*path.to_string_lossy()));
        assert_eq!(seen.transcript, None);

        std::fs::write(&path, format!("{ENTRY}\n")).unwrap();
        assert_eq!(
            f.seen(&session).await.transcript,
            Some(ThreadTranscript {
                tokens: 6543,
                compacted: false
            })
        );
    }

    #[tokio::test]
    async fn a_transcript_past_the_last_turn_is_not_read_at_rest_and_is_after_the_end() {
        let f = Fx::new(TURN).await;
        let session = f.started(conversation(&[])).await;
        f.until_rest(&session, 1).await;
        let next = ENTRY
            .replace("the answer", "a later answer")
            .replace(r#""id":"m1""#, r#""id":"m2""#)
            .replace("6000", "7000");
        std::fs::write(f.data.path().join("t.jsonl"), format!("{ENTRY}\n{next}\n")).unwrap();
        let seen = f.seen(&session).await;
        assert!(matches!(seen.state, ThreadState::Rest { .. }), "{seen:?}");
        assert_eq!(seen.transcript, None);

        let (status, said) = f
            .call(
                "end",
                json!({"kind": session.kind, "workspace": session.workspace, "session": session.session}),
            )
            .await;
        assert_eq!(status, 204, "{said}");
        let seen = f.seen(&session).await;
        assert!(matches!(seen.state, ThreadState::Ended { .. }), "{seen:?}");
        assert_eq!(
            seen.transcript,
            Some(ThreadTranscript {
                tokens: 7543,
                compacted: false
            })
        );
    }

    #[tokio::test]
    async fn nothing_is_typed_or_written_to_a_session_that_does_not_rest() {
        let f = Fx::new(
            "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit}\n- wait_input\n- exit: 0\n",
        )
        .await;
        let session = f.started(conversation(&[])).await;
        f.until("the turn to run", &session, |seen| {
            seen.state == ThreadState::Working
        })
        .await;
        let sent = json!({"session": session, "files": [{"name": "note-2.txt", "text": "two"}], "line": NEXT});
        let (status, _) = f.call("send", sent.clone()).await;
        assert_eq!(status, 409);
        assert!(!f.conversation().join("note-2.txt").exists());

        let (status, said) = f
            .call(
                "end",
                json!({"kind": "conversation", "workspace": session.workspace}),
            )
            .await;
        assert_eq!(status, 422, "{said}");

        let (status, _) = f
            .call(
                "end",
                json!({"kind": "conversation", "workspace": session.workspace, "session": session.session}),
            )
            .await;
        assert_eq!(status, 204);
        f.until("the end", &session, |seen| {
            matches!(seen.state, ThreadState::Ended { .. })
        })
        .await;
        let (status, _) = f.call("send", sent).await;
        assert_eq!(status, 410);
        assert!(!f.conversation().join("note-2.txt").exists());
    }

    #[tokio::test]
    async fn a_file_is_one_plain_name_and_a_line_is_one_line() {
        let f = Fx::new(TURN).await;
        let long = "n".repeat(256);
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "/etc/x",
            "a\\b",
            "a\0b",
            ".hidden",
            "workspace",
            "Workspace",
            "a\nb",
            &long,
        ] {
            let (status, _) = f.call("start", conversation(&[(name, "x")])).await;
            assert_eq!(status, 422, "{name:?}");
        }
        let (status, _) = f
            .call("start", conversation(&[("a.txt", "x"), ("a.txt", "y")]))
            .await;
        assert_eq!(status, 422);
        let (status, _) = f.call("start", conversation(&[("a.txt", "x\0")])).await;
        assert_eq!(status, 422);
        for line in [
            "",
            "  ",
            "two\nlines",
            "a\u{1b}[0m",
            &"l".repeat(LINE_LIMIT),
        ] {
            let mut body = conversation(&[]);
            body["start"]["line"] = json!(line);
            let (status, _) = f.call("start", body).await;
            assert_eq!(status, 422, "{line:?}");
        }
        let mut body = conversation(&[]);
        body["start"]["effort"] = json!("high --model x");
        assert_eq!(f.call("start", body).await.0, 422);
        assert!(names(&f.conversation()).is_empty());

        let session = f.started(conversation(&[])).await;
        f.until_rest(&session, 1).await;
        for (name, line) in [("../x", NEXT), ("x", "two\nlines")] {
            let (status, _) = f
                .call(
                    "send",
                    json!({"session": session, "files": [{"name": name, "text": "x"}], "line": line}),
                )
                .await;
            assert_eq!(status, 422, "{name:?} {line:?}");
        }
        assert_eq!(names(&f.conversation()), ["workspace"]);
    }

    #[tokio::test]
    async fn a_known_secret_is_hidden_in_every_file_and_a_refusal_quotes_nothing() {
        let f = Fx::new(TURN).await;
        let text = format!("the key is {SECRET} here");
        let session = f.started(conversation(&[("note-1.txt", &text)])).await;
        f.until_rest(&session, 1).await;
        let (status, _) = f
            .call(
                "send",
                json!({"session": session, "files": [{"name": "note-2.txt", "text": text}], "line": NEXT}),
            )
            .await;
        assert_eq!(status, 204);
        for name in ["note-1.txt", "note-2.txt"] {
            let kept = std::fs::read_to_string(f.conversation().join(name)).unwrap();
            assert!(
                kept.contains("the key is ") && !kept.contains(SECRET),
                "{kept}"
            );
        }
        let (status, said) = f
            .call(
                "start",
                json!({"start": {"kind": "conversation", "effort": "high", "files": SECRET, "line": LINE}}),
            )
            .await;
        assert_eq!(status, 422);
        assert!(!said.contains(SECRET), "{said}");
    }

    #[tokio::test]
    async fn another_machines_call_is_refused_here() {
        let f = Fx::new(TURN).await;
        let there = MachineId::random();
        let session = ThreadSession {
            kind: ThreadKind::Conversation,
            machine: there,
            workspace: WorkspaceId::random(),
            session: SessionId::random(),
        };
        for (call, body) in [
            (
                "send",
                json!({"session": session, "files": [], "line": LINE}),
            ),
            ("read", json!({"session": session})),
        ] {
            assert_eq!(f.call(call, body).await.0, 421, "{call}");
        }
    }

    #[tokio::test]
    async fn a_session_of_a_project_is_not_read_sent_to_or_ended() {
        let f = Fx::new(TURN).await;
        let worktree = tempfile::tempdir().unwrap();
        let workspace = WorkspaceId::random();
        let theirs = f
            .api
            .sessions
            .start_director_session(
                workspace,
                worktree.path(),
                ArbiterStart {
                    project: ProjectId::random(),
                    effort: "high".into(),
                },
                Message {
                    line: LINE.into(),
                    body: None,
                },
            )
            .await
            .unwrap();
        for kind in [ThreadKind::Conversation, ThreadKind::HandOff] {
            let session = ThreadSession {
                kind,
                machine: f.me,
                workspace,
                session: theirs,
            };
            for (call, body) in [
                (
                    "send",
                    json!({"session": session, "files": [], "line": LINE}),
                ),
                ("read", json!({"session": session})),
                (
                    "end",
                    json!({"kind": kind, "workspace": workspace, "session": theirs}),
                ),
            ] {
                assert_eq!(f.call(call, body).await.0, 404, "{call}");
            }
        }
        let (status, _) = f
            .call("end", json!({"kind": "hand-off", "workspace": workspace}))
            .await;
        assert_eq!(status, 204);
        assert_eq!(f.api.sessions.all_factory_sessions(), [theirs]);
    }

    mod transcript {
        use std::path::{Path, PathBuf};

        use super::super::{Held, transcript_at};
        use super::ENTRY;
        use crate::factory::director_thread::sessions::ThreadTranscript;

        const ASKED: &str =
            r#"{"type":"user","isSidechain":false,"message":{"role":"user","content":"a prompt"}}"#;
        const COMPACTED: &str = r#"{"type":"system","subtype":"compact_boundary","content":"Conversation compacted","isSidechain":false,"compactMetadata":{"trigger":"auto","preTokens":900000}}"#;

        fn entry(id: &str, content: &str, output: u64) -> String {
            format!(
                r#"{{"type":"assistant","isSidechain":false,"message":{{"id":"{id}","model":"claude-fable-5-2","content":[{content}],"usage":{{"input_tokens":1,"cache_creation_input_tokens":20,"cache_read_input_tokens":300,"output_tokens":{output}}}}}}}"#
            )
        }

        fn text(said: &str) -> String {
            serde_json::json!({"type": "text", "text": said}).to_string()
        }

        fn file(lines: &[&str]) -> (tempfile::TempDir, PathBuf) {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("t.jsonl");
            std::fs::write(&path, lines.join("\n")).unwrap();
            (dir, path)
        }

        fn at_rest(path: &Path, last: &str) -> Option<ThreadTranscript> {
            transcript_at(path, last, Held::Last, &|text| text.to_owned())
        }

        #[test]
        fn the_size_is_the_sum_of_the_last_assistant_messages_usage() {
            let first = entry("m0", &text("an earlier answer"), 70);
            let (_dir, path) = file(&[ASKED, &first, ASKED, ENTRY]);
            assert_eq!(
                at_rest(&path, "the answer"),
                Some(ThreadTranscript {
                    tokens: 3 + 40 + 500 + 6000,
                    compacted: false
                })
            );
        }

        #[test]
        fn a_compact_boundary_reads_as_compacted() {
            let (_dir, path) = file(&[ASKED, COMPACTED, ENTRY]);
            assert!(at_rest(&path, "the answer").unwrap().compacted);
            let quoted = entry("m1", &text("compact_boundary"), 1);
            let (_dir, path) = file(&[&quoted]);
            assert!(!at_rest(&path, "compact_boundary").unwrap().compacted);
        }

        #[test]
        fn a_missing_file_and_one_that_trails_the_turn_give_nothing() {
            let (dir, path) = file(&[ASKED, ENTRY, ASKED]);
            assert_eq!(at_rest(&path, "the next answer"), None);
            assert_eq!(at_rest(&dir.path().join("none.jsonl"), "the answer"), None);
            assert_eq!(at_rest(dir.path(), "the answer"), None);
            let (_dir, empty) = file(&[]);
            assert_eq!(at_rest(&empty, "the answer"), None);
            assert_eq!(at_rest(&path, ""), None);
        }

        #[test]
        fn a_session_at_work_reads_while_its_last_turn_is_anywhere_in_the_file() {
            let next = entry(
                "m2",
                r#"{"type":"tool_use","id":"t","name":"Read","input":{}}"#,
                9,
            );
            let (_dir, path) = file(&[ASKED, ENTRY, ASKED, &next]);
            assert_eq!(at_rest(&path, "the answer"), None);
            assert_eq!(
                transcript_at(&path, "the answer", Held::Anywhere, &|text| text.to_owned()),
                Some(ThreadTranscript {
                    tokens: 330,
                    compacted: false
                })
            );
            assert_eq!(
                transcript_at(&path, "another", Held::Anywhere, &|text| text.to_owned()),
                None
            );
        }

        #[test]
        fn a_message_written_over_several_lines_is_one_message() {
            let one = entry("m1", &text("first part"), 5);
            let two = entry("m1", &text("second part"), 6);
            let (_dir, path) = file(&[&one, &two]);
            for turn in ["first part\n\nsecond part", "second part"] {
                assert_eq!(at_rest(&path, turn).map(|t| t.tokens), Some(327), "{turn}");
            }
            assert_eq!(at_rest(&path, "first part"), None);
        }

        #[test]
        fn a_subagents_entry_and_a_line_that_is_no_entry_are_passed_over() {
            let side = entry("s1", &text("the answer"), 1)
                .replace(r#""isSidechain":false"#, r#""isSidechain":true"#);
            let (_dir, path) = file(&["{not json", "17", ENTRY, &side, r#"{"type":"assis"#]);
            assert_eq!(at_rest(&path, "the answer").map(|t| t.tokens), Some(6543));
            let (_dir, path) = file(&[&side]);
            assert_eq!(at_rest(&path, "the answer"), None);
        }

        #[test]
        fn an_api_errors_own_entry_holds_the_turn_but_not_the_size() {
            let failed = entry("e1", &text("API Error: 500"), 0)
                .replace("claude-fable-5-2", "<synthetic>")
                .replace("300", "0");
            let (_dir, path) = file(&[ENTRY, &failed]);
            assert_eq!(
                at_rest(&path, "API Error: 500").map(|t| t.tokens),
                Some(6543)
            );
        }

        #[test]
        fn a_turn_kept_with_a_secret_hidden_is_still_found() {
            let hide = |text: &str| text.replace("s3cret", "***");
            let said = entry("m1", &text("the key is s3cret"), 5);
            let (_dir, path) = file(&[&said]);
            assert_eq!(at_rest(&path, "the key is ***"), None);
            assert_eq!(
                transcript_at(&path, "the key is ***", Held::Last, &hide).map(|t| t.tokens),
                Some(326)
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_fleets_calls_run_a_hand_off_on_this_machine_from_its_place_to_its_end() {
        use foundry_proto::record::{AnyRecord, MachineSample, Record};
        use foundry_proto::settings::{Limits, SharedSettings};
        use foundry_proto::units::Bytes as Size;

        use crate::factory::director_thread::sessions::{ThreadFile, ThreadSessions, ThreadStart};
        use crate::factory::fleet::FleetThreads;
        use crate::factory::pass::Book;

        let f = Fx::new(TURN).await;
        {
            let mut store = f.api.store.lock().unwrap();
            store
                .write_own(|version| {
                    AnyRecord::MachineSample(Record {
                        owner: f.me,
                        version,
                        deleted: false,
                        body: MachineSample {
                            free_memory: Size(8_000_000_000),
                            free_data_volume: Size(100_000_000_000),
                            ..MachineSample::fixture()
                        },
                    })
                })
                .unwrap();
            let mut settings = SharedSettings {
                seq: 1,
                ..SharedSettings::default()
            };
            settings
                .factory
                .get_or_insert_with(Default::default)
                .max_gates = 1;
            settings.limits.insert(
                f.me,
                Limits {
                    max_sessions: 4,
                    max_load_per_core: 1.0,
                    min_free_disk: Size(10_000_000_000),
                },
            );
            assert!(store.apply_settings(settings).unwrap());
        }
        let threads: Arc<dyn ThreadSessions> = Arc::new(FleetThreads::new(
            factory::reach(&f.api),
            tokio::runtime::Handle::current(),
            Arc::new(Book::default()),
        ));
        let file = |name: &str| {
            vec![ThreadFile {
                name: name.to_owned(),
                text: name.to_owned(),
            }]
        };
        let (calls, first) = (threads.clone(), file("note-1.txt"));
        let (placed, refused, session) = tokio::task::spawn_blocking(move || {
            let placed = calls.place(ThreadKind::HandOff).unwrap();
            let refused = calls.place(ThreadKind::HandOff);
            let start = ThreadStart {
                kind: ThreadKind::HandOff,
                effort: "high".to_owned(),
                files: first,
                line: LINE.to_owned(),
            };
            (placed, refused, calls.start(placed, start).unwrap())
        })
        .await
        .unwrap();
        assert_eq!(placed, f.me);
        assert!(!refused.unwrap_err().paused);
        assert_eq!(f.hand_offs(), [session.workspace.to_string()]);
        f.until_rest(&session, 1).await;

        let (calls, second, to) = (threads.clone(), file("note-2.txt"), session.clone());
        tokio::task::spawn_blocking(move || calls.send(&to, second, NEXT.to_owned()))
            .await
            .unwrap()
            .unwrap();
        f.until_rest(&session, 2).await;

        let (calls, of) = (threads.clone(), session.clone());
        let (read, ended, after) =
            tokio::task::spawn_blocking(move || (calls.read(&of), calls.end(&of), calls.read(&of)))
                .await
                .unwrap();
        assert_eq!(
            read.unwrap().state,
            ThreadState::Rest {
                turn: 2,
                text: "the second answer".to_owned()
            }
        );
        assert_eq!(ended, Ok(()));
        assert!(
            matches!(
                after,
                Ok(ThreadRead {
                    state: ThreadState::Ended { .. },
                    ..
                })
            ),
            "{after:?}"
        );
        assert!(f.hand_offs().is_empty());
        let again = tokio::task::spawn_blocking(move || threads.place(ThreadKind::HandOff))
            .await
            .unwrap();
        assert_eq!(again, Ok(f.me));
    }
}
