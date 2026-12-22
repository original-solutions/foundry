# 137. A folder in removing/ is settled under the workspace's lock and deleted under a new name

Status: accepted, 2026-12-22

## Context

An archive moved a worktree to `removing/<workspace id>` and started deleting it before the record said archived. The deletion ran on after the archive let go of the workspace's lifecycle lock, under a name that Resume and a second archive of the same workspace use too. Only a start tried a failed deletion again, and a deletion that failed on a folder of mode `555`, as Go writes its module cache, failed the same way at every start (#2109). `docs/specs/machine-storage.md`, "Settling `removing/`" and ST5, says what happens instead. This record says why the code has the shape it has.

## Decision

- **One function decides.** `Inner::settle` reads the record with the workspace's lifecycle lock held and does what the spec's table says. An archive and Resume call it while they hold the lock. A start and a tidy go through `Workspaces::settle_removing`, which takes the lock for each folder.
- **An archive settles first, too.** A stopped archive can leave a live workspace's only copy in `removing/`. The archive puts it back before it looks for uncommitted files, or it would find none and then delete them. If the copy cannot go back and the workspace has no other folder, an archive that is not forced fails with `Stranded` and changes nothing. If the workspace has its own folder, the archive goes on, and the old copy goes once the record says archived.
- **A deletion has a name of its own.** The folder of an archived workspace is renamed to `removing/<new random id>` first, so `removing/<workspace id>` is free again before the lock is let go. A stop leaves a folder whose id has no record, which the next start or tidy deletes.
- **The set of names is in memory.** `Deleting` puts a name in the set and takes it out when dropped, so a deletion that ends, fails or panics lets go of it. A stopped daemon deletes nothing, so nothing has to be stored.
- **Mounts are read from `/proc/self/mountinfo` on Linux.** A bind mount of a folder on the same disk has the same device number as its parent, so comparing `st_dev` misses it. A machine whose mount table cannot be read deletes nothing. Off Linux, where there are no such bind mounts, the pass compares `st_dev`.
- **The pass finishes before anything is deleted.** `make_deletable` opens each folder from its parent's descriptor with `O_NOFOLLOW`, so a link put in the tree while it runs cannot lead it out. It changes only folders, because unlinking a file needs permission on its folder and not on the file, and a hard link shares its mode with files outside the tree.
- **A sweep checks its deadline before each folder.** The work under the lifecycle lock runs on a task of its own, so a timeout stops the wait and not the work.

## Code

- `crates/foundryd/src/workspaces/settle.rs`: `Inner::settle`, `Workspaces::settle_removing`, `Deleting`
- `crates/foundryd/src/workspaces/writable.rs`: `make_deletable`, `system_mounts`, `mounted_in`
- `crates/foundryd/src/workspaces/archive.rs`: `Inner::archive`
- `crates/foundryd/src/workspaces/restore.rs`: `Inner::restore`
