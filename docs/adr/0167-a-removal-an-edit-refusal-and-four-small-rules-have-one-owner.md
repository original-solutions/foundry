# 167. A removal, a refused edit and four small rules have one owner

Status: accepted, 2026-12-28

## Context

Decisions [161](0161-a-rule-two-modules-share-has-one-owner.md) and [164](0164-a-poisoned-lock-an-unread-secret-store-and-three-small-rules-have-one-owner.md) gave eleven shared rules one owner each. More were still written out in several modules:

- Removing a file or a folder that is not there is no error. About 30 places in 22 files each looked for that error by hand.
- A settings edit the coordinator could not make answers with a status and its own words. Thirteen route files built that answer.
- A project was looked up by its id in the shared settings in 43 places.
- A list of GitHub logins was searched, whatever the case, in 15 places.
- Three modules each turned a session's text into the text to keep, or none when it was empty. Three each cut a reason to one line, and two each wrote a line end as an escape.
- The web looked up a workspace, or its machine, by id in nine places, and spelled the keys that send (Ctrl or ⌘ with Enter) in six.

## Decision

- `removal::gone` takes what a removal answered. The caller says its own words for any other error. `session_keys.rs` keeps its own check, because it syncs the folder only when it removed a file.
- `CoordinatorError` becomes an `ApiError` through `From`. `api/factory.rs` still asks `edit_status`, because its answer adds the field and the runs. `api/attention.rs` still asks it too, because it maps its own `Refusal`, which holds a `CoordinatorError` as one kind, to a status.
- `SharedSettings::project` finds a project by its id.
- `secrets::lists_login` searches a list of logins. It sits beside `is_login`.
- `messages::prepared`, `text::reason_line` and `text::escape_line_ends` make a text ready.
- `workspaceIn` in `web/src/fleet.ts` gives a workspace with its machine, and `sendsNow` in `web/src/shortcut.ts` reads the keys that send.
- `crates/foundryd/tests/module_graph.rs` and the `one-rule-owners` lint fail when a copy, as it was spelled before, comes back.

## Code

- `crates/foundryd/src/removal.rs`: `gone`
- `crates/foundryd/src/api/error.rs`: `edit_status`
- `crates/foundry-proto/src/settings.rs`: `project`
- `crates/foundryd/src/secrets.rs`: `lists_login`
- `crates/foundryd/src/factory/messages.rs`: `prepared`
- `crates/foundryd/src/factory/text.rs`: `reason_line`, `escape_line_ends`
- `web/src/fleet.ts`: `workspaceIn`
- `web/src/shortcut.ts`: `sendsNow`
- `crates/foundryd/tests/module_graph.rs`: `rules_still_copied_after_164`
- `web/eslint/one-rule-owners.js`: `findsWorkspace`, `sendChord`
