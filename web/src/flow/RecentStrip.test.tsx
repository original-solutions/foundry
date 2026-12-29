import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus } from "../api";
import { factoryStatus } from "../test-fixtures";
import type { Column, FlowBoard, FlowCard } from "./place";
import { recordViewed } from "./recent";
import { RecentStrip } from "./RecentStrip";

const card = (key: string, column: Column, extra: Partial<FlowCard> = {}): FlowCard => ({
  key,
  kind: "run",
  column,
  project: "p1",
  title: `title ${key}`,
  workspaces: [],
  terminals: [],
  items: [],
  feedbackWaiting: false,
  dead: false,
  waitsForGateSlot: false,
  blocked: false,
  ...extra,
});

const board = (...cards: FlowCard[]): FlowBoard => {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const one of cards) columns[one.column].push(one);
  return { columns, offBoard: [] };
};

const run = (issue: number, column: Column = "building", title = `job ${issue}`) => card(`o__r__${issue}__1`, column, { issue, title });
const ended = (issue: number, pr_end: "merged" | "closed"): Record<string, FactoryStatus> => ({
  p1: { ...factoryStatus("p1", {}).p1, finished: [{ run: `o__r__${issue}__1`, title: "", outcome: "pr-open", pr_end, pr_url: null }] },
});
const record = (...cards: FlowCard[]) => cards.forEach((one) => recordViewed(one, one.title));

const strip = () => screen.getByRole("region", { name: "Recently viewed" });
const pills = () => within(strip()).getAllByRole("listitem");
const texts = () => pills().map((pill) => pill.textContent?.replace(/\s+/g, " ").trim());

function show(over: Partial<Parameters<typeof RecentStrip>[0]> = {}) {
  const props = { board: board(), statuses: {}, settled: true, current: undefined, onOpen: vi.fn(), onLead: vi.fn(), onLost: vi.fn(), ...over };
  const view = render(<RecentStrip {...props} />);
  return { ...props, ...view, again: (more: Partial<typeof props>) => view.rerender(<RecentStrip {...props} {...more} />) };
}

beforeEach(() => localStorage.clear());

