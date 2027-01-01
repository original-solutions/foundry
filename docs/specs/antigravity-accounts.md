# Antigravity accounts

Product: Foundry. A change to [antigravity.md](antigravity.md) AG1 to AG3 and AG5. A machine can hold any number of Antigravity accounts, and a session runs on the one its start chose.

Status: draft, waiting for Tom's approval. Drafted by Claude on 2027-01-01 for [#2887](https://github.com/original-solutions/foundry/issues/2887). Not read by the council. Merging its pull request approves it. See [docs/specs/README.md](README.md) for build status.

## Why

Foundry runs `agy` only on the sign-in of the machine's own user. A person with a work and a personal Google account has to log out and in again to change, and a resumed session can land on the other account. Claude, Codex and Grok have no such limit. Tom decided on 2027-01-01 that Antigravity must not have one either.

AG1 chose one account because `agy` has no setting for a folder per account, and because two accounts at once were never tested. The first has a way round, given here. The second is still not tested, so the feature stays closed until it is ([Opening it](#opening-it)).

## Goal

Done when, on a machine with two Google accounts added:

- a session on each runs at the same time, and a resume of each stays on its own account;
- Git, SSH and `gh` work in both sessions as they do in the person's own terminal;
- the sign-in the machine had before still works, in Foundry and outside it.

## Out

- Starting on another account because one hit its limit. Foundry never does that (A6), and nothing here changes it.
- Council seats, builds and schedules. They stay as [antigravity.md](antigravity.md) has them.
- At limit and Failed for a Google account. `agy` shows its own message in the terminal.
- A Gemini API key as an account.

## What is known

| Fact | From |
|---|---|
| Each `HOME` has its own sign-in | [antigravity-contract.md](../antigravity-contract.md), row 13, macOS and Linux |
| Two `HOME` folders ran at once, on one account | Row 14, macOS |
| `agy` keeps its sign-in, settings and history under `$HOME/.gemini`, and `agy` 1.6.7 has no flag that moves it | `agy --help` and a sign-in in an empty `HOME`, macOS, 2027-01-01 |
| On a Mac, a sign-in in an empty `HOME` cannot save to the keychain. It gives up after 5 seconds and keeps the sign-in in a file in that `HOME`, mode 0600 | The same sign-in |
| In another `HOME`, `git` loses the person's settings and `gh` loses its login. `GH_CONFIG_DIR` does not bring the login back on a Mac | Run on macOS, 2027-01-01 |
| With AN3's files, a command run by `zsh -c`, `zsh -lc`, `bash -c` or `bash -lc` gets the person's `HOME` back, and `git` and `gh` work. One run by `sh -c` does not | The same |
| **Not known:** whether two different Google accounts stay signed in at once | Nobody had a second account |
| **Not known:** whether AN3's files work on Linux | The worker did not answer, so the check was not run there |
| **Not known:** which shell `agy` runs commands with, and whether it passes its environment on to it | Not tried, since it spends a model call |

## Decisions

| # | Question | Decision |
|---|---|---|
| AN1 | What an account is | An `AccountRecord` with `provider: antigravity` and `kind: subscription`, as for Codex (AP8). The person types a label, and the identity is `google/<label>`. One label on several machines is one account in the list, with a sign-in on each. Foundry still never keeps the email, which `agy` prints (AG3) |
| AN2 | Where it lives | `$FOUNDRY_HOME/accounts/<local id>`, mode 0700. It is the `HOME` of `agy`, and of nothing else if AN3 holds. Foundry never opens the sign-in file in it |
| AN3 | The tools a session runs | They get the person's own `HOME`. Foundry starts `agy` with `HOME` set to the account's folder, `FOUNDRY_USER_HOME` set to the person's, and `ZDOTDIR` and `BASH_ENV` naming two small files of Foundry's that put `HOME` back and then read what the shell would have read. So Git, `gh`, SSH and package caches behave as in the person's own terminal. No file of the person's is copied or linked. Linking the person's `Library` into the folder would bring back the keychain too, and with it one sign-in shared by every account |
| AN4 | What does not follow into an account | `agy`'s own settings, skills, MCP servers and `GEMINI.md` under `~/.gemini`, as A17 has it for Claude. An MCP server that `agy` starts without a shell also sees the account's `HOME`. Settings says the first in the Antigravity section, and the guide says both |
| AN5 | The sign-in a machine already has | It is listed as `Machine login`, with `default_login` set, and runs in the person's own `HOME` with none of AN3, as today. It is made when `agy login --status` in that `HOME` says 0. Nothing is moved, and nobody has to sign in again. Remove takes it off the list and never signs it out |
| AN6 | Sessions from before | A session with no account on its record resumes on `Machine login`, which is where it ran |
| AN7 | Which account a start uses | A6, as for Codex: the one the person picked, else the first enabled account in the order that was added on the machine. When that one is signed out the start is refused, and no other account is tried. A new account goes to the end of the order, so adding one changes no start |
| AN8 | A resume | It uses the account of the session it continues (A11), and is refused when that account is gone. This replaces AG1's last rule |
| AN9 | Signing in | The terminal of AG2, in the account's folder, after the person has typed a label. When `agy` is missing, Google's installer runs first and gets the person's own `HOME`. The person answers Google's first-run questions once for each account on each machine. The dialog says that on a Mac the sign-in pauses for about 5 seconds. On Linux `agy_env` decides about `SSH_CONNECTION` for each folder by itself (AG3) |
| AN10 | Status | `agy login --status` for each folder, by exit code only, in the rounds AG3 names |
| AN11 | Order, Disable, Enable, Remove | As for Codex. Remove keeps the folder (A14). The refusals "Antigravity uses the Google account signed in on each machine." go |
| AN12 | The models | Read for each account, since a plan decides them. New Session shows the chosen account's |
| AN13 | Older machines | The record and the order come under `ANTIGRAVITY_ACCOUNTS_SINCE`. A start that names an account is not sent to a machine below it: "\<machine> runs an older Foundry, which has one Antigravity login. Update it first." Such a machine goes on using its own login |

## Google's terms

[antigravity.md](antigravity.md), "Google's terms", stands. They forbid sharing one entitlement between people, and getting around a rate limit. Here each account is the person's own, `agy` is unmodified, and Foundry never changes account by itself. The Add account dialog says: "Use accounts that are your own. Foundry does not switch accounts when one reaches its limit." Whether the terms were changed since 2026-12-22 was not checked for this draft.

## The screens

- **Settings → AI accounts** has one row for each Antigravity account, as `accounts-light` and `accounts-dark` in [settings-design/](settings-design/) draw it, and `Add account` offers Antigravity. `Switch login` is not built: no login has to be switched.
- **New Session** shows the account for Antigravity as it does for Codex.

## Opening it

`ANTIGRAVITY_ACCOUNTS_OPEN` is `false` until these pass, by hand, on macOS and on Linux. While it is `false`, everything works as today and the web shows nothing new. The results go in [antigravity-contract.md](../antigravity-contract.md).

| # | Question | Needs | If the answer is no |
|---|---|---|---|
| M1 | With two different Google accounts signed in, one in the person's `HOME` and one in a folder, does each `agy login --status` still name its own account after a turn on each, at the same time? | Two accounts, two model calls | The feature stays closed |
| M2 | Does a command that `agy` runs see the person's `HOME`, with AN3? | One account, one model call | Try a `SHELL` that names a program of Foundry's which puts `HOME` back. If that fails too, the feature stays closed and this spec is changed |
| M3 | Do `git push` over SSH and over HTTPS, and `gh auth status`, work in a session on an account's folder? | As M2, in the same turn | As M2 |
| M4 | Does a resume in an account's folder find its conversation? | One account, two model calls | The feature stays closed |
| M5 | Does signing in to a second account leave the first signed in? | Two accounts | The feature stays closed |

M2, M3 and M4 need only one account, so they run before anything is built. M1 and M5 need a second account, which Tom does not have yet.

## Tests

- **Unit:** the environment of a start, for an account and for `Machine login`. AN3's files under zsh and bash, login and not, with and without the person's own startup files, and when a shell starts another shell. The start rule with two accounts, with the first signed out, disabled and never added. A record from before the change. An older machine, and a closed build.
- **Fake agent:** an Antigravity mode that keeps its sign-in under `$HOME/.gemini` and runs a command through a shell.
- **Fleet:** two accounts, a session on each at the same time, and a resume of each on its own account.
- **Contract:** M1 to M5, `#[ignore]`, run by hand as `AGENTS.md` says. They never print an email: each compares a digest.

## Risks

| Risk | What limits it |
|---|---|
| On a Mac the sign-in of an added account is in a file and not in the keychain | The file is 0600 in a 0700 folder. An agent that runs as the same user can read it, as it can read the same file on Linux today |
| A tool that is not run through zsh or bash sees the account's `HOME` and finds no login or settings | M2 and M3 test the common case. The guide names the rest |
| A new `agy` keeps something outside `.gemini`, or shares a sign-in between folders | The contract tests are run again when a status looks wrong, and the page records the version |
| The person thinks that a second account is a way past a limit | AN7, and the words in the dialog |

## Cut

Filed after approval.

1. **The runs M2 to M4**, by hand, on a Mac and on Linux. They can change AN3, so nothing is built before them.
2. **The machine.** Records, sign-in, status, start, resume and the wire, closed (AN1 to AN13). After 1.
3. **The web.** The rows, Add account and New Session, closed. Built against the same wire, beside 2, and after the AI accounts page is rebuilt ([#2886](https://github.com/original-solutions/foundry/issues/2886)).
4. **The runs M1 and M5, and opening it.** After 2 and 3, and when Tom has a second Google account.
