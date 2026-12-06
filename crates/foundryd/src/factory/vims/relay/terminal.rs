use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use foundry_proto::factory::{Keyboard, Power, SessionTask};
use foundry_proto::ids::{SessionId, TerminalId};
use futures::StreamExt as _;
use tokio::sync::mpsc;

use super::owner::Holder;
use super::scripts::{Access, Caller, attach_exec, capture_exec};
use super::{Relay, lock};
use crate::factory::vims::{OpState, Tty, Vims};
use crate::terminals::{Output, Relayed, Snapshot, TerminalError, Terminals, Typed};

pub const NOTICE: &str = "Vims keeps the end of what this terminal shows for 7 days, readable by its organisation's admins.";
pub const RECONNECTING: &str = "reconnecting";
pub const VIEW_HOLD: &str = "foundry-view";
pub const RENEW_EVERY: Duration = Duration::from_secs(60);
pub const RETRY_AFTER: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(200);
const TYPED_BUFFER: usize = 64;
const OUTPUT_BUFFER: usize = 64;

pub struct Viewing {
    pub workspace: String,
    pub caller: Caller,
    pub task: SessionTask,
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
    Gone(String),
    Wait {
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
}

impl Holder for Viewer {
    fn close(&self) {
        self.open.store(false, Ordering::SeqCst);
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
}

impl View {
    pub fn open(relay: &Arc<Relay>, session: SessionId) -> Option<Self> {
        let viewer = Arc::new(Viewer {
            open: AtomicBool::new(true),
        });
        let held: Arc<dyn Holder> = viewer.clone();
        relay.with(session, |owner, _| owner.hold(held))?;
        Some(Self {
            relay: relay.clone(),
            session,
            viewer,
            renewed: Mutex::new(None),
        })
    }

    pub fn is_open(&self) -> bool {
        self.viewer.open()
    }

    pub fn look(&self) -> Look {
        if !self.is_open() {
            return Look::Gone("this machine no longer runs the session".into());
        }
        let Some((viewing, vims)) = self.viewing() else {
            return Look::Gone("this machine no longer runs the session".into());
        };
        if viewing.power != Power::Running {
            return Look::Wait {
                reason: viewing.waiting,
                screen: std::fs::read(&viewing.screen).ok(),
            };
        }
        let access = access(&viewing.task, viewing.keyboard);
        let seed = capture(&*vims, &viewing)
            .or_else(|| std::fs::read(&viewing.screen).ok())
            .unwrap_or_default();
        match vims.tty(&viewing.workspace, &attach_exec(&viewing.caller, access)) {
            Ok(tty) => Look::Attach { seed, tty, access },
            Err(error) => Look::Wait {
                reason: Some(format!("the terminal could not be opened: {error}")),
                screen: None,
            },
        }
    }

    pub fn access(&self) -> Option<Access> {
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
        let mut renewed = lock(&self.renewed);
        if renewed.is_some_and(|at| now.saturating_sub(at) < RENEW_EVERY) {
            return false;
        }
        if vims.hold(&viewing.workspace, VIEW_HOLD, true).is_err() {
            return false;
        }
        *renewed = Some(now);
        true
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

fn capture(vims: &dyn Vims, viewing: &Viewing) -> Option<Vec<u8>> {
    let operation = vims
        .run(&viewing.workspace, &capture_exec(&viewing.caller))
        .ok()?;
    if operation.state == OpState::Running || operation.exit_code != Some(0) {
        return None;
    }
    vims.operation_logs(&operation.id)
        .ok()
        .map(String::into_bytes)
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
}

async fn blocking<R: Send + 'static>(
    view: &Arc<View>,
    read: impl FnOnce(&View) -> R + Send + 'static,
) -> Option<R> {
    let view = view.clone();
    tokio::task::spawn_blocking(move || read(&view)).await.ok()
}

async fn drive(
    view: Arc<View>,
    terminals: Arc<Terminals>,
    id: TerminalId,
    out: mpsc::Sender<Result<Bytes, TerminalError>>,
    mut typing: mpsc::Receiver<Typed>,
) {
    let mut live: Option<Live> = None;
    let mut shown: Option<(Option<String>, bool)> = None;
    let mut retry_at: Option<Duration> = None;
    let mut size: Option<(u16, u16)> = None;
    loop {
        if out.is_closed() {
            break;
        }
        let Some(current) = live.as_mut() else {
            if retry_at.is_some_and(|at| view.now() < at) {
                if !pause(&out).await {
                    break;
                }
                continue;
            }
            retry_at = None;
            match blocking(&view, View::look).await {
                None | Some(Look::Gone(_)) => {
                    let _ = out.send(Err(TerminalError::Gone(id))).await;
                    break;
                }
                Some(Look::Wait { reason, screen }) => {
                    let seen = (reason.clone(), screen.is_some());
                    if shown.as_ref() != Some(&seen) {
                        let text = waiting(reason.as_deref(), screen.as_deref());
                        shown = Some(seen);
                        if out.send(Ok(Bytes::from(text))).await.is_err() {
                            break;
                        }
                    }
                    if !pause(&out).await {
                        break;
                    }
                }
                Some(Look::Attach { seed, tty, access }) => {
                    shown = None;
                    let attached = attach(&terminals, &tty).await;
                    match attached {
                        Ok((held, output, first)) => {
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
                            });
                            let _ = blocking(&view, View::renew).await;
                        }
                        Err(error) => {
                            tracing::warn!("relay: a session's terminal did not attach: {error}");
                            retry_at = Some(view.now() + RETRY_AFTER);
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
                    live = None;
                    retry_at = Some(view.now() + RETRY_AFTER);
                    if out.send(Ok(Bytes::from(lines(RECONNECTING.as_bytes())))).await.is_err() {
                        break;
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
                    if access == Access::ReadWrite {
                        let _ = terminals.resize(held, cols, rows).await;
                    }
                }
            },
            () = out.closed() => break,
            () = tokio::time::sleep(POLL) => {
                let _ = blocking(&view, View::renew).await;
                match blocking(&view, View::access).await.flatten() {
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
    }
    if let Some(live) = live {
        let _ = terminals.close(live.id).await;
    }
}

async fn pause(out: &mpsc::Sender<Result<Bytes, TerminalError>>) -> bool {
    tokio::select! {
        () = tokio::time::sleep(POLL) => true,
        () = out.closed() => false,
    }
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
mod tests;
