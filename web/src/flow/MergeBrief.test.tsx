import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Changes, FileChange, PullRequest, Shipping } from "../api";
import type { MachineView, WorkspaceView } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { liveRun, ME, waitingIssue } from "../test-fixtures";
import { fakeDaemon, json, renderApp, type Routes, withFleet } from "../test-utils";
import { FlowCard } from "./FlowCard";
import { FlowPeek } from "./FlowPeek";
import type { Column, FlowBoard, FlowCard as Placed } from "./place";
import { FlowBoardContext } from "./useFlowBoard";

const projects = [{ id: "p0", name: "alpha", repo: "https://github.com/o/r" }];
const machine: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };
const space = (id: string, name: string): WorkspaceView => ({ id, name, branch: name, base: "main", project: "alpha", projectId: "p0", sessions: [], shells: [] });

const base = (extra: Partial<Placed>): Placed => ({ key: "k", kind: "run", column: "merge", project: "p0", title: "", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

function ready(issue: number, extra: Partial<Placed> = {}, run: Parameters<typeof liveRun>[0] = {}): Placed {
  const prUrl = `https://github.com/o/r/pull/${issue + 100}`;
  return base({ key: `run ${issue}`, issue, title: `run ${issue}`, prUrl, run: { item: liveRun({ run: `o__r__${issue}__1`, step: "pr-open", pr_url: prUrl, ...run }) }, workspaces: [{ workspace: space(`w${issue}`, `fac/${issue}-1`), machine }], ...extra });
}

const queued = (issue: number, by: number[]): Placed => base({ key: `p0#${issue}`, kind: "ready", column: "next", issue, title: `issue ${issue}`, blocked: true, ready: waitingIssue({ issue, title: `issue ${issue}`, blocked_by: by.map((number) => ({ number })) }) });

const file = (path: string, added = 1, removed = 0): FileChange => ({ path, from: null, status: "modified", added, removed, uncommitted: false, patch: null });
const changes = (...files: FileChange[]): Changes => ({ base: "main", commits: [], files });
const shipping = (pr: Partial<PullRequest> = {}): Shipping => ({ branch: "b", pushed: true, unpushed: 0, unreachable: false, pr: { number: 101, title: "", url: "https://github.com/o/r/pull/101", state: "open", draft: false, checks: "passing", review: "none", ...pr } });

const openChanges = vi.fn();
const shell: ShellValue = { openJump: () => {}, openCreate: () => {}, openSchedule: () => {}, openChanges, openSteps: () => {}, started: () => {}, notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} } };

const reads = (files: Record<string, FileChange[]>, pr: Partial<PullRequest> = {}): Routes => ({
  "/api/workspaces/:id/changes": (_, url) => json(200, changes(...(files[url.split("/")[3]] ?? []))),
  "/api/workspaces/:id/pr": () => json(200, shipping(pr)),
});

async function show(card: Placed, others: Placed[] = [], what: "peek" | "card" = "peek") {
  const columns: Record<Column, Placed[]> = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const one of [card, ...others]) columns[one.column].push(one);
  const board: FlowBoard = { columns, offBoard: [] };
  return renderApp(
    withFleet(
      <Shell.Provider value={shell}>
        <FlowBoardContext.Provider value={board}>
          {what === "peek" ? <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} /> : <FlowCard card={card} now={0} projects={projects} machines={[machine]} typical={undefined} />}
        </FlowBoardContext.Provider>
      </Shell.Provider>,
      { connected: true },
    ),
    "/",
  );
}

const brief = () => screen.getByRole("region", { name: "Before you merge" });

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  openChanges.mockReset();
});

