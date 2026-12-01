# 10. Every machine picks the same winner when settings merge

Status: accepted, 2026-12-01

## Context

Copies of the shared settings reach machines in different orders, and both sides of a split fleet can edit one setting. Every machine must end with the same value and show the same overwritten item. A removal that left no trace would come back in a merge with a copy that still holds the setting.

## Decision

`Stamp` orders by `seq`, higher first, then on an equal `seq` by `by`, lower first. When more than two sides edited a setting, `Overwritten::lost_stamp` keeps the latest edit replaced. `SharedSettings::stamps` keeps a removed setting's stamp, so the removal beats an older copy.

## Code

- `crates/foundry-proto/src/settings.rs`: `Stamp`
- `crates/foundry-proto/src/settings.rs`: `Overwritten::lost_stamp`
- `crates/foundry-proto/src/settings.rs`: `SharedSettings::stamps`
