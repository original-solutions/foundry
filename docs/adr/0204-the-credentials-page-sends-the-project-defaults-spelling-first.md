# 204. The Credentials page sends the project default's spelling first

Status: accepted, 2027-01-01. Superseded in part by [205](0205-a-github-token-is-found-whatever-letter-case-its-login-is-written-in.md): a machine no longer looks a token up by its exact spelling only, so a machine that holds one spelling needs no steps to add the other. How it stores a token, and the page's order, stand.

## Context

GitHub logins ignore letter case, but a machine stores and looks up a token by its exact spelling. Projects that follow the project default look for that default's spelling, and a machine's own default login is looked up in its own. One account can therefore need two spellings on one machine.

The daemon's `held_name` stores a login under a spelling the machine already holds in another case, unless the login is held exactly or is the machine's own default. So once a machine holds only its own default's spelling, a save of the project default's spelling lands under the one it holds and still answers with success. Issue #2824 allows no daemon change, so the page works within that rule.

## Decision

- For each machine the page sends, in this order: the project default's spelling, when the account is the project default; the machine's own default's spelling, when that is the same account; then every other spelling of the account the machine holds. When the machine's own default is another account and it holds the login in some case, that case is used in place of the one listed.
- A spelling the machine already holds is always sent, so no old token stays behind.
- A spelling the machine does not hold is held back when an earlier one it does not hold was refused or had no answer. Sending the machine's own default's spelling then would leave the project default's impossible to add. The row does not read as done until the machine reports the spelling held back or the token is sent again.
- What a machine holds is read when its turn comes, not when the button is clicked.
- Nothing is sent until the project default has been read, because without it the page cannot tell that a machine needs two spellings.

## Consequences

A machine that already holds only its own default's spelling cannot get the project default's from this page. `docs/guide/settings.md` has the steps that add it. A daemon that stores the exact spelling asked for would remove the need to hold one back.

## Code

- `web/src/githubAccounts.ts`: `spellings`, `copies`, `heldBack`, `settle`, `afterReport`
- `web/src/SettingsCredentials.tsx`: `TokenForm`
- `crates/foundryd/src/secrets.rs`: `held_name`
