use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use nix::errno::Errno;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;

use crate::clock::Clock;

const POLL: Duration = Duration::from_millis(10);

const GRACE_POLLS: u32 = 100;

pub(crate) const PROBE_LIMIT: Duration = Duration::from_secs(30);

const PROBE_OUTPUT: usize = 64 * 1024;

const OUTPUT_AT_MOST: usize = 128 << 20;

#[derive(Debug)]
pub enum Ran {
    Exit {
        code: Option<i32>,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        stdout_cut: bool,
        stderr_cut: bool,
        held: bool,
    },
    TimedOut,
    NotStarted(std::io::Error),
}

pub(crate) fn program_file(command: &[String], search: Option<&OsStr>) -> Option<PathBuf> {
    let name = command.first()?;
    let candidate = if name.contains('/') {
        PathBuf::from(name)
    } else {
        std::env::split_paths(search?)
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(|dir| dir.join(name))
            .find(|path| executable(path))?
    };
    std::fs::canonicalize(candidate).ok()
}

pub(crate) fn lacks_program(command: &[String], search: Option<&OsStr>) -> bool {
    let there = |path: &Path| match std::fs::metadata(path) {
        Ok(found) => found.is_file(),
        Err(error) => error.kind() == std::io::ErrorKind::PermissionDenied,
    };
    match (command.first(), search) {
        (Some(program), _) if program.contains('/') => !there(Path::new(program)),
        (Some(program), Some(search)) => !std::env::split_paths(search)
            .filter(|dir| !dir.as_os_str().is_empty())
            .any(|dir| there(&dir.join(program))),
        (None, _) | (_, None) => false,
    }
}

fn executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

fn signal_group(leader: u32, signal: Option<Signal>) -> nix::Result<()> {
    let group = i32::try_from(leader)
        .ok()
        .filter(|group| *group > 1)
        .ok_or(Errno::ESRCH)?;
    killpg(Pid::from_raw(group), signal)
}

pub(crate) fn no_group_of(leader: u32) -> bool {
    signal_group(leader, None).is_err()
}

pub(crate) fn kill_group_of(leader: u32) {
    let _ = signal_group(leader, Some(Signal::SIGKILL));
}

pub(crate) fn group_is_gone(child: &Child) -> bool {
    no_group_of(child.id())
}

pub fn kill_group(child: &mut Child) {
    kill_group_of(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

pub fn drain<R: Read + Send + 'static>(
    pipe: Option<R>,
    limit: usize,
) -> JoinHandle<(Vec<u8>, bool)> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut over = false;
        let Some(mut pipe) = pipe else {
            return (kept, over);
        };
        let mut buf = [0u8; 64 * 1024];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let room = limit.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                    over |= n > room;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        (kept, over)
    })
}

pub(crate) fn ran(what: &str, command: &mut Command, clock: &dyn Clock) -> Result<String, String> {
    let printed = probed(what, command, PROBE_OUTPUT, clock)?;
    Ok(format!(
        "{}{}",
        String::from_utf8_lossy(&printed.stdout),
        String::from_utf8_lossy(&printed.stderr)
    ))
}

pub(crate) struct Printed {
    pub(crate) stdout: Vec<u8>,
    stderr: Vec<u8>,
    pub(crate) truncated: bool,
}

pub(crate) fn probed(
    what: &str,
    command: &mut Command,
    output_limit: usize,
    clock: &dyn Clock,
) -> Result<Printed, String> {
    match run_bounded(command, PROBE_LIMIT, output_limit, clock, None) {
        Ran::Exit {
            code: Some(0),
            stdout,
            stderr,
            stdout_cut,
            stderr_cut,
            ..
        } => Ok(Printed {
            stdout,
            stderr,
            truncated: stdout_cut || stderr_cut,
        }),
        Ran::Exit { code, stderr, .. } => {
            let stderr = String::from_utf8_lossy(&stderr);
            let last = stderr.lines().rfind(|line| !line.trim().is_empty());
            let code = code.map_or_else(
                || "was killed by a signal".to_owned(),
                |code| format!("exited with code {code}"),
            );
            Err(match last {
                Some(line) => format!("{what} {code}: {}", line.trim()),
                None => format!("{what} {code}"),
            })
        }
        Ran::TimedOut => Err(format!(
            "{what} did not finish in {} s",
            PROBE_LIMIT.as_secs()
        )),
        Ran::NotStarted(error) => Err(format!("{what} did not start: {error}")),
    }
}

