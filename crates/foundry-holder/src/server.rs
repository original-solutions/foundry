//! The holder's loop: read the PTY into the scrollback, serve the socket, record the exit.
//!
//! One task owns all state. It never waits on a client: each frame is encoded once and appended to
//! every attached client's outbox, which that client's writer takes whole, and a client with more
//! than [`MAX_BACKLOG`] bytes unsent, on top of its last snapshot, is cut off in both directions
//! and its backlog freed.
//! A child is therefore never blocked by a slow reader, and memory stays bounded with or without
//! clients.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::net::UnixListener as StdUnixListener;
use std::path::Path;
use std::process::Child;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use foundry_holder::protocol::{
    self, ChildStatus, MAX_PENDING_INPUT, Reply, Request, UNKNOWN_EXIT,
};
use foundry_holder::pty::{self, Pty};
use foundry_holder::scrollback::{MAX_BYTES, Scrollback};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncWriteExt as _, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::AbortHandle;

const READ_CHUNK: usize = 64 * 1024;

/// Output one client may have unsent, on top of the size of the last snapshot it was sent, before it
/// counts as too slow and is disconnected. It can attach again and gets the snapshot. Small, so each
/// stalled connection costs the holder little.
const MAX_BACKLOG: usize = 4 * 1024 * 1024;

const WATCH_EVERY: Duration = Duration::from_secs(1);

