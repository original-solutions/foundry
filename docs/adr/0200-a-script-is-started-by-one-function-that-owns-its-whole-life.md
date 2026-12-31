# 200. A script is started by one function that owns its whole life

Status: accepted, 2027-01-01

## Context

A script is a program a person writes for Foundry (`docs/specs/plugin-architecture.md`). It runs as the user, with no sandbox. `foundryd plugin try` runs one before it is installed, and the daemon is to run the same ones for real events. What `try` shows is worth something only when both start, bound and read a script in the same way.

A script is also a second kind of package beside the check of [ADR 0196](0196-a-check-is-kept-by-the-digest-of-its-folder.md), with the same needs: a digest, a kept copy, secrets, and a place in the machine's record.

## Decision

`raw` is the only code that starts a script. `run` calls it for `foundryd plugin try`, and the keeper of [ADR 0206](0206-a-script-for-an-event-is-started-beside-the-factory-under-a-keeper.md) for an event. It takes the folder, the manifest, the input and the secrets, and gives back the answer and the log. The caller chooses the clock and may stop it.

It builds the environment from nothing: the script's own secrets, then `PATH`, `HOME`, `LANG` and `TMPDIR`, which win over a secret of the same name. So a token in Foundry's own environment is never handed on. That keeps a script from getting a credential by accident. It does not keep one from finding it, since the script runs as the user.

The script leads its own process group, and the whole group is killed at every end, a good answer included. The waits for the group and for its pipes are bounded, so a child that left the group cannot hold the caller. Such a child is not followed. `TMPDIR` is deleted last.

Every failure is one of a few fixed texts, so a script cannot write into what Foundry says about it. The script's own words are in its log. The log is its last 64 KiB with its secrets hidden. More than that is read, and what may be a cut secret at the front is dropped.

A reader of an answer tells a field that is missing, which means no change, from one that is `null` or empty, which clears. Anything past a limit fails the whole answer and is never cut to fit.

Scripts and checks share one folder and digest code, one lock and one staging folder, through `Shelf`. A name is taken in both at once, since secrets are stored by name alone. A script's copy is made read-only and its digest is of the copy with its write bits off, so the digest does not depend on the mode the author's files had for writing.

`try` works with no install and no daemon. It reads this script's secrets from the secrets file and leaves the others alone.

The JSON Schemas in `docs/guide/contracts/` come from the Rust types, in test code only, so `foundryd` carries no schema library. Foundry's own reader decides what is accepted. A schema cannot say that ids are unique or that a default lies between a minimum and a maximum, and the reader does.

## Consequences

A script that starts a helper to outlive it loses the helper, unless it puts it in another process group.

`raw` cannot end a script when its own process is killed. The keeper of ADR 0206 does that for a script started for an event. One that `foundryd plugin try` started lives on when `try` is killed.

A folder kept as a check keeps the digest it had before scripts came.

## Code

- `crates/foundryd/src/scripts/run.rs`: `raw`, `run`, `Start`, `Machine`, `Failure`, `Temp`
- `crates/foundryd/src/scripts/answer.rs`: `Answer`, `Unread`
- `crates/foundryd/src/scripts/trial.rs`: `try_command`
- `crates/foundryd/src/checks/kept.rs`: `Shelf`, `Packaged`, `name_is_free`
- `crates/foundryd/src/scripts/manifest.rs`: `parse`
- `crates/foundryd/src/scripts/schema_tests.rs`: `script_schemas`
