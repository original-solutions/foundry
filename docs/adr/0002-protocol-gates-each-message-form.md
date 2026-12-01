# 2. A link carries a message form only from the protocol that introduced it

Status: accepted, 2026-12-01

## Context

A fleet updates one machine at a time, so a link can join two builds. A peer refuses a message type, field or setting key it does not know, and one refused part costs the whole message. Protocol 2 added shared settings and edits. Protocol 3 added `PeerMessage::Call`. Protocol 4 gave each edit an id and an answer. Protocol 10 put the refused field's key in a refusal.

## Decision

Each of these has a `*_SINCE` constant, and a sender checks the link's protocol against it before sending. A link below `EDITS_SINCE` gets no settings and no edits. A link below `CALLS_SINCE` is never sent a call. An edit with no id, from a machine before `ANSWERS_SINCE`, still goes on any link at `EDITS_SINCE` or later. Below `REFUSED_FIELDS_SINCE`, `Outcome::for_protocol` sends a refusal as its sentence alone, which the older peer reads as a refusal that names no field.

`logins` arrived during protocol 7 without a bump, so `LOGINS_SINCE` is 8, and a project's factory setting carries the legacy `login` only in a message to a link below it: `SharedSettings::for_protocol` and `Edit::for_protocol` mark each project factory in the copy they make for that link. The project-factory HTTP answers keep `login` too (`ProjectFactory::with_legacy_login`), since a carried call's answer can reach a UI older than `logins`; the UI messages and stored settings do not carry it.

The specs state the constants from `FACTORY_SINCE` (5) to `SCHEDULES_SINCE` (9).

## Code

- `crates/foundry-proto/src/messages.rs`: `EDITS_SINCE`
- `crates/foundry-proto/src/messages.rs`: `CALLS_SINCE`
- `crates/foundry-proto/src/messages.rs`: `ANSWERS_SINCE`
- `crates/foundry-proto/src/messages.rs`: `REFUSED_FIELDS_SINCE`
- `crates/foundry-proto/src/messages.rs`: `LOGINS_SINCE`
- `crates/foundry-proto/src/settings.rs`: `Outcome::for_protocol`
- `crates/foundry-proto/src/settings.rs`: `Edit::for_protocol`
