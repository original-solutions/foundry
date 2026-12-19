import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { FactoryStatus, FactoryWaiting, SharedSettings } from "../api";
import type { MachineView } from "../fleet";
import type { PoolLine, PoolMode, ProjectFactory, ProjectHost } from "../generated/wire";
import { factoryStatus, liveRun, settings as sharedSettings } from "../test-fixtures";
import { SlotsStrip } from "./SlotsStrip";

const NO_SLOT = "no run slot is free";

const entry = (issue: number, reason: string, blocked: number[] = []): FactoryWaiting => ({ issue, title: `issue ${issue}`, reason, run: null, blocked_by: blocked.map((number) => ({ number })) });

function status(project: string, ready: FactoryWaiting[], pool?: PoolLine): FactoryStatus {
  return { ...factoryStatus(project, {})[project], ready, ...(pool && { pool }) };
}

const project = (paused: boolean, on = true): ProjectFactory => ({ on, logins: [], paused, priority: "normal" });

const host = (paused: boolean): ProjectHost => ({ on: true, paused, login: "bot", kind: "vims", template: "t", gate_template: "g" });

function strip(factory: Record<string, FactoryStatus>, opts: { paused?: boolean; pool?: PoolMode | undefined; settings?: Partial<SharedSettings> } = {}) {
  const shared = sharedSettings({ projects: [{ id: "p1", name: "demo", repo: "r" }, { id: "p2", name: "tools", repo: "r" }, { id: "p3", name: "docs", repo: "r" }], ...opts.settings });
  render(<SlotsStrip factory={factory} machines={[]} held={{}} settings={shared} max={4} paused={opts.paused ?? false} pool={"pool" in opts ? opts.pool : "ignore"} />);
  return screen.getByRole("region", { name: "Slots" });
}

const qualifier = (region: HTMLElement) => within(region).getByText("SLOTS").parentElement?.querySelector("span:nth-child(3)")?.textContent ?? "";

afterEach(cleanup);

describe("slots strip claimable count", () => {
  it("counts as starting only the entries that wait for a run slot alone", () => {
    const region = strip({ p1: status("p1", [entry(1, NO_SLOT), entry(2, NO_SLOT), entry(3, "labelled postponed, so it is not claimed")]) });
    expect(qualifier(region)).toBe("2 start as slots free · 1 held back");
  });

  it("counts an entry held back by the pool, a machine, a pause or its stuck rounds as held back, not as starting", () => {
    const held = ["issues without priority:high wait while the model pool is spent", "no machine can take a run", "claims are paused", "it was stuck twice"];
    const region = strip({ p1: status("p1", held.map((reason, i) => entry(i + 1, reason))) });
    expect(qualifier(region)).toBe("4 held back");
    expect(within(region).queryByText(/start as slots free/)).toBeNull();
  });

  it("keeps a blocked entry among those that wait on other issues, whatever its reason", () => {
    const region = strip({ p1: status("p1", [entry(1, NO_SLOT, [9]), entry(2, "waits on #9", [9]), entry(3, NO_SLOT)]) });
    expect(qualifier(region)).toBe("1 start as slots free · 2 wait on other issues");
  });
});

describe("slots strip pause", () => {
  it("names each project whose claims are paused", () => {
    const region = strip({ p1: status("p1", []) }, { settings: { project_factory: { p1: project(true), p2: project(false), p3: project(true) } } });
    expect(qualifier(region)).toBe("claims paused in demo, docs");
  });

  it("leaves out a paused project the factory does not run", () => {
    const region = strip({ p1: status("p1", [entry(1, NO_SLOT)]) }, { settings: { project_factory: { p1: project(true, false) } } });
    expect(qualifier(region)).toBe("1 start as slots free");
  });

  it("names a project on a Vims host by its host's pause, as the daemon reads it", () => {
    const region = strip({ p1: status("p1", []) }, { settings: { project_host: { p1: host(true), p2: host(false) }, project_factory: { p2: project(true, false) } } });
    expect(qualifier(region)).toBe("claims paused in demo");
  });

  it("reads a project's own pause when both its switches are on, as Settings · Factory does, since the factory then builds it on neither", () => {
    const region = strip({ p1: status("p1", []) }, { settings: { project_host: { p1: host(true), p2: host(false) }, project_factory: { p1: project(false), p2: project(true) } } });
    expect(qualifier(region)).toBe("claims paused in tools");
  });

  it("reads a project's own pause when its Vims host is turned off, even if that host is paused", () => {
    const region = strip({ p1: status("p1", []) }, { settings: { project_host: { p1: { ...host(true), on: false } }, project_factory: { p1: project(false) } } });
    expect(qualifier(region)).toBe("");
  });

  it("says only claims paused when the whole fleet is paused", () => {
    const region = strip({ p1: status("p1", []) }, { paused: true, settings: { project_factory: { p1: project(true) } } });
    expect(qualifier(region)).toBe("claims paused");
  });
});

