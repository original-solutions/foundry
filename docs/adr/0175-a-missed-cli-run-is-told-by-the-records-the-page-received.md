# 175. A missed agent CLI run is told by the records the page received

Status: accepted, 2026-12-30

## Context

A person retries an agent CLI update that failed, and it fails again in the same words. The entry before the call and the entry after the run are then equal. The page tells them apart when it sees `running` in between. It can miss that: a reconnect replaces every held record, and one render can take in a run's start and its end together. The row then read `Updating…` for good and could not be sent again. The wire says nothing about which try a `failed` text belongs to.

## Decision

`followCliRuns` notes, as each `held` message is applied, the last record that came straight after one with the CLI running. It follows a machine's records from the first one a connection sent. `mayHaveRunBetween` compares those notes for the record a call was sent on and the record now. They differ when a run was seen, and when a reconnect lies between, since a run could have passed unseen. After a `202`, a `failed` text on such a record is this try's result.

The notes are keyed by the record object, outside the fleet state, so a repeated render writes the same note and a dropped record takes its note with it.

After a reconnect during a run that has not reached the record yet, the earlier failure can show until `running` arrives. That is better than a row stuck until a reload.

## Code

- `web/src/cliRuns.ts`: `followCliRuns`, `mayHaveRunBetween`
- `web/src/CliUpdates.tsx`: `observe`