describe("the recently viewed strip", () => {
  it("draws nothing until a card was viewed", () => {
    const { container } = show();
    expect(container.innerHTML).toBe("");
  });

  it("shows the cards in one row, the last viewed first, each with its live stage", () => {
    const cards = [run(1, "need"), run(2, "next"), run(3, "building"), run(4, "gate"), run(5, "merge")];
    record(...cards);
    show({ board: board(...cards) });
    expect(within(strip()).getByText("RECENT")).toBeTruthy();
    expect(texts()).toEqual(["#5 job 5 Ready for merge", "#4 job 4 Gate", "#3 job 3 Building", "#2 job 2 Up next", "#1 job 1 Need you"]);
    const dots = pills().map((pill) => pill.querySelector("[data-stage-dot]")?.className);
    expect(dots.map((look) => /bg-\(--flow-\w+\)/.exec(look ?? "")?.[0])).toEqual(["bg-(--flow-ok)", "bg-(--flow-warn)", "bg-(--flow-accent)", "bg-(--flow-muted)", "bg-(--flow-accent)"]);
  });

  it("names a card with no issue by its workspace, and says a shared name once", () => {
    const at = (title?: string) => [{ workspace: { id: "w1", name: "calm-otter", sessions: title === undefined ? [] : [{ id: "t1", title }] } as unknown as FlowCard["workspaces"][number]["workspace"] }];
    const named = card("w1", "building", { kind: "manual", workspaces: at("Fix the login"), lead: { kind: "session", terminal: "t1", session: "t1", state: "working", workspace: "w1" } });
    const same = card("w2", "building", { kind: "manual", workspaces: at() });
    record(named, same);
    show({ board: board(named, same) });
    expect(texts()).toEqual(["calm-otter Building", "calm-otter Fix the login Building"]);
  });

  it("follows the card's live title and stage, and says where it moved from", () => {
    record(run(1, "building", "old name"));
    const { again } = show({ board: board(run(1, "building", "old name")) });
    expect(texts()).toEqual(["#1 old name Building"]);
    again({ board: board(run(1, "gate", "new name")) });
    expect(texts()).toEqual(["#1 new name Gate from Building"]);
  });

  it("opens a live pill on a click and leaves the order alone", () => {
    record(run(1), run(2));
    const { onOpen, onLead } = show({ board: board(run(1), run(2)) });
    fireEvent.click(within(pills()[1]).getByRole("button"));
    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ key: "o__r__1__1" }));
    expect(onLead).not.toHaveBeenCalled();
    expect(texts()).toEqual(["#2 job 2 Building", "#1 job 1 Building"]);
  });

  it.each(["metaKey", "ctrlKey"])("promotes a live pill and opens its terminal on a click with %s", (held) => {
    record(run(1), run(2));
    const { onOpen, onLead } = show({ board: board(run(1), run(2)) });
    fireEvent.click(within(pills()[1]).getByRole("button"), { [held]: true });
    expect(onLead).toHaveBeenCalledWith(expect.objectContaining({ key: "o__r__1__1" }));
    expect(onOpen).not.toHaveBeenCalled();
    expect(texts()).toEqual(["#1 job 1 Building", "#2 job 2 Building"]);
  });

  it("marks the card that is open", () => {
    record(run(1), run(2));
    show({ board: board(run(1), run(2)), current: "p1#1" });
    expect(pills().map((pill) => within(pill).getByRole("button").getAttribute("aria-current"))).toEqual([null, "true"]);
  });

  it("draws nothing while its only pill is the live card that is open", () => {
    record(run(1));
    const { again, container } = show({ board: board(run(1)), current: "p1#1" });
    expect(container.innerHTML).toBe("");
    again({ board: board(run(1), run(2)), current: "p1#2" });
    expect(texts()).toEqual(["#1 job 1 Building"]);
    again({ board: board(run(1)), current: undefined });
    expect(texts()).toEqual(["#1 job 1 Building"]);
  });

  it("shows an ended card on its own, and beside the card that is open", () => {
    record(run(1));
    const { again } = show({ board: board(), statuses: ended(1, "merged"), current: "p1#1" });
    expect(texts()).toEqual(["#1 job 1 Merged"]);
    record(run(2));
    again({ board: board(run(2)), statuses: ended(1, "merged"), current: "p1#2" });
    expect(texts()).toEqual(["#2 job 2 Building", "#1 job 1 Merged"]);
  });

  it("dims a card that left the board, says how it ended, and lets it be dismissed", () => {
    record(run(1), run(2), run(3), run(4));
    const { onOpen, onLost } = show({ board: board(run(4)), statuses: { ...ended(1, "merged"), p2: { ...ended(2, "closed").p1, project: "p1" } } });
    expect(texts()).toEqual(["#4 job 4 Building", "#3 job 3 Gone", "#2 job 2 Closed", "#1 job 1 Merged"]);
    expect(pills().map((pill) => pill.hasAttribute("data-ended"))).toEqual([false, true, true, true]);
    expect(within(pills()[1]).getAllByRole("button")).toHaveLength(1);
    fireEvent.click(within(strip()).getByRole("button", { name: "Dismiss job 2 from recently viewed" }));
    expect(texts()).toEqual(["#4 job 4 Building", "#3 job 3 Gone", "#1 job 1 Merged"]);
    expect(onOpen).not.toHaveBeenCalled();
    expect(onLost).toHaveBeenCalledTimes(1);
  });

  it("does not call a card gone before the factory has answered", () => {
    record(run(1), run(2));
    const { again, container } = show({ board: board(), statuses: undefined, settled: false });
    expect(container.innerHTML).toBe("");
    again({ board: board(run(1)), settled: false });
    expect(texts()).toEqual(["#1 job 1 Building"]);
    again({ board: board(run(1)), settled: true });
    expect(texts()).toEqual(["#2 job 2 Gone", "#1 job 1 Building"]);
  });

  it("clears every card", () => {
    record(run(1), run(2));
    const { container, onLost } = show({ board: board(run(1)) });
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Clear recently viewed" }));
    expect(container.innerHTML).toBe("");
    expect(onLost).toHaveBeenCalledTimes(1);
  });
});
