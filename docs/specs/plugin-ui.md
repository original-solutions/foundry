# Plugins on Foundry's screens

Product: Foundry. An added plugin can have a page in Foundry's menu and a panel on a run. The plugin says what to show, as JSON, and Foundry draws it. The contracts a plugin is written against are published as files its author's tools can read.

Status: draft 2026-12-31, version 3. Written from Tom's decisions in chat on 2026-12-31, against `main` at `0ef2bb0af`. It adds to [plugins.md](plugins.md), which is approved and being built, and changes none of the issues filed for it. Version 2 follows the council's first round (claude, gemini, grok, codex and glmu): badges, commands, forms, the project panel and a check's settings are cut, a tracker's items only show and link, and a press, a plugin's identity and the hiding of secrets are defined. Version 3 follows its second: the coordinator refuses a press for a tracker, a description belongs to its listener or connection, and an unanswered press is kept for an hour. In the third all five were ready, with nothing blocking in version 3. Awaiting Tom's approval. See [docs/specs/README.md](README.md) for build status.

## Why

[plugins.md](plugins.md) says how Foundry talks to a plugin. It leaves two gaps.

- **A plugin has no place on the screen.** A person who builds from tc-roadmap leaves Foundry to see what a ticket waits for, and every tool they add is one more tab. The Plugins page lists plugins and nothing else shows them.
- **The contracts are prose and examples.** An author copies field names out of a document, and nothing fails when the document and the code part ways.

The usual answer to the first is to let a plugin load its own script into the page. Foundry cannot. Its UI has no login: whoever can open it can change settings and open a shell on any machine ([P3-settings.md](P3-settings.md), S7). A script in the page can do all of that too, so every plugin would hold the whole fleet.

## Goal

Exit criterion:

- tc-roadmap shows a ticket's state and its blockers in the run's peek, and its roadmap as a page in Foundry's menu, with no code in Foundry that names it;
- a person who has not worked on Foundry adds a panel with a button to the guide's example listener, from the guide and the published schema alone;
- a plugin whose UI hangs, fails or sends rubbish leaves every other part of the screen as it was.

## Scope

In:

- The UI contract: one address a listener or a tracker may serve, the three places it can fill, and the blocks Foundry draws.
- Buttons for a listener, which call the listener.
- A JSON Schema for each contract, made from the Rust types.

Out:

- A plugin's script, HTML, CSS, image or Markdown in Foundry's page.
- A plugin's own page in a frame. If a plugin ever needs a screen the blocks cannot give, that is the next thing to design, and not more kinds of block.
- A plugin that acts in Foundry through a button: no merge, label, retry, Ready, setting or session.
- Forms. A plugin's settings are on its own site, and a panel links there. A text box in Foundry's page that sends what is typed to a plugin is a way to ask for a password.
- Buttons for a tracker (PU5).
- Badges on the board's cards, entries in **Jump to**, and a panel on a project's page. Each waits for a plugin that needs it.
- Settings for a check. A check has no service and draws nothing.
- UI for the built-in plugins. Director, Council and Vims have their pages in the code.
- Knowing who pressed. Foundry has no logins.
- Live pushes from a plugin, and reading on a timer.

## Terms

| Term | Meaning |
|---|---|
| Item | One thing a plugin puts on the screen: a page or a panel |
| Place | Where an item goes. Foundry fixes the list |
| Block | One piece of an item, such as a table. Foundry fixes the list and draws it |
| Description | The plugin's list of its items, as a person last accepted it |
| Press | A use of a listener's button |

## Decisions

| # | Question | Decision |
|---|---|---|
| PU1 | Who draws | Foundry, with its own components, from JSON. No text from a plugin is ever read as HTML, Markdown, CSS or script |
| PU2 | One contract or one for each role | One, optional, for listeners and trackers. This amends PL1: the three contracts stay apart, and a plugin that is a service may serve this one beside its own. There is still no `Plugin` trait |
| PU3 | Which way calls go | Outward, as PL3 has it. The browser asks its Foundry, and the acting coordinator asks the plugin. The browser never calls a plugin, so no secret reaches it |
| PU4 | What a button can do | Call the listener that drew it. The answer can show a message, offer a link and have the item read again. Foundry takes no other effect from it |
| PU5 | May a tracker have buttons | No. Its tickets start and steer runs, and a press has no person's name on it. Its items show and link, and a person acts in the tracker, signed in |
| PU6 | When a plugin's items change | When a person accepts them. Foundry never takes a new description by itself, so a menu does not change under anyone |
| PU7 | What happens when it breaks | Its item says so, in its own space. No run, page or other plugin waits for it |
| PU8 | Where the published contract comes from | The Rust types that Foundry reads and writes with. A test fails when the files differ from them |

