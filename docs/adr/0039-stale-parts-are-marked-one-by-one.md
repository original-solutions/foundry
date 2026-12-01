# 39. Stale parts are marked one by one, and a terminal is never greyed

Status: accepted, 2026-12-01

## Context

While the link is lost the page greys the fleet. A terminal's screen is live from its own socket and must never be greyed. An element with `display: contents` has no box, so greying it greys nothing. A state glyph frozen mid-pop stays at twice its size.

## Decision

`Layout` sets `data-stale` on each part of the fleet, not on one wrapper. On a phone the mark sits on the bar itself. `index.css` pauses animations under `[data-stale]`, except on state glyphs.

## Code

- `web/src/App.tsx`: `Layout`
- `web/src/index.css`: `[data-stale] *:not([data-glyph])`
- `web/src/App.test.tsx`: `greys the phone bar with the rest of the fleet while the daemon is lost`
