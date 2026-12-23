import type { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { type ReactNode, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { LiveRun, RunEvent } from "../api";
import { factoryKey } from "../factory";
import type { MachineView } from "../fleet";
import { liveRun, ME, OTHER } from "../test-fixtures";
import { fakeDaemon, json, renderApp, type Routes, withFleet } from "../test-utils";
import { FlowPeek } from "./FlowPeek";
import type { Column, FlowBoard, FlowCard } from "./place";
import { FlowBoardContext } from "./useFlowBoard";

const MIN = 60_000;
const HEAD = "9f3c1ab000000000000000000000000000000000";
const BASE = "1111111000000000000000000000000000000000";
const COMMENT = "https://github.com/o/r/pull/101#issuecomment-1";
const start = Date.now() - 60 * MIN;
const projects = [{ id: "p0", name: "alpha", repo: "https://github.com/o/r" }];
const machine = (id: string, name: string, status: MachineView["status"] = "online"): MachineView => ({ id, name, listed: true, status, sample: null, workspaces: [] });
const fleet = [machine(ME, "studio"), machine(OTHER, "rack-1")];

const step = (minute: number, text: string): RunEvent => ({ event: "step_changed", data: { step: text }, generation: 1, ms: start + minute * MIN });
const claimed: RunEvent = { event: "claimed", data: { machine: ME, github_user: "b" }, generation: 1, ms: start };

function card(issue: number, column: Column, run: Partial<LiveRun> = {}): FlowCard {
  const prUrl = `https://github.com/o/r/pull/${issue + 100}`;
  const item = liveRun({ run: `o__r__${issue}__1`, title: `issue ${issue}`, pr_url: prUrl, gating: column === "gate", gate_at: start, ...run });
  return { key: item.run, kind: "run", column, project: "p0", issue, title: `issue ${issue}`, prUrl, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: item.activity === "gate_slot", blocked: false, run: { item } };
}

const events = (list: RunEvent[]): Routes => ({ "/api/factory/runs/:id": (_, url) => json(200, { run: decodeURIComponent(url.split("/").at(-1)!), events: [claimed, ...list] }) });
const gates = (client: QueryClient, max_gates: number) => void client.setQueryData(factoryKey, { settings: { max_gates }, projects: [] });

function peek(one: FlowCard, others: FlowCard[] = [], machines = fleet) {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const each of [one, ...others]) columns[each.column].push(each);
  return withFleet(
    <FlowBoardContext.Provider value={{ columns, offBoard: [] }}>
      <FlowPeek card={one} projects={projects} here={ME} onClose={() => {}} />
    </FlowBoardContext.Provider>,
    { machines },
  );
}

const region = (name = "At the gate") => screen.findByRole("region", { name });
const rows = (el: HTMLElement) => within(within(el).getByRole("list", { name: "Parts of the gate" })).getAllByRole("listitem").map((li) => li.textContent);

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("the gate in the peek", () => {
  it("says which attempt it is on, where, what passed, what it waits for and what is left", async () => {
    fakeDaemon(
      events([
        step(0, `gate-requested 1 1 ${HEAD} ${BASE} ${OTHER}`),
        step(6, "gate-ended 1 0"),
        step(6, `gate-session-requested 1 2 ${HEAD} ${BASE} ${OTHER} ["a","b"]`),
        step(9, "gate-receipt-passed 2"),
        step(56, `review-session-requested 1 3 ${HEAD} ${OTHER} w3`),
      ]),
    );
    await renderApp(peek(card(1, "gate", { activity: "reviewing", activity_since: start + 56 * MIN, gate_machine: OTHER })));
    const at = await region();
    expect((await within(at).findByRole("status")).textContent).toBe("Waiting for the review");
    expect(within(at).getByRole("status").className).toBe("sr-only");
    expect(at.textContent).toContain("attempt 1 · rack-1 · 9f3c1ab");
    expect(rows(at)).toEqual(["Test suitepassed6m", "Acceptance criteriapassed2 criteria3m", "Reviewin progress4m so far"]);
    expect(within(at).queryByRole("list", { name: "Earlier attempts" })).toBeNull();
  });

  it("names every part it waits for, and links the checks", async () => {
    fakeDaemon(events([step(50, `ci-waiting 1 ${HEAD} 1 0 ${BASE}`), step(55, `review-session-requested 1 3 ${HEAD} ${ME} w3`)]));
    await renderApp(peek(card(1, "gate", { activity: "reviewing" })));
    const at = await region();
    await within(at).findByText("Waiting for GitHub checks and the review");
    expect(within(at).getByRole("link", { name: "Read it on GitHub: GitHub checks" }).getAttribute("href")).toBe("https://github.com/o/r/pull/101/checks");
  });

  it("says why the attempt before failed, and which of its parts this one has not come to", async () => {
    fakeDaemon(
      events([
        step(0, `ci-waiting 1 ${HEAD} 1 0 ${BASE}`),
        step(2, `review-session-requested 1 2 ${HEAD} ${ME} w3`),
        step(9, `review-saved 2 open 1 3 ${HEAD} 2 0 0 ${COMMENT} F1,F2`),
        step(9, "gate-failing 1 review"),
        step(40, `ci-waiting 2 ${HEAD} 1 0 ${BASE}`),
      ]),
    );
    await renderApp(peek(card(1, "gate", { activity: "checks" })));
    const at = await region();
    const earlier = await within(at).findByRole("list", { name: "Earlier attempts" });
    expect(earlier.textContent).toBe("Attempt 1 failed at the review3/5 · 2 blockersRead it");
    expect(within(earlier).getByRole("link").getAttribute("href")).toBe(COMMENT);
    expect(rows(at)[1]).toBe("Reviewnot startedran in an earlier attempt, not started in this one");
  });

  it("says who holds the gate slots a run waits for, and goes to one", async () => {
    fakeDaemon(events([step(48, "gate-queued 1 gate 0")]));
    const holders = [card(2, "gate", { holds_gate: true, gate_machine: OTHER, gate_at: start + 50 * MIN }), card(3, "gate", { holds_gate: true })];
    const { router, client } = await renderApp(peek(card(1, "gate", { activity: "gate_slot", activity_since: start + 48 * MIN }), [...holders, card(4, "gate", { activity: "gate_slot" })]));
    act(() => gates(client, 2));
    const at = await region();
    expect(within(at).getByRole("status").textContent).toBe("Waiting for a gate machine12m");
    expect(at.textContent).toContain("All 2 gate slots are taken, so it waits for one of these to end · 1 other run waits too");
    const list = within(at).getByRole("list", { name: "Runs that hold a gate slot" });
    expect(within(list).getAllByRole("button").map((b) => b.textContent)).toEqual(["#2issue 2rack-1 · 10m", "#3issue 31h 00m"]);
    fireEvent.click(within(list).getByRole("button", { name: /issue 2/ }));
    await waitFor(() => expect(router.state.location.search).toMatchObject({ card: "o__r__2__1" }));
  });

  it("says it waits for a machine when a gate slot is free", async () => {
    fakeDaemon(events([]));
    const { client } = await renderApp(peek(card(1, "gate", { activity: "gate_slot" }), [card(2, "gate", { holds_gate: true })]));
    act(() => gates(client, 5));
    expect((await region()).textContent).toContain("1 of 5 gate slots is taken, so it waits for a machine with room");
  });

  it("says why the gate could not run and that it is tried again", async () => {
    fakeDaemon(events([step(0, `gate-requested 1 1 ${HEAD} ${BASE} ${OTHER}`), step(3, "gate-could-not-run 1 1 2 2 its machine is gone")]));
    await renderApp(peek(card(1, "gate", { activity: "backing_off" }), [], [fleet[0], machine(OTHER, "rack-1", "offline")]));
    const at = await region();
    await within(at).findByText("its machine is gone · failed to run 2 times");
    expect(within(at).getByRole("status").textContent).toBe("Last known: The gate could not run, so the factory tries it again");
    expect(at.textContent).toContain("rack-1 (offline)");
  });

  it("tells a run that is building again what the gate sent it back for", async () => {
    fakeDaemon(events([step(0, `gate-requested 1 1 ${HEAD} ${BASE} ${ME}`), step(9, "gate-ended 1 101"), step(9, "gate-failing 1 command")]));
    await renderApp(peek(card(1, "building", { activity: "building" })));
    const at = await region("Last time at the gate");
    expect(within(at).getByRole("status").textContent).toBe("Attempt 1 failed at the test suite");
    expect(within(at).getByRole("status").className).not.toContain("sr-only");
    expect(rows(at)).toEqual(["Test suitefailed9m"]);
  });

  it("reads the record again when the run's activity changes, not on a timer, and keeps what it had when that fails", async () => {
    let list = [step(0, `gate-requested 1 1 ${HEAD} ${BASE} ${ME}`)];
    let ok = true;
    let reads = 0;
    fakeDaemon({
      "/api/factory/runs/:id": () => {
        reads += 1;
        return ok ? json(200, { run: "o__r__1__1", events: list }) : json(500, { error: "the store is busy" });
      },
    });
    let rerender: (ui: ReactNode) => void = () => {};
    function Changing() {
      const [ui, setUi] = useState<ReactNode>(peek(card(1, "gate", { activity: "gate_running" })));
      rerender = setUi;
      return ui;
    }
    await renderApp(<Changing />);
    await within(await region()).findByText("Waiting for the test suite");
    expect(reads).toBe(1);
    list = [...list, step(5, "gate-ended 1 0"), step(5, `gate-session-requested 1 2 ${HEAD} ${BASE} ${ME}`)];
    act(() => rerender(peek(card(1, "gate", { activity: "gate_session" }))));
    await within(await region()).findByText("Waiting for the acceptance criteria");
    expect(reads).toBe(2);
    ok = false;
    act(() => rerender(peek(card(1, "gate", { activity: "reviewing" }))));
    await within(await region()).findByText("Could not read the gate's record: the store is busy.");
    expect(rows(await region())).toHaveLength(2);
  });

  it("claims no state for a run in Building when its record could not be read, and keeps the card's words at the gate", async () => {
    fakeDaemon({ "/api/factory/runs/:id": () => json(500, { error: "the store is busy" }) });
    await renderApp(peek(card(1, "building", { activity: "building" })));
    const building = await region("Last time at the gate");
    await within(building).findByText("Could not read the gate's record: the store is busy.");
    expect(within(building).queryByRole("status")).toBeNull();
    cleanup();
    await renderApp(peek(card(2, "gate", { activity: "gate_running" })));
    const gate = await region();
    await within(gate).findByText("Could not read the gate's record: the store is busy.");
    expect(within(gate).getByRole("status").textContent).toBe("Running the test suite");
  });

  it("shows nothing for a run whose record names no gate step, nor for one that never reached the gate", async () => {
    let reads = 0;
    fakeDaemon({ "/api/factory/runs/:id": () => ((reads += 1), json(200, { run: "o__r__1__1", events: [claimed] })) });
    await renderApp(peek(card(1, "gate")));
    await waitFor(() => expect(screen.queryByRole("region", { name: "At the gate" })).toBeNull());
    expect(reads).toBe(1);
    cleanup();
    await renderApp(peek(card(2, "building", { gate_at: undefined, gate_attempt: 1 })));
    expect(reads).toBe(1);
  });

  it("still shows the gate in CI that passed once a feedback round has the run in Building again", async () => {
    const events = [`ci-waiting 1 ${HEAD} 3 99 ${BASE}`, `gate-passed ${HEAD} 1`, "gate-ready-marked 1"].map((text, i) => step(i, text));
    fakeDaemon({ "/api/factory/runs/:id": () => json(200, { run: "o__r__1__1", events }) });
    await renderApp(peek(card(1, "building", { gate_at: undefined, built_at: start, gate_attempt: 1 })));
    const shown = await screen.findByRole("region", { name: "Last time at the gate" });
    expect(within(shown).getByRole("status").textContent).toBe("The gate passed");
  });

  it("shows a run the gate in CI sent back what it was sent back for", async () => {
    const at = (event: string, data: Record<string, unknown>, ms: number) => ({ event, data, generation: 1, ms });
    const events = [
      at("step_changed", { step: `ci-waiting 1 ${"a".repeat(40)} 3 99 ${"b".repeat(40)}` }, start),
      at("gate_command", { attempt: 1, command: "required check e2e", exit_code: 1, duration_ms: 0 }, start + MIN),
      at("step_changed", { step: "gate-failing 1 checks" }, start + MIN),
    ];
    fakeDaemon({ "/api/factory/runs/:id": () => json(200, { run: "o__r__1__1", events }) });
    await renderApp(peek(card(1, "building", { gate_at: undefined, gate_attempt: 2 })));
    const shown = await screen.findByRole("region", { name: "Last time at the gate" });
    expect(within(shown).getByRole("status").textContent).toBe("Attempt 1 failed at GitHub checks");
    expect(shown.textContent).toContain("e2e failed");
  });
});
