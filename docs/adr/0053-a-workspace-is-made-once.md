# 53. A workspace is made once, and a failed session start is not retried

Status: accepted, 2026-12-01

## Context

A workspace is usable without its setup. Once it exists, a second try only finds its name taken. The new workspace can arrive before its session starts, which unmounts the Launchpad.

## Decision

`makeWorkspace` starts a session even when the workspace's setup did not start. A session that fails to start throws `SessionNotStarted` instead of retrying. `useCreateWorkspace` keeps `made` true once the workspace exists. The create mutation lives in the layout, not in `Launchpad`.

## Code

- `web/src/launch.ts`: `makeWorkspace`
- `web/src/launch.ts`: `SessionNotStarted`
- `web/src/Composer.tsx`: `useCreateWorkspace`
- `web/src/Launchpad.tsx`: `Launchpad`
