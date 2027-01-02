import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { type ReactNode, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "../api";
import { emptyState, fleet } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { TerminalActions, useTerminalActions } from "../TerminalMenu";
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
const login: FlowCard = { key: "login", kind: "manual", column: "need", project: "p0", title: "login", workspaces: [], terminals: [lead], lead, items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false };
const other: FlowCard = { ...login, key: "other", title: "other", terminals: [], lead: undefined };
const board: FlowBoard = { columns: { need: [login, other], next: [], building: [], gate: [], merge: [] }, offBoard: [] };

function Going({ children }: { children?: ReactNode }) {
  const [at, setAt] = useState("login");
  return (
    <Shell.Provider value={shell}>
      <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
        {children}
        <NeedView board={board} all={board} at={at} projects={[]} machines={machines} here={ME} now={now} onGo={(card) => setAt(card.key)} onClose={() => {}} />
      </TerminalActions>
    </Shell.Provider>
  );
}

const show = (children?: ReactNode) => renderApp(withFleet(<Going>{children}</Going>, { state: { ...emptyState, synced: true, records }, machines }));
const pane = () => within(screen.getByRole("region", { name: "Its terminal" }));
const button = (name: string) => pane().getByRole<HTMLButtonElement>("button", { name });
const leave = () => {
  fireEvent.click(screen.getByRole("button", { name: "Next" }));
  expect(screen.queryByRole("button", { name: /^Resum/ })).toBeNull();
};
const comeBack = () => fireEvent.click(screen.getByRole("button", { name: "Previous" }));
const unsettles = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((r) => r.url.endsWith("/unsettle"));

describe("going through what needs you, on an ended session", () => {
  it("resumes it from its terminal, since no row there has Resume", async () => {
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(200, { terminal: "t9" }) });
    const { router } = await show();
    fireEvent.click(button("Resume"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
  });

  it("still reads Resuming… after another card, sends no second call, and shows a refusal that came meanwhile", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>((resolve) => (answer = resolve)) });
    await show();
    fireEvent.click(button("Resume"));
    await waitFor(() => expect(button("Resuming…").disabled).toBe(true));
    leave();
    comeBack();
    expect(button("Resuming…").disabled).toBe(true);
    fireEvent.click(button("Resuming…"));
    expect(unsettles(daemon)).toHaveLength(1);
    leave();
    await act(async () => answer(json(409, { error: "Another worktree has it" })));
    comeBack();
    expect(pane().getByRole("alert").textContent).toBe("Another worktree has it");
    expect(button("Resume").disabled).toBe(false);
  });

  it("waits for a resume of the same session started elsewhere on the page", async () => {
    const daemon = fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>(() => {}) });
    const Elsewhere = () => {
      const at = useTerminalActions();
      return <button onClick={() => void at?.resume("s1", "login")}>Elsewhere</button>;
    };
    await show(<Elsewhere />);
    fireEvent.click(screen.getByRole("button", { name: "Elsewhere", hidden: true }));
    await waitFor(() => expect(button("Resuming…").disabled).toBe(true));
    fireEvent.click(button("Resuming…"));
    expect(unsettles(daemon)).toHaveLength(1);
  });
});
