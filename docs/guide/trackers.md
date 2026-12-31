# Connecting a tracker

A tracker is where a team keeps its tickets, such as a board or a roadmap. This page is for the team that builds one. It has the calls a tracker serves so that Foundry can build its tickets, what it promises, and how to test it with `foundryd tracker check`.

Foundry does not build from a tracker yet. The check already works, so a tracker's side can be built and tested first.

- [Address, token and headers](#address-token-and-headers)
- [The calls](#the-calls)
- [The seven promises](#the-seven-promises)
- [Answers that are errors](#answers-that-are-errors)
- [Run the check](#run-the-check)

## Address, token and headers

A tracker serves the calls below under one address, such as `https://tracker.example.com/api/foundry`. The address starts with `https://` and has no user name, password, query or fragment.

Foundry sends these headers on every call:

| Header | Value |
|---|---|
| `Authorization` | `Bearer <token>`. The token belongs to one person, the **connected person** |
| `foundry-contract` | `1`, the version of this contract |
| `foundry-connection` | The connection's id, a UUID that Foundry made when it connected |
| `idempotency-key` | A UUID, on every `POST`, `PUT` and `DELETE`. A call that is sent again has the same key |
| `content-type` | `application/json`, on a call with a body |

What Foundry needs of every answer:

- An answer of `200` to `299` has the header `foundry-contract: 1`, also when it has no body. Foundry reads an answer without it as another version and stops.
- It comes within 30 seconds and is at most 8 MiB.
- It is no redirect. Foundry follows none, so its token never goes to another address.
- It may have fields that this page does not name. Foundry ignores them. A later version of the contract may add a field. It removes none and changes the meaning of none.

## The calls

| Call | What it does |
|---|---|
| [`GET /`](#get-) | Says who the tracker is and whose token this is |
| [`GET /scopes`](#get-scopes) | Lists what a project can be tied to |
| [`GET /people?scope=`](#get-peoplescope) | Lists the people a ticket can be assigned to |
| [`PUT /connection`](#put-connection) | Tells the tracker the scope and whose tickets this Foundry takes |
| [`DELETE /connection`](#delete-connection) | Says that this Foundry has gone |
| [`GET /issues?scope=&ready=true`](#get-issues) | Lists the ready tickets |
| [`GET /issues?scope=&claimed=true`](#get-issues) | Lists the tickets this connection has claimed |
| [`GET /issues/{key}`](#get-issueskey) | Reads one ticket |
| [`POST /issues/{key}/claim`](#post-issueskeyclaim) | Takes a ticket |
| [`POST /issues/{key}/release`](#post-issueskeyrelease) | Gives it back |
| [`POST /issues/{key}/state`](#post-issueskeystate) | Reports where the run is |
| [`POST /issues/{key}/comments`](#post-issueskeycomments) | Posts a comment |
| [`PUT /issues/{key}/comments/{id}`](#put-issueskeycommentsid) | Edits a comment Foundry posted |

Every id is text. A write that has nothing to answer answers `204`.

### `GET /`

```http
GET / HTTP/1.1
Authorization: Bearer <token>
foundry-contract: 1
foundry-connection: 7f0c2f0e-6f0a-4d53-9a53-0a4b6c1f2d11
```

```http
HTTP/1.1 200 OK
foundry-contract: 1
content-type: application/json

{ "contract": 1, "name": "Example tracker", "person": { "id": "u-1", "name": "Sam" } }
```

`person` is the connected person, whom the tracker knows from the token. The other examples leave out the headers.

### `GET /scopes`

A scope is what a project is tied to, such as a board or a roadmap. `prefix` is what its ticket keys start with.

```json
{ "scopes": [ { "id": "s-1", "name": "Platform roadmap", "prefix": "ISS" } ] }
```

### `GET /people?scope=`

`GET /people?scope=s-1` answers everyone a ticket of the scope can be assigned to, also people who cannot sign in.

```json
{ "people": [ { "id": "u-1", "name": "Sam" }, { "id": "u-2", "name": "Ada" } ] }
```

### `PUT /connection`

Foundry sends this when it connects, when the scope or the choice changes, and again each day.

```json
{ "scope": "s-1", "take": { "from": "me" } }
```

`take` is one of these:

| `take` | The tickets this Foundry takes |
|---|---|
| `{ "from": "me" }` | Those assigned to the connected person |
| `{ "from": "people", "people": ["u-1", "u-2"] }` | Those assigned to one of these people |
| `{ "from": "everyone" }` | Every ready ticket, assigned or not |

Keep the choice. A claim under `everyone` needs it ([promise 4](#the-seven-promises)), and so do notices: with it a tracker can tell a ticket that a Foundry will build from one that a person has to. For notices, stop counting a connection you have not heard from for 7 days.

### `DELETE /connection`

This Foundry has gone. The call has no body, so this example shows its headers. Its claims stay until a person releases them.

```http
DELETE /connection HTTP/1.1
Authorization: Bearer <token>
foundry-contract: 1
foundry-connection: 7f0c2f0e-6f0a-4d53-9a53-0a4b6c1f2d11
idempotency-key: 2b1d7c5e-93f4-4a0e-8c56-6f1e0d9a7b34
```

```http
HTTP/1.1 204 No Content
foundry-contract: 1
```

### `GET /issues`

`GET /issues?scope=s-1&ready=true` answers the ready tickets of the scope, in the tracker's own order. `GET /issues?scope=s-1&claimed=true` answers the tickets that this connection has claimed, and never another connection's. Foundry uses the second to find a claim whose answer was lost.

```json
{ "issues": [] }
```

`issues` holds whole tickets, as the next call answers them.

### `GET /issues/{key}`

```json
{
  "key": "ISS-123",
  "url": "https://tracker.example.com/ISS-123",
  "title": "Export a report as CSV",
  "body": "## Acceptance criteria\n\n1. …",
  "revision": "r-8",
  "assignee": { "id": "u-1", "name": "Sam" },
  "ready": { "id": "p-31", "by": { "id": "u-1", "name": "Sam" }, "revision": "r-8" },
  "claim": null,
  "closed": false,
  "blocked_by": [
    { "key": "ISS-41", "closed": true, "assignee": { "id": "u-2", "name": "Ada" } }
  ],
  "comments": [
    { "id": "c-5", "by": { "id": "u-1", "name": "Sam" }, "instructs": true, "body": "Use semicolons." }
  ]
}
```

| Field | What it holds |
|---|---|
| `body` | Markdown, with the acceptance criteria |
| `revision` | Text that changes when the title or the body changes |
| `assignee` | One person, or `null` for nobody |
| `ready` | The press of Ready that stands: its id, who pressed it and the revision it was for. `null` when there is none |
| `claim` | The claim that stands, as the next call answers it. `null` when there is none |
| `blocked_by` | The tickets this one waits for, open and closed |
| `comments` | `instructs` says whether Foundry may take the comment as an instruction ([promise 6](#the-seven-promises)) |

### `POST /issues/{key}/claim`

Foundry sends what it read: the id of the press of Ready, the revision and the id of the assigned person, or `null` for nobody.

```json
{ "ready": "p-31", "revision": "r-8", "assignee": "u-1" }
```

The answer is the claim. `title` and `body` are the ticket's text at that moment, and `attempt` is one more than the ticket's last.

```json
{
  "id": "k-9",
  "connection": "7f0c2f0e-6f0a-4d53-9a53-0a4b6c1f2d11",
  "attempt": 2,
  "title": "Export a report as CSV",
  "body": "## Acceptance criteria\n\n1. …"
}
```

A claim that is not taken answers `409` and changes nothing.

### `POST /issues/{key}/release`

```json
{ "claim": "k-9" }
```

The claim ends. Refuse it when `foundry-connection` is not the connection that holds the claim, and leave the claim as it is. Release is the one write on a claim that names no assigned person. When the claim assigned the connected person and Foundry has not reported `building`, the tracker clears that assignment, unless a person has changed it since.

### `POST /issues/{key}/state`

```json
{ "claim": "k-9", "assignee": "u-1", "state": "in_review", "pull_request": "https://github.com/acme/app/pull/7" }
```

| `state` | Meaning |
|---|---|
| `building` | A session is building the ticket |
| `needs_info` | Foundry has asked something in a comment and waits. The claim stays |
| `stuck` | Foundry gave up and says why in a comment. A release follows |
| `in_review` | The pull request is open. Only this state has `pull_request` |
| `done` | The pull request has merged. The tracker closes the ticket |

Show them as you like, in your own columns.

### `POST /issues/{key}/comments`

```json
{ "claim": "k-9", "assignee": "u-1", "body": "Which separator should the file have?" }
```

The answer is the comment's id.

```json
{ "id": "c-6" }
```

### `PUT /issues/{key}/comments/{id}`

`PUT /issues/ISS-123/comments/c-6` has the same body as a new comment, with the new text.

```json
{ "claim": "k-9", "assignee": "u-1", "body": "Which separator should the file have, a comma or a tab?" }
```

Only a comment made with this contract can be edited. Refuse an edit of a person's comment with `403` and leave its text as it is, or a token could write words that instruct.

## The seven promises

1. **Ready is a person's.** Only a signed-in person sets it, and no API token can, Foundry's included. It names who pressed it and which revision, and each press has a new id.
2. **Ready is for one text and one person.** An edit of the title or the body clears it, and so does a change of the assigned person. It cannot be set while the ticket is claimed.
3. **A claim is one step.** The tracker takes it only when the Ready id, the revision and the assigned person are all still as sent, nothing the ticket waits for is open, the ticket is open itself, and no one has claimed it. Otherwise it answers `409` and changes nothing. Of two claims at once, one is taken.
4. **A claim uses up its Ready.** It also gives the ticket's next attempt number, keeps the title and the body as they were claimed for as long as it stands, and under `everyone` assigns the connected person when nobody was. All of it happens or none does.
5. **A write names its claim and the assigned person** that Foundry last read. The tracker refuses it once that claim has ended, and answers `409` when the ticket has changed hands. It also refuses a state, a comment, an edit of a comment or a release when `foundry-connection` is not the connection that holds the claim, and the claim then stays. Only a release needs no assigned person.
6. **`instructs` is true** only for a comment that a signed-in person wrote who could press Ready on that ticket when they wrote it. A comment made with a token never has it, and a token cannot edit a person's comment.
7. **A call can be repeated.** The same idempotency key gives the same answer and does the work once. The answer to a repeated claim says what was done, not that the claim still stands: the ticket says that.

Two more things follow from them:

- A claim does not expire. A person who may press Ready can release it in the tracker.
- A ticket that changes hands after its claim stays claimed. Foundry reads it again and decides whether to go on.

A tracker with no claim or no such Ready of its own needs a small service in front of it that keeps both.

## Answers that are errors

| Answer | What Foundry makes of it |
|---|---|
| `401` | The token is not good. A person has to connect again |
| `409` | The ticket is not as Foundry read it. It reads the ticket again |
| `429`, `500` to `599`, or none in 30 seconds | It tries again later, with the same idempotency key. On a `429` it waits at least the whole seconds that `Retry-After` gives |
| Any other `4xx`, a redirect, or a body that does not parse | The call failed |

Foundry never puts the text of an answer in an error or a log.

## Run the check

`foundryd tracker check` tests the promises against a running tracker. `foundryd` needs no setup and no running daemon for it.

You need:

- a scope made for testing
- two open tickets in it that nobody needs. Neither may be claimed. The check changes only these two. It leaves comments on the first, and it closes both. The order of the two `--ticket` flags matters: the first ticket may not wait for any open ticket, and the second may wait only for the first
- a token of the tracker
- a person signed in to the tracker who may press Ready on both tickets
- a second person in the scope, for the first ticket to be assigned to for a while
- a person who may not press Ready on the first ticket, and who did not write the other comment the check asks for, to write a comment on it. The check asks for both comments while the ticket is assigned to the token's person. So where only the assigned person may press Ready, the token's person writes the first comment and the second person writes this one

```sh
foundryd tracker check https://tracker.example.com/api/foundry \
  --scope s-1 --ticket ISS-1 --ticket ISS-2 --token-file ./token
```

- The token is the first line of the file. Without `--token-file` it is read from standard input, so it is never in the command.
- The address may also start with `http://` when it is this computer's own, such as `http://127.0.0.1:3000`, so you can check a tracker while you build it.

The check first says what it needs. Then it makes its calls, and when it needs a person it prints a line and waits up to 15 minutes until the ticket shows that it was done:

```text
DO     Press Ready on ISS-1. If it is Ready now, take that back first.
```

It asks for the same thing more than once, since most promises need a new press. In a test suite, a script can read these lines and act on the tracker as a signed-in person would.

When the tracker answers `429` or `500` to `599`, or does not answer, the check repeats the call for up to 2 minutes. It stops at once when `Retry-After` asks for longer than that. The calls that clean up at the end are repeated within the 4 minutes the clean-up has instead.

At the end it prints a line for each promise, with what it saw:

```text
PASS  1. Ready is a person's: this token could not press it; …
FAIL  2. Ready is for one text and one person: it stayed after an edit of the body
```

| Exit code | Meaning |
|---|---|
| `0` | Every promise was kept |
| `1` | A promise was broken or not checked, or the check stopped before its end. `The check stopped:` says why. It is also `1` when every promise was kept and the check could not clean up after itself: `Left behind:` says what is still there |
| `2` | The command was not complete. Nothing was sent to the tracker |

When it ends it releases its claims and removes its two connections, also after a failure or Ctrl-C. It takes up to 4 minutes for that. When it cannot, `Left behind:` says what is still there. A second Ctrl-C ends the check at once, and may leave a claim. Closing the terminal does not end it early.

The check shows that its own token cannot press Ready. It cannot show that for every other token, so that part is your word.

In a scope where everybody may press Ready, nobody can write the comment of a person who may not. The check then asks for a comment that says only `nobody`, and a `Not checked:` line says that it did not see that part of promise 6. The exit code stays as it is.
