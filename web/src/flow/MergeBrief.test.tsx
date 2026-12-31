import { focusManager } from "@tanstack/react-query";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullFile, PullRequest, ReadyPull } from "../api";
import type { MachineView } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { CHECKS_EVERY, SHIPPING_STALE } from "../shippingRead";
import { liveRun, ME, waitingIssue } from "../test-fixtures";
import { fakeDaemon, json, renderApp, type Routes, withFleet } from "../test-utils";
import { FlowCard } from "./FlowCard";
import { FlowPeek } from "./FlowPeek";
import type { Column, FlowBoard, FlowCard as Placed } from "./place";
import { FlowBoardContext } from "./useFlowBoard";

const projects = [{ id: "p0", name: "alpha", repo: "https://github.com/o/r" }];
const machine: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };
const base = (extra: Partial<Placed>): Placed => ({ key: "k", kind: "run", column: "merge", project: "p0", title: "", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

function ready(issue: number, extra: Partial<Placed> = {}, run: Parameters<typeof liveRun>[0] = {}): Placed {
  const prUrl = `https://github.com/o/r/pull/${issue + 100}`;
  return base({ key: `run ${issue}`, issue, title: `run ${issue}`, prUrl, run: { item: liveRun({ run: `o__r__${issue}__1`, step: "pr-open", pr_url: prUrl, ...run }) }, ...extra });
}

const queued = (issue: number, by: number[]): Placed => base({ key: `p0#${issue}`, kind: "ready", column: "next", issue, title: `issue ${issue}`, blocked: true, ready: waitingIssue({ issue, title: `issue ${issue}`, blocked_by: by.map((number) => ({ number })) }) });

const file = (path: string, added = 1, removed = 0): PullFile => ({ path, added, removed });
const summary = (files: PullFile[] = [file("a.test.ts")], pr: Partial<PullRequest> = {}, extra: Partial<ReadyPull> = {}): ReadyPull => ({
  gated: true,
  mergeable: "mergeable",
  pr: { number: 101, title: "", url: "https://github.com/o/r/pull/101", state: "open", draft: false, checks: "passing", review: "none", ...pr },
  base: "main",
  added: files.reduce((sum, one) => sum + one.added, 0),
  removed: files.reduce((sum, one) => sum + one.removed, 0),
  changed: files.length,
  files,
  ...extra,
});

const PULL = "POST /api/factory/runs/:id/pull";
const shell: ShellValue = { openJump: () => {}, openKeys: () => {}, openCreate: () => {}, openSchedule: () => {}, openChanges: () => {}, openSteps: () => {}, started: () => {}, notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} } };

const reads = (...of: Parameters<typeof summary>): Routes => ({ [PULL]: () => json(200, summary(...of)) });
const pulls = (daemon: { reads: { url: string }[] }) => daemon.reads.flatMap(({ url }) => (url.endsWith("/pull") ? [url] : []));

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
});