describe("slots strip model pool", () => {
  it("says the pool is spent and bulk issues wait when bulk is deferred", () => {
    const region = strip({ p1: status("p1", [entry(1, "held for the pool")], { state: "spent" }) }, { pool: "defer_bulk" });
    expect(qualifier(region)).toBe("1 held back · model pool spent · capacity time unknown · issues without priority:high wait");
  });

  it("says the pool is spent when one project reports it spent and another no enabled accounts", () => {
    const region = strip({ p1: status("p1", [], { state: "no_accounts" }), p2: status("p2", [], { state: "spent" }) }, { pool: "defer_bulk" });
    expect(qualifier(region)).toBe("model pool spent · capacity time unknown · issues without priority:high wait");
  });

  it("says only the pool state while the factory's pool mode is unknown", () => {
    const region = strip({ p1: status("p1", [], { state: "spent" }) }, { pool: undefined });
    expect(qualifier(region)).toBe("model pool spent · capacity time unknown");
  });

  it("says no enabled accounts once, however many projects report it", () => {
    const region = strip({ p1: status("p1", [], { state: "no_accounts" }), p2: status("p2", [], { state: "no_accounts" }) }, { pool: "defer_bulk" });
    expect(qualifier(region)).toBe("model pool no enabled accounts · issues without priority:high wait");
  });

  it("says a spent pool does not hold issues back when the factory ignores it", () => {
    const region = strip({ p1: status("p1", [], { state: "spent" }) });
    expect(qualifier(region)).toBe("model pool spent · capacity time unknown · not held back (Settings → Factory)");
  });

  it("says nothing of a pool that is free or unknown", () => {
    for (const state of ["free", "unknown"] as const) {
      const region = strip({ p1: status("p1", [entry(1, NO_SLOT)], { state }) }, { pool: "defer_bulk" });
      expect(qualifier(region)).toBe("1 start as slots free");
      cleanup();
    }
  });
});

describe("slots strip on a phone", () => {
  const taking = (n: number): FactoryStatus => ({ ...status("p1", []), runs: Array.from({ length: n }, (_, i) => liveRun({ run: `o__r__${i + 1}__1`, holds_slot: true })) });
  const show = (n: number, max: number | undefined) => {
    render(<SlotsStrip factory={{ p1: taking(n) }} machines={[]} held={{}} settings={sharedSettings()} max={max} paused={false} pool="ignore" />);
    return screen.getByRole("region", { name: "Slots" });
  };
  const meter = (region: HTMLElement) => region.querySelector("[data-slot-meter]");

  it("draws one bar per slot up to max, the taken ones in the accent and the rest raised, only below md", () => {
    const region = show(2, 4);
    const bars = [...(meter(region)?.children ?? [])];
    expect(bars).toHaveLength(4);
    expect(bars.map((bar) => bar.className.includes("bg-(--flow-accent)"))).toEqual([true, true, false, false]);
    expect(bars.map((bar) => bar.className.includes("bg-(--flow-raised)"))).toEqual([false, false, true, true]);
    expect(meter(region)?.className.split(" ")).toContain("md:hidden");
  });

  it("hides the machines and the qualifier below md", () => {
    render(<SlotsStrip factory={{ p1: { ...taking(1), ready: [entry(9, NO_SLOT)] } }} machines={[]} held={{}} settings={sharedSettings()} max={4} paused={false} pool="ignore" />);
    const region = screen.getByRole("region", { name: "Slots" });
    expect(within(region).getByRole("list", { name: "Machines" }).className.split(" ")).toContain("max-md:hidden");
    expect(within(region).getByText("1 start as slots free").className.split(" ")).toContain("max-md:hidden");
  });

  it("draws no bars when max is unknown, and keeps the value warn when every slot is taken", () => {
    expect(meter(show(2, undefined))).toBeNull();
    cleanup();
    const full = show(3, 3);
    expect(within(full).getByText("3/3").className).toContain("text-(--flow-warn)");
    expect(meter(full)?.children).toHaveLength(3);
  });
});

describe("slots strip machine names that share a first part", () => {
  const machine = (name: string): MachineView => ({ id: `id-${name}`, name, listed: true, status: "online", sample: null, workspaces: [] });
  const groups = (names: string[]) => {
    render(<SlotsStrip factory={{}} machines={names.map(machine)} held={{}} settings={sharedSettings()} max={4} paused={false} pool="ignore" />);
    const list = within(screen.getByRole("region", { name: "Slots" })).getByRole("list", { name: "Machines" });
    return names.map((name) => within(list).getByRole("button", { name: `Filter by ${name}` }).querySelector("span")?.textContent);
  };

  it("reads each machine's full name when another machine has the same short name", () => {
    expect(groups(["rack-1", "rack-2", "studio"])).toEqual(["rack-1", "rack-2", "studio"]);
  });

  it("keeps the short name of a machine no other machine shares, and the full name in the filter button's name", () => {
    expect(groups(["foundry-w1", "foundry-w2", "trilogy-mac"])).toEqual(["w1", "w2", "trilogy"]);
  });

  it("shortens only the machines that collide", () => {
    expect(groups(["rack-1", "rack-2", "trilogy-mac"])).toEqual(["rack-1", "rack-2", "trilogy"]);
  });
});
