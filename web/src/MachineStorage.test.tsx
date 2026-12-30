import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "./api";
import { emptyState, fleet, type FleetState } from "./fleet";
import type { CleanupRow, CleanupsAnswer, Measured, StorageAnswer, StoredWorkspace } from "./generated/rest";
import { STORAGE_SINCE } from "./generated/limits";
import { MachineStoragePage } from "./MachineStorage";
import { preloadPages, StorageRoute } from "./pages";
import { ME, OTHER, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet, type Routes } from "./test-utils";

const NOW = new Date(2026, 11, 23, 15, 0).getTime();
const AT = new Date(2026, 11, 23, 14, 20).getTime() / 1000;

const two = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
});

const measured: Measured = { at: NOW / 1000 - 24 * 60, size: 500e9, worktrees: 60e9, build_files: 90e9, clones: 12.5e9, foundry: 2.5e9, other: 235e9, free: 100e9, unread: 0 };

const stored = (id: string, over: Partial<StoredWorkspace> = {}): StoredWorkspace => ({ id, project: "p1", name: id, worktree: 1e9, build_files: 2e9, reason: "In use", large: false, ...over });

const row = (id: number, over: Partial<CleanupRow> = {}): CleanupRow => ({
  id,
  at: AT,
  ended: AT + 60,
  project: "p1",
  workspace: "w1",
  name: `task-${id}`,
  kind: "worktree",
  reason: "archived by hand",
  state: "done",
  bytes: 11.3e9,
  tries: 0,
  error: null,
  ...over,
});

const span = (from: number, to: number) => Array.from({ length: from - to + 1 }, (_, i) => row(from - i));

const answer = (over: Partial<StorageAnswer> = {}): StorageAnswer => ({ measured, workspaces: [], unclaimed: [], outside: [], ...over });

const daemon = (storage: () => StorageAnswer, cleanups: (before?: number) => CleanupsAnswer = () => ({ rows: [], freed: 0 }), machine = ME, more: Routes = {}) =>
  fakeDaemon({
    [`POST /api/machines/${machine}/storage`]: () => json(200, storage()),
    [`POST /api/machines/${machine}/cleanups`]: (init) => json(200, cleanups((JSON.parse(String(init.body)) as { before?: number }).before)),
    ...more,
  });

function open(id = ME, { records = [], online = [ME, OTHER], ...over }: Partial<FleetState> & { records?: AnyRecord[] } = {}) {
  const state: FleetState = { ...emptyState, synced: true, settings: two, records, online, protocols: { [ME]: STORAGE_SINCE, [OTHER]: STORAGE_SINCE }, ...over };
  return renderApp(withFleet(<MachineStoragePage id={id} />, { state, machines: fleet(records, two, {}, online), here: ME }), `/machines/${id}/storage`);
}

const section = (name: string) => screen.findByRole("region", { name });
const texts = (within_: HTMLElement, role: string) => within(within_).getAllByRole(role).map((el) => el.textContent);

beforeAll(preloadPages);

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  vi.setSystemTime(NOW);
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("Disk", () => {
  it("is titled for the machine and shows the bar, its legend and its age", async () => {
    daemon(() => answer());
    await open();
    expect(screen.getByRole("heading", { level: 1, name: "Storage on studio" })).toBeDefined();
    const disk = await section("Disk");
    expect(await within(disk).findByText("Measured 24 min ago")).toBeDefined();
    expect(within(disk).getByRole("img", { name: "Disk by what fills it" }).children).toHaveLength(6);
    expect(texts(disk, "listitem")).toEqual(["Worktrees60.0 GB", "Build files90.0 GB", "Project clones12.5 GB", "Foundry2.5 GB", "Other235.0 GB", "Free100.0 GB"]);
    expect(within(disk).queryByText(/could not be read/)).toBeNull();
  });

  it("draws no bar when Other is not known, and still gives the sizes", async () => {
    daemon(() => answer({ measured: { ...measured, other: null } }));
    await open();
    const disk = await section("Disk");
    expect(await within(disk).findByText("Worktrees")).toBeDefined();
    expect(texts(disk, "listitem")[4]).toBe("Othernot known");
    expect(within(disk).queryByRole("img")).toBeNull();
  });

  it.each([
    [1, "1 folder could not be read."],
    [3, "3 folders could not be read."],
  ])("says how many folders could not be read: %d", async (unread, text) => {
    daemon(() => answer({ measured: { ...measured, unread } }));
    await open();
    expect(await screen.findByText(text)).toBeDefined();
  });

  it("reads Not measured yet before the first measurement, with the live workspaces and the log", async () => {
    daemon(
      () => answer({ measured: null, workspaces: [stored("fix-login", { worktree: null, build_files: null })] }),
      () => ({ rows: [row(1)], freed: 11.3e9 }),
    );
    await open();
    expect(await within(await section("Disk")).findByText("Not measured yet")).toBeDefined();
    expect(within(await section("Workspaces")).getByText("Not measured yet")).toBeDefined();
    expect(texts(await section("Cleanup log"), "listitem")).toHaveLength(1);
  });

  it("says why it could not read the storage, and still shows the log", async () => {
    daemon(() => answer(), () => ({ rows: [row(1)], freed: 0 }), ME, { [`POST /api/machines/${ME}/storage`]: () => json(500, { error: "the disk is on fire" }) });
    await open();
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the storage: the disk is on fire.");
    expect(texts(await section("Cleanup log"), "listitem")).toHaveLength(1);
  });
});

