# Machine capacity

Product: Foundry. Rust compiles on a machine wait for memory instead of running the machine out of it.

Status: approved 2027-01-01, version 5. Read by the council in four rounds (Claude, Gemini, Grok, Codex and GLMu). On version 4, Gemini, Grok and GLMu approved it as written, and Claude on one condition, which version 5 meets. Codex did not: it asked for a stricter memory rule and for no compile to start after 5 minutes unless what it asks for is free. Version 5 closes the case it gave for the first and lessens the second. No council has read version 5. Tom approved it with the 5 minute rule as it stands. See [docs/specs/README.md](README.md) for build status.

## Why

Five Linux workers with 8 cores and 32 GB each ran out of memory 84 times between 2026-12-30 and 2027-01-01. 75 of those kills were read one by one. Nearly every large process among them was a Rust compile (`rustc` or `clippy-driver`), most of them at 8 to 16 GB. Two were Node processes, at 6 and 10 GB. Agents are not the cause: over a 30 second sample on the same workers, all the agents on a machine used 0.2 to 1.5 GB together, and compiles up to 22 GB.

Each kill fails a build or a test run that then starts again from nothing, often beside the same neighbours. 65 of the 84 also stopped the daemon, which #2918 fixes.

A machine's limits are its sessions, its load per core and its free disk. Free memory is measured and shown, and nothing acts on it. A limit on new work would not be enough either: two sessions that are already on a machine can start a 16 GB compile each in the same second.

## Goal

- Two compiles that do not fit in a machine's memory together run one after the other, whoever started them.
- Agents never wait, only compiles do.
- What a person started goes first, then gates, then the rest.
- A machine where a compile has waited for a minute takes no new issue.
- A person can see what waits and why.

Exit criterion: in the 7 days after every worker runs it, the five kernel logs show at most 4 kills of `rustc` and `clippy-driver`, against more than 70 in under three days, and the factory finishes at least as many runs as in the 7 days before.

## Out

- Making the compiles smaller. [foundryd-crates.md](foundryd-crates.md) does that for Foundry itself.
- Running tests, Node and every other heavy command. None of the kills that were read was a test binary, and two were Node. They still take memory, and the sum below counts what they use. If the week shows kills of them, they get a way into the same queue.
- Stopping a compile that runs. The rule for it is agreed: a last resort, the newest factory work first, never anything a person started. It is not built now, because cargo cannot be kept from noticing (see "Why nothing is stopped").
- A limit on free memory in Settings. "New work on a machine" does its job with nothing to set.
- macOS. The wrapper is set on Linux only, until it has been measured on a Mac.
- Work on Vims and in GitHub Actions. Each run there has a machine of its own.
- Limits on CPU. Load per core stays as it is.

## Decisions

| # | Question | Decision |
|---|---|---|
| MC1 | What waits | Each compile of a crate that is not from a registry or a git dependency, in any terminal Foundry opens on Linux: a person's, a session's, a gate's or a setup's |
| MC2 | How a compile is caught | `RUSTC_WRAPPER`. Cargo then starts every `rustc` and `clippy-driver` through the wrapper. Holding an agent's whole command from its hook was rejected: a hook cannot tell a heavy command from a light one, and sees nothing a person types. Holding a whole gate command was rejected too: its compiles would run beside each other unseen, and it would keep its peak reserved while its tests run |
| MC3 | Where the queue lives | In files under one lock, in the machine's `cache` folder. No server: a factory session's sandbox has no network and cannot reach the daemon, and the queue has to work while the daemon restarts |
| MC4 | How much a compile asks for | The highest peak it had on this machine in the last 7 days. Half the machine's memory when there is none |
| MC5 | Order | A person's, then a gate's, then everything else. Within each, the session or run that started first, then the lowest ticket |
| MC6 | New work | A machine where a compile has waited for a minute takes no new issue and no scheduled session |
| MC7 | When the wrapper itself fails | Before the compile has started, the compile runs as if there were no wrapper. After, the wrapper never starts it again |

## The wrapper

`install` and an update copy the binary to `<home>/bin/foundry-hold`, by writing beside it and renaming, since a wrapper can be running. A rolled back update puts the earlier one back. It is the same program as `foundryd`, and acts as the wrapper when it is started under that name. It is a copy and not a link, because a factory session's sandbox hides `<home>` but for the paths it lists. `<home>/bin` joins that list for reading, for every agent kind that is confined. A Codex build on a Mac is the exception: it is not granted `<home>/bin` ([ADR 212](../adr/0212-foundrys-terminals-on-linux-compile-through-foundry-hold.md)). It never goes in `cache`, which those sessions can write: one of them could then replace a program that a person's terminals run.

