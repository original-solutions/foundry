---
name: release
description: Ship a foundryd release by hand (version bump, v* tag, signed GitHub Release that every machine downloads and holds ready until it is picked in the UI). Arguments - patch (default), minor, major, X.Y.Z, --yes, --dry-run.
disable-model-invocation: true
---

# foundryd release

A release is a pushed `vX.Y.Z` tag. `.github/workflows/release.yml` verifies the tag and its base commit's green `check.yml` run on `main`, builds four archives (`foundryd-<arch>-<os>.tar.gz`) with no cache restored or written, verifies both binaries (`foundryd`, `foundry-holder`), target architecture, embedded web UI, and SHA-256 digests, signs each with the repository secret `RELEASE_SIGNING_KEY` in the one job that runs in the `release` Environment (which only `v*.*.*` tags may use), attaches SLSA build provenance attestations, and creates an immutable GitHub Release with generated notes. Every daemon checks for a higher tag every 10 minutes, downloads and verifies it, and holds it ready. It installs on a machine only when someone picks it in the UI (`docs/install.md`, "Updates"). A bad tag is fixed only by a higher one, released before anyone installs the bad one.

The workflow publishes nothing unless the tag is strict semver `vX.Y.Z` matching `Cargo.toml` and `Cargo.lock`, sits on `main` (or is a version-only child of a green `main` commit), and has no existing release. Those checks run from the tagged commit's own copy of `release.yml`, and any workflow pushed to the repository can read `RELEASE_SIGNING_KEY`, so they stop a mistaken tag, not someone with push access (`docs/install.md`, "Updates"). The updater does not read the attestations: they are for a person verifying an archive by hand. With GitHub Immutable Releases enabled, once published a tag and its assets are permanently locked: a failed run before publish is either run again on the same tag (step 5) or, when the fix is a code change, replaced by the next patch.

**What gets tagged.** The base is the newest commit on `main`'s first-parent line whose `check.yml` push run is green: CI's verdict is the gate, and nothing runs locally. The tag points at a release commit on top of that base, which changes only the version in `Cargo.toml` and `Cargo.lock` (every test reads it through `env!("CARGO_PKG_VERSION")`). Only the tag is pushed, so the release never waits for CI on a commit the factory just merged, never races `main`, and starts no `check.yml` run of its own while it builds. The same version bump lands on `main` once the release is published (step 6). The next version always comes from the highest `v*` tag, never from `main`'s `Cargo.toml`.

All the git work happens in a throwaway worktree, so the primary checkout's branch and state do not matter. Each block below runs as its own shell call: write the values earlier steps printed (`<base>`, `<wt>`, `<id>`, `X.Y.Z`) into the commands literally.

The clock is the session, from the command to the report. Run `date +%s` first and keep the number for the report.

## Arguments

| Token | Meaning |
|---|---|
| `patch` / `minor` / `major` | The bump from the highest `v*` tag. `patch` when none is given; take minor or major only when the user names it |
| `X.Y.Z` or `vX.Y.Z` | That exact version. It must sort above the highest tag (`sort -V`), or stop |
| `--yes` | The user's yes for step 2, given up front. "Release now" and "ship it" count the same |
| `--dry-run` | Steps 1–3 only, then remove the worktree: nothing is committed to a branch or pushed |

## 1. Pick the base

```bash
git fetch -q origin main --tags --force &
fetch_pid=$!
shipped_file=$(mktemp); runs_file=$(mktemp); prs_file=$(mktemp)
trap 'rm -f "$shipped_file" "$runs_file" "$prs_file"' EXIT
gh release view -R original-solutions/foundry --json tagName --jq .tagName > "$shipped_file" &
shipped_pid=$!
gh run list -R original-solutions/foundry --workflow check.yml --branch main --event push \
  --limit 200 --json headSha,conclusion --jq 'unique_by(.headSha) | .[] | select(.conclusion=="success") | .headSha' > "$runs_file" &
runs_pid=$!
gh pr list -R original-solutions/foundry --state open --json number,title > "$prs_file" &
prs_pid=$!
for pid in "$fetch_pid" "$shipped_pid" "$runs_pid" "$prs_pid"; do wait "$pid" || exit 1; done
top=$(git tag -l 'v*' --sort=-v:refname | head -1)
shipped=$(cat "$shipped_file")
base=$(git rev-list --first-parent -n 100 origin/main | grep -Fx -m1 -f "$runs_file")
echo "top=$top shipped=$shipped base=${base:-NONE}"
cat "$prs_file"
```

