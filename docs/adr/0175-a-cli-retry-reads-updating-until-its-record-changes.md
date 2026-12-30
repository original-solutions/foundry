# 175. An agent CLI retry reads Updating… until its record changes

Status: accepted, 2026-12-30

## Context

A person retries an agent CLI update that failed, and it fails again in the same words. The entry before the call and the entry after the run are then equal, and the wire says nothing about which try a `failed` text belongs to. Issue #2563 says a row reads `Updating…` after a `202` until the record changes, cannot be sent again while it does, and never shows an earlier try's `failed` text as the result of a call just sent.

The page can receive the run and still not render it: one render can take in the run's start and its end together, or the person can be on another page. It can also receive nothing of the run, when a reconnect replaces the held records after it, or when it starts and ends before its machine's next record goes out.

## Decision

`followCliRuns` notes, as each `held` message is applied, the last record that came straight after one with the CLI running. `ranBetween` compares those notes for the record a call was sent on and the record now. When the page received a run in between, the record did change, even when its entry reads as it did before the call, and a `failed` text on it is this try's result.

Nothing else ends the wait. A reconnect that brings the same entry, or time passing, does not show that the record changed, so the row keeps reading `Updating…` and cannot be sent again. Showing the failure on either would pass off the earlier try's text as this one's result, and offer a second call while the first may be running.

The cost is a retry whose run the page never received and which failed in the same words: its row reads `Updating…` until the entry changes or the page is reloaded. The page cannot tell that run from one that has not started. The machine can, since the contract of the `202` is that the record says how the update goes: the daemon half, #2562, has to put each accepted run in the record it sends.

The notes are keyed by the record object, outside the fleet state, so a repeated render writes the same note and a dropped record takes its note with it.

## Code

- `web/src/cliRuns.ts`: `followCliRuns`, `ranBetween`
- `web/src/CliUpdates.tsx`: `observe`
