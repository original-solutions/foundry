# 207. The Director's message is typed once, by the session's own machine

Status: accepted, 2027-01-01.

## Context

The Director can send a message to any live agent session ([director-acts.md](../specs/director-acts.md), DA13). The session may be working, a person may have half a line typed into it, and the acting coordinator may stop between the send and its record. The message must never join a person's text and must never be typed twice. When the answer was asked for, the right turn has to be told from the ones around it.

[ADR 0199](0199-the-director-acts-by-pressing-the-cards-own-buttons.md) does one action at a time and holds the next message until the last reply's actions have ended. A message can wait 30 minutes to be sent and a day for its answer, and [director-acts.md](../specs/director-acts.md) DA21 has the Director answer other messages while it waits.

## Decision

- The machine that runs the session decides when to type. The coordinator makes the same call every few seconds, under one key made from the reply and the action's place in it, and reads back where the message stands. A tick, a retry and a coordinator that takes over all repeat that call.
- The owner writes a record for each key in the session's folder before it types, with the prompts the session has taken since. A key it has a record of is never typed again, and the record outlives the daemon. When the record cannot be written, nothing is typed, and the message waits and is tried again until its 30 minutes end. When the typing fails after the record is written, the message is `unknown` and not tried again.
- What a person has typed is told from the bytes their terminal sends and from the session's prompt hook, never from the screen. It fails towards waiting: a line cleared with Ctrl-C or deleted still counts as typed, so the message waits, and is refused at 30 minutes. A file on the machine says the box is empty, and it outlives the daemon. When a daemon starts and finds no such file, the box counts as typed into until a line entered in the session after that is taken as a prompt. A prompt never clears text that was seen typed and not entered, and a prompt read again from a journal when the daemon starts settles nothing.
- The files are trusted only when the build that kept them is the last one that ran on the machine. They carry that build's version, and each build writes its own version in the machine's sample. When the two differ, as after a run of an older build that keeps no files, all of them are removed and every box counts as typed into. A daemon of a build that signs the files and stops before its first sample leaves the versions different, which only makes messages wait.
- A line a person sent that fires no prompt hook, such as a slash command, holds the message back, because it may have opened a picker. The prompt of a line entered after the command ends the hold, and so does a new conversation from `/clear` or `/resume` where the agent's start hook reports that as its source. Antigravity's does not, so only the next prompt ends the hold there. A key that answers a permission prompt is not text in the box.
- Lines entered while the session works are queued, so one prompt does not account for all of them. The draft keeps the lines entered and not yet accounted for, in order, each as a prompt, a command (it starts with `/`) or not known (it holds a `/` further on, or came from a key whose text was not seen, such as history). It keeps no text of an entered line, only whether a command is one that begins a conversation (`/clear`, `/reset`, `/new`, `/resume`, `/continue`). A prompt hook accounts for every line up to the first that is not a command, and the hold ends when no command and no line of a kind not known is left. So a `/model` queued behind another line outlasts that line's prompt. A new conversation accounts for every line up to the first command that begins one, or up to the first command when none does. So `/help` and then `/clear` leaves no hold, and a `/model` queued behind a `/clear` keeps its own. A prompt still queued holds the message back too, or the turn that takes it would be read as the message's own. An agent may take several queued lines as one prompt, so once the session has been idle for 10 seconds with no new prompt, the prompts entered before it went idle that are left over are dropped.
- The 30 minutes run from the action's record. When they end, or the Director is paused, the coordinator calls once more with sending off, and the owner records the message as dropped, so a send that arrives late types nothing. When that machine cannot be reached and may have typed it, the action is `unknown`. An answer from it that cannot be read is the same doubt. After a doubt, a refusal is `unknown` too: only the owner's own word that it dropped or still holds the message proves that nothing was typed.
- The answer is the turn the session took the message into, when no other prompt came before that turn ended. When one did, the two cannot be told apart and the action is `unknown`. A prompt from a background task is not counted as a prompt. An answer that does not come in 24 hours, or a session that ends first, makes the action `unknown`. A machine that goes away with an answer still due is waited for until the same 24 hours end, and the session's folder is kept for them after the session ends, so an answer given just before the end is still read. The session's own record is kept from expiry for the same 24 hours.
- The answer is cut at 16 KB and has known secrets hidden on the machine that runs the session, before it leaves it. The action record holds it. The Director reads it fenced as unverified.
- This amends ADR 0199. A `message` that waits holds back neither the other actions nor the next message to the Director. A message listed after an action that has not ended still waits for that action, so the list keeps its order. A note to a merge queue is the exception: a message listed after it waits until the note is handed over, not for its reply ([ADR 0203](0203-a-note-to-the-merge-queue-is-held-on-its-record.md)). Messages run in a loop of their own and different sessions are asked at the same time, so a machine that does not answer holds up no other session. A session that leaves one message in doubt is asked for no other in that pass.
- A machine whose link is older than `DIRECTOR_MESSAGE_SINCE` is sent no `message` record. Once it speaks it, it asks again for the action records it was not sent.
- Besides the sessions DA13 names, the Director's own sessions are refused: the conversation, a draft and the hand-off. Each reads text for a fixed purpose, and a message would steer it. A session marked by the factory with no kind is refused too, because nothing shows what it is for.

