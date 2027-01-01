# The first session

Product: Foundry. A change to the first-run screen: a new person signs in to Claude, signs in to GitHub, picks a repo and starts a manual session.

Status: approved by Tom 2027-01-01. Drafted by Claude the same day from Tom's direction in chat. Not reviewed by the council. See [docs/specs/README.md](README.md) for build status.

## Why

A new person should be at work within 30 seconds of first opening Foundry. Today the first-run screen asks only for a repo address and a task. The Claude sign-in shows as a line under the task box, and the GitHub sign-in is on a machine's page in Settings.

The goal is a manual session, not a factory build. Foundry cannot know whether a new repo has issues that are ready, and a factory build also needs a `.dw/config.yml` and the `factory-build` skill. A manual session needs neither. When the repo has no factory config, creating it is the first session's task.

## Goal

Done when a person on a fresh install, already signed in to Claude and GitHub in their browser, goes from first opening the page to a session that reads **Working** on a private repo of theirs in 30 seconds or less. The repo has no `.dw/config.yml`, and the session ends by opening a pull request that adds one.

- The clock starts when the page first loads and stops at **Working**. Installing Foundry, Tailscale, `gh` and Claude Code is before it.
- The test repo's clone is under 50 MB. A large repo can take longer, and the screen then says it is still downloading.

Nobody has timed this yet. The first timed walk may show that a step has to change.

## Decisions

| # | Question | Decision |
|---|---|---|
| FS1 | The steps | Four, on the first-run screen, in this order: **Sign in to Claude**, **Sign in to GitHub**, **Pick a repo**, **Start your first task**. Claude is first, so that a repo is ready to work in as soon as it is picked. The screen shows when it does today: a fleet with no workspaces and no factory work |
| FS2 | A step that is already done | It shows ticked, with the account, login or repo it found, and the first step not done is open. Claude is done when a session could start on this machine, through an account, the default login or a gateway. GitHub is done when this machine holds a token for a login |
| FS3 | The sign-ins | The ones Foundry has: the Claude sign-in of [ai-accounts.md](ai-accounts.md) and **Sign in with GitHub** ([ADR 0135](../adr/0135-github-sign-in-is-ghs-own-in-a-folder-of-its-own.md)). Each opens from its step. When it succeeds its dialog closes by itself and the next step opens. A failure stays in the dialog with its reason, as now |
| FS4 | Picking a repo | A dropdown with a search field in it. It lists the repos the signed-in login can push to, last pushed first, leaving out archived ones. Typing filters by owner and name. The arrow keys, `Enter` and `Escape` work. With more than one login on the machine, each row names its login |
| FS5 | A repo that is not in the list | **Use a repo address instead** opens today's address field. It works with no GitHub sign-in, so a person without one, or on a machine without `gh`, is not stopped. A list that cannot be read shows the reason, **Try again** and the same link |
| FS6 | What a pick does | It adds the project under the repo's name, with the address `https://github.com/<owner>/<repo>` and the login it was listed under, and starts the download at once, while the person is on the next step. A start that comes before the download ends waits for it, and the screen says `Downloading <repo>…` |
| FS7 | Which GitHub login a manual session uses | The project's login from FS6, for the download, later fetches and the session's own pushes and pull requests. Today that token is used only while the project's factory is on, so a person could sign in, pick a private repo and have the download fail. A project with no such login, which is every project that exists today, works as it does now. A project whose factory is on keeps using its factory logins |
| FS8 | The first task | The existing task form, with the new project picked. When the default branch has no `factory` block in `.dw/config.yml`, the box holds the setup task below, which the person can edit or replace. When it has one, or Foundry cannot tell, the box is empty. Nothing starts until the person presses **Start** |
| FS9 | Who writes the config | The session, in a pull request the person merges. The daemon still commits nothing to a person's repo. A config needs the repo's real test command, and the session can find it and run it, where a fixed default could only guess |
| FS10 | A project added some other way | It can be added with no config, as today. When its factory is on and idle because the default branch has no `factory` block, its line under **Status** in Settings → Factory has the button **Create the config**, which opens New task with the setup task for that project |
| FS11 | The new task form | A new task form is being designed. This spec needs only that the form takes a project and a starting task, as the one on `main` does, so either form works and this does not wait for the new one |

## The setup task

The box reads, with the login and the default branch filled in:

