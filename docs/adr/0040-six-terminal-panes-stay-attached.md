# 40. At most six terminal panes stay attached

Status: accepted, 2026-12-01

## Context

Each attached pane holds a socket and an xterm with up to 10,000 lines of scrollback. Fleets have more than 50 terminals.

## Decision

`ATTACHED_MAX` is 6, enough for a split of two plus a working set to flick between. A pane beyond it reattaches when shown, and the holder sends its whole screen and scrollback as on a first open.

## Code

- `web/src/tabs.ts`: `ATTACHED_MAX`
