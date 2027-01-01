# 214. A host token is picked by the project's URL

Status: accepted, 2027-01-02

## Context

A project's repo can be on any git host, but Foundry only ever gave git a token for `github.com`. A private repo on GitLab, Bitbucket or a company's own server was cloned only on machines where a person had set git up by hand. The maintainer decided on 2027-01-01 that the credentials Foundry stores serve the features it already has, and cloning and fetching are the ones that can use these.

A GitHub project names its login ([ADR 0210](0210-a-project-names-the-github-login-it-was-picked-under.md)). A project on another host has no such field, so something else has to say which stored token is the right one.

## Decision

- A machine stores a token under `gitlab:<login>`, `bitbucket:<account>` or `service:<hostname>`. The project's repo URL picks between them, and no setting names one.
- The rule covers an `https://` URL with no port and no password in it, on a host that is not `github.com`, in a project whose factory is off. Every other project is fetched as before.
- On `gitlab.com` and `bitbucket.org`, a user name in the URL picks the account of that name, compared without regard to letter case. With no user name, or one the machine does not hold, the first account in name order is used. Another host has one token, `service:<hostname>`.
- A blank stored token counts as not held.
- A secret store that cannot be read is an error. It is not treated as holding no token, because that would fetch with other credentials without saying so. The check of a repo being added says the stored tokens could not be read, not that git has no login.
- A token git fails with is not followed by a second try with the machine's own credentials. The error carries git's message and then `Foundry used the stored token <name>.` The task box then says to replace or clear that token, not to log git in.
- The token travels as a GitHub login's does: through an askpass script, in one child's environment, on the fetch path that reads no config a session can write. The script for these hosts is a second file, `git-askpass-service`, and answers only the two prompts of the host the call is for, matched whole. The script for `github.com` is unchanged and still answers for no other host.
- Git is given the URL without its user name and with its host in lower case, so its prompts are the ones the script matches.

## Consequences

- A machine that holds two GitLab accounts can pick the wrong one for a URL with no user name. The error names the token used, and a user name in the project's repo URL picks the other.
- A person whose stored token expired sees that on the next fetch, where a fallback would have hidden it on machines that also have their own credentials and failed only on the others. Clearing the token gives the machine's own credentials back.
- A host on a port, an SSH URL and a URL that carries a password keep using the machine's own credentials.
- A fetch with a stored token reads neither the user's git config nor the system's, so a private certificate authority or a proxy set there has no effect on it. `GIT_SSL_CAINFO` and `HTTPS_PROXY` in the daemon's environment do.
- The token reaches no session, setup command or other terminal. A `git push` there still uses the machine's own credentials.

## Code

- `crates/foundryd/src/secrets/service_tokens.rs`: `HostRemote`, `HostToken`
- `crates/foundryd/src/git_auth.rs`: `SERVICE_SCRIPT`, `for_host`
- `crates/foundryd/src/workspaces/access.rs`: `Explains`, `used_stored_token`
