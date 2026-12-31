import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus } from "../api";
import { factoryStatus } from "../test-fixtures";
import type { Column, FlowBoard, FlowCard, FlowTerminal } from "./place";
import { clearRecent, dismissRecent, findCardForTerminal, promoteRecent, RECENT_KEY, recordViewed, resolveRecent, useRecent } from "./recent";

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

const run = (issue: number, column: Column = "building", extra: Partial<FlowCard> = {}) => card(`o__r__${issue}__1`, column, { issue, ...extra });
const ready = (issue: number) => card(`p1#${issue}`, "next", { kind: "ready", issue });
const shell = (terminal: string, workspace: string): FlowTerminal => ({ kind: "shell", terminal, state: "running", exitCode: null, workspace });

const ids = () => renderHook(() => useRecent()).result.current.map((entry) => entry.id);
const record = (...cards: FlowCard[]) => cards.forEach((one) => recordViewed(one, one.title));
const saved = () => JSON.parse(localStorage.getItem(RECENT_KEY) ?? "null") as unknown;

beforeEach(() => localStorage.clear());

describe("the recently viewed stack", () => {
  it("puts the card viewed last first, once per issue, with the stage it was viewed in", () => {
    record(run(1), run(2), run(1, "gate"));
    const { result } = renderHook(() => useRecent());
    expect(result.current).toEqual([
      { key: "o__r__1__1", id: "p1#1", title: "title o__r__1__1", viewedColumn: "gate", project: "p1", issue: 1 },
      { key: "o__r__2__1", id: "p1#2", title: "title o__r__2__1", viewedColumn: "building", project: "p1", issue: 2 },
    ]);
  });

  it("takes an issue's ready entry and its run as one card", () => {
    record(ready(1), run(2), run(1));
    expect(renderHook(() => useRecent()).result.current.map(({ id, key }) => [id, key])).toEqual([
      ["p1#1", "o__r__1__1"],
      ["p1#2", "o__r__2__1"],
    ]);
  });

  it("keeps a card of a prefixed key apart from the same number", () => {
    record(run(1), card("o__r__ISS-1__1", "building", { issue: "ISS-1" }));
    expect(ids()).toEqual(["p1#ISS-1", "p1#1"]);
    expect(renderHook(() => useRecent()).result.current[0].issue).toBe("ISS-1");
  });

  it("keeps the last eight", () => {
    record(...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((issue) => run(issue)));
    expect(ids()).toEqual([9, 8, 7, 6, 5, 4, 3, 2].map((issue) => `p1#${issue}`));
    expect(saved()).toHaveLength(8);
  });

  it("promotes a card to the front and leaves the stage it was viewed in", () => {
    record(run(1), run(2), run(3));
    act(() => promoteRecent("p1#1"));
    expect(ids()).toEqual(["p1#1", "p1#3", "p1#2"]);
    act(() => promoteRecent("p1#99"));
    expect(ids()).toEqual(["p1#1", "p1#3", "p1#2"]);
  });

  it("dismisses one card and clears them all", () => {
    record(run(1), run(2), run(3));
    act(() => dismissRecent("p1#2"));
    expect(ids()).toEqual(["p1#3", "p1#1"]);
    act(() => clearRecent());
    expect(ids()).toEqual([]);
    expect(localStorage.getItem(RECENT_KEY)).toBeNull();
  });

  it("tells every reader of a change here, and says nothing when a view changes nothing", () => {
    let renders = 0;
    const { result } = renderHook(() => {
      renders += 1;
      return useRecent();
    });
    act(() => record(run(1)));
    expect(result.current).toHaveLength(1);
    const before = renders;
    act(() => record(run(1)));
    act(() => promoteRecent("p1#1"));
    expect(renders).toBe(before);
  });

  it("follows another tab, and only while something reads it", () => {
    const { result, unmount } = renderHook(() => useRecent());
    localStorage.setItem(RECENT_KEY, JSON.stringify([{ key: "k", id: "p1#7", title: "seven", viewedColumn: "need" }]));
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: "foundry.other" })));
    expect(result.current).toEqual([]);
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: RECENT_KEY })));
    expect(result.current.map((entry) => entry.id)).toEqual(["p1#7"]);
    localStorage.clear();
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: null })));
    expect(result.current).toEqual([]);
    const removed = vi.spyOn(window, "removeEventListener");
    unmount();
    expect(removed).toHaveBeenCalledWith("storage", expect.any(Function));
    removed.mockRestore();
  });

  it("is empty after the storage is cleared", () => {
    record(run(1));
    expect(ids()).toEqual(["p1#1"]);
    localStorage.clear();
    expect(ids()).toEqual([]);
    record(run(2));
    expect(ids()).toEqual(["p1#2"]);
  });

  it("drops what it cannot read", () => {
    const good = { key: "k", id: "p1#7", title: "seven", viewedColumn: "need" };
    for (const text of ["not json", "{}", "null", "3"]) {
      localStorage.setItem(RECENT_KEY, text);
      expect(ids()).toEqual([]);
    }
    localStorage.setItem(RECENT_KEY, JSON.stringify([null, 1, { ...good, viewedColumn: "nowhere" }, { ...good, title: 4 }, { ...good, key: undefined }, { ...good, issue: "x" }, good]));
    expect(renderHook(() => useRecent()).result.current).toEqual([good]);
  });

  it("keeps the stack in this tab when the browser refuses to store it", () => {
    const refused = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    record(run(1), run(2));
    expect(ids()).toEqual(["p1#2", "p1#1"]);
    refused.mockRestore();
    clearRecent();
    expect(ids()).toEqual([]);
  });
});

