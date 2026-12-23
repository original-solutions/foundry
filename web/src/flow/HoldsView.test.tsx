import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type FactoryStatus, type Project, setIssueLabels } from "../api";
import { factoryStatus, heldUp, liveRun, waitingIssue } from "../test-fixtures";
import { HoldsView } from "./HoldsView";
import type { ReachOf } from "./reach";
import { forgetLabels } from "./labels";
import type { Column, FlowBoard, FlowCard } from "./place";

vi.mock("../api", async (importOriginal) => ({ ...(await importOriginal<typeof import("../api")>()), setIssueLabels: vi.fn() }));

const NOW = 1_800_000_000_000;
const MIN = 60_000;
const projects: Project[] = [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }];

const base = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "run", column: "building", project: "p1", title: "", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

const ready = (issue: number, by: number[] = [], entry: Parameters<typeof waitingIssue>[0] = {}): FlowCard =>
  base({ key: `p1#${issue}`, kind: "ready", column: "next", issue, title: `issue ${issue}`, blocked: by.length > 0, ready: waitingIssue({ issue, title: `issue ${issue}`, reason: "no run slot is free", blocked_by: by.map((number) => ({ number })), ...entry }) });

const live = (issue: number, column: Column, extra: Partial<FlowCard> = {}, run: Parameters<typeof liveRun>[0] = {}): FlowCard => base({ key: `run ${issue}`, column, issue, title: `run ${issue}`, run: { item: liveRun({ run: `o__r__${issue}__1`, ...run }) }, ...extra });

const stuck = (issue: number): FlowCard => base({ key: `run ${issue}`, column: "need", issue, title: `run ${issue}`, run: { item: heldUp({ held_since: NOW - 95 * MIN }), held: "stuck" } });

const gone = vi.fn();
const issue = vi.fn();
const close = vi.fn();

function show(cards: FlowCard[], reach: ReachOf = () => undefined, factory?: Record<string, FactoryStatus>) {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const card of cards) columns[card.column].push(card);
  render(<HoldsView waiting={columns.next.filter((c) => c.blocked)} board={{ columns, offBoard: [] }} factory={factory} projects={projects} machines={[]} reachOf={reach} now={NOW} onGo={gone} onIssue={issue} onClose={close} />);
}

const holder = (number: number) => screen.getByRole("group", { name: `After #${number}` }).closest("li") as HTMLElement;

afterEach(() => {
  cleanup();
  forgetLabels();
  vi.resetAllMocks();
});

