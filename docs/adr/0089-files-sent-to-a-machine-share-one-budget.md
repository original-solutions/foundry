# 89. Files sent to a machine share one 1 GB budget

Status: accepted, 2026-12-01

## Context

`POST /api/workspaces/{id}/files`, `POST /api/terminals/{id}/files` and `POST /share` keep the files they are sent under the data dir until the workspace is archived, the terminal ends or the share passes its day. Anyone on the tailnet who can reach a machine's UI can call them, so with no bound they can fill the disk under the data dir (#741). The guide gives what a person sees (`docs/guide/sessions.md`, Hand a file to Claude). These choices sit behind it.

## Decision

- One budget, `BUDGET`, 1 GB, a constant beside `MAX_FILE`, covers the three routes together. It is not a share of free disk: the machine's minimum free disk limit already watches the disk as a whole.
- The total is what those routes keep and still keep: the workspace files folders (`<data_dir>/files/`), the terminal files folders (`<data_dir>/terminals/<id>.files/`), and the shares and staged shares not past their day. Nothing else under the data dir or the store counts.
- An upload that would take the total over the budget is refused with `507 Insufficient Storage` and a sentence that names the budget and how to free room. Nothing kept is removed to make room: a kept file's path may already be typed into a terminal. The refused upload leaves no file.
- Each file counts in whole 4 KB blocks (`BLOCK`), at least one, so empty or tiny files cannot fill the disk and its inodes without ever reaching the budget. A file's count is its length rounded up, not the blocks its file system gives it, so it is the same on every system.
- A folder the count cannot read, for any error but "not found", refuses the upload with `500` rather than counting as empty.
- One `Uploads` holds the total for the three routes behind one lock, and the daemon makes its `Shares` only from the API's (`Api::shares`), so the routes never keep two totals. An upload waits for the lock before it takes a thread from the blocking pool, so uploads waiting their turn never hold the threads the upload under way needs to write.
- The total is read from the disk once and then kept, raised by each upload's charge. It is read again only when the kept total would refuse an upload. The kept total is never below what the routes hold; room freed by an archive, an ended terminal or a share past its day is seen at the next upload the kept total would refuse.
- An upload the kept total would refuse within `RECOUNT_AFTER`, 10 s on the wall clock, of the last read of the disk is refused from the kept total, without a read. With a full budget held as many small files, each read walks every kept file under the lock, and a flood of uploads each refused after its own read would hold the lock without end and stall every other upload, and every archive or close waiting behind them. The cost is that room freed in the meantime is seen up to 10 s late, and an upload in that time is refused with `507`. A wall clock set back reads the disk again.
- Each read of the disk removes the shares past their day first, so a share that no longer counts is not left on the disk either. A file sent to a terminal or a workspace that the kept total answers removes nothing, so a refusal from the kept total does no work on the disk under the lock. `POST /share` still removes them before each new share, before it takes the lock. A share past its day that no read has removed yet is still in the kept total, so what the routes hold on the disk stays within the budget.

## Code

- `crates/foundryd/src/api/files.rs`: `BUDGET`
- `crates/foundryd/src/api/files.rs`: `BLOCK`
- `crates/foundryd/src/api/files.rs`: `RECOUNT_AFTER`
- `crates/foundryd/src/api/files.rs`: `Uploads`
- `crates/foundryd/src/api/files.rs`: `within`
- `crates/foundryd/src/api/files.rs`: `charge`
- `crates/foundryd/src/api/files.rs`: `size_of`
- `crates/foundryd/src/api/files.rs`: `over_budget_sentence`
- `crates/foundryd/src/api/shares.rs`: `kept_size`
- `crates/foundryd/src/api/mod.rs`: `shares`
