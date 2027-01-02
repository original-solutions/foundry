import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, SessionState } from "../api";
import { emptyState, type MachineView, type WorkspaceView } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { ME, session, terminal, workspace } from "../test-fixtures";
import { fakeDaemon as daemonWith, json, renderApp, type Routes, withFleet } from "../test-utils";
import { FlowCard } from "./FlowCard";
import { FlowPeek } from "./FlowPeek";
import type { FlowCard as Placed, FlowSession } from "./place";
import type { FlowReview, ReviewRow } from "./review";

const panes = vi.hoisted(() => ({ seen: [] as Record<string, unknown>[] }));

vi.mock("../TerminalPane", () => ({
  TerminalPane: (props: Record<string, unknown>) => {
    panes.seen.push(props);
    return <div data-testid="pane" data-terminal={String(props.id)} data-name={String(props.name)} data-readonly={String(props.readOnly)} />;
  },
}));

const studio: MachineView = { id: ME, name: "studio", listed: true, status: "online", sample: null, workspaces: [] };
const home: WorkspaceView = { id: "w1", name: "login-fix", branch: "login-fix", base: "main", project: "alpha", projectId: "p0", sessions: [], shells: [] };
const noShell = { openJump: () => {}, openKeys: () => {}, openCreate: () => {}, openSchedule: () => {}, openChanges: () => {}, openSteps: () => {}, started: () => {}, notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} } } satisfies ShellValue;

const builder: FlowSession = { kind: "session", terminal: "t1", session: "s1", state: "working", model: "opus", machine: studio, workspace: "w1" };

const seat = (id: string, state: SessionState = "working", extra: Partial<FlowSession> = {}): FlowSession => ({ kind: "session", terminal: `t-${id}`, session: `s-${id}`, state, model: "opus", machine: studio, workspace: "gate", ...extra });
const closed = (id: string) => seat(id, "finished", { settled: true });

const row = (persona: string, name: string, extra: Partial<ReviewRow> = {}): ReviewRow => ({ persona, name, state: "working", text: "Working", session: seat(persona), ...extra });

const running = (extra: Partial<FlowReview> = {}): FlowReview => ({
  project: "p0",
  pullRequest: 41,
  workspaces: ["gate"],
  state: "running",
  line: "Review · round 3 · 1 finding",
  count: "1 of 3 done",
  open: 1,
  rows: [
    row("security", "Security", { state: "done", text: "1 finding", warn: true }),
    row("correctness", "Correctness"),
    { persona: "checker", name: "Checker", state: "waiting", text: "Waits for the others" },
  ],
  ...extra,
});

const finished = (extra: Partial<FlowReview> = {}): FlowReview =>
  running({
    state: "finished",
    line: "Review · round 3 · 1 finding",
    count: "4/5",
    rows: [
      row("security", "Security", { state: "done", text: "1 finding", warn: true, session: closed("security") }),
      row("correctness", "Correctness", { state: "done", text: "No findings", session: closed("correctness") }),
      row("checker", "Checker", { state: "done", text: "1 kept", session: closed("checker") }),
    ],
    ...extra,
  });

const placed = (review: FlowReview | undefined): Placed => ({
  key: "k",
  kind: "manual",
  column: "building",
  project: "p0",
  title: "login-fix",
  workspaces: [{ workspace: home, machine: studio }],
  terminals: [builder],
  lead: builder,
  items: [],
  feedbackWaiting: false,
  dead: false,
  waitsForGateSlot: false,
  blocked: false,
  ...(review && { review }),
});

const record = (id: string, since = Date.now()): AnyRecord[] => {
  const made = session(ME, `s-${id}`, "gate", `t-${id}`, "finished", { since });
  if (made.kind !== "session") throw new Error("not a session");
  return [
    workspace(ME, "gate", "fac/41-1-g1"),
    terminal(ME, `t-${id}`, "gate", "exited", { deleted: true }),
    { ...made, body: { ...made.body, conversation: "c1", review: { pull_request: 41, round: 3, persona: id, head: "abc", outcome: "finished" } } },
  ];
};

let change: (next: { review?: FlowReview; asked?: object }) => void = () => {};

