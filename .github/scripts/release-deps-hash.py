#!/usr/bin/env python3
"""Compute a cache key for third-party release build dependencies.

Excludes workspace crate version strings in Cargo.toml and Cargo.lock so a
version-only release bump reuses the warm main-branch dependency cache.
"""

import hashlib
from pathlib import Path


def strip_workspace_version(cargo_toml: str) -> str:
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


def third_party_lock_blocks(cargo_lock: str) -> list[str]:
    blocks = cargo_lock.split("[[package]]\n")[1:]
    return sorted(block for block in blocks if "\nsource = " in block)


def main() -> None:
    root = Path(".")
    digest = hashlib.sha256()

    digest.update(b"rust-toolchain.toml\0")
    digest.update((root / "rust-toolchain.toml").read_bytes())
    digest.update(b"\0")

    digest.update(b"Cargo.toml\0")
    digest.update(strip_workspace_version((root / "Cargo.toml").read_text()).encode())
    digest.update(b"\0")

    for rel in (
        "crates/foundryd/Cargo.toml",
        "crates/foundry-holder/Cargo.toml",
        "crates/foundry-proto/Cargo.toml",
    ):
        digest.update(rel.encode())
        digest.update(b"\0")
        digest.update((root / rel).read_bytes())
        digest.update(b"\0")

    digest.update(b"Cargo.lock\0")
    for block in third_party_lock_blocks((root / "Cargo.lock").read_text()):
        digest.update(block.encode())
        digest.update(b"\0")

    print(digest.hexdigest()[:32])


if __name__ == "__main__":
    main()
