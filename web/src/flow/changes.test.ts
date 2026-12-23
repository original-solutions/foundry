import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import type { FactoryStatus } from "../api";
import { factoryStatus } from "../test-fixtures";
import { changesNow, compare, lookAt, LOOK_KEY, observe, type Scene, sceneOf, useCardChange, useChanges } from "./changes";
import type { Column, FlowBoard, FlowCard } from "./place";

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

const status = (finished: FactoryStatus["finished"]): Record<string, FactoryStatus> => ({ p1: { ...factoryStatus("p1", {}).p1, finished } });

const scene = (cards: FlowCard[], statuses?: Record<string, FactoryStatus>): Scene => sceneOf(board(...cards), statuses, (c) => c.title);

const run = (issue: number, column: Column, extra: Partial<FlowCard> = {}) => card(`o__r__${issue}__1`, column, { issue, ...extra });
const ready = (issue: number, extra: Partial<FlowCard> = {}) => card(`p1#${issue}`, "next", { kind: "ready", issue, ...extra });

const told = (was: FlowCard[], now: FlowCard[], statuses?: Record<string, FactoryStatus>) => compare(scene(was).cards, scene(now, statuses)).map(({ id, from, to, tag }) => [id, from, to, tag]);

describe("compare", () => {
  it("says nothing about a card that stayed where it was", () => {
    expect(told([run(1, "building")], [run(1, "building")])).toEqual([]);
  });

  it("names the column a card came from, and calls a card it never saw new", () => {
    expect(told([run(1, "building")], [run(1, "gate"), run(2, "building")])).toEqual([
      ["p1#1", "building", "gate", "from Building"],
      ["p1#2", undefined, "building", "new"],
    ]);
  });

  it("follows an issue from its ready entry to its run, and to a later attempt", () => {
    expect(told([ready(1)], [run(1, "building")])).toEqual([["p1#1", "next", "building", "from Up next"]]);
    expect(told([run(1, "building")], [card("o__r__1__2", "building", { issue: 1 })])).toEqual([]);
  });

  it.each([
    [ready(1, { blocked: true }), ready(1), "next", "unblocked"],
    [ready(1), ready(1, { blocked: true }), "blocked", "now blocked"],
    [run(1, "building"), run(1, "building", { dead: true }), "dead", "session died"],
    [run(1, "building", { dead: true }), run(1, "building"), "building", "running again"],
    [run(1, "merge"), run(1, "merge", { run: { item: { conflict: true } } } as Partial<FlowCard>), "conflict", "now conflicts"],
    [run(1, "merge", { run: { item: { conflict: true } } } as Partial<FlowCard>), run(1, "merge"), "merge", "conflict cleared"],
  ])("says what changed on a card that stayed in its column (%#)", (was, now, to, tag) => {
    expect(told([was], [now]).map(([, , at, words]) => [at, words])).toEqual([[to, tag]]);
  });

  it("names a card that left by how its pull request ended, or only says it left", () => {
    const ended = (issue: number, pr_end: "merged" | "closed" | null) => ({ run: `o__r__${issue}__1`, title: "", outcome: "pr-open" as const, pr_end, pr_url: null });
    const were = [run(1, "merge"), run(2, "merge"), run(3, "merge"), run(4, "building")];
    expect(told(were, [], status([ended(1, "merged"), ended(2, "closed"), ended(3, null)])).map(([id, , to]) => [id, to])).toEqual([
      ["p1#1", "merged"],
      ["p1#2", "closed"],
      ["p1#4", "gone"],
      ["p1#3", "gone"],
    ]);
  });

  it("lists what needs a person first and what left last, whatever order the board drew them in", () => {
    const were = [run(1, "building"), run(2, "gate"), run(3, "building"), run(4, "merge")];
    const now = [run(1, "gate"), run(2, "merge"), run(3, "need")];
    expect(told(were, now).map(([, , to]) => to)).toEqual(["need", "merge", "gate", "gone"]);
  });
});

const lookAtAll = (at: number) => lookAt(ids(), at, true);
const ids = () => changesNow().changes.map((c) => c.id);