function Shown({ first, records }: { first: FlowReview | undefined; records: AnyRecord[] }) {
  const [now, setNow] = useState<{ review?: FlowReview; asked?: object }>({ review: first });
  useEffect(() => {
    change = (next) => act(() => setNow(next));
  }, []);
  return withFleet(
    <Shell.Provider value={noShell}>
      <FlowPeek card={placed(now.review)} projects={[]} here={ME} reviewed={now.asked} onClose={() => {}} />
    </Shell.Provider>,
    { connected: true, state: { ...emptyState, synced: true, records }, machines: [studio] },
  );
}

const peek = (first: FlowReview | undefined, records: AnyRecord[] = [], routes: Routes = {}) => {
  const daemon = daemonWith({ "POST /api/sessions/:id/trail": () => json(200, { steps: [] }), ...routes });
  return renderApp(<Shown first={first} records={records} />, "/").then(({ router }) => ({ daemon, router }));
};

const panel = () => screen.getByRole("region", { name: "Review" });
const header = () => within(panel()).getAllByRole("button")[0];
const list = () => within(panel()).queryByRole("list", { name: "Review sessions" });
const items = () => [...list()!.children] as HTMLElement[];
const openRow = (name: string) => fireEvent.click(within(list()!).getByRole("button", { name: new RegExp(`^${name}`) }));
const pane = () => screen.getByTestId("pane").dataset;

beforeEach(() => {
  panes.seen = [];
});
afterEach(() => vi.unstubAllGlobals());

describe("the review in the peek", () => {
  it("is one closed line that opens to a row for each persona and the checker", async () => {
    await peek(running());
    expect(header().textContent).toBe("Review · round 3 · 1 finding1 of 3 done");
    expect(header().getAttribute("aria-expanded")).toBe("false");
    expect(list()).toBeNull();
    fireEvent.click(header());
    expect(header().getAttribute("aria-expanded")).toBe("true");
    expect(items().map((item) => item.textContent)).toEqual(["Security1 findingOpen", "CorrectnessWorkingOpen", "CheckerWaits for the others"]);
    fireEvent.click(header());
    expect(list()).toBeNull();
  });

  it("is absent when the card has no review", async () => {
    await peek(undefined);
    expect(screen.queryByRole("region", { name: "Review" })).toBeNull();
  });

  it("leaves the session count and the terminal list to the card's own sessions", async () => {
    await peek(running());
    expect(screen.getByText("1 session · studio · login-fix")).toBeDefined();
    expect(within(screen.getByRole("list", { name: "Terminals" })).getAllByRole("button", { expanded: true })).toHaveLength(1);
  });

  it("opens one persona's terminal, where a person can type, and closes the one before", async () => {
    await peek(running());
    fireEvent.click(header());
    expect(pane().terminal).toBe("t1");
    openRow("Correctness");
    expect({ ...pane() }).toMatchObject({ terminal: "t-correctness", name: "Correctness", readonly: "false" });
    expect(within(items()[1]).getByTestId("pane")).toBeDefined();
    openRow("Security");
    expect(pane().terminal).toBe("t-security");
    expect(screen.getAllByTestId("pane")).toHaveLength(1);
  });

  it("has no button on a row whose session has not started", async () => {
    await peek(running());
    fireEvent.click(header());
    expect(within(items()[2]).queryByRole("button")).toBeNull();
  });

  it("changes as the review goes on, and stays open on the persona a person reads", async () => {
    await peek(running(), record("correctness"));
    fireEvent.click(header());
    openRow("Correctness");
    change({ review: finished() });
    expect(header().textContent).toBe("Review · round 3 · 1 finding4/5");
    expect(items().map((item) => item.querySelector("button, div")?.textContent)).toEqual([expect.stringContaining("1 finding"), expect.stringContaining("No findings"), expect.stringContaining("1 kept")]);
    expect(pane().terminal).toBe("t-correctness");
  });

  it("goes back to the card's own session when the next review replaces the one that is open", async () => {
    await peek(finished(), record("security"));
    fireEvent.click(header());
    openRow("Security");
    expect(pane().terminal).toBe("t-security");
    change({ review: running({ line: "Review · round 4 · no findings yet", rows: [row("security", "Security", { session: seat("next") })] }) });
    expect(pane().terminal).toBe("t1");
    expect(screen.getByText("1 session · studio · login-fix")).toBeDefined();
    expect(within(screen.getByRole("list", { name: "Terminals" })).getAllByTestId("pane")).toHaveLength(1);
  });

  it("names what failed and why on an incomplete review, open or not", async () => {
    await peek(
      finished({
        state: "incomplete",
        line: "Review · round 3 · incomplete",
        count: undefined,
        open: 0,
        why: "Correctness: it gave no answer in 20 minutes",
        rows: [row("correctness", "Correctness", { state: "failed", text: "Failed", warn: true, session: closed("correctness") }), { persona: "checker", name: "Checker", state: "unrun", text: "Did not run" }],
      }),
    );
    expect(header().textContent).toBe("Review · round 3 · incomplete");
    expect(within(panel()).getByText("Correctness: it gave no answer in 20 minutes")).toBeDefined();
    fireEvent.click(header());
    expect(items().map((item) => item.textContent)).toEqual(["CorrectnessFailed", "CheckerDid not run"]);
  });

  it("opens by itself when the card's line asks for it, each time it asks", async () => {
    await peek(running());
    change({ review: running(), asked: {} });
    expect(list()).not.toBeNull();
    fireEvent.click(header());
    expect(list()).toBeNull();
    change({ review: running(), asked: {} });
    expect(list()).not.toBeNull();
  });
});

