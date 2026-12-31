import { act, fireEvent, screen, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, SessionState } from "../api";
import type { AttentionItem } from "../attention/attention";
import type { MachineView, WorkspaceView } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { heldUp, liveRun, ME, OTHER, waitingIssue } from "../test-fixtures";
import { TerminalActions } from "../TerminalMenu";
import { fakeDaemon, FakeSocket, json, renderApp, withFleet } from "../test-utils";
import { NeedView } from "./NeedView";
import type { FlowBoard, FlowCard, FlowTerminal } from "./place";

vi.mock("../TerminalPane", () => ({ TerminalPane: ({ id, readOnly }: { id: string; readOnly: boolean }) => <div data-testid={`terminal ${id}`} data-readonly={readOnly} className="xterm" tabIndex={0} /> }));

const NOW = 1_800_000_000_000;
const MIN = 60_000;
const projects: Project[] = [{ id: "p0", name: "shop", repo: "https://github.com/o/r" }];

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

const item = (kind: string, extra: Partial<AttentionItem> = {}): AttentionItem => ({ id: kind, kind, project: null, machine: ME, machine_name: "studio", what: "what", todo: "", terminal: null, issue_url: null, pr_url: null, retryable: false, ...extra });

const base = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "manual", column: "need", project: "p0", title: "", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

function manual(key: string, state: SessionState, extra: Partial<FlowCard> = {}, on = ME): FlowCard {
  const workspace: WorkspaceView = { id: key, name: key, branch: key, base: "main", project: "shop", projectId: "p0", sessions: [{ id: `s-${key}`, model: "opus", name: "claude", state, terminal: `t-${key}` }], shells: [] };
  const machine: MachineView = { id: on, name: "studio", listed: true, status: "online", sample: null, workspaces: [workspace] };
  const lead: FlowTerminal = { kind: "session", terminal: `t-${key}`, session: `s-${key}`, state, since: NOW - 34 * MIN, machine, workspace: key };
  return base({ key, title: key, workspaces: [{ workspace, machine }], terminals: [lead], lead, ...extra });
}

const asks = (): FlowCard => {
  const run = heldUp({ run: "o__r__7__1", kind: "needs_info", reason: "Keep the password?", title: "Sign in with a passkey", held_since: NOW - 47 * MIN });
  return base({ key: run.run, kind: "run", issue: 7, issueUrl: "https://github.com/o/r/issues/7", title: "Sign in with a passkey", run: { item: run, held: "needs_info" }, items: [item("run_needs_info", { todo: "Answer them in a comment on the issue" })] });
};
const stuck = (): FlowCard => {
  const run = heldUp({ run: "o__r__9__1", kind: "stuck", reason: "The gate failed 3 times", title: "Retry webhooks" });
  return base({ key: run.run, kind: "run", issue: 9, issueUrl: "https://github.com/o/r/issues/9", title: "Retry webhooks", run: { item: run, held: "stuck" }, items: [item("run_stuck", { id: "run_stuck:9", retryable: true, todo: "Fix the cause" })] });
};
const waiting = () => manual("login", "waiting_for_you", { items: [item("session_waiting", { terminal: "t-login", what: "login waits", todo: "Open its terminal and answer it" })] });
const blocked = (issue: number, by: number): FlowCard => base({ key: `p0#${issue}`, kind: "ready", column: "next", issue, title: `issue ${issue}`, blocked: true, ready: waitingIssue({ issue, title: `issue ${issue}`, blocked_by: [{ number: by }] }) });

const boardOf = (need: FlowCard[], rest: Partial<FlowBoard["columns"]> = {}): FlowBoard => ({ columns: { need, next: [], building: [], gate: [], merge: [], ...rest }, offBoard: [] });

const closed = vi.fn();
const held: { set?: (board: FlowBoard) => void } = {};
const setBoard = (board: FlowBoard) => held.set!(board);
const hold = (set: (board: FlowBoard) => void) => {
  held.set = set;
};

