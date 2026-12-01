# 68. A session row is a single link

Status: accepted, 2026-12-01

## Context

The row is already a link, and links must not nest. The list has no name field of its own.

## Decision

`SessionRow` shows the factory issue as text, not as a `FactoryMark` link. It gives `TerminalMenu` no rename place, so Rename opens the terminal and edits the name in its tab.

## Code

- `web/src/SessionList.tsx`: `SessionRow`
