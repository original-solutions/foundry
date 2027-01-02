import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "../api";
import { emptyState, fleet } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { ME, settings, terminal, workspace } from "../test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "../test-utils";
import { NeedView } from "./NeedView";
import type { FlowBoard, FlowCard, FlowTerminal } from "./place";

const shell: ShellValue = {
  openJump: () => {},
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

afterEach(() => vi.unstubAllGlobals());

describe("going through what needs you, on an ended session", () => {
  it("resumes it from its terminal, since no row there has Resume", async () => {
    const now = Date.now();
    const session: AnyRecord = {
      kind: "session",
      owner: ME,
      version: 3,
      deleted: false,
      body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state: "finished", name: null, since: now, conversation: "c1" },
    };
    const records = [workspace(ME, "w1", "login"), terminal(ME, "t1", "w1", "running", { deleted: true, version: 2 }), session];
    const machines = fleet(records, settings(), {}, [ME]);
    const lead: FlowTerminal = { kind: "session", terminal: "t1", session: "s1", state: "finished", since: now, machine: machines[0], workspace: "w1" };
    const card: FlowCard = { key: "login", kind: "manual", column: "need", project: "p0", title: "login", workspaces: [], terminals: [lead], lead, items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false };
    const board: FlowBoard = { columns: { need: [card], next: [], building: [], gate: [], merge: [] }, offBoard: [] };
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(200, { terminal: "t9" }) });
    const { router } = await renderApp(
      withFleet(
        <Shell.Provider value={shell}>
          <NeedView board={board} all={board} at="login" projects={[]} machines={machines} here={ME} now={now} onGo={() => {}} onClose={() => {}} />
        </Shell.Provider>,
        { state: { ...emptyState, synced: true, records }, machines },
      ),
    );
    fireEvent.click(within(screen.getByRole("region", { name: "Its terminal" })).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
  });
});
