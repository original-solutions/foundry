import { act, fireEvent, screen, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "../api";
import { emptyState, fleet, withFactory } from "../fleet";
import type { FleetViewValue } from "../FleetView";
import type { ReviewSession } from "../generated/wire";
import { Shell, type ShellValue } from "../pages";
import { factoryStatus, liveRun, ME, sample, session, settings, terminal, workspace } from "../test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, withBoard, withFleet } from "../test-utils";
import { FlowRoute } from "./FlowPage";

vi.mock("../TerminalPane", () => ({ TerminalPane: ({ id }: { id: string }) => <div data-testid="pane" data-terminal={id} /> }));

const RUN = "fac/12-1";
const SETTINGS = settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }], projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] });
const noShell: ShellValue = { openJump: () => {}, openKeys: () => {}, openCreate: () => {}, openSchedule: () => {}, openChanges: () => {}, openSteps: () => {}, started: () => {}, notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} } };

const reviewer = (persona: string, review: Partial<ReviewSession> = {}, closed = false): AnyRecord[] => {
  const made = session(ME, `s-${persona}`, "gate", `t-${persona}`, closed ? "finished" : "working", { since: Date.now() });
  if (made.kind !== "session") throw new Error("not a session");
  const panel = [
    { id: "security", name: "Security" },
    { id: "correctness", name: "Correctness" },
  ];
  return [terminal(ME, `t-${persona}`, "gate", closed ? "exited" : "running", { deleted: closed }), { ...made, body: { ...made.body, conversation: "c", review: { pull_request: 41, round: 3, persona, head: "abc", panel, ...review } } }];
};

const seen = (...reviewers: AnyRecord[][]): Partial<FleetViewValue> => {
  const factory = { p1: { ...factoryStatus("p1", {}).p1, runs: [liveRun({ run: RUN, step: "building", pr_url: "https://github.com/o/r/pull/41", workspaces: ["gate"] })] } };
  const records = [sample(ME, 1), workspace(ME, "gate", "fac/12-1-g1"), terminal(ME, "bt", "gate"), session(ME, "b1", "gate", "bt", "idle"), ...reviewers.flat()];
  const state = { ...emptyState, synced: true, settings: SETTINGS, factory, records };
  return { state, sent: state, machines: withFactory(fleet(records, SETTINGS, {}, [ME]), factory), here: ME };
};

let swap: (next: Partial<FleetViewValue>) => void = () => {};
function Board({ first }: { first: Partial<FleetViewValue> }) {
  const [now, setNow] = useState(first);
  useEffect(() => {
    swap = (next) => act(() => setNow(next));
  }, []);
  return withFleet(withBoard(<Shell.Provider value={noShell}><FlowRoute /></Shell.Provider>), now);
}

const show = async (...reviewers: AnyRecord[][]) => {
  fakeDaemon({ "GET /api/factory": () => json(200, { projects: {}, machines: {} }), "POST /api/sessions/:id/trail": () => json(200, { steps: [] }) });
  await renderApp(<Board first={seen(...reviewers)} />, "/");
};
const card = () => screen.getByRole("article");
const line = () => within(card()).getByRole("button", { name: /^Review ·/ });
const peek = () => screen.getByRole("complementary", { name: /^Peek/ });
const rows = () => within(peek()).queryByRole("list", { name: "Review sessions" });

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});
afterEach(() => vi.unstubAllGlobals());

describe("a pull request's review on the Flow page", () => {
  it("opens the card's peek with the review open when a person clicks the line", async () => {
    await show(reviewer("security"), reviewer("correctness"));
    fireEvent.click(line());
    expect([...rows()!.children].map((row) => row.textContent)).toEqual(["SecurityWorkingOpen", "CorrectnessWorkingOpen", "CheckerWaits for the others"]);
    expect(within(peek()).getByTestId("pane").dataset.terminal).toBe("bt");
  });

  it("leaves the review closed when a person clicks the card, and opens it in that peek when they then click the line", async () => {
    await show(reviewer("security"));
    fireEvent.click(card());
    expect(rows()).toBeNull();
    fireEvent.click(line());
    expect(rows()).not.toBeNull();
  });

  it("follows the review's records from running to finished with no reload", async () => {
    await show(reviewer("security"), reviewer("correctness"));
    expect(line().textContent).toBe("Review · round 3 · no findings yet");
    fireEvent.click(line());
    swap(seen(reviewer("security", { findings: 2 }), reviewer("correctness")));
    expect(line().textContent).toBe("Review · round 3 · 2 findings");
    expect(rows()!.children[0].textContent).toBe("Security2 findingsOpen");
    const end = { outcome: "finished", end: { score: 4, open: 1 } } as const;
    swap(seen(reviewer("security", { findings: 2, ...end }, true), reviewer("correctness", { findings: 0, ...end }, true), reviewer("checker", { checked: { kept: 1, joined: 1 }, ...end }, true)));
    expect(line().textContent).toBe("Review · round 3 · 1 finding");
    expect([...rows()!.children].map((row) => row.textContent)).toEqual(["Security2 findingsResume", "CorrectnessNo findingsResume", "Checker1 kept · 1 joinedResume"]);
  });

  it("says what failed and why on an incomplete review", async () => {
    const end = { outcome: "incomplete", end: { why: "Correctness: it stopped before it answered" } } as const;
    await show(reviewer("security", { findings: 0, ...end }, true), reviewer("correctness", end, true));
    expect(line().textContent).toBe("Review · round 3 · incomplete");
    fireEvent.click(line());
    expect(within(peek()).getByText("Correctness: it stopped before it answered")).toBeDefined();
    expect(rows()!.children[1].textContent).toContain("Failed");
  });
});