describe("before you merge, in the peek", () => {
  it("says nothing stands in the way once the reads are in, with the size of the change, between Merge and Workspace", async () => {
    fakeDaemon(reads({ w1: [file("src/a.ts", 12, 3), file("src/a.test.ts", 4)] }));
    await show(ready(1));
    await within(brief()).findByText("Nothing here stands in the way");
    expect(within(brief()).getByText("GitHub's checks pass")).toBeDefined();
    expect(brief().textContent).not.toContain("nlocks");
    expect(brief().textContent).toContain("+16 −3 · 2 files");
    const after = (a: Element, b: Element) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
    expect(after(screen.getByRole("button", { name: "Merge" }), brief())).toBe(true);
    expect(after(brief(), screen.getByRole("heading", { name: "Workspace" }))).toBe(true);
  });

  it("opens the changes at the file you press", async () => {
    fakeDaemon(reads({ w1: [file("src/a.ts", 12, 3)] }));
    await show(ready(1));
    fireEvent.click(await within(brief()).findByRole("button", { name: /^src\/a\.ts/ }));
    expect(openChanges).toHaveBeenCalledWith("w1", "src/a.ts");
  });

  it("names the other pull request that changes the same file, and reads only this project's ready cards", async () => {
    const daemon = fakeDaemon(reads({ w1: [file("src/a.ts"), file("src/b.ts")], w2: [file("src/a.ts")] }));
    await show(ready(1), [ready(2), ready(3, { project: "p9" }), ready(4, { column: "building" })]);
    await within(brief()).findByText("PR #102 changes a.ts too, so the one that merges second may conflict");
    expect(within(brief()).getByRole("button", { name: /^src\/a\.ts/ }).textContent).toContain("also in PR #102");
    expect(within(brief()).getByRole("button", { name: /^src\/b\.ts/ }).textContent).not.toContain("also in");
    expect(daemon.reads.map((r) => r.url).filter((url) => url.endsWith("/changes")).sort()).toEqual(["/api/workspaces/w1/changes", "/api/workspaces/w2/changes"]);
  });

  it("says which pull requests it could not compare, whether the read failed or could not be made", async () => {
    fakeDaemon({ ...reads({}), "/api/workspaces/:id/changes": (_, url) => (url.includes("w1") ? json(200, changes(file("src/a.ts"))) : json(500, { error: "git is locked" })) });
    await show(ready(1), [ready(2), ready(3, { workspaces: [] })]);
    await within(brief()).findByText("The files of PR #102 and PR #103 could not be read, so they are not compared");
    expect(within(brief()).queryByText("Nothing here stands in the way")).toBeNull();
  });

  it("lists what merging unlocks, and what the rest still wait on", async () => {
    fakeDaemon(reads({}));
    await show(ready(1), [queued(5, [1]), queued(6, [1, 9]), queued(7, [8])]);
    const unlocks = within(brief()).getByRole("list", { name: "Merging unlocks 1 issue" });
    expect(within(unlocks).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["#5issue 5", "#6issue 6still after #9"]);
  });

  it("says when the read failed, and never calls that clear", async () => {
    fakeDaemon({ ...reads({}), "/api/workspaces/:id/pr": () => json(500, { error: "gh is not signed in" }) });
    await show(ready(1));
    await within(brief()).findByText("Could not read GitHub's checks: gh is not signed in.");
    expect(within(brief()).getByText("Not everything could be checked")).toBeDefined();
  });

  it("asks nothing when the workspace is gone, and is not drawn on a card in another column", async () => {
    const daemon = fakeDaemon({});
    await show(ready(1, { workspaces: [] }));
    expect(within(brief()).getByText("Its workspace is gone, so its checks and files show only on GitHub")).toBeDefined();
    cleanup();
    await show(ready(1, { column: "gate", workspaces: [] }));
    expect(screen.queryByRole("region", { name: "Before you merge" })).toBeNull();
    expect(daemon.reads.filter((r) => r.url.includes("/workspaces/"))).toEqual([]);
  });
});

describe("a ready card on the board", () => {
  it("says how many issues merging unlocks, and reads nothing", async () => {
    const daemon = fakeDaemon({});
    await show(ready(1), [queued(5, [1]), queued(6, [1]), queued(7, [1, 9])], "card");
    expect(screen.getByRole("article").textContent).toContain("Merging unlocks 2 issues");
    expect(daemon.reads.filter((r) => r.url.includes("/workspaces/"))).toEqual([]);
  });

  it("says nothing when no issue would be free to start", async () => {
    fakeDaemon({});
    await show(ready(1), [queued(7, [1, 9])], "card");
    expect(screen.getByRole("article").textContent).not.toContain("Merging unlocks");
  });

  it("shows what speaks against the merge in the confirm, which keeps the keyboard on Cancel", async () => {
    fakeDaemon(reads({ w1: [file("a.test.ts", 2)] }, { checks: "failing" }));
    await show(ready(1), [queued(5, [1])], "card");
    fireEvent.click(screen.getByRole("button", { name: "Merge" }));
    const dialog = screen.getByRole("dialog", { name: "Merge PR #101?" });
    await within(dialog).findByText("GitHub's checks are failing");
    expect(within(dialog).getByText("1 thing to look at first")).toBeDefined();
    expect(within(dialog).getByText("Merging unlocks 1 issue")).toBeDefined();
    expect(within(dialog).getAllByRole("button").map((b) => b.textContent)).toEqual(["Cancel", "Merge"]);
    await waitFor(() => expect(document.activeElement?.textContent).toBe("Cancel"));
  });
});
