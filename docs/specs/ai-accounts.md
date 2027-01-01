# AI accounts

Product: Foundry. A change to P1's sessions (D9), to P3's settings, and to the machine mode set by [optional-gateway.md](optional-gateway.md).

Status: approved; 2026-12-13. Drafted from a brainstorm the same day. A council of five models (Claude Fable, Gemini, Grok, Astra, GLMu) said ready after three rounds, with no blocker standing. The vendor terms it rests on were re-fetched on 2026-12-13 (see "Terms this rests on"). See [docs/specs/README.md](README.md) for build status.

## Why

A machine runs Claude Code on one login: the CLIProxyAPI gateway when `FOUNDRY_GATEWAY_URL` is set at install, otherwise the service user's own `claude auth login`. Nothing in the UI shows or changes which. A person with two Claude subscriptions, or with a subscription on some machines and not on others, cannot say so anywhere, and the gateway, which most people will not have, is the only way to use more than one account.

Hosted tools show the alternative. Vims has an "AI accounts" page with a list of accounts for each provider. T3 Code gives each account its own CLI home on a host. Foundry should let a person add their subscriptions in Settings, see which machines hold each one and whether it is ready, choose a default model, and pick an account and model when starting a session.

## Goal

A person adds a Claude subscription from Settings by signing in through Anthropic's own flow on the machines they choose. Each new session runs on the preferred account signed in on its machine, or on one the person picks. When that account cannot be used, the start says why and never moves the work to another account on its own. Foundry never reads, stores, copies or sends a subscription's credential.

Exit criterion: on a fleet of two machines with no gateway, a person:

- adds two Claude accounts, one signed in on both machines and one on the first machine only;
- starts a manual session on each machine with no account chosen, and sees it run on the first account in the preference order;
- starts one on the first machine with the second account chosen, and sees it run on that account;
- disables the first account, and sees a new session on the second machine refused because no enabled account is signed in there;
- resumes the earlier session and sees it run on the account it started on.

No file Foundry writes, and no record, log line or API response, holds a token. Every view this spec adds matches its design under the pixel test, in both themes (see Targets and Pixel test).

## Scope

In:

- Claude accounts: adding, signing in on more machines, Disable, Remove, status, and the preference order.
- The account a session starts on, for manual sessions and factory runs.
- Default provider, model and effort for manual sessions, and a picker in New Session.
- The gateway as a per-machine mode that can be set from the UI.
- A registry and picker built so later providers fit without reshaping them.

Out:

- Codex accounts. They are in [agent-providers.md](agent-providers.md).
- Grok and Gemini accounts. Each comes with the spec that adds its CLI (step 3 and on, in [optional-gateway.md](optional-gateway.md)). Grok's is [grok.md](grok.md). That spec also decides, for its vendor, whether unattended factory work may run on a subscription. xAI points automation at API keys.
- Usage bars and reset times. See "Later: usage from the status line".
- Switching to another account when one hits its limit, at start or during a session.
- Deleting an account's directory from the UI.
- A per-project default account or model.
- Any change to what is behind a gateway.

## Targets

The AI accounts page and the Add account dialog were redrawn on 2027-01-01. [settings-design.md](settings-design.md), "AI accounts", says how they are built. The dialog is built, so it has no row here: its references are in [settings-design/](settings-design/), and the same test compares it with them. Until the page is built, its row below is what the app and its test follow, and the issue that builds it removes that row, its references and its part of the test.

The designs live in `~/Documents/foundry-ai-accounts.pen` (pen.dev), a copy of `foundry-board.pen` with ten frames added below the board. They are exported into [ai-accounts/](ai-accounts/) so a factory machine can read them. Each frame is 1440 × 1024, in a dark and a light version. The AI accounts page's HTML references are 1440 × 1260, so that the Antigravity and Grok sections are not cut off:

| View | Frame in the .pen | Look (PNG) | Reference for the test (HTML) | Elements the pixel test compares |
|------|-------------------|------------|-------------------------------|----------------------------------|
| AI accounts page | `Settings · AI accounts (dark)` / `(light)` | `accounts-{dark,light}.png` | `accounts-{dark,light}.html` | `Settings Main`. `AI accounts Nav Item` is not compared: its picture draws the menu from before its groups had their own colours, and `web/e2e/settings-menu.spec.ts` checks the entry instead |
| New session picker | `New session · Account and model picker (dark)` / `(light)` | `new-session-{dark,light}.png` | `new-session-{dark,light}.html` | `New Session Dialog`, `Model Picker Popover`, `Account Menu` |
| Start refused | `New session · Start refused (dark)` / `(light)` | `start-refused-{dark,light}.png` | `start-refused-{dark,light}.html` | `New Session Dialog`, `Signed out Notice` |
| Machine gateway | `Settings · Machine foundry-w4 · Model gateway (dark)` / `(light)` | `machine-gateway-{dark,light}.png` | `machine-gateway-{dark,light}.html` | `Model gateway Section` |