Foundry sets `RUSTC_WRAPPER` to it in a terminal it opens when all of these hold. Otherwise cargo would fail every build, or a wrapper someone chose would be lost.

- The file is there, and the terminal's sandbox, if it has one, may read it.
- The terminal's environment names no wrapper (`RUSTC_WRAPPER`, `CARGO_BUILD_RUSTC_WRAPPER`).
- Neither does the cargo config in the `CARGO_HOME` that terminal uses, nor one in the folder it opens in or a folder above it. A factory session has a `CARGO_HOME` of its own.

To turn the wait off in one terminal, run `unset RUSTC_WRAPPER`. Neither that nor an update makes cargo build anything again.

The wrapper runs its first argument with the rest, as they came. It waits first only when `CARGO_MANIFEST_DIR` is set and is outside the registry and git folders of `CARGO_HOME`, there is a `.rs` file among the arguments, and the crate is not a build script. All else, such as cargo's questions to `rustc`, runs at once. The compiler's output, exit code and signal are passed on as they are, and its jobserver is left alone. A signal the wrapper was started ignoring, as under `nohup`, the compiler ignores too.

## The queue

`<home>/cache/capacity/v1/` holds:

- **`lock`**, the one lock. Everything below is read and written under it. It is never held while waiting or compiling.
- **A record for each compile**, waiting or running: its ticket (the next number, given under the lock), its place in the order, whether it waits or runs, what it asked for, what it uses, and when it was last written. Replaced by renaming.
- **A life file for each record**, never replaced, empty and locked. The wrapper takes that lock, and the compiler inherits it. So it is free only when the wrapper, the compiler and its linker have all ended. A record whose life file can be locked is deleted. A process id would not do: each sandbox has its own numbering.
- **The peaks**, one file for each kind of compile. One that cannot be read counts as no peak.
- **When a compile last ran**, for the 5 minute rule.

The wrapper writes its record each second. A waiter that has not for 5 seconds is passed over until it does, so a build someone suspended holds nobody up. A waiter whose cargo has gone leaves. These times come from the machine's clock since boot, never the wall clock. Only the 7 days of the peaks are counted by the wall clock.

While a record that is alive cannot be read, nothing new goes: its compile may have asked for anything. A later release may add fields here, which an earlier one ignores, and may not change what one means.

Sessions can write in this folder. So each open refuses a link and anything that is not a plain file, reads at most 64 KB, and nothing in it is ever run or used as a path.

## Asking for memory

The **reserve** is a tenth of the machine's memory, and at least 1 GB. What a machine can **offer** is its memory less the reserve. The first in line goes when both hold:

1. what it asks for, and what all that run asked for, is at most the offer;
2. `available - reserve - sum of max(0, asked - used) over all that run >= what it asks for`.

The first keeps what compiles were promised within what there is. The second leaves room for everything that is not in the queue. While another compile runs, **available** is read, then a newer record of each that runs is awaited, then it is read again, and the lower of the two counts. What it uses is the lowest in its last 5 seconds. Otherwise memory that one of them has just let go of, and will take again, would be counted as free and as used. A running record that has not been written for 5 seconds is not awaited, and counts as using nothing, so all it asked for stays reserved. **Available** is `MemAvailable` in `/proc/meminfo`, read at that moment. **Used** is the memory of the compiler and all it started, without what is only mapped from files.

- Nothing asks for more than the offer.
- When nothing has run for 5 minutes and the first in line has waited that long, it goes without 2. Something outside the queue has the memory, and may never give it back. Without this, one large process that stays would stop every build on the machine. If memory does run out, a factory's compile is what the kernel kills (below).
- What the first in line asks for is looked up again just before it goes, since a compile of the same kind may have raised the peak.
- Only the first in line may go. A small one behind it waits too, or a large one would never find room.

**The kernel's choice.** For a compile that no person started, the wrapper raises `oom_score_adj` to 1000 for the compiler before it starts, and what the compiler starts inherits that. So when a machine runs out all the same, the kernel takes such a compile before a person's process, an agent or the daemon. A person's compile is left alone: raised, it would go before a factory's tests or Node. Where the score cannot be raised, the compile runs all the same, and does not get the 5 minute rule.