describe("the last look", () => {
  beforeEach(() => {
    localStorage.clear();
    observe(scene([]), 0);
    lookAtAll(0);
    localStorage.clear();
  });

  it("takes the first board it sees as looked at", () => {
    observe(scene([run(1, "building")]), 1000);
    expect(ids()).toEqual([]);
    expect(localStorage.getItem(LOOK_KEY)).not.toBeNull();
  });

  it("dates the changes from the last time the board was as you left it", () => {
    observe(scene([run(1, "building")]), 1000);
    observe(scene([run(1, "building")]), 90_000);
    observe(scene([run(1, "gate")]), 120_000);
    observe(scene([run(1, "gate"), run(2, "need")]), 150_000);
    expect(ids()).toEqual(["p1#2", "p1#1"]);
    expect(changesNow().since).toBe(90_000);
  });

  it("drops a change that undoes itself", () => {
    observe(scene([run(1, "building")]), 1000);
    observe(scene([run(1, "need")]), 2000);
    observe(scene([run(1, "building")]), 3000);
    expect(ids()).toEqual([]);
  });

  it("clears one card, then the rest, and counts the next move from there", () => {
    observe(scene([run(1, "building"), run(2, "merge")]), 1000);
    observe(scene([run(1, "gate")]), 2000);
    lookAt(["p1#1"], 3000);
    expect(ids()).toEqual(["p1#2"]);
    lookAtAll(4000);
    expect(ids()).toEqual([]);
    observe(scene([run(1, "merge")]), 5000);
    expect(changesNow()).toMatchObject({ since: 4000, changes: [{ id: "p1#1", from: "gate", to: "merge" }] });
  });

  it("remembers the one change just looked at, until the next look", () => {
    const justSeen = () => [1, 2, 3].filter((n) => renderHook(() => useCardChange(run(n, "gate"))).result.current?.seen).map((n) => `p1#${n}`);
    observe(scene([run(1, "building"), run(2, "building"), run(3, "building")]), 1000);
    observe(scene([run(1, "gate"), run(2, "gate"), run(3, "gate")]), 2000);
    lookAt(["p1#1"], 3000);
    expect(justSeen()).toEqual(["p1#1"]);
    lookAt(["p1#2"], 3000);
    expect(justSeen()).toEqual(["p1#2"]);
    lookAt(["p1#1"], 3000);
    expect(justSeen()).toEqual(["p1#2"]);
    lookAtAll(4000);
    expect(justSeen()).toEqual([]);
  });

  it("keeps the same snapshot while nothing it shows has changed", () => {
    observe(scene([run(1, "building")]), 1000);
    observe(scene([run(1, "gate")]), 2000);
    const was = changesNow();
    observe(scene([run(1, "gate")]), 3000);
    expect(changesNow()).toBe(was);
  });

  it("starts again from a stored look it cannot read", () => {
    localStorage.setItem(LOOK_KEY, '{"at":"soon"}');
    observe(scene([run(1, "building")]), 1000);
    expect(ids()).toEqual([]);
  });

  it("takes the look another tab keeps, and leaves every other key alone", () => {
    observe(scene([run(1, "building")]), 1000);
    const { result, unmount } = renderHook(() => useChanges());
    act(() => observe(scene([run(1, "gate")]), 2000));
    expect(result.current.changes).toHaveLength(1);
    const here = localStorage.getItem(LOOK_KEY)!;
    const there = JSON.stringify({ at: 3000, cards: scene([run(1, "gate")]).cards });
    localStorage.setItem(LOOK_KEY, there);
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: "foundry.other" })));
    expect(result.current.changes).toHaveLength(1);
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: LOOK_KEY })));
    expect(result.current).toMatchObject({ changes: [] });
    unmount();
    localStorage.setItem(LOOK_KEY, here);
    act(() => void window.dispatchEvent(new StorageEvent("storage", { key: LOOK_KEY })));
    expect(changesNow().changes).toEqual([]);
  });

  it("does not take a machine that dropped out of sight for a change in its runs", () => {
    const away = (cards: FlowCard[]) => sceneOf(board(...cards), undefined, (c) => c.title, () => true);
    observe(scene([run(1, "building", { dead: true })]), 1000);
    observe(away([run(1, "building")]), 90_000);
    expect(changesNow().changes).toEqual([]);
    observe(scene([run(1, "building", { dead: true })]), 200_000);
    expect(changesNow().changes).toEqual([]);
    observe(away([run(1, "gate")]), 210_000);
    expect(changesNow().changes.map((c) => c.tag)).toEqual(["from Building"]);
  });

  describe("a project whose factory is not heard from", () => {
    const unheard = (...cards: FlowCard[]) => sceneOf(board(...cards), undefined, (c) => c.title, undefined, ["p1"]);
    const other = (column: Column) => card("o__s__9__1", column, { issue: 9, project: "p2" });

    it("keeps its last places, while the other projects' changes still show", () => {
      observe(scene([run(1, "building"), other("building")]), 1000);
      observe(unheard(run(2, "need"), other("gate")), 90_000);
      expect(changesNow().changes.map(({ id, tag }) => [id, tag])).toEqual([["p2#9", "from Building"]]);
      lookAtAll(91_000);
      observe(unheard(other("gate")), 200_000);
      observe(scene([run(1, "building"), other("gate")]), 210_000);
      expect(changesNow().changes).toEqual([]);
      observe(scene([run(1, "merge"), other("gate")]), 220_000);
      expect(changesNow().changes.map(({ id, tag }) => [id, tag])).toEqual([["p1#1", "from Building"]]);
    });

    it("holds no other project up on a first visit, and takes its runs as looked at when they come", () => {
      observe(unheard(other("building")), 1000);
      observe(unheard(other("gate")), 2000);
      expect(ids()).toEqual(["p2#9"]);
      lookAtAll(3000);
      observe(unheard(other("gate")), 90_000);
      observe(scene([run(1, "building"), other("gate")]), 91_000);
      expect(ids()).toEqual([]);
      observe(scene([run(1, "merge"), run(2, "building"), other("gate")]), 92_000);
      expect(ids()).toEqual(["p1#1", "p1#2"]);
    });

    it("compares its hand-made workspaces as always, but not one a run made", () => {
      const made = (key: string, column: Column, factory?: { run: string }) => card(key, column, { kind: "manual", workspaces: [{ workspace: { id: key, name: key, branch: key, base: "main", project: "demo", projectId: "p1", sessions: [], shells: [], ...(factory && { factory }) }, machine: {} }] as never });
      observe(scene([made("mine", "building"), made("old", "building"), run(1, "building")]), 1000);
      observe(unheard(made("mine", "need"), made("w1", "building", { run: "o__r__1__1" })), 2000);
      expect(changesNow().changes.map(({ id, tag }) => [id, tag])).toEqual([
        ["mine", "from Building"],
        ["old", "from Building"],
      ]);
    });
  });
});
