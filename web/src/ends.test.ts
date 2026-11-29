import { describe, expect, it } from "vitest";
import { archivesAtOnce, endOf, ended, nothingRuns } from "./ends";
import { fleet } from "./fleet";
import type { Glyph } from "./labels";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

describe("endOf", () => {
  it("ends what still runs, after asking, and clears what already ended, at once", () => {
    const end: Glyph[] = ["starting", "working", "waiting", "ready", "stuck"];
    const clear: Glyph[] = ["done", "failed"];
    for (const glyph of end) expect(endOf(glyph)).toBe("end");
    for (const glyph of clear) expect(endOf(glyph)).toBe("clear");
  });

  it("offers nothing for a terminal whose machine cannot be reached", () => {
    expect(endOf("away")).toBeUndefined();
  });
});

describe("ended", () => {
  it("lists a workspace's terminals that only keep their final screen, sessions first", () => {
    const records = [
      sample(ME, 1),
      workspace(ME, "w1", "a"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "idle"),
      terminal(ME, "t2", "w1", "exited", { exit_code: 1 }),
      session(ME, "s2", "w1", "t2", "failed"),
      terminal(ME, "t3", "w1", "exited", { exit_code: 0 }),
      terminal(ME, "t4", "w1", "running"),
      terminal(ME, "t5", "w1", "unreachable"),
    ];
    const [w] = fleet(records, settings())[0].workspaces;
    expect(ended(w)).toEqual(["t2", "t3"]);
  });
});

describe("nothingRuns", () => {
  const of = (...terminals: ReturnType<typeof terminal>[]) => fleet([sample(ME, 1), workspace(ME, "w1", "a"), ...terminals], settings())[0].workspaces[0];

  it("is true with no terminals, or only ended ones", () => {
    expect(nothingRuns(of())).toBe(true);
    expect(nothingRuns(of(terminal(ME, "t1", "w1", "exited", { exit_code: 0 }), terminal(ME, "t2", "w1", "exited", { exit_code: 1 })))).toBe(true);
  });

  it("is false when one terminal still runs beside an ended one", () => {
    expect(nothingRuns(of(terminal(ME, "t1", "w1", "exited", { exit_code: 0 }), terminal(ME, "t2", "w1", "running")))).toBe(false);
  });

  it("is false when a terminal's machine cannot be reached, since it may still run", () => {
    expect(nothingRuns(of(terminal(ME, "t1", "w1", "exited", { exit_code: 0 }), terminal(ME, "t2", "w1", "unreachable")))).toBe(false);
  });
});

describe("archivesAtOnce", () => {
  const empty = fleet([sample(ME, 1), workspace(ME, "w1", "a")], settings())[0].workspaces[0];

  it("archives an idle workspace the factory lets go at once, on the daemon's live word", () => {
    expect(archivesAtOnce(empty, false)).toBe(true);
    expect(archivesAtOnce({ ...empty, factory: { run: "o__r__170__1", held: "stuck" } }, false)).toBe(true);
  });

  it("asks first on a stale fleet, for a live run's workspace, before the factory status is known, and while something runs", () => {
    expect(archivesAtOnce(empty, true)).toBe(false);
    expect(archivesAtOnce({ ...empty, factory: { run: "o__r__162__1", step: "building" } }, false)).toBe(false);
    expect(archivesAtOnce({ ...empty, statusUnknown: true }, false)).toBe(false);
    const busy = fleet([sample(ME, 1), workspace(ME, "w1", "a"), terminal(ME, "t1", "w1", "running")], settings())[0].workspaces[0];
    expect(archivesAtOnce(busy, false)).toBe(false);
  });
});
