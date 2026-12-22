import { afterEach, describe, expect, it, vi } from "vitest";
import { absorb, bySize, cleanupLine, cleanupTime, diskParts, diskSize, emptyLog, LOG_PAGE, logRows, newestTerminal, olderStorage, readLog, type CleanupLog } from "./diskStorage";
import type { CleanupRow, StoredWorkspace } from "./generated/rest";
import { STORAGE_SINCE } from "./generated/limits";
import { ME, OTHER, terminal } from "./test-fixtures";
import { fakeDaemon, json } from "./test-utils";

const NOON = new Date(2026, 11, 23, 12, 0).getTime();
const AT = new Date(2026, 11, 23, 14, 20).getTime() / 1000;

const row = (id: number, over: Partial<CleanupRow> = {}): CleanupRow => ({
  id,
  at: AT,
  ended: AT + 60,
  project: "p1",
  workspace: "w1",
  name: "fix-login",
  kind: "worktree",
  reason: "archived by hand",
  state: "done",
  bytes: 11_300_000_000,
  tries: 0,
  error: null,
  ...over,
});

const names = (id: string) => (id === "p1" ? "foundry" : id);
const line = (over: Partial<CleanupRow>) => cleanupLine(row(1, over), names, NOON);
const ids = (rows: CleanupRow[]) => rows.map((r) => r.id);
const span = (from: number, to: number) => Array.from({ length: from - to + 1 }, (_, i) => row(from - i));

afterEach(() => vi.unstubAllGlobals());

describe("a cleanup row in words", () => {
  it.each<[string, Partial<CleanupRow>]>([
    ["14:20 · foundry / fix-login · worktree · merged, quiet for 1 hour · freed about 11.3 GB", { reason: "merged, quiet for 1 hour" }],
    ["14:20 · foundry / fix-login · build files · quiet for 12 hours · deleting", { kind: "build_files", reason: "quiet for 12 hours", state: "waiting", ended: null }],
    ["14:20 · foundry / fix-login · worktree · archived by hand · failed 3 times: Permission denied · trying again", { state: "failed", tries: 3, error: "Permission denied", ended: null }],
    ["14:20 · foundry / fix-login · worktree · archived by hand · failed 1 time: Permission denied · trying again", { state: "failed", tries: 1, error: "permission denied", ended: null }],
    ["14:20 · foundry / fix-login · worktree · archived by hand · failed 2 times · trying again", { state: "failed", tries: 2, ended: null }],
    ["14:20 · foundry / fix-login · worktree · left by an earlier run · freed about 24.7 GB", { reason: "left by an earlier run", bytes: 24_700_000_000 }],
    ["14:20 · foundry / fix-login · worktree · archived by hand · size not known", { bytes: null }],
    ["14:20 · 1a2b3c4d · left by an earlier run · freed about 11.3 GB", { kind: "unknown", reason: "left by an earlier run", project: null, name: null, workspace: "1a2b3c4d-0000-4000-8000-000000000000" }],
    ["14:20 · left by an earlier run · freed about 11.3 GB", { kind: "unknown", reason: "left by an earlier run", project: null, name: null, workspace: null }],
  ])("reads %s", (text, over) => {
    expect(line(over)).toBe(text);
  });

  it("never gives the size of a folder that is still there", () => {
    expect(line({ state: "waiting" })).not.toMatch(/GB/);
    expect(line({ state: "failed", tries: 1 })).not.toMatch(/GB/);
  });

  it("puts the day before the time of a row from another day", () => {
    expect(cleanupTime(AT, NOON)).toBe("14:20");
    expect(cleanupTime(AT - 2 * 86_400, NOON)).toMatch(/^Mon,? 21 Dec,? 14:20$/);
    expect(cleanupTime(AT - 366 * 86_400, NOON)).toMatch(/2025/);
  });
});

describe("a size", () => {
  it.each([
    [0, "0 GB"],
    [1, "1 MB"],
    [450_000_000, "450 MB"],
    [999_600_000, "1.0 GB"],
    [41_240_000_000, "41.2 GB"],
  ])("%d reads %s", (bytes, text) => expect(diskSize(bytes)).toBe(text));
});

describe("the parts of a disk", () => {
  const measured = { at: 1, size: 21, worktrees: 1, build_files: 2, clones: 3, foundry: 4, other: 5, free: 6, unread: 0 };

  it("names all six, in one order", () => {
    expect(diskParts(measured).map((p) => [p.name, p.bytes])).toEqual([
      ["Worktrees", 1],
      ["Build files", 2],
      ["Project clones", 3],
      ["Foundry", 4],
      ["Other", 5],
      ["Free", 6],
    ]);
  });

  it("keeps Other as not known", () => {
    expect(diskParts({ ...measured, other: null })[4]).toMatchObject({ name: "Other", bytes: null });
  });
});

describe("an older machine", () => {
  it("is told by the protocol held for it, and one whose protocol is not held is not older", () => {
    expect(olderStorage(OTHER, { [OTHER]: STORAGE_SINCE - 1, [ME]: STORAGE_SINCE })).toBe(true);
    expect(olderStorage(OTHER, { [OTHER]: STORAGE_SINCE })).toBe(false);
    expect(olderStorage(OTHER, {})).toBe(false);
    expect(olderStorage(OTHER, undefined)).toBe(false);
  });
});

describe("workspaces by size", () => {
  const stored = (name: string, worktree: number | null, build_files: number | null): StoredWorkspace => ({ id: name, project: "p1", name, worktree, build_files, reason: "In use", large: false });

  it("puts the largest total first and the unmeasured last", () => {
    const list = [stored("new", null, null), stored("small", 1, 1), stored("built", 1, 9), stored("big tree", 5, 0), stored("newer", null, null)];
    expect(bySize(list).map((w) => w.name)).toEqual(["built", "big tree", "small", "new", "newer"]);
    expect(list[0].name).toBe("new");
  });
});

