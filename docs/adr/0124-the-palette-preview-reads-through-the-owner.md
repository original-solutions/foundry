# 124. The palette's preview reads a session's steps and changes through the machine that runs it

Status: accepted, 2026-12-19

## Context

The jump palette's preview showed a session's last turn and its workspace's changes only when this machine owned it. It was written before the carry layer took `POST /api/sessions/{id}/trail` and `POST /api/workspaces/{id}/changes` to the owner, and for any other machine it said `It runs on <machine>. Its steps and changes are kept there; open it to see its screen.` On a fleet of seven machines most sessions run elsewhere, so for most rows the preview showed only a name and a state, and said the same of a machine that was online as of one that was not. The Steps panel and the Flow board's peek already read any machine's steps and changes through the owner.

## Decision

The preview reads a live session's trail, and a live session's, a `New shell in …` row's or an ended session's live workspace's changes, from whichever machine runs it, through the carry layer, with the same rest before reading and the same re-read rules as before (ADR 0049). It asks nothing of a machine whose status is `offline`, and says `Its machine, <machine>, is unreachable, so its steps and changes can't be read until it is back.` A machine whose status is not known is asked, as the rest of the page does. The preview's head gives how long the session has been in its state from the record's `since` (ADR 0091), `Needs you for 2h 17m`, and gives no time when its machine is unreachable.

## Code

- `web/src/Peek.tsx`: `TerminalPreview`, `SettledPreview`, `Peek`, `Head`, `Lasted`, `Unreachable`