> Set this repo up for Foundry's factory. Find out how its dependencies are installed and how its tests run. Then add a `factory` block to `.dw/config.yml`, starting from what `"$FOUNDRY_BIN" factory init --login <login> --base <branch> --gate '<test command>'` prints, with the install commands under `provision`. Keep anything the file already holds. Run the install and test commands to check they pass, and run `"$FOUNDRY_BIN" factory check`. If you cannot find a test command, ask me. Open a pull request with the change and do not merge it.

The config this gives takes instructions only from that login and opens pull requests without merging them (`autonomy: pr`).

`FOUNDRY_BIN` is in the environment of every Claude Code session a person starts. It is the full path of `foundryd` on the machine the session runs on, through `<home>/current` when Foundry is installed there, so it still works after an update. The text has the name and not a path, because the task can start on another machine than the one that wrote it.

## Wire and API

- `Project` gains an optional `login`. It follows the rule for a new wire field in `AGENTS.md`, and a machine on an older build ignores it and uses its own git login, as today. `POST /api/projects` takes it, and answers 422 when it is not a valid GitHub login or the repo is not `https://github.com/<owner>/<repo>`.
- `POST /api/projects/{id}/download` downloads the project on the machine serving the page, and answers when it is done: 200 when the clone is there, at once if it already was, and 502 with the reason in `error` when the download failed. Two calls at once share one download. A caller that goes away does not stop it, and a later call can try again after a failure.
- `POST /api/machines/{id}/github/repos` takes one `login` and a `page`, which starts at 1. It answers `repos`, each with its owner, name, default branch, whether it is private and when it was last pushed, and `next`, the next page or `null` after the last. It holds only repos the login can push to and that are not archived, last pushed first, at most 100 to a page. A page whose repos are all left out still gives its `next`. The first page shows as soon as it arrives. A list that fails is a 502 whose `error` says whether GitHub could not be reached, refused the login's token, or rate limited it.
- `POST /api/machines/{id}/github/repo-config` takes a `login` and a repo's `owner` and `name`, and answers a `state`: `present` when `.dw/config.yml` on the default branch has a `factory` key, even one that does not load; `absent` when there is no file or no `factory` key; `empty` when the repo has no commits; `unknown` for everything else. A GitHub error is `unknown`, never `absent`. `present` and `absent` also give `default_branch`, and only `absent` gives `setup_task`, the text under The setup task.
- A Claude Code session a person starts has `FOUNDRY_BIN` in its environment, as The setup task says.

The two `github` routes run on the machine that holds the token. A login that machine does not hold is a 422, and the letter case of a login does not matter. The token is in no answer, log line or error of any of these routes.

## What can go wrong

| Case | What the person sees |
|---|---|
| An organisation has not approved GitHub CLI, so its repos are missing | Under the list: `Missing a repo? Its organisation may need to approve GitHub CLI.` |
| The repo has no commits | The pick is refused: `<repo> has no commits yet. Push one, then pick it again.` |
| The download fails | The reason under the repo step, with **Try again**. The project stays |
| The token stops working later | The start is refused with a reason that names the login and **Sign in with GitHub** |
| The Claude CLI is missing | The sign-in installs it first, as now. That run can miss the 30 seconds |

## Out

- Turning the factory on from the first-run screen. It needs the config merged and the `factory-build` skill installed first.
- Installing `factory-build` for the person.
- Codex, Antigravity and Grok on the first-run screen. They stay in Settings → AI accounts.
- Showing how many ready issues a repo has.

## Tests

- Web unit tests: each step's done and open states, the order, the dropdown's search and keys, the address fallback, and the box filled for `absent` and empty for `present` and `unknown`.
- Daemon unit tests: which credential a download and a session get, for a project with a login, without one, and with the factory on; no token in an answer or an error.
- One browser test walks all four steps on the fresh-start app with the fake agent and the fake `gh`.
- By hand, before the status becomes `built`: the timed walk in Goal, on a clean macOS account and with a private repo. The J1 runbook's C2 to C4 change to match.

## Cut

Each is one issue, and each waits for the ones it names.

1. The daemon lists a login's repos and says whether a repo has a factory config.
2. A project can carry a GitHub login, and its manual sessions download and push with it (FS7). Adding one starts the download (FS6).
3. The first-run screen has the four steps and the repo dropdown, and fills in the setup task. Waits for 1 and 2. Updates `docs/guide/getting-started.md`, the feature map and the J1 runbook.
4. **Create the config** on an idle project in Settings → Factory. Waits for 3.

## Changes to other documents

[onboarding-personas.md](onboarding-personas.md) keeps "A web step that writes `.dw/config.yml` into a person's repo" under Out, since the session writes it in a pull request. Its C3 and C4 then describe this screen.