describe("the card a terminal belongs to", () => {
  it("is the card that lists the terminal, before one that only shares its workspace", () => {
    const shares = run(1, "need", { workspaces: [{ workspace: { id: "w1" } as FlowCard["workspaces"][number]["workspace"] }] });
    const lists = run(2, "gate", { terminals: [shell("t1", "w1")] });
    expect(findCardForTerminal(board(shares, lists), "t1", "w1")).toBe(lists);
    expect(findCardForTerminal(board(shares, lists), "t9", "w1")).toBe(shares);
  });

  it("finds a council seat's terminal, and a workspace only a terminal names", () => {
    const seated = run(1, "gate", { shadows: [{ number: 1, workspace: "w5", seats: [shell("seat", "w5")], top: "idle" }] as unknown as FlowCard["shadows"] });
    const other = run(2, "building", { terminals: [shell("t2", "w2")] });
    expect(findCardForTerminal(board(seated, other), "seat", undefined)).toBe(seated);
    expect(findCardForTerminal(board(seated, other), "t9", "w5")).toBe(seated);
    expect(findCardForTerminal(board(seated, other), "t9", "w2")).toBe(other);
  });

  it("is nothing when no card matches", () => {
    expect(findCardForTerminal(board(run(1)), "t1", "w1")).toBeUndefined();
    expect(findCardForTerminal(board(run(1)), undefined, undefined)).toBeUndefined();
  });
});

describe("resolving what was viewed", () => {
  const entries = (...cards: FlowCard[]) => {
    localStorage.clear();
    record(...cards);
    return renderHook(() => useRecent()).result.current;
  };
  const finished = (issue: number, pr_end: "merged" | "closed"): Record<string, FactoryStatus> => ({
    p1: { ...factoryStatus("p1", {}).p1, finished: [{ run: `o__r__${issue}__1`, title: "", outcome: "pr-open", pr_end, pr_url: null }] },
  });

  it("gives the live card, and where it moved from only when it moved", () => {
    const [here] = resolveRecent(entries(run(1)), board(run(1)), {});
    expect(here).toMatchObject({ card: { key: "o__r__1__1", column: "building" } });
    expect(here).not.toHaveProperty("movedFrom");
    expect(resolveRecent(entries(run(1)), board(run(1, "gate")), {})[0]).toMatchObject({ card: { column: "gate" }, movedFrom: "building" });
  });

  it("follows an issue across a key change", () => {
    const [moved] = resolveRecent(entries(ready(1)), board(run(1)), {});
    expect(moved).toMatchObject({ card: { key: "o__r__1__1" }, movedFrom: "next" });
  });

  it("says how a card off the board ended", () => {
    expect(resolveRecent(entries(run(1)), board(), finished(1, "merged"))[0]).toMatchObject({ ended: "merged" });
    expect(resolveRecent(entries(run(1)), board(), finished(1, "closed"))[0]).toMatchObject({ ended: "closed" });
    expect(resolveRecent(entries(run(1)), board(), finished(2, "merged"))[0]).toMatchObject({ ended: "gone" });
    expect(resolveRecent(entries(run(1)), board(), undefined)[0]).toMatchObject({ ended: "gone" });
  });

  it("shows a card still on the board as live though an earlier run of its issue ended", () => {
    expect(resolveRecent(entries(run(1)), board(run(1)), finished(1, "closed"))[0]).toHaveProperty("card");
  });
});
