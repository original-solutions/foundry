import { describe, expect, it } from "vitest";
import { fleet, withFactory } from "./fleet";
import { needing, upNext } from "./needing";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";

const machines = fleet(
  [
    sample(ME, 1),
    sample(OTHER, 1),
    workspace(ME, "w1", "quiet one"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "idle"),
    workspace(ME, "w2", "busy one"),
    terminal(ME, "t2", "w2"),
    session(ME, "s2", "w2", "t2", "working"),
    workspace(OTHER, "w3", "asks"),
    terminal(OTHER, "t3", "w3"),
    session(OTHER, "s3", "w3", "t3", "working"),
    terminal(OTHER, "t4", "w3"),
    session(OTHER, "s4", "w3", "t4", "waiting_for_you"),
    workspace(ME, "w4", "setup broke"),
    terminal(ME, "t5", "w4", "exited", { exit_code: 2 }),
    workspace(ME, "w5", "also asks"),
    terminal(ME, "t6", "w5"),
    session(ME, "s6", "w5", "t6", "waiting_for_you"),
  ],
  settings({ machines: [] }),
);

describe("needing", () => {
  it("lists every terminal that needs a person, in the board's order, and nothing that works or rests", () => {
    expect(needing(machines).map((n) => [n.workspace, n.name, n.glyph])).toEqual([
      ["also asks", "opus", "waiting"],
      ["asks", "opus 2", "waiting"],
      ["setup broke", "shell", "failed"],
    ]);
  });
});

describe("needing and a gate's workspace made again for a Resume", () => {
  it("lists nothing of it, and still lists a person's workspace", () => {
    const waiting = (id: string, name: string) => [workspace(ME, id, name), terminal(ME, `t-${id}`, id), session(ME, `s-${id}`, id, `t-${id}`, "waiting_for_you")];
    const both = fleet([sample(ME, 1), ...waiting("w1", "gate #3001 · 1-1"), ...waiting("w2", "gate work")], settings({ machines: [] }));
    expect(needing(both).map((n) => n.workspace)).toEqual(["gate work"]);
  });
});

describe("needing and the factory", () => {
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fac 162"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "stuck"),
    workspace(ME, "w2", "fac 170"),
    terminal(ME, "t2", "w2"),
    session(ME, "s2", "w2", "t2", "finished"),
  ];

  it("has no entry for a held-up run none of whose terminals needs you, and skips a live run's", () => {
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { o__r__162__1: ["w1"] }, { o__r__170__1: { kind: "stuck", workspaces: ["w2"] } }));
    expect(needing(run)).toEqual([]);
  });

  it("says what the held-up run is stuck on, not that its session failed, with the whole reason beside it", () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const failed = [...records.slice(0, 3), session(ME, "s1", "w1", "t1", "failed")];
    const run = withFactory(fleet(failed, settings()), factoryStatus("p1", {}, { o__r__162__1: { kind: "stuck", workspaces: ["w1"], reason } }));
    const held = needing(run).find((n) => n.terminal === "t1");
    expect(held && [held.label, held.fullLabel]).toEqual(["Stuck · gate red: make check…", `Failed — Stuck · ${reason}`]);
  });

  it("names a stuck terminal of a held-up run in its queue with its own Stuck", () => {
    const both = [...records.slice(0, 3), session(ME, "s1", "w1", "t1", "failed"), terminal(ME, "t9", "w1"), session(ME, "s9", "w1", "t9", "stuck")];
    const run = withFactory(fleet(both, settings()), factoryStatus("p1", {}, { o__r__162__1: { kind: "stuck", workspaces: ["w1"], reason: "gate red" } }));
    const stuck = needing(run).find((n) => n.terminal === "t9");
    expect(stuck?.label).toBe("Stuck");
  });
});

