# 200. An issue is named by a key that can carry a prefix

Status: accepted, 2026-12-31

## Context

A tracker names its tickets `ISS-123` (`docs/specs/plugins.md`, "Keys"). Run ids, branches, workspace names, records and routes held an issue as a number, and run files, open pull requests and older machines already hold what was written that way.

## Decision

- An issue is an `IssueKey`: a number, with an optional prefix `[A-Z][A-Z0-9]{0,9}`. It reads only what it would write, so one issue has one spelling. A run id, a branch and a workspace name hold the key as it is written, and one with no prefix is unchanged.
- In JSON a key with no prefix stays a number, and one with a prefix is a string. A build from before reads the first as today and refuses a record with the second, so it never takes `ISS-123` for issue 123. The string `"123"` is refused.
- Keys compare whole. `#1`, `ISS-1` and `ABC-1` of one repo are three issues. They sort with GitHub's numbers first, then by prefix, then by number.
- The traits for issues, `IssueHost` and `Commenting`, take a key. GitHub's own implementation turns it into a number in one place and refuses a prefixed one before it calls GitHub, so `ISS-123` never reaches GitHub's issue 123. A pull request stays a number everywhere.
- A person sees `#123` or `ISS-123`. Only a key with no prefix has a GitHub link.
- `ISSUE_KEYS_SINCE` says a build reads a prefixed key. Nothing writes one yet. The change that lets a tracker be connected asks every machine for that constant first. Until then the Director's list of actions, which a model writes, keeps no action that names a prefixed key: it is recorded as refused, without the key.

## Code

- `crates/foundry-proto/src/factory/issue_key.rs`: `IssueKey`
- `crates/foundry-proto/src/factory.rs`: `RunId::from_str`
- `crates/foundry-proto/src/messages.rs`: `ISSUE_KEYS_SINCE`
- `crates/foundryd/src/factory/director_thread/acts.rs`: `prefixed`
- `crates/foundryd/src/factory/github/mod.rs`: `gh_number`
- `crates/foundryd/src/factory/mod.rs`: `issue_url`
- `web/src/factory.ts`: `issueShown`
- `web/src/factory.ts`: `byIssue`
