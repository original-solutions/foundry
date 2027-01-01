import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { LiveRun } from "../api";
import type { MachineView } from "../fleet";
import { factoryStatus, liveRun, ME, OTHER } from "../test-fixtures";
import type { Column, FlowBoard, FlowCard } from "./place";
import { SlotsView } from "./SlotsView";

const machine = (id: string, name: string, status: MachineView["status"] = "online"): MachineView => ({ id, name, listed: true, status, sample: null, workspaces: [] });

const run = (issue: number, extra: Partial<LiveRun> = {}): LiveRun => liveRun({ run: `o__r__${issue}__1`, title: `issue ${issue}`, machine: ME, step: "building", holds_slot: true, minutes_used: 5, ...extra });

const card = (item: LiveRun, column: Column, extra: Partial<FlowCard> = {}): FlowCard => ({ key: item.run, kind: "run", column, project: "p1", title: item.title, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, run: { item }, ...extra });

function view(cards: FlowCard[], machines: MachineView[], extra: Partial<Parameters<typeof SlotsView>[0]> = {}) {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const one of cards) columns[one.column].push(one);
  const runs = cards.map((one) => one.run!.item as LiveRun);
  render(
    <SlotsView
      board={{ columns, offBoard: [] }}
      factory={{ p1: { ...factoryStatus("p1", {}).p1, runs } }}
      machines={machines}
      reachOf={(one) => (machines.find((m) => m.id === one.run?.item.machine)?.status === "offline" ? { machine: "rack", offline: true } : undefined)}
      held={{}}
      used
      projects={[{ id: "p1", name: "demo", repo: "r" }]}
      max={6}
      qualifier=""
      selected={undefined}
      ahead={{ runs: new Map(), starts: new Map(), slots: [], ready: [] }}
      onGo={() => {}}
      onClose={() => {}}
      toggle={{ current: null }}
      {...extra}
    />,
  );
}

const under = (name: string) => within(screen.getByRole("list", { name })).getAllByRole("listitem").map((row) => row.textContent);

afterEach(cleanup);

describe("slot by slot", () => {
  it("lists each run once, under its machine, Vims or a machine that is not on the fleet", () => {
    const relayed = run(2, { host: { kind: "vims" } } as Partial<LiveRun>);
    const lost = run(3, { machine: "machine-gone" });
    view([card(run(1), "building"), card(relayed, "building"), card(lost, "building")], [machine(ME, "studio"), machine(OTHER, "rack")]);
    expect(under("studio")).toEqual([expect.stringContaining("issue 1")]);
    expect(under("vims")).toEqual([expect.stringContaining("issue 2")]);
    expect(under("A machine not on this fleet")).toEqual([expect.stringContaining("issue 3")]);
    expect(under("Machines with no run")).toEqual([expect.stringContaining("rack")]);
  });

  it("calls what an offline machine's run was doing the last known, and no machine online that it has not heard from", () => {
    const late = run(2, { machine: OTHER });
    view([card(run(1, { activity: "setting_up", machine: OTHER }), "building"), card(late, "building")], [machine(ME, "studio", "unknown"), machine(OTHER, "rack", "offline")], {
      held: { [ME]: { logins: ["octo"], skill: false, default: "octo", gateway: { key: true, management: false }, vims: false } },
      ahead: { runs: new Map([[late.run, { build: { usual: 20, left: 12 } }]]), starts: new Map(), slots: [], ready: [] },
    });
    expect(under("rack")).toEqual([expect.stringMatching(/Last known: Setting up the build$/), expect.stringMatching(/Last known: Building·frees in ~.+$/)]);
    expect(under("Machines with no run")).toEqual(["Waiting to hear from studio again"]);
  });

  it("calls a machine with no GitHub login paused only once the factory is used", () => {
    view([], [machine(ME, "studio")], { used: false });
    expect(under("Machines with no run")).toEqual(["studio is online"]);
    cleanup();
    view([], [machine(ME, "studio")]);
    expect(under("Machines with no run")).toEqual([expect.stringContaining("studio is paused for the factory")]);
  });

  it("says a run is dead or needs you before what it was doing", () => {
    view([card(run(4, { activity: "setting_up" }), "building", { dead: true }), card(run(5, { activity: "setting_up" }), "need"), card(run(6, { activity: "setting_up" }), "building")], [machine(ME, "studio")]);
    const rows = Object.fromEntries(under("studio").map((text) => [/issue \d/.exec(text!)![0], text]));
    expect(rows["issue 4"]).toMatch(/dead$/);
    expect(rows["issue 5"]).toMatch(/Needs you$/);
    expect(rows["issue 6"]).toMatch(/Setting up the build$/);
  });

  it("calls every run within its usual time only when there is a run and each has a usual time", () => {
    const says = (typical: number | undefined, ...cards: FlowCard[]) => {
      const runs = cards.map((one) => one.run!.item as LiveRun);
      view(cards, [machine(ME, "studio")], { factory: { p1: { ...factoryStatus("p1", {}).p1, runs, typical_minutes: typical } } });
      const text = screen.getByRole("region", { name: "Slot by slot" }).textContent!;
      cleanup();
      return text;
    };
    const two = [card(run(1), "building"), card(run(2, { minutes_used: 25 }), "building")];
    expect(says(60, ...two)).toContain("Every run is within its usual time");
    expect(says(20, ...two)).toContain("1 run past usual");
    expect(says(undefined, ...two)).toContain("2 runs with no usual time yet");
    expect(says(undefined, ...two)).not.toContain("Every run");
    expect(says(60)).not.toMatch(/Every run|no usual time yet|past usual/);
  });
});
