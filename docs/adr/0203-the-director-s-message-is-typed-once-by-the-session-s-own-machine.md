# 203. The Director's message is typed once, by the session's own machine

Status: accepted, 2027-01-01.

## Context

The Director can send a message to any live agent session ([director-acts.md](../specs/director-acts.md), DA13). The session may be working, a person may have half a line typed into it, and the acting coordinator may stop between the send and its record. The message must never join a person's text and must never be typed twice. When the answer was asked for, the right turn has to be told from the ones around it.

[ADR 0199](0199-the-director-acts-by-pressing-the-cards-own-buttons.md) does one action at a time and holds the next message until the last reply's actions have ended. A message can wait 30 minutes to be sent and a day for its answer, and [director-acts.md](../specs/director-acts.md) DA21 has the Director answer other messages while it waits.

## Decision

- The machine that runs the session decides when to type. The coordinator makes the same call every few seconds, under one key made from the reply and the action's place in it, and reads back where the message stands. A tick, a retry and a coordinator that takes over all repeat that call.
- The owner writes a record for each key in the session's folder before it types, with the prompts the session has taken since. A key it has a record of is never typed again, and the record outlives the daemon. When the write or the typing fails part way, the message is `unknown` and not tried again.
- What a person has typed is told from the bytes their terminal sends and from the session's prompt hook, never from the screen. It fails towards waiting: a line cleared with Ctrl-C or deleted still counts as typed, so the message waits, and is refused at 30 minutes. A file beside the session keeps the mark over a restart of the daemon.
- The 30 minutes run from the action's record. When they end, or the Director is paused, the coordinator calls once more with sending off, and the owner records the message as dropped, so a send that arrives late types nothing. When that machine cannot be reached and may have typed it, the action is `unknown`.
- The answer is the first turn that ends after the session took the message as a prompt. A prompt from a background task is not counted as that message. An answer that does not come in 24 hours, or a session that ends first, makes the action `unknown`.
- The answer is cut at 16 KB and has known secrets hidden on the machine that runs the session, before it leaves it. The action record holds it. The Director reads it fenced as unverified.
- This amends ADR 0199. A `message` that waits holds back neither the other actions nor the next message to the Director. A message listed after an action that has not ended still waits for that action, so the list keeps its order.
- Besides the sessions DA13 names, the Director's own sessions are refused: the conversation, a draft and the hand-off. Each reads text for a fixed purpose, and a message would steer it. A session marked by the factory with no kind is refused too, because nothing shows what it is for.

## Consequences

- A session with text a person left unsent never gets a message until that person sends it. The refusal says so.
- `unknown` can be shown for a message that was in fact read. This is chosen over sending it twice.
- The Director can act on a later message while an answer to an earlier one is still to come, and it reads that answer in the next turn it takes. An answer alone starts no turn.

## Code

- `crates/foundryd/src/factory/director_thread/message.rs`: `Telling`, `MessageAsk`, `MessageRead`, `DELIVER_WITHIN`, `ANSWER_WITHIN`
- `crates/foundryd/src/sessions/told.rs`: `Tell`, `Heard`, `Heeded`
- `crates/foundryd/src/terminals/draft.rs`: `Draft`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_MESSAGE_SINCE`
