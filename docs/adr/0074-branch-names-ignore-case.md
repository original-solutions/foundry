# 74. Branch names that differ only in case are one branch

Status: accepted, 2026-12-01

## Context

On a case-insensitive disk, two such names are one ref file. The daemon refuses the second.

## Decision

`sameBranch` treats two names that differ only in case as the same branch.

## Code

- `web/src/branch.ts`: `sameBranch`
