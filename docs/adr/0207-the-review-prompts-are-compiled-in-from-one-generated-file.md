# 207. The review prompts are compiled in from one generated file, and an edit is sent as a change

Status: accepted, 2027-01-01.

## Context

The fleet stores which review personas are on, and the texts a person edited ([review-gate.md](../specs/review-gate.md), RG5). To store only what differs from a default, the daemon must know each default. The defaults are the prompt files beside that spec, and their headings are the personas' names.

CI skips the Rust jobs when a pull request changes only documents. A Rust test fails when a crate reads a file outside `crates/` that does not start those jobs, and the prompt files are documents. The files under `web/src/generated/` do start them.

Two people can save at the same time from two machines. A page that sent the whole family would put back the text the other one had just changed.

## Decision

- `web/src/generated/review-prompts.json` holds each persona's id, name and prompt, the shared rules and the checker's prompt. The daemon compiles it in. A web test fails when it differs from the prompt files, and writes it with `FOUNDRY_BLESS=1`.
- A persona's file is a heading and a prompt. The heading is the name, and the rest, without blank space around it, is the prompt. In the two other files the prompt is what comes after the one line of `---`. What is above it explains the file to a reader.
- The order of the personas, and which start on, are in `PERSONAS`.
- The route sends the coordinator a change: the switches and texts that were sent, and a reset for each text sent as null. The acting coordinator applies it to its own copy, and checks it again there.
- A text that equals its default, apart from blank space around it, is stored as none. Any other text is stored as it was sent.
- The rule that one persona stays on counts only the personas this build knows. It looks at a change that turns one off, so an edit of a text is never refused for it.
- An id this build does not know is kept as it came. The page is not shown it, and the route does not accept it.
- A prompt prints only its length in a debug line.

## Consequences

- A change to a prompt file also changes the generated file, in the same pull request.
- If a default changes, a stored edit stays as it is. An edit that equals the new default reads as edited until the next save of the family drops it.
- One line in the workflow's path filter would let the daemon read the prompt files directly. The generated file could go then.

## Code

- `crates/foundryd/src/review_personas.rs`: `PERSONAS`, `folded`, `refused`, `drop_default`
- `crates/foundryd/src/api/review_gate_settings.rs`: `change_of`, `ReviewGateView`
- `crates/foundry-proto/src/settings/review_gate.rs`: `PromptText`, `PromptChange`, `ReviewGateChange`
- `crates/foundry-proto/src/messages.rs`: `REVIEW_PERSONAS_SINCE`
- `web/src/reviewPrompts.test.ts`
- `web/src/generated/review-prompts.json`
