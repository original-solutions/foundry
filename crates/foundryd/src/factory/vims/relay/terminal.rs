use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::factory::{Keyboard, Power, SessionTask};
use foundry_proto::ids::{SessionId, TerminalId};
use foundry_proto::state::SessionState;
use futures::StreamExt as _;
use tokio::sync::{Notify, mpsc};

use super::Relay;
use super::owner::Holder;
use super::scripts::{Access, Caller, EXIT_NOT_OWNER, EXIT_NOT_RUNNING, attach_exec, seed_exec};
use crate::factory::vims::{Tty, Vims, VimsError};
use crate::terminals::{Output, Relayed, Snapshot, TerminalError, Terminals, Typed};

pub const NOTICE: &str = "Vims keeps the end of what this terminal shows for 7 days, readable by its organisation's admins.";
pub const RECONNECTING: &str = "reconnecting";
pub const VIEW_HOLD: &str = "foundry-view";
pub const RENEW_EVERY: Duration = Duration::from_secs(60);
pub const RETRY_AFTER: Duration = Duration::from_secs(2);
pub const RETRY_AT_MOST: Duration = Duration::from_secs(30);
pub const LIVED: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(200);
const TYPED_BUFFER: usize = 64;
const OUTPUT_BUFFER: usize = 64;

pub struct Viewing {
    pub workspace: String,
    pub caller: Caller,
    pub task: SessionTask,
    pub state: SessionState,
    pub keyboard: Keyboard,
    pub power: Power,
    pub waiting: Option<String>,
    pub screen: PathBuf,
}

pub fn access(task: &SessionTask, keyboard: Keyboard) -> Access {
    match (task, keyboard) {
        (SessionTask::Manual, _) | (_, Keyboard::Person) => Access::ReadWrite,
        _ => Access::ReadOnly,
    }
}

#[derive(Debug)]
pub enum Look {
    Gone,
    Ended {
        reason: String,
        screen: Option<Vec<u8>>,
    },
    Failed(String),
    Wait {
        reason: Option<String>,
        screen: Option<Vec<u8>>,
    },
    Later {
        reason: Option<String>,
        screen: Option<Vec<u8>>,
    },
    Attach {
        seed: Vec<u8>,
        tty: Tty,
        access: Access,
    },
}

struct Viewer {
    open: AtomicBool,
    closed: Notify,
}

impl Holder for Viewer {
    fn close(&self) {
        self.open.store(false, Ordering::SeqCst);
        self.closed.notify_one();
    }

    fn open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }
}

pub struct View {
    relay: Arc<Relay>,
    session: SessionId,
    viewer: Arc<Viewer>,
    renewed: Mutex<Option<Duration>>,
    failing: AtomicBool,
}

impl View {
    pub fn open(relay: &Arc<Relay>, session: SessionId) -> Option<Self> {
        let viewer = Arc::new(Viewer {
            open: AtomicBool::new(true),
            closed: Notify::new(),
        });
        let held: Arc<dyn Holder> = viewer.clone();
        relay.with(session, |owner, _| owner.hold(held))?;
        Some(Self {
            relay: relay.clone(),
            session,
            viewer,
            renewed: Mutex::new(None),
            failing: AtomicBool::new(false),
        })
    }

    pub async fn closed(&self) {
        if self.is_open() {
            self.viewer.closed.notified().await;
        }
    }

    pub fn is_open(&self) -> bool {
        self.viewer.open()
    }

