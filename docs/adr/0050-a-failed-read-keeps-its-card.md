# 50. A card whose read failed keeps its place while it retries

Status: accepted, 2026-12-01

## Context

React Query resets a query with no data to pending with no error while it retries. Dropping the card would remount it and read again at once.

## Decision

`useStaged` keeps a workspace's stage while its branch read retries, and keeps a workspace whose changes read failed in the unread lane.

## Code

- `web/src/staged.ts`: `useStaged`