## Which plugin

| | Listener | Tracker |
|---|---|---|
| One plugin here is | The listener, by its name in the fleet's settings | One project's connection. Two projects on tc-roadmap are two, each with its own description and switches |
| Address of its UI | A **Screen address** of its own, `https` | `<tracker address>/ui` |
| Proof that Foundry is calling | `X-Foundry-Signature: sha256=<HMAC of the exact body with the listener's secret>`, as on an event | The bearer token and the connection id, as on every tracker call |
| Its page in the web | `/plugins/listener/<name>/<item>` | `/plugins/tracker/<project id>/<item>` |
| Shown as | Its name | The tracker's name as kept with the connection, and the project's |

- The screen address is a secret, `listener-ui:<name>`, apart from `listener:<name>`, so neither has to be typed again to change the other. It is set on each machine that can coordinate, by P3's secrets route. A machine reports only its host, and Settings names one that lacks it.
- An accepted description belongs to the listener or the connection, and goes when that is removed or gets a new connection id. A changed screen address keeps it: the address is set on each machine, as the listener's own is, by the people who accept descriptions, and a description only says which items are asked for and what they are called.
- A listener whose name cannot be one part of a web address has no page. Its panels still work.
- An address is the choice of the person who adds the plugin, who can already open a shell on any machine. It may be on the tailnet, as a tool a team runs for itself is. Foundry follows no redirect, and a tracker's token goes only to the tracker's own address.

## The calls

Every call is a `POST` with this body:

```json
{
  "contract": 1,
  "kind": "read",
  "id": "<uuid>",
  "at": "<RFC 3339>",
  "item": "ticket",
  "about": {
    "project": "<name>", "repo": "<owner>/<repo>",
    "run": "<run id>", "issue": "ISS-123",
    "head": "<sha>", "pull_request": "<url>"
  }
}
```

| `kind` | Sent when | Fields | Answer |
|---|---|---|---|
| `describe` | A person presses **Check for screens** on the plugin's page in Settings | no `item`, no `about` | The items it offers |
| `read` | An item comes on someone's screen | `item`, and `about` as its place has it | Blocks |
| `press` | A listener's button is pressed | as the item's `read`, and `button`, the button's `id` | What to tell the person |

- `describe` and `read` must change nothing in the plugin.
- `about` holds names and ids, and only those that exist: a run with no pull request sends none. No title, body, question or finding is in it, which is the rule for events.
- The daemon makes `about` from its own records. A browser names a listener by its name or a tracker by its project, an item, and a run only for an item in the `run` place. It never names an address or an `about`. The coordinator checks each time, before it uses a kept answer too, that the plugin is on, that the item is accepted and switched on, and that a run it names exists and is of a project the plugin is for: one the listener hears about, or the connection's.
- **No `press` is ever sent to a tracker.** The coordinator refuses one that names a tracker, whatever sent it.
- An answer is at most 256 KiB. Fields Foundry does not know are dropped.
- `at` lets a plugin refuse an old body sent again. The guide says to refuse one older than 5 minutes.

## Places

| Place | Item | Shows on | `about` |
|---|---|---|---|
| `menu` | A page | A page of its own, with an entry in the top bar | For a tracker, its `project` and `repo`. For a listener, none |
| `run` | A panel | The run's peek, under Foundry's own parts | The run |
| `plugin` | A panel | The plugin's page in Settings | As `menu` |