The four lookups run at the same time, and the loop waits for each one by its own pid: `wait` with several pids returns only the last one's status, so a failed `git fetch` would go on with stale tags and a stale `origin/main`. Stop when the block exits early, or when `top`, `shipped` or `base` is empty, and say which. `gh run list` returns the newest run first and `unique_by` keeps one run per commit; a commit pushed to `main` twice is rare, and its runs are listed for the user in step 2 if they disagree. Then:

```bash
git log -1 --format='%h %s' <base>
git log --oneline --first-parent --invert-grep --grep='^chore(release): ' <shipped>..<base>   # what ships
git log --oneline --first-parent <base>..origin/main                                          # left for the next release
```

Done when you hold the highest tag, the last published release, the base, what ships, what is left out, and the open PRs.

- Nothing listed as shipping: nothing new since the last release. Say so and stop.
- A commit left out that the user needs (a fix the release exists for): wait for its run (`gh run watch`), then pick the base again. If a commit's pending `check.yml` run on `main` was replaced by a newer push, wait for the newest run on `main` to finish — the commit ships through the next green commit after it. That wait is part of the release.
- `top` differs from `shipped`: a tag was pushed and never published (step 5's code-change case). The new version still goes above `top`.

## 2. Plan and confirm

Tell the user, in one short block: `top` → new version (say whether the bump was the default or theirs), the base, the commits it ships, the commits it leaves out, any open PR they may want in first, and that every machine holds it ready within about 10 minutes and installs it when someone picks it in the UI. Wait for their yes, unless it came with the request.

## 3. Make the release commit

```bash
wt=$(mktemp -d)/release
git worktree add -q --detach "$wt" <base> && cd "$wt" || exit 1
perl -pi -e 's/^version = "[^"]*"/version = "X.Y.Z"/ if /^\[workspace\.package\]/ ... /^\[/' Cargo.toml
cargo update --workspace --offline || cargo update --workspace
git diff --numstat
cargo metadata --format-version 1 --locked --offline | jq -r '.packages[] | select(.name=="foundryd") | .version'
echo "wt=$wt"
```

The perl range must stay `...`: with `..` the `[workspace.package]` header also matches `/^\[/`, the range closes on that line, and the version is never rewritten.

Check before committing. `git diff --numstat` lists exactly `1 1 Cargo.toml` and `4 4 Cargo.lock` (one version line per workspace crate), and `cargo metadata` (which resolves the lock, so `--locked` proves it is current) prints `X.Y.Z`. Anything else, including an unchanged `Cargo.toml` because perl matched nothing, or a `cargo update` without `--offline` that changed more than those four lines: remove the worktree (`git worktree remove --force <wt>`) and stop. On `--dry-run`, remove it here and report.

```bash
git -C <wt> commit -qam "chore(release): vX.Y.Z" && git -C <wt> rev-parse HEAD
```

The commit carries the change only, with no trailers.

## 4. Tag and push the tag

```bash
git -C <wt> tag vX.Y.Z HEAD && git push origin refs/tags/vX.Y.Z
```

Push the tag yourself. The workflow creates the release, and one made first in the GitHub UI makes the run fail. A refused push means someone else holds `vX.Y.Z`: delete the local tag (`git tag -d vX.Y.Z`), remove the worktree, and stop. A local tag left behind would become the next release's `top`.

## 5. Watch it publish

The run for this tag, not the newest release run (a tag push takes a few seconds to register a run):

```bash
for i in $(seq 60); do
  id=$(gh run list -R original-solutions/foundry --workflow release.yml --branch vX.Y.Z --limit 1 --json databaseId --jq '.[0].databaseId // empty')
  [ -n "$id" ] && break; sleep 2
done; echo "run: ${id:-NONE}"
```

No run after 2 minutes: stop and report that the tag is pushed and no run started. Never tag again. Otherwise:

```bash
gh run watch <id> -R original-solutions/foundry --exit-status \
  && gh release view vX.Y.Z -R original-solutions/foundry --json isDraft,assets --jq '{isDraft, assets: [.assets[].name]}'
```

A tool timeout on `gh run watch` is not a red run: watch the same id again. Done when the run is green, `isDraft` is `false`, and the release lists 8 assets: an archive and its `.sig` for each of `aarch64-macos`, `x86_64-macos`, `aarch64-linux`, `x86_64-linux`. Before it publishes, the run has verified `main` ancestry and a green `check.yml` run on the base commit, verified `foundryd --version`, `foundry-holder --version`, binary architecture and embedded web UI on every target runner, checked SHA-256 digests and Ed25519 signatures against `RELEASE_KEY`, and attached SLSA build provenance attestations.

A red run: show the failing step's log (`gh run view <id> -R original-solutions/foundry --log-failed`) and tell the user which case it is. Rerun only on their yes.

- **Failed before `Publish`** with a cause outside the code (a runner, a network fetch): nothing was released. Rerun the same tag: `gh run rerun <id> -R original-solutions/foundry --failed`.
- **Failed in `Publish`:** read the release first (`gh release view vX.Y.Z -R original-solutions/foundry --json isDraft`). No release: rerun as above. `isDraft` is `true`: delete that draft (`gh release delete vX.Y.Z -R original-solutions/foundry --yes`, never `--cleanup-tag`), then rerun. `isDraft` is `false`: the release is public; leave it and check its 8 assets. This is what the comment above `Publish` in `release.yml` says.
- **Needs a code change** (a build or a check that fails on the tagged commit): the tag stays and nothing was published. Skip step 6, remove the worktree, fix it on `main`, and release the next patch.

A machine that later shows the tag refused or rolled back: `docs/install.md`, "Updates", says how to read `update.json` and the log.

## 6. Bump `main`

Only after a green publish. `main` takes changes only through a pull request with green checks, so the bump is one:

```bash
cd <wt> && git fetch -q origin main && git checkout -q --detach origin/main || exit 1
now=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
if [ "$(printf '%s\n' "$now" X.Y.Z | sort -V | tail -1)" = "$now" ]; then echo "main already at $now"; exit 0; fi
perl -pi -e 's/^version = "[^"]*"/version = "X.Y.Z"/ if /^\[workspace\.package\]/ ... /^\[/' Cargo.toml
cargo update --workspace --offline || cargo update --workspace
git diff --numstat
git commit -qam "chore(release): vX.Y.Z" && git push -q origin HEAD:refs/heads/release-bump-vX.Y.Z || exit 1
git rev-parse HEAD
gh pr create -R original-solutions/foundry --base main --head release-bump-vX.Y.Z --title "chore(release): vX.Y.Z" --body "$(printf '%s\n' 'Sets the workspace version on main to the published release.' '' '## Testing' '`git diff` shows only the version in Cargo.toml and Cargo.lock. The checks are green.' '' '## Risk: 0/5' '' '## How to revert' 'Revert this commit. The published release is not affected.')"
```

`main` already at `X.Y.Z` or higher is done; nothing is written. The same `git diff --numstat` check as step 3 applies before the commit. The branch commit carries no `[skip ci]`: with it the required checks never report and the pull request cannot merge.

Give the user the report now, with the pull request as `main`'s line: the release is out and does not wait for the bump. Then run this in the background and say how it ended:

```bash
gh pr checks <pr> -R original-solutions/foundry --watch --fail-fast >/dev/null &&
gh pr merge <pr> -R original-solutions/foundry --squash --match-head-commit <bump sha> --subject "chore(release): vX.Y.Z [skip ci]" --body ""
```

`[skip ci]` on the merge commit spares `main` a second run of checks the pull request just passed. Step 1 skips commits without a green `check.yml` run, so the next release still picks the latest green code commit. A failed check or a refused merge stops here: report that `vX.Y.Z` is published and `main` was not bumped. That is bookkeeping, not a failed release: the next release takes its version from the highest tag and bumps `main` then. Close a bump pull request that a newer release has overtaken.

Then remove the worktree and its temporary parent:

```bash
git worktree remove --force <wt> && rmdir "$(dirname <wt>)"
```

## Report

From the run's jobs, take the seconds for each stage:

```bash
gh run view <id> -R original-solutions/foundry --json createdAt,jobs --jq '.createdAt as $c | (.jobs | map(select(.name|startswith("build")))) as $b | (.jobs[] | select(.name=="publish")) as $p |
  "builds done +\([$b[].completedAt|fromdate]|max - ($c|fromdate))s, publish queued \(($p.startedAt|fromdate) - ([$b[].completedAt|fromdate]|max))s, published +\(($p.completedAt|fromdate) - ($c|fromdate))s"'
```

```
Released vX.Y.Z in <session seconds>s (target 354s: 80% under the old 29.5 min)
  stages:  <the line above>
  base:    <short sha> on main, check.yml green (<n> newer main commits not in it)
  release: https://github.com/original-solutions/foundry/releases/tag/vX.Y.Z (8 assets)
  main:    bump in #<pr>, merges when its checks pass   (or: already at <version>; or: not bumped, the next release bumps it)
  machines: hold it ready within 10 minutes; install from Settings → Machines
```

A run that was rerun measures from its first attempt, so its stages include the time before the rerun: say so in the report.
