//! Which process sent the SIGTERM or SIGINT that stops the daemon. `tokio::signal` gives no
//! sender, so the handler here reads it from the signal's `siginfo` and passes it on a pipe.
//! The handler does only what is async-signal-safe; reading the sender's command line and
//! logging happen after, on the normal stop path.

use std::ffi::c_void;
use std::io;
use std::os::fd::{AsFd as _, IntoRawFd as _};
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::libc;
use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::net::unix::pipe::Receiver;

/// The longest command line the stop line gives, in characters.
const CMD_LIMIT: usize = 200;

/// What the handler writes: the signal number, the sender's pid and its uid.
const RECORD: usize = 12;

/// The write end of the pipe the handler writes to, or -1 before [`watch`].
static WRITE_END: AtomicI32 = AtomicI32::new(-1);

/// A stop signal and the process the OS says sent it. A pid of 0 is the kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sent {
    pub signal: Signal,
    pub pid: i32,
    pub uid: u32,
}

/// What the OS tells of one process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Process {
    /// The command line, arguments joined by spaces. Empty when it cannot be read.
    pub cmd: String,
    pub parent: Option<i32>,
}

/// The signals the handler caught, as they arrive.
pub(super) struct Stops {
    pipe: Receiver,
}

/// Handles SIGTERM and SIGINT from now on, and gives the signals with their senders. A signal
/// before this call keeps its default action.
pub(super) fn watch() -> io::Result<Stops> {
    let (read, write) = nix::unistd::pipe()?;
    for end in [&read, &write] {
        fcntl(end.as_fd(), FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        fcntl(end.as_fd(), FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
    }
    // The write end lives as long as the process, for the handler to write to.
    WRITE_END.store(write.into_raw_fd(), Ordering::SeqCst);
    let action = SigAction::new(
        SigHandler::SigAction(handle),
        SaFlags::SA_RESTART,
        SigSet::empty(),
    );
    for signal in [
        nix::sys::signal::Signal::SIGTERM,
        nix::sys::signal::Signal::SIGINT,
    ] {
        // SAFETY: `handle` does only async-signal-safe work: it reads its arguments, makes one
        // `write` and restores `errno`.
        unsafe { sigaction(signal, &action) }?;
    }
    Ok(Stops {
        pipe: Receiver::from_owned_fd(read)?,
    })
}

/// The signal handler. It allocates nothing, takes no lock and logs nothing.
extern "C" fn handle(signo: libc::c_int, info: *mut libc::siginfo_t, _context: *mut c_void) {
    let errno = Errno::last_raw();
    let (pid, uid) = if info.is_null() {
        (0, 0)
    } else {
        // SAFETY: with SA_SIGINFO the kernel passes a valid `siginfo_t` to the handler.
        unsafe { sender(&*info) }
    };
    let mut record = [0u8; RECORD];
    record[..4].copy_from_slice(&signo.to_ne_bytes());
    record[4..8].copy_from_slice(&pid.to_ne_bytes());
    record[8..].copy_from_slice(&uid.to_ne_bytes());
    let fd = WRITE_END.load(Ordering::SeqCst);
    if fd >= 0 {
        // SAFETY: `fd` is the pipe's write end, open for the process's life, and `record` is
        // 12 valid bytes. A write this short is atomic; a full pipe drops it.
        unsafe { libc::write(fd, record.as_ptr().cast(), RECORD) };
    }
    Errno::set_raw(errno);
}

/// The pid and uid `info` names as the sender.
///
/// # Safety
/// `info` must be the `siginfo_t` of a signal with a sender, as a handler is given.
#[cfg(target_os = "linux")]
unsafe fn sender(info: &libc::siginfo_t) -> (i32, u32) {
    // SAFETY: the caller holds the contract above.
    unsafe { (info.si_pid(), info.si_uid()) }
}

/// The pid and uid `info` names as the sender.
///
/// # Safety
/// `info` must be the `siginfo_t` of a signal with a sender, as a handler is given.
#[cfg(not(target_os = "linux"))]
unsafe fn sender(info: &libc::siginfo_t) -> (i32, u32) {
    (info.si_pid, info.si_uid)
}

impl Stops {
    /// Waits for the next stop signal.
    pub(super) async fn recv(&mut self) -> io::Result<Sent> {
        let mut record = [0u8; RECORD];
        let mut have = 0;
        while have < RECORD {
            self.pipe.readable().await?;
            match self.pipe.try_read(&mut record[have..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => have += n,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        decode(&record)
    }
}

/// The stop signal a 12-byte record holds.
fn decode(record: &[u8; RECORD]) -> io::Result<Sent> {
    let int = |at: usize| <[u8; 4]>::try_from(&record[at..at + 4]).expect("four bytes");
    let signal = Signal::try_from(i32::from_ne_bytes(int(0)))
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(Sent {
        signal,
        pid: i32::from_ne_bytes(int(4)),
        uid: u32::from_ne_bytes(int(8)),
    })
}

/// Reads the process `pid` from the OS, or `None` when it is gone.
pub(super) fn read_process(pid: i32) -> Option<Process> {
    let pid = Pid::from_u32(u32::try_from(pid).ok()?);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let process = system.process(pid)?;
    let cmd: Vec<_> = process.cmd().iter().map(|a| a.to_string_lossy()).collect();
    Some(Process {
        cmd: cmd.join(" "),
        parent: process
            .parent()
            .and_then(|parent| i32::try_from(parent.as_u32()).ok())
            .filter(|parent| *parent > 0),
    })
}

/// The log line for `sent`, with processes read by `read` and each command line passed through
/// `hide`, which hides the secrets the daemon holds.
pub(super) fn line(
    sent: Sent,
    read: impl Fn(i32) -> Option<Process>,
    hide: impl Fn(&str) -> String,
) -> String {
    let name = sent.signal.as_str();
    if sent.pid == 0 {
        return format!("{name} from the kernel; stopping, terminals keep running");
    }
    let (pid, uid) = (sent.pid, sent.uid);
    let process = read(pid);
    let cmd = shown(process.as_ref(), &hide);
    let parent = match process.as_ref().and_then(|process| process.parent) {
        Some(parent) => format!(
            "its parent {parent}: {}",
            shown(read(parent).as_ref(), &hide)
        ),
        None => "its parent gone".to_owned(),
    };
    format!("{name} from pid {pid} (uid {uid}): {cmd}; {parent}; stopping, terminals keep running")
}

/// [`line`] with the reading done apart from the runtime's threads and bounded by `limit`: a
/// read that does not finish, or fails, gives the line with every command line `gone`, so the
/// stop is never held up. Reading `/proc/<pid>/cmdline` can block on a process that holds its
/// memory lock.
pub(super) async fn described(
    sent: Sent,
    read: impl Fn(i32) -> Option<Process> + Send + 'static,
    hide: impl Fn(&str) -> String + Send + 'static,
    limit: Duration,
) -> String {
    let task = tokio::task::spawn_blocking(move || line(sent, read, hide));
    match tokio::time::timeout(limit, task).await {
        Ok(Ok(line)) => line,
        // Nothing is read, so there is no command line to hide.
        _ => line(sent, |_| None, str::to_owned),
    }
}

/// A command line as the log gives it, or `gone`. Control characters become spaces and runs of
/// white space one, so no argument can start a line of its own in the log. Held secrets and
/// token-shaped words are hidden before the cut: a cut before the `@` of
/// `https://user:token@host`, or inside a token, would leave nothing to recognise and the start
/// of it would be logged.
fn shown(process: Option<&Process>, hide: &impl Fn(&str) -> String) -> String {
    match process {
        Some(process) if !process.cmd.is_empty() => {
            let one_line: String = process
                .cmd
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            let one_line = one_line.split_whitespace().collect::<Vec<_>>().join(" ");
            let hidden = crate::sessions::brief::tokens_hidden(&hide(&one_line));
            hidden.chars().take(CMD_LIMIT).collect()
        }
        _ => "gone".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `line` with a hider that holds `held-value-1234` and then redacts, as `hide_known` does.
    fn line(sent: Sent, read: impl Fn(i32) -> Option<Process>) -> String {
        super::line(sent, read, |text| {
            crate::secrets::redact(&text.replace("held-value-1234", "***"))
        })
    }

    fn term(pid: i32) -> Sent {
        Sent {
            signal: Signal::SIGTERM,
            pid,
            uid: 1000,
        }
    }

    fn process(cmd: &str, parent: Option<i32>) -> Option<Process> {
        Some(Process {
            cmd: cmd.into(),
            parent,
        })
    }

    #[test]
    fn a_signal_from_the_kernel_says_so() {
        let line = line(term(0), |_| panic!("nothing is read for the kernel"));

        assert_eq!(
            line,
            "SIGTERM from the kernel; stopping, terminals keep running"
        );
    }

    #[test]
    fn the_line_names_the_sender_and_its_parent() {
        let line = line(term(42), |pid| match pid {
            42 => process("kill -TERM 7", Some(41)),
            41 => process("sh -c kill", Some(1)),
            _ => None,
        });

        assert_eq!(
            line,
            "SIGTERM from pid 42 (uid 1000): kill -TERM 7; its parent 41: sh -c kill; \
             stopping, terminals keep running"
        );
    }

    #[test]
    fn a_sender_that_is_gone_has_no_parent_either() {
        let line = line(term(42), |_| None);

        assert_eq!(
            line,
            "SIGTERM from pid 42 (uid 1000): gone; its parent gone; \
             stopping, terminals keep running"
        );
    }

    #[test]
    fn a_parent_whose_command_line_cannot_be_read_is_gone() {
        let line = line(term(42), |pid| match pid {
            42 => process("kill", Some(41)),
            41 => process("", Some(1)),
            _ => None,
        });

        assert_eq!(
            line,
            "SIGTERM from pid 42 (uid 1000): kill; its parent 41: gone; \
             stopping, terminals keep running"
        );
    }

    #[test]
    fn a_sender_with_an_unreadable_command_line_is_gone_but_keeps_its_parent() {
        let line = line(term(42), |pid| match pid {
            42 => process("", Some(41)),
            41 => process("init", None),
            _ => None,
        });

        assert!(
            line.contains("(uid 1000): gone; its parent 41: init;"),
            "{line}"
        );
    }

    #[test]
    fn a_parent_that_exited_is_gone_with_its_pid() {
        let line = line(term(42), |pid| match pid {
            42 => process("kill", Some(41)),
            _ => None,
        });

        assert!(line.contains("kill; its parent 41: gone;"), "{line}");
    }

    #[test]
    fn sigint_has_the_same_line_with_its_own_name() {
        let sent = Sent {
            signal: Signal::SIGINT,
            pid: 5,
            uid: 0,
        };

        let text = line(sent, |_| process("x", None));

        assert!(text.starts_with("SIGINT from pid 5 (uid 0): x;"), "{text}");
        assert_eq!(
            line(Sent { pid: 0, ..sent }, |_| None),
            "SIGINT from the kernel; stopping, terminals keep running"
        );
    }

    #[test]
    fn a_long_command_line_is_cut_to_200_characters() {
        let long = "a".repeat(300);

        let line = line(term(42), |_| process(&long, None));

        assert!(line.contains(&format!(": {};", "a".repeat(200))), "{line}");
        assert!(!line.contains(&"a".repeat(201)), "{line}");
    }

    #[test]
    fn a_cut_in_the_middle_of_multi_byte_characters_does_not_panic() {
        let long = "é".repeat(300);

        let line = line(term(42), |_| process(&long, None));

        assert!(line.contains(&format!(": {};", "é".repeat(200))), "{line}");
        assert!(!line.contains(&"é".repeat(201)), "{line}");
    }

    #[test]
    fn a_password_in_a_url_is_hidden() {
        let line = line(term(42), |_| {
            process("git clone https://user:secret@host/x", None)
        });

        assert!(line.contains("https://***@host/x"), "{line}");
        assert!(!line.contains("secret"), "{line}");
    }

    /// The command line is redacted before it is cut: a cut between the password and the `@`
    /// would leave `redact` nothing to hide, and the start of the password would be logged.
    #[test]
    fn a_url_whose_at_sign_lies_past_the_cut_does_not_leak_its_password() {
        let cmd = format!("{}https://user:hunter2hunter2@host/x", "a".repeat(185));

        let line = line(term(42), |_| process(&cmd, None));

        assert!(!line.contains("hunter"), "{line}");
        assert!(!line.contains("user:"), "{line}");
    }

    #[test]
    fn reading_this_process_gives_its_command_line_and_parent() {
        let me = i32::try_from(std::process::id()).unwrap();

        let read = read_process(me).expect("this process is there");

        assert!(!read.cmd.is_empty());
        assert_eq!(
            read.parent,
            Some(i32::try_from(std::os::unix::process::parent_id()).unwrap())
        );
    }

    #[test]
    fn reading_a_process_that_exited_and_was_reaped_gives_none() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        child.wait().unwrap();

        assert_eq!(read_process(pid), None);
    }

    #[test]
    fn a_held_value_in_an_argument_is_hidden() {
        let cmd = r#"curl -H "Authorization: Bearer held-value-1234" https://host"#;

        let line = line(term(42), |_| process(cmd, None));

        assert!(!line.contains("held-value-1234"), "{line}");
        assert!(line.contains("Bearer ***"), "{line}");
    }

    #[test]
    fn a_held_value_past_the_cut_is_hidden_before_the_cut() {
        let cmd = format!("{}held-value-1234", "a ".repeat(98));

        let line = line(term(42), |_| process(&cmd, None));

        assert!(!line.contains("held-valu"), "{line}");
    }

    #[test]
    fn a_token_shaped_word_no_store_holds_is_hidden() {
        let line = line(term(42), |_| {
            process("GH_TOKEN=ghp_ab12cd34ef56gh78ij90 gh api", None)
        });

        assert!(!line.contains("ghp_ab12cd34ef56gh78ij90"), "{line}");
        assert!(line.contains("gh api"), "{line}");
    }

    #[test]
    fn control_characters_in_an_argument_do_not_split_the_line() {
        let line = line(term(42), |_| process("a\nb\rc\td\u{1b}e", None));

        assert!(!line.chars().any(char::is_control), "{line:?}");
        assert!(line.contains(": a b c d e;"), "{line:?}");
    }

    #[test]
    fn a_decoded_signal_that_is_not_a_known_one_is_invalid_data() {
        let error = decode(&record(0, 1, 2)).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_record_decodes_to_its_signal_pid_and_uid() {
        let sent = decode(&record(libc::SIGINT, 42, 1000)).unwrap();

        assert_eq!(
            sent,
            Sent {
                signal: Signal::SIGINT,
                pid: 42,
                uid: 1000
            }
        );
    }

    fn record(signo: i32, pid: i32, uid: u32) -> [u8; RECORD] {
        let mut record = [0u8; RECORD];
        record[..4].copy_from_slice(&signo.to_ne_bytes());
        record[4..8].copy_from_slice(&pid.to_ne_bytes());
        record[8..].copy_from_slice(&uid.to_ne_bytes());
        record
    }

    #[tokio::test]
    async fn a_reader_that_blocks_past_the_limit_gives_gone() {
        let read = |_pid: i32| {
            std::thread::sleep(std::time::Duration::from_secs(5));
            None
        };

        let line = described(term(42), read, |t| t.to_owned(), Duration::from_millis(50)).await;

        assert!(
            line.starts_with("SIGTERM from pid 42 (uid 1000): gone; its parent gone;"),
            "{line}"
        );
    }

    #[tokio::test]
    async fn a_reader_that_answers_in_time_gives_its_line() {
        let read = |_pid: i32| process("kill", None);

        let line = described(term(42), read, |t| t.to_owned(), Duration::from_secs(5)).await;

        assert!(line.contains("(uid 1000): kill;"), "{line}");
    }
}