    pub fn look(&self) -> Look {
        if !self.is_open() {
            return Look::Gone;
        }
        let Some((viewing, vims)) = self.viewing() else {
            return Look::Gone;
        };
        if viewing.power != Power::Running {
            return Look::Wait {
                reason: viewing.waiting,
                screen: std::fs::read(&viewing.screen).ok(),
            };
        }
        let access = access(&viewing.task, viewing.keyboard);
        let seed = match vims.output(&viewing.workspace, &seed_exec(&viewing.caller)) {
            Ok(text) => text.into_bytes(),
            Err(error)
                if exited(&error, EXIT_NOT_OWNER)
                    || (exited(&error, EXIT_NOT_RUNNING)
                        && viewing.state == SessionState::Starting) =>
            {
                return Look::Later {
                    reason: viewing.waiting,
                    screen: std::fs::read(&viewing.screen).ok(),
                };
            }
            Err(error) if exited(&error, EXIT_NOT_RUNNING) => {
                return Look::Ended {
                    reason: "the session is not running".into(),
                    screen: std::fs::read(&viewing.screen).ok(),
                };
            }
            Err(_) => std::fs::read(&viewing.screen).unwrap_or_default(),
        };
        match vims.tty(&viewing.workspace, &attach_exec(&viewing.caller, access)) {
            Ok(tty) => Look::Attach { seed, tty, access },
            Err(error) => Look::Failed(format!("the terminal could not be opened: {error}")),
        }
    }

    pub fn access(&self) -> Option<Access> {
        if !self.is_open() {
            return None;
        }
        let (viewing, _) = self.viewing()?;
        Some(access(&viewing.task, viewing.keyboard))
    }

    pub fn renew(&self) -> bool {
        if !self.is_open() {
            return false;
        }
        let Some((viewing, vims)) = self.viewing() else {
            return false;
        };
        let now = self.relay.clock.now();
        let Ok(mut renewed) = self.renewed.try_lock() else {
            return false;
        };
        if renewed.is_some_and(|at| now.saturating_sub(at) < RENEW_EVERY) {
            return false;
        }
        *renewed = Some(now);
        match vims.hold(&viewing.workspace, VIEW_HOLD, true) {
            Ok(()) => {
                self.failing.store(false, Ordering::SeqCst);
                true
            }
            Err(error) => {
                if !self.failing.swap(true, Ordering::SeqCst) {
                    tracing::warn!("relay: a viewer's hold could not be renewed: {error}");
                }
                false
            }
        }
    }

    pub fn now(&self) -> Duration {
        self.relay.clock.now()
    }

    fn viewing(&self) -> Option<(Viewing, Arc<dyn Vims>)> {
        self.relay.with(self.session, |owner, ctx| {
            (owner.viewing(ctx), ctx.vims.clone())
        })
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.viewer.close();
    }
}

fn exited(error: &VimsError, code: i32) -> bool {
    matches!(error, VimsError::Unknown { status: Some(status), .. } if *status == code)
}

pub fn lines(text: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(text.len() + 2);
    let mut previous = 0u8;
    for &byte in text {
        if byte == b'\n' && previous != b'\r' {
            framed.push(b'\r');
        }
        framed.push(byte);
        previous = byte;
    }
    if !framed.is_empty() && !framed.ends_with(b"\n") {
        framed.extend_from_slice(b"\r\n");
    }
    framed
}

pub fn opening(seed: &[u8]) -> Vec<u8> {
    let mut bytes = lines(NOTICE.as_bytes());
    bytes.extend(lines(seed));
    bytes
}

pub fn waiting(reason: Option<&str>, screen: Option<&[u8]>) -> Vec<u8> {
    let mut bytes = screen.map(lines).unwrap_or_default();
    if let Some(reason) = reason {
        bytes.extend(lines(reason.as_bytes()));
    }
    bytes
}

pub async fn open(
    relay: Arc<Relay>,
    terminals: Arc<Terminals>,
    session: SessionId,
) -> Result<Relayed, TerminalError> {
    let gone = || TerminalError::Unknown(TerminalId(session.0));
    let view = tokio::task::spawn_blocking({
        let relay = relay.clone();
        move || View::open(&relay, session)
    })
    .await?
    .ok_or_else(gone)?;
    let (out, output) = mpsc::channel(OUTPUT_BUFFER);
    let (typed, typing) = mpsc::channel(TYPED_BUFFER);
    tokio::spawn(drive(
        Arc::new(view),
        terminals,
        TerminalId(session.0),
        out,
        typing,
    ));
    Ok(Relayed {
        snapshot: Snapshot {
            start: 0,
            bytes: Bytes::new(),
        },
        output: stream(output),
        typed,
    })
}

