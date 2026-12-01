# 9. A held-up run is retried only against its recorded approval

Status: accepted, 2026-12-01

## Context

A retry checks the issue text against the instructor's approval the run was started on. A peer built before held-up runs carried the approval sends none.

## Decision

`HeldUp::approved_at` holds when the approval was recorded, in GitHub's form. A run without it is not retried from its attention item.

## Code

- `crates/foundry-proto/src/factory.rs`: `HeldUp::approved_at`