describe("before you merge, in the peek", () => {
  it("reads the run's pull request once with no workspace left, says nothing stands in the way, and shows the size, between Merge and Workspace", async () => {
    const daemon = fakeDaemon(reads([file("src/a.ts", 12, 3), file("src/a.test.ts", 4)]));
    await show(ready(1), [ready(2)]);
    await within(brief()).findByText("Nothing here stands in the way");
    expect(within(brief()).getByText("GitHub's checks pass")).toBeDefined();
    expect(brief().textContent).not.toContain("nlocks");
    expect(brief().textContent).toContain("+16 −3 · 2 files");
    const after = (a: Element, b: Element) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
    expect(after(screen.getByRole("button", { name: "Merge" }), brief())).toBe(true);
    expect(after(brief(), screen.getByRole("heading", { name: "Workspace" }))).toBe(true);
    expect(pulls(daemon)).toEqual(["/api/factory/runs/o__r__1__1/pull"]);
    expect(daemon.reads.filter((r) => r.url.includes("/workspaces/"))).toEqual([]);
  });

  it("lists the largest files and links the rest on GitHub", async () => {
    fakeDaemon(reads([file("src/a.ts", 12, 3), file("logo.png", 0), file("src/a.test.ts", 4)]));
    await show(ready(1));
    const list = await within(brief()).findByRole("list", { name: "The largest files" });
    expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["src/a.ts+12 −3", "src/a.test.ts+4 −0", "logo.pngno lines"]);
    expect(within(brief()).getByRole("link", { name: "The changes on GitHub" }).getAttribute("href")).toBe("https://github.com/o/r/pull/101/files");
  });

  it("says so when GitHub listed only the first files, with the size of them all", async () => {
    const files = Array.from({ length: 100 }, (_, i) => file(`src/${i}.ts`));
    fakeDaemon(reads(files, {}, { added: 9000, removed: 600, changed: 122 }));
    await show(ready(1));
    await within(brief()).findByText("+9000 −600 · 122 files");
    expect(within(brief()).getAllByRole("list")[1].getAttribute("aria-label")).toBe("The largest of the first 100 files");
    expect(within(brief()).getByText("The largest of the first 100")).toBeDefined();
    expect(within(brief()).getByRole("link", { name: "117 more files on GitHub" })).toBeDefined();
    expect(brief().textContent).not.toContain("No file named as a test changed");
  });

  it("lists what merging unlocks, and what the rest still wait on", async () => {
    fakeDaemon(reads());
    await show(ready(1), [queued(5, [1]), queued(6, [1, 9]), queued(7, [8])]);
    const unlocks = within(brief()).getByRole("list", { name: "Merging unlocks 1 issue" });
    expect(within(unlocks).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["#5issue 5", "#6issue 6still after #9"]);
  });

  it("says when the read failed, keeps what the board knows, and never calls that clear", async () => {
    fakeDaemon({ [PULL]: () => json(409, { error: "no machine is known to hold the lease" }) });
    await show(ready(1));
    await within(brief()).findByText("Could not read the pull request: no machine is known to hold the lease.");
    expect(within(brief()).getByText("Not everything could be checked")).toBeDefined();
    expect(within(brief()).getByText("The gate passed")).toBeDefined();
  });

  it("never calls a merge clear when the gate did not pass on the newest commit", async () => {
    fakeDaemon(reads(undefined, {}, { gated: false }));
    await show(ready(1));
    await within(brief()).findByText("The gate has not passed on the newest commit");
    expect(within(brief()).getByText("1 thing to look at first")).toBeDefined();
    expect(within(brief()).queryByText("The gate passed")).toBeNull();
  });

  it("is not drawn on a card in another column", async () => {
    const daemon = fakeDaemon({});
    await show(ready(1, { column: "gate" }));
    expect(screen.queryByRole("region", { name: "Before you merge" })).toBeNull();
    expect(pulls(daemon)).toEqual([]);
  });
});