## Consequences

- A session with text a person left unsent never gets a message until that person sends it. After a slash command it gets none until a line entered after it is taken as a prompt, except after a `/clear` or `/resume` that the agent reports. The refusal says which.
- `unknown` can be shown for a message that was in fact read. This is chosen over sending it twice.
- Two builds made by hand with the same version number cannot be told apart, so files left by one are trusted after a run of the other.
- An older build that keeps no files and stores no sample, because it stops first or every write fails, leaves no sign that it ran. When it runs between two runs of one newer build, the files from before it are trusted, and a line half typed while it ran is not known. A message can then be typed after that text.
- A skill called as `/name` fires a prompt hook but is taken for a command. Two lines that start with `/`, entered one after the other, can hold a message back until one more line has been taken as a prompt.
- A command recalled from history right behind a `/clear` or `/resume` cannot be told from a choice made in the `/resume` picker, so the new conversation ends its hold too.
- A `/clear` entered by a shortened name that the agent completes is not known to begin a conversation. Behind another slash command, it leaves the hold until the next prompt.
- When the agent takes several queued lines as one prompt and a slash command was queued behind them, the next prompt can be counted as one of those lines. A message then waits for one more line to be taken as a prompt. Dropping the left-over line instead could count a choice made in a command's picker as a prompt.
- When the session's agent takes more than 10 seconds to begin a queued line after a turn ends, for example behind a slow hook of its own, the line counts as taken. A message can then be typed while that line still waits, and its turn can be read as the message's answer.
- The Director can act on a later message while an answer to an earlier one is still to come, and it reads that answer in the next turn it takes. An answer alone starts no turn.

## Code

- `crates/foundryd/src/factory/director_thread/message.rs`: `Telling`, `MessageAsk`, `MessageRead`, `DELIVER_WITHIN`, `ANSWER_WITHIN`
- `crates/foundryd/src/sessions/told.rs`: `Tell`, `Heard`, `Heeded`
- `crates/foundryd/src/terminals/draft.rs`: `Draft`, `Held`, `Line`
- `crates/foundryd/src/terminals.rs`: `QUEUE_TAKEN_WITHIN`
- `crates/foundryd/src/terminals/clear_lines.rs`: `LastBuild`, `take_up`
- `crates/foundryd/src/sessions/hooks.rs`: `Unrecorded`
- `crates/foundryd/src/sessions/expiry.rs`: `expire`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_MESSAGE_SINCE`
- `crates/foundryd/src/sync/factory.rs`: `NEWER_OF_A_KIND`