describe("Workspaces", () => {
  it("lists them largest first, with project, sizes, total, why each is here, and the mark the daemon set", async () => {
    daemon(() =>
      answer({
        workspaces: [
          stored("small"),
          stored("new", { worktree: null, build_files: null, reason: "Quiet" }),
          stored("big", { worktree: 5e9, build_files: 30e9, reason: "Kept: no commits yet", large: true }),
          stored("huge tree", { worktree: 50e9, build_files: 25e9 }),
        ],
      }),
    );
    await open();
    const table = await within(await section("Workspaces")).findByRole("table");
    expect(texts(table, "columnheader")).toEqual(["Project", "Workspace", "Worktree", "Build files", "Total", "Why it is here"]);
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows.map((r) => within(r).getAllByRole("cell").map((c) => c.lastChild?.textContent))).toEqual([
      ["demo", "huge tree", "50.0 GB", "25.0 GB", "75.0 GB", "In use"],
      ["demo", "Large build files", "5.0 GB", "30.0 GB", "35.0 GB", "Kept: no commits yet"],
      ["demo", "small", "1.0 GB", "2.0 GB", "3.0 GB", "In use"],
      ["demo", "new", "Not measured yet", "Quiet"],
    ]);
    expect(within(rows[1]).getByText("big")).toBeDefined();
    expect(within(table).getAllByText("Large build files")).toHaveLength(1);
  });

  it("links a name to the workspace's newest open terminal, and leaves it plain when it has none", async () => {
    daemon(() => answer({ workspaces: [stored("w1", { name: "fix-login" }), stored("w2", { name: "tidy" })] }));
    await open(ME, { records: [workspace(ME, "w1", "fix-login"), workspace(ME, "w2", "tidy"), terminal(ME, "t1", "w1", "running", { version: 1 }), terminal(ME, "t2", "w1", "running", { version: 2 }), terminal(ME, "t3", "w2", "running", { deleted: true, version: 3 })] });
    expect((await screen.findByRole("link", { name: "fix-login" })).getAttribute("href")).toBe("/terminals/t2");
    expect(screen.getByText("tidy").closest("a")).toBeNull();
  });

  it("says when there are none", async () => {
    daemon(() => answer());
    await open();
    expect(await within(await section("Workspaces")).findByText("No workspaces on this machine.")).toBeDefined();
  });
});