pub fn run(
    listener: StdUnixListener,
    socket: &Path,
    lock: &Path,
    pty: Pty,
    child: Child,
) -> io::Result<()> {
    let mut bound = FileId::of(socket).ok();
    let locked = FileId::of(lock).ok();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(serve(listener, socket, &mut bound, pty, child));
    remove_own(socket, bound);
    remove_own(lock, locked);
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileId {
    dev: u64,
    ino: u64,
}

impl FileId {
    fn of(path: &Path) -> io::Result<FileId> {
        std::fs::symlink_metadata(path).map(|meta| FileId {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
}

fn socket_is_gone(socket: &Path, bound: Option<FileId>) -> bool {
    match FileId::of(socket) {
        Ok(now) => bound.is_some_and(|bound| bound != now),
        Err(e) => matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
    }
}

fn check_socket(socket: &Path, bound: &mut Option<FileId>) -> bool {
    if socket_is_gone(socket, *bound) {
        return true;
    }
    if bound.is_none() {
        *bound = FileId::of(socket).ok();
    }
    false
}

fn remove_own(path: &Path, own: Option<FileId>) {
    if own.is_some() && FileId::of(path).ok() == own {
        let _ = std::fs::remove_file(path);
    }
}

enum Event {
    Request(u64, Request),
    /// The client sent a frame the holder cannot read.
    Unreadable(u64, String),
    Gone(u64),
}

struct Client {
    outbox: Arc<Outbox>,
    reader: AbortHandle,
    /// `None` once the writer is left to finish on its own.
    writer: Option<AbortHandle>,
    attached: bool,
    /// Bytes it may have unsent: [`MAX_BACKLOG`], plus its snapshot once attached.
    allowance: usize,
}

impl Client {
    /// Queues an encoded frame. False when the client is too far behind.
    fn queue(&self, frame: &[u8]) -> bool {
        let mut state = self.outbox.lock();
        if state.unsent.len() + state.writing + frame.len() > self.allowance {
            return false;
        }
        let wake = state.unsent.is_empty();
        state.unsent.extend_from_slice(frame);
        drop(state);
        if wake {
            self.outbox.ready.notify_one();
        }
        true
    }

    /// Stops reading the client and gives its writer [`protocol::CLOSE_GRACE`] to send what is
    /// queued, with `last` in place of it when given, then close the connection.
    fn finish(mut self, last: Option<Reply>) {
        let mut state = self.outbox.lock();
        if let Some(reply) = last {
            state.unsent = reply.encode();
        }
        state.closed = true;
        drop(state);
        self.outbox.ready.notify_one();
        // A client that does not read could hold the writer, and what it has queued, for ever.
        if let Some(writer) = self.writer.take() {
            tokio::spawn(async move {
                tokio::time::sleep(protocol::CLOSE_GRACE).await;
                writer.abort();
            });
        }
    }
}

impl Drop for Client {
    /// Cuts the connection off in both directions and frees what was queued for it, unless
    /// `finish` gave the writer its grace period.
    fn drop(&mut self) {
        self.reader.abort();
        if let Some(writer) = &self.writer {
            writer.abort();
        }
    }
}

/// Frames waiting for one client's writer, as one buffer, so memory is what is queued and a fast
/// client gets many frames per write.
#[derive(Default)]
struct Outbox {
    state: Mutex<OutboxState>,
    ready: Notify,
}

#[derive(Default)]
struct OutboxState {
    unsent: Vec<u8>,
    /// Bytes the writer has taken and not finished writing.
    writing: usize,
    closed: bool,
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, OutboxState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes until `finish` has closed the outbox and everything queued is sent, or a write fails,
    /// or the task is aborted. Dropping the write half
    /// at the end shuts the connection down.
    async fn write_to(&self, mut wr: OwnedWriteHalf) {
        const KEEP_CAPACITY: usize = 256 * 1024;
        let mut chunk = Vec::new();
        loop {
            let closed = {
                let mut state = self.lock();
                std::mem::swap(&mut chunk, &mut state.unsent);
                state.writing = chunk.len();
                state.closed
            };
            if !chunk.is_empty() {
                if wr.write_all(&chunk).await.is_err() {
                    return;
                }
                chunk.clear();
                if chunk.capacity() > KEEP_CAPACITY {
                    chunk.shrink_to(KEEP_CAPACITY);
                }
                self.lock().writing = 0;
            } else if closed {
                return;
            } else {
                self.ready.notified().await;
            }
        }
    }
}

#[derive(PartialEq)]
enum Flow {
    Continue,
    Close,
}

#[derive(Default)]
struct Terminal {
    scrollback: Scrollback,
    clients: HashMap<u64, Client>,
    input: VecDeque<u8>,
    frame_buf: Vec<u8>,
    exit: Option<i32>,
}

async fn serve(
    listener: StdUnixListener,
    socket: &Path,
    bound: &mut Option<FileId>,
    pty: Pty,
    mut child: Child,
) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let listener = UnixListener::from_std(listener)?;
    let group = Pid::from_raw(i32::try_from(child.id()).map_err(io::Error::other)?);
    let (master, _slave) = pty.into_master()?;
    // SAFETY: the `File` owns the master descriptor and the `AsyncFd` owns the `File`, so the
    // descriptor stays open and the same for as long as it is registered.
    let master = unsafe { AsyncFd::register(master) }?;

    let (exit_tx, mut exit_rx) = oneshot::channel();
    std::thread::spawn(move || {
        let code = child.wait().map_or(UNKNOWN_EXIT, pty::exit_code);
        let _ = exit_tx.send(code);
    });

    let (events_tx, mut events) = mpsc::channel(256);
    let mut term = Terminal::default();
    let mut next_id = 0u64;
    let mut buf = vec![0u8; READ_CHUNK];
    let mut reading = true;
    let mut watch = tokio::time::interval(WATCH_EVERY);
    watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            ready = master.readable(), if reading => {
                let mut guard = ready?;
                let mut filled = 0usize;
                let mut eof = false;
                while filled < buf.len() {
                    match guard.try_io(|fd| read(fd.get_ref(), &mut buf[filled..])) {
                        Ok(Ok(n)) if n > 0 => filled += n,
                        Ok(_) => {
                            eof = true;
                            break;
                        }
                        Err(_would_block) => break,
                    }
                }
                if filled > 0 {
                    term.output(&buf[..filled]);
                }
                if eof {
                    // The holder keeps the slave open, so this is not expected. Stop reading
                    // rather than spin on a master that is always readable.
                    reading = false;
                }
            }
            ready = master.writable(), if !term.input.is_empty() => {
                let mut guard = ready?;
                let (front, _) = term.input.as_slices();
                match guard.try_io(|fd| write(fd.get_ref(), front)) {
                    Ok(Ok(n)) => {
                        term.input.drain(..n);
                    }
                    Ok(Err(_)) => term.input.clear(),
                    Err(_would_block) => {}
                }
            }
            code = &mut exit_rx, if term.exit.is_none() => {
                drain(master.get_ref(), &mut buf, &mut term);
                term.exited(code.unwrap_or(UNKNOWN_EXIT));
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    next_id += 1;
                    term.connect(next_id, stream, events_tx.clone());
                }
                // Out of descriptors or similar: back off instead of spinning.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(event) = events.recv() => match event {
                // A client already dropped (too slow, or refused) is not heard any more.
                Event::Request(id, _) | Event::Unreadable(id, _)
                    if !term.clients.contains_key(&id) => {}
                Event::Request(id, request) => {
                    if term.handle(id, request, master.get_ref()) == Flow::Close {
                        term.end(group);
                        return Ok(());
                    }
                }
                Event::Unreadable(id, reason) => term.refuse(id, reason),
                // The client stopped sending; it may still read what is queued for it.
                Event::Gone(id) => {
                    if let Some(client) = term.clients.remove(&id) {
                        client.finish(None);
                    }
                }
            },
            _ = watch.tick() => {
                if check_socket(socket, bound) {
                    term.end(group);
                    return Ok(());
                }
            }
        }
    }
}

