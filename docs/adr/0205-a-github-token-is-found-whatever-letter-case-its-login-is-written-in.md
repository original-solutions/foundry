# 205. A GitHub token is found whatever letter case its login is written in

Status: accepted, 2027-01-01

## Context

GitHub treats `fm_bot` and `FM_BOT` as one account. A machine stored a token under one spelling and looked it up by exact spelling, so a project that named `fm_bot` found no token on a machine that held only `FM_BOT`. The Credentials page could not always add the missing spelling, because `held_name` puts a save under the spelling already held and answers with success.

## Decision

- **The exact spelling comes first.** `github_token` reads the login as it was asked for. A machine that holds two spellings gives each its own token, as before, and a login held exactly is found without listing the names.
- **Then the same login in any letter case.** When the exact spelling is not held, the token is that of the first held login, in the sorted order of `github_logins`, that is equal ignoring ASCII case. A GitHub login is ASCII, so no other folding is needed.
- **A store that cannot list its names gives the exact spelling only.** Any other failure to list is returned as an error, so a store that could not be read is not taken for a missing token.
- **Placement agrees with the lookup.** A machine takes a run, a gate or a review for a login it holds in any letter case, and is kept for a stronger project's claim on the same rule. Both ask `lists_login`. The narrowest machine is chosen by how many accounts it holds, so one account in two spellings counts once. When every login is in one case the machine picked is the one picked before.
- **What is stored does not change.** `held_name`, `store_value` and `store_confirmed` keep their rules, and no held name is renamed or removed.

This replaces the statement in [ADR 135](0135-github-sign-in-is-ghs-own-in-a-folder-of-its-own.md) that a run looks a token up by its exact login, and the one in [ADR 204](0204-the-credentials-page-sends-the-project-defaults-spelling-first.md) that a machine looks up a token by its exact spelling.

## Consequences

A machine that holds an account in one spelling takes the runs of every project that names that account, and works for them. The page may still store a token under two spellings. While both are held each keeps its own token, so replacing one leaves the other as it was. The page still shows `No token` for a machine whose own default's spelling is not held, although a run there finds the token.

## Code

- `crates/foundryd/src/secrets.rs`: `github_token`, `github_logins`, `held_name`, `store_value`, `store_confirmed`, `lists_login`
- `crates/foundryd/src/factory/placing.rs`: `not_held`, `Kept`, `narrowest`
