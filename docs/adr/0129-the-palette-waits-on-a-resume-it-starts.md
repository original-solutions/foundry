# 129. The palette waits on a Resume it starts, and holds back a second one

Status: accepted, 2026-12-19

## Context

Resume in the jump palette (`Tab`, then `Enter` on an ended session) closed the palette at once and only then sent the unsettle call. Until the new terminal opened nothing on screen said a Resume was running: the page behind stayed as it was, and on a fleet where the session's machine is another one that can take seconds. Opening the palette again listed the same entry with `Resume` first, so a second press sent a second unsettle for the same session. The ended page's own button already reads `Resuming…` and holds back while its call runs (`docs/specs/settled-sessions.md`); the palette did neither. A `New shell in …` row kept the palette open but said only `Starting a shell…` at its foot, with nothing on the row.

## Decision

`TerminalActions` keeps the Resumes in flight, session id to name, and `resume` answers the same promise for a session already in flight instead of sending again; it resolves `true` once it has opened the new terminal and `false` once it has shown the refusal in its alert. The map lives there, not in the palette, so it outlives the palette closing. An act that waits says so (`waits`); for it the palette does not close but goes back to its list on the row it acted on and closes when the promise settles. A refusal closes it too, so the app's alert, which the open dialog would hide, is seen. While a Resume is in flight its ended entry reads `Resuming…`, its preview says `Resuming it now.`, its acts leave `Resume` out, and the palette's foot reads `Resuming <name>…` as a status, in any palette opened meanwhile, and that palette closes when the call answers too. The `New shell in …` row the palette is starting reads `Starting…` and the foot names its workspace. A Resume pressed on the ended page, its status line or a peek's row runs under the mutation key `resumeKey`; the map counts those too, and `resume` sends nothing and answers `false` while one runs for the session, since the place that started it shows its refusal. Nothing polls: the state changes only when the call answers.

## Code

- `web/src/TerminalMenu.tsx`: `TerminalActions`, `Context`, `Act`, `resumeKey`
- `web/src/resume.ts`: `useResume`
- `web/src/jumpActs.ts`: `settledActs`
- `web/src/jumpBusy.ts`: `busyOf`, `underWay`
- `web/src/JumpPalette.tsx`: `Panel`
- `web/src/JumpRow.tsx`: `RowBody`
- `web/src/Peek.tsx`: `resumeText`