The HTML files are pen.dev's `html-css` export of the same frames, with each element's layer name as `data-pencil-name`. They hold every box, colour, padding, gap, radius, font size, weight and line height. The PNGs are for people.

The test compares elements, not whole frames. The New session frame shows states side by side that the app shows one at a time: the account menu is in a callout beside the dialog. The backdrops (the Flow board behind the dialogs, the rest of the machine page) are context and are not compared. In the "Start refused" frame, the at-limit notice is inside `New Session Dialog`, and the signed-out variant is compared on its own as `Signed out Notice`.

Strokes in the .pen. A stroke on some sides of a box only is set to inside on these layers: the `Modal Footer`, `Search Row` and `Effort Row` lines in the New session and Start refused frames. pen.dev exports a centred one as `box-sizing: content-box` at the box's full width without taking off its padding, which made each footer 40 px wider than its modal and cut off its buttons. An inside one exports as a `border-box` border, which adds 1 px to a box whose height fits its content, so the HTML's footers and bordered rows are 1 px taller than the PNG draws them. Keep this setting on those layers when a frame changes. The model picker's `Provider Rail` and the backdrop's bordered rows keep a centred stroke: the rail does not end past the popover's right edge, which the test checks, and the backdrop is not compared.

Where this spec and a reference disagree on looks, the reference wins. Where they disagree on behaviour, this spec wins. A reference that is wrong is fixed in the .pen, re-exported, and lands in its own pull request before the build that needs it. Each visible string in a compared element is the reference's string, filled from the fixture.

