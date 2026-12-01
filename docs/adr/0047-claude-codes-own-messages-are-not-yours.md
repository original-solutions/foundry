# 47. Claude Code's messages to itself are not shown as yours

Status: accepted, 2026-12-01

## Context

Claude Code sends a "waiting for your input" reminder after a turn ends, and it asks nothing. It also sends itself prompts wrapped in a tag, such as a background task's result or a command's output.

## Decision

`since` skips a turn after the first that is made only of questions, so the reminder is not counted as a question. `bars` marks such a turn as a nudge, shown as a dot and not counted as a turn or a wait. `heading` names a prompt that starts with a tag instead of showing it raw.

## Code

- `web/src/absence.ts`: `since`
- `web/src/spans.ts`: `bars`
- `web/src/spans.ts`: `Bar.nudge`
- `web/src/spans.ts`: `heading`
- `web/src/Away.test.tsx`: `Away`
