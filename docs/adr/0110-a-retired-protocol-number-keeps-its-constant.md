# 110. A retired protocol number keeps its constant

Status: accepted, 2026-12-13

## Context

`REVIEW_SETUP_SINCE` named the protocol at which a worker took P2b's review setup: the `-v<k>` Review workspace, its token and its request file. #1276 removed that workspace, `Setup::Review` and `place_review`, so a review now runs only as the review session in the gate workspace, under `REVIEW_SESSION_SINCE`. Nothing is placed on `REVIEW_SETUP_SINCE` any more.

A protocol number is never reused: an older peer that speaks 18 still means what 18 meant when it was built. Deleting the constant would leave a gap that a later change could fill by mistake, and the test that pins each constant to the one before it would lose a link. ADR 0001 rules out a doc comment that would say this beside the constant.

## Decision

A protocol constant whose feature is removed stays in `crates/foundry-proto/src/messages.rs` with its number unchanged. Nothing is placed on it and no code reads it except the test that pins the order of the constants. The next constant is still `PROTOCOL + 1`.

`REVIEW_SETUP_SINCE` is the first such constant. Its number, 18, is not given to anything else.

## Code

- `crates/foundry-proto/src/messages.rs`: `REVIEW_SETUP_SINCE`
