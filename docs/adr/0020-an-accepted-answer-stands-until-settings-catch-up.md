# 20. An accepted save's answer is shown until the settings catch up

Status: accepted, 2026-12-01

## Context

The daemon answers a save before the new value arrives over the events socket. Without the answer, the page would flash back to the old value. Settings carry no version, so a change made elsewhere cannot be ordered against the save. The Projects dialog and Settings, Projects can each have two saves in flight.

## Decision

`keepAnswer` keeps an accepted answer after any answer already kept. `stillKept` drops it once the settings hold it, or hold a value not seen on the way to it, so it cannot come back if the settings go back. Settings, Projects keeps a Vims answer until `settings.seq` changes.

The factory `Form` adopts the known model and effort when the overview changes, not on every render, so a word just sent is not put back by the overview it replaces. It also adopts them from the save's answer, since a re-read that hides the word can land before the overview shows it. When the coordinator's answer to a Vims save leaves out `login`, the login shown stays as it was.

## Code

- `web/src/factory.ts`: `keepAnswer`
- `web/src/factory.ts`: `stillKept`
- `web/src/SettingsProjects.tsx`: `SettingsProjects`
- `web/src/SettingsProjects.tsx`: `saveOne`
- `web/src/SettingsProjects.tsx`: `sendHost`
- `web/src/SettingsFactory.tsx`: `Form`
