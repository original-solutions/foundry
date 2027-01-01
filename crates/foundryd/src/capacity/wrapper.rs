use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, ExitStatus};
use std::task::Poll;
use std::time::Duration;

use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::libc;
use nix::sys::resource::{Resource, setrlimit};
use nix::sys::signal::{SigHandler, Signal, kill, raise, signal};
use nix::unistd::Pid;
use tokio::runtime::Runtime;
use tokio::signal::unix::{Signal as Arrivals, SignalKind};
use tokio::time::MissedTickBehavior;

use super::machine::{self, Machine};
use super::queue::{NoStops, Queue};
use super::report;
use super::request::Request;
use super::rules::{GB, Place};
use super::turn::{Runner, Step, Waiter, World};
use crate::clock::SystemClock;
use crate::home;
use crate::wall::SystemWall;

const HOLD_DIR: &str = "FOUNDRY_HOLD_DIR";
const WAITER_PATIENCE: Duration = Duration::from_secs(10);
const RUNNER_PATIENCE: Duration = Duration::from_millis(200);
const LAST_PATIENCE: Duration = Duration::from_secs(1);
const LOOK_EVERY: Duration = Duration::from_millis(200);
const LOOK_FAR_EVERY: Duration = Duration::from_secs(1);
const NEAR: usize = 4;
const MEASURE_EVERY: Duration = Duration::from_millis(250);
const SAY_AFTER_MS: u64 = 2_000;
const NOTE_MS: u64 = 1_000;
const PASSED_ON: [Signal; 4] = [
    Signal::SIGTERM,
    Signal::SIGINT,
    Signal::SIGHUP,
    Signal::SIGQUIT,
];

pub(super) fn run(command: &[OsString]) -> ExitCode {
    if command.is_empty() {
        eprintln!("foundry-hold: name the compiler to run, and its arguments");
        return ExitCode::from(2);
    }
    let Some((request, machine, home)) = asks(command) else {
        return run_at_once(command);
    };
    let (Ok(queue), Ok(runtime)) = (Queue::make(&home), runtime()) else {
        return run_at_once(command);
    };
    let world = World {
        machine: machine.as_ref(),
        clock: &SystemClock,
        wall: &SystemWall,
    };
    let mut note = Note::new();
    match wait(&queue, &request, &world, &mut note) {
        Ok(Some(runner)) => compile(
            command, runner, &request, &queue, &world, &runtime, &mut note,
        ),
        Ok(None) => ExitCode::FAILURE,
        Err(_) => run_at_once(command),
    }
}

fn asks(command: &[OsString]) -> Option<(Request, Box<dyn Machine>, PathBuf)> {
    let folder = std::env::current_dir().ok()?;
    let request = Request::read(command, &folder, |name| std::env::var_os(name))?;
    Some((request, machine::of_this_machine()?, home::home()?))
}

fn runtime() -> io::Result<Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn compiler(command: &[OsString]) -> Command {
    let mut compiler = Command::new(&command[0]);
    compiler.args(&command[1..]);
    compiler
}

fn run_at_once(command: &[OsString]) -> ExitCode {
    not_started(command, &compiler(command).exec())
}

fn not_started(command: &[OsString], error: &io::Error) -> ExitCode {
    let program = Path::new(&command[0]).display();
    eprintln!("foundry-hold: {program} could not be started: {error}");
    ExitCode::from(if error.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    })
}

