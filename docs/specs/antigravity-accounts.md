# Antigravity accounts

Product: Foundry. A change to [antigravity.md](antigravity.md) AG1 to AG6 and AG9. A machine can hold any number of Antigravity accounts beside the login it has now, and a session runs on the one its start names.

Status: approved by Tom on 2027-01-01, by merging [#2888](https://github.com/original-solutions/foundry/pull/2888). Drafted by Claude on 2027-01-01 for [#2887](https://github.com/original-solutions/foundry/issues/2887). The council read it in three rounds the same day: no seat blocks it, and the edits of its last round are in. The runs M2, M3, M4 and M6 were made after that, and their results are in. See [docs/specs/README.md](README.md) for build status.

## Why

Foundry runs `agy` only on the sign-in of the machine's own user. A person with a work and a personal Google account has to log out and in again to change. Claude, Codex and Grok have no such limit. Tom decided on 2027-01-01 that Antigravity must not have one either.

AG1 chose one account because `agy` has no setting for a folder per account, and because two accounts at once were never tested. The first has a way round, given here. The second is still not tested, so the feature stays closed until it is ([Opening it](#opening-it)).

## Goal

Done when, on a machine with its own login and two added accounts, over at least two Google accounts:

- a session on each runs at the same time, and a resume of each runs in the folder it started in;
- Git, SSH and `gh` work in a session on an added account as they do in one on the machine's own login;
- nothing about the machine's own login has changed, in Foundry or outside it.

## Out

- Starting on another account because one hit its limit. Foundry never does that, and nothing here changes it.
- Builds and schedules, as in [antigravity.md](antigravity.md). Council seats stay on the machine's own login.
- At limit and Failed for a Google account. `agy` shows its own message in the terminal.
- A Gemini API key as an account.

## What is known

Run on 2027-01-01 with `agy` 1.6.7, unless it says otherwise. "The files" are those of AN3.

| Fact | From |
|---|---|
| A new `HOME` starts signed out, and can be signed in by itself | [antigravity-contract.md](../antigravity-contract.md), row 13, macOS and Linux |
| Two `HOME` folders ran at once, on one Google account | Row 14, macOS |
| `agy --help` has no flag for an account or for its folder | macOS |
| On a Mac, a sign-in in an empty `HOME` could not save to the keychain. It gave up after 5 seconds and kept the sign-in in `.gemini/antigravity-cli/antigravity-oauth-token-unified`, mode 0600 | One sign-in |
| In such a `HOME`, `git` loses the person's settings and `gh` its login. `GH_CONFIG_DIR` does not bring that login back | macOS, without `agy` |
| With the files, `zsh -c`, `zsh -lc`, `bash -c` and `bash -lc` get the person's `HOME` back. `sh -c` does not | macOS and Ubuntu 26.04, without `agy` |
| **`agy` ran a command with `zsh -c`, and passed the files' variables on.** The command saw the person's `HOME`, and `git config --global` and `gh auth status` worked | macOS, one real turn with `-p`, where `SHELL` is `/bin/zsh` |
| `agy` ran hooks with `sh -c`. They saw the account's `HOME`, and `transcriptPath` was a whole path in the account's folder, for `SessionStart` and for `Stop` | The same turn |
| `agy login --status` took 0.5 seconds and `agy models` 2.8 in such a `HOME` | macOS |
| **Not known:** whether two different Google accounts stay signed in at once | Nobody had a second account |
| In sessions started as AG5 starts one, `agy` ran commands with `zsh -c` on macOS and with `bash -c` on Linux, whatever `SHELL` said. The files put `HOME` back in both, also when they print text. Hooks and the status line command ran with `sh -c` and kept the account's `HOME`. The last message was on the transcript's last line, and a resume found its conversation | macOS and Ubuntu 26.04, [antigravity-contract.md](../antigravity-contract.md#what-the-runs-of-2027-01-01-found) |
| On a Mac, `agy login --status` in an added `HOME` ends with 1 when `SSH_CONNECTION` is set, though its sign-in is there | The same runs |
| On Linux, a new `HOME` under AN6 did not find a sign-in that was in a keyring. A sign-in and a sign-out there did not change the keyring | The same runs, with a temporary keyring and not a desktop's own |
| **Not known:** whether `agy` takes its shell from the user's login shell, which was zsh on the Mac and bash on Linux | Not run with another login shell |

## Decisions

| # | Question | Decision |
|---|---|---|
| AN1 | The machine's own login | It stays as AG1 to AG5 have it, and gets no record. A start that names no account, and a resume of a session whose record names none, run on it, in the person's own `HOME`. So every session from before, every council seat and every older machine works as now. The web calls it `Machine login`. It cannot be disabled or removed in Foundry. AG4's `signed_in` and models go on describing it alone, so an added account never makes a machine fit for a seat |
| AN2 | An added account | It belongs to one machine, as a Grok account does ([grok.md](grok.md), GK1). It is an `AccountRecord` with `provider: antigravity`, `kind: subscription` and the identity `antigravity/<local id>`. The person types the label, by AP8's rules, and it is kept in `email`. A label is used once on a machine, and `Machine login` is refused as a label. No shared setting names such an account, so there is no order, Disable or default, and the account order, Disable, Enable, the defaults and the key route go on refusing `antigravity` |
| AN3 | Its folder, and the tools a session runs | The folder is `$FOUNDRY_HOME/accounts/<local id>`, mode 0700, and it is the `HOME` of `agy`. A command that `agy` runs through zsh or bash must see the person's own `HOME`. AN4 and AN5 have the exceptions. Foundry sets `FOUNDRY_USER_HOME` to that `HOME`, `ZDOTDIR` to a directory of its own with a `.zshenv`, and `BASH_ENV` to a file of its own. Each of the two files puts `HOME` back, puts back or clears both variables, and then reads what the shell would have read. They run once, so a shell inside a shell is an ordinary one. Foundry copies and links nothing of the person's. Linking `Library` would bring the keychain back, and with it one sign-in for every account |
| AN4 | What does not follow into an account | `agy`'s settings, skills, plugins, MCP servers and `GEMINI.md` in the person's `~/.gemini`. Also, what `agy` does by itself and not through zsh or bash sees the account's `HOME`: its own file tools given a path with `~`, its MCP servers, and a command it runs with `sh`, or with a shell that is neither zsh nor bash, which could happen when the user's login shell is another, such as fish. New Session says: "This account has its own Antigravity settings and skills." The guide says the rest |
| AN5 | Foundry's own hooks and status line command | They must not depend on `HOME` or on AN3's files. Foundry cannot choose the shell that `agy` runs them with, nor take AN3's variables away before that shell starts. `agy` ran both with `sh` on macOS and on Linux, and `sh` reads neither file. AG9's reporter takes a whole path only. A path that starts with `~` counts as no last message |
| AN6 | Keeping sign-ins apart | Every `agy` that Foundry runs for an added account, which is the sign-in, the status, a start and a resume, gets that account's `HOME` and must not reach a shared store. On Linux it gets `SSH_CONNECTION=1` always, in place of AG3's two tries, and neither `DBUS_SESSION_BUS_ADDRESS` nor `XDG_RUNTIME_DIR`, since a program without the first can look for the bus under the second. M6 held with these. AN3's files put both back for commands. On a Mac it gets no `SSH_CONNECTION`, since with it `agy` does not find the account's sign-in. No variable hides the keychain there. A sign-in in a new `HOME` could not write there, and whether `agy` can read the machine's own sign-in from there is for M1 and M5. `agy_env` stays as it is for the machine's own login |
| AN7 | Status | Ready needs two things: `agy login --status` ends with 0, and the folder's `.gemini/antigravity-cli` holds the sign-in file, whose name starts with `antigravity-oauth-token`. Foundry looks only at whether the file is there and not empty, and never opens it, as GK3 has it for Grok. So a shared sign-in that `agy` finds from a folder with no file is Signed out. **The file does not prove which sign-in `agy` used when there is one** (Risks). Exit code 1, or no file, is Signed out. Any other answer changes nothing. It is read at a start, a resume, the end of a sign-in and every five minutes |
| AN8 | Signing in | AG2's terminal with AN6's environment, after the person has typed a label. Google's installer, when it is needed, runs first and with the person's own `HOME`. A new label, a label the machine has, a removed label and a cancel follow GK2. A new account is added only when the person has ended the terminal with `/exit` and AN7 then says Ready. Closing the dialog of a new account is a cancel, also when its sign-in file is there, because `agy` can write that file before Google's first-run questions are answered. A cancel deletes a folder only when it has no account yet. On a Mac the dialog says: "Antigravity can pause for a few seconds after you sign in." |
| AN9 | A start | New Session lists `Machine login` and the added accounts of the picked machine, and picks `Machine login`, or the first added account by label when the machine's own login is signed out. The start that the web sends names an added account, or nothing for `Machine login`. Once the person has picked, no refresh changes the pick. The daemon tries no other account. It refuses with "\<label> is signed out on \<machine>." or "No Antigravity account on \<machine>." |
| AN10 | A resume | It runs in the folder of the session it continues, whatever the request says, and is refused when that account is removed or Signed out. Adding the label again brings a removed account and its sessions back. **Foundry cannot tell that the person signed in to another Google account in the same folder**, since it does not read the email (AG3). Then the resume runs on that one, as with Codex and with AG1. The guide says so |
| AN11 | The models | The ones the machine reports for its own login, with free text. An added account on another plan can have others. What `agy` does with a model that the account's plan does not have is not known |
| AN12 | Remove | As GK10: the account's own machine marks the record removed, and the folder stays |
| AN13 | Older machines, and a closed build | A machine reports that it takes added accounts, in its entry in `MachineHeld.agents`, only when it is at least at `ANTIGRAVITY_ACCOUNTS_SINCE` and its build is open. The web offers them only there. Any request that names an added account or a label, and any resume of a session on an added account, sent to a machine that does not take them, is refused, and is never run on the machine's own login instead. A machine below the constant: "\<machine> runs an older Foundry, which has one Antigravity login. Update it first." One whose build is closed: "Antigravity accounts are not open in this Foundry yet." An added account's record is not sent to a machine below the constant |

## Google's terms

Read again on 2027-01-01 at [antigravity.google/terms](https://antigravity.google/terms). They forbid using Antigravity's credentials outside its official runtime, changing or bypassing that runtime, and "sharing, pooling, or reselling individual entitlements across multiple users". They permit running the unmodified `agy` through its supported interfaces. They do not mention one person with several accounts, and they do not name a separate `HOME`. So this use is Foundry's reading and not Google's word.

Here `agy` is unmodified, each account is the person's own, and Foundry never changes account by itself. The Add account dialog says: "Use accounts that are your own. Foundry does not switch accounts when one reaches its limit."

## The screens

- **Settings → AI accounts** draws one row for each Antigravity account, as [settings-design.md](settings-design.md) has it: `Machine login` with a cell for each machine, and a row for each added account with a cell on its own machine and a dash on the others. `Add account` offers Antigravity. The rows have no handle to drag.
- **Account access** has each added account in the Antigravity card, with `Sign in` or `Sign in again`, and `Remove`, as a Grok account has there.

## Opening it

`ANTIGRAVITY_ACCOUNTS_OPEN` is `false` until these pass on macOS and on Linux. While it is `false` the daemon makes no such record, refuses a labelled sign-in and a start that names an account, and the web shows nothing new. The contract tests set it for themselves. The results go in [antigravity-contract.md](../antigravity-contract.md).

| # | What must hold | Needs | If it does not |
|---|---|---|---|
| M1 | With a sign-in in the person's `HOME` and in two folders, over two Google accounts, each `agy login --status` names its own account before, during and after a turn on each at the same time, and after a resume of each. On Linux this is run without a keyring and with one that holds the machine's own sign-in, and then each folder differs from the keyring's account at least once | Two Google accounts, run so that each pair of places differs once | Closed |
| M2 | A command that `agy` runs in a session sees the person's `HOME`, where `SHELL` is zsh and where it is bash. Hooks, the status line command and the last message work, also when the person's startup files print text. **Held on macOS and on Linux, 2027-01-01** | One | This spec is changed before anything is built |
| M3 | In that session `git config --global`, a push over HTTPS and over SSH, and `gh auth status` do what they do in a session on the machine's own login. **Held on macOS. Held on Linux for all but SSH: that worker has no SSH access to GitHub outside `agy` either. Compared with a shell outside `agy`, and pushed with `--dry-run`** | One | As M2 |
| M4 | A resume in an added account's folder finds its conversation, and its hooks work. **Held on both** | One | As M2 |
| M5 | Signing in to, and out of, an account in a folder changes no other sign-in, in the daemon's real environment, and on Linux also with a keyring. First write down how to sign the person's own login in again, since a failure can end it | Two | Closed |
| M6 | On Linux, with a desktop keyring that holds the person's sign-in and the daemon's real environment: `agy login --status` itself ends with 1 in a new folder under AN6, not only AN7's status. A sign-in there leaves its file where AN7 looks for it, and the run writes down the place and the name. After a sign-out there, the person's own login still answers 0. **Held with a temporary keyring, in a shell and not under the daemon. The file is `.gemini/antigravity-cli/antigravity-oauth-token-unified`, as on a Mac** | One | Closed on every machine, and this spec is changed first. A file in another place or with another name changes AN7 |

Nothing here shows which account Google charged for a turn. The status is the nearest sign there is.

## Tests

- **Unit:** the environment of each `agy` that Foundry runs, for an added account and for the machine's own login, which is the same as before. AN3's files under zsh and bash, login and not, with the person's own startup files and their own `ZDOTDIR` and `BASH_ENV`, and with a shell inside a shell. AN7, with the file missing, empty and there. A label that is taken, and `Machine login`. Each refusal in AN9, AN10 and AN13. A closed build.
- **Fake agent:** an Antigravity mode that keeps its sign-in under `$HOME/.gemini`, and runs commands through the person's shell and hooks through `sh`.
- **Fleet:** the machine's own login and two added accounts, a session on each at the same time, and a resume of each in its own folder.
- **Contract:** M1 to M6, `#[ignore]`, run by hand as `AGENTS.md` says. They never print an email: each compares a digest.

## Risks

| Risk | What limits it |
|---|---|
| A new `agy` stops passing AN3's variables on, or uses another shell | No session runs on a wrong Google account. `gh` and a push over HTTPS fail where the person can see it, but `git` can commit under a guessed name. The contract tests find it |
| A new `agy` names its sign-in file differently | AN7 says Signed out, and no session starts |
| A new `agy` reads a shared store, such as the Mac's keychain, while an account's old file is still there | **Foundry does not see this.** The account stays Ready and its sessions run on another Google account. M1, M5 and M6 find it when they are run again on a new version, and the contract page names the version they passed on |
| The sign-in of an added account is in a file, also on a Mac | It is 0600 in a 0700 folder. An agent that runs as the same user can read it, as it can read Codex's and Grok's. So a session on one account can read the sign-in of another. On a Mac that is new for Antigravity, whose one login is in the keychain today |
| A person takes a second account for a way past a limit | No automatic switch, and the words in the dialog |

## What merging this accepts

1. The reading of Google's terms above.
2. A separate `HOME` with AN3's files is a way round a setting that `agy` does not have. Google does not document it, and an update can break it.
3. An added account belongs to one machine. The same Google account on two machines is two rows, as for Grok.
4. After an update of `agy`, a session could run on another of the person's Google accounts without Foundry noticing (Risks).

## Cut

1. **The runs M2, M3, M4 and M6**, by hand. Made on 2027-01-01 ([#2891](https://github.com/original-solutions/foundry/issues/2891)). They changed AN5 and AN6 in detail and no decision, so 2 and 3 can be filed.
2. **The machine:** records, sign-in, status, start, resume, Remove and the wire, closed.
3. **The web:** the rows, Add account and New Session, closed. Built beside 2 from the same wire, and after [#2886](https://github.com/original-solutions/foundry/issues/2886).
4. **The runs M1 and M5, and opening it.** After 2 and 3, and when Tom has a second Google account. M1 and M5 are run by hand as soon as there is one, since a no ends the work. All six run again on the built code, with `agy` started by the daemon as it is installed, before it opens.
