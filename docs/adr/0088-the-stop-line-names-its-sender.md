# 88. The stop line names the process that sent the signal

Status: accepted, 2026-12-01

## Context

When foundryd stops on SIGTERM or SIGINT, the log line has to say who sent the signal, or nobody can tell what is stopping the daemon. `tokio::signal` gives no sender. These choices sit behind the line.

## Decision

- SIGTERM and SIGINT are handled by a `SA_SIGINFO` handler, which gives the sender's pid and uid. It is installed only after startup, so a signal before that keeps its default action.
- The handler does only async-signal-safe work: it saves `errno`, packs the signal, pid and uid into 12 bytes, makes one write of them to a self-pipe, and restores `errno`. The pipe is close-on-exec and non-blocking; a full pipe drops the record. Nothing is read, allocated, locked or logged in the handler.
- Each process is named by its executable name only, never its arguments. A command line can carry a secret the daemon does not hold (`PGPASSWORD=…`, `mysql -p…`, `curl -u user:pass`), and no hiding of it can be sure to catch every one, so no argument is kept or logged. On Linux no argument is read at all. On macOS the OS gives the arguments in the same block as the path the process was started from, and `sysinfo` drops them unparsed. A shell's builtin `kill` shows as the shell: `sh` on Linux, and on macOS the shell that `/bin/sh` starts (`bash` by default), because that `sh` runs it in its own process. Either way the parent's name still says who ran it.
- The sender and its parent are read after the signal, on the normal stop path, with `sysinfo`, so one code path covers both systems. On Linux the name is `/proc/<pid>/comm`, which anyone can read; on macOS it is the file name of the path the process was started from. Linux cuts `comm` to 15 bytes, so a 15-byte name is widened to the file name of `/proc/<pid>/exe` when that starts with it; a shorter name, such as `sh` for `dash`, is kept as the process was started. The read runs on the runtime's blocking pool and is bounded by `READ_SENDER_WITHIN`, because a `/proc` read can block. Past the bound the line gives the pid and uid and `gone` for each name, and the stop goes on. A read still stuck past the bound can hold the exit for up to `EXIT_WITHIN` more, which is how long `runtime.shutdown_timeout` waits for a blocking task. If the record cannot be read from the pipe, the daemon logs that and stops all the same, with the same exit code.
- A process can set its own name. Each run of characters in a name that Rust's `char::is_alphanumeric` does not count as a letter or number, and that are not printable ASCII, is made one space. That takes out line breaks, control characters, text direction marks and the invisible format characters, so no name can start a log line of its own or show the line reordered. A list of the characters to take out would miss some, so the rule names what is kept. The four Hangul filler letters (U+115F, U+1160, U+3164, U+FFA0) count as letters but show as nothing, so they are made a space too. Combining marks that count as letters are kept; they can change how the letter before them looks, but they cannot split or reorder the line. Then it is cut to 64 characters. A name that is empty after that is `gone`.
- A signal with pid 0 is logged as `from the kernel`. A sender that is gone has `its parent gone`; a parent whose pid is known but whose name cannot be read is `gone` with its pid.
- The update path's self-stop needs no code: a signal the daemon raises on itself names the daemon's own pid on Linux, and the kernel where the OS reports no sender.
- The test with a shell as the sender keeps the shell alive until the daemon is reaped, because a zombie still answers `kill -0`, so the shell's name can still be read when the daemon reads it.

## Code

- `crates/foundryd/src/daemon/stop_signal.rs`: `watch`
- `crates/foundryd/src/daemon/stop_signal.rs`: `handle`
- `crates/foundryd/src/daemon/stop_signal.rs`: `read_process`
- `crates/foundryd/src/daemon/stop_signal.rs`: `executable`
- `crates/foundryd/src/daemon/stop_signal.rs`: `described`
- `crates/foundryd/src/daemon/stop_signal.rs`: `line`
- `crates/foundryd/src/daemon/stop_signal.rs`: `shown`
- `crates/foundryd/src/daemon/stop_signal.rs`: `separates`
- `crates/foundryd/src/daemon.rs`: `READ_SENDER_WITHIN`
- `crates/foundryd/tests/daemon.rs`: `a_sigterm_from_a_shell_names_sh_and_its_parent_the_test`
