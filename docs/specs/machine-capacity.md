# Machine capacity

Product: Foundry. Heavy work on a machine waits for memory instead of running the machine out of it.

Status: draft 2027-01-01. See [docs/specs/README.md](README.md) for build status.

## Why

Five Linux workers with 8 cores and 32 GB each ran out of memory 84 times between 2026-12-30 and 2027-01-01. 75 of those kills were read one by one. Nearly every large process among them was a Rust compile (`rustc` or `clippy-driver`), most of them at 8 to 16 GB. Two were Node processes, at 6 and 10 GB. Agents are not the cause: over a 30 second sample on the same workers, all the agents on a machine used 0.2 to 1.5 GB together, and compiles up to 22 GB.

Each kill fails a build or a test run that then starts again from nothing, often beside the same neighbours. 65 of the 84 also stopped the daemon, which #2918 fixes.

A machine's limits are its sessions, its load per core and its free disk. Free memory is measured and shown, and nothing acts on it. A limit on new work would not be enough either: two sessions that are already on a machine can start a 16 GB compile each in the same second.

## Goal

- Two compiles that do not fit in a machine's memory together run one after the other, whoever started them.
- Agents never wait. Only compiles, and the commands named here, do.
- What a person started goes first, then work that is already under way, then new issues.
- A machine with work waiting for memory takes no new issue.
- A person sees what waits and why.

Exit criterion: over 7 days of ordinary factory work on the same five workers, no compile that Foundry held is killed for lack of memory. Measured from each kernel log, as the 84 were.

## Out

- Making the compiles smaller. [foundryd-crates.md](foundryd-crates.md) does that for Foundry itself.
- Limits on CPU. Load per core stays as it is.
- Freezing a process. A frozen compile keeps its memory.
- Stopping a session, or anything a person started.
- Work on Vims and in GitHub Actions. Each run there has a machine of its own.
- Recognising the heavy commands of other tools. `foundryd hold` is there for a person or a project to put in front of one.

## Decisions

| # | Question | Decision |
|---|---|---|
| MC1 | What waits | Each Rust compile of a local crate in a Foundry terminal, each `factory.provision` and `factory.gate` command a machine runs, and any command started with `foundryd hold -- <command>` |
| MC2 | How a compile is caught | Foundry sets `RUSTC_WRAPPER` in the terminals it opens. Cargo then starts every `rustc` and `clippy-driver` through the wrapper. Holding an agent's whole command from its hook was rejected: a hook cannot tell a heavy command from a light one, and sees nothing a person types |
| MC3 | Where the queue lives | In files with locks, in the machine's `cache` folder. No server: a factory session's sandbox has no network and cannot reach the daemon, and the queue has to work while the daemon restarts |
| MC4 | How much a compile asks for | The peak it had last time on this machine |
| MC5 | Order | A person's work, then gates and reviews, then runs that were resumed or have a pull request, then everything else. The oldest first within each |
| MC6 | New work | A fourth limit, **Min free memory**, beside the other three. Whatever it says, a machine where something waits for memory takes no new issue |
| MC7 | When the guess was wrong | The newest factory compile is stopped and queued again, without cargo noticing |
| MC8 | When the wrapper itself fails | The compile runs as if there were no wrapper |

## The wrapper

`install` and an update copy the binary to `<home>/bin/foundry-hold`. It is the same program as `foundryd`, and acts as the wrapper when it is started under that name. It is a copy and not a link, because a factory session's sandbox hides `<home>` but for the paths it lists. `<home>/bin` joins that list for reading, for every agent kind that is confined. It never goes in `cache`, which those sessions can write: one of them could then replace a program that a person's terminals run.

Foundry sets `RUSTC_WRAPPER` to it in each terminal it opens, unless the terminal's environment already has one or `~/.cargo/config.toml` names one. A person's own wrapper wins, and then nothing waits. To turn the wait off in one terminal, run `unset RUSTC_WRAPPER`.

A compile waits only when cargo passes it a relative `.rs` path, which is how it names the workspace's own crates. Dependencies and cargo's own questions to `rustc` run at once. So does a compile whose last peak was under 1 GB.