fn wait(
    queue: &Queue,
    request: &Request,
    world: &World<'_>,
    note: &mut Note,
) -> io::Result<Option<Runner>> {
    let cargo = std::os::unix::process::parent_id();
    let mut waiter = Waiter::join(&queue.hold(WAITER_PATIENCE)?, request, world)?;
    let mut notice = Notice::new(world.now());
    loop {
        let step = queue
            .hold(WAITER_PATIENCE)
            .and_then(|held| waiter.step(&held, world));
        let (room, ahead) = match step {
            Ok(Step::Go) => return Ok(Some(waiter.run())),
            Ok(Step::Wait { room, ahead }) => (room, ahead),
            Err(error) => {
                waiter.leave(queue, RUNNER_PATIENCE);
                note.remove();
                return Err(error);
            }
        };
        let now = world.now();
        note.write(waiter.ticket(), "waiting", now);
        if notice.is_due(now) {
            let _ = say(&waits(request, waiter.asked(), room, ahead));
        }
        std::thread::sleep(if ahead < NEAR {
            LOOK_EVERY
        } else {
            LOOK_FAR_EVERY
        });
        if std::os::unix::process::parent_id() != cargo {
            waiter.leave(queue, LAST_PATIENCE);
            note.remove();
            return Ok(None);
        }
    }
}

struct Notice {
    joined: u64,
    said: bool,
}

impl Notice {
    fn new(joined: u64) -> Self {
        Self {
            joined,
            said: false,
        }
    }

    fn is_due(&mut self, now: u64) -> bool {
        let due = !self.said && now.saturating_sub(self.joined) >= SAY_AFTER_MS;
        self.said |= due;
        due
    }
}

fn waits(request: &Request, asked: u64, room: u64, ahead: usize) -> String {
    format!(
        "foundry: {} waits for memory: needs {} GB, {} GB is free, {ahead} ahead",
        report::called(&request.kind.name, request.kind.test),
        asked.div_ceil(GB),
        room / GB,
    )
}

fn say(text: &str) -> io::Result<()> {
    let _stops = NoStops::start()?;
    OpenOptions::new()
        .write(true)
        .custom_flags((OFlag::O_NOCTTY | OFlag::O_NONBLOCK).bits())
        .open("/dev/tty")?
        .write_all(format!("\r\x1b[K{text}\r\n").as_bytes())
}

fn compile(
    command: &[OsString],
    runner: Runner,
    request: &Request,
    queue: &Queue,
    world: &World<'_>,
    runtime: &Runtime,
    note: &mut Note,
) -> ExitCode {
    let mut compiler = compiler(command);
    if request.place != Place::Person {
        world.machine.raise(&mut compiler);
    }
    let _ = fcntl(runner.life(), FcntlArg::F_SETFD(FdFlag::empty()));
    let _entered = runtime.enter();
    let arrivals = listen();
    let Ok(child) = compiler.spawn() else {
        runner.finish(queue, world, LAST_PATIENCE);
        note.remove();
        return run_at_once(command);
    };
    let mut watched = Watched {
        child,
        arrivals,
        runner,
        queue,
        world,
        note,
    };
    let ended = runtime.block_on(watched.end());
    watched.runner.finish(queue, world, LAST_PATIENCE);
    watched.note.remove();
    match ended {
        Ok(status) => pass_on(status),
        Err(error) => {
            eprintln!("foundry-hold: how the compiler ended could not be read: {error}");
            ExitCode::FAILURE
        }
    }
}

struct Watched<'a> {
    child: Child,
    arrivals: Vec<(Signal, Arrivals)>,
    runner: Runner,
    queue: &'a Queue,
    world: &'a World<'a>,
    note: &'a mut Note,
}

impl Watched<'_> {
    async fn end(&mut self) -> io::Result<ExitStatus> {
        let mut ticks = tokio::time::interval(MEASURE_EVERY);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            tokio::select! {
                arrived = next(&mut self.arrivals) => {
                    if arrived != Signal::SIGCHLD
                        && let Ok(compiler) = i32::try_from(self.child.id())
                    {
                        let _ = kill(Pid::from_raw(compiler), arrived);
                    }
                }
                _ = ticks.tick() => self.measure(),
            }
        }
    }

    fn measure(&mut self) {
        let at = self.world.now();
        let used = self.world.machine.used(self.child.id());
        self.runner.measured(at, used);
        self.note.write(self.runner.ticket(), "running", at);
        if self.runner.is_due(at)
            && let Ok(held) = self.queue.hold(RUNNER_PATIENCE)
        {
            let _ = self.runner.publish(&held, self.world);
        }
    }
}

