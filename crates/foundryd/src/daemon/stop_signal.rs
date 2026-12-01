//! Which process sent the SIGTERM or SIGINT that stops the daemon. `tokio::signal` gives no
//! sender, so the handler here reads it from the signal's `siginfo` and passes it on a pipe.

/// The signals that stop the daemon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Signal {
    Term,
    Int,
}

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

/// Reads the process `pid` from the OS, or `None` when it is gone.
pub(super) fn read_process(_pid: i32) -> Option<Process> {
    todo!()
}

/// The log line for `sent`, with processes read by `read`.
pub(super) fn line(_sent: Sent, _read: impl Fn(i32) -> Option<Process>) -> String {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(pid: i32) -> Sent {
        Sent {
            signal: Signal::Term,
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
            signal: Signal::Int,
            pid: 5,
            uid: 0,
        };

        let line = line(sent, |_| process("x", None));

        assert!(line.starts_with("SIGINT from pid 5 (uid 0): x;"), "{line}");
        assert_eq!(
            super::line(Sent { pid: 0, ..sent }, |_| None),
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
}
