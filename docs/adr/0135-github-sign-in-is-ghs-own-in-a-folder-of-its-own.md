# 135. GitHub sign-in is gh's own, in a folder that holds its token for as long as it runs

Status: accepted, 2026-12-22. Superseded in part by [205](0205-a-github-token-is-found-whatever-letter-case-its-login-is-written-in.md): a run no longer looks a token up by its exact login only. The rest stands.

## Context

A machine needs a GitHub token for each login it acts as, and until now a person made one by hand and pasted it. A browser sign-in needs an OAuth app. Foundry has none, and registering one would give every install a client ID to keep. `gh` already has one, and the token of a `gh` login covers what a run needs. But `gh auth login` is written for a person at their own shell: it stores the login in their keychain, refuses to run while `GH_TOKEN` or `GITHUB_TOKEN` is set, offers to change their global git configuration, and by default asks for a credential that expires.

## Decision

- **`gh` signs in, in a folder made for that one sign-in.** `GH_CONFIG_DIR` names a `0700` folder under the daemon's home and `--insecure-storage` keeps the credential in it, so the person's own `gh` login and keychain are not touched. The folder is removed when the terminal ends, however it ends, and at daemon start any a crash left is removed.
- **`GH_PROMPT_DISABLED` is set.** With it, `gh` does not offer to write a credential helper into the global git configuration. It prints the one-time code and the link and waits, which is all the terminal is for.
- **`GH_DEBUG` and `DEBUG` are cleared, with `GH_TOKEN` and `GITHUB_TOKEN`.** `gh` prints whole API answers when either is set, and one of those answers is the token.
- **The login is the one GitHub confirms, not the one in the file.** `GET /user` with the new token gives the spelling the token is stored under. A run looks a token up by its exact login, so where the machine already holds the login in another case, that entry gets the new token as well: a project naming either spelling finds it, and no old token stays behind. The secret store cannot remove a login, so both spellings are listed. GitHub's spelling is written first, and only that write decides whether the sign-in stands. When another spelling cannot be refreshed after it, the sign-in is still a success, because the token is kept under the login it names, and a warning in the log names the spelling that kept its old token. A pasted token still goes to one entry, the spelling already held, so where two are held each is replaced by its own paste. The guide says so.
- **An expiring credential is refused, not stored.** Foundry does not refresh one, so it would work for hours and then fail in a run. `--no-expiring` is passed only when the installed `gh` lists it, and it is only a preference, so the file is checked too.
- **What cannot be read is `unchecked`, not `no_push`.** GitHub answers 404 for a private repo the account cannot see, as it does for one that is gone. Only a repo that answers `permissions.push: false` is said to refuse a push. Neither undoes the sign-in.
- **Closing the dialog cancels.** A cancel route closes the terminal, so a sign-in nobody is watching does not hold its folder until the 15-minute limit, and a login approved after the dialog closed is not stored. The repos are checked before the token is stored, and storing starts under the lock a cancel takes, so a cancel either stops the token being stored or is answered 409. The 409 says the token is being stored or has been, because the store may still be running, and may yet fail. A terminal that could not be closed is answered 500, and cancelling again tries to close it again. A page that is closed or reloaded sends no cancel, and that sign-in ends at the limit.

## Code

- `crates/foundryd/src/github_sign_in.rs`: `SignIns`, `sweep`, `sign_in_argv`, `credential`
- `crates/foundryd/src/secrets.rs`: `store_confirmed`
- `crates/foundryd/src/sign_in_terminal.rs`: `watch`, `Cancelled`
- `crates/foundryd/src/private_folder.rs`: `make_own`
- `crates/foundryd/src/api/github_sign_in.rs`: `router`
- `web/src/SignInWithGithub.tsx`: `SignInWithGithub`