One exception, approved by the owner on 2026-12-17 ([#1550](https://github.com/original-solutions/foundry/issues/1550)): the Add account frames, which [#2885](https://github.com/original-solutions/foundry/issues/2885) has since removed, were re-exported in the same pull request as the `AddAccount.tsx` change that matches them. A references-only pull request fails the pixel test against today's app, and the app change fails it against today's references, so the two can only pass together, as with #1469.

The same exception, approved by the owner on 2026-12-17 ([#1702](https://github.com/original-solutions/foundry/issues/1702)): the New session and Start refused frames were re-exported in the same pull request as the `NewSession.tsx` change that matches them, for the same reason.

The same exception, approved by the owner on 2026-12-24 ([#2241](https://github.com/original-solutions/foundry/issues/2241)): the New session HTML references draw the twelve-row picker in the same pull request as the `KNOWN_MODELS` change, for the same reason. The PNG exports still show four rows.

The same exception, approved by the owner on 2026-12-28 ([#2360](https://github.com/original-solutions/foundry/issues/2360)): the AI accounts HTML references draw the Antigravity section, and the New session HTML references draw the line "foundry-w4 runs an older Foundry, which cannot run Antigravity. Update it first.", in the same pull request that turned `ANTIGRAVITY_OPEN` to `true`, for the same reason. That constant held Antigravity back until it shipped, and is gone. The PNG exports show neither.

The same exception, approved by the owner on 2026-12-29 ([#2370](https://github.com/original-solutions/foundry/issues/2370)), following #2360's: the AI accounts HTML references draw the Grok section, the Add account ones, which [#2885](https://github.com/original-solutions/foundry/issues/2885) replaced with those in `docs/specs/settings-design/`, drew "Grok" in the Provider control, and the New session ones draw the line "foundry-w4 runs an older Foundry, which cannot run Grok. Update it first.", in the same pull request that turned `GROK_OPEN` to `true`, for the same reason. That constant held Grok back until it shipped, and is gone. The PNG exports show none of them.

## Terms this rests on

Re-fetched on 2026-12-13. The full report, with sources, is kept with the brainstorm.

- Anthropic, [Claude Code legal and compliance](https://code.claude.com/docs/en/legal-and-compliance): "developers may not collect, store, or intermediate Claude.ai credentials or session tokens — sign-in to a Claude account must complete through Anthropic's own flow." The same page does not prevent "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription, including where a platform hosts Claude Code".
- Anthropic, [authentication](https://code.claude.com/docs/en/authentication): "To stay signed in to multiple accounts at once, such as work and personal accounts, give each account its own configuration directory."
- Anthropic, [Usage Policy](https://www.anthropic.com/legal/aup): prohibits "create multiple accounts, to avoid detection, circumvent product guardrails", and reselling or proxying access "including services that route requests through consumer subscriptions".
- OpenAI, Google and xAI each prohibit getting around rate limits. OpenAI's Codex CI guide says of `auth.json`: "Do not share the same file across concurrent jobs or multiple machines."

So an account is signed in on each machine through the vendor's flow, Foundry holds no token, and no rule picks a second account because the first hit its limit.

## Decisions

| # | Question | Decision |
|---|---|---|
| A1 | What an account is | One vendor identity, signed in on one or more machines. Each sign-in is a Claude Code configuration directory, `$FOUNDRY_HOME/accounts/<local id>`, on the machine that holds it, made by the unmodified `claude auth login`. A Codex sign-in is a folder of the same kind with `CODEX_HOME` set to it, made by the unmodified `codex login` ([agent-providers.md](agent-providers.md), AP7). A provider's API key, or an endpoint with its key, is an account too (AP19, AP22) |
| A2 | Who holds the credential | Claude Code, in that directory, as it does for any login. Foundry starts the sign-in and reads the status. It never reads, copies or sends a token. Codex holds its own sign-in the same way, and Foundry never opens its `auth.json`. A key or an endpoint that a person adds is held by Foundry, in the secret store of each machine they picked ([agent-providers.md](agent-providers.md), AP19, AP22; ADR 0112) |
| A3 | The identity key | The pair (organisation id, email) that `claude auth status --json` prints as `orgId` and `email`, carried on the wire as one string, `<orgId>/<email>`, so it can be a set member and a start's account pick. Two sign-ins with one email in different organisations are two identities. The output has no account id: measured on 2026-12-13 with Claude Code 2.1.336, a claude.ai login prints `loggedIn`, `authMethod`, `apiProvider`, `analyticsDisabled`, `projectsDirectory`, `configDirectory`, `loginExpiresAt`, `consoleProfileSignInOffered`, `email`, `orgId`, `orgName`, `subscriptionType`, `storedClaudeAiLogin`, `planTier` and `storedLoginOrganizationUuid`. A login through `ANTHROPIC_AUTH_TOKEN` prints no `email`, so it has no identity. Plan is a display field. Codex names no account, so a Codex sign-in is `chatgpt/<label>`, with a label the person types (AP8). A key or an endpoint is `key/<random id>`, made when it is added (AP19) |
| A4 | What Foundry reads from `auth status` | An allowlist: `loggedIn`, `email`, `orgId`, `subscriptionType` and `planTier`. Every other field is ignored. The raw JSON is never stored or logged |
| A5 | Where the account list lives | Each sign-in is a record written by the machine that holds it (`AccountRecord`). The preference order, the Disabled set, the Removed set and the manual-session defaults are `SharedSettings` fields, numbered by the acting coordinator like every shared setting |
| A6 | Which account a start uses | The account the person picked, if any. Otherwise the first identity in the preference order that is not Disabled and has a sign-in on the target machine. That identity's sign-in on the machine must be Ready, or the start is refused with the reason. A sign-in that is Signed out, At limit or Failed is never skipped |
| A7 | No account at all | A machine with no account and no gateway refuses manual starts and factory runs with "no Claude account is signed in on <machine>". A machine whose service user was already signed in keeps working, because that sign-in is listed as an account (A13) |
| A8 | The factory | Follows A6 with no pick. A refused start pauses the run with the reason, as a missing gateway key does today. It never starts on another account. Codex runs factory work on an API key or an endpoint only: a ChatGPT sign-in is not a candidate for it ([agent-providers.md](agent-providers.md), AP24). Nothing changes for Claude |
| A9 | Status of a sign-in | Ready, Signed out, At limit or Failed, observed by the machine that holds it. The start rule (A6) reads only that machine's own row. The fleet page shows every machine's status beside the identity, naming the machine. An identity at its limit on one machine and signed out on another shows both lines, the at-limit line first; the at-limit line offers "Try again" only while the session it hit its limit in is known. Failed is for a key or an endpoint: a turn on a Claude key, or a Codex seat's or build's turn on a key or an endpoint, ended with `authentication_failed` or `billing_error` ([agent-providers.md](agent-providers.md), AP16). A Claude key is also stored as Failed when it is added (AP25). A Codex sign-in is never Failed |
| A10 | At limit | Set when a session on that sign-in sends `StopFailure` with `"error": "rate_limit"`. Cleared by the next completed model turn on that sign-in. "Try again" lets one start go ahead and leaves At limit in place until that turn completes. An `auth status` check never clears it. Nothing in v1 supplies a reset time (`StopFailure` documents none), so v1 has no timed clear. Failed clears the same way: only a completed model turn on that account clears it, and "Try again" lets one start go ahead ([agent-providers.md](agent-providers.md), AP16). A Claude key can be At limit. Foundry never sets At limit for a Codex account |
| A11 | A session's account | Every session records its identity and its directory. A resume uses that directory, and is refused with the reason if the directory is gone or now holds another identity. Changing account means a new session |
| A12 | The gateway | A per-machine mode, outside the account list. When it is on, every Claude session on that machine goes through it, as today, and the account list does not apply there. The one exception is a council seat that names an account: it runs on that account ([council.md](council.md), CN2). The model and effort defaults still do |
| A13 | Upgrade | A machine installed with `FOUNDRY_GATEWAY_URL` keeps its gateway, unchanged. A machine whose service user is signed in to Claude Code in its default location gets that sign-in listed as an account ("default login"), placed by identity in the order. New installs have no gateway |
| A14 | Remove | Removes the identity from Foundry: it joins the Removed set and leaves the Disabled set in the same settings edit, and each machine marks its rows removed. An acting machine on an earlier build leaves it in the Disabled set. The directories stay, with their sign-in and transcripts, and running sessions are untouched. An offline machine marks its rows when it next joins. Removing a key or an endpoint also deletes the stored key, and an endpoint's URL, on each machine when it marks its row removed, so an offline machine deletes them when it next joins ([agent-providers.md](agent-providers.md), AP19). Disable is the immediate fleet-wide stop. The default location (`~/.claude` or `CLAUDE_CONFIG_DIR` from the service) is never deleted |
| A15 | Re-adding | Signing in to an identity that has a kept directory on that machine reuses that directory, and the identity leaves the Disabled set with the Removed set, in one settings edit, so a re-added account comes back enabled, even when an acting machine on an earlier build left it in the Disabled set at its removal. If acting machines on an earlier build number both the remove and the re-add, the account comes back disabled, and one Enable fixes it. A re-add that fails after its un-remove landed puts the identity back in the Removed set later, but not when another machine has re-added that identity since. That check comes under `RE_ADDS_SINCE`: an acting machine below it leaves the put-back owed until a machine that speaks it is acting, and a re-add that only such a machine numbered counts as unknown, so the put-back goes ahead as before. A key or an endpoint has no re-add: adding the key again makes a new account ([agent-providers.md](agent-providers.md), AP19) |
| A16 | The same identity twice on one machine | Refused. The new directory, which was never used, is deleted, and the person is told which existing sign-in holds that identity. The exception is a sign-in that is the machine's default login while that login is out: its record moves to the new directory ("The account record", below) |
| A17 | A separate home | Each account directory is its own Claude Code home. User-level `CLAUDE.md`, MCP servers and commands in the default location do not follow into it. Settings says so in the head of the Claude section. Hooks do not depend on it: Foundry registers them through the per-session `--settings` file |
| A18 | Defaults and picker | Manual sessions take the default provider, model and effort from `SharedSettings`. New Session has a picker: a provider rail (Claude and Codex, with Codex offered when the machine reports it installed, [agent-providers.md](agent-providers.md), AP23), a model list from a static per-provider catalogue plus free text, and effort. The factory keeps its own model and effort settings |
| A19 | Mixed fleets | The account record and the new settings fields come under `ACCOUNTS_SINCE`. A machine below it runs as today. A start with an explicit account choice sent to it is refused, not run on its legacy login |

## How it works

### Adding an account and signing in

Settings › AI accounts lists providers. The page has "Add account", which asks for a provider, a kind of account and a machine ([agent-providers.md](agent-providers.md)). This is what a Claude sign-in does. The machine must be online. Foundry makes a new directory there, `$FOUNDRY_HOME/accounts/<local id>`, mode `0700`, and opens an ordinary terminal session on that machine running `claude auth login` with `CLAUDE_CONFIG_DIR` set to it. On a machine without Claude Code the same terminal installs it first ([ADR 170](../adr/0170-signing-in-installs-a-missing-cli.md)). The person finishes the sign-in in Anthropic's flow, in their browser.

When that install fails, no login check runs, nothing is written, and the sign-in fails with "Claude could not be installed on this machine, so no account was added. Its terminal says why."

When the terminal exits after a sign-in, the machine runs the start's login check (`claude auth status --json`, the five-case reading in [optional-gateway.md](optional-gateway.md), G5) under that directory. Only a logged-in answer writes an `AccountRecord`, and only after A15 and A16 are applied. Any other answer writes nothing. The sign-in then fails with "The sign-in ended before Claude Code was logged in, so no account was added. Start it again and finish the login in its terminal." for a not-logged-in answer, "The sign-in could not be checked, so no account was added. Start it again; if it fails again, this machine's daemon log says why." when the check gives no answer, and "The login worked, but the account could not be kept on this machine, so it was not added. Start the sign-in again; if it fails again, this machine's daemon log says why." when its record cannot be kept. None of them says "sessions cannot start", which is a start's refusal. A directory that never produced a record is swept at the next daemon start. A directory a record names, including a removed one, is never swept.

The terminal's output is not kept for replay, since the sign-in prints a one-time code and URL. When the terminal exits, the dialog reads `Checking the sign-in on <machine>.` and cannot be closed until the check answers, unless 3 minutes pass with no answer, when its close button returns. The terminal in the dialog shows no `Ended` footer and no `Clear`.

"Sign in on another machine" on an identity's row does the same on the machine the person picks. When it finishes on a different identity than the row's, A16 applies to that machine, and the new sign-in is listed under the identity it actually is.

### The account record

`AccountRecord`, written only by its machine: owner (that machine), local id, provider (`claude`), identity key, email, plan, directory, `default_login`, status, `at_limit` (the session's id and name, while the status is At limit), `removed`, and its version. No field holds a secret. Each machine runs the 5-minute login check from optional-gateway.md once per directory it holds, and writes a new version when the status changes. A check that cannot be read leaves the status as it was (G5 case 1, 2 or 4 does not turn Ready into Signed out). An answer of not logged in does. A sign-in from Settings of an account whose record is the machine's default login, while that login is out, keeps the record's id and points it at the new sign-in's directory, with `default_login` false. Nothing is moved out of the default location, so a session that ran there resumes only once `claude auth login` has signed it in again, and its refusal says so.

### Choosing the account at start

A start carries an optional account pick (identity key). Without one, the machine applies A6 against its own records and the shared order. The refusal sentences are:

- "<email> is signed out on <machine>. Sign in again from Settings › AI accounts, or pick another account."
- "<email> hit its usage limit on <machine>. Try again, or pick another account."
- "<email> could not be checked on <machine>; see the daemon log."
- "No Claude account is signed in on <machine>."

A manual start shows the sentence where a refused start shows it today, with "Pick another account" and, for At limit, "Try again". A factory start that is refused pauses its run the way a missing gateway key does today. The factory never offers a pick.

The chosen directory is set as `CLAUDE_CONFIG_DIR` on the child, and written to the session's record beside its identity (A11). A start on a default-login account sets nothing, as today.

### The gateway

A machine's settings page gets "Model gateway": off, or a URL and key. The URL is a machine-local value stored with the machine's secrets through `POST /api/machines/{id}/secrets` under a new name, `gateway-url`. It is not a secret, but it belongs to that machine alone, and the page shows it as set or not set, as it does the key. The key uses the existing `gateway` name. `FOUNDRY_GATEWAY_URL` in the service's environment still counts, and wins when both are set, so an installed machine is unchanged. G1 to G3 of optional-gateway.md otherwise stand, with "the URL" meaning either source.

The page says, under the switch: "A gateway is for upstreams you are permitted to call. Anthropic's Usage Policy prohibits services that route requests through consumer subscriptions. Foundry does not check what is behind it."

### Settings and the picker

`SharedSettings` gains `accounts: AccountSettings`: per provider, `order: Vec<IdentityKey>`, `disabled: BTreeSet<IdentityKey>`, `removed: BTreeSet<IdentityKey>`, and `defaults: { provider, model, effort }`. An identity seen in a record and missing from the order is added at its end by the machine that saw it first, through a normal edit. This holds for a sign-in only: a key or an endpoint stays outside the order until a person moves it ([agent-providers.md](agent-providers.md), AP19).

Settings › AI accounts shows each identity with its email, plan, the machines it is signed in on with each one's status, drag to reorder, Disable and Remove. It shows the defaults above the list, and the A17 note in the head of the Claude section.

New Session replaces the free-text model field with the picker (A18), starting on the defaults. An "Account" line reads "<email> (automatic)" and opens a list of the identities signed in on the session's machine, each with its status. On a gateway machine the line reads "Gateway" and cannot be changed.

### Later: usage from the status line

Claude Code's status line input has `rate_limits.five_hour` and `rate_limits.seven_day`, each with `used_percentage` and `resets_at`, for Pro, Max and Ultra subscribers after the first API response ([status line docs](https://code.claude.com/docs/en/statusline)). A `statusLine` command in the per-session `--settings` file could send these to the daemon, which would give usage bars and a timed clear for A10 without a credential. It is left out of v1 because it replaces the person's own status line. It can come in once a wrapper runs the person's command and prints its output unchanged, with a test that `--settings` takes precedence over user configuration. Adopting it also widens "a session's state comes from Claude Code's hooks" to documented structured interfaces, which needs its own decision.

## Changes to other documents

- `AGENTS.md`, Invariants: the session line gains "on the account its start chose ([ai-accounts.md](docs/specs/ai-accounts.md)) when the machine has no gateway".
- `P1-core.md`, D9: "A machine without one runs Claude Code on its own login" becomes "...on the account chosen at start (see [ai-accounts.md](ai-accounts.md))".
- `optional-gateway.md`: G1 notes that the URL may also come from the machine's `gateway-url` value. The login check runs per account directory.
- `P3-settings.md`: the secrets route accepts `gateway-url`.
- `docs/install.md`: "No gateway: sign in from Settings › AI accounts" joins the existing `claude auth login` line.
- `docs/specs/README.md`: a row for this spec.
- A new ADR, with the next free number on `main`, named `foundry-never-holds-a-model-credential`, records A2, A6 and A10 and quotes the terms they rest on.
- `docs/feature-map/`: a new area file for AI accounts, written from a driven build.

## Pixel test

`web/e2e/accounts-visual.spec.ts` with `web/e2e/fixtures/ai-accounts.json`. It follows `web/e2e/flow-visual.spec.ts`, and reuses its helpers where they fit.

**Isolation.** The test serves the built app and owns every request. `page.route("**/api/**")` answers each read from the fixture, and `page.routeWebSocket` answers `/api/events` with the fixture's snapshot. Any request or socket the fixture does not answer fails the test and names the URL.

**Determinism.** Viewport 1492 × 1260, and 1492 × 1176 for the `New Session Dialog` with the picker open (the Match paragraph says why), and 1440 × 1024 for the dialogs that add an account, `deviceScaleFactor: 1`, `timezoneId: "Australia/Brisbane"`, `locale: "en-AU"`, and `page.clock.setFixedTime` at the fixture's `now`. Scrollbars are hidden by a test-only stylesheet. Before each shot the test waits for `document.fonts.ready`, asserts that `document.fonts.check` passes for every face the reference uses, and moves the mouse to (0, 0). Screenshots use `animations: "disabled"` and `caret: "hide"`. The theme is set through `setTheme` in `web/src/theme.ts`, once for dark and once for light.

**Fixture.** It holds exactly the references' data:
- three identities in this order: `alex@acme.dev` (Max), signed in on foundry-w4, foundry-w5 and personal-mac, all Ready; `alex.personal@gmail.com` (Max), At limit on foundry-w4 after session `fix-login-redirect` and Ready on personal-mac; `ci@acme.dev` (Pro), Signed out on foundry-w5;
- `old@example.com` (Pro), disabled;
- the defaults `Claude`, `opus`, `high`;
- the machines foundry-w4, foundry-w5 and personal-mac online and foundry-vps-1 offline;
- the New Session workspace `acme-web · main · foundry-w4` and the prompt text the reference shows;
- foundry-w4 with the gateway on and its URL set;
- the nav summaries the references show for every Settings item.

**Reference render.** The test loads each HTML reference from `docs/specs/ai-accounts/` in the same browser and context. It removes the Google Fonts `link` and `preconnect` tags, adds `@font-face` rules for the bundled woff2 files, and takes an element screenshot of each compared element (Targets table), found by its `data-pencil-name`. Any request other than the bundled fonts fails the test. These renders are the baselines. Nothing is committed from them.

The dialogs that add an account have their own references, `add-account`, `sign-in-codex` and `sign-in-grok`, loaded from `docs/specs/settings-design/`. Their compared element has no name of its own: it is the `div` directly inside the `Modal backdrop` layer. Each side draws the backdrop in `#808080`, so what is behind the dialog does not show through its corners.

**App states.** Each compared element is shot in the app state it shows:
- `Settings Main`: `/settings/accounts`.
- `New Session Dialog`, `Model Picker Popover` and `Account Menu`: New Session on foundry-w4 with the picker open, then with the account menu open.
- `New Session Dialog` with the notice: the start refused for `alex.personal@gmail.com` at its limit. `Signed out Notice`: the start refused for `ci@acme.dev`.
- `Model gateway Section`: foundry-w4's page under `/settings/machines/` with the gateway on.
- `add-account`: `Add account` from `/settings/accounts`, with Codex, Endpoint and foundry-w4 picked, the label `Work API`, the URL `https://api.example.com/v1` and a key of 16 `•`. The test hides the note `About this key`, which the reference does not draw.
- `sign-in-codex`: Codex, Sign-in and foundry-w4, with the label `Work`. The test hides the note `About this sign-in`. The reference draws `Use this computer's browser`, with the words beside it, outside the dialog's element, so the test adds that layer's text to the lines it compares.
- `sign-in-grok`: Grok and foundry-w4, with the label `Work`. The test hides the note `About this sign-in` and the button `Sign in with a device code`.

**Match.** Each app element is located by a `data-testid` named after the reference's layer name in kebab case (`settings-main`, `model-picker-popover`, and so on). The test writes each reference element shot to the snapshot path (under `web/test-results/accounts-visual/`, never committed), and then calls `expect(locator).toHaveScreenshot(name, { threshold: 0.1, maxDiffPixels: N })` on the app's element. It first checks the two images have exactly the same width and height, and fails with both sizes when they do not. N is measured in the first pixel-test pull request: half the diff pixel count of the smallest negative control below. That pull request records N here, and N may not exceed 100. N is 100: #1422 measured the three controls it runs on `Settings Main` at 19158 (border), 17539 (padding) and 569 (`At limit`) diff pixels, and half of 569 is above the cap. Those counts are from Playwright's bundled Chromium; on Google Chrome stable 159.0.8154.58, the browser CI runs (`channel: "chrome"`), the same controls give 19067, 17121 and 551, and N is still 100. #1427 re-measured N with the fourth control, the gateway warning one word longer on `Model gateway Section`: 493 diff pixels on the bundled Chromium and 595 on Google Chrome stable 159.0.8154.107, with the border, padding and `At limit` controls at 19067, 17121 and 551 on that Chrome. Half of the smallest is above the cap, and N is still 100. The word goes before "check" ("does not ever check"), so the text after it moves; a word added after "behind it." moves nothing else and gives only 107 and 91 diff pixels, and half of those is below the 72 and 75 diff pixels that the light `New Session Dialog` and `Account Menu` cases already show against their references on that Chrome. The page's spec shoots at a 1492 × 1260 viewport, not 1440 × 1024. The design's `Settings Main` layer is 1208 × 1008, and the app's main area reaches that size at 1492 × 1064 (at 1440 × 1024 it is 1156 × 968). The Codex section and the page's one "Add account" button, which [agent-providers.md](agent-providers.md) adds, make the page's content 28 px taller, so the viewport grew by 28 px, to 1092. The Antigravity section makes the content 82 px taller again, and the viewport grew by 84 px, to 1176. The Grok section makes it 85 px taller again, and the viewport grew by 84 px, to 1260. The height stays even, because an odd one puts the centred dialogs on half a pixel. The `New Session Dialog` with the picker open stays at 1492 × 1176: its reference draws the picker above the model button, and from a height of 1226 the picker fits below the button and opens there. No design frame draws that open form: its parts of the HTML references are written from that spec's wording and from the styles the frames already use, and the PNGs still show the frames without it. As a second check, the whitespace-normalised `innerText` lines of each app element equal those of its reference element. On a mismatch, the actual image, the reference and the diff are written under `web/test-results/`, which CI uploads on failure.

**Negative controls.** Each case changes one thing on the rendered app and asserts that the comparison fails:
- the account row border colour set to the accent colour;
- the first account row's padding raised by 4 px;
- `At limit` changed to `Ready` on the second identity's foundry-w4 chip;
- the gateway warning's text one word longer, the word added before "check";
- the `add-account` dialog's muted text set to the accent colour;
- the `add-account` dialog's `Label` field 2 px lower.

**Unwired controls.** The reference draws every button enabled, and the pixel test compares them in that look. Until #1423 and #1424 wire them, the page's buttons (the default pickers, Disable, Enable, Remove, the sign-in links and Add account) are `aria-disabled` and keep the reference's look. On hover they show a not-allowed cursor, which no screenshot captures, and so does the drag handle until #1423 wires reordering. "Try again" works and is not disabled.

**Platform.** CI's Linux Chrome is the judge. Both sides render in the same browser. The spec sets `updateSnapshots: "none"` for itself.

A builder iterates until the test passes. It does not loosen the thresholds, edit the HTML references, change `updateSnapshots` or skip the negative controls.

## Testing

Tests come first.

- Selection (unit): A6 over every combination of picked or not, Disabled, Removed, absent on the machine, and each status. The case that matters most: the first identity is At limit and the second Ready, and the start is refused, not moved.
- Status (unit): `StopFailure` with `rate_limit` sets At limit. A completed turn clears it. Try again does not clear it. An unreadable check keeps the previous status. "Not logged in" sets Signed out.
- Identity (unit, fixture): the `auth status` parser reads the allowlist only, builds the key per A3, and drops every other field. A second sign-in of one identity on one machine is refused and its new directory deleted, unless the first is the machine's default login and that login is out: then its record moves to the new directory (A16). Re-adding a removed identity reuses its directory.
- Removal (unit): Remove keeps directories, marks rows, leaves running sessions alone, and never touches the default location. The sweep deletes only directories that never produced a record.
- Resume (sessions, fake agent): a resume uses the session's recorded directory, and is refused when that directory is gone or now reports another identity.
- Environment (sessions, fake agent): a start on an account directory gives the child that `CLAUDE_CONFIG_DIR`, and a start on the default login gives none. A gateway machine is unchanged. No session file, record or log line holds a value from the fixture's token field.
- Mixed versions (unit): a start with an explicit account sent to a machine below `ACCOUNTS_SINCE` is refused.
- Wire: every new field round-trips, is skipped when empty, and parses from a copy written before the change.
- Web: every compared element passes the pixel test in both themes. The picker starts on the defaults; the Account line lists only identities signed in on the session's machine; a refused start shows its sentence with "Pick another account", and "Try again" for At limit; there are no empty provider sections.
- Contract (`crates/foundryd/tests/claude_contract.rs`, `#[ignore]`, `FOUNDRY_CONTRACT=1`), written and run before the code: `claude auth status --json` under a fresh `CLAUDE_CONFIG_DIR` after a sign-in reports the fields A3 needs, and two directories on one machine (macOS keychain included) report two separate identities. If either fails, the build stops and asks on the issue.

## Cut

Each line is one issue. The first comes first. The others can run side by side once it has landed.

| # | Issue | Depends on |
|---|---|---|
| 1 | Contract test (A3, A17). Proto: `AccountRecord`, `SharedSettings.accounts`, `ACCOUNTS_SINCE`, `wire.ts` | none |
| 2 | Daemon: sign-in session, the per-directory check, records, sweep, A14 to A16 | 1 |
| 3 | Daemon: selection at start (A6 to A11), refusals, the factory pause, resume binding | 1 |
| 4 | Daemon: `gateway-url` and the machine's gateway mode (A12, A13) | 1 |
| 5 | Web: Settings › AI accounts page and its nav item, with the pixel-test harness (the nav item's picture is no longer compared, see [Targets](#targets)), fixture and the page's cases | 2 |
| 6 | Web: the Add account modal and its two result states, with their pixel cases | 5 |
| 7 | Web: the New Session picker, account menu and refused notices, with their pixel cases | 3, 6 |
| 8 | Web: the machine page's Model gateway section, with its pixel case | 4, 7 |
| 9 | Docs: AGENTS.md, P1, optional-gateway, P3, install, the ADR, the feature-map area | 2, 3, 4 |

Issues 5 to 8 each add cases to the same test file and fixture, so they run one after another.
