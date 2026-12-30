# 187. A word read back from a cause stays in the cause and is named once

Status: accepted, 2026-12-31

## Context

The factory decides some things from a word in an event's cause: its `reason`, such as `gate-waits-to-hear`, or its `label`, such as `part`. The words were constants and literals in eight files, and ten places each read the key out of the stored JSON in their own way. A changed spelling on one side would have changed a decision with no error.

An architecture audit asked for a new form of `Step` for each of these facts. A fleet runs two builds during an update, and an older build reads a step text it does not know as `Step::Unknown` and drops the fact. If `ruling-saved` gained a `part` word, an older coordinator would see no saved ruling and could ask for it again. The login of a ruling met the same question before, and `ruling-requested` kept its four parts.

## Decision

- A fact that only narrows a step an older build already acts on goes in the step's cause. The older build still reads the step, and misses only the extra fact.
- A fact that stands alone goes in a step of its own, which an older build keeps and ignores.
- `causes` in `ledger/events.rs` names each word that is read back, and writes and reads the label of a ruling's turn. The writer and the reader use the same name.
- The code of a stuck stop is also a `reason` that is read back. `StuckCode` in `crates/foundry-proto/src/factory.rs` names it, not `causes`, and its text is never reworded either.
- `cause_reason` and `cause_label` read the stored JSON as it is. They do not decode it as a `Cause`, so a cause with a `step` this build does not know still gives its words.
- A word in `causes` is never reworded, because ledgers hold it. `GATE_PASSED_CLEAN` has no writer now, and stays because older ledgers hold it.

## Consequences

A test holds the text of each word. Another fails when one of the words that is spelled nowhere else for another reason appears in production code outside `ledger/events.rs`.

## Code

- `crates/foundryd/src/factory/ledger/events.rs`: `causes`, `cause_reason`, `cause_label`
- `crates/foundryd/tests/module_graph.rs`: `cause_words`
