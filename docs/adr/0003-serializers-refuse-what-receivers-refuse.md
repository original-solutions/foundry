# 3. A serializer refuses a value the receiver would refuse

Status: accepted, 2026-12-01

## Context

JSON has no NaN or infinity, and serde_json writes them as `null`. A receiver that refuses one value rejects the whole message. A `poll_seconds` outside the range the parser accepts makes the receiver refuse the whole settings copy.

## Decision

`serialize_finite` returns an error for a non-finite `f64` instead of writing `null`. `write_poll_seconds` returns an error for a `poll_seconds` that would not parse back. The sender fails, and the bad value never reaches a peer.

## Code

- `crates/foundry-proto/src/lib.rs`: `serialize_finite`
- `crates/foundry-proto/src/factory.rs`: `write_poll_seconds`