impl Terminal {
    fn end(&self, group: Pid) {
        if self.exit.is_none() {
            let _ = killpg(group, Signal::SIGHUP);
        }
    }

    fn connect(&mut self, id: u64, stream: UnixStream, events: mpsc::Sender<Event>) {
        let (rd, wr) = stream.into_split();
        let mut rd = BufReader::with_capacity(8 * 1024, rd);
        let outbox = Arc::new(Outbox::default());
        let writer = tokio::spawn({
            let outbox = outbox.clone();
            async move { outbox.write_to(wr).await }
        });
        let reader = tokio::spawn(async move {
            loop {
                let event = match protocol::read_request(&mut rd).await {
                    Ok(Some(request)) => Event::Request(id, request),
                    Ok(None) => Event::Gone(id),
                    Err(e) => Event::Unreadable(id, e.to_string()),
                };
                let last = !matches!(event, Event::Request(..));
                if events.send(event).await.is_err() || last {
                    return;
                }
            }
        });
        self.clients.insert(
            id,
            Client {
                outbox,
                reader: reader.abort_handle(),
                writer: Some(writer.abort_handle()),
                attached: false,
                allowance: MAX_BACKLOG,
            },
        );
    }

    fn handle(&mut self, id: u64, request: Request, master: &File) -> Flow {
        match request {
            Request::Attach => {
                let snap_len = 14 + self.scrollback.len();
                let mut drop_client = false;
                if let Some(client) = self.clients.get_mut(&id) {
                    client.attached = true;
                    client.allowance = MAX_BACKLOG + snap_len;
                    let mut state = client.outbox.lock();
                    if state.unsent.len() + state.writing + snap_len > client.allowance {
                        drop_client = true;
                    } else if state.unsent.is_empty() {
                        Reply::encode_snapshot_from(
                            self.scrollback.start(),
                            self.scrollback.len(),
                            |dst| self.scrollback.snapshot_into(dst),
                            &mut state.unsent,
                        );
                        drop(state);
                        client.outbox.ready.notify_one();
                    } else {
                        let mut frame = Vec::new();
                        Reply::encode_snapshot_from(
                            self.scrollback.start(),
                            self.scrollback.len(),
                            |dst| self.scrollback.snapshot_into(dst),
                            &mut frame,
                        );
                        state.unsent.extend_from_slice(&frame);
                        drop(state);
                        client.outbox.ready.notify_one();
                    }
                }
                if drop_client {
                    self.clients.remove(&id);
                } else if let Some(code) = self.exit {
                    self.send(id, Reply::Status(ChildStatus::Exited(code)));
                }
            }
            Request::Input(_) if self.exit.is_some() => {}
            Request::Input(bytes) if self.input.len() + bytes.len() > MAX_PENDING_INPUT => {
                self.refuse(
                    id,
                    format!("input refused: over {MAX_PENDING_INPUT} bytes the child has not read"),
                );
            }
            Request::Input(bytes) => self.input.extend(&bytes),
            Request::Resize { cols, rows } => {
                if cols > 0 && rows > 0 {
                    let _ = pty::set_size(master.as_fd(), cols, rows);
                }
            }
            Request::Status => {
                let status = match self.exit {
                    Some(code) => ChildStatus::Exited(code),
                    None => ChildStatus::Running,
                };
                self.send(id, Reply::Status(status));
            }
            Request::Close => return Flow::Close,
        }
        Flow::Continue
    }