**A peak** is the highest that **used** was. The write each second raises the kept one as soon as it is passed, so a kill loses at most the last second. Nothing lowers it but time: the highest of each of the last 7 days is kept. A count of builds would not do. Five quick rebuilds after an edit would push out the one cold build, and the next two cold builds would start together.

It is kept by project (its id, not the worktree's path), crate, source file (its path from `CARGO_MANIFEST_DIR`), whether it is a test build, whether it makes code or only checks, its optimisation level, and the compiler's name.

## Why nothing is stopped

The first draft stopped the newest factory compile when memory ran low, and started it again under the same cargo. All five council seats found that this cannot be made safe. A library's metadata is handed to cargo before the part that takes the memory, so crates that depend on it may be reading what the second try writes. One warning has the same effect on a test build. A killed compiler does not give back the job tokens it took.

What is left is a compile that outgrows every peak it has had. The kernel may kill it, or a neighbour, as today. Its new peak is kept, so it asks for more next time.

## Gates and runs

A gate command and a setup command have a time limit, which the setup script counts. A second in which a compile of that command waits and none of them runs is not counted, up to the limit again. So a command ends by twice its limit, whatever the queue does. Nor does a process the kernel killed in such a second count as this command's (#2539). The script gives its command a folder, by an environment variable, and the wrapper says there each second what it does. What is older than 5 seconds is ignored.

A run's `limits.minutes` does count the wait.

## New work on a machine

A machine's sample gains two numbers: how many compiles wait, and how long the one that has waited longest has, wherever it is in the line. The daemon counts as the queue does, so a dead or suspended one is never counted.

When that is 60 seconds or more, the machine is skipped for a fresh claim and for a scheduled session, with the reason `vps: 2 compiles wait for memory`. This passes by itself, so it counts as busy, as the load limit does. It applies with no limits set. It does not apply to a gate, a review, a resume or other work on a run that exists, nor to a machine a person picks by name. A claim and a resume are placed by the same code today (`place_claim`), so the call has to say which it is.

## What a person sees

- In a terminal, while a compile waits: `foundry: foundryd (test) waits for memory: needs 16 GB, 9 GB is free, 1 ahead`. It goes to the terminal itself (`/dev/tty`), and nowhere when there is none. Cargo keeps what a compiler writes to its output and shows it again on later builds, when nothing waits.
- On a machine's card: `2 compiles wait for memory`, and nothing when none do.
- `foundryd capacity`, on the machine: each that runs or waits, in order, with its crate, what it asked for and uses, and how long it has run or waited. Names are cut to 80 characters and shown without control characters.

## Wire

- `MachineSample` gains `compiles_waiting` and `longest_wait_secs`, absent when 0. A machine that does not send them has nothing waiting.
- The create of a workspace for a scheduled session carries `scheduled: true`, so the terminal that sets it up is `other`. It is sent only to a machine that speaks `SCHEDULED_CREATE_SINCE` or later. An older one gets the create without it, and its setup is `person`.
- Nothing else. The place in the order and the project's id are in the environment of the terminal. They come from what the machine knows when it opens the terminal: a gate's workspace, a factory or scheduled session, the workspace made for one, or else a person's.

## Measured so far

On 2027-01-01, on one of the workers, with cargo 1.100.1 and prototypes:

- In two `bwrap` sandboxes built with the main flags of a live factory session's, two `cargo build`s waited for a lock held outside them, then ran in turn. The wrapper could read the machine's available memory. Killing a sandbox freed the lock.
- In the live session's own sandbox, `/proc/meminfo` is readable and `<home>/current/foundryd` is not.
- Changing the wrapper's content, size, time or path, or unsetting it, made cargo compile nothing again.
- `cargo clippy` starts the wrapper with `clippy-driver rustc …` for the workspace's crates.
- `CARGO_MANIFEST_DIR` is set for each of them.
- A process in such a sandbox could raise its `oom_score_adj`, and its child had it too. In a group held to 600 MB, a growing process at 1000 was killed and one of 450 MB at 0 lived, three times out of three.
- A line the wrapper writes to its error output shows at once, and again on a later build that compiles nothing.

On 2027-01-01, on `foundry-w1`, in a `bwrap` sandbox with the main flags of a live factory session's and with Claude Code 2.1.358's system call filter on (`Seccomp: 2`):

- A lock could be taken, and one held outside the sandbox was seen.
- `MemAvailable` was readable, and a file could be written and renamed.
- A child's `oom_score_adj` could be set to 1000, and its own child had it too.
- A lock that a child inherited stayed held after its parent ended, and was free once the child had ended.

So a Claude Code session can use the queue.

Not measured: a wrapper inside a live Codex session, whose sandbox filters system calls in its own way. Codex sessions do not get the variable until #2929 has checked that. Nor has the wrapper been measured on macOS, where it runs the compiler at once.

## Risks

- **Builds take longer on a busy machine.** About one compile of Foundry's own tests fits on a 32 GB worker at a time, and a waiting compile keeps its cargo job. Today two at once often end in a kill and a build from nothing.
- **An agent's command can time out while it waits.** Claude Code stops a command at the limit the agent gave it. The next try keeps the session's place in the order.
- **Factory builds can wait long** behind people and gates. The machine takes no more of them meanwhile.
- **A quick rebuild asks for as much as a cold build.** It keeps others waiting for less time than a cold one does. If the week shows that it costs much, the two get peaks of their own.
- **The first builds on a machine run one local crate at a time**, since each asks for half the memory until it has a peak.
- **A compile can be started into too little memory**, after 5 minutes in which nothing else ran. A factory's is then the one that is killed. A person's is weighed against that person's own processes, and the largest goes. The week counts both.
- **Dependencies do not wait.** Several cold builds at once take some memory that nobody asked for. The reserve, and the second rule, are for this.
- **Two samples are 5 seconds apart**, so a machine can get one more issue just as its first compile starts to wait. Its compiles still queue.
- **A session can write in the queue's folder**, so it can hold others up or jump the line. It can already fill the machine's memory.

## Changes to other work

- ADR 0179 says nothing in the repo sets `rustc-wrapper`. The first issue writes the ADR that amends it. Its reason, that sccache saves nothing, still holds.
- [session-permissions.md](session-permissions.md), SP4: `<home>/bin` joins what a factory session may read.

## Tests

- **Unit:** the two rules over a table of memory, records and requests; the order; which command lines wait; the key of a peak; each condition for setting the variable.
- **A property:** for any sequence of requests, what all that run asked for is never more than the offer.
- **Process tests, with real locks, a stand-in compiler and a stand-in for the machine's memory:** two that start at the same moment and do not fit run in turn; two that fit run together; a wrapper killed alone keeps its compiler counted; a killed waiter, a suspended one and one whose cargo has gone hold nobody up; nothing goes while a live record cannot be read; a compiler killed as it grows leaves its peak; five small builds after a large one do not lower what it asks for; the lock lasts through a real linker; a suspended runner that asked for little lets one that fits go; memory that a runner lets go of and takes again is not counted as free, also when its newest record is from before it let go; only a compile no person started has its score raised; a gate command's clock skips a wait, and ends by twice its limit; a link in the folder is not followed; a folder that cannot be opened runs the compile once.
- **Real cargo:** a small workspace with a library, its dependant, a test and a build script, built and checked with clippy through the wrapper, gives the same output and exit code as without it.
- **Sandbox:** each confined agent kind's settings let it read `<home>/bin`, not write there, and write in `cache/capacity`. A Codex build on a Mac is the exception: it is not granted `<home>/bin` ([ADR 212](../adr/0212-foundrys-terminals-on-linux-compile-through-foundry-hold.md)).
- **By hand, on a Linux worker:** two worktrees of Foundry run `cargo build --workspace --tests` at once in two factory sessions. They take turns, and the kernel log has no kill.

## Cut

1. **The wrapper and the queue.** `foundry-hold`, `foundryd capacity`, the files, the rules, the peaks, and the ADR. It starts with the run inside a live Claude Code session; #2929 checks it inside a Codex session. Nothing sets the variable yet. New `crates/foundryd/src/capacity/`.
2. **Foundry's terminals use it.** The copy, the variable and its conditions, the place in the order, the sandboxes, and the time limit of a gate command. After 1.
3. **What waits.** The two numbers in the sample, the rule for new work, and the line on the card. After 1.
4. **The week.** By hand, once 2 and 3 are on every worker and none of them names another wrapper. Read from the kernel logs every kill, by process, and count the runs, the compiles that queued and how long they waited. Then decide whether tests, Node or stopping need more.
