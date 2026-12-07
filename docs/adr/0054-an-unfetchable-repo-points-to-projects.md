# 54. When git cannot fetch a project, the composer points to Projects

Status: accepted, 2026-12-01

## Context

The cause is the project's address or access, and nothing in the task can fix it.

## Decision

`Unfetched` says git could not fetch the repo and links to Projects. It offers no retry. Picking another project clears a failed start that made no workspace, so its words never name a repo it did not try.

## Code

- `web/src/Composer.tsx`: `Unfetched`