describe("what Foundry did not make", () => {
  it("lists the unclaimed entries and the folders outside, each under its sentence", async () => {
    daemon(() => answer({ unclaimed: [{ name: "old-tree", bytes: 3.2e9 }], outside: [{ name: "~/Movies", bytes: 80e9 }] }));
    await open();
    const unclaimed = await section("Unclaimed in worktrees");
    expect(within(unclaimed).getByText("No workspace uses these. Foundry removes a git worktree here only at a start, and only when it holds no work. It never deletes anything else here.")).toBeDefined();
    expect(texts(unclaimed, "listitem")).toEqual(["old-tree3.2 GB"]);
    const outside = await section("Outside Foundry");
    expect(within(outside).getByText("Foundry never deletes these.")).toBeDefined();
    expect(texts(outside, "listitem")).toEqual(["~/Movies80.0 GB"]);
    expect(screen.queryByRole("button", { name: /delete|remove/i })).toBeNull();
  });

  it("hides both when they are empty", async () => {
    daemon(() => answer());
    await open();
    await screen.findByText("Measured 24 min ago");
    expect(screen.queryByRole("region", { name: "Unclaimed in worktrees" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Outside Foundry" })).toBeNull();
  });
});

describe("Cleanup log", () => {
  it("gives the space freed, then the rows not done, then the done rows newest first", async () => {
    daemon(
      () => answer(),
      () => ({ rows: [row(3, { state: "failed", tries: 3, error: "Permission denied", ended: null }), row(8, { state: "waiting", ended: null }), row(9), row(5, { bytes: null })], freed: 41.2e9 }),
    );
    await open();
    const log = await section("Cleanup log");
    expect(await within(log).findByText("About 41.2 GB freed in the last 7 days")).toBeDefined();
    expect(texts(log, "listitem")).toEqual([
      "14:20 · demo / task-8 · worktree · archived by hand · deleting",
      "14:20 · demo / task-3 · worktree · archived by hand · failed 3 times: Permission denied · trying again",
      "14:20 · demo / task-9 · worktree · archived by hand · freed about 11.3 GB",
      "14:20 · demo / task-5 · worktree · archived by hand · size not known",
    ]);
    expect(within(log).queryByRole("button", { name: "Show older" })).toBeNull();
  });

  it("says when it is empty", async () => {
    daemon(() => answer());
    await open();
    expect(await within(await section("Cleanup log")).findByText("Nothing deleted yet.")).toBeDefined();
  });

  it("reads both calls again every 30 seconds, and keeps the older rows Show older brought", async () => {
    let first = span(200, 101);
    let free = 100e9;
    const { reads } = daemon(
      () => answer({ measured: { ...measured, free } }),
      (before) => (before === undefined ? { rows: first, freed: 0 } : { rows: span(before - 1, before - 40) }),
    );
    await open();
    const log = await section("Cleanup log");
    fireEvent.click(await within(log).findByRole("button", { name: "Show older" }));
    await waitFor(() => expect(texts(log, "listitem")).toHaveLength(140));
    expect(reads.filter((r) => r.url.endsWith("/cleanups")).map((r) => r.body)).toEqual([{}, { before: 101 }]);
    expect(within(log).queryByRole("button", { name: "Show older" })).toBeNull();
    first = span(201, 102);
    free = 77e9;
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    await waitFor(() => expect(texts(log, "listitem")).toHaveLength(141));
    expect(texts(log, "listitem")[0]).toContain("task-201");
    expect(texts(log, "listitem").at(-1)).toContain("task-61");
    expect(await screen.findByText("77.0 GB")).toBeDefined();
    expect(reads.filter((r) => r.url.endsWith("/storage"))).toHaveLength(2);
  });

  it("keeps a failed row that ends below every done row shown, and Show older goes on from the rows above it", async () => {
    let first = [...span(40, 40).map((r) => ({ ...r, state: "failed" as const, tries: 3 })), ...span(200, 101)];
    const { reads } = daemon(
      () => answer(),
      (before) => (before === undefined ? { rows: first, freed: 0 } : { rows: span(before - 1, 1).slice(0, 100) }),
    );
    await open();
    const log = await section("Cleanup log");
    await waitFor(() => expect(texts(log, "listitem")[0]).toContain("task-40 "));
    first = span(200, 101);
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    await waitFor(() => expect(texts(log, "listitem")[0]).toContain("task-200 "));
    expect(texts(log, "listitem")).toHaveLength(101);
    expect(texts(log, "listitem").at(-1)).toContain("task-40 ");
    fireEvent.click(within(log).getByRole("button", { name: "Show older" }));
    await waitFor(() => expect(texts(log, "listitem")).toHaveLength(200));
    expect(reads.filter((r) => r.url.endsWith("/cleanups")).map((r) => r.body)).toEqual([{}, {}, { before: 41 }, { before: 101 }]);
  });

  it("says why it could not read the log, and still shows the disk", async () => {
    daemon(() => answer(), undefined, ME, { [`POST /api/machines/${ME}/cleanups`]: () => json(500, { error: "the store is locked" }) });
    await open();
    const log = await section("Cleanup log");
    expect((await within(log).findByRole("alert")).textContent).toBe("Could not read the cleanup log: the store is locked.");
    expect(within(log).queryByText("Nothing deleted yet.")).toBeNull();
    expect(within(log).queryByText("Loading the cleanup log…")).toBeNull();
    expect(within(await section("Disk")).getByRole("img", { name: "Disk by what fills it" })).toBeDefined();
  });

  it("keeps the rows shown when a later read of the log fails, says why, and clears it at the next good read", async () => {
    let fails = false;
    daemon(() => answer(), undefined, ME, {
      [`POST /api/machines/${ME}/cleanups`]: () => (fails ? json(503, { error: "the machine did not answer" }) : json(200, { rows: span(3, 1), freed: 5e9 } satisfies CleanupsAnswer)),
    });
    await open();
    const log = await section("Cleanup log");
    await waitFor(() => expect(texts(log, "listitem")).toHaveLength(3));
    expect(within(log).queryByRole("alert")).toBeNull();
    fails = true;
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect((await within(log).findByRole("alert")).textContent).toBe("Could not read the cleanup log: the machine did not answer.");
    expect(texts(log, "listitem")).toHaveLength(3);
    expect(within(log).getByText("About 5.0 GB freed in the last 7 days")).toBeDefined();
    fails = false;
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    await waitFor(() => expect(within(log).queryByRole("alert")).toBeNull());
    expect(texts(log, "listitem")).toHaveLength(3);
  });

  it("says why older rows could not be read, and keeps the button", async () => {
    daemon(() => answer(), () => ({ rows: span(200, 101), freed: 0 }), ME, {
      [`POST /api/machines/${ME}/cleanups`]: (init) => (init.body === "{}" ? json(200, { rows: span(200, 101), freed: 0 }) : json(500, { error: "no" })),
    });
    await open();
    fireEvent.click(await screen.findByRole("button", { name: "Show older" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read older rows: no.");
    expect(screen.getByRole("button", { name: "Show older" })).toBeDefined();
  });
});

describe("a machine whose storage does not show", () => {
  const paths = (reads: { url: string }[]) => reads.map((r) => r.url).filter((url) => /storage|cleanups/.test(url));

  it("says an offline one is offline, and asks it nothing", async () => {
    const { reads } = daemon(() => answer(), undefined, OTHER);
    await open(OTHER, { online: [ME], protocols: { [ME]: STORAGE_SINCE } });
    expect(screen.getByText("laptop is offline. Its storage shows when it is back.")).toBeDefined();
    expect(paths(reads)).toEqual([]);
    expect(screen.queryByRole("region", { name: "Disk" })).toBeNull();
  });

  it("says an older one is older by its protocol, and asks it nothing", async () => {
    const { reads } = daemon(() => answer(), undefined, OTHER);
    await open(OTHER, { protocols: { [ME]: STORAGE_SINCE, [OTHER]: STORAGE_SINCE - 1 } });
    expect(screen.getByText("laptop runs an older Foundry. Update it to see its storage.")).toBeDefined();
    expect(paths(reads)).toEqual([]);
  });

  it("says a machine that is both offline and older is offline", async () => {
    daemon(() => answer(), undefined, OTHER);
    await open(OTHER, { online: [ME], protocols: { [ME]: STORAGE_SINCE, [OTHER]: STORAGE_SINCE - 1 } });
    expect(screen.getByText("laptop is offline. Its storage shows when it is back.")).toBeDefined();
    expect(screen.queryByText(/older Foundry/)).toBeNull();
  });

  it("does not take a 503 for an older or an offline machine", async () => {
    daemon(() => answer(), undefined, OTHER, { [`POST /api/machines/${OTHER}/storage`]: () => json(503, { error: "the machine did not answer" }) });
    await open(OTHER);
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the storage: the machine did not answer.");
    expect(screen.queryByText(/older Foundry|is offline/)).toBeNull();
  });

  it("says when the fleet has no such machine, with a link back to Machines", async () => {
    const { reads } = daemon(() => answer());
    await open("nobody");
    expect(screen.getByText("No machine nobody in this fleet")).toBeDefined();
    expect(screen.getByRole("link", { name: "Back to Machines" }).getAttribute("href")).toBe("/machines");
    expect(paths(reads)).toEqual([]);
  });

  it("waits for the fleet before it says a machine is not in it", async () => {
    daemon(() => answer());
    await renderApp(withFleet(<StorageRoute />, { state: { ...emptyState, synced: false }, machines: [] }), "/machines/nobody/storage");
    expect(screen.queryByText(/No machine/)).toBeNull();
  });
});
