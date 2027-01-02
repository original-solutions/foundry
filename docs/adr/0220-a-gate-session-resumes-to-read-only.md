# 220. A gate session resumes to read only

Status: accepted, 2027-01-02

## Context

A factory gate starts up to three kinds of session: one that judges the acceptance criteria, one that watches the review, and the council's seats. In the gate the first two have every tool, since they run commands and write the receipt or start the review. The issue is #3022: a person wants to open such a session for 7 days after the gate ended, to see how it reached its verdict.

A resumed Claude session normally gets the tools of a session a person starts. Here that would put a session that knows how to write a receipt, and was told to, back into a folder the factory reads, or read a moment ago.

## Decision

- **A Claude session of a gate resumes with `--tools Read,Grep,Glob`,** no project settings, no skills and no GitHub token, whatever it had in the gate. These are the bounds of a resumed review session. Asking about a verdict needs the conversation and the code, and nothing else.
- **The mark is `gate` on the session's record,** written by the gate's own starts and kept by a Resume. `run` stays unset, because `run` means a build session, which resumes only through the factory.
- **The factory does not see the resumed session.** It finds its sessions by the ids in the run's steps, and a Resume makes a new id. A Resume is refused while the gate still works in the workspace, so the two never share it.
- **A workspace made again gets a name the factory does not match,** `gate #<issue> · <attempt>-<k>`. The factory finds a run's gate workspaces by name and archives those it no longer needs. Under the old name it would end the person's session at the next pass.
- **Foundry never deletes a gate session's transcript.** The exception of [ADR 0214](0214-a-finished-review-deletes-the-transcripts-of-the-one-before.md) is for the built-in review, whose sessions replace each other. Each gate of a run is a separate verdict, and all are kept.

## Consequences

- A resumed gate session cannot run a test again or fix what it found. A person who wants that starts a session of their own.
- A person who renames a workspace made again to the factory's form for a gate gives it back to the factory's clean-up.

## Code

- `crates/foundry-proto/src/record.rs`: `GateSession`, `GatePart`, `resumes_a_gate`
- `crates/foundryd/src/factory/gate.rs`: `resumed_name`
- `crates/foundryd/src/gate_number.rs`: `suffix`, `read`
- `crates/foundryd/src/sessions/factory.rs`: `resumed_review`, `resumed_seat`
- `crates/foundryd/src/workspaces/mod.rs`: `restore_at_as`
- `crates/foundryd/src/api/actions.rs`: `gate_ended`
- `web/src/factory.ts`: `gateMadeAgain`
