# 203. A Director's comment counts by its record, and closing says why first

Status: accepted, 2027-01-01.

## Context

A message in the Director thread can change an issue's work or close the issue ([director-acts.md](../specs/director-acts.md), DA11 and DA12). A build ignores any comment with a factory marker, because anyone can write a marker. The project's own login writes the Director's comment, so neither the login nor the marker shows that a person asked for it.

ADR 0199 has the Director press the card's own buttons. No card has a button that comments on an issue or closes one. A close is two writes to GitHub, and a coordinator can stop between them.

## Decision

- `comment` and `close` each get a route on the machine that holds the project's lease: `POST /api/projects/{id}/issues/{issue}/director-comment` and `/director-close`. The acting coordinator presses them over loopback, as ADR 0199 has it for the others.
- A build is given the text from the action record, and only from one that is `done`. The comment on GitHub is the public copy. A press of the route by itself posts a comment and leaves no record, so it reaches no session.
- Each text has an id made from its action's key. The run's ledger keeps the id when the text is sent or put in a launch message, so a run has each text once. The ids are compared, never the times.
- The Director's texts follow the instructors' ones, and the launch message says that the issue's body and an instructor's comment win.
- A comment does not resume a stuck run. `retry` and `resume` are actions of their own, and a person who wants both asks for both.
- The marker holds the action's key: `<!-- foundry-director-act {key} -->`. A route that finds a comment with that marker by the project's own identity does not post it again. A stranger's copy of the marker is not found.
- Because the routes look before they post, a `comment` or `close` found as `asked` is pressed again. This differs from ADR 0199, where one is only looked at. The press finishes a close whose comment is already there.
- A close reads the issues it releases before it closes, from GitHub's links and from the `Depends on` lines of the project's open issues, and again when it finds the issue closed with its own comment.
- A refusal after the comment is posted says that the reason is already public.

## Consequences

- A comment whose result is `unknown` reaches no build, though it may be on GitHub. A person reads the line and asks again.
- The comment that closes an issue is an explanation and never an instruction, so no build is given it.
- A Director's comment holds no merge (ADR 0181).
- An older machine is sent neither record, and is asked for neither call.

## Code

- `crates/foundryd/src/factory/director_comments.rs`: `marker`, `comment`, `named`, `closing`, `Closing`
- `crates/foundryd/src/api/factory/queue/director.rs`: `issue_director_comment`, `issue_director_close`
- `crates/foundryd/src/factory/director_records.rs`: `comments_on`, `Said`
- `crates/foundryd/src/factory/runs/director_says.rs`: `unsent`, `give_at_launch`, `paragraph`
- `crates/foundryd/src/factory/messages.rs`: `directors_comments_paragraph`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_COMMENTS_SINCE`
