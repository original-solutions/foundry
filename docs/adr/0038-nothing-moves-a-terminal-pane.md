# 38. Nothing moves or resizes a terminal pane

Status: accepted, 2026-12-01

## Context

A pane's PTY follows the pane's size. A line inserted among the pane's ancestors' children shrinks the pane and resizes the PTY. A pane element that moves in the DOM is remounted.

## Decision

Connection lines float over the page as a `card` at the head of the news and take no layout space. `Layout` inserts nothing beside the terminal pane, at any level, when the link is lost. It renders attached panes in a fixed sorted order. `Layout` works out which are attached through `usePanes` during render, so a terminal opened from anywhere is attached in the same paint.

The terminal's padding sits on a wrapper outside the element the fit add-on measures, because the add-on sizes the terminal to its parent's height including padding. `reply` opens its own terminal socket and never resizes the terminal, so a pane already showing that terminal is left alone.

## Code

- `web/src/App.tsx`: `Layout`
- `web/src/panes.ts`: `usePanes`
- `web/src/Connection.tsx`: `card`
- `web/src/TerminalPane.tsx`: `TerminalPane`
- `web/src/reply.ts`: `reply`
- `web/src/App.test.tsx`: `never moves an open terminal when the connection line comes and goes, and greys the fleet around it but not its screen`
