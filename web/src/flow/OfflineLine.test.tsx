import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery, type FactoryStatus, type LiveRun, type UiMessage } from "../api";
import { routeTree } from "../App";
import type { AttentionItem } from "../attention/attention";
import type { FactoryOverview } from "../generated/rest";
import { factoryStatus, liveRun, ME, OTHER, sample, session, settings, terminal, workspace } from "../test-fixtures";
import { BACK_WITHIN } from "../contact";
import { fakeDaemon, FakeSocket, json } from "../test-utils";

vi.mock("./FlowPeek", () => ({ FlowPeek: ({ card }: { card: { key: string } }) => <aside aria-label="Peek">{card.key}</aside> }));

const NOW = Date.now();
const shared = settings({ machines: [ME, OTHER].map((id, at) => ({ id, name: ["studio", "rack-1"][at], address: "", key: "" })), project_factory: { p1: { on: true, logins: [], paused: false, priority: "normal" } } });
const run = (issue: number, machine: string, extra: Partial<LiveRun> = {}) => liveRun({ run: `o__r__${issue}__1`, title: `issue ${issue}`, machine, holds_slot: true, minutes_used: 10, workspaces: [`w${issue}`], sessions: [`s${issue}`], ...extra });
const RUNS = [run(1, ME), run(2, OTHER, { activity: "setting_up", activity_since: NOW - 60_000 }), run(3, OTHER, { gating: true, activity: "gate_running", activity_since: NOW - 60_000 }), run(4, OTHER)];
const status: FactoryStatus = { ...factoryStatus("p1", {}).p1, runs: RUNS, typical_minutes: 40 };

const stateWith = (online: string[]): UiMessage => ({
  type: "state",
  protocol: 1,
  settings: shared,
  online,
  held: Object.fromEntries([ME, OTHER].map((id) => [id, { logins: ["bot"], skill: true, default: null, gateway: null, vims: null }])),
  records: RUNS.flatMap((r) => {
    const n = r.run.split("__")[2];
    const up = online.includes(r.machine);
    return [sample(r.machine, 1), workspace(r.machine, `w${n}`, `fac/${n}-1`), terminal(r.machine, `t${n}`, `w${n}`, up ? "running" : "unreachable"), session(r.machine, `s${n}`, `w${n}`, `t${n}`, up ? "working" : "unreachable")];
  }),
});

const alert: AttentionItem = { id: `machine_offline:${OTHER}`, kind: "machine_offline", project: null, machine: OTHER, machine_name: "rack-1", what: "rack-1 has not been heard from for 15 seconds", title: "rack-1 has not been heard from for 15 seconds", todo: "Check it", terminal: null, issue_url: null, pr_url: null, retryable: false };
const idle: AttentionItem = { ...alert, id: "factory_idle:p1", kind: "factory_idle", project: "p1", title: "demo is idle", what: "demo is idle" };
const overview: FactoryOverview = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 4, max_gates: 3, model: "opus", effort: "high" }, projects: [] };

let raised: AttentionItem[] = [];

beforeEach(() => {
  localStorage.clear();
  raised = [];
  FakeSocket.install();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  fakeDaemon({ "GET /api/factory": () => json(200, overview), "/api/attention": () => json(200, { items: raised }), "GET /": () => new Response("") });
});

afterEach(() => vi.unstubAllGlobals());

const events = () => FakeSocket.all.filter((s) => s.url.endsWith("/api/events"));
const say = (message: UiMessage) => act(() => events().at(-1)!.deliver(JSON.stringify(message)));
const report = () => say({ type: "factory_status", protocol: 1, status });

async function open() {
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ["/"] }) });
  await router.load();
  const client = new QueryClient();
  client.setQueryData(machineQuery.queryKey, ME);
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  act(() => events().at(-1)!.open());
  say(stateWith([ME, OTHER]));
  report();
  await screen.findByRole("article", { name: "issue 2" });
  return { reread: () => act(() => client.invalidateQueries({ queryKey: ["flow", "attention"] })) };
}

async function restart() {
  const before = events().length;
  act(() => events().at(-1)!.end(1006));
  await waitFor(() => expect(events().length).toBeGreaterThan(before), { timeout: 3000 });
  act(() => events().at(-1)!.open());
}

const card = (name: string) => screen.getByRole("article", { name });
const region = (name: string) => screen.getByRole("region", { name });
const spins = (el: HTMLElement) => el.querySelector(".flow-activity-spin") !== null;
const bars = (name: string) => [...within(region("Slots")).getByRole("button", { name: `Filter by ${name}` }).querySelectorAll("[data-slot-bar]")].map((bar) => bar.hasAttribute("data-hollow"));

