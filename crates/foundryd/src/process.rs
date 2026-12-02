#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Cursor;
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use nix::sys::signal::kill;

    use super::*;
    use crate::clock::Clock;

    struct Counted {
        left: usize,
        read: Arc<AtomicUsize>,
    }

    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(self.left).min(1000);
            buf[..n].fill(b'x');
            self.left -= n;
            self.read.fetch_add(n, Ordering::SeqCst);
            Ok(n)
        }
    }

    struct Scripted {
        steps: std::collections::VecDeque<std::io::Result<&'static [u8]>>,
    }

    impl Scripted {
        fn new(steps: Vec<std::io::Result<&'static [u8]>>) -> Self {
            Self {
                steps: steps.into(),
            }
        }
    }

    impl Read for Scripted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.steps.pop_front() {
                None => Ok(0),
                Some(Ok(bytes)) => {
                    buf[..bytes.len()].copy_from_slice(bytes);
                    Ok(bytes.len())
                }
                Some(Err(error)) => Err(error),
            }
        }
    }

    #[test]
    fn a_drain_reads_on_after_an_interrupted_read() {
        let pipe = Scripted::new(vec![
            Ok(b"ab"),
            Err(std::io::ErrorKind::Interrupted.into()),
            Ok(b"cd"),
        ]);
        assert_eq!(
            drain(Some(pipe), 4).join().unwrap(),
            (b"abcd".to_vec(), false)
        );
    }

    #[test]
    fn a_drain_ends_at_a_read_that_fails_and_keeps_what_came_before() {
        let pipe = Scripted::new(vec![
            Ok(b"ab"),
            Err(std::io::ErrorKind::BrokenPipe.into()),
            Ok(b"cd"),
        ]);
        assert_eq!(
            drain(Some(pipe), 4).join().unwrap(),
            (b"ab".to_vec(), false)
        );
    }

    #[test]
    fn a_drain_keeps_everything_up_to_the_limit_and_reports_no_overflow() {
        let (kept, over) = drain(Some(Cursor::new(b"abcd".to_vec())), 4)
            .join()
            .unwrap();
        assert_eq!(kept, b"abcd");
        assert!(!over);

        let (kept, over) = drain(Some(Cursor::new(b"ab".to_vec())), 4).join().unwrap();
        assert_eq!(kept, b"ab");
        assert!(!over);
    }

    #[test]
    fn a_drain_keeps_at_most_the_limit_and_reports_that_there_was_more() {
        let (kept, over) = drain(Some(Cursor::new(b"abcdefghij".to_vec())), 4)
            .join()
            .unwrap();
        assert_eq!(kept, b"abcd");
        assert!(over);
    }

    #[test]
    fn a_drain_reads_the_pipe_to_its_end_past_the_limit_over_many_reads() {
        let read = Arc::new(AtomicUsize::new(0));
        let pipe = Counted {
            left: 200_000,
            read: read.clone(),
        };
        let (kept, over) = drain(Some(pipe), 150_001).join().unwrap();
        assert_eq!(kept.len(), 150_001);
        assert!(kept.iter().all(|b| *b == b'x'));
        assert!(over);
        assert_eq!(
            read.load(Ordering::SeqCst),
            200_000,
            "the pipe was left unread"
        );
    }

    #[test]
    fn a_drain_of_no_pipe_keeps_nothing() {
        let (kept, over) = drain(None::<Cursor<Vec<u8>>>, 4).join().unwrap();
        assert!(kept.is_empty());
        assert!(!over);
    }

    fn pid_in(file: &Path) -> i32 {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(10) {
            if let Some(pid) = fs::read_to_string(file)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                return pid;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("no pid in {}", file.display());
    }

    fn goes_away(pid: i32) -> bool {
        let begun = Instant::now();
        while kill(Pid::from_raw(pid), None).is_ok() && begun.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(10));
        }
        kill(Pid::from_raw(pid), None).is_err()
    }

    #[test]
    fn kill_group_ends_a_grandchild_that_still_holds_the_pipe_after_the_leader_exits() {
        let dir = tempfile::tempdir().unwrap();
        let gpid_file = dir.path().join("gpid");
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "sleep 61.4173 &\necho $! > '{}'\nprintf ok",
                gpid_file.display()
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = Pid::from_raw(i32::try_from(child.id()).unwrap());
        let stdout = drain(child.stdout.take(), 1024);
        let gpid = pid_in(&gpid_file);

        let begun = Instant::now();
        while child.try_wait().unwrap().is_none() {
            assert!(
                begun.elapsed() < Duration::from_secs(10),
                "the shell never exited"
            );
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(200));
        assert!(
            !stdout.is_finished(),
            "the pipe closed while the sleeper held it"
        );

        kill_group(&mut child);

        let gone = goes_away(gpid);
        let begun = Instant::now();
        while !stdout.is_finished() && begun.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(10));
        }
        let finished = stdout.is_finished();
        let _ = killpg(group, Signal::SIGKILL);
        assert!(gone, "the grandchild outlived kill_group");
        assert!(finished, "the pipe stayed open after kill_group");
        assert_eq!(stdout.join().unwrap(), (b"ok".to_vec(), false));
    }

    #[test]
    fn kill_group_ends_and_reaps_a_running_leader_and_its_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let gpid_file = dir.path().join("gpid");
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(format!(
                "sleep 61.4179 &\necho $! > '{}'\nwait",
                gpid_file.display()
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = Pid::from_raw(i32::try_from(child.id()).unwrap());
        let gpid = pid_in(&gpid_file);

        kill_group(&mut child);

        let reaped = goes_away(group.as_raw());
        let gone = goes_away(gpid);
        let _ = killpg(group, Signal::SIGKILL);
        let _ = child.wait();
        assert!(reaped, "the leader was not reaped");
        assert!(gone, "the grandchild outlived kill_group");
    }

    struct Readings<F> {
        count: AtomicUsize,
        at: F,
    }

    impl<F: Fn(usize) -> Duration + Send + Sync> Readings<F> {
        fn new(at: F) -> Self {
            Self {
                count: AtomicUsize::new(0),
                at,
            }
        }
    }

    impl<F: Fn(usize) -> Duration + Send + Sync> Clock for Readings<F> {
        fn now(&self) -> Duration {
            (self.at)(self.count.fetch_add(1, Ordering::SeqCst))
        }
    }

    const LIMIT: Duration = Duration::from_secs(30);

    fn sh(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.arg("-c").arg(script);
        command
    }

    fn becomes_a_zombie(pid: i32) {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(10) {
            let stat = Command::new("ps")
                .args(["-o", "stat=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            if String::from_utf8_lossy(&stat.stdout)
                .trim()
                .starts_with('Z')
            {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("{pid} never exited");
    }

    #[test]
    fn a_command_that_exited_while_the_clock_jumped_past_the_limit_gives_its_exit() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let go = dir.path().join("go");
        let script = format!(
            "echo $$ > '{}'\nwhile [ ! -e '{}' ]; do sleep 0.01; done\nprintf ok\nexit 3",
            pid_file.display(),
            go.display()
        );
        let clock = Readings::new(|reading| {
            if reading == 0 {
                return Duration::ZERO;
            }
            if reading == 1 {
                fs::write(&go, "").unwrap();
                becomes_a_zombie(pid_in(&pid_file));
            }
            LIMIT * 2
        });

        let ran = run_bounded(&mut sh(&script), LIMIT, 1024, &clock, None);

        match ran {
            Ran::Exit {
                code,
                stdout,
                truncated,
                ..
            } => {
                assert_eq!(code, Some(3));
                assert_eq!(stdout, b"ok");
                assert!(!truncated);
            }
            other => panic!("not an exit: {other:?}"),
        }
    }

    #[test]
    fn a_hanging_command_and_its_grandchild_are_killed_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let gpid_file = dir.path().join("gpid");
        let script = format!(
            "echo $$ > '{}'\nsleep 61.4187 &\necho $! > '{}'\nwait",
            pid_file.display(),
            gpid_file.display()
        );
        let clock = Readings::new(|reading| {
            if reading == 0 {
                return Duration::ZERO;
            }
            pid_in(&gpid_file);
            LIMIT
        });

        let ran = run_bounded(&mut sh(&script), LIMIT, 1024, &clock, None);

        let leader = pid_in(&pid_file);
        let gpid = pid_in(&gpid_file);
        let reaped = goes_away(leader);
        let gone = goes_away(gpid);
        let _ = killpg(Pid::from_raw(leader), Signal::SIGKILL);
        assert!(matches!(ran, Ran::TimedOut), "{ran:?}");
        assert!(reaped, "the leader was not reaped");
        assert!(gone, "the grandchild outlived the limit");
    }

    #[test]
    fn output_past_the_limit_is_cut_and_says_so() {
        let clock = crate::clock::SystemClock;

        let ran = run_bounded(&mut sh("printf abcdefghij"), LIMIT, 4, &clock, None);
        match ran {
            Ran::Exit {
                stdout, truncated, ..
            } => {
                assert_eq!(stdout, b"abcd");
                assert!(truncated);
            }
            other => panic!("not an exit: {other:?}"),
        }

        let ran = run_bounded(&mut sh("printf abcdefghij >&2"), LIMIT, 4, &clock, None);
        match ran {
            Ran::Exit {
                stderr, truncated, ..
            } => {
                assert_eq!(stderr, b"abcd");
                assert!(truncated);
            }
            other => panic!("not an exit: {other:?}"),
        }

        let ran = run_bounded(&mut sh("printf abcd"), LIMIT, 4, &clock, None);
        match ran {
            Ran::Exit {
                stdout, truncated, ..
            } => {
                assert_eq!(stdout, b"abcd");
                assert!(!truncated);
            }
            other => panic!("not an exit: {other:?}"),
        }
    }

    #[test]
    fn stdin_bytes_reach_the_child_and_no_stdin_is_an_empty_one() {
        let clock = crate::clock::SystemClock;

        let ran = run_bounded(
            &mut Command::new("cat"),
            LIMIT,
            1024,
            &clock,
            Some(b"to the child".to_vec()),
        );
        match ran {
            Ran::Exit { code, stdout, .. } => {
                assert_eq!(code, Some(0));
                assert_eq!(stdout, b"to the child");
            }
            other => panic!("not an exit: {other:?}"),
        }

        let ran = run_bounded(&mut Command::new("cat"), LIMIT, 1024, &clock, None);
        match ran {
            Ran::Exit { code, stdout, .. } => {
                assert_eq!(code, Some(0));
                assert!(stdout.is_empty());
            }
            other => panic!("not an exit: {other:?}"),
        }
    }

    #[test]
    fn a_program_that_cannot_start_is_not_started() {
        let ran = run_bounded(
            &mut Command::new("/no/such/program"),
            LIMIT,
            1024,
            &crate::clock::SystemClock,
            None,
        );
        assert!(
            matches!(&ran, Ran::NotStarted(error) if error.kind() == std::io::ErrorKind::NotFound),
            "{ran:?}"
        );
    }
}