fn listen() -> Vec<(Signal, Arrivals)> {
    PASSED_ON
        .into_iter()
        .filter(|wanted| !is_ignored(*wanted))
        .chain([Signal::SIGCHLD])
        .filter_map(|wanted| {
            let arrivals = tokio::signal::unix::signal(SignalKind::from_raw(wanted as i32));
            Some((wanted, arrivals.ok()?))
        })
        .collect()
}

fn is_ignored(wanted: Signal) -> bool {
    let mut now = std::mem::MaybeUninit::<libc::sigaction>::uninit();
    // SAFETY: with no new action the call changes nothing, and it writes the present one where it
    // is told to.
    let read = unsafe { libc::sigaction(wanted as i32, std::ptr::null(), now.as_mut_ptr()) };
    // SAFETY: the call wrote `now` when it gave 0.
    read == 0 && unsafe { now.assume_init() }.sa_sigaction == libc::SIG_IGN
}

async fn next(arrivals: &mut [(Signal, Arrivals)]) -> Signal {
    std::future::poll_fn(|context| {
        for (wanted, arrivals) in arrivals.iter_mut() {
            if arrivals.poll_recv(context).is_ready() {
                return Poll::Ready(*wanted);
            }
        }
        Poll::Pending
    })
    .await
}

fn pass_on(status: ExitStatus) -> ExitCode {
    if let Some(code) = status.code() {
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    let number = status.signal().unwrap_or(0);
    if let Ok(ended_by) = Signal::try_from(number) {
        let _ = setrlimit(Resource::RLIMIT_CORE, 0, 0);
        // SAFETY: the default action replaces a handler, and no handler of this process is
        // relied on again: it ends here.
        let _ = unsafe { signal(ended_by, SigHandler::SigDfl) };
        let _ = raise(ended_by);
    }
    ExitCode::from(u8::try_from(128 + number).unwrap_or(1))
}

struct Note {
    folder: Option<PathBuf>,
    file: Option<PathBuf>,
    last: Option<(&'static str, u64)>,
}

impl Note {
    fn new() -> Self {
        Self {
            folder: std::env::var_os(HOLD_DIR)
                .filter(|folder| !folder.is_empty())
                .map(PathBuf::from),
            file: None,
            last: None,
        }
    }

    fn write(&mut self, ticket: u64, text: &'static str, now: u64) {
        let Some(folder) = &self.folder else {
            return;
        };
        if self
            .last
            .is_some_and(|(said, at)| said == text && now.saturating_sub(at) < NOTE_MS)
        {
            return;
        }
        self.last = Some((text, now));
        let beside = folder.join(format!(".{ticket}.new"));
        let file = folder.join(ticket.to_string());
        if std::fs::write(&beside, text).is_ok() && std::fs::rename(&beside, &file).is_ok() {
            self.file = Some(file);
        }
    }

    fn remove(&self) {
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capacity::request::Kind;

    #[test]
    fn a_wait_under_two_seconds_is_not_said_and_a_longer_one_is_said_once() {
        let mut notice = Notice::new(5_000);
        assert!(!notice.is_due(5_000));
        assert!(!notice.is_due(6_999));
        assert!(notice.is_due(7_000));
        assert!(!notice.is_due(7_001));
        assert!(!notice.is_due(60_000));
    }

    #[test]
    fn the_line_says_who_waits_for_how_much_and_behind_how_many() {
        let request = Request {
            place: Place::Other,
            since: 0,
            kind: Kind {
                project: String::new(),
                name: "foundryd".to_owned(),
                source: String::new(),
                test: true,
                code: true,
                level: String::new(),
                compiler: String::new(),
            },
        };
        assert_eq!(
            waits(&request, 16 * GB - 1, 10 * GB - 1, 1),
            "foundry: foundryd (test) waits for memory: needs 16 GB, 9 GB is free, 1 ahead"
        );
    }
}