function Host({ first, start, all }: { first: FlowBoard; start: string; all?: FlowBoard }) {
  const [board, set] = useState(first);
  const [at, setAt] = useState(start);
  const [open, setOpen] = useState(true);
  useEffect(() => hold(set), []);
  if (!open) return <button onClick={() => setOpen(true)}>Open it again</button>;
  const close = () => {
    closed();
    setOpen(false);
  };
  return <NeedView board={board} all={all ?? board} at={at} projects={projects} machines={[]} here={ME} now={NOW} onGo={(card) => setAt(card.key)} onClose={close} />;
}

async function show(board: FlowBoard, start = board.columns.need[0].key, routes: Parameters<typeof fakeDaemon>[0] = {}) {
  const daemon = fakeDaemon(routes);
  await renderApp(
    withFleet(
      <Shell.Provider value={shell}>
        <Host first={board} start={start} />
      </Shell.Provider>,
    ),
  );
  return daemon;
}

const view = () => screen.getByRole("dialog", { name: "NEED YOU" });
const title = () => within(view()).getByRole("heading", { level: 3, name: /^(login|Sign in with a passkey|Retry webhooks|idle-one)$/ }).textContent;
const key = (name: string) => fireEvent.keyDown(document.activeElement!, { key: name });

beforeEach(() => {
  closed.mockReset();
  FakeSocket.install();
});
afterEach(() => vi.unstubAllGlobals());