- **The menu.** This is the top bar, and not the menu of Settings, whose own Plugins entry (#2800) lists what is installed. The top bar has one entry, **Plugins**, after Foundry's own, and only when there is a page. It opens a menu that lists the pages, each as its label and "From <plugin>". On a phone it is a fourth tab that opens the same list. So no plugin's label stands among Foundry's own, and Foundry's entries never move.
- The order in a place is by plugin, then as the plugin lists its items.

A description:

```json
{
  "contract": 1,
  "items": [
    { "id": "roadmap", "place": "menu", "label": "Roadmap" },
    { "id": "ticket", "place": "run", "label": "Ticket" }
  ]
}
```

- An `id` is `[a-z0-9][a-z0-9-]{0,39}`, once in a description. A label is one line of at most 40 characters. There are at most two items in each place.
- An item in a place this build does not know is left out, and the page names it.
- A description that breaks another rule is refused whole, with the item and the rule named. The one accepted before stays.

**Accepting it.** **Check for screens** shows each item with its place and a switch. One that was off stays off, and a new one is on. Saving, through the review bar, keeps the description and the switches in the fleet's settings. They are the only words of a plugin that Foundry keeps. A tracker that answers `404` has no screens, and the page says so, as it does for a listener's.

## Blocks

A `read` is answered with:

```json
{
  "contract": 1,
  "blocks": [
    { "type": "facts", "facts": [ { "name": "State", "value": { "text": "In review", "tone": "good" } } ] },
    { "type": "table", "columns": ["Blocker", "Who"], "rows": [ [ { "text": "ISS-41", "href": "https://…" }, { "text": "Sam" } ] ] },
    { "type": "buttons", "buttons": [ { "id": "nudge", "label": "Nudge Sam", "confirm": "Send Sam a reminder?" } ] }
  ]
}
```

| `type` | Holds |
|---|---|
| `heading` | `text`, one line |
| `text` | `text`, plain, whose line breaks are kept |
| `facts` | `facts`, each a `name` and a `value` |
| `table` | `columns`, their names, and `rows` of cells, as many in each as there are columns |
| `buttons` | `buttons`, each an `id`, a `label` and perhaps a `confirm` |

- A value and a cell are `{ "text", "tone", "href" }`, and only `text` has to be there. `tone` is `neutral`, `good`, `warn` or `bad`, and Foundry picks the colour. The words say it too.
- An `href` is `https`, and not to loopback or a machine of this fleet, so a plugin's link does not open Foundry in the plugin's name. Where the site it opens goes next is that site's. The coordinator takes out one that is anything else and keeps its text, and the browser checks again. It opens on a click, in a new tab with no referrer and no opener.
- A button's `id` is as an item's, once in an answer. Its label is at most 40 characters and `confirm` at most 200.
- The coordinator takes a `buttons` block out of a tracker's answer, and the rest is drawn.
- A block of a type this build does not know shows as "This part needs a newer Foundry."
- At most 50 blocks and 200 rows in a table. An answer that breaks a limit or another rule cannot be read, and none of it is drawn.
- Every page and panel is headed with its label and "From <plugin>". A `confirm` and a press's message show inside the item, under that heading, and never in a dialog or a toast of Foundry's.

## A press

```json
{ "contract": 1, "result": "done", "message": "Reminder sent.", "href": "https://…" }
```

`result` is `done` or `refused`. `message` is at most 300 characters, and `href` follows the rule for blocks. After `done` the item is read again.

- **The `id` is one press.** The browser makes it, and Foundry passes it on. The browser keeps it until `done` or `refused` comes back for that button, whatever is read in between, for up to an hour, so pressing again after a lost answer sends the same one. After the hour, or when the page is closed, the next press is a new one. The daemon refuses an `id` that is not a UUID.
- **Foundry sends a press once** and never repeats one by itself. When it cannot tell if the plugin got it, by a time-out, a dropped connection or a carry's `504`, the item says "No answer from <plugin>. It may have worked."
- **A plugin acts once for an `id`** and answers a repeat as it did before, for at least a day, which is well past the hour.
- **A press is not proof of a person.** Foundry never sends one by itself, but it cannot say who pressed, and anything on the tailnet that can reach the daemon can send one, as it can use every other control. The guide says so: a plugin offers as a button only what anyone who can open Foundry may do.

## What Foundry does with a plugin's words

- What a `read` or a `press` answers goes to the browser and nowhere else: not to a brief, a session, a prompt, a comment, a record or a log line. A log line names the plugin, the item, how long it took and a fixed code.
- They are drawn as text.
- **Secrets are hidden on the coordinator,** before an answer is kept, shown for accepting, or sent on, since only that machine is sure to have the ones it used. Every text goes through `hide_known`, which today does not know a listener's or a tracker's secrets: `listener:`, `listener-ui:`, `tracker:` and `plugin:` join the names it hides. A listener's secret is hidden by its parts, its address and its signing secret, as a GitHub App's is. An address that is only a host is no secret and is not hidden, or a plugin could not link to its own site. What is saved from a description is the text after hiding. An `id` or an `href` that holds a secret makes the answer one that cannot be read. So does a store that cannot be read. As in plugins.md, this stops a slip and not a plugin that means to.
- The browser asks its own Foundry by `POST`, so the check that refuses another site's request holds (`crates/foundryd/src/api/guard.rs`). The call is carried to the acting coordinator when that is another machine, as a merge is.

## Time and load

- A `describe` or a `read` has 5 seconds, and a `press` 30. A carry waits longer than the call it carries.
- An item is read when it comes on screen, on **Refresh**, and after a press that is `done`. Its age is shown.
- The coordinator keeps a `read`'s answer in memory for 15 seconds, for one plugin, one item and one `about`. **Refresh** and **Try again** go past it, and a press drops it.
- At most four calls to one plugin run at once. A fifth is not sent.
- UI calls have their own limits, waits and connections. None of them delays an event, a tracker's own calls or the factory's pass in Foundry. A tracker that limits calls by token must count those to `/ui` apart, or people looking at a page could use up what claims need. The guide says so.

What an item says when there is nothing to draw:

| Case | Words |
|---|---|
| No answer to a `describe` or `read` | "<plugin> did not answer." |
| A status from the plugin that is not `2xx` | "<plugin> answered with an error (<status>)." |
| An answer that cannot be read | "<plugin> sent something Foundry cannot show." |
| The coordinator lacks its secret or address | "<machine> has no secret for <plugin>." |
| Four calls running | "<plugin> is busy." |
| The coordinator is older than this | "<machine> needs a newer Foundry." |

Each has **Try again**. After a failed read the last answer drawn on that screen stays, greyed, with its age. A press that ends in the second or third row says those words and keeps its `id`. None of these is an attention item.

## The published contracts

- `docs/guide/contracts/` holds a JSON Schema for each message: an event, `plugin.json`, a check's input and answer, the tracker's bodies and answers, and the UI's calls and answers.
- They are made from the types the daemon itself uses, as `web/src/generated/wire.ts` is. A test fails when a file is stale, and `FOUNDRY_BLESS=1 cargo nextest run -p foundryd contract_schemas` writes them again. `schemars` makes them, for tests only, so the binary does not grow.
- A schema allows fields it does not name, as a contract may gain one within a version (plugins.md, Risks).
- Every JSON example in the guide is a file that the same test reads with the daemon's types.
- `foundryd plugin try` lets a listener's author test their screens before adding them. It takes the address and the secret on standard input and a sample `about` for a run in a file, sends a `describe` and a `read` of each item, and prints each answer with what breaks the contract. It presses nothing.
- `foundryd tracker check` gains the same reads for a tracker that serves `/ui`.

## Settings

- A listener's form gains **Screen address**, optional, sent once and shown again only as its host.
- A plugin's page in Settings, which for a tracker is its project's connection, shows its items with their places and switches, **Check for screens**, and its `plugin` panels below.
- Accepting says: "This adds <plugin>'s pages and panels to Foundry for everyone who opens it. Its buttons act in <plugin>, not in Foundry." For a tracker the second sentence is left out.
- No description can be read before the listener and its secrets are saved.

No screen here is drawn yet. The web issues wait for frames of the top bar's **Plugins** menu, a page, a run panel, a press and its message, a failed item, the plugin's page in Settings with its switches, and the phone's tab. Where a frame and this spec disagree, the rule in "The screens" of plugins.md holds.

## Protocol and mixed builds

- `PLUGIN_UI_SINCE` gates the saving of a description and, on the machine it is sent to, of a screen address. Saving a description is refused while the acting coordinator is older.
- A description and its switches are a fleet setting. A copy or a save from a machine below `PLUGIN_UI_SINCE` is taken as holding this machine's own, never as clearing them ([ADR 0096](../adr/0096-a-settings-merge-keeps-every-copy-in-step.md)).
- An older machine shows no plugin items in its web. No run depends on any of this, so no factory is turned off for it.

## Changes to other documents

- [plugins.md](plugins.md), with this spec: PL1 says that a service may also serve the UI contract, and points here.
- `AGENTS.md`, with this spec: a row in the area table.
- `docs/guide/` and `docs/feature-map/` (`flow.md`, `settings-integrations.md`), in the issues that build it.

## Risks

- **A plugin can mislead.** Its text can claim that a run passed. The heading with its name, the fixed look and the place under Foundry's own parts limit that, and a person who adds a plugin trusts its words.
- **The blocks may be too few.** That is the intent: a block or a place is added when a real plugin needs it. tc-roadmap is the test.
- **Another promise.** The UI contract has its own version, and the rule is the one in plugins.md: fields may be added, and none is removed or changes meaning.

## Cut

Each comes after the issue of plugins.md that it builds on.

| Issue | What | After |
|---|---|---|
| A | The schemas for events, checks and the tracker, and their test | #2801, #2804, #2805, #2813 |
| B | The UI contract: its types and schema, the client, the kept description, the hidden names, the read and press routes, and a fake | #2802 |
| C | A plugin's items in Settings, the blocks, the `plugin` and `run` places, and a listener's buttons | B, #2803, frames |
| D | Pages and the **Plugins** menu | C |
| E | Trackers serve it, and `foundryd tracker check` reads it | D, #2819, #2820 |
| F | `foundryd plugin try`, and the guide with its example | B |

Whichever of A and B is built first adds the schema test. tc-roadmap's own side is specified in its repo.

## Testing

- A fake plugin serves every answer on demand: each block, a hang, `500`, a redirect, 257 KiB, JSON that does not parse, and its own secret in a label, a cell, an `id` and an `href`. No test calls a real one.
- Every text field is sent `<img src=x onerror=…>`, and every `href` a `javascript:` address, a loopback one and a fleet machine's. A browser test finds neither an element nor a link made from them.
- Two browsers with one panel open within 15 seconds make one call.
- With a plugin that hangs, a run goes from claim to merge at the same steps as with none, and its events are delivered.
- A press whose answer is lost is sent once. After a **Refresh**, pressing again sends the same `id`, and pressing after `done` or an hour sends a new one.
- A press posted straight to the daemon for a tracker's item is refused and reaches no tracker.
- Setting the screen address on a second machine leaves the accepted description as it was.
- Two projects on one tracker have two pages at two addresses, and each call has its own connection's token.
- The bodies sent hold no title, body, question or finding.
- A settings copy from an older machine clears no description.
- In a real browser against a running daemon: add the example listener, accept its panel, open a run, press its button, and read the message.

## Acceptance criteria

1. A panel a plugin describes shows in the run's peek with its name, and no code in `web/src/` names that plugin.
2. A plugin's text is never an element, a script, or a link whose address is not `https` or is a Foundry machine's.
3. No secret or token is in any answer to the browser, nor a screen address beyond its host, when a plugin sends it back as it is.
4. A plugin that hangs or fails changes nothing but its own items, and slows no run.
5. Foundry sends a press once for each time it is pressed. The `id` stays the same until `done` or `refused`, for up to an hour, through a time-out, a carry's `504`, an error status and an answer that cannot be read. The answer can only show a message, offer a link and, after `done`, have the item read again.
6. A plugin is never asked about a project it is not for, whatever a browser sends.
7. A plugin that changes its description changes nothing on the screen until a person accepts it.
8. An item that is off, and every item of a plugin that is off or gone, is neither shown nor asked for.
9. What a `read` or a `press` answers is in no brief, prompt, comment, record or log line.
10. A tracker's item has no button, and Foundry never sends a tracker a `press`.
11. Changing a field of a contract's Rust type without writing the schemas again fails a test.
12. With no plugin that has a UI, every screen is as it was.

## Open questions

None block the build.
