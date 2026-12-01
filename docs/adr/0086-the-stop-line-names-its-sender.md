# 86. The stop line names the process that sent the signal

Status: accepted, 2026-12-01

## Context

When foundryd stops on SIGTERM or SIGINT, the log line has to say who sent the signal, or nobody can tell what is stopping the daemon. `tokio::signal` gives no sender. These choices sit behind the line.

## Decision

- SIGTERM and SIGINT are handled by a `SA_SIGINFO` handler, which gives the sender's pid and uid. It is installed only after startup, so a signal before that keeps its default action.
- The handler does only async-signal-safe work: it saves `errno`, packs the signal, pid and uid into 12 bytes, makes one write of them to a self-pipe, and restores `errno`. The pipe is close-on-exec and non-blocking; a full pipe drops the record. Nothing is read, allocated, locked or logged in the handler.
- The sender and its parent are read after the signal, on the normal stop path, with `sysinfo` (`/proc` on Linux, `sysctl` on macOS), so one code path covers both. The read runs on the runtime's blocking pool and is bounded by `READ_SENDER_WITHIN`, because reading `/proc/<pid>/cmdline` of a process that holds its memory lock can block. Past the bound the line gives the pid and uid and `gone` for each command line, and the stop goes on. A read still stuck past the bound can hold the exit for up to `EXIT_WITHIN` more, which is how long `runtime.shutdown_timeout` waits for a blocking task. If the record cannot be read from the pipe, the daemon logs that and stops all the same, with the same exit code.
- A command line has each control character made a space and each run of white space made one space, so no argument can start a log line of its own. Then the secrets the daemon holds (`hide_known`) and token-shaped words are hidden, and only then is it cut to 200 characters. A cut inside a secret would leave nothing to recognise, and the start of it would be logged.
- A signal with pid 0 is logged as `from the kernel`. A sender that is gone has `its parent gone`; a parent whose pid is known but whose command line cannot be read is `gone` with its pid.
- The update path's self-stop needs no code: a signal the daemon raises on itself names the daemon's own pid on Linux, and the kernel where the OS reports no sender.
- The test with a shell as the sender keeps the shell alive until the daemon is reaped, because a zombie still answers `kill -0`, so the shell's command line can still be read when the daemon reads it.

## Code

- `crates/foundryd/src/daemon/stop_signal.rs`: `watch`
- `crates/foundryd/src/daemon/stop_signal.rs`: `handle`
- `crates/foundryd/src/daemon/stop_signal.rs`: `read_process`
- `crates/foundryd/src/daemon/stop_signal.rs`: `described`
- `crates/foundryd/src/daemon/stop_signal.rs`: `line`
- `crates/foundryd/src/daemon/stop_signal.rs`: `shown`
- `crates/foundryd/src/daemon.rs`: `READ_SENDER_WITHIN`
- `crates/foundryd/tests/daemon.rs`: `a_sigterm_from_a_shell_is_logged_with_that_shells_pid_and_its_kill`