describe("going through what needs you", () => {
  it("shows one card whole: why, for how long, what to do about it and what it holds back", async () => {
    await show(boardOf([asks()], { next: [blocked(11, 7), blocked(12, 7), blocked(13, 9)] }));
    expect(title()).toBe("Sign in with a passkey");
    expect(within(view()).getByText("Keep the password?")).toBeDefined();
    expect(within(view()).getByText("for 47m")).toBeDefined();
    expect(within(view()).getByText("Answer them in a comment on the issue")).toBeDefined();
    expect(within(view()).getByRole("heading", { name: "HOLDS BACK 2" })).toBeDefined();
    expect(within(view()).getByText("issue 12")).toBeDefined();
    expect(within(view()).queryByText("issue 13")).toBeNull();
  });

  it("counts what a card holds back when a filter hides Up next", async () => {
    fakeDaemon({});
    const all = boardOf([asks()], { next: [blocked(11, 7), blocked(12, 7)] });
    await renderApp(
      withFleet(
        <Shell.Provider value={shell}>
          <Host first={boardOf([asks()])} start={asks().key} all={all} />
        </Shell.Provider>,
      ),
    );
    expect(within(view()).getByRole("heading", { name: "HOLDS BACK 2" })).toBeDefined();
    expect(within(view()).getByRole("list", { name: "What needs you" }).textContent).toContain("holds back 2");
  });

  it("counts the whole chain a card holds back, as What holds work back does", async () => {
    await show(boardOf([asks()], { next: [blocked(11, 7), blocked(12, 11), blocked(13, 9)] }));
    expect(within(view()).getByRole("heading", { name: "HOLDS BACK 2" })).toBeDefined();
    expect(within(view()).getByRole("list", { name: "What needs you" }).textContent).toContain("holds back 2");
  });

  it("offers Resume for a scheduled session its limit stopped, as the board does", async () => {
    fakeDaemon({});
    const over = item("scheduled_over_limit", { id: "scheduled_over_limit:s7", title: "Scheduled session over its limit", detail: "nightly-deps stopped after 120 minutes" });
    const machine: MachineView = { id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [], settled: [{ id: "s7", terminal: "t7", model: "opus", name: "nightly-deps", workspace: "nightly", workspaceId: "w-gone", state: "finished", since: NOW - 60 * MIN }] };
    await renderApp(
      withFleet(
        <Shell.Provider value={shell}>
          <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}}>
            <Host first={boardOf([base({ key: over.id, kind: "alert", items: [over] })])} start={over.id} />
          </TerminalActions>
        </Shell.Provider>,
        { machines: [machine] },
      ),
    );
    expect(within(view()).getByText("nightly-deps stopped after 120 minutes")).toBeDefined();
    expect(within(view()).getByRole("button", { name: "Resume" }).hasAttribute("data-primary")).toBe(true);
  });

  it("links questions to their issue, first among the buttons, and leaves a run Retry can send on to Retry", async () => {
    await show(boardOf([asks(), stuck()]));
    expect(within(view()).getByRole("link", { name: "Answer on #7" }).getAttribute("href")).toBe("https://github.com/o/r/issues/7");
    key("j");
    expect(within(view()).queryByRole("link", { name: "Open #9" })).toBeNull();
    expect(within(view()).getByRole("button", { name: "Retry" }).hasAttribute("data-primary")).toBe(true);
  });

  it("keeps the Director's sendable answer first, and the link to the issue second to it", async () => {
    const accent = "bg-(--flow-accent)";
    const link = () => within(view()).getByRole("link", { name: "Answer on #7" });
    const drafted = asks();
    drafted.run!.item = { ...drafted.run!.item, draft: { kind: "needs_info", state: "drafted", answer: { text: "Keep it.", citations: [], learnings: [] } } } as never;
    await show(boardOf([drafted]));
    const send = within(view()).getByRole("button", { name: "Send answer" });
    expect(send.hasAttribute("data-primary")).toBe(true);
    expect(send.className).toContain(accent);
    expect(link().className.split(" ")).not.toContain(accent);
    act(() => setBoard(boardOf([asks()])));
    expect(within(view()).queryByRole("button", { name: "Send answer" })).toBeNull();
    expect(link().className.split(" ")).toContain(accent);
  });

  it("goes along with J, K and the arrows, says where it is, and stops at the ends", async () => {
    await show(boardOf([waiting(), asks(), stuck()]));
    expect(within(view()).getByText("1 of 3")).toBeDefined();
    expect(within(view()).getByRole("button", { name: "Previous" })).toHaveProperty("disabled", true);
    key("j");
    expect(title()).toBe("Sign in with a passkey");
    key("ArrowRight");
    expect(within(view()).getByText("3 of 3")).toBeDefined();
    key("j");
    expect(title()).toBe("Retry webhooks");
    key("k");
    key("ArrowLeft");
    expect(title()).toBe("login");
  });

  it("leaves the arrows to a focused radio, and still takes J", async () => {
    await show(boardOf([waiting(), asks(), stuck()]));
    key("j");
    const radio = document.createElement("input");
    radio.type = "radio";
    view().append(radio);
    expect(fireEvent.keyDown(radio, { key: "ArrowRight" })).toBe(true);
    expect(fireEvent.keyDown(radio, { key: "ArrowLeft" })).toBe(true);
    expect(title()).toBe("Sign in with a passkey");
    fireEvent.keyDown(radio, { key: "j" });
    expect(title()).toBe("Retry webhooks");
  });

  it("lists every card beside it, and goes to the one pressed", async () => {
    await show(boardOf([waiting(), asks(), stuck()], { next: [blocked(11, 9)] }));
    const rows = within(within(view()).getByRole("list", { name: "What needs you" })).getAllByRole("button");
    expect(rows).toHaveLength(3);
    expect(rows[0].getAttribute("aria-current")).toBe("true");
    expect(rows[0].textContent).toContain("Waiting for you34m");
    expect(rows[2].textContent).toContain("holds back 1");
    fireEvent.click(rows[2]);
    expect(title()).toBe("Retry webhooks");
  });

  it("puts a waiting session's terminal under its question, and leaves J to it while it has the keyboard", async () => {
    await show(boardOf([waiting(), asks()]));
    const terminal = within(view()).getByTestId("terminal t-login");
    terminal.focus();
    key("j");
    expect(title()).toBe("login");
    expect(within(view()).queryByRole("textbox")).toBeNull();
  });

  it("closes on Esc, and the Esc never reaches the terminal", async () => {
    await show(boardOf([waiting()]));
    const terminal = within(view()).getByTestId("terminal t-login");
    const reached = vi.fn();
    terminal.addEventListener("keydown", reached);
    fireEvent.keyDown(terminal, { key: "Escape" });
    expect(closed).toHaveBeenCalled();
    expect(reached).not.toHaveBeenCalled();
  });
});