describe("a machine that goes offline", () => {
  it("says so on each card whose work is there, and stops showing that work as going on", async () => {
    await open();
    expect(spins(card("issue 2"))).toBe(true);
    say(stateWith([ME]));
    report();

    const lost = card("issue 2");
    expect(within(lost).getByText("rack-1 is offline")).toBeDefined();
    expect(within(lost).getByText("Last known: Setting up the build")).toBeDefined();
    expect(spins(lost)).toBe(false);
    expect(lost.className).toContain("outline-dashed");
    expect(within(card("issue 3")).getByText("Last known: Running the test suite")).toBeDefined();
    expect(within(card("issue 1")).queryByText(/offline/)).toBeNull();
    expect(card("issue 1").className).not.toContain("outline-dashed");
  });

  it("names the offline machine beside a gate that runs on another one, which goes on", async () => {
    await open();
    say(stateWith([ME]));
    say({ type: "factory_status", protocol: 1, status: { ...status, runs: RUNS.map((r) => (r.gating ? { ...r, gate_machine: ME } : r)) } });
    expect(spins(card("issue 3"))).toBe(true);
    expect(card("issue 3").className).not.toContain("outline-dashed");
    expect(within(card("issue 3")).getByText("studio · attempt 1 · built on rack-1 (offline)")).toBeDefined();
  });

  it("empties its slot bars in the strip and says how many slots it holds", async () => {
    await open();
    expect(bars("rack-1")).toEqual([false, false, false]);
    say(stateWith([ME]));
    report();
    expect(bars("rack-1")).toEqual([true, true, true]);
    expect(bars("studio")).toEqual([false]);
    expect(region("Slots").textContent).toContain("3 held on rack-1, offline");
  });

  it("counts them in the headers of Building and Gate, where a press goes from one to the next", async () => {
    await open();
    say(stateWith([ME]));
    report();
    expect(within(region("Gate")).getByRole("button", { name: "1 on an offline machine: go to the next" }).textContent).toBe("1 offline");
    const go = within(region("Building")).getByRole("button", { name: "2 on an offline machine: go to the next" });
    const chosen = () => within(region("Building")).getAllByRole("article").filter((a) => a.getAttribute("aria-current") === "true").map((a) => a.getAttribute("aria-label"));
    fireEvent.click(go);
    expect(chosen()).toEqual(["issue 2"]);
    fireEvent.click(go);
    expect(chosen()).toEqual(["issue 4"]);
    fireEvent.click(go);
    expect(chosen()).toEqual(["issue 2"]);
  });

  it("lists on the machine's alert the runs it took with it, and goes to one", async () => {
    const { reread } = await open();
    say(stateWith([ME]));
    report();
    raised = [alert];
    await reread();
    const need = await screen.findByRole("article", { name: alert.title });
    expect(within(need).getByText("Went offline just now · 3 runs are out of reach on it")).toBeDefined();
    fireEvent.click(within(need).getByRole("button", { name: "Go to #3: issue 3" }));
    expect((await screen.findByRole("complementary", { name: "Peek" })).textContent).toBe("o__r__3__1");
  });
});

describe("a daemon restart", () => {
  it("keeps the board as it was until each machine and factory has reported again, and says who it waits for", async () => {
    raised = [idle];
    const { reread } = await open();
    await screen.findByRole("article", { name: "demo is idle" });
    await restart();
    raised = [alert];
    await reread();
    say(stateWith([ME]));
    say({ type: "factory_status", protocol: 1, status: { ...status, holds: false, runs: [] } });

    expect(within(region("Building")).getAllByRole("article")).toHaveLength(3);
    expect(within(region("Gate")).getAllByRole("article")).toHaveLength(1);
    expect(within(card("issue 4")).getByText("Working")).toBeDefined();
    expect(within(region("Need you")).getAllByRole("article").map((a) => a.getAttribute("aria-label"))).toEqual(["demo is idle"]);
    expect(region("Slots").textContent).not.toContain("offline");
    expect(bars("rack-1")).toEqual([true, true, true]);
    expect(spins(card("issue 2"))).toBe(false);
    expect(screen.getByText(/Waiting to hear from rack-1 again/)).toBeDefined();

    raised = [];
    say(stateWith([ME, OTHER]));
    report();
    await waitFor(() => expect(within(region("Need you")).queryAllByRole("article")).toEqual([]));
    expect(screen.queryByText(/Waiting to hear/)).toBeNull();
    expect(screen.getByText("Everything is live again.")).toBeDefined();
    expect(spins(card("issue 2"))).toBe(true);
  });

  it("names a machine that did not come back, and does not say that everything is live", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      await open();
      await restart();
      for (let part = 0; part < 4; part++) {
        say(stateWith([ME]));
        report();
        await act(() => vi.advanceTimersByTimeAsync(BACK_WITHIN / 4 + 100));
      }
      expect(screen.getByText("rack-1 did not come back.")).toBeDefined();
      expect(screen.queryByText("Everything is live again.")).toBeNull();
      expect(screen.queryByText(/Waiting to hear/)).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
