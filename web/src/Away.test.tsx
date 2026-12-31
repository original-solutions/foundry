import { focusManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterContextProvider } from "@tanstack/react-router";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, Briefs, FactoryStatus, Mark, SessionState } from "./api";
import { AWAY_KEY, AWAY_MS } from "./absence";
import { Away } from "./Away";
import type { Contact } from "./contact";
import { fleet, withFactory } from "./fleet";
import { TelemetryContext } from "./FleetView";
import { PEERS_BACK_SECONDS } from "./generated/limits";
import type { AttentionItem, Digest, DigestRun, DigestSlot } from "./generated/rest";
import type { MachineSample, SharedSettings } from "./generated/wire";
import { paths, rootSearch } from "./routing";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { json, withFleet } from "./test-utils";
import type { TelemetrySnapshot, TelemetryStore } from "./useFleet";

const MIN = 60_000;
let clock = 0;
let trails: Record<string, Mark[]> = {};
let reads: string[] = [];
let digest: (() => Response | Promise<Response>) | undefined;

function routerOf() {
  const root = createRootRoute({ validateSearch: rootSearch });
  return createRouter({
    routeTree: root.addChildren(paths.map((path) => createRoute({ getParentRoute: () => root, path }))),
    history: createMemoryHistory({ initialEntries: ["/machines"] }),
  });
}

type Link = { synced?: boolean; stale?: boolean; contact?: Contact };

function inApp(ui: ReactNode, router: ReturnType<typeof routerOf>, records: AnyRecord[], held: SharedSettings, factory?: Record<string, FactoryStatus>, { synced = true, stale = false, contact }: Link = {}) {
  const state = { records, settings: held, factory, synced, held: {}, capabilities: {} };
  return <RouterContextProvider router={router}>{withFleet(ui, { sent: state, state, stale, contact })}</RouterContextProvider>;
}

function telemetryOf() {
  const listeners = new Set<() => void>();
  let snapshot: TelemetrySnapshot = { samples: {}, latest: {} };
  const store: TelemetryStore = {
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    getSnapshot: () => snapshot,
  };
  const resent = () => {
    snapshot = { ...snapshot };
    listeners.forEach((listener) => listener());
  };
  const heard = (ids: string[]) => {
    const latest = { ...snapshot.latest };
    for (const id of ids) latest[id] = { version: (latest[id]?.version ?? 0) + 1, body: {} as MachineSample };
    snapshot = { samples: {}, latest };
    resent();
  };
  return { store, heard, resent };
}

function fleetAt(states: { s1?: SessionState; s2?: SessionState; s3?: SessionState } = {}, versions: { s1?: number; s2?: number; s3?: number } = {}, extra: AnyRecord[] = []): AnyRecord[] {
  return [
    sample(ME, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", states.s1 ?? "idle", { version: versions.s1 ?? 1 }),
    terminal(ME, "t2", "w1"),
    session(ME, "s2", "w1", "t2", states.s2 ?? "idle", { model: "sonnet", version: versions.s2 ?? 1 }),
    workspace(ME, "w2", "tidy readme"),
    terminal(ME, "t3", "w2"),
    session(ME, "s3", "w2", "t3", states.s3 ?? "idle", { version: versions.s3 ?? 1 }),
    terminal(ME, "t9", "w2"),
    ...extra,
  ];
}

const briefs: Briefs = {
  s1: { title: "add the login form", now: null, said: "The form is in.\nTests pass." },
  s2: { title: "tidy the docs", now: { kind: "ask", text: "Delete old.md?" } },
  s3: { title: "hi", now: null },
};

const at = (minutes: number) => clock + minutes * MIN;
const mark = (kind: Mark["kind"], minutes: number, extra: Partial<Mark> = {}): Mark => ({ kind, text: "", at: at(minutes), ...extra });

let visibility: DocumentVisibilityState = "visible";
function setVisibility(next: DocumentVisibilityState) {
  visibility = next;
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}
function away(from: number, to: number) {
  vi.spyOn(Date, "now").mockReturnValue(at(from));
  setVisibility("hidden");
  vi.spyOn(Date, "now").mockReturnValue(at(to));
  setVisibility("visible");
}

beforeEach(() => {
  clock = 1_800_000_000_000;
  vi.spyOn(Date, "now").mockReturnValue(clock);
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  visibility = "visible";
  localStorage.clear();
  reads = [];
  digest = undefined;
  trails = {
    s1: [mark("prompt", -30, { text: "add the login form" }), mark("done", -20), mark("prompt", 3, { text: "now the tests" }), mark("tool", 4, { tool: "Bash", text: "$ npm test" }), mark("tool", 5, { tool: "Edit", text: "Edit a.ts" }), mark("tool", 6, { tool: "Bash", text: "$ npm test" }), mark("done", 8), mark("ask", 10, { text: "Claude is waiting for your input" })],
    s2: [mark("prompt", -40, { text: "tidy the docs" }), mark("ask", 9, { text: "Delete old.md?" })],
    s3: [mark("prompt", -50, { text: "hi" }), mark("done", -49)],
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      reads.push(url);
      if (digest && url.startsWith("/api/digest")) return digest();
      const id = /\/api\/sessions\/(\w+)\/trail/.exec(url)?.[1] ?? "";
      return trails[id] ? json(200, { steps: trails[id] }) : json(404, { error: "no session here" });
    }),
  );
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
});

