---
name: release
description: Ship a foundryd release by hand (version bump, v* tag, signed GitHub Release that every machine downloads and holds ready until it is picked in the UI). Arguments - patch (default), minor, major, X.Y.Z, --dry-run.
disable-model-invocation: true
---

# foundryd release

A release is a pushed `vX.Y.Z` tag. `.github/workflows/release.yml` builds four archives (`foundryd-<arch>-<os>.tar.gz`), signs each with `RELEASE_SIGNING_KEY`, checks each one as the updater will, and creates the GitHub Release with generated notes. Every daemon checks for a higher tag every 10 minutes, downloads and verifies it, and holds it ready. It installs on a machine only when someone picks it in the UI (`docs/install.md`, "Updates"). A bad tag is fixed only by a higher one, released before anyone installs the bad one.

The workflow publishes nothing unless the tag is exactly `v` + the `version` in the root `Cargo.toml` `[workspace.package]`. It refuses a tag that already has a release, so each tag publishes once. A pushed tag is never moved or deleted: a failed run is either run again on the same tag (step 5) or, when the fix is a code change, replaced by the next patch.

The gate is CI. `check.yml` on the commit being released runs everything the factory gate runs and more (macOS, the browser test, the release-cfg tests), so the release reads its verdict and runs nothing locally. The release commit changes only version strings, which every test reads through `env!("CARGO_PKG_VERSION")`.

## Arguments

| Token | Meaning |
|---|---|
| `patch` / `minor` / `major` | The bump. `patch` when none is given; take minor or major only when the user names it |
| `X.Y.Z` or `vX.Y.Z` | That exact version, higher than the latest tag |
| `--dry-run` | Steps 1–3 only, then `git checkout -- Cargo.toml Cargo.lock`: nothing is committed, tagged or pushed |

## 1. Preflight

Run from the primary checkout (`git worktree list`, first line):

```sh
git switch main && git pull --ff-only && git fetch origin --tags
git status --porcelain --untracked-files=no      # must print nothing
sed -n '/^\[workspace.package\]/,/^\[/p' Cargo.toml | grep '^version'
git tag -l 'v*' --sort=-v:refname | head -1
git log --oneline "$(git describe --tags --abbrev=0)"..HEAD
gh pr list -R original-solutions/foundry --state open --json number,title
gh run list -R original-solutions/foundry --workflow check.yml --event push --commit "$(git rev-parse HEAD)" \
  --json databaseId,status,conclusion --jq '.[0]'
```

Done when you are on `main`, level with `origin/main`, the tracked tree is clean, `check.yml` on `HEAD` is `completed` with `success`, and you hold the current version, the latest tag, the commits since it, and the open PRs.

- A tracked change in the tree stops the release: name the files to the user and wait.
- `check.yml` queued or running, or no run yet for a commit pushed in the last minute: `gh run watch <databaseId> -R original-solutions/foundry --exit-status` (read the run list again first when there was none), then `git pull --ff-only`. When that moved `HEAD`, run this step again for the new `HEAD`.
- `check.yml` red or cancelled, or still no run a minute after the push: stop, show `gh run view <databaseId> -R original-solutions/foundry --log-failed` when there is one, and wait. The release ships only a commit CI passed.
- No commits since the latest tag: nothing to release; say so and stop.

## 2. Plan and confirm

Tell the user, in one short block: current version → new version (say whether the bump was the default or theirs), the tag, the commits it ships, any open PR they may want in first, and that every machine holds it ready within about 10 minutes and installs it when someone picks it in the UI. Wait for their yes. "Release now", "ship it" or `--yes` given with the request counts as a yes.

## 3. Bump

```sh
perl -pi -e 's/^version = ".*"/version = "X.Y.Z"/ if /^\[workspace\.package\]/ ... /^\[/' Cargo.toml
cargo update --workspace --offline
git diff --stat
cargo metadata --no-deps --format-version 1 --locked | jq -r '.packages[] | select(.name=="foundryd") | .version'
```

Done when the diff touches only `Cargo.toml` (one line) and `Cargo.lock` (the workspace crates' versions), and `cargo metadata` prints `X.Y.Z`. Anything else in the diff: put the tree back (`git checkout -- Cargo.toml Cargo.lock`) and stop.

## 4. Commit, tag, push

```sh
git commit -am "chore(release): vX.Y.Z"
git tag vX.Y.Z
git push --atomic origin main vX.Y.Z
```

`--atomic` pushes both refs or neither, so a refused `main` (origin moved since step 1) never leaves a tag that ships a commit `main` lacks. On that refusal, delete the local tag (`git tag -d vX.Y.Z`), drop the release commit (`git reset --hard HEAD~1`; step 1 left the tree clean, so it holds only the bump), and start again at step 1. The commit carries the change only, with no trailers. Push the tag yourself. The workflow creates the release, and one made first in the GitHub UI makes the run fail.

## 5. Watch it publish

The run for this tag, not the newest release run (a tag push takes a few seconds to register a run):

```sh
for i in $(seq 24); do
  id=$(gh run list -R original-solutions/foundry --workflow release.yml --branch vX.Y.Z --limit 1 --json databaseId --jq '.[0].databaseId // empty')
  [ -n "$id" ] && break; sleep 5
done; echo "run: ${id:-none after 2 minutes}"
gh run watch "$id" -R original-solutions/foundry --exit-status
gh release view vX.Y.Z -R original-solutions/foundry --json assets --jq '[.assets[].name]'
```

Done when the run is green and the release lists 8 assets: an archive and its `.sig` for each of `aarch64-macos`, `x86_64-macos`, `aarch64-linux`, `x86_64-linux`. Before it publishes, the run has verified every signature against `RELEASE_KEY`, that every archive holds exactly `foundryd` and `foundry-holder`, and that every target's `foundryd --version` prints `X.Y.Z` on its own runner: the reasons a daemon refuses a tag.

A red run: show the failing step's log (`gh run view "$id" -R original-solutions/foundry --log-failed`) and tell the user which case it is. Rerun only on their yes.

- **Failed before `Publish`** with a cause outside the code (a runner, a network fetch): nothing was released. Rerun the same tag: `gh run rerun "$id" -R original-solutions/foundry --failed`.
- **Failed in `Publish`:** it can leave a draft release for the tag, and the rerun then fails on it. Delete the draft (`gh release delete vX.Y.Z -R original-solutions/foundry --yes`, never `--cleanup-tag`), then rerun as above. This is what the comment above `Publish` in `release.yml` says.
- **Needs a code change** (a build or a check that fails on the tagged commit): the tag stays. Fix it on `main` and release the next patch.

A machine that later shows the tag refused or rolled back: `docs/install.md`, "Updates", says how to read `update.json` and the log.

## Report

```
Released vX.Y.Z
  commit:  <short sha> on main (check.yml green on its parent <short sha>)
  release: https://github.com/original-solutions/foundry/releases/tag/vX.Y.Z (8 assets)
  machines: hold it ready within 10 minutes; install from Settings → Machines
```