describe("a card dealt with", () => {
  it("stays on screen, says where it went, and Next goes to the card now in its place", async () => {
    const [login, passkey, webhooks] = [waiting(), asks(), stuck()];
    await show(boardOf([login, passkey, webhooks]), passkey.key);
    act(() => setBoard(boardOf([login, webhooks], { building: [{ ...passkey, column: "building" }] })));
    expect(title()).toBe("Sign in with a passkey");
    expect(within(view()).getByText("It no longer needs you. It is in Building now.")).toBeDefined();
    expect(within(view()).getByText("2 left")).toBeDefined();
    expect(within(view()).queryByRole("link", { name: "Answer on #7" })).toBeNull();
    key("j");
    expect(title()).toBe("Retry webhooks");
  });

  it("follows an issue the factory took up again to its new card, and shows the new run once it needs you", async () => {
    const [card, other] = [stuck(), asks()];
    const run = heldUp({ run: "o__r__9__2", kind: "stuck", reason: "The build ran out of time", title: "Retry webhooks" });
    const again: FlowCard = { ...card, key: run.run, run: { item: run, held: "stuck" } };
    await show(boardOf([card, other]));
    act(() => setBoard(boardOf([other], { next: [base({ key: "p0#9", kind: "ready", column: "next", issue: 9, title: "Retry webhooks", ready: waitingIssue({ issue: 9, title: "Retry webhooks" }) })] })));
    expect(within(view()).getByText("It no longer needs you. It is in Up next now.")).toBeDefined();
    act(() => setBoard(boardOf([other], { building: [{ ...again, column: "building" }] })));
    expect(within(view()).getByText("It no longer needs you. It is in Building now.")).toBeDefined();
    expect(title()).toBe("Retry webhooks");
    act(() => setBoard(boardOf([other, again])));
    expect(within(view()).getByText("2 of 2")).toBeDefined();
    expect(within(view()).getByText("The build ran out of time")).toBeDefined();
    expect(within(view()).queryByText(/no longer needs you/)).toBeNull();
  });

  it("lets nobody type into its terminal once its run is at the gate", async () => {
    const at = (gating: boolean): FlowCard => ({ ...waiting(), kind: "run", issue: 7, column: gating ? "gate" : "need", run: { item: liveRun({ run: "o__r__7__1", gating }) } });
    await show(boardOf([at(false)]));
    const terminal = () => within(view()).getByTestId("terminal t-login").dataset.readonly;
    expect(terminal()).toBe("false");
    act(() => setBoard(boardOf([], { gate: [at(true)] })));
    expect(within(view()).getByText("It no longer needs you. It is in Gate now.")).toBeDefined();
    expect(terminal()).toBe("true");
  });

  it("says when it left the board, and when nothing is left", async () => {
    const card = stuck();
    await show(boardOf([card]));
    act(() => setBoard(boardOf([])));
    expect(title()).toBe("Retry webhooks");
    expect(within(view()).getByText("It no longer needs you, and it has left the board.")).toBeDefined();
    expect(within(view()).getByText("Nothing needs you")).toBeDefined();
    expect(within(view()).getByRole("button", { name: "Next" })).toHaveProperty("disabled", true);
  });

  it("retries a stuck run from here and says it was sent", async () => {
    const daemon = await show(boardOf([stuck()]), undefined, { "POST /api/attention/:id/retry": () => new Response(null, { status: 204 }), "GET /api/attention": () => json(200, { items: [] }) });
    fireEvent.click(within(view()).getByRole("button", { name: "Retry" }));
    expect(await within(view()).findByText("Retry sent. The factory takes the issue up on its next pass.")).toBeDefined();
    expect(daemon.reads.filter((call) => call.method === "POST" && call.url.endsWith("/retry"))).toHaveLength(1);
  });
});