function view(records: AnyRecord[], onOpen = vi.fn(), statuses?: Record<string, FactoryStatus>, held: SharedSettings = settings()) {
  const client = new QueryClient();
  const router = routerOf();
  const { store, heard, resent } = telemetryOf();
  const ui = (r: AnyRecord[], link: Link = {}) => (
    <QueryClientProvider client={client}>
      <TelemetryContext.Provider value={store}>
        {inApp(<Away records={r} synced={link.synced ?? true} machines={withFactory(fleet(r, held, briefs), statuses)} onOpen={onOpen} />, router, r, held, statuses, link)}
      </TelemetryContext.Provider>
    </QueryClientProvider>
  );
  const rendered = render(ui(records));
  return { onOpen, client, router, hear: (...ids: string[]) => act(() => heard(ids.length > 0 ? ids : [ME])), resend: () => act(resent), unmount: rendered.unmount, move: (r: AnyRecord[], link?: Link) => rendered.rerender(ui(r, link)) };
}

const panel = () => screen.getByRole("complementary", { name: "While you were away" });

describe("Away", () => {
  it("says, on coming back, what each session did while the page was hidden, what needs you first", async () => {
    const { move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({ s1: "idle", s2: "waiting_for_you" }, { s1: 3, s2: 2 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    await waitFor(() => expect(within(panel()).getByText("· 1 turn · 2 commands · 1 edit")).toBeDefined());
    expect(within(panel()).getByText("12m")).toBeDefined();
    const items = within(panel()).getAllByRole("button", { name: /^Open / });
    expect(items.map((b) => b.getAttribute("aria-label"))).toEqual(["Open sonnet in fix login: Needs you", "Open opus in fix login: Ready"]);
    expect(within(items[0]).getByText("Delete old.md?")).toBeDefined();
    expect(within(items[1]).getByText(/The form is in\./)).toBeDefined();
    expect(within(panel()).getByText("2 sessions · 1 turn · 3 tool calls · 1 needs you")).toBeDefined();
    expect(reads.some((url) => url.includes("/s3/"))).toBe(false);
  });

  it("says a live factory run's session that went stuck is quiet, and counts it as needing no one", async () => {
    const { move } = view(fleetAt(), vi.fn(), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({ s1: "idle", s2: "stuck" }, { s1: 3, s2: 2 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    const line = await within(panel()).findByRole("button", { name: "Open sonnet in fix login: Quiet 10+ min" });
    expect(line.className).not.toContain("bg-amber");
    await waitFor(() => expect(within(panel()).getByText("2 sessions · 1 turn · 3 tool calls")).toBeDefined());
  });

  it("leaves out a live factory run's session that was stuck already, but tells of a held-up run's", async () => {
    const before = fleetAt({ s2: "stuck", s3: "stuck" });
    const statuses = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }, { "original-solutions__foundry__170__1": { kind: "stuck", workspaces: ["w2"] } });
    const { move } = view(before, vi.fn(), statuses);
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({ s1: "idle", s2: "stuck", s3: "stuck" }, { s1: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    await within(panel()).findByRole("button", { name: /^Open opus in fix login/ });
    const items = within(panel()).getAllByRole("button", { name: /^Open / });
    expect(items.map((b) => b.getAttribute("aria-label"))).toEqual(["Open opus in tidy readme: Stuck", "Open opus in fix login: Ready — Building. The factory runs this session and archives its workspace when the run moves on."]);
  });

  it("says a held-up run's whole reason on hover and to a screen reader, where its label cuts it", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const { move } = view(fleetAt(), vi.fn(), factoryStatus("p1", {}, { "original-solutions__foundry__170__1": { kind: "stuck", workspaces: ["w2"], reason } }));
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({ s3: "finished" }, { s3: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    const line = await within(panel()).findByRole("button", { name: `Open opus in tidy readme: Stuck · ${reason}` });
    expect(within(line).getByText("Stuck · gate red: make check…").getAttribute("title")).toBe(`Stuck · ${reason}`);
  });

  it("puts a session that needs you above a live factory run's session, whatever their states", async () => {
    const { move } = view(fleetAt(), vi.fn(), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({ s2: "waiting_for_you", s3: "failed" }, { s2: 2, s3: 2 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    await within(panel()).findByRole("button", { name: /^Open opus in tidy readme/ });
    const items = within(panel()).getAllByRole("button", { name: /^Open / });
    expect(items.map((b) => b.getAttribute("aria-label")?.split(":")[0])).toEqual(["Open opus in tidy readme", "Open sonnet in fix login"]);
  });

  it("stays out of the way after a short absence, or a long one in which nothing happened", () => {
    const { move } = view(fleetAt());
    away(0, 1);
    move(fleetAt({ s1: "working" }, { s1: 2 }));
    away(1, 1.5);
    expect(screen.queryByRole("complementary")).toBeNull();

    away(2, 60);
    expect(screen.queryByRole("complementary")).toBeNull();
  });

  it("opens a session's terminal from its line and takes the line off; Dismiss closes it all", async () => {
    const { onOpen, move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({ s1: "idle", s2: "waiting_for_you" }, { s1: 3, s2: 2 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    fireEvent.click(await within(panel()).findByRole("button", { name: /^Open sonnet/ }));
    expect(onOpen).toHaveBeenCalledWith("t2");
    expect(within(panel()).queryByRole("button", { name: /^Open sonnet/ })).toBeNull();

    fireEvent.keyDown(within(panel()).getByRole("button", { name: /^Open opus/ }), { key: "Escape" });
    expect(screen.queryByRole("complementary")).toBeNull();
  });

  it("closes from its Dismiss button", async () => {
    const { move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({ s1: "idle" }, { s1: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    fireEvent.click(within(panel()).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("complementary")).toBeNull();
  });

  it("counts a session started while away as new", async () => {
    const { move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    trails.s4 = [mark("prompt", 2, { text: "write docs" })];
    move(fleetAt({}, {}, [terminal(ME, "t4", "w2"), session(ME, "s4", "w2", "t4", "working")]));
    vi.spyOn(Date, "now").mockReturnValue(at(10));
    setVisibility("visible");
    expect(within(panel()).getByRole("button", { name: "Open opus 2 in tidy readme: Working" }).textContent).toContain("New");
  });

  it("picks up from when the tab was last hidden, after the page was closed and opened again", async () => {
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    const first = view(fleetAt());
    setVisibility("hidden");
    expect(JSON.parse(localStorage.getItem(AWAY_KEY) ?? "{}").at).toBe(at(0));
    first.unmount();

    vi.spyOn(Date, "now").mockReturnValue(at(0) + AWAY_MS + MIN);
    visibility = "visible";
    view(fleetAt({ s1: "idle" }, { s1: 3 }));

    await waitFor(() => expect(within(panel()).getByRole("button", { name: /^Open opus in fix login/ })).toBeDefined());
    expect(localStorage.getItem(AWAY_KEY)).toBeNull();
  });
});

describe("Away across the fleet", () => {
  const theirs = (version: number): AnyRecord[] => [sample(OTHER, 1), workspace(OTHER, "w4", "elsewhere"), terminal(OTHER, "t4", "w4"), session(OTHER, "s4", "w4", "t4", "idle", { version })];

  it("tells what a moved session of another machine did since, read from its trail", async () => {
    trails.s4 = [mark("prompt", 2, { text: "ship the fix" }), mark("tool", 3, { tool: "Bash", text: "$ cargo test" }), mark("tool", 4, { tool: "Edit", text: "Edit b.rs" }), mark("done", 6)];
    const both = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    const rendered = view(fleetAt({}, {}, theirs(1)), vi.fn(), undefined, both);
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    rendered.move(fleetAt({}, {}, theirs(3)));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    const line = await within(panel()).findByRole("button", { name: /^Open opus in elsewhere/ });
    await waitFor(() => expect(within(line).getByText("· 1 turn · 1 command · 1 edit")).toBeDefined());
    expect(within(panel()).getByText("1 session · 1 turn · 2 tool calls")).toBeDefined();
    expect(reads.some((url) => url.includes("/s4/"))).toBe(true);
  });

  it.each([
    [404, 1],
    [400, 1],
    [503, 2],
  ])("still tells of a moved session of another machine whose owner answers %i, and reads it %i times when the window takes focus once", async (status, times) => {
    const both = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        reads.push(url);
        return url.includes("/s4/") ? json(status, { error: "unknown route" }) : json(404, { error: "no session here" });
      }),
    );
    const rendered = view(fleetAt({}, {}, theirs(1)), vi.fn(), undefined, both);
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    rendered.move(fleetAt({}, {}, theirs(3)));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    const line = await within(panel()).findByRole("button", { name: /^Open opus in elsewhere/ });
    const readsOfS4 = () => reads.filter((url) => url.includes("/s4/")).length;
    await waitFor(() => expect(readsOfS4()).toBe(1));
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
    });
    await act(() => new Promise((done) => setTimeout(done, 50)));
    expect(readsOfS4()).toBe(times);
    expect(line.textContent).not.toMatch(/turn|tool|command/);
    expect(within(panel()).getByText(/^1 session/)).toBeDefined();
    focusManager.setFocused(undefined);
  });
});

describe("unattended work", () => {
  const NOTHING: Digest = { from: 0, needs_you: [], wedged_runs: [], wedged_slots: [], ready: [], merged: [], merged_by_factory: [], held: [], ended: [], scheduled: [] };
  const issue = (n: number) => `https://github.com/original-solutions/foundry/issues/${n}`;
  const pull = (n: number) => `https://github.com/original-solutions/foundry/pull/${n}`;
  const run = (n: number, extra: Partial<DigestRun> = {}): DigestRun => ({ project: "p1", project_name: "demo", run: `original-solutions__foundry__${n}__1`, issue: n, title: `Issue ${n}`, issue_url: issue(n), ...extra });
  const slot = (name: string, extra: Partial<DigestSlot> = {}): DigestSlot => ({ schedule: `sch-${name}`, name, slot: clock, machine: ME, machine_name: "studio", session: `s-${name}`, terminal: "t1", end: "ended", ...extra });
  const item = (id: string, extra: Partial<AttentionItem> = {}): AttentionItem => ({
    id,
    kind: "session_waiting",
    project: "p1",
    machine: ME,
    machine_name: "studio",
    what: `${id} waits`,
    title: `Title of ${id}`,
    todo: "Answer it.",
    terminal: "t1",
    issue_url: null,
    pr_url: null,
    retryable: false,
    ...extra,
  });
  const answers = (of: Partial<Digest>) => {
    digest = () => json(200, { ...NOTHING, ...of });
  };
  const digests = () => reads.filter((url) => url.startsWith("/api/digest"));
  const fleetSection = () => screen.findByRole("region", { name: "Fleet" });
  const part = async (name: string) => within(await fleetSection()).getByRole("region", { name });
  const id = (n: number) => run(n).run;
  const live = (...runs: number[]) => factoryStatus("p1", Object.fromEntries(runs.map((n) => [id(n), []])));
  const hrefs = async (name: string) => within(await part(name)).getAllByRole("link").map((a) => a.getAttribute("href"));
  const settle = () => act(() => new Promise((done) => setTimeout(done, 20)));
  const peersBack = () => act(() => vi.advanceTimersByTimeAsync(PEERS_BACK_SECONDS * 1000));
  const both = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
  const withTheirs = (version: number, versions: { s1?: number; s3?: number } = {}) =>
    fleetAt({}, versions, [sample(OTHER, 1), workspace(OTHER, "w4", "elsewhere"), terminal(OTHER, "t4", "w4"), session(OTHER, "s4", "w4", "t4", "idle", { version })]);
  const listedLines = () => within(panel()).getAllByRole("button", { name: /^Open / }).map((line) => line.getAttribute("aria-label") ?? line.textContent);
  const utc = (extra: Partial<SharedSettings> = {}) => settings({ projects: [{ id: "p1", name: "demo", repo: "https://github.com/original-solutions/foundry.git" }] as SharedSettings["projects"], ...extra });

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"], shouldAdvanceTime: true });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("reads the digest once, from when the person left, when the card opens after an absence", async () => {
    answers({ merged: [run(7)] });
    view(fleetAt());
    await settle();
    expect(digests()).toEqual([]);

    away(0, 12);
    await fleetSection();
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
    });
    await settle();
    focusManager.setFocused(undefined);

    expect(digests()).toEqual([`/api/digest?since=${at(0)}`]);
  });

  it("reads no digest after a short absence", async () => {
    answers({ merged: [run(7)] });
    view(fleetAt());
    away(0, 1);
    await settle();
    expect(digests()).toEqual([]);
    expect(screen.queryByRole("complementary")).toBeNull();
  });

  it("reads again on the next return after a digest that was empty", async () => {
    answers({});
    const { hear } = view(fleetAt());
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await peersBack();
    hear();
    expect(screen.queryByRole("complementary")).toBeNull();

    answers({ merged: [run(7)] });
    away(20, 40);
    await part("Ready for review");
    expect(digests()).toEqual([`/api/digest?since=${at(0)}`, `/api/digest?since=${at(20)}`]);
  });

  it("reads from the first absence again while its card is still open, or its digest unread", async () => {
    answers({ merged: [run(7)] });
    view(fleetAt());
    away(0, 12);
    await fleetSection();
    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(digests()[1]).toBe(`/api/digest?since=${at(0)}`);
    cleanup();

    reads = [];
    digest = () => new Promise(() => {});
    view(fleetAt());
    away(60, 72);
    away(80, 100);
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(digests()[1]).toBe(`/api/digest?since=${at(60)}`);
  });

  it("ends an absence whose digest is empty and that moved no session, so a session that moves later opens no card", async () => {
    answers({});
    const { move, hear } = view(fleetAt());
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await peersBack();
    hear();

    move(fleetAt({}, { s1: 3 }));
    await settle();
    expect(screen.queryByRole("complementary")).toBeNull();

    away(20, 21);
    away(30, 50);
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(digests()[1]).toBe(`/api/digest?since=${at(30)}`);
  });

  it.each<[string, Link]>([
    ["the daemon is lost", { stale: true }],
    ["the records are not read", { synced: false }],
  ])("does not end an absence while %s, as the sessions it moved are not known yet", async (_, link) => {
    answers({});
    const { move, hear } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt(), link);
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    await waitFor(() => expect(digests()).toHaveLength(1));
    await peersBack();
    hear();
    expect(screen.queryByRole("complementary")).toBeNull();

    move(fleetAt({}, { s1: 3 }));
    expect(within(panel()).getByRole("button", { name: /^Open opus in fix login/ })).toBeDefined();
  });

  it("does not end an absence while another machine is not back since the link was lost, and lists only that machine's sessions once this one is heard", async () => {
    answers({});
    const awaiting: Link = { contact: { awaited: { machines: [OTHER], projects: [] }, since: {} } };
    const { move, hear } = view(withTheirs(1), vi.fn(), undefined, both);
    away(0, 12);
    move(withTheirs(1), awaiting);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await peersBack();
    hear();
    move(withTheirs(1, { s1: 3 }), awaiting);
    expect(screen.queryByRole("complementary")).toBeNull();

    move(withTheirs(2, { s1: 3 }));
    expect(listedLines()).toEqual([expect.stringMatching(/in elsewhere/)]);
  });

  it("does not end an absence before the daemon is heard again after the digest, as a link that died in the machine's sleep still looks live", async () => {
    let answer: (response: Response) => void = () => {};
    digest = () => new Promise((resolve) => (answer = resolve));
    const { move, hear } = view(fleetAt());
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    hear();
    await act(async () => answer(json(200, NOTHING)));
    await peersBack();
    expect(screen.queryByRole("complementary")).toBeNull();

    move(fleetAt({}, { s1: 3 }));
    expect(within(panel()).getByRole("button", { name: /^Open opus in fix login/ })).toBeDefined();
  });

  it("does not end an absence while only this machine is heard, as another machine's sessions arrive once its link is dialed again", async () => {
    answers({});
    const { move, hear } = view(withTheirs(1), vi.fn(), undefined, both);
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    hear();
    await act(() => vi.advanceTimersByTimeAsync((PEERS_BACK_SECONDS - 5) * 1000));
    hear();

    move(withTheirs(2));
    expect(within(panel()).getByRole("button", { name: /in elsewhere/ })).toBeDefined();
  });

  it("ends an absence at the first word from the only machine, so work done just after the return opens no card", async () => {
    answers({});
    const { move, hear } = view(fleetAt());
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    hear();

    move(fleetAt({}, { s1: 3 }));
    await settle();
    expect(screen.queryByRole("complementary")).toBeNull();

    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(digests()[1]).toBe(`/api/digest?since=${at(20)}`);
  });

  it("lists no session of a machine already heard that moves after the return, while another machine is still waited for", async () => {
    answers({});
    const { move, hear } = view(withTheirs(1), vi.fn(), undefined, both);
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    hear();
    move(withTheirs(1, { s1: 3 }));
    expect(screen.queryByRole("complementary")).toBeNull();

    move(withTheirs(2, { s1: 3 }));
    expect(listedLines()).toEqual([expect.stringMatching(/in elsewhere/)]);
  });

  it("adds a session started after its machine is heard only while it needs you, and does not mark it New", async () => {
    answers({});
    const { move, hear } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({}, { s1: 2 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    hear();
    const started = (state: SessionState, version: number) => fleetAt({}, { s1: 2 }, [workspace(ME, "w5", "bump deps"), terminal(ME, "t5", "w5"), session(ME, "s5", "w5", "t5", state, { version })]);
    move(started("idle", 1));
    expect(listedLines()).toEqual([expect.stringMatching(/in fix login/)]);

    move(started("waiting_for_you", 2));
    expect(listedLines()).toEqual([expect.stringMatching(/in bump deps/), expect.stringMatching(/in fix login/)]);
    expect(within(panel()).queryByText("New")).toBeNull();
  });

  it("ends an absence once every machine is heard, without the longer wait", async () => {
    answers({});
    const { move, hear } = view(withTheirs(1), vi.fn(), undefined, both);
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    hear(ME, OTHER);
    move(withTheirs(2));
    expect(screen.queryByRole("complementary")).toBeNull();

    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(digests()[1]).toBe(`/api/digest?since=${at(20)}`);
  });

  it("ends an absence without a machine that is never heard, once its link has had time to be dialed again", async () => {
    answers({});
    const { move, hear } = view(withTheirs(1), vi.fn(), undefined, both);
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await peersBack();
    hear();
    move(withTheirs(2));
    expect(screen.queryByRole("complementary")).toBeNull();

    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(digests()[1]).toBe(`/api/digest?since=${at(20)}`);
  });

  it("does not take a machine's sample from before the digest, sent again, as word from it", async () => {
    answers({});
    const { move, hear, resend } = view(withTheirs(1), vi.fn(), undefined, both);
    hear(ME, OTHER);
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    resend();

    move(withTheirs(2));
    expect(listedLines()).toEqual([expect.stringMatching(/in elsewhere/)]);
  });

  it("lists what a machine already heard did in a second absence, and not what it did between the two", async () => {
    answers({});
    const { move, hear } = view(withTheirs(1), vi.fn(), undefined, both);
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    hear();
    move(withTheirs(1, { s1: 3 }));

    vi.spyOn(Date, "now").mockReturnValue(at(20));
    setVisibility("hidden");
    move(withTheirs(2, { s1: 3, s3: 4 }));
    vi.spyOn(Date, "now").mockReturnValue(at(40));
    setVisibility("visible");
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(digests()[1]).toBe(`/api/digest?since=${at(0)}`);
    expect(listedLines().sort()).toEqual([expect.stringMatching(/in elsewhere/), expect.stringMatching(/in tidy readme/)]);
  });

  it("keeps on the card what a machine did before it was heard, through a second absence", async () => {
    answers({});
    const { move, hear } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({}, { s1: 2 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();
    hear();
    move(fleetAt({}, { s1: 2, s3: 2 }));
    expect(listedLines()).toEqual([expect.stringMatching(/in fix login/)]);

    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    expect(listedLines()).toEqual([expect.stringMatching(/in fix login/)]);
  });

  it.each<[string, () => Response, string]>([
    ["the fleet's part", () => json(200, { ...NOTHING, merged: [run(7)] }), "Merged"],
    ["that the digest could not be read", () => json(500, { error: "the store is locked" }), "Could not read"],
  ])("adds no session that moves after its machine is heard to a card that shows only %s", async (_, answer, shows) => {
    digest = answer;
    const { move, hear } = view(fleetAt());
    away(0, 12);
    await waitFor(() => expect(panel().textContent).toContain(shows));
    await settle();
    hear();
    move(fleetAt({}, { s1: 3 }));
    await settle();
    expect(within(panel()).queryByRole("button", { name: /^Open opus/ })).toBeNull();
  });

  it("waits to hear the daemon again for each absence", async () => {
    answers({});
    const { move, hear } = view(fleetAt());
    away(0, 12);
    await waitFor(() => expect(digests()).toHaveLength(1));
    await peersBack();
    hear();

    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    await settle();
    move(fleetAt({}, { s1: 3 }));
    expect(within(panel()).getByText("20m")).toBeDefined();
  });

  it("reads from the first absence again while its card shows only a session", async () => {
    answers({});
    const { move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({}, { s1: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    await waitFor(() => expect(digests()).toHaveLength(1));
    await settle();

    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    await settle();
    expect(within(panel()).getByRole("button", { name: /^Open opus in fix login/ })).toBeDefined();
    expect(within(panel()).getByText("40m")).toBeDefined();
    expect(digests()[1]).toBe(`/api/digest?since=${at(0)}`);
  });

  it("reads from the first absence again while its card shows only that the digest could not be read", async () => {
    digest = () => json(500, { error: "the store is locked" });
    view(fleetAt());
    away(0, 12);
    await screen.findByRole("alert");

    away(20, 40);
    await waitFor(() => expect(digests()).toHaveLength(2));
    await screen.findByRole("alert");
    expect(within(panel()).getByText("40m")).toBeDefined();
    expect(digests()[1]).toBe(`/api/digest?since=${at(0)}`);
  });

  it("keeps the card open for a digest still being read when the last session line is opened", async () => {
    let answer: (res: Response) => void = () => {};
    digest = () => new Promise((done) => (answer = done));
    const { onOpen, move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({}, { s1: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    fireEvent.click(within(panel()).getByRole("button", { name: /^Open opus in fix login/ }));
    expect(onOpen).toHaveBeenCalledWith("t1");
    expect(screen.queryByRole("complementary")).toBeNull();

    await act(async () => answer(json(200, { ...NOTHING, merged: [run(7)] })));
    await fleetSection();
    expect(within(panel()).queryByRole("button", { name: /^Open / })).toBeNull();
  });

  it("lists the five sections in order above the session lines, each in the route's order", async () => {
    answers({
      needs_you: [{ item: item("b") }, { item: item("a") }],
      wedged_runs: [run(9, { code: "gate_red", reason: "the gate is red" }), run(3)],
      wedged_slots: [{ slot: slot("nightly"), why: "failed" }],
      ready: [run(12), run(11)],
      merged: [run(21)],
      merged_by_factory: [run(22, { squash: "abcdef1234567890" })],
      held: [{ project: "p1", project_name: "demo", issue: 31, title: "Held one", reason: "waits for #30" }],
      ended: [run(41)],
      scheduled: [slot("weekly"), slot("daily")],
    });
    const { move } = view(fleetAt(), vi.fn(), undefined, utc());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({}, { s1: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");

    const section = await fleetSection();
    expect(within(section).getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Needs you now", "Wedged since", "Ready for review", "Ended without a merge", "Scheduled sessions"]);
    expect(within(await part("Ready for review")).getAllByRole("heading", { level: 4 }).map((h) => h.textContent)).toEqual(["Merged", "Merged by the factory", "Held"]);
    const names = (of: HTMLElement) => within(of).getAllByRole("listitem").map((li) => li.textContent);
    expect(names(await part("Needs you now"))).toEqual([expect.stringMatching(/^Title of b/), expect.stringMatching(/^Title of a/)]);
    expect(names(await part("Wedged since"))).toEqual([expect.stringMatching(/^demo #9/), expect.stringMatching(/^demo #3/), expect.stringMatching(/^nightly/)]);
    expect(names(await part("Ready for review"))).toEqual([12, 11, 21, 22, 31].map((n) => expect.stringMatching(new RegExp(`^demo #${n}`))));
    expect(names(await part("Scheduled sessions"))).toEqual([expect.stringMatching(/^weekly/), expect.stringMatching(/^daily/)]);
    const line = within(panel()).getByRole("button", { name: /^Open opus in fix login/ });
    expect(section.compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(section.contains(line)).toBe(false);
  });

  it("leaves out an empty section and an empty list", async () => {
    answers({ merged: [run(21)] });
    view(fleetAt());
    away(0, 12);
    const section = await fleetSection();
    expect(within(section).getAllByRole("heading").map((h) => h.textContent)).toEqual(["Ready for review", "Merged"]);
  });

  it("says what Ended without a merge holds, under its heading", async () => {
    answers({ ended: [run(41)] });
    view(fleetAt());
    away(0, 12);
    expect(within(await part("Ended without a merge")).getByText('Runs whose pull request was closed unmerged, or whose issue was closed. Foundry has no "reverted" state; this is the closest it has.')).toBeDefined();
  });

  it("shows a needs-you item's title and name, and the tool a waiting session waits for", async () => {
    answers({ needs_you: [{ item: item("a"), waiting_for: "Bash" }, { item: item("bare", { title: undefined, machine_name: "laptop" }) }] });
    view(fleetAt());
    away(0, 12);
    const items = within(await part("Needs you now")).getAllByRole("listitem");
    expect(within(items[0]).getByText("Title of a")).toBeDefined();
    expect(within(items[0]).getByText("studio · waiting for Bash")).toBeDefined();
    expect(within(items[1]).getByText("bare waits")).toBeDefined();
    expect(within(items[1]).getByText("laptop")).toBeDefined();
  });

  it("links a needs-you item to its session's open terminal, else to its issue, else to nothing", async () => {
    answers({
      needs_you: [{ item: item("open") }, { item: item("both", { issue_url: issue(8) }) }, { item: item("closed", { terminal: "t-closed" }) }, { item: item("run", { kind: "run_stuck", terminal: null, issue_url: issue(9) }) }, { item: item("bare", { terminal: null }) }],
    });
    view(fleetAt());
    away(0, 12);
    const section = within(await part("Needs you now"));
    expect(section.getAllByRole("link").map((a) => [a.textContent, a.getAttribute("href"), a.getAttribute("target")])).toEqual([
      ["Title of open", "/terminals/t1", null],
      ["Title of both", "/terminals/t1", null],
      ["Title of run", issue(9), "_blank"],
    ]);
    expect(section.getByText("Title of closed")).toBeDefined();
    expect(section.getByText("Title of bare")).toBeDefined();
  });

  it("opens a wedged or ready run's card on the Flow board", async () => {
    answers({ wedged_runs: [run(9, { code: "gate_red", reason: "the gate is red" })], ready: [run(12, { pr_url: pull(120) })] });
    const { router } = view(fleetAt(), vi.fn(), factoryStatus("p1", { [id(12)]: [] }, { [id(9)]: { kind: "stuck" } }));
    away(0, 12);
    const wedged = within(await part("Wedged since"));
    expect(wedged.getByText("gate_red · the gate is red")).toBeDefined();
    expect(wedged.getByRole("link").getAttribute("href")).toBe("/?card=original-solutions__foundry__9__1");
    const ready = within(await part("Ready for review")).getByRole("link", { name: "demo #12 Issue 12" });
    expect(ready.getAttribute("target")).toBeNull();
    fireEvent.click(ready);
    await waitFor(() => expect(router.state.location.href).toBe("/?card=original-solutions__foundry__12__1"));
    expect(panel()).toBeDefined();
  });

  it("links a merged or ended run, which has no card, to its pull request, else its issue, in a new tab", async () => {
    answers({ merged: [run(21, { pr_url: pull(210) })], merged_by_factory: [run(22, { squash: "abcdef1234567890" })], ended: [run(41, { pr_url: pull(410) }), run(42)] });
    view(fleetAt());
    away(0, 12);
    const links = within(await fleetSection()).getAllByRole("link");
    expect(links.map((a) => a.getAttribute("href"))).toEqual([pull(210), issue(22), pull(410), issue(42)]);
    expect(links.every((a) => a.getAttribute("target") === "_blank" && a.getAttribute("rel") === "noreferrer")).toBe(true);
    expect(within(await part("Ready for review")).getByText("abcdef1")).toBeDefined();
  });

  it("links a wedged run that has finished since to its pull request, else its issue, as its card is gone", async () => {
    answers({ wedged_runs: [run(9), run(21, { pr_url: pull(210) }), run(22), run(41)], merged: [run(21, { pr_url: pull(210) })], merged_by_factory: [run(22)], ended: [run(41)] });
    view(fleetAt(), vi.fn(), live(9, 22));
    away(0, 12);
    const links = within(await part("Wedged since")).getAllByRole("link");
    expect(links.map((a) => a.getAttribute("href"))).toEqual(["/?card=original-solutions__foundry__9__1", pull(210), issue(22), issue(41)]);
  });

  it("links a wedged run that a newer attempt replaced to its pull request, else its issue", async () => {
    answers({ wedged_runs: [run(9), run(3, { pr_url: pull(30) }), run(4)] });
    view(fleetAt(), vi.fn(), live(9));
    away(0, 12);
    expect(await hrefs("Wedged since")).toEqual(["/?card=original-solutions__foundry__9__1", pull(30), issue(4)]);
  });

  it.each([
    ["not been heard", undefined],
    ["been heard for another project only", factoryStatus("p2", {})],
    ["been heard from a machine that does not run it", { p1: { ...factoryStatus("p1", {}).p1, holds: false } }],
    ["been heard to hold no run, as when it is off", factoryStatus("p1", {})],
    ["been heard to hold other runs", live(14)],
    ["been heard with records it cannot read", { p1: { ...factoryStatus("p1", {}).p1, unreadable: [id(12), id(13)] } }],
  ])("lists a ready run with its pull request or issue while its project's factory has %s", async (_, statuses) => {
    answers({ ready: [run(12, { pr_url: pull(120) }), run(13)] });
    view(fleetAt(), vi.fn(), statuses);
    away(0, 12);
    expect(await hrefs("Ready for review")).toEqual([pull(120), issue(13)]);
  });

  it("says why a held issue waits, and links it to its issue where its project's repo is known", async () => {
    const held = { project: "p1", project_name: "demo", issue: 31, title: "Held one", reason: "waits for #30" };
    answers({ held: [held, { ...held, project: "gone", project_name: "gone", issue: 32 }] });
    view(fleetAt(), vi.fn(), undefined, utc());
    away(0, 12);
    const section = within(await part("Ready for review"));
    expect(section.getAllByText("waits for #30")).toHaveLength(2);
    expect(section.getAllByRole("link").map((a) => [a.textContent, a.getAttribute("href")])).toEqual([["demo #31 Held one", issue(31)]]);
    expect(section.getByText(/gone #32/)).toBeDefined();
  });

  it("shows a run and a held issue whose issue has no page as text, with no link", async () => {
    answers({
      wedged_runs: [run(7, { issue: "ISS-7", issue_url: undefined })],
      held: [{ project: "p1", project_name: "demo", issue: "ISS-8", title: "Held one", reason: "waits" }],
    });
    view(fleetAt(), vi.fn(), undefined, utc());
    away(0, 12);
    const wedged = within(await part("Wedged since"));
    expect(wedged.getByText("demo ISS-7 Issue 7")).toBeDefined();
    expect(wedged.queryByRole("link")).toBeNull();
    const held = within(await part("Ready for review"));
    expect(held.getByText("demo ISS-8 Held one")).toBeDefined();
    expect(held.queryByRole("link")).toBeNull();
  });

  it("says a slot's machine, end and time from start to end, and links its session while its terminal is open", async () => {
    answers({
      scheduled: [
        slot("nightly", { started_at: clock, ended_at: clock + 64 * MIN }),
        slot("weekly", { terminal: "t-closed", end: "archived" }),
        slot("daily", { machine: undefined, machine_name: undefined, terminal: undefined, end: "place_failed", place_failed: "no machine has room" }),
        slot("hourly", { end: "running", started_at: clock }),
      ],
    });
    view(fleetAt());
    away(0, 12);
    const section = within(await part("Scheduled sessions"));
    expect(section.getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "nightlystudio · ended · 1h 4m",
      "weeklystudio · archived",
      "dailyno machine · placement failed · no machine has room",
      "hourlystudio · still running",
    ]);
    expect(section.getAllByRole("link").map((a) => [a.textContent, a.getAttribute("href")])).toEqual([
      ["nightly", "/terminals/t1"],
      ["hourly", "/terminals/t1"],
    ]);
  });

  it("no longer links a session whose terminal was deleted", async () => {
    answers({ scheduled: [slot("nightly", { terminal: "t5" })] });
    view(fleetAt({}, {}, [terminal(ME, "t5", "w2", "exited", { deleted: true })]));
    away(0, 12);
    const section = within(await part("Scheduled sessions"));
    expect(section.queryByRole("link")).toBeNull();
    expect(section.getByText("nightly")).toBeDefined();
  });

  it("says when a slot that never started was fired, in its schedule's zone", async () => {
    const schedules = { "sch-nightly": { id: "sch-nightly", zone: "Asia/Tokyo" } } as unknown as SharedSettings["schedules"];
    answers({ scheduled: [slot("nightly", { machine: undefined, machine_name: undefined, terminal: undefined, end: "not_started", fired_at: Date.UTC(2027, 0, 14, 17, 30) })] });
    view(fleetAt(), vi.fn(), undefined, utc({ schedules }));
    away(0, 12);
    expect(within(await part("Scheduled sessions")).getByRole("listitem").textContent).toBe("nightlyfired at Fri 15 Jan, 02:30, not started");
  });

  it.each([
    ["stuck", "stuck"],
    ["failed", "failed"],
    ["over_limit", "over its limit"],
  ] as const)("says why a scheduled session is wedged: %s", async (why, words) => {
    answers({ wedged_slots: [{ slot: slot("nightly", { end: "running" }), why }] });
    view(fleetAt());
    away(0, 12);
    const section = within(await part("Wedged since"));
    expect(section.getByText(`${words} · studio · still running`)).toBeDefined();
    expect(section.getByRole("link", { name: "nightly" }).getAttribute("href")).toBe("/terminals/t1");
  });

  it("shows the card for a digest alone, with no line about sessions, and closes on Dismiss and on Esc", async () => {
    answers({ merged: [run(21)] });
    view(fleetAt());
    away(0, 12);
    await fleetSection();
    expect(within(panel()).queryByText(/session/)).toBeNull();
    fireEvent.click(within(panel()).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("complementary")).toBeNull();

    away(20, 40);
    await fleetSection();
    fireEvent.keyDown(panel(), { key: "Escape" });
    expect(screen.queryByRole("complementary")).toBeNull();
  });

  it("keeps the fleet's section when the last session line is opened", async () => {
    answers({ merged: [run(21)] });
    const { onOpen, move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({}, { s1: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    await fleetSection();
    fireEvent.click(within(panel()).getByRole("button", { name: /^Open opus in fix login/ }));
    expect(onOpen).toHaveBeenCalledWith("t1");
    expect(within(panel()).queryByRole("button", { name: /^Open / })).toBeNull();
    expect(within(panel()).getByRole("region", { name: "Fleet" })).toBeDefined();
  });

  it("shows the sessions and one line saying why when the digest cannot be read", async () => {
    digest = () => json(500, { error: "the store is locked" });
    const { move } = view(fleetAt());
    vi.spyOn(Date, "now").mockReturnValue(at(0));
    setVisibility("hidden");
    move(fleetAt({}, { s1: 3 }));
    vi.spyOn(Date, "now").mockReturnValue(at(12));
    setVisibility("visible");
    expect(await within(panel()).findByText("Could not read the fleet's digest: the store is locked")).toBeDefined();
    expect(within(panel()).getByRole("button", { name: /^Open opus in fix login/ })).toBeDefined();
    expect(within(panel()).queryByRole("region", { name: "Fleet" })).toBeNull();
    expect(digests()).toHaveLength(1);
  });

  it("says alone that the digest cannot be read when no session moved", async () => {
    digest = () => json(500, { error: "the store is locked" });
    view(fleetAt());
    away(0, 12);
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the fleet's digest: the store is locked");
    expect(within(panel()).queryByText(/session/)).toBeNull();
    fireEvent.click(within(panel()).getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("complementary")).toBeNull();
  });
});
