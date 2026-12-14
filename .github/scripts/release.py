#!/usr/bin/env python3
"""Checks the release workflows run: .github/workflows/release.yml and release-cache.yml.

sources-key    Print the cache key part for the third-party crate archives Cargo.lock names.
               Workspace packages are left out, so a version-only release commit keeps the key.
verify-crates  Check every crate archive in a cargo registry cache directory that Cargo.lock
               names against its Cargo.lock checksum. Cargo checks an archive when it downloads
               it, never when it finds one already in the directory.
verify-tag     Check that the checked-out tag may be released.
"""

import argparse
import hashlib
import os
import re
import subprocess
import sys
from pathlib import Path

SEMVER_TAG = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
RELEASE_KEY_LINE = re.compile(r'^const RELEASE_KEY_HEX: &str = "([0-9a-f]{64})";$', re.M)
UPDATE_RS = "crates/foundryd/src/update.rs"


def fail(message: str) -> None:
    sys.exit(f"::error::{message}")


def git(*args: str) -> str:
    return subprocess.check_output(["git", *args], text=True)


def without_workspace_version(cargo_toml: str) -> str:
    out = []
    section = ""
    for line in cargo_toml.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            section = stripped
        if section == "[workspace.package]" and stripped.startswith('version = "'):
            continue
        out.append(line)
    return "\n".join(out)


def workspace_version(cargo_toml: str) -> str:
    section = ""
    for line in cargo_toml.splitlines():
        stripped = line.strip()
        if stripped.startswith("[") and stripped.endswith("]"):
            section = stripped
        elif section == "[workspace.package]" and stripped.startswith('version = "'):
            return stripped.split('"')[1]
    return ""


def lock_packages(cargo_lock: str) -> tuple[list[str], dict[str, tuple[str, str]]]:
    """Third-party blocks, sorted, and each workspace package's (version, rest of its block)."""
    third_party = []
    workspace = {}
    for block in cargo_lock.split("[[package]]\n")[1:]:
        if "\nsource = " in block:
            third_party.append(block)
            continue
        name = version = ""
        rest = []
        for line in block.splitlines():
            if line.startswith('version = "'):
                version = line.split('"')[1]
                continue
            if line.startswith('name = "'):
                name = line.split('"')[1]
            rest.append(line)
        workspace[name] = (version, "\n".join(rest))
    return sorted(third_party), workspace


def crate_checksums(cargo_lock: str) -> dict[str, str]:
    checksums = {}
    for block in lock_packages(cargo_lock)[0]:
        fields = dict(
            (line.split(" = ")[0], line.split('"')[1])
            for line in block.splitlines()
            if line.startswith(("name = ", "version = ", "checksum = "))
        )
        if "checksum" in fields:
            checksums[f"{fields['name']}-{fields['version']}.crate"] = fields["checksum"]
    return checksums


def sources_key(_: argparse.Namespace) -> None:
    digest = hashlib.sha256()
    for block in lock_packages(Path("Cargo.lock").read_text())[0]:
        digest.update(block.encode())
        digest.update(b"\0")
    print(digest.hexdigest()[:32])


def verify_crates(args: argparse.Namespace) -> None:
    checksums = crate_checksums(Path("Cargo.lock").read_text())
    checked = 0
    for folder, dirs, files in os.walk(args.dir):
        for name in dirs + files:
            path = os.path.join(folder, name)
            if os.path.islink(path):
                fail(f"{path} is a symlink: delete this cache and run again")
        for name in files:
            if name not in checksums:
                continue
            path = os.path.join(folder, name)
            actual = hashlib.sha256(Path(path).read_bytes()).hexdigest()
            if actual != checksums[name]:
                fail(
                    f"{path} has sha256 {actual}, and Cargo.lock says {checksums[name]}: "
                    "delete this cache and run again"
                )
            checked += 1
    print(f"Verified {checked} crate archive(s) in {args.dir} against Cargo.lock.")


def verify_tag(args: argparse.Namespace) -> None:
    tag, repo = args.tag, args.repo
    if not SEMVER_TAG.fullmatch(tag):
        fail(f"tag '{tag}' is not strict semver vX.Y.Z")
    expected = tag[1:]

    cargo_toml = Path("Cargo.toml").read_text()
    version = workspace_version(cargo_toml)
    if version != expected:
        fail(f"tag {tag} does not match Cargo.toml version '{version}'")

    third_party, workspace = lock_packages(Path("Cargo.lock").read_text())
    for name, (locked, _) in sorted(workspace.items()):
        if locked != expected:
            fail(f"Cargo.lock package {name} has version '{locked}', expected '{expected}'")

    if subprocess.run(["gh", "release", "view", tag, "--repo", repo], capture_output=True).returncode == 0:
        fail(f"a GitHub Release already exists for tag {tag}")

    head = git("rev-parse", "HEAD").strip()
    if subprocess.run(["git", "merge-base", "--is-ancestor", head, "origin/main"]).returncode == 0:
        base = head
    else:
        parents = git("rev-list", "--parents", "-n", "1", "HEAD").split()[1:]
        if len(parents) != 1:
            fail(f"tagged commit {head} is not on main and is not a single-parent child of main")
        base = parents[0]
        if subprocess.run(["git", "merge-base", "--is-ancestor", base, "origin/main"]).returncode != 0:
            fail(f"tagged commit parent {base} is not an ancestor of origin/main")

        changed = sorted(git("diff", "--name-only", f"{base}..HEAD").split())
        if changed != ["Cargo.lock", "Cargo.toml"]:
            fail(f"tagged commit off main changed files other than Cargo.toml and Cargo.lock: {changed}")
        if without_workspace_version(git("show", f"{base}:Cargo.toml")) != without_workspace_version(cargo_toml):
            fail("Cargo.toml diff changes more than [workspace.package].version")

        base_third_party, base_workspace = lock_packages(git("show", f"{base}:Cargo.lock"))
        if base_third_party != third_party:
            fail("Cargo.lock diff modifies third-party dependencies")
        if sorted(base_workspace) != sorted(workspace):
            fail(f"Cargo.lock diff changes the workspace packages: {sorted(workspace)}")
        for name in workspace:
            if base_workspace[name][1] != workspace[name][1]:
                fail(f"Cargo.lock workspace package {name} changed more than version")

    main_key = RELEASE_KEY_LINE.findall(git("show", f"origin/main:{UPDATE_RS}"))
    tag_key = RELEASE_KEY_LINE.findall(Path(UPDATE_RS).read_text())
    if len(tag_key) != 1 or tag_key != main_key:
        fail("RELEASE_KEY_HEX on tag does not match origin/main")

    runs = (
        f"repos/{repo}/actions/workflows/check.yml/runs"
        f"?branch=main&event=push&head_sha={base}&status=completed&per_page=20"
    )
    count = '[.workflow_runs[] | select(.conclusion == "success")] | length'
    green = subprocess.run(["gh", "api", runs, "--jq", count], capture_output=True, text=True)
    if green.returncode != 0 or not green.stdout.strip().isdigit() or int(green.stdout) < 1:
        fail(f"base commit {base} on main has no green check.yml push run")
    print(f"Verified tag {tag} on base {base} ({green.stdout.strip()} green check.yml push run(s) on main).")


def main() -> None:
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("sources-key").set_defaults(run=sources_key)
    crates = commands.add_parser("verify-crates")
    crates.add_argument("dir")
    crates.set_defaults(run=verify_crates)
    tag = commands.add_parser("verify-tag")
    tag.add_argument("--tag", required=True)
    tag.add_argument("--repo", required=True)
    tag.set_defaults(run=verify_tag)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