describe("a read that is still out, runs again or fails", () => {
  const clear = "Nothing here stands in the way";
  const held = () => {
    const out: (() => void)[] = [];
    return { out, wait: (body: unknown) => new Promise<Response>((go) => out.push(() => go(json(200, body)))) };
  };
  const flush = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });
  afterEach(() => vi.useRealTimers());

  it("reads pending checks again every minute until they end", async () => {
    let checks: PullRequest["checks"] = "pending";
    const daemon = fakeDaemon({ [PULL]: () => json(200, summary(undefined, { checks })) });
    await show(ready(1), [], "card");
    fireEvent.click(screen.getByRole("button", { name: "Merge" }));
    const dialog = screen.getByRole("dialog");
    await within(dialog).findByText("GitHub's checks are still running");
    checks = "failing";
    await flush(CHECKS_EVERY);
    await within(dialog).findByText("GitHub's checks are failing");
    expect(pulls(daemon)).toHaveLength(2);
    await flush(CHECKS_EVERY * 4);
    expect(pulls(daemon)).toHaveLength(2);
  });

  it("asks again every minute until GitHub knows whether it conflicts, and never calls it clear before", async () => {
    let mergeable: ReadyPull["mergeable"] = "unknown";
    const daemon = fakeDaemon({ [PULL]: () => json(200, summary(undefined, {}, { mergeable })) });
    await show(ready(1));
    await within(brief()).findByText("GitHub is still working out whether it conflicts with main");
    expect(within(brief()).getByText("Not everything could be checked")).toBeDefined();
    mergeable = "conflicting";
    await flush(CHECKS_EVERY);
    await within(brief()).findByText("It conflicts with main");
    expect(pulls(daemon)).toHaveLength(2);
    await flush(CHECKS_EVERY * 4);
    expect(pulls(daemon)).toHaveLength(2);
  });

  it("keeps saying the checks run while it asks again, with no flicker", async () => {
    const { wait } = held();
    let first = true;
    fakeDaemon({
      [PULL]: () => {
        if (!first) return wait(summary());
        first = false;
        return json(200, summary(undefined, { checks: "pending" }));
      },
    });
    await show(ready(1));
    await within(brief()).findByText("GitHub's checks are still running");
    await flush(CHECKS_EVERY + 1000);
    expect(within(brief()).getByText("GitHub's checks are still running")).toBeDefined();
    expect(within(brief()).queryByText("Reading its checks and files…")).toBeNull();
  });

  async function reopened(again: () => Response | Promise<Response>) {
    let later = false;
    fakeDaemon({ [PULL]: () => (later ? again() : json(200, summary())) });
    await show(ready(1), [], "card");
    const open = async () => {
      fireEvent.click(screen.getByRole("button", { name: "Merge" }));
      return screen.findByRole("dialog", { name: "Merge PR #101?" });
    };
    const dialog = await open();
    await within(dialog).findByText(clear);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    later = true;
    await flush(SHIPPING_STALE + 1000);
    return open();
  }

  it("does not show an old answer as clear while it is read again", async () => {
    const { out, wait } = held();
    const dialog = await reopened(() => wait(summary()));
    expect(within(dialog).getByText("Reading its checks and files…")).toBeDefined();
    await flush(500);
    expect(within(dialog).queryByText(clear)).toBeNull();
    out[0]();
    await within(dialog).findByText(clear);
  });

  it("does not show an old answer as clear when reading it again fails", async () => {
    const dialog = await reopened(() => json(500, { error: "gh broke" }));
    await within(dialog).findByText("Could not read the pull request: gh broke.");
    expect(within(dialog).getByText("Not everything could be checked")).toBeDefined();
    expect(within(dialog).queryByText("GitHub's checks pass")).toBeNull();
  });

  it("reads an answer more than 30 s old again when the window regains focus, and not a newer one", async () => {
    const { out, wait } = held();
    let later = false;
    const daemon = fakeDaemon({ [PULL]: () => (later ? wait(summary()) : json(200, summary())) });
    const back = () =>
      act(() => {
        focusManager.setFocused(false);
        focusManager.setFocused(true);
      });
    try {
      await show(ready(1));
      await within(brief()).findByText(clear);
      later = true;
      back();
      await flush(500);
      expect(pulls(daemon)).toHaveLength(1);
      await flush(SHIPPING_STALE);
      expect(within(brief()).getByText(clear)).toBeDefined();
      back();
      await within(brief()).findByText("Reading its checks and files…");
      expect(within(brief()).queryByText(clear)).toBeNull();
      expect(pulls(daemon)).toHaveLength(2);
      out[0]();
      await within(brief()).findByText(clear);
    } finally {
      focusManager.setFocused(undefined);
    }
  });
});

describe("a ready card on the board", () => {
  it("says how many issues merging unlocks, and reads nothing", async () => {
    const daemon = fakeDaemon({});
    await show(ready(1), [queued(5, [1]), queued(6, [1]), queued(7, [1, 9])], "card");
    expect(screen.getByRole("article").textContent).toContain("Merging unlocks 2 issues");
    expect(pulls(daemon)).toEqual([]);
  });

  it("says nothing when no issue would be free to start", async () => {
    fakeDaemon({});
    await show(ready(1), [queued(7, [1, 9])], "card");
    expect(screen.getByRole("article").textContent).not.toContain("Merging unlocks");
  });

  it("shows what speaks against the merge in the confirm, which keeps the keyboard on Cancel", async () => {
    fakeDaemon(reads([file("a.test.ts", 2)], { checks: "failing" }));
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
