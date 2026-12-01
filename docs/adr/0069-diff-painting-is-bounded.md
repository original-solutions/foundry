# 69. Diff painting is bounded, and the lexer keeps the text

Status: accepted, 2026-12-01

## Context

The word diff's LCS table grows with the product of both line lengths. `paint` marks changed words by character position in the original text.

## Decision

`COMPARED_UP_TO` skips word comparison for lines over 400 characters. A removed line looks at most `LOOK_AHEAD`, 6, added lines ahead for its pair. `lex` never changes the text, so a line's tokens join back to the line.

## Code

- `web/src/paint.ts`: `COMPARED_UP_TO`
- `web/src/paint.ts`: `LOOK_AHEAD`
- `web/src/syntax.ts`: `lex`