    /// Tells the client why in place of anything still queued for it, and closes the connection.
    fn refuse(&mut self, id: u64, reason: String) {
        if let Some(client) = self.clients.remove(&id) {
            client.finish(Some(Reply::Refused(reason)));
        }
    }

    fn output(&mut self, data: &[u8]) {
        self.scrollback.push(data);
        if self.clients.values().any(|c| c.attached) {
            Reply::encode_output_into(data, &mut self.frame_buf);
            let frame = &self.frame_buf;
            self.clients.retain(|_, c| !c.attached || c.queue(frame));
        }
    }

    fn exited(&mut self, code: i32) {
        self.exit = Some(code);
        self.input.clear();
        self.broadcast(&Reply::Status(ChildStatus::Exited(code)));
    }

    /// Queues for every attached client and drops each one that is too far behind.
    fn broadcast(&mut self, reply: &Reply) {
        let frame = reply.encode();
        self.clients.retain(|_, c| !c.attached || c.queue(&frame));
    }

    fn send(&mut self, id: u64, reply: Reply) {
        self.send_frame(id, &reply.encode());
    }

    fn send_frame(&mut self, id: u64, frame: &[u8]) {
        if let Some(client) = self.clients.get(&id)
            && !client.queue(frame)
        {
            self.clients.remove(&id);
        }
    }
}

/// Reads what the child wrote before it exited, so `Status` never reports an exit ahead of the
/// output that came before it. Capped, in case something the child left behind keeps writing.
fn drain(master: &File, buf: &mut [u8], term: &mut Terminal) {
    let mut total = 0;
    while total < MAX_BYTES {
        match read(master, buf) {
            Ok(n) if n > 0 => {
                term.output(&buf[..n]);
                total += n;
            }
            _ => break,
        }
    }
}

fn read(mut file: &File, buf: &mut [u8]) -> io::Result<usize> {
    file.read(buf)
}

fn write(mut file: &File, data: &[u8]) -> io::Result<usize> {
    file.write(data)
}

#[cfg(test)]
mod socket_gone {
    use super::*;

    #[test]
    fn a_socket_not_noted_at_the_start_is_there_while_a_file_is_at_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("h.sock");
        std::fs::write(&socket, b"").unwrap();

        assert!(!socket_is_gone(&socket, None));
    }

    #[test]
    fn a_socket_not_noted_at_the_start_is_gone_when_nothing_is_at_its_path() {
        let dir = tempfile::tempdir().unwrap();

        assert!(socket_is_gone(&dir.path().join("h.sock"), None));
    }

    #[test]
    fn a_noted_socket_is_there_until_another_file_takes_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("h.sock");
        std::fs::write(&socket, b"").unwrap();
        let noted = FileId::of(&socket).ok();
        assert!(!socket_is_gone(&socket, noted));

        std::fs::hard_link(&socket, dir.path().join("kept")).unwrap();
        std::fs::remove_file(&socket).unwrap();
        std::fs::write(&socket, b"").unwrap();

        assert!(socket_is_gone(&socket, noted));
    }

    #[test]
    fn a_holder_that_noted_no_socket_takes_the_first_file_and_then_sees_it_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("h.sock");
        std::fs::write(&socket, b"").unwrap();
        let mut bound = None;

        assert!(!check_socket(&socket, &mut bound));
        assert!(bound == FileId::of(&socket).ok());

        std::fs::hard_link(&socket, dir.path().join("kept")).unwrap();
        std::fs::remove_file(&socket).unwrap();
        std::fs::write(&socket, b"").unwrap();

        assert!(check_socket(&socket, &mut bound));
    }

    #[test]
    fn a_holder_that_cannot_look_keeps_the_socket_it_noted() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("terminals");
        std::fs::create_dir(&folder).unwrap();
        let socket = folder.join("h.sock");
        std::fs::write(&socket, b"").unwrap();
        let noted = FileId::of(&socket).ok();
        let mut bound = noted;

        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        let gone = check_socket(&socket, &mut bound);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(!gone);
        assert!(bound == noted);
    }

    #[test]
    fn a_holder_that_cannot_look_notes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("terminals");
        std::fs::create_dir(&folder).unwrap();
        let socket = folder.join("h.sock");
        std::fs::write(&socket, b"").unwrap();
        let mut bound = None;

        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
        let gone = check_socket(&socket, &mut bound);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert!(!gone);
        assert!(bound.is_none());
    }
}
