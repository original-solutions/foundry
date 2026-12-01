use std::ffi::{OsStr, c_void};
use std::io;
use std::os::fd::{AsFd as _, IntoRawFd as _};
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl};
use nix::libc;
use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::net::unix::pipe::Receiver;

const NAME_LIMIT: usize = 64;

const CUT_NAME: usize = 15;

const RECORD: usize = 12;

static WRITE_END: AtomicI32 = AtomicI32::new(-1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Sent {
    pub signal: Signal,
    pub pid: i32,
    pub uid: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Process {
    pub name: String,
    pub parent: Option<i32>,
}

pub(super) struct Stops {
    pipe: Receiver,
}

pub(super) fn watch() -> io::Result<Stops> {
    let (read, write) = nix::unistd::pipe()?;
    for end in [&read, &write] {
        fcntl(end.as_fd(), FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        fcntl(end.as_fd(), FcntlArg::F_SETFL(OFlag::O_NONBLOCK))?;
    }
    WRITE_END.store(write.into_raw_fd(), Ordering::SeqCst);
    let action = SigAction::new(
        SigHandler::SigAction(handle),
        SaFlags::SA_RESTART,
        SigSet::empty(),
    );
    for signal in [Signal::SIGTERM, Signal::SIGINT] {
        // SAFETY: `handle` does only async-signal-safe work.
        unsafe { sigaction(signal, &action) }?;
    }
    Ok(Stops {
        pipe: Receiver::from_owned_fd(read)?,
    })
}

extern "C" fn handle(signo: libc::c_int, info: *mut libc::siginfo_t, _context: *mut c_void) {
    let errno = Errno::last_raw();
    let (pid, uid) = if info.is_null() {
        (0, 0)
    } else {
        // SAFETY: with SA_SIGINFO the kernel passes a valid `siginfo_t` to the handler.
        unsafe { sender(&*info) }
    };
    let record = encode(signo, pid, uid);
    let fd = WRITE_END.load(Ordering::SeqCst);
    if fd >= 0 {
        // SAFETY: `fd` is the pipe's write end and `record` is 12 valid bytes.
        unsafe { libc::write(fd, record.as_ptr().cast(), RECORD) };
    }
    Errno::set_raw(errno);
}

fn encode(signo: i32, pid: i32, uid: u32) -> [u8; RECORD] {
    let mut record = [0u8; RECORD];
    record[..4].copy_from_slice(&signo.to_ne_bytes());
    record[4..8].copy_from_slice(&pid.to_ne_bytes());
    record[8..].copy_from_slice(&uid.to_ne_bytes());
    record
}

#[cfg(target_os = "linux")]
unsafe fn sender(info: &libc::siginfo_t) -> (i32, u32) {
    // SAFETY: `info` is the siginfo_t the kernel passes a SA_SIGINFO handler.
    unsafe { (info.si_pid(), info.si_uid()) }
}

#[cfg(not(target_os = "linux"))]
unsafe fn sender(info: &libc::siginfo_t) -> (i32, u32) {
    (info.si_pid, info.si_uid)
}

impl Stops {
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

pub(super) fn read_process(pid: i32) -> Option<Process> {
    let pid = Pid::from_u32(u32::try_from(pid).ok()?);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let process = system.process(pid)?;
    Some(Process {
        name: executable(process.name(), process.exe()),
        parent: process
            .parent()
            .and_then(|parent| i32::try_from(parent.as_u32()).ok())
            .filter(|parent| *parent > 0),
    })
}

fn executable(name: &OsStr, exe: Option<&Path>) -> String {
    let name = name.to_string_lossy();
    let widened = exe
        .and_then(Path::file_name)
        .map(OsStr::to_string_lossy)
        .filter(|file| name.len() == CUT_NAME && file.starts_with(name.as_ref()));
    widened.unwrap_or(name).into_owned()
}

pub(super) fn line(sent: Sent, read: impl Fn(i32) -> Option<Process>) -> String {
    let signal = sent.signal.as_str();
    if sent.pid == 0 {
        return format!("{signal} from the kernel; stopping, terminals keep running");
    }
    let (pid, uid) = (sent.pid, sent.uid);
    let process = read(pid);
    let name = shown(process.as_ref());
    let parent = match process.as_ref().and_then(|process| process.parent) {
        Some(parent) => format!("its parent {parent}: {}", shown(read(parent).as_ref())),
        None => "its parent gone".to_owned(),
    };
    format!(
        "{signal} from pid {pid} (uid {uid}): {name}; {parent}; stopping, terminals keep running"
    )
}

fn separates(c: char) -> bool {
    let blank_letter = matches!(c, '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}');
    blank_letter || !(c.is_alphanumeric() || c.is_ascii_graphic())
}

pub(super) async fn described(
    sent: Sent,
    read: impl Fn(i32) -> Option<Process> + Send + 'static,
    limit: Duration,
) -> String {
    let task = tokio::task::spawn_blocking(move || line(sent, read));
    match tokio::time::timeout(limit, task).await {
        Ok(Ok(line)) => line,
        _ => line(sent, |_| None),
    }
}

fn shown(process: Option<&Process>) -> String {
    let one_line = process.map_or_else(String::new, |process| {
        process
            .name
            .split(separates)
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    });
    if one_line.is_empty() {
        return "gone".to_owned();
    }
    one_line.chars().take(NAME_LIMIT).collect()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::path::Path;

    use super::*;

    fn term(pid: i32) -> Sent {
        Sent {
            signal: Signal::SIGTERM,
            pid,
            uid: 1000,
        }
    }

    fn process(name: &str, parent: Option<i32>) -> Option<Process> {
        Some(Process {
            name: name.into(),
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
            42 => process("sh", Some(41)),
            41 => process("claude", Some(1)),
            _ => None,
        });

        assert_eq!(
            line,
            "SIGTERM from pid 42 (uid 1000): sh; its parent 41: claude; \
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
    fn a_parent_whose_name_cannot_be_read_is_gone() {
        let line = line(term(42), |pid| match pid {
            42 => process("sh", Some(41)),
            41 => process("", Some(1)),
            _ => None,
        });

        assert_eq!(
            line,
            "SIGTERM from pid 42 (uid 1000): sh; its parent 41: gone; \
             stopping, terminals keep running"
        );
    }

    #[test]
    fn a_sender_with_an_unreadable_name_is_gone_but_keeps_its_parent() {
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
            42 => process("sh", Some(41)),
            _ => None,
        });

        assert!(line.contains("sh; its parent 41: gone;"), "{line}");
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
    fn a_long_name_is_cut_to_64_characters() {
        let long = "a".repeat(100);

        let line = line(term(42), |_| process(&long, None));

        assert!(line.contains(&format!(": {};", "a".repeat(64))), "{line}");
        assert!(!line.contains(&"a".repeat(65)), "{line}");
    }

    #[test]
    fn a_cut_in_the_middle_of_multi_byte_characters_does_not_panic() {
        let long = "é".repeat(100);

        let line = line(term(42), |_| process(&long, None));

        assert!(line.contains(&format!(": {};", "é".repeat(64))), "{line}");
        assert!(!line.contains(&"é".repeat(65)), "{line}");
    }

    #[test]
    fn control_characters_in_a_name_do_not_split_the_line() {
        let line = line(term(42), |_| process("a\nb\rc\td\u{1b}e", None));

        assert!(!line.chars().any(char::is_control), "{line:?}");
        assert!(line.contains(": a b c d e;"), "{line:?}");
    }

    #[test]
    fn invisible_and_direction_characters_in_a_name_become_one_space() {
        let invisible = [
            '\u{00ad}',
            '\u{061c}',
            '\u{180e}',
            '\u{200b}',
            '\u{200d}',
            '\u{200e}',
            '\u{200f}',
            '\u{202a}',
            '\u{202e}',
            '\u{2060}',
            '\u{2066}',
            '\u{2069}',
            '\u{feff}',
            '\u{fff9}',
            '\u{fffb}',
            '\u{110bd}',
            '\u{1bca0}',
            '\u{1d173}',
            '\u{e0001}',
            '\u{e0041}',
            '\u{e007f}',
            '\u{fe0f}',
            '\u{0301}',
            '\u{115f}',
            '\u{1160}',
            '\u{3164}',
            '\u{ffa0}',
        ];

        for mark in invisible {
            let line = line(term(42), |_| process(&format!("a{mark}b"), None));

            assert!(
                line.contains(": a b;"),
                "U+{:04X}: {line:?}",
                u32::from(mark)
            );
            assert!(line.is_ascii(), "U+{:04X}: {line:?}", u32::from(mark));
        }
    }

    #[test]
    fn a_name_of_only_blank_letters_is_gone() {
        let line = line(term(42), |_| {
            process("\u{3164}\u{115f}\u{1160}\u{ffa0}", None)
        });

        assert!(line.contains("(uid 1000): gone;"), "{line:?}");
    }

    #[test]
    fn letters_digits_and_printable_ascii_in_a_name_are_kept() {
        let line = line(term(42), |_| process("Zürich-東京_v2.1+x~@", None));

        assert!(line.contains(": Zürich-東京_v2.1+x~@;"), "{line}");
    }

    #[test]
    fn white_space_runs_collapse_to_one_space() {
        let line = line(term(42), |_| process("a \n\t b  ", None));

        assert!(line.contains(": a b;"), "{line}");
    }

    #[test]
    fn a_name_of_only_white_space_is_gone() {
        let line = line(term(42), |_| process(" \n\t", None));

        assert!(line.contains("(uid 1000): gone;"), "{line}");
    }

    #[test]
    fn a_name_cut_by_linux_is_widened_to_the_executable_it_starts() {
        let name = executable(
            OsStr::new("daemon-01234567"),
            Some(Path::new("/target/deps/daemon-0123456789abcdef")),
        );

        assert_eq!(name, "daemon-0123456789abcdef");
    }

    #[test]
    fn a_name_the_executable_does_not_start_with_is_kept() {
        let name = executable(OsStr::new("sh"), Some(Path::new("/usr/bin/dash")));

        assert_eq!(name, "sh");
    }

    #[test]
    fn a_short_name_is_kept_though_the_executable_starts_with_it() {
        let name = executable(
            OsStr::new("python3"),
            Some(Path::new("/usr/bin/python3.12")),
        );

        assert_eq!(name, "python3");
    }

    #[test]
    fn a_cut_name_whose_executable_cannot_be_read_is_kept() {
        let name = executable(OsStr::new("daemon-01234567"), None);

        assert_eq!(name, "daemon-01234567");
    }

    #[test]
    fn a_cut_name_with_an_unrelated_executable_is_kept() {
        let name = executable(
            OsStr::new("daemon-01234567"),
            Some(Path::new("/usr/bin/other-0123456789abcdef")),
        );

        assert_eq!(name, "daemon-01234567");
    }

    #[test]
    fn reading_this_process_gives_its_executable_name_and_parent() {
        let me = i32::try_from(std::process::id()).unwrap();
        let exe = std::env::current_exe().unwrap();

        let read = read_process(me).expect("this process is there");

        assert_eq!(
            read.name,
            exe.file_name().unwrap().to_string_lossy().as_ref()
        );
        assert_eq!(
            read.parent,
            Some(i32::try_from(std::os::unix::process::parent_id()).unwrap())
        );
    }

    #[test]
    fn reading_a_shell_gives_its_name_and_none_of_its_arguments() {
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 30; : PGPASSWORD=hunter2"])
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();

        let read = read_process(pid);
        child.kill().unwrap();
        child.wait().unwrap();

        let read = read.expect("the shell is there");
        assert!(!read.name.contains("hunter2"), "{read:?}");
        assert!(!read.name.contains("sleep"), "{read:?}");
        if cfg!(target_os = "linux") {
            assert_eq!(read.name, "sh");
        }
    }

    #[test]
    fn a_secret_in_the_senders_argv0_never_becomes_its_name() {
        use std::os::unix::process::CommandExt as _;

        let mut child = std::process::Command::new("sleep")
            .arg0("PGPASSWORD=hunter2 -pX")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();

        let read = read_process(pid);
        child.kill().unwrap();
        child.wait().unwrap();

        let read = read.expect("the sleep is there");
        assert!(!read.name.contains("hunter2"), "{read:?}");
        assert!(!read.name.contains("PGPASSWORD"), "{read:?}");
        assert_eq!(read.name, "sleep");
    }

    #[test]
    fn reading_a_process_that_exited_and_was_reaped_gives_none() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        child.wait().unwrap();

        assert_eq!(read_process(pid), None);
    }

    #[test]
    fn a_decoded_signal_that_is_not_a_known_one_is_invalid_data() {
        let error = decode(&encode(0, 1, 2)).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_record_decodes_to_its_signal_pid_and_uid() {
        let sent = decode(&encode(libc::SIGINT, 42, 1000)).unwrap();

        assert_eq!(
            sent,
            Sent {
                signal: Signal::SIGINT,
                pid: 42,
                uid: 1000
            }
        );
    }

    #[tokio::test]
    async fn a_reader_that_blocks_past_the_limit_gives_gone() {
        let read = |_pid: i32| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            process("sh", None)
        };

        let line = described(term(42), read, Duration::from_millis(50)).await;

        assert!(
            line.starts_with("SIGTERM from pid 42 (uid 1000): gone; its parent gone;"),
            "{line}"
        );
        assert!(!line.contains("sh;"), "{line}");
    }

    #[tokio::test]
    async fn the_daemons_bound_lets_a_read_of_50_ms_name_the_sender() {
        let read = |_pid: i32| {
            std::thread::sleep(Duration::from_millis(50));
            process("sh", None)
        };

        let line = described(term(42), read, crate::daemon::READ_SENDER_WITHIN).await;

        assert!(line.contains("(uid 1000): sh;"), "{line}");
    }

    #[tokio::test]
    async fn the_daemons_bound_gives_gone_for_a_read_of_3_s() {
        let read = |_pid: i32| {
            std::thread::sleep(Duration::from_secs(3));
            process("sh", None)
        };

        let line = described(term(42), read, crate::daemon::READ_SENDER_WITHIN).await;

        assert!(line.contains("(uid 1000): gone;"), "{line}");
    }

    #[tokio::test]
    async fn a_reader_that_answers_in_time_gives_its_line() {
        let read = |_pid: i32| process("sh", None);

        let line = described(term(42), read, Duration::from_secs(5)).await;

        assert!(line.contains("(uid 1000): sh;"), "{line}");
    }
}
