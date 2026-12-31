# 197. A check runs in a sandbox of its own

Status: accepted, 2026-12-31

## Context

A check is a program from outside Foundry ([plugins.md](../specs/plugins.md), "What a check can reach"). It runs on a worker, which holds GitHub tokens, gateway keys and other projects' code. The sandbox Claude Code gives a session starts from the whole machine and closes parts of it. A check needs the opposite: nothing, and then a short list.

## Decision

- The runner starts `bwrap` with an argument list. The sandbox holds the check's folder, the checkout and the diff, the system's programs and libraries, an empty `HOME` and a temporary folder. The first four are read-only. So are the few entries of `/etc` that programs need (the linker's cache, the alternatives, the certificates and OpenSSL's configuration) and the `foundryd` binary, at `/run/foundryd`. With `network: true` the proxy's socket is the one further mount. Nothing else of the machine is mounted, so there is no list of secrets to keep up to date.
- The first program in the sandbox is `foundryd check-start`. It reads the secrets and the input from its standard input, then starts the check's command with a cleared environment. So a secret is on no command line and not in the environment of `bwrap`.
- `check-start` writes a fixed line before it starts the check. An end without that line is a sandbox that did not start, and is never read as the check's own answer.
- The check has its own process namespace. When the runner ends the sandbox, the kernel ends every process in it, one that made its own session included. The runner also asks for the sandbox to end with the thread that started it, so a run blocks its thread until it is over.
- The sandbox always has its own network namespace. With `network: true` one Unix socket is mounted in it, and `check-start` carries a loopback port to that socket. The daemon's proxy is at the other end.
- The proxy resolves the name, refuses the request when any address it got is refused, and connects to an address it judged. It never resolves a name twice. An IPv4 address written inside an IPv6 one is refused. When the machine's own addresses cannot be listed, everything is refused.
- The proxy carries HTTP to port 80 and TLS to port 443. A tunnel whose first bytes are not a TLS handshake is closed.
- A package for another contract version or another stage is refused before anything starts.
- Each output stream is read up to 1 MiB. A secret's exact value is hidden before anything is kept, logged or returned. In a stream that was cut at the limit, the start of a value at its end is hidden too, wrapped or coloured as the hider reads it. Hiding takes nothing off the end of a stream that ended by itself, whatever the other did.
- What the check printed is kept for a person as one text: its standard error, then, when the check gave no valid answer, its standard output. Only the first 64 KiB of that text is kept, after secrets are hidden. So a long standard error can leave out the standard output, and a missing end does not mean that the check never printed it.
- A check reported as out of time keeps none of its output, and a sandbox that did not start keeps its standard error only. So an empty text on a time-out does not mean that the check printed nothing.

## Consequences

- The caller gives a checkout that holds no credential. The runner mounts what it is given.
- The public address that a cloud provider maps to a machine from outside is on none of its interfaces, so the proxy does not know it and does not refuse it.
- One `Runner` owns its scratch folder, and removes what an earlier one left there when it is made. The path of that folder has to be short enough for a Unix socket.
- A check that writes more than 1 MiB and does not end is reported as out of time.
- The sandbox does not limit memory or the number of processes. A check can slow its machine down until its minutes are over.
- Checks do not run on macOS.
- The tests in CI use a stand-in for `bwrap`. What the real sandbox closes is shown only by `crates/foundryd/tests/check_sandbox.rs`, run by hand on a Linux worker.

## Code

- `crates/foundryd/src/checks/mod.rs`: `Runner`, `Check`, `Outcome`, `Verdict`, `Reason`
- `crates/foundryd/src/checks/cage.rs`: `Cage`, `arguments`
- `crates/foundryd/src/checks/start.rs`: `STARTED`, `handed`, `command`
- `crates/foundryd/src/checks/proxy.rs`: `Proxy`, `Reach`, `is_refused`
- `crates/foundryd/src/interfaces.rs`: `interface_addresses`
- `crates/foundryd/src/checks/answer.rs`: `Finding`
- `crates/foundryd/src/git_auth.rs`: `with_only_path`
- `crates/foundryd/src/secrets.rs`: `hide_cut`
- `crates/foundryd/tests/check_sandbox.rs`
