# 70. A live shell is labelled Open

Status: accepted, 2026-12-01

## Context

Foundry cannot know whether a command runs in a shell.

## Decision

`terminalLabel` labels a running shell Open.

## Code

- `web/src/labels.ts`: `terminalLabel`