describe("the view of what holds work back", () => {
  it("says how much waits, how much of it a person can move, and what the ready ones wait for", () => {
    show([stuck(1), ready(5), ready(6), ready(2, [1]), ready(3, [2]), ready(4, [5])]);
    expect(screen.getByText("3 issues wait on 2 others")).toBeDefined();
    expect(screen.getByText("2 of them are behind something you can move")).toBeDefined();
    expect(screen.getByText("2 more wait on nothing but the factory: no run slot is free")).toBeDefined();
  });

  it("names the issue that holds back the most, and a press finds it in the list", () => {
    show([stuck(1), live(9, "building"), ready(2, [1]), ready(3, [9]), ready(4, [3])]);
    fireEvent.click(screen.getByRole("button", { name: "#9 holds back the most: 2" }));
    expect(document.activeElement?.textContent).toContain("run 9");
    expect(holder(9).contains(document.activeElement)).toBe(true);
  });

  it("says where each blocker is", () => {
    show([stuck(1), live(2, "building", { dead: true }), live(3, "gate", {}, { activity: "reviewing" }), live(4, "merge", {}, { conflict: true }), ready(5), ready(6), ready(7, [], { postponed: true }), ...[1, 2, 3, 4, 5, 6, 7, 99].map((by, at) => ready(20 + at, [by]))]);
    for (const [number, text] of [
      [1, "Stuck for 1h 35m"],
      [2, "Its session died"],
      [3, "Reviewing the pull request"],
      [4, "Ready for merge, but it conflicts"],
      [5, "Next to start"],
      [6, "Place 2 in the queue"],
      [7, "Postponed, so the factory skips it"],
      [99, "No card on the board"],
    ] as const)
      expect(holder(number).textContent).toContain(text);
    expect(within(holder(99)).getByRole("link", { name: "Open #99" }).getAttribute("href")).toBe("https://github.com/o/r/issues/99");
  });

  it("calls what a blocker on an offline machine was doing the last known", () => {
    show([live(3, "gate", {}, { activity: "reviewing" }), live(4, "building"), ready(5, [3]), ready(6, [4])], (card) => (card.issue === 3 ? { machine: "rack", offline: true } : undefined));
    expect(holder(3).textContent).toContain("Last known: Reviewing the pull request");
    expect(holder(4).textContent).not.toContain("Last known");
  });

  it("says how far past the project's usual time a blocker is", () => {
    show([live(3, "building", {}, { minutes_used: 171 }), live(4, "building", {}, { minutes_used: 75 }), ready(5, [3]), ready(6, [4])], undefined, { p1: { ...factoryStatus("p1", {}).p1, typical_minutes: 75 } });
    expect(holder(3).textContent).toContain("1h 36m past usual");
    expect(holder(4).textContent).not.toContain("past usual");
  });

  it("says how many can start at once when the rest wait on a longer chain or on something else too", () => {
    show([live(1, "building"), live(9, "building"), ready(2, [1]), ready(3, [2]), ready(4, [9, 1])]);
    expect(holder(1).textContent).toContain("1 can start as soon as it lands");
    expect(within(holder(1)).getByRole("button", { name: /issue 4 also after #9/ })).toBeDefined();
    expect(holder(9).textContent).toContain("None can start on this alone");
  });

  it("raises a queued blocker's priority and releases a postponed one", async () => {
    vi.mocked(setIssueLabels).mockResolvedValue(undefined);
    show([ready(1), ready(2), ready(3, [], { postponed: true }), ready(4, [1]), ready(5, [2]), ready(6, [3])]);
    expect(within(holder(1)).queryByRole("button", { name: /High priority/ })).toBeNull();
    fireEvent.click(within(holder(2)).getByRole("button", { name: "High priority for #2" }));
    fireEvent.click(within(holder(3)).getByRole("button", { name: "Release #3" }));
    await waitFor(() => expect(vi.mocked(setIssueLabels).mock.calls).toEqual([["p1", 2, { priority: "high" }], ["p1", 3, { postponed: false }]]));
  });

  it("shows why a label change was refused", async () => {
    vi.mocked(setIssueLabels).mockRejectedValue(new Error("no login for GitHub"));
    show([ready(1), ready(2), ready(5, [2])]);
    fireEvent.click(screen.getByRole("button", { name: "High priority for #2" }));
    expect((await screen.findByRole("alert")).textContent).toBe("no login for GitHub");
  });

  it("cuts a long list and opens the rest in place", () => {
    show([live(1, "building"), ...Array.from({ length: 12 }, (_, at) => ready(10 + at, [1]))]);
    const group = screen.getByRole("group", { name: "After #1" });
    expect(within(group).getAllByRole("button")).toHaveLength(8);
    fireEvent.click(within(group).getByRole("button", { name: "5 more" }));
    expect(within(group).getAllByRole("button")).toHaveLength(12);
  });

  it("names issues that wait on each other", () => {
    show([ready(2, [3]), ready(3, [2])]);
    const group = screen.getByRole("group", { name: "Wait on each other" });
    expect(within(group).getByRole("button", { name: /issue 2 after #3/ })).toBeDefined();
    expect(screen.getByText(/none can start until a link between them is removed/)).toBeDefined();
  });

  it("walks the blockers with J and K, and goes to a blocker's card or a blocked issue on a press", () => {
    show([live(1, "building"), live(2, "gate"), ready(3, [1]), ready(4, [2])]);
    const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
    press("j");
    expect(holder(1).contains(document.activeElement)).toBe(true);
    press("j");
    press("j");
    expect(holder(2).contains(document.activeElement)).toBe(true);
    press("k");
    fireEvent.click(document.activeElement!);
    expect(gone).toHaveBeenCalledWith("run 1");
    fireEvent.click(screen.getByRole("button", { name: /issue 4/ }));
    expect(issue).toHaveBeenCalledWith(expect.objectContaining({ key: "p1#4" }));
  });
});
