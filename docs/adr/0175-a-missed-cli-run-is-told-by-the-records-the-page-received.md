# 175. A missed agent CLI run is told by the records the page received

Status: accepted, 2026-12-30

## Context

A person retries an agent CLI update that failed, and it fails again in the same words. The entry before the call and the entry after the run are then equal. The page tells them apart when it sees `running` in between. It can miss that: a reconnect replaces every held record, and one render can take in a run's start and its end together. The row then read `Updating…` for good and could not be sent again. It can also be sent nothing at all: a run that fails at once can start and end before its machine's next record goes out, and a record equal to the last one sent is not sent again. The wire says nothing about which try a `failed` text belongs to.

## Decision

`followCliRuns` notes, as each `held` message is applied, the last record that came straight after one with the CLI running. It follows a machine's records from the first one a connection sent. `mayHaveRunBetween` compares those notes for the record a call was sent on and the record now. They differ when a run was seen, and when a reconnect lies between, since a run could have passed unseen. After a `202`, a `failed` text on such a record is this try's result.

The notes are keyed by the record object, outside the fleet state, so a repeated render writes the same note and a dropped record takes its note with it.

No record can tell a run that sent no message. So a `202` to a retry starts a wait of `UNSEEN_FOR`, 15 seconds. A machine looks at what it holds every 5 seconds (`CHECK_EVERY`) and a peer link sends once a second, so a run still going shows its `running` well within the wait. When the wait ends with the entry unchanged, its `failed` text is this try's result and the row can be sent again. A first try has no such wait: its entry has no `failed` text, so each way the run can end changes it.

After the wait, or after a reconnect during a run that has not reached the record yet, the earlier failure can show until `running` arrives, and a second call then is refused with `409`. That is better than a row stuck until a reload.

## Code

- `web/src/cliRuns.ts`: `followCliRuns`, `mayHaveRunBetween`
- `web/src/CliUpdates.tsx`: `observe`, `UNSEEN_FOR`
- `crates/foundryd/src/factory/held.rs`: `CHECK_EVERY`