describe("Resume on a review's closed row", () => {
  it("is on each closed session that can be resumed, in place of Open", async () => {
    await peek(finished(), record("security"));
    fireEvent.click(header());
    expect(within(items()[0]).getByRole("button", { name: "Resume" })).toBeDefined();
    expect(within(items()[1]).queryByRole("button", { name: "Resume" })).toBeNull();
    expect(within(panel()).queryByText("Open")).toBeNull();
  });

  it("is gone after the 7 days", async () => {
    await peek(finished(), record("security", Date.now() - 8 * 24 * 60 * 60_000));
    fireEvent.click(header());
    expect(within(panel()).queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("resumes that session and opens its new terminal", async () => {
    const { daemon, router } = await peek(finished(), record("security"), { "POST /api/sessions/:id/unsettle": () => json(200, { terminal: "t-again" }) });
    fireEvent.click(header());
    openRow("Security");
    fireEvent.click(within(items()[0]).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect([...daemon.reads, ...daemon.calls].map((call) => call.url)).toContain("/api/sessions/s-security/unsettle"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t-again"));
  });

  it("gives way to Open once the session is live again, and the row keeps what it found", async () => {
    await peek(finished(), record("security"));
    const again = finished();
    again.rows[0] = { ...again.rows[0], session: seat("security", "idle", { terminal: "t-again" }) };
    change({ review: again });
    fireEvent.click(header());
    expect(items()[0].textContent).toBe("Security1 findingOpen");
    openRow("Security");
    expect({ ...pane() }).toMatchObject({ terminal: "t-again", readonly: "false" });
  });
});

describe("the review line on the card", () => {
  const show = (review: FlowReview | undefined, on: { onPick?: () => void; onReview?: () => void } = {}) => {
    daemonWith({});
    return renderApp(<Shell.Provider value={noShell}><FlowCard card={placed(review)} now={Date.now()} projects={[]} machines={[studio]} typical={undefined} {...on} /></Shell.Provider>, "/");
  };

  it("is under the title, and asks for the review and not for the card", async () => {
    const onPick = vi.fn();
    const onReview = vi.fn();
    await show(running(), { onPick, onReview });
    const line = screen.getByRole("button", { name: "Review · round 3 · 1 finding" });
    expect(line.previousElementSibling).toBe(screen.getByRole("heading", { name: "login-fix" }));
    fireEvent.click(line);
    expect(onReview).toHaveBeenCalledOnce();
    expect(onPick).not.toHaveBeenCalled();
  });

  it("adds nothing to the card's rows", async () => {
    await show(running());
    expect(within(screen.getByRole("article")).getAllByRole("listitem")).toHaveLength(1);
  });

  it("is absent without a review", async () => {
    await show(undefined);
    expect(screen.queryByText(/^Review ·/)).toBeNull();
  });

  const icon = () => screen.getByRole("button", { name: /^Review ·/ }).querySelector("svg")!.getAttribute("class");
  it.each([
    ["turns while it runs", running(), "flow-activity-spin flow-warn-icon"],
    ["warns of open findings", finished(), "flow-warn-icon"],
    ["warns of an incomplete review", finished({ state: "incomplete", open: 0 }), "flow-warn-icon"],
    ["is a check when nothing is open", finished({ open: 0 }), "flow-ok-icon"],
  ])("has an icon that %s", async (_name, review, look) => {
    await show(review);
    expect(icon()).toMatch(new RegExp(`${look}$`));
  });
});
