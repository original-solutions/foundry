import { describe, expect, it } from "vitest";
import type { AnyRecord, SessionState } from "./api";
import { alertsFor, favicon, pulse, rippleFrames, tabTitle } from "./alerts";
import { fleet, withFactory } from "./fleet";
import { urgency } from "./labels";
import { glyphColour, shapes } from "./StateGlyph";
import { factoryStatus, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

/** One workspace "tidy" with one opus session in `state`, plus whatever `more` adds. */
function world(state: SessionState, more: AnyRecord[] = []) {
  return fleet([sample(ME, 1), workspace(ME, "w1", "tidy"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", state), ...more], settings());
}

describe("alertsFor", () => {
  it("raises nothing on first sight, and remembers every session's state", () => {
    const { alerts, seen } = alertsFor(undefined, world("waiting_for_you"));
    expect(alerts).toEqual([]);
    expect(seen.get("s1")).toEqual({ state: "waiting_for_you", tended: false });
  });

  it("says a session finished its turn when it goes from working to idle", () => {
    const { seen } = alertsFor(undefined, world("working"));
    const { alerts } = alertsFor(seen, world("idle"));
    expect(alerts).toEqual([{ terminal: "t1", tag: "s1", glyph: "ready", title: "tidy", body: "opus finished its turn" }]);
  });

  it("stays quiet when a session goes idle from anything but working, or keeps its state", () => {
    for (const from of ["starting", "idle", "unreachable"] as const) {
      const { seen } = alertsFor(undefined, world(from));
      expect(alertsFor(seen, world("idle")).alerts).toEqual([]);
    }
    const { seen } = alertsFor(undefined, world("working"));
    expect(alertsFor(seen, world("working")).alerts).toEqual([]);
  });

  it("raises waiting, stuck and failed each time a session enters them", () => {
    const cases = [
      ["waiting_for_you", "waiting", "opus is waiting for you"],
      ["stuck", "stuck", "opus is stuck: no output for 10 minutes"],
      ["failed", "failed", "opus failed"],
    ] as const;
    for (const [state, glyph, body] of cases) {
      const { seen } = alertsFor(undefined, world("working"));
      expect(alertsFor(seen, world(state)).alerts).toEqual([{ terminal: "t1", tag: "s1", glyph, title: "tidy", body }]);
    }
  });

  it("raises a session that shows up already needing you, but not one that shows up quiet", () => {
    const { seen } = alertsFor(undefined, world("idle"));
    const later = world("idle", [terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", "waiting_for_you", { model: "sonnet" }), terminal(ME, "t3", "w1"), session(ME, "s3", "w1", "t3", "idle")]);
    expect(alertsFor(seen, later).alerts.map((a) => a.body)).toEqual(["sonnet is waiting for you"]);
  });

  it("names the session as the sidebar does, so one of two opus sessions says which", () => {
    const two = (state: SessionState) => world("idle", [terminal(ME, "t2", "w1", "running", { version: 2 }), session(ME, "s2", "w1", "t2", state)]);
    const { seen } = alertsFor(undefined, two("working"));
    expect(alertsFor(seen, two("waiting_for_you")).alerts.map((a) => a.body)).toEqual(["opus 2 is waiting for you"]);
  });
});

describe("alertsFor and the factory", () => {
  const RUN = "original-solutions__foundry__162__1";
  const live = factoryStatus("p1", { [RUN]: ["w1"] });
  const held = factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"] } });
  /** Project p1's factory is switched on. */
  const on = { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" as const } };

  it("raises nothing when a live factory run's session waits, is stuck or fails, since the factory tends it", () => {
    for (const state of ["waiting_for_you", "stuck", "failed"] as const) {
      const { seen } = alertsFor(undefined, withFactory(world("working"), live));
      const next = alertsFor(seen, withFactory(world(state), live));
      expect(next.alerts).toEqual([]);
      expect(next.seen.get("s1")).toEqual({ state, tended: true });
    }
  });

  it("still says a live factory run's session finished its turn", () => {
    const { seen } = alertsFor(undefined, withFactory(world("working"), live));
    expect(alertsFor(seen, withFactory(world("idle"), live)).alerts.map((a) => a.body)).toEqual(["opus finished its turn"]);
  });

  it("raises a session that went stuck in a live run once its run is held up, and once only", () => {
    const quiet = alertsFor(alertsFor(undefined, withFactory(world("working"), live)).seen, withFactory(world("stuck"), live));
    expect(quiet.alerts).toEqual([]);
    const told = alertsFor(quiet.seen, withFactory(world("stuck"), held));
    expect(told.alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
    expect(alertsFor(told.seen, withFactory(world("stuck"), held)).alerts).toEqual([]);
    // Let go again, the run's stuck session is the factory's once more: no news.
    expect(alertsFor(told.seen, withFactory(world("stuck"), live)).alerts).toEqual([]);
  });

  it("raises nothing while a resend has dropped a tended run's mark, and raises once its run is held up", () => {
    const tended = alertsFor(alertsFor(undefined, withFactory(world("working"), live)).seen, withFactory(world("stuck"), live));
    expect(tended.alerts).toEqual([]);
    // A state resend: the statuses are gone until they follow it, while p1's factory stays on.
    const bare = alertsFor(tended.seen, withFactory(world("stuck"), {}, on));
    expect(bare.alerts).toEqual([]);
    expect(alertsFor(bare.seen, withFactory(world("stuck"), live)).alerts).toEqual([]);
    expect(alertsFor(bare.seen, withFactory(world("stuck"), held)).alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
    // A session that moves on meanwhile is news by the usual rules.
    expect(alertsFor(bare.seen, withFactory(world("failed"), {}, on)).alerts.map((a) => a.body)).toEqual(["opus failed"]);
  });

  it("raises a tended session's stuck state once its project's factory is off, as no status will follow", () => {
    const tended = alertsFor(alertsFor(undefined, withFactory(world("working"), live, on)).seen, withFactory(world("stuck"), live, on));
    const bare = alertsFor(tended.seen, withFactory(world("stuck"), {}, on));
    expect(bare.alerts).toEqual([]);
    const off = { p1: { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" as const } };
    expect(alertsFor(bare.seen, withFactory(world("stuck"), {}, off)).alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
    expect(alertsFor(tended.seen, withFactory(world("stuck"), {})).alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
  });

  it("raises a stuck session once its project's status arrives and no longer names its run", () => {
    const tended = alertsFor(alertsFor(undefined, withFactory(world("working"), live)).seen, withFactory(world("stuck"), live));
    const bare = alertsFor(tended.seen, withFactory(world("stuck"), {}, on));
    expect(alertsFor(bare.seen, withFactory(world("stuck"), factoryStatus("p1", {}), on)).alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
    // The run ended with no resend between: the same.
    expect(alertsFor(tended.seen, withFactory(world("stuck"), factoryStatus("p1", {}))).alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
  });

  it("raises a held-up run's session that is stuck, and any session outside a run", () => {
    const { seen } = alertsFor(undefined, withFactory(world("working"), held));
    expect(alertsFor(seen, withFactory(world("stuck"), held)).alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
    const other = factoryStatus("p1", { [RUN]: ["w9"] });
    const before = alertsFor(undefined, withFactory(world("working"), other)).seen;
    expect(alertsFor(before, withFactory(world("stuck"), other)).alerts.map((a) => a.body)).toEqual(["opus is stuck: no output for 10 minutes"]);
  });
});

describe("pulse", () => {
  it("counts what needs you and what works, shells included, and leads with the most urgent glyph", () => {
    const machines = world("working", [
      workspace(ME, "w2", "other"),
      terminal(ME, "t2", "w2"),
      session(ME, "s2", "w2", "t2", "working"),
      terminal(ME, "t3", "w2", "exited", { exit_code: 1 }),
    ]);
    expect(pulse(machines)).toEqual({ glyph: "failed", needYou: 1, working: 2 });
  });

  it("leaves a live factory run's sessions out of what needs you, and counts a held-up run's", () => {
    const RUN = "original-solutions__foundry__162__1";
    const machines = world("stuck", [workspace(ME, "w2", "other"), terminal(ME, "t2", "w2"), session(ME, "s2", "w2", "t2", "working")]);
    expect(pulse(withFactory(machines, factoryStatus("p1", { [RUN]: ["w1"] })))).toEqual({ glyph: "working", needYou: 0, working: 1 });
    for (const state of ["waiting_for_you", "failed"] as const) {
      expect(pulse(withFactory(world(state), factoryStatus("p1", { [RUN]: ["w1"] })))).toEqual({ glyph: undefined, needYou: 0, working: 0 });
    }
    expect(pulse(withFactory(machines, factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"] } })))).toEqual({ glyph: "stuck", needYou: 1, working: 1 });
    expect(pulse(machines)).toEqual({ glyph: "stuck", needYou: 1, working: 1 });
  });

  it("counts a held-up run's terminals that need you, and none for a run with nothing to answer", () => {
    const RUN = "original-solutions__foundry__170__1";
    expect(pulse(withFactory(world("finished"), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"] } }))).needYou).toBe(0);
    expect(pulse(withFactory(world("stuck"), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", workspaces: ["w1"] } }))).needYou).toBe(1);
    expect(pulse(world("finished")).needYou).toBe(0);
  });

  it("has no glyph for an empty fleet", () => {
    expect(pulse(fleet([], settings()))).toEqual({ glyph: undefined, needYou: 0, working: 0 });
  });
});

describe("tabTitle", () => {
  it("leads with what needs you, then what works, else just the name", () => {
    expect(tabTitle({ glyph: "waiting", needYou: 2, working: 3 })).toBe("(2) Foundry · 2 need you");
    expect(tabTitle({ glyph: "waiting", needYou: 1, working: 0 })).toBe("(1) Foundry · 1 needs you");
    expect(tabTitle({ glyph: "working", needYou: 0, working: 3 })).toBe("Foundry · 3 working");
    expect(tabTitle({ glyph: "ready", needYou: 0, working: 0 })).toBe("Foundry");
  });
});

describe("favicon", () => {
  const decode = (url: string) => decodeURIComponent(url.replace("data:image/svg+xml,", ""));
  const lit = (svg: string) => [...svg.matchAll(/<circle[^>]*opacity="1"/g)].length;

  it("draws the glyph's shape in its colour on a dark tile", () => {
    const svg = decode(favicon("waiting"));
    expect(svg).toContain("<rect");
    expect(svg).toContain("#fbbf24");
    expect(svg.match(/<circle/g)).toHaveLength(9);
    expect(lit(svg)).toBe([...shapes.waiting].filter((c) => c === "#").length);
  });

  it("draws a given ripple frame in place of the still shape", () => {
    const svg = decode(favicon("working", rippleFrames[0]));
    expect(lit(svg)).toBe([...rippleFrames[0]].filter((c) => c === "#").length);
    expect(svg).toContain("#38bdf8");
  });

  it("draws a resting session grey, so the tab icon has colour only when something works or needs you", () => {
    const svg = decode(favicon("ready"));
    expect(svg).not.toContain("#34d399");
    expect(svg).toContain("#a3a3a3");
  });

  it("draws a grey grid when there is nothing to show", () => {
    expect(decode(favicon(undefined))).toContain("#737373");
  });

  it("gives every glyph a favicon colour: its colour from the one glyph colour table, as hex", () => {
    for (const glyph of urgency) {
      const fills = new Set([...decode(favicon(glyph)).matchAll(/<circle[^>]*fill="([^"]*)"/g)].map((m) => m[1]));
      expect([...fills], glyph).toEqual([glyphColour[glyph].hex]);
      expect(glyphColour[glyph].hex, glyph).toMatch(/^#[0-9a-f]{6}$/);
    }
  });
});
