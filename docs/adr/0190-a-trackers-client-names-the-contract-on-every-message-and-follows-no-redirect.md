# 190. A tracker's client names the contract on every message and follows no redirect

Status: accepted, 2026-12-31.

## Context

[plugins.md](../specs/plugins.md) says what a tracker serves and promises. It says that each contract has a version in every message, that every call carries the connection's id and that every write carries an idempotency key. It does not say where these go. Trackers are built outside this repo, so a choice made here is hard to take back.

The spec also asks for one suite, `foundryd tracker check`, that runs against any tracker. Most promises need a press of Ready, which only a signed-in person can make.

## Decision

- The version, the connection's id and the idempotency key are headers: `foundry-contract`, `foundry-connection` and `idempotency-key`. A `GET` and a `DELETE` have no body to hold them.
- Every answer of 200 to 299 has `foundry-contract` too. One without it, or with another version, is an error of its own kind, also when it has no body. A page from a proxy or a sign-in wall is then never read as an answer.
- The client follows no redirect, to the same host or another. A tracker has one address, and a rule with no exception cannot send the token elsewhere.
- An address starts with `https://`. `Address::parse` has no exception. `Address::for_test` also takes `http://` when the host is loopback, and `foundryd tracker check` uses it, because a tracker's team runs the check against a tracker on its own computer.
- An error holds its kind and, for an answer, its status. It never holds the address, the token or the answer's text.
- An act of a person is a value, `Act`. The check prints it, then reads the ticket until it shows that the act was done. It reads no key press, because standard input can hold the token. A test does the same act on the tracker in memory by a way that is no part of the contract.
- The check adds its own connections, two UUIDs, and removes them at its end.
- The tracker in memory can be started with one `Fault`, and each fault names the one promise it breaks. A test runs the check against every fault.

## Consequences

- A tracker that forgets the header on an answer fails its first call, not a later one.
- A tracker behind an address that redirects has to be given its final address.
- A person who does not act is waited for, 15 minutes for each act, and then the check stops and cleans up.
- The check cannot show that no other token can press Ready. The guide says that this part is the tracker's word.

## Code

- `crates/foundryd/src/factory/tracker/contract.rs`: `CONTRACT`, `CONTRACT_HEADER`, `CONNECTION_HEADER`, `WRITE_KEY_HEADER`
- `crates/foundryd/src/factory/tracker/client.rs`: `Address`, `Kind`, `CallError`, `Client`
- `crates/foundryd/src/factory/tracker/acts.rs`: `Act`, `Hands`
- `crates/foundryd/src/factory/tracker/check.rs`: `check`
- `crates/foundryd/src/factory/tracker/fake.rs`: `Board`, `Fault`