describe("upNext", () => {
  it("from the board, offers the first that needs you and counts them all", () => {
    expect(upNext(machines)).toEqual({ next: expect.objectContaining({ terminal: "t6", workspace: "also asks", now: undefined }), others: 3 });
  });

  it("from one that needs you, offers the one after it and counts the others", () => {
    expect(upNext(machines, "t6")).toEqual({ next: expect.objectContaining({ terminal: "t4" }), others: 2 });
  });

  it("goes round from the last to the first, so pressing on walks them all", () => {
    expect(upNext(machines, "t5")?.next.terminal).toBe("t6");
  });

  it("from a terminal that needs nothing, offers the first that does", () => {
    expect(upNext(machines, "t2")).toEqual({ next: expect.objectContaining({ terminal: "t6" }), others: 3 });
  });

  it("offers nothing when only the open terminal needs you, or nothing does", () => {
    const one = fleet([workspace(ME, "w1", "asks"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")], settings());
    expect(upNext(one, "t1")).toBeUndefined();
    const none = fleet([workspace(ME, "w1", "busy"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")], settings());
    expect(upNext(none)).toBeUndefined();
  });
});

describe("needing and dismissed cards", () => {
  const waits = (state: "waiting_for_you" | "working" = "waiting_for_you", since = 5) =>
    fleet(
      [
        sample(ME, 1),
        workspace(ME, "w1", "asks"),
        terminal(ME, "t1", "w1"),
        session(ME, "s1", "w1", "t1", state, { since }),
        workspace(ME, "w2", "also asks"),
        terminal(ME, "t2", "w2"),
        session(ME, "s2", "w2", "t2", "waiting_for_you", { since: 5 }),
      ],
      settings(),
    );
  const terminals = (machines: ReturnType<typeof fleet>, dismissed: string[]) => needing(machines, dismissed).map((n) => n.terminal);

  it("leaves out a dismissed session until it waits again", () => {
    expect(terminals(waits(), []).sort()).toEqual(["t1", "t2"]);
    expect(terminals(waits(), ["session_waiting:s1@5"])).toEqual(["t2"]);
    expect(terminals(waits("waiting_for_you", 6), ["session_waiting:s1@5"]).sort()).toEqual(["t1", "t2"]);
  });

  it("never jumps to a dismissed session, and counts only the others", () => {
    expect(upNext(waits(), "t2", ["session_waiting:s1@5"])).toBeUndefined();
    expect(upNext(waits(), undefined, ["session_waiting:s1@5"])).toMatchObject({ next: { terminal: "t2" }, others: 1 });
  });

  it("leaves out a dismissed failed setup, and no other shell that failed", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "set up", { setup: "t1" }),
      terminal(ME, "t1", "w1", "exited", { exit_code: 1 }),
      terminal(ME, "t2", "w1", "exited", { exit_code: 1 }),
      workspace(ME, "w2", "also set up", { setup: "t3" }),
      terminal(ME, "t3", "w2", "exited", { exit_code: 1 }),
    ];
    const machines = fleet(records, settings());
    const all = terminals(machines, []);
    expect(all).toEqual(expect.arrayContaining(["t1", "t3"]));
    expect(terminals(machines, ["setup_failed:w1"])).toEqual(all.filter((t) => t !== "t1"));
    expect(upNext(machines, undefined, ["setup_failed:w1", "setup_failed:w2"])?.next.terminal).toBe("t2");
  });

  it("leaves out a held run's sessions while its card is dismissed, and only for that hold", () => {
    const RUN = "o__r__162__1";
    const records = [sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "stuck", { since: 3 })];
    const held = (held_since: number) => withFactory(fleet(records, settings()), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"], held_since } }));
    expect(terminals(held(5), [])).toEqual(["t1"]);
    expect(terminals(held(5), ["session_stuck:s1@3"])).toEqual(["t1"]);
    expect(terminals(held(5), [`run_stuck:${RUN}@5`])).toEqual([]);
    expect(terminals(held(6), [`run_stuck:${RUN}@5`])).toEqual(["t1"]);
  });
});
