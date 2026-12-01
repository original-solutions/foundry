# 45. Nothing reaches a session by accident

Status: accepted, 2026-12-01

## Context

Text typed into a terminal acts. Stray input can answer a turn in progress or a question on screen. A session whose hooks are down still reads as idle. An escape in pasted text can end a bracketed paste early, and a carriage return presses Enter. Radix picks a menu item on a release it never saw pressed.

## Decision

`SendBar` sends line comments only to an idle session. `StepChips` keeps a pressed step down until the chips remount or the steps change, never on a timer, so a push or PR step is not sent twice. `clean` strips control characters other than tab and newline from review notes before they are pasted. `deliberate` makes End and Clear ignore pointer-up, so the release of the right-click or long press that opened the menu cannot pick them. `SessionNameField` sends nothing when the name saved is the name shown, so a stray Enter never keeps a first prompt as the session's name.

## Code

- `web/src/LineNotes.tsx`: `SendBar`
- `web/src/NextSteps.tsx`: `StepChips`
- `web/src/notes.ts`: `clean`
- `web/src/TerminalMenu.tsx`: `deliberate`
- `web/src/SessionName.tsx`: `SessionNameField`