pub fn run_bounded(
    command: &mut Command,
    limit: Duration,
    output_limit: usize,
    clock: &dyn Clock,
    stdin: Option<Vec<u8>>,
) -> Ran {
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let started = clock.now();
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Ran::NotStarted(error),
    };
    if let (Some(mut pipe), Some(bytes)) = (child.stdin.take(), stdin) {
        thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
        });
    }
    let stdout = drain(child.stdout.take(), output_limit);
    let stderr = drain(child.stderr.take(), output_limit);
    let mut status = None;
    let mut held = false;
    loop {
        if status.is_none() {
            match child.try_wait() {
                Ok(found) => status = found,
                Err(error) => {
                    kill_group(&mut child);
                    return Ran::NotStarted(error);
                }
            }
        }
        if status.is_some() && stdout.is_finished() && stderr.is_finished() {
            break;
        }
        if clock.now().saturating_sub(started) >= limit {
            held = status.is_some();
            if status.is_none() {
                status = child.try_wait().ok().flatten();
            }
            kill_group(&mut child);
            if status.is_none() || !drained(&stdout, &stderr) {
                return Ran::TimedOut;
            }
            break;
        }
        thread::sleep(POLL);
    }
    let (stdout, stdout_cut) = stdout.join().unwrap_or_default();
    let (stderr, stderr_cut) = stderr.join().unwrap_or_default();
    Ran::Exit {
        code: status.and_then(|status| status.code()),
        stdout,
        stderr,
        stdout_cut,
        stderr_cut,
        held,
    }
}

fn drained<T>(stdout: &JoinHandle<T>, stderr: &JoinHandle<T>) -> bool {
    for _ in 0..GRACE_POLLS {
        if stdout.is_finished() && stderr.is_finished() {
            return true;
        }
        thread::sleep(POLL);
    }
    stdout.is_finished() && stderr.is_finished()
}

pub async fn output_within(
    command: &mut tokio::process::Command,
    limit: Duration,
) -> Option<std::io::Result<Output>> {
    let mut child = match command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(error) => return Some(Err(error)),
    };
    let mut group = KillGroupOnDrop(child.id().and_then(|pid| i32::try_from(pid).ok()));
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let waited = tokio::time::timeout(limit, async {
        let (status, out, err) = tokio::join!(
            child.wait(),
            read_all(stdout.as_mut(), OUTPUT_AT_MOST),
            read_all(stderr.as_mut(), OUTPUT_AT_MOST)
        );
        Ok(Output {
            status: status?,
            stdout: out?,
            stderr: err?,
        })
    })
    .await;
    match waited {
        Ok(output) => {
            group.0 = None;
            Some(output)
        }
        Err(_) => {
            kill_all(child, group.0.take()).await;
            None
        }
    }
}

struct KillGroupOnDrop(Option<i32>);

impl Drop for KillGroupOnDrop {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
        }
    }
}

async fn kill_all(mut child: tokio::process::Child, group: Option<i32>) {
    drop(KillGroupOnDrop(group));
    let _ = child.start_kill();
    let _ = child.wait().await;
}

pub(crate) async fn stdout_within(
    what: &str,
    command: &mut tokio::process::Command,
    limit: Duration,
) -> Result<String, String> {
    let output = match output_within(command, limit).await {
        Some(Ok(output)) => output,
        Some(Err(_)) => return Err(format!("{what} did not start")),
        None => return Err(format!("{what} did not finish in time")),
    };
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(code) => Err(format!("{what} exited with code {code}")),
        None => Err(format!("{what} was stopped by a signal")),
    }
}

pub(crate) async fn exit_code_within(
    command: &mut tokio::process::Command,
    limit: Duration,
) -> Result<i32, &'static str> {
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "spawn failed")?;
    let mut group = KillGroupOnDrop(child.id().and_then(|pid| i32::try_from(pid).ok()));
    let Ok(waited) = tokio::time::timeout(limit, child.wait()).await else {
        kill_all(child, group.0.take()).await;
        return Err("timed out");
    };
    group.0 = None;
    waited
        .map_err(|_| "wait failed")?
        .code()
        .ok_or("stopped by a signal")
}

