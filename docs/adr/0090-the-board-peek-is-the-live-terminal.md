# 90. The board's peek is the live terminal, and Esc is the peek's

Status: accepted, 2026-12-01

## Context

A click on a session on the board opens a panel over its right side. It showed a summary of the session, which said little for a session on another machine. It now shows the terminal itself. The guide says how it looks and closes (`docs/guide/board.md`, Peek at a session). These choices sit behind it.

## Decision

- The panel holds the session's live terminal, attached as the terminal page attaches it. A terminal has one size, the last a screen sent, so the panel sizes the session while it is open. The panel is wide (up to 60rem) so a session stays readable, and on a wide screen the board makes room beside it rather than sitting under it, so the card it was opened from stays in reach.
- A click on the session already peeked at closes the panel; a click on another moves it there.
- Esc pressed anywhere in the panel, the terminal included, closes the panel and never reaches the session. Claude Code reads Esc as "interrupt", and a person closing a panel must not stop a turn. Interrupting is the full terminal's, which the expand icon opens.
- An Esc pressed outside the panel closes it too, unless it was meant for something else: a text box, an open dialog, or a handler that already took it. The Flow page's peek follows these two Esc rules, which both peeks take from `usePeekEscape`, and the decision on clicks: a click on the card already peeked at closes the peek, and a click on another moves it there. It follows no other decision here.
- The panel's keyboard lands on the expand icon, not the terminal, as it opens. A click into the terminal types there.

## Code

- `web/src/usePeekEscape.ts`: `usePeekEscape`
- `web/src/flow/FlowPeek.tsx`: `FlowPeek`
