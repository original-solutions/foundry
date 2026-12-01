# 11. An edit is numbered once, by the id it was sent under

Status: accepted, 2026-12-01

## Context

A sender sends an edit again when its answer is lost. Numbering it twice would apply it twice, and the sender needs to find the edit's stamp in a later copy.

## Decision

`SharedSettings::numbered` keeps recently numbered edits by their id. An edit sent again gets its first number back.

## Code

- `crates/foundry-proto/src/settings.rs`: `SharedSettings::numbered`
