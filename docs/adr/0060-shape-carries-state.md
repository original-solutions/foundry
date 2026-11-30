# 60. Shape carries state, and colour is kept for states that need you

Status: accepted, 2026-12-01

## Context

A state must read by its outline before its colour. A fleet at rest should look calm, so the session that works or waits stands out. Nothing else on screen may read as a state.

## Decision

Each glyph in `shapes` has a distinct dot shape. Colour goes only to waiting, stuck, failed and working. Resting states are grey, and green is kept for actions and added lines. Project `HUES` avoid amber, sky, emerald, red and violet. The Foundry `Mark` never animates.

## Code

- `web/src/StateGlyph.tsx`: `shapes`
- `web/src/StateGlyph.tsx`: `glyphText`
- `web/src/face.ts`: `HUES`
- `web/src/Mark.tsx`: `Mark`