fn stream(receiver: mpsc::Receiver<Result<Bytes, TerminalError>>) -> Output {
    futures::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|item| (item, receiver))
    })
    .boxed()
}

struct Live {
    id: TerminalId,
    output: Output,
    access: Access,
    since: Duration,
}

type Sink = mpsc::Sender<Result<Bytes, TerminalError>>;

async fn blocking<R: Send + 'static>(
    view: &Arc<View>,
    read: impl FnOnce(&View) -> R + Send + 'static,
) -> Option<R> {
    let view = view.clone();
    tokio::task::spawn_blocking(move || read(&view)).await.ok()
}

fn renew_apart(view: &Arc<View>) {
    let view = view.clone();
    drop(tokio::task::spawn_blocking(move || view.renew()));
}

struct Retry {
    at: Option<Duration>,
    delay: Duration,
    told: bool,
}

impl Retry {
    fn new() -> Self {
        Self {
            at: None,
            delay: RETRY_AFTER,
            told: false,
        }
    }

    fn lived(&mut self, now: Duration, since: Duration) {
        if now.saturating_sub(since) >= LIVED {
            self.delay = RETRY_AFTER;
            self.told = false;
        }
    }

    fn later(&mut self, now: Duration) {
        self.at = Some(now + self.delay);
        self.delay = (self.delay * 2).min(RETRY_AT_MOST);
    }

    fn waiting(&self, now: Duration) -> bool {
        self.at.is_some_and(|at| now < at)
    }
}

async fn rest(
    out: &Sink,
    typing: &mut mpsc::Receiver<Typed>,
    size: &mut Option<(u16, u16)>,
    view: &View,
) -> bool {
    let sleep = tokio::time::sleep(POLL);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            () = &mut sleep => return true,
            () = out.closed() => return false,
            () = view.closed() => return true,
            typed = typing.recv() => match typed {
                None => return false,
                Some(Typed::Input(_)) => {}
                Some(Typed::Resize { cols, rows }) => *size = Some((cols, rows)),
            },
        }
    }
}