describe("a workspace's newest open terminal", () => {
  it("is the open one with the highest version, and a running one before one that has exited", () => {
    const records = [
      terminal(ME, "t1", "w1", "running", { version: 3 }),
      terminal(ME, "t2", "w1", "running", { version: 5 }),
      terminal(ME, "t3", "w1", "running", { version: 9, deleted: true }),
      terminal(ME, "t4", "w1", "exited", { version: 8 }),
      terminal(ME, "t5", "w2", "exited", { version: 10 }),
    ];
    expect(newestTerminal(records, "w1")).toBe("t2");
    expect(newestTerminal(records, "w2")).toBe("t5");
    expect(newestTerminal(records, "w3")).toBeUndefined();
  });
});

describe("the log kept while the page is open", () => {
  it("puts rows that are not done first, then done rows newest first, by row number and never by time", () => {
    const log: CleanupLog = { open: [row(2, { state: "failed" }), row(7, { state: "waiting" })], done: [row(5, { at: 9 }), row(9, { at: 1 })], freed: 0, more: false, oldest: Infinity };
    expect(ids(logRows(log))).toEqual([7, 2, 9, 5]);
  });

  it("shows a row once when a later page says it is done", () => {
    const log: CleanupLog = { open: [row(3, { state: "waiting" })], done: [], freed: 0, more: false, oldest: Infinity };
    expect(logRows(absorb(log, [row(3)])).map((r) => [r.id, r.state])).toEqual([[3, "done"]]);
  });

  it("offers more only when the last page was full", () => {
    const first = absorb(emptyLog, span(200, 101));
    expect(first.more).toBe(true);
    const whole = absorb(first, span(100, 1));
    expect(whole.more).toBe(true);
    const end = absorb(whole, []);
    expect(end.more).toBe(false);
    expect(absorb(end, span(200, 101)).more).toBe(false);
    expect(absorb(emptyLog, [row(1)]).more).toBe(false);
  });

  const daemon = (first: CleanupRow[], page: (before: number) => CleanupRow[]) =>
    fakeDaemon({
      [`POST /api/machines/${ME}/cleanups`]: (init) => {
        const { before } = JSON.parse(String(init.body)) as { before?: number };
        return json(200, before === undefined ? { rows: first, freed: 5 } : { rows: page(before) });
      },
    });

  it("keeps the older rows already shown", async () => {
    const held = absorb(absorb(emptyLog, span(200, 101)), span(100, 1));
    const { reads } = daemon(span(201, 102), () => []);
    const log = await readLog(ME, () => held);
    expect(ids(logRows(log))).toEqual(ids(span(201, 1)));
    expect(log.freed).toBe(5);
    expect(reads).toHaveLength(1);
  });

  it("reads the rows between, when more ended than one page holds", async () => {
    const held = absorb(emptyLog, span(50, 1));
    const { reads } = daemon(span(300, 201), (before) => span(before - 1, Math.max(1, before - LOG_PAGE)));
    const log = await readLog(ME, () => held);
    expect(ids(logRows(log))).toEqual(ids(span(300, 1)));
    expect(reads.map((r) => r.body)).toEqual([{}, { before: 201 }, { before: 101 }]);
  });

  it("finds an old row that has ended since, among the rows already shown", async () => {
    const without = span(150, 1).filter((r) => r.id !== 40);
    const held = { ...absorb(emptyLog, without), open: [row(40, { state: "failed" })] };
    daemon(span(150, 51), (before) => span(before - 1, 1));
    const log = await readLog(ME, () => held);
    expect(logRows(log).find((r) => r.id === 40)?.state).toBe("done");
    expect(log.open).toEqual([]);
  });

  it.each([
    ["older than every done row shown", absorb(emptyLog, span(200, 101)), span(200, 101)],
    ["shown before any done row was", emptyLog, span(200, 101)],
  ])("keeps an open row that has ended since, %s, and Show older still brings the rows between", async (_, shown, first) => {
    const failed = { ...shown, open: [row(40, { state: "failed" })] };
    const { reads } = daemon(first, (before) => span(before - 1, 1).slice(0, LOG_PAGE));
    const log = await readLog(ME, () => failed);
    expect(reads.map((r) => r.body)).toEqual([{}, { before: 41 }]);
    expect(logRows(log).map((r) => [r.id, r.state])).toEqual([...first, row(40)].map((r) => [r.id, "done"]));
    expect(log.oldest).toBe(101);
    expect(log.more).toBe(true);
    const again = await readLog(ME, () => log);
    expect(ids(logRows(again))).toEqual([...ids(first), 40]);
    expect(reads).toHaveLength(3);
    expect(again.oldest).toBe(101);
    expect(ids(logRows(absorb(again, span(100, 1))))).toEqual(ids(span(200, 1)));
  });

  it("asks no more when the first answer holds every row", async () => {
    const { reads } = daemon(span(50, 41), () => []);
    await readLog(ME, () => ({ ...emptyLog, open: [row(40, { state: "failed" })] }));
    expect(reads).toHaveLength(1);
  });

  it("keeps rows that Show older brought while the read was on its way", async () => {
    let held = absorb(emptyLog, span(200, 101));
    daemon(span(200, 101), () => []);
    const reading = readLog(ME, () => held);
    held = absorb(held, span(100, 1));
    expect(ids(logRows(await reading))).toEqual(ids(span(200, 1)));
  });
});
