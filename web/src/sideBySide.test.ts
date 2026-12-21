import { describe, expect, it } from "vitest";
import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { NO_MAX_LOAD_PER_CORE, NO_MAX_SESSIONS } from "./generated/limits";
import { sideBySide } from "./sideBySide";

function machine(id: string, extra: Partial<MachineView> = {}): MachineView {
  return { id, name: id, listed: true, status: "online", sample: null, workspaces: [], ...extra };
}

function held(extra: Partial<MachineHeld> = {}): MachineHeld {
  return { logins: [], skill: false, default: null, gateway: { key: true, management: false }, vims: false, ...extra };
}

const line = (result: ReturnType<typeof sideBySide>, group: string, label: string) => {
  const found = result.groups.find((g) => g.title === group)?.lines.find((l) => l.label === label);
  if (!found) throw new Error(`no line ${group} / ${label}`);
  return found;
};

const texts = (l: { cells: { text: string }[] }) => l.cells.map((c) => c.text);

describe("sideBySide", () => {
  it("puts the machines in coordinator order, then the ones the order does not hold", () => {
    const result = sideBySide([machine("c"), machine("b", { rank: 1 }), machine("a", { rank: 0 })], {});
    expect(result.columns.map((c) => c.name)).toEqual(["a", "b", "c"]);
  });

  it("marks a column offline, coordinator or paused", () => {
    const result = sideBySide(
      [
        machine("studio", { rank: 0, acting: true }),
        machine("build-box", { rank: 1, status: "offline" }),
        machine("mini", { rank: 2, limits: { max_sessions: 0, max_load_per_core: 4, min_free_disk: 10e9 } }),
      ],
      {},
    );
    expect(result.columns.map((c) => c.marks)).toEqual([["coordinator"], ["offline"], ["paused"]]);
  });

  it("shows each machine's version and a waiting release", () => {
    const result = sideBySide(
      [
        machine("studio", { rank: 0, sample: { version: "0.64.0", update_ready: null, update_refused: null } }),
        machine("build-box", { rank: 1, sample: { version: "0.64.0", update_ready: "0.65.0", update_refused: null } }),
        machine("mini", { rank: 2 }),
      ],
      {},
    );
    const version = line(result, "Machine", "Version");
    expect(texts(version)).toEqual(["0.64.0", "0.64.0 · 0.65.0 waiting", "unknown"]);
    expect(version.cells.map((c) => c.tone)).toEqual(["plain", "warn", "unknown"]);
  });

  it("shows each limit, none where a machine has no limits, and a pause", () => {
    const result = sideBySide(
      [
        machine("studio", { rank: 0, limits: { max_sessions: 6, max_load_per_core: 2.5, min_free_disk: 20e9 } }),
        machine("build-box", { rank: 1 }),
        machine("mini", { rank: 2, limits: { max_sessions: 0, max_load_per_core: 4, min_free_disk: 10e9 } }),
      ],
      {},
    );
    expect(texts(line(result, "Machine", "Max sessions"))).toEqual(["6", "none", "0 · paused"]);
    expect(line(result, "Machine", "Max sessions").cells[2].tone).toBe("warn");
    expect(texts(line(result, "Machine", "Max load per core"))).toEqual(["2.5", "none", "4"]);
    expect(texts(line(result, "Machine", "Min free disk (GB)"))).toEqual(["20", "none", "10"]);
  });

  it("shows none for a limit stored at its no-limit value, beside a pause or a set limit", () => {
    const result = sideBySide(
      [
        machine("studio", { rank: 0, limits: { max_sessions: 0, max_load_per_core: NO_MAX_LOAD_PER_CORE, min_free_disk: 0 } }),
        machine("mini", { rank: 1, limits: { max_sessions: NO_MAX_SESSIONS, max_load_per_core: 2, min_free_disk: 5e9 } }),
      ],
      {},
    );
    const sessions = line(result, "Machine", "Max sessions");
    expect(texts(sessions)).toEqual(["0 · paused", "none"]);
    expect(sessions.cells.map((c) => c.tone)).toEqual(["warn", "no"]);
    const load = line(result, "Machine", "Max load per core");
    expect(texts(load)).toEqual(["none", "2"]);
    expect(load.cells.map((c) => c.tone)).toEqual(["no", "plain"]);
    const disk = line(result, "Machine", "Min free disk (GB)");
    expect(texts(disk)).toEqual(["none", "5"]);
    expect(disk.cells.map((c) => c.tone)).toEqual(["no", "plain"]);
  });

  it("gives every GitHub login any machine reports a line, saying where it is held and which is the default", () => {
    const result = sideBySide([machine("studio", { rank: 0 }), machine("build-box", { rank: 1 }), machine("mini", { rank: 2 })], {
      studio: held({ logins: ["sam-rivera-bot"], default: "sam-rivera-bot" }),
      "build-box": held({ logins: ["sam-rivera-bot", "billing-bot"], default: "sam-rivera-bot" }),
      mini: held(),
    });
    const logins = result.groups.find((g) => g.title === "GitHub logins")!;
    expect(logins.lines.map((l) => l.label)).toEqual(["billing-bot", "sam-rivera-bot"]);
    expect(texts(line(result, "GitHub logins", "sam-rivera-bot"))).toEqual(["default", "default", "not held"]);
    expect(texts(line(result, "GitHub logins", "billing-bot"))).toEqual(["not held", "held", "not held"]);
    expect(line(result, "GitHub logins", "billing-bot").held).toEqual({ count: 1, of: 3 });
    expect(line(result, "GitHub logins", "sam-rivera-bot").held).toEqual({ count: 2, of: 3 });
  });

  it("says a default with no token held, and unknown for a machine that has not reported", () => {
    const result = sideBySide([machine("studio", { rank: 0 }), machine("mini", { rank: 1 })], {
      studio: held({ logins: [], default: "ops-bot" }),
    });
    const ops = line(result, "GitHub logins", "ops-bot");
    expect(texts(ops)).toEqual(["default, no token", "unknown"]);
    expect(ops.cells.map((c) => c.tone)).toEqual(["warn", "unknown"]);
    expect(ops.held).toEqual({ count: 0, of: 2 });
  });

  it("has no login lines when no machine reports a login", () => {
    const result = sideBySide([machine("studio", { rank: 0 })], { studio: held() });
    expect(result.groups.find((g) => g.title === "GitHub logins")!.lines).toEqual([]);
  });

  it("says Set, Not set or unknown for each key and integration token", () => {
    const result = sideBySide([machine("studio", { rank: 0 }), machine("build-box", { rank: 1 }), machine("mini", { rank: 2 }), machine("old", { rank: 3 })], {
      studio: held({ gateway: { key: true, management: true }, vims: true }),
      "build-box": held({ gateway: { key: true, management: false }, vims: false }),
      old: held({ gateway: null, vims: null }),
    });
    expect(texts(line(result, "Keys", "Gateway key"))).toEqual(["Set", "Set", "unknown", "unknown"]);
    expect(texts(line(result, "Keys", "Gateway management key"))).toEqual(["Set", "Not set", "unknown", "unknown"]);
    expect(texts(line(result, "Integration tokens", "Vims token"))).toEqual(["Set", "Not set", "unknown", "unknown"]);
    expect(line(result, "Keys", "Gateway management key").held).toEqual({ count: 1, of: 4 });
    expect(line(result, "Keys", "Gateway key").cells.map((c) => c.tone)).toEqual(["yes", "yes", "unknown", "unknown"]);
  });

  describe("each cell names the control that changes it", () => {
    const spots = (l: { cells: { spot?: string }[] }) => l.cells.map((c) => c.spot);

    it("points a waiting release at the update, and a version with nothing waiting nowhere", () => {
      const result = sideBySide(
        [
          machine("studio", { rank: 0, sample: { version: "0.64.0", update_ready: null, update_refused: null } }),
          machine("build-box", { rank: 1, sample: { version: "0.64.0", update_ready: "0.65.0", update_refused: null } }),
        ],
        {},
      );
      expect(spots(line(result, "Machine", "Version"))).toEqual([undefined, "update"]);
    });

    it("points each limit at its field, set or not", () => {
      const result = sideBySide([machine("studio", { rank: 0, limits: { max_sessions: 0, max_load_per_core: 4, min_free_disk: 10e9 } }), machine("mini", { rank: 1 })], {});
      expect(spots(line(result, "Machine", "Max sessions"))).toEqual(["max_sessions", "max_sessions"]);
      expect(spots(line(result, "Machine", "Max load per core"))).toEqual(["max_load_per_core", "max_load_per_core"]);
      expect(spots(line(result, "Machine", "Min free disk (GB)"))).toEqual(["min_free_disk_gb", "min_free_disk_gb"]);
    });

    it("points every login, key and token cell at its control, held, missing or unknown", () => {
      const result = sideBySide([machine("studio", { rank: 0 }), machine("mini", { rank: 1 })], {
        studio: held({ logins: ["billing-bot"], vims: true }),
      });
      expect(spots(line(result, "GitHub logins", "billing-bot"))).toEqual(["github:billing-bot", "github:billing-bot"]);
      expect(spots(line(result, "Keys", "Gateway key"))).toEqual(["gateway", "gateway"]);
      expect(spots(line(result, "Keys", "Gateway management key"))).toEqual(["gateway-management", "gateway-management"]);
      expect(spots(line(result, "Integration tokens", "Vims token"))).toEqual(["vims", "vims"]);
    });
  });

  describe("machine pause", () => {
    it("marks a paused machine paused and leaves its Max sessions as it is", () => {
      const result = sideBySide([machine("studio", { rank: 0, paused: true, limits: { max_sessions: 6, max_load_per_core: 2, min_free_disk: 10e9 } }), machine("mini", { rank: 1 })], {});
      expect(result.columns.map((c) => c.marks)).toEqual([["paused"], []]);
      expect(texts(line(result, "Machine", "Max sessions"))).toEqual(["6", "none"]);
    });

    it("marks a machine paused once whether it is paused, at Max sessions 0, or both", () => {
      const result = sideBySide([machine("studio", { rank: 0, acting: true, paused: true, limits: { max_sessions: 0, max_load_per_core: 2, min_free_disk: 10e9 } })], {});
      expect(result.columns.map((c) => c.marks)).toEqual([["coordinator", "paused"]]);
    });
  });
});
