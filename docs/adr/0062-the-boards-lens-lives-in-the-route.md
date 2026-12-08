# 62. The board's lens lives in the route, and the board is one element

Status: accepted, 2026-12-01

## Context

A reload or a shared link must land on the same lens. The board's head can hold a half-typed task. The router's JSON-parsing search reads `?machine=123` as a number.

## Decision

`Lens` is kept only in the route. The board route renders the lanes, the shipping grouping and the timeline as one `Board` element, so changing the lens never remounts the head. The root route reads `machine` as text through `rootSearch`, and `Board` compares the `machine` search param as text.

## Code

- `web/src/Board.tsx`: `Lens`
- `web/src/Board.tsx`: `Board`
- `web/src/pages.tsx`: `BoardRoute`
- `web/src/routing.ts`: `rootSearch`
