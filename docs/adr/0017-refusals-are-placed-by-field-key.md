# 17. A refusal is placed beside a field only by the daemon's field key

Status: accepted, 2026-12-01

## Context

Refusal sentences are free text and may not name the field. Matching their words breaks when the wording changes. Coordinators on protocol 9 or older name no field.

## Decision

`refusalKey` and `hostRefusalField` place a refusal beside a field only from the key the daemon sent. A refusal with no key shows at the top of its block. `useReviewDraft` works out which fields are refused during render, since only the render has the newest saved values to compare against.

## Code

- `web/src/SettingsIntegrations.tsx`: `refusalKey`
- `web/src/projectApi.ts`: `hostRefusalField`
- `web/src/ReviewBar.tsx`: `useReviewDraft`
- `crates/foundry-proto/src/messages.rs`: `REFUSED_FIELDS_SINCE`
