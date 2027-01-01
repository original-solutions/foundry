# 210. A Rust compile waits for memory behind one wrapper

Status: accepted, 2027-01-01. Amends [179](0179-a-machine-setup-does-not-install-sccache.md).

## Context

Rust compiles ran the five Linux workers out of memory 84 times in under three days. [machine-capacity.md](../specs/machine-capacity.md) makes each compile of a local crate wait until its memory fits. Cargo starts every `rustc` and `clippy-driver` through the program `RUSTC_WRAPPER` names, and nothing else sees each compile, whoever started it.

ADR 179 decided that nothing in the repo sets `rustc-wrapper`, so that a machine builds with no setting changed. Its reason was that sccache saved no time.

## Decision

- **Foundry may set one wrapper, `foundry-hold`, and no other.** It does not cache, and it changes nothing a compiler writes. It only decides when a compile starts. What ADR 179 measured about sccache still holds, and the machine setup still leaves sccache out. No file in the repo names a wrapper: Foundry sets the variable in the terminals it opens, as [ADR 0212](0212-foundrys-terminals-on-linux-compile-through-foundry-hold.md) says.
- **The wrapper is `foundryd` under another name.** `main` looks at the name it was started under before it reads any argument. A second binary would have to be built, shipped and updated beside the first.
- **A wrapper that fails gets out of the way.** Until the compiler has started, any error of the queue runs the compiler at once. After that no error starts it again, since cargo may already have read what the first one wrote.
- **The queue is files under one lock.** A factory session's sandbox cannot reach the daemon, and the queue has to work while the daemon restarts. A compile is alive while its life file is locked. The compiler and its linker inherit that lock, so a wrapper killed alone leaves its compile counted.
- **The machine is one small interface.** `Machine` reads the memory, reads what a compiler uses and raises its score. Linux has the only real one. Elsewhere the wrapper runs the compiler at once.
- **The stand-in for the machine is in every build.** `FOUNDRY_HOLD_MACHINE` names a folder of numbers that are read in place of the machine's, so the process tests run the program that ships, on macOS too. It gives nobody anything new: who can set it can also unset the wrapper.

## Consequences

- A wrapper that a person chose, sccache included, is not replaced: the spec's conditions for setting the variable leave such a terminal alone.
- The name `foundry-hold` has a meaning to `foundryd`. A copy or a link of the binary with that name is the wrapper and nothing else.
- Setting, changing or unsetting the wrapper makes cargo build nothing again.
- On Linux, what a compiler started is found through `/proc/<pid>/task/*/children`.

## Code

- `crates/foundryd/src/main.rs`: `held_command`
- `crates/foundryd/src/capacity/mod.rs`: `held_command`, `hold`, `waiting`
- `crates/foundryd/src/capacity/wrapper.rs`: `run_at_once`, `compile`
- `crates/foundryd/src/capacity/queue.rs`: `Queue`, `remove_ended`
- `crates/foundryd/src/capacity/turn.rs`: `Waiter`, `Runner`
- `crates/foundryd/src/capacity/machine.rs`: `Machine`, `StandIn`, `of_this_machine`
- `crates/foundryd/src/plain_file.rs`: `Folder`
