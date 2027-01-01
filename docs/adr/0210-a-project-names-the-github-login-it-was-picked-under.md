# 210. A project names the GitHub login it was picked under

Status: accepted, 2027-01-01.

## Context

A stored GitHub token was used only while a project's factory was on. A new person who signed in to GitHub and picked a private repo had the download fail, because git ran with the machine's own credentials and it had none ([first-session.md](../specs/first-session.md), FS6 and FS7).

The fleet has a default GitHub login. Using it for every project with its factory off would need no new field. It would also change the credential of every project that exists today: one that clones over a person's own `gh` or ssh setup would start to fetch and push as another account, with nobody having asked.

## Decision

- `Project` has an optional `login`, set by the add that picks the repo. It is never filled in from the default GitHub login, so a project that exists today keeps its credentials.
- A project whose factory is on uses its factory logins. Otherwise a project with a `login` whose token this machine holds uses that token for every fetch. Otherwise git runs as it did before, with the same arguments and environment. A secret store that cannot be read is an error, not a missing token.
- A token GitHub refuses fails the fetch. A second try with the machine's own credentials would hide that the sign-in no longer works.
- An absent `login` never means that one was cleared, because a build from before the field sends every project without one. A copy of a project with the same id and repo and no `login` leaves the known one in place, whatever its version. A changed repo drops the login. Of two different logins, the newest version's wins.
- An add that names a login is refused while the acting coordinator is older than `PROJECT_LOGIN_SINCE`.
- A Claude Code session a person starts or resumes gets the token in its environment, as a factory build does. Unlike a factory build, it keeps the person's git configuration, and nothing in that configuration refuses the start. For github.com only, the person's credential helpers are set aside, the username is fixed and `useHttpPath` is off, or git would ask the helpers before the token, or ask for the token under a URL the askpass does not answer. The commits carry the person's name and email, and the login's where the person has none.
- The login is never made the committer of the merges Foundry makes of the base branch for a project whose factory is off.
- `POST /api/projects/{id}/download` runs the download apart from the request, so a caller that goes away does not stop it. It holds the same lock as a workspace create, so a create waits for it and finds the clone there.

## Consequences

- A person whose git rewrites `https://github.com/` to ssh with `insteadOf` still pushes over ssh, as their own account. A `.netrc` entry for github.com and an `http.extraHeader` that signs in to it also still apply, because git then never asks for a password. `gh` uses the login's token in every case.
- On a machine that does not hold the login's token, a session and a fetch use the machine's own credentials, and nothing says so.
- Shells, setup commands, scheduled sessions and sessions of other agents keep the credentials they had.
- The login of a project cannot be changed in Settings yet. Removing the project and adding it again does it.

## Code

- `crates/foundry-proto/src/settings.rs`: `Project`
- `crates/foundry-proto/src/messages.rs`: `PROJECT_LOGIN_SINCE`
- `crates/foundryd/src/workspaces/access.rs`: `Credential`, `Access`, `manual_login`
- `crates/foundryd/src/workspaces/download.rs`: `download`, `begin`
- `crates/foundryd/src/sessions/project_login.rs`: `login_env`, `env`
- `crates/foundryd/src/git_auth.rs`: `session_env`