describe("a workspace that stopped", () => {
  it("says why it is here and takes a reply, which goes to its terminal", async () => {
    await show(boardOf([manual("idle-one", "idle"), asks()]));
    expect(within(view()).getByText("Nothing runs here, and no pull request is ready for review.")).toBeDefined();
    const box = within(view()).getByRole("textbox", { name: "Reply to idle-one" });
    act(() => box.focus());
    key("j");
    expect(title()).toBe("idle-one");
    fireEvent.change(box, { target: { value: "Open a pull request" } });
    fireEvent.keyDown(box, { key: "Enter" });
    const socket = FakeSocket.last();
    expect(socket.url).toContain("/api/terminals/t-idle-one");
    act(() => socket.open());
    expect(new TextDecoder().decode(socket.sent[0] as Uint8Array)).toContain("Open a pull request");
    expect(await within(view()).findByText("Sent.")).toBeDefined();
  });

  it("keeps an unsent reply when Esc is pressed in it, and only then leaves", async () => {
    await show(boardOf([manual("idle-one", "idle")]));
    const box = within(view()).getByRole("textbox", { name: "Reply to idle-one" });
    act(() => box.focus());
    fireEvent.change(box, { target: { value: "half a thought" } });
    key("Escape");
    expect(closed).not.toHaveBeenCalled();
    expect(box).toHaveProperty("value", "half a thought");
    expect(document.activeElement).toBe(view());
    key("Escape");
    expect(closed).toHaveBeenCalled();
  });

  const reply = (name: string) => within(view()).getByRole<HTMLTextAreaElement>("textbox", { name: `Reply to ${name}` });
  const type = (name: string, value: string) => fireEvent.change(reply(name), { target: { value } });
  const press = (name: string) => fireEvent.click(within(view()).getByRole("button", { name }));
  const row = (n: number) => fireEvent.click(within(within(view()).getByRole("list", { name: "What needs you" })).getAllByRole("button")[n]);

  it("keeps a half-written reply for its own card, however you leave it and come back", async () => {
    await show(boardOf([manual("idle-one", "idle"), manual("idle-two", "idle"), asks()]));
    type("idle-one", "half a thought");
    press("Next");
    expect(reply("idle-two").value).toBe("");
    type("idle-two", "another");
    press("Previous");
    expect(reply("idle-one").value).toBe("half a thought");
    act(() => view().focus());
    key("j");
    expect(reply("idle-two").value).toBe("another");
    key("k");
    expect(reply("idle-one").value).toBe("half a thought");
    row(2);
    row(0);
    expect(reply("idle-one").value).toBe("half a thought");
    press("Back to the board");
    fireEvent.click(screen.getByRole("button", { name: "Open it again" }));
    expect(reply("idle-one").value).toBe("half a thought");
  });

  it("forgets a reply once it is sent, also when you moved on before it went", async () => {
    await show(boardOf([manual("idle-one", "idle"), asks()]));
    type("idle-one", "Open a pull request");
    press("Send");
    press("Next");
    const socket = FakeSocket.last();
    await act(async () => socket.open());
    expect(socket.sent).toHaveLength(2);
    press("Previous");
    expect(reply("idle-one").value).toBe("");
  });

  it("does not send a reply again, nor let it be edited, while it is on its way", async () => {
    await show(boardOf([manual("idle-one", "idle"), asks()]));
    type("idle-one", "Open a pull request");
    press("Send");
    press("Next");
    press("Previous");
    expect(reply("idle-one").readOnly).toBe(true);
    expect(within(view()).getByRole("button", { name: "Send" })).toHaveProperty("disabled", true);
    const socket = FakeSocket.last();
    fireEvent.submit(reply("idle-one").closest("form")!);
    expect(FakeSocket.last()).toBe(socket);
    await act(async () => socket.open());
    expect(reply("idle-one").value).toBe("");
    expect(reply("idle-one").readOnly).toBe(false);
  });

  it.each(["Enter", "Send"])("keeps the keyboard in the view while a reply sent with %s is on its way, and after", async (how) => {
    await show(boardOf([manual("idle-one", "idle"), asks()]));
    type("idle-one", "Open a pull request");
    const from = how === "Enter" ? reply("idle-one") : within(view()).getByRole("button", { name: "Send" });
    act(() => from.focus());
    if (how === "Enter") key("Enter");
    else press("Send");
    const at = how === "Enter" ? reply("idle-one") : view();
    expect(document.activeElement).toBe(at);
    expect(at).not.toHaveProperty("disabled", true);
    await act(async () => FakeSocket.last().open());
    expect(document.activeElement).toBe(at);
  });

  it("keeps a reply that could not be sent after you moved on", async () => {
    await show(boardOf([manual("idle-one", "idle"), asks()]));
    type("idle-one", "Open a pull request");
    press("Send");
    press("Next");
    await act(async () => FakeSocket.last().end(1006));
    expect(within(view()).queryByRole("alert")).toBeNull();
    press("Previous");
    expect(reply("idle-one").value).toBe("Open a pull request");
    expect(within(view()).getByRole("alert").textContent).toBe("Could not reach idle-one. Open its terminal to reply.");
    type("idle-one", "Open a pull request now");
    expect(within(view()).queryByRole("alert")).toBeNull();
  });

  it("stays on the session it opened with when another one becomes the card's lead, and goes there when asked", async () => {
    const both = (lead: number, ...states: SessionState[]): FlowCard => {
      const one = manual("pair", "idle");
      const terminals = states.map((state, i): FlowTerminal => ({ ...(one.lead as Extract<FlowTerminal, { kind: "session" }>), terminal: `t-${i}`, session: `s-${i}`, state }));
      const sessions = states.map((state, i) => ({ id: `s-${i}`, model: "opus", name: "claude", state, terminal: `t-${i}`, title: `talk ${i}` }));
      return { ...one, workspaces: [{ ...one.workspaces[0], workspace: { ...one.workspaces[0].workspace, sessions } }], terminals, lead: terminals[lead] };
    };
    await show(boardOf([both(0, "idle", "idle")]));
    type("talk 0", "first");
    act(() => setBoard(boardOf([both(1, "idle", "idle")])));
    expect(within(view()).getByTestId("terminal t-0")).toBeDefined();
    expect(reply("talk 0").value).toBe("first");
    press("Go to its other session: Idle");
    expect(within(view()).getByTestId("terminal t-1")).toBeDefined();
    expect(reply("talk 1").value).toBe("");
    act(() => setBoard(boardOf([{ ...both(0, "idle", "idle"), terminals: both(0, "idle", "idle").terminals.slice(0, 1) }])));
    expect(within(view()).getByTestId("terminal t-0")).toBeDefined();
    act(() => setBoard(boardOf([both(1, "idle", "idle")])));
    expect(within(view()).getByTestId("terminal t-0")).toBeDefined();
  });

  it("starts a new line on Shift+Enter and takes an input method's Enter, and sends neither", async () => {
    await show(boardOf([manual("idle-one", "idle")]));
    type("idle-one", "half a thought");
    fireEvent.keyDown(reply("idle-one"), { key: "Enter", shiftKey: true });
    fireEvent.keyDown(reply("idle-one"), { key: "Enter", isComposing: true });
    expect(FakeSocket.all).toHaveLength(0);
    expect(reply("idle-one").value).toBe("half a thought");
    expect(reply("idle-one").readOnly).toBe(false);
  });

  it("takes no reply for a session on another machine", async () => {
    await show(boardOf([manual("idle-one", "idle", {}, OTHER)]));
    expect(within(view()).queryByRole("textbox")).toBeNull();
  });

  it("takes no reply for a Vims session this machine only relays", async () => {
    const one = manual("idle-one", "idle");
    const lead = { ...(one.lead as Extract<FlowTerminal, { kind: "session" }>), relay: true as const };
    await show(boardOf([{ ...one, lead, terminals: [lead] }]));
    expect(within(view()).getByRole("region", { name: "Its terminal" })).toBeDefined();
    expect(within(view()).queryByRole("textbox")).toBeNull();
  });
});
