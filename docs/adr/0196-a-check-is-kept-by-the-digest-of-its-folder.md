# 196. A check is kept by the digest of its folder

Status: accepted, 2026-12-31

## Context

A check is a program from someone else that a machine runs on a pull request (PL2 and PL7 of `docs/specs/plugins.md`). A person adds it from a folder, and a project later names it by its digest. So the digest has to stand for everything that decides what the program does, and what a machine reports has to be what the person agreed to.

## Decision

The digest is the SHA-256 of the folder's entries in the byte order of their paths: each one's kind and path, a file's mode and contents, a folder's mode, and a link's target. A link's own mode is left out, since the systems a check is copied between do not agree on it. Every path and target is written after its length, so bytes cannot move from one entry to the next unseen. Owners, times and the top folder's own name and mode are left out, so a copy elsewhere has the same digest. A folder's set-group and sticky bits are left out too, since the file system sets them on a copy.

A link is kept as a link. One whose target is outside the folder is refused, directly or through another link, and so is a pipe, a socket or a device.

`add` holds one lock, copies into a passing folder, and works out the copy's digest again. It renames the copy into place only when that digest and the package are the ones the person was shown. A passing folder's name is not a check's name, so an interrupted add is never listed, and the next add or remove clears it. One that cannot be deleted is named in a warning and stops nothing, since it is never listed. `remove` moves a check's folder aside before it deletes it, and fails with the folder's path when files are left behind.

A kept copy is trusted only while its digest still matches its folder's name. The daemon looks at every entry each time it writes the machine's record, and reads the files again only when an entry's stamp moved or is too recent to rely on.

A read that fails is not an answer. When the kept checks cannot be listed, or a kept check names a secret and the machine's secret names cannot be read, the record keeps the checks it last listed, and the rest of it is written as usual, since placement acts on the rest. Whether the machine can run them is worked out afresh each time, since that comes from its sandbox and not from the read that failed. The daemon warns once. A machine whose last record lists no checks, or that has no record yet, says that its checks cannot be read, in `checks_unable`, and not that it keeps none. A check's folder that cannot be read hides that check only: the daemon warns once, `list` says why, and `remove` can still remove it.

A check's secret is stored under `plugin:<name>:<SECRET>` in the machine's secret store, so it is hidden from logs as every other secret is. The secret store owns what a check and its secrets may be named, since it is the lower module and refuses a wrong name itself. Removing a check removes its secrets first, so a remove that is cut short can be run again.

## Consequences

Changing a kept copy by hand stops the machine reporting it, with one warning in the log. Adding the same folder again puts it right.

Secrets belong to the check's name and not to one digest, so a new version finds them set.

A file whose bytes change while its stamp stays the same is not noticed until the daemon restarts. What runs a check has to work out the digest itself before it starts one.

## Code

- `crates/foundryd/src/checks/package.rs`: `Package`
- `crates/foundryd/src/checks/folder.rs`: `digest`, `copy`, `leaves`
- `crates/foundryd/src/checks/kept.rs`: `kept`, `add`, `remove`, `verified`, `Passing`
- `crates/foundryd/src/checks/watch.rs`: `CheckWatch`, `NOT_READ`
- `crates/foundryd/src/secrets.rs`: `plugin_secret`