async fn read_all<R: tokio::io::AsyncRead + Unpin>(
    pipe: Option<&mut R>,
    at_most: usize,
) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(pipe) = pipe {
        let mut kept = tokio::io::AsyncReadExt::take(&mut *pipe, at_most as u64);
        tokio::io::AsyncReadExt::read_to_end(&mut kept, &mut bytes).await?;
        let dropped = tokio::io::copy(pipe, &mut tokio::io::sink()).await?;
        if dropped > 0 {
            return Err(std::io::Error::other(format!(
                "the output is over {at_most} bytes"
            )));
        }
    }
    Ok(bytes)
}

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

    #[tokio::test]
    async fn a_command_given_up_on_before_it_ends_leaves_no_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let gpid_file = dir.path().join("gpid");
        let mut command = tokio::process::Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 61.4175 &\necho $! > '{}'\nwait",
            gpid_file.display()
        ));
        let waiting =
            tokio::spawn(
                async move { exit_code_within(&mut command, Duration::from_secs(60)).await },
            );
        let gpid = tokio::task::spawn_blocking(move || pid_in(&gpid_file))
            .await
            .unwrap();

        waiting.abort();
        let given_up_on = waiting.await.unwrap_err().is_cancelled();

        let gone = goes_away(gpid);
        let _ = kill(Pid::from_raw(gpid), Signal::SIGKILL);
        assert!(given_up_on);
        assert!(gone, "the grandchild outlived the command");
    }

    #[tokio::test]
    async fn an_output_read_given_up_on_leaves_no_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let gpid_file = dir.path().join("gpid");
        let mut command = tokio::process::Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 61.4201 &\necho $! > '{}'\nwait",
            gpid_file.display()
        ));
        let waiting =
            tokio::spawn(async move { output_within(&mut command, Duration::from_secs(60)).await });
        let gpid = tokio::task::spawn_blocking(move || pid_in(&gpid_file))
            .await
            .unwrap();

        waiting.abort();
        let given_up_on = waiting.await.unwrap_err().is_cancelled();

        let gone = goes_away(gpid);
        let _ = kill(Pid::from_raw(gpid), Signal::SIGKILL);
        assert!(given_up_on);
        assert!(gone, "the grandchild outlived the command");
    }

    #[tokio::test]
    async fn an_output_read_cut_short_by_an_outer_limit_leaves_no_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let gpid_file = dir.path().join("gpid");
        let mut command = tokio::process::Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 61.4203 &\necho $! > '{}'\nwait",
            gpid_file.display()
        ));
        let outer = Duration::from_secs(30);
        let waiting = tokio::spawn(async move {
            tokio::time::timeout(outer, output_within(&mut command, outer * 2)).await
        });
        let gpid = tokio::task::spawn_blocking(move || pid_in(&gpid_file))
            .await
            .unwrap();

        tokio::time::pause();
        tokio::time::advance(outer).await;
        let cut_short = waiting.await.unwrap().is_err();

        let gone = goes_away(gpid);
        let _ = kill(Pid::from_raw(gpid), Signal::SIGKILL);
        assert!(cut_short);
        assert!(gone, "the grandchild outlived the outer limit");
    }

    #[tokio::test]
    async fn an_output_read_at_its_own_limit_ends_the_group_and_reaps_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let gpid_file = dir.path().join("gpid");
        let mut command = tokio::process::Command::new("sh");
        command.arg("-c").arg(format!(
            "echo $$ > '{}'\nsleep 61.4209 &\necho $! > '{}'\nwait",
            pid_file.display(),
            gpid_file.display()
        ));
        let limit = Duration::from_secs(30);
        let waiting = tokio::spawn(async move { output_within(&mut command, limit).await });
        let (leader, gpid) =
            tokio::task::spawn_blocking(move || (pid_in(&pid_file), pid_in(&gpid_file)))
                .await
                .unwrap();

        tokio::time::pause();
        tokio::time::advance(limit).await;
        let output = waiting.await.unwrap();

        let reaped = kill(Pid::from_raw(leader), None).is_err();
        let gone = goes_away(gpid);
        let _ = kill(Pid::from_raw(gpid), Signal::SIGKILL);
        assert!(output.is_none(), "{output:?}");
        assert!(reaped, "the command was not reaped");
        assert!(gone, "the grandchild outlived the limit");
    }

    #[tokio::test]
    async fn an_output_read_that_ends_by_itself_leaves_what_the_command_started() {
        let dir = tempfile::tempdir().unwrap();
        let gpid_file = dir.path().join("gpid");
        let mut command = tokio::process::Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 61.4207 > /dev/null 2>&1 &\necho $! > '{}'\nexit 0",
            gpid_file.display()
        ));

        let output = output_within(&mut command, Duration::from_secs(60)).await;

        let gpid = pid_in(&gpid_file);
        let begun = Instant::now();
        let mut alive = true;
        while alive && begun.elapsed() < Duration::from_millis(500) {
            alive = kill(Pid::from_raw(gpid), None).is_ok();
            thread::sleep(Duration::from_millis(10));
        }
        let _ = kill(Pid::from_raw(gpid), Signal::SIGKILL);
        assert!(
            matches!(&output, Some(Ok(output)) if output.status.code() == Some(0)),
            "{output:?}"
        );
        assert!(alive, "the group was killed after the command ended");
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
                stdout_cut,
                stderr_cut,
                held,
                ..
            } => {
                assert_eq!(code, Some(3));
                assert_eq!(stdout, b"ok");
                assert!(!stdout_cut && !stderr_cut);
                assert!(!held);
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
    fn a_leader_seen_to_exit_before_the_limit_while_a_grandchild_holds_its_pipes_is_a_held_exit() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let gpid_file = dir.path().join("gpid");
        let script = format!(
            "echo $$ > '{}'\nsleep 61.4197 &\necho $! > '{}'\nprintf ok",
            pid_file.display(),
            gpid_file.display()
        );
        let clock = Readings::new(|_| {
            let Some(leader) = fs::read_to_string(&pid_file)
                .ok()
                .and_then(|text| text.trim().parse::<i32>().ok())
            else {
                return Duration::ZERO;
            };
            let stat = Command::new("ps")
                .args(["-o", "stat=", "-p", &leader.to_string()])
                .output()
                .unwrap();
            if !stat.status.success() && stat.stdout.is_empty() {
                LIMIT
            } else {
                Duration::ZERO
            }
        });

        let ran = run_bounded(&mut sh(&script), LIMIT, 1024, &clock, None);

        let leader = pid_in(&pid_file);
        let gpid = pid_in(&gpid_file);
        let gone = goes_away(gpid);
        let _ = killpg(Pid::from_raw(leader), Signal::SIGKILL);
        match ran {
            Ran::Exit {
                code, stdout, held, ..
            } => {
                assert_eq!(code, Some(0));
                assert_eq!(stdout, b"ok");
                assert!(held);
            }
            other => panic!("not an exit: {other:?}"),
        }
        assert!(gone, "the grandchild outlived the limit");
    }

    fn reaped(pid_file: &Path) -> bool {
        let Some(leader) = fs::read_to_string(pid_file)
            .ok()
            .and_then(|text| text.trim().parse::<i32>().ok())
        else {
            return false;
        };
        let stat = Command::new("ps")
            .args(["-o", "stat=", "-p", &leader.to_string()])
            .output()
            .unwrap();
        !stat.status.success() && stat.stdout.is_empty()
    }

    #[test]
    fn a_pipe_held_past_the_limit_by_a_process_outside_the_group_is_a_time_out_not_a_wait() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let gpid_file = dir.path().join("gpid");
        let left = dir.path().join("left");
        let script = format!(
            "echo $$ > '{pid}'\nperl -MPOSIX -e 'POSIX::setsid() or die; open(my $f, \">\", shift) or die; close $f; exec @ARGV' '{left}' sleep 61.4199 &\necho $! > '{gpid}'\nwhile [ ! -e '{left}' ]; do sleep 0.01; done\nprintf ok",
            pid = pid_file.display(),
            gpid = gpid_file.display(),
            left = left.display()
        );
        let clock = Arc::new(Readings::new({
            let pid_file = pid_file.clone();
            move |_| {
                if reaped(&pid_file) {
                    LIMIT
                } else {
                    Duration::ZERO
                }
            }
        }));
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn({
            let clock = clock.clone();
            move || {
                let _ = tx.send(run_bounded(
                    &mut sh(&script),
                    LIMIT,
                    1024,
                    clock.as_ref(),
                    None,
                ));
            }
        });

        let ran = rx.recv_timeout(Duration::from_secs(10));

        let gpid = pid_in(&gpid_file);
        let _ = kill(Pid::from_raw(gpid), Signal::SIGKILL);
        let ran = ran.expect("the call waited on a pipe held outside its group");
        assert!(matches!(ran, Ran::TimedOut), "{ran:?}");
    }

    #[test]
    fn output_past_the_limit_is_cut_and_says_so() {
        let clock = crate::clock::SystemClock;

        let ran = run_bounded(&mut sh("printf abcdefghij"), LIMIT, 4, &clock, None);
        match ran {
            Ran::Exit {
                stdout,
                stdout_cut,
                stderr_cut,
                ..
            } => {
                assert_eq!(stdout, b"abcd");
                assert!(stdout_cut && !stderr_cut);
            }
            other => panic!("not an exit: {other:?}"),
        }

        let ran = run_bounded(&mut sh("printf abcdefghij >&2"), LIMIT, 4, &clock, None);
        match ran {
            Ran::Exit {
                stderr,
                stdout_cut,
                stderr_cut,
                ..
            } => {
                assert_eq!(stderr, b"abcd");
                assert!(stderr_cut && !stdout_cut);
            }
            other => panic!("not an exit: {other:?}"),
        }

        let ran = run_bounded(&mut sh("printf abcd"), LIMIT, 4, &clock, None);
        match ran {
            Ran::Exit {
                stdout,
                stdout_cut,
                stderr_cut,
                ..
            } => {
                assert_eq!(stdout, b"abcd");
                assert!(!stdout_cut && !stderr_cut);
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

    mod a_pipe_kept_up_to_its_cap {
        use super::*;

        #[tokio::test]
        async fn a_pipe_that_holds_more_than_its_cap_is_an_error() {
            let mut pipe: &[u8] = b"abcde";
            let read = read_all(Some(&mut pipe), 4).await;
            assert!(read.is_err(), "{read:?}");
        }

        #[tokio::test]
        async fn a_pipe_that_holds_exactly_its_cap_is_kept_whole() {
            let mut pipe: &[u8] = b"abcd";
            assert_eq!(read_all(Some(&mut pipe), 4).await.unwrap(), b"abcd");
        }

        #[tokio::test]
        async fn a_pipe_well_over_its_cap_is_read_to_its_end() {
            let held = vec![b'x'; 200_000];
            let mut pipe = held.as_slice();
            let read = read_all(Some(&mut pipe), 1000).await;
            assert!(read.is_err());
            assert_eq!(pipe.len(), 0, "the pipe was left unread");
        }

        async fn printed(bytes: usize, to: &str) -> std::io::Result<Output> {
            let mut command = tokio::process::Command::new("sh");
            command
                .arg("-c")
                .arg(format!("head -c {bytes} /dev/zero {to}"));
            output_within(&mut command, Duration::from_secs(60))
                .await
                .expect("the command was not left to end")
        }

        #[tokio::test]
        async fn a_command_that_prints_over_the_cap_on_stdout_is_an_error() {
            let whole = printed(OUTPUT_AT_MOST, "").await.unwrap();
            assert_eq!(whole.stdout.len(), OUTPUT_AT_MOST);
            drop(whole);
            assert!(printed(OUTPUT_AT_MOST + 1, "").await.is_err());
        }

        #[tokio::test]
        async fn a_command_that_prints_over_the_cap_on_stderr_is_an_error() {
            let whole = printed(OUTPUT_AT_MOST, ">&2").await.unwrap();
            assert_eq!(whole.stderr.len(), OUTPUT_AT_MOST);
            drop(whole);
            assert!(printed(OUTPUT_AT_MOST + 1, ">&2").await.is_err());
        }

        #[test]
        fn the_cap_is_above_the_most_one_file_read_asks_for() {
            assert_eq!(OUTPUT_AT_MOST, 128 << 20);
            assert!(OUTPUT_AT_MOST as u64 > crate::factory::file_read::TEXTS_CAP);
        }
    }
}

#[cfg(test)]
mod a_program_on_the_search_path {
    use super::*;

    #[test]
    fn a_program_is_looked_for_in_every_folder_of_the_search_path() {
        let root = tempfile::tempdir().unwrap();
        let [empty, folder, dangling, holds] =
            ["empty", "folder", "dangling", "holds"].map(|name| root.path().join(name));
        for dir in [&empty, &folder, &dangling, &holds] {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::create_dir(folder.join("codex")).unwrap();
        std::os::unix::fs::symlink(root.path().join("gone"), dangling.join("codex")).unwrap();
        std::fs::write(holds.join("codex"), "").unwrap();
        let lacks = |dirs: &[&Path]| {
            let search = std::env::join_paths(dirs).unwrap();
            lacks_program(&["codex".to_owned()], Some(&search))
        };

        assert!(lacks(&[&empty, &folder, &dangling]));
        assert!(!lacks(&[&empty, &folder, &dangling, &holds]));
        assert!(!lacks_program(&["codex".to_owned()], None));
        assert!(!lacks_program(&[], Some(holds.as_os_str())));
    }

    #[test]
    fn a_program_in_a_folder_the_daemon_may_not_read_is_not_called_missing() {
        let root = tempfile::tempdir().unwrap();
        let shut = root.path().join("shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::write(shut.join("codex"), "").unwrap();
        let mode = |bits| {
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(bits)).unwrap();
        };

        mode(0o000);
        let lacks = lacks_program(&["codex".to_owned()], Some(shut.as_os_str()));
        mode(0o700);

        assert!(!lacks);
    }
}