Under a held command (a gate's, or `foundryd hold`) nothing waits again. The command has asked for all it starts.

## Asking for memory

`<home>/cache/capacity/` holds one file for each waiter and each holder, which that process keeps locked while it lives, and the last peaks. A killed process loses its lock, so nothing has to be cleaned up before the next one can go. The lock is the sign of life, never a process id: a sandbox has its own numbering.

A holder's file says what it asked for, what it uses now (written each second), its place in the order, and when it started. The peak is kept by crate name, whether it is a test build, and the compiler's name.

The first in line goes when

`free memory - reserve - what holders asked for and do not use yet >= what it asks for`

- **Free memory** is what the machine's sample reports as free today.
- **The reserve** is a tenth of the machine's memory, and at least 1 GB.
- **A holder that outgrows what it asked for** counts as what it uses.
- **With no peak known**, a compile asks for 4 GB and a held command for 2 GB.
- **When nothing else holds**, the first in line goes whatever the sum says. One that is larger than the machine can offer still gets its try, and nothing waits for ever.

Only the first in line may go. A small one behind it waits too, or a large one would never find room.

While it waits, the wrapper writes one line to the terminal: `foundry: waiting for memory: foundryd (test) needs 16 GB, 9 GB is free, 1 ahead`.

A gate command's time limit counts from when it starts, not while it waits. A run's `limits.minutes` does count the wait.

## When the guess was wrong

When free memory stays under half the reserve for 3 seconds, the newest compile that a factory or scheduled session started is stopped by its own wrapper. It goes back in the queue, in its old place, asking for at least what it had reached. Cargo sees one slow compile.

- A compile that has already written something is not stopped, because cargo may have acted on it. The wrapper passes its output on as it comes, to know. The large ones, test builds and binaries, write nothing until they end.
- The only holder is not stopped. Nothing would be gained.
- Stopped twice, a compile waits until nothing else holds.
- A held command is not stopped. Running one again may not be safe. If the kernel kills it, a gate is tried again as it is today (#2539).
- A person's compile is never stopped.

## New work on a machine

**Min free memory (GB)** is a limit as the three others are: the fleet's, or the machine's own, and none at first. It applies wherever they do. Its reason reads `vps: free memory 3.0 GB under limit 6.0 GB`.

A machine's sample gains what waits. A machine with a waiter is skipped for a fresh claim and for a scheduled session, with the reason `vps: 2 compiles wait for memory`. It is not skipped for a gate, a review or a resume, which finish work already started, and never for a machine a person picks by name.

## What a person sees

- A machine's card: `2 compiles wait for memory`, and nothing when none do.
- The machine's page, under its live numbers: each holder and waiter in order, with what it is, its session, what it asked for and how long it has waited or run.
- Settings → Machines: **Min free memory**, after **Min free disk**, in **All machines** and on each machine's page.

The names in these files are written by sessions, so the page shows them as plain text, cut to 80 characters.

## Wire

- `Limits` gains `min_free_memory`. Saving one is refused while a listed machine is below `MEMORY_LIMIT_SINCE`.
- `MachineSample` gains `holds`, a list, absent when empty. A machine that does not send it has nothing waiting.
- The start of a session or a gate workspace gains its place in the order. Without one, it is the last.

## Measured so far

On 2027-01-01, on one of the workers, in a `bwrap` sandbox built with the main flags of a live factory session's (its own user, process and network spaces, the disk read-only, one folder writable), with a prototype wrapper:

- Two `cargo build`s in two sandboxes waited for a lock held outside them, then ran one after the other, and both passed.
- The wrapper could read the machine's free memory and its compile's peak.
- A sandbox killed while it held the lock freed it.

In the live session's own sandbox, `/proc/meminfo` is readable and `<home>/current/foundryd` is not, which is why the wrapper has its own folder.

Not measured: a wrapper inside a live Claude Code or Codex session, which the first issue does before anything else, and macOS, where Codex and Claude Code confine commands in another way.

## Risks

- **Builds take longer on a busy machine.** About one compile of Foundry's own tests fits on a 32 GB worker at a time. Today two at once often end in a kill and a build from nothing.
- **An agent's command can time out while it waits.** Claude Code stops a command at the limit the agent gave it. The line the wrapper prints says why nothing moves. If this happens often, the wait belongs in the placement, not in the compile.
- **New issues can wait a long time** behind people and gates. The machine takes no more of them meanwhile, so the line does not grow.
- **The first compile on a machine has no peak.** It asks for 4 GB and may take 16. "When the guess was wrong" is for this.
- **A session can write in the queue's folder**, so it can hold others up or jump the line. It can already fill the machine's memory. Nothing in the folder is run, and a file that does not parse is skipped.
- **A gate command that compiles asks for the whole command's peak**, so a large one keeps others waiting until it ends.

## Changes to other work

- ADR 0179 says nothing in the repo sets `rustc-wrapper`. The first issue writes the ADR that amends it. Its reason, that sccache saves nothing, still holds.
- [session-permissions.md](session-permissions.md), SP4: `<home>/bin` joins what a factory session may read.
- The `rustc-slot` script some machines have in `~/.cargo/config.toml` keeps working, and keeps Foundry's wrapper out. Remove its line to use this one.

## Tests

- **Unit:** the sum, over a table of free memory, holders and requests. The order. The rule that lets the first in line go alone. Each reason a compile is not stopped.
- **A property:** for any sequence of requests whose real use stays within what they asked for, what the holders use never goes over the machine's memory less the reserve, unless one runs alone.
- **Process tests with a stand-in compiler** that takes a set amount of memory, a stand-in for the machine's free memory, and real locks: two that do not fit run in turn, two that fit run together, a killed holder lets the next one go, a stopped one runs again and its exit code and output are the compiler's own, and a wrapper that cannot open the folder runs the compile.
- **Sandbox:** each confined agent kind's settings let it read `<home>/bin`, not write there, and write in `cache/capacity`.
- **By hand, on a Linux worker:** two worktrees of Foundry run `cargo build --workspace --tests` at once in two factory sessions. They take turns, and the kernel log has no kill.

## Cut

1. **The wrapper and the queue.** `foundry-hold`, `foundryd hold`, the files, the sum, the order, the peaks, and the ADR. It starts with the run inside a live Claude Code and a live Codex session. Nothing sets `RUSTC_WRAPPER` yet. New `crates/foundryd/src/capacity/`.
2. **Foundry's terminals use it.** `install` and update place the copy, terminals get the variable and their place in the order, sandboxes may read it, and gate commands are held. After 1.
3. **Stopping the newest.** After 1.
4. **The limit.** `min_free_memory` in the settings, the placement, the Settings page and the guide. Waits on nothing.
5. **What waits.** `holds` in the sample, the rule for new issues, the card and the machine's page. After 1.
6. **The week.** Read the kernel logs 7 days after 2 and 3 are on every worker, by hand.