async fn drive(
    view: Arc<View>,
    terminals: Arc<Terminals>,
    id: TerminalId,
    out: Sink,
    mut typing: mpsc::Receiver<Typed>,
) {
    let mut live: Option<Live> = None;
    let mut check: Option<tokio::task::JoinHandle<Option<Access>>> = None;
    let mut renewal: Option<tokio::task::JoinHandle<bool>> = None;
    let mut shown: Option<(Option<String>, bool)> = None;
    let mut retry = Retry::new();
    let mut size: Option<(u16, u16)> = None;
    let mut poll = tokio::time::interval_at(tokio::time::Instant::now() + POLL, POLL);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        if out.is_closed() {
            break;
        }
        if !view.is_open() {
            let _ = out.send(Err(TerminalError::Gone(id))).await;
            break;
        }
        let Some(current) = live.as_mut() else {
            if retry.waiting(view.now()) {
                if !rest(&out, &mut typing, &mut size, &view).await {
                    break;
                }
                continue;
            }
            retry.at = None;
            match blocking(&view, View::look).await {
                None | Some(Look::Gone) => {
                    let _ = out.send(Err(TerminalError::Gone(id))).await;
                    break;
                }
                Some(Look::Ended { reason, screen }) => {
                    let text = waiting(Some(&reason), screen.as_deref());
                    let _ = out.send(Ok(Bytes::from(text))).await;
                    let _ = out.send(Err(TerminalError::Gone(id))).await;
                    break;
                }
                Some(Look::Failed(reason)) => {
                    tracing::warn!("relay: a session's terminal was not opened: {reason}");
                    if !show(&out, &mut shown, Some(reason), None).await {
                        break;
                    }
                    retry.later(view.now());
                }
                Some(Look::Wait { reason, screen }) => {
                    if !show(&out, &mut shown, reason, screen).await {
                        break;
                    }
                    if !rest(&out, &mut typing, &mut size, &view).await {
                        break;
                    }
                }
                Some(Look::Later { reason, screen }) => {
                    if !show(&out, &mut shown, reason, screen).await {
                        break;
                    }
                    retry.later(view.now());
                }
                Some(Look::Attach { seed, tty, access }) => {
                    shown = None;
                    match attach(&terminals, &tty).await {
                        Ok((held, output, first)) => {
                            let since = view.now();
                            let mut text = opening(&seed);
                            text.extend_from_slice(&first);
                            if out.send(Ok(Bytes::from(text))).await.is_err() {
                                let _ = terminals.close(held).await;
                                break;
                            }
                            if let Some((cols, rows)) = size {
                                let _ = terminals.resize(held, cols, rows).await;
                            }
                            live = Some(Live {
                                id: held,
                                output,
                                access,
                                since,
                            });
                            renew_apart(&view);
                        }
                        Err(error) => {
                            tracing::warn!("relay: a session's terminal did not attach: {error}");
                            retry.later(view.now());
                        }
                    }
                }
            }
            continue;
        };
        let held = current.id;
        let access = current.access;
        tokio::select! {
            item = current.output.next() => match item {
                Some(Ok(bytes)) => {
                    if out.send(Ok(bytes)).await.is_err() {
                        break;
                    }
                }
                Some(Err(_)) | None => {
                    let _ = terminals.close(held).await;
                    retry.lived(view.now(), current.since);
                    live = None;
                    retry.later(view.now());
                    if !retry.told {
                        retry.told = true;
                        let text = Bytes::from(lines(RECONNECTING.as_bytes()));
                        if out.send(Ok(text)).await.is_err() {
                            break;
                        }
                    }
                }
            },
            typed = typing.recv() => match typed {
                None => break,
                Some(Typed::Input(bytes)) => {
                    if access == Access::ReadWrite {
                        let _ = terminals.input(held, bytes).await;
                    }
                }
                Some(Typed::Resize { cols, rows }) => {
                    size = Some((cols, rows));
                    let _ = terminals.resize(held, cols, rows).await;
                }
            },
            () = out.closed() => break,
            () = view.closed() => {
                let _ = out.send(Err(TerminalError::Gone(id))).await;
                break;
            }
            _ = poll.tick() => {
                if check.is_none() {
                    let view = view.clone();
                    check = Some(tokio::task::spawn_blocking(move || view.access()));
                }
                if renewal.as_ref().is_none_or(tokio::task::JoinHandle::is_finished) {
                    let view = view.clone();
                    renewal = Some(tokio::task::spawn_blocking(move || view.renew()));
                }
            }
            checked = async { check.as_mut().expect("a check in flight").await }, if check.is_some() => {
                check = None;
                match checked.ok().flatten() {
                    Some(now) if now == access => {}
                    Some(_) => {
                        let _ = terminals.close(held).await;
                        live = None;
                    }
                    None => {
                        let _ = out.send(Err(TerminalError::Gone(id))).await;
                        break;
                    }
                }
            }
        }
        if live.is_none() {
            check = None;
        }
    }
    if let Some(live) = live {
        let _ = terminals.close(live.id).await;
    }
}

async fn show(
    out: &Sink,
    shown: &mut Option<(Option<String>, bool)>,
    reason: Option<String>,
    screen: Option<Vec<u8>>,
) -> bool {
    let seen = (reason.clone(), screen.is_some());
    if shown.as_ref() == Some(&seen) {
        return true;
    }
    let text = waiting(reason.as_deref(), screen.as_deref());
    *shown = Some(seen);
    out.send(Ok(Bytes::from(text))).await.is_ok()
}

async fn attach(
    terminals: &Terminals,
    tty: &Tty,
) -> Result<(TerminalId, Output, Bytes), TerminalError> {
    let held = terminals.hold(&tty.argv(), &tty.env).await?;
    match terminals.attach(held).await {
        Ok((snapshot, output)) => Ok((held, output, snapshot.bytes)),
        Err(error) => {
            let _ = terminals.close(held).await;
            Err(error)
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
