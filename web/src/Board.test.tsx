import { focusManager, onlineManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createContext, useContext, type ComponentProps } from "react";
import type { AnyRecord, Changes, HostSession, ManualWorkspace, SessionState, Shipping } from "./api";
import { attachCommand } from "./HostRunCard";
import { archiveOf } from "./Archive";
import { buttonShape, pressed } from "./Modal";
import { Board, BOARD_BUSY_EVERY } from "./Board";
import { ComposerDraftsProvider } from "./composerDraft";
import { fleet, withFactory, type MachineView } from "./fleet";
import { factoryStatus, factoryStatuses, ME, onCommit, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { RETRY_EVERY } from "./poll";
import { SHIPPING_STALE } from "./shippingRead";
import { TerminalActions } from "./TerminalMenu";
import { expectButtonShape, FakeSocket, json } from "./test-utils";

const { typed } = vi.hoisted(() => ({ typed: [] as string[] }));
vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, command }: { id: string; command?: boolean }) => (
    <div data-testid="terminal-pane" data-terminal={id} data-command={String(command)}>
      <textarea aria-label="Terminal input" onKeyDown={(e) => typed.push(e.key)} />
    </div>
  ),
}));

const file = (path: string, added: number, removed: number, uncommitted = false) => ({
  path,
  from: null,
  status: "modified" as const,
  added,
  removed,
  uncommitted,
  patch: "",
});

const records = (state: SessionState = "working"): AnyRecord[] => [
  sample(ME, 1),
  workspace(ME, "w1", "fix login"),
  terminal(ME, "t1", "w1"),
  session(ME, "s1", "w1", "t1", state),
  terminal(ME, "t2", "w1"),
  workspace(ME, "w2", "tidy readme"),
  terminal(ME, "t3", "w2"),
  session(ME, "s3", "w2", "t3", "waiting_for_you", { model: "sonnet" }),
  workspace(ME, "w3", "far away"),
  terminal(ME, "t4", "w3"),
  session(ME, "s4", "w3", "t4", "idle"),
];
const shellClosed = (from: AnyRecord[]): AnyRecord[] => from.map((r) => (r.kind === "terminal" && r.body.id === "t2" ? terminal(ME, "t2", "w1", "exited", { exit_code: 0 }) : r));
const alsoWorking = (): AnyRecord[] => [...records("idle"), session(ME, "s2", "w1", "t2", "working"), terminal(ME, "t5", "w3"), session(ME, "s5", "w3", "t5", "working")];

const answers: Record<string, () => Response | Promise<Response>> = {};
let reads: string[] = [];
let archiveBodies: { url: string; body: unknown }[] = [];
let attention: unknown[] = [];
let placements: unknown[] = [];
let attentionReads = 0;
const readsOf = (workspace: string) => reads.filter((u) => u.includes(`/${workspace}/`)).length;
const besidesPr = (workspace: string) => reads.filter((u) => u.includes(`/${workspace}/`) && u !== `/api/workspaces/${workspace}/pr`).length;
const changed = (client: QueryClient, workspace: string) => client.getQueryState(["changes", workspace]);
const changesOf = (workspace: string) => reads.filter((u) => u === `/api/workspaces/${workspace}/changes`).length;

let watched: { element: Element; seen: (entries: Partial<IntersectionObserverEntry>[]) => void }[] = [];
let startOnScreen = true;
class FakeObserver {
  constructor(private seen: (entries: Partial<IntersectionObserverEntry>[]) => void) {}
  observe(element: Element) {
    watched.push({ element, seen: this.seen });
    if (startOnScreen) this.seen([{ target: element, isIntersecting: true }]);
  }
  unobserve() {}
  disconnect() {
    watched = watched.filter((w) => w.seen !== this.seen);
  }
}
function scroll(name: string, onScreen: boolean) {
  const element = card(name);
  act(() => {
    for (const w of watched.filter((w) => w.element === element)) w.seen([{ target: element, isIntersecting: onScreen }]);
  });
}

beforeEach(() => {
  reads = [];
  archiveBodies = [];
  attention = [];
  placements = [];
  attentionReads = 0;
  watched = [];
  localStorage.clear();
  startOnScreen = true;
  vi.stubGlobal("IntersectionObserver", FakeObserver);
  answers["/api/workspaces/w1/changes"] = () =>
    json(200, {
      base: "main",
      commits: [
        { hash: "abc1234", subject: "Check the session on login" },
        { hash: "def5678", subject: "Add the login form" },
      ],
      files: [file("src/login.ts", 30, 4), file("README.md", 2, 0, true), file("src/a.ts", 1, 1), file("src/b.ts", 1, 0)],
    } satisfies Changes);
  answers["/api/workspaces/w2/changes"] = () => json(200, { base: "main", commits: [], files: [] } satisfies Changes);
  answers["/api/workspaces/w3/changes"] = () => json(404, { error: "workspace not found" });
  answers["/api/machine"] = () => json(200, { id: ME });
  answers["/api/workspaces/w1/pr"] = () => json(200, { branch: "fix-login", pushed: false, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
  answers["/api/workspaces/w2/pr"] = () => json(200, { branch: "tidy-readme", pushed: false, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
  answers["/api/workspaces/w3/pr"] = () => json(404, { error: "workspace not found" });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/archive")) archiveBodies.push({ url, body: typeof init?.body === "string" ? JSON.parse(init.body) : undefined });
      if (url === "/api/attention") {
        attentionReads += 1;
        return json(200, { items: attention });
      }
      if (url === "/api/placements") return json(200, { requests: placements });
      reads.push(url);
      return answers[url]();
    }),
  );
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const Machines = createContext<MachineView[]>([]);

async function show(machines: MachineView[], onChanges = vi.fn(), props: Partial<ComponentProps<typeof Board>> = {}, served = false, path = "/", client = new QueryClient()) {
  function Shown() {
    const machines = useContext(Machines);
    const board = (
      <Board
        machines={machines}
        projects={settings().projects}
        onJump={() => {}}
        onChanges={onChanges}
        onSteps={() => {}}
        onCreated={() => {}}
        {...props}
      />
    );
    if (!served) return board;
    const noop = () => {};
    return (
      <TerminalActions machines={machines} stale={false} onOpen={noop} onBeside={noop} onSteps={noop} onChanges={noop} onFind={noop} onNewSession={noop}>
        {board}
      </TerminalActions>
    );
  }
  const root = createRootRoute({ component: Shown });
  const router = createRouter({
    routeTree: root.addChildren(["/", "/shipping", "/timeline", "/machines", "/terminals/$terminalId"].map((to) => createRoute({ getParentRoute: () => root, path: to }))),
    history: createMemoryHistory({ initialEntries: [path] }),
  });
  await router.load();
  const tree = (list: MachineView[]) => (
    <Machines.Provider value={list}>
      <QueryClientProvider client={client}>
        <ComposerDraftsProvider>
          <RouterProvider router={router} />
        </ComposerDraftsProvider>
      </QueryClientProvider>
    </Machines.Provider>
  );
  const view = render(tree(machines));
  return { router, client, update: (next: MachineView[]) => view.rerender(tree(next)), unmount: view.unmount };
}

const card = (name: string) => screen.getByRole("article", { name });

describe("Board", () => {
  it("marks each card with its project's face beside the project's name", async () => {
    await show(fleet(records(), settings()));
    expect(within(card("fix login")).getByTitle("demo").textContent).toBe("DE");
  });

  it("shows every workspace as a card in a lane by what it needs: you, its agents, or nothing", async () => {
    await show(fleet(records(), settings()));
    const needs = screen.getByRole("region", { name: "Needs you" });
    const working = screen.getByRole("region", { name: "Working" });
    const quiet = screen.getByRole("region", { name: "Quiet" });
    expect(within(needs).getByRole("article", { name: "tidy readme" })).toBeDefined();
    expect(within(working).getByRole("article", { name: "fix login" })).toBeDefined();
    expect(within(quiet).getByRole("article", { name: "far away" })).toBeDefined();
  });

  it("lists no workspace of a machine the machine list does not hold, nor its terminals or sessions", async () => {
    const all = [
      ...records(),
      sample(OTHER, 1),
      workspace(OTHER, "w9", "cut off"),
      terminal(OTHER, "t9", "w9"),
      session(OTHER, "s9", "w9", "t9", "waiting_for_you", { model: "gone-model" }),
    ];
    await show(fleet(all, settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] })));

    expect(card("fix login")).toBeDefined();
    expect(screen.queryByRole("article", { name: "cut off" })).toBeNull();
    expect(screen.queryByText("gone-model")).toBeNull();
  });

  it("lists a card's terminals with their states, each peeked at from the board and opened from its peek", async () => {
    const { router } = await show(fleet(records(), settings()));
    const login = card("fix login");
    expect(within(login).getByText("Working")).toBeDefined();
    expect(within(login).getByText("Open")).toBeDefined();
    fireEvent.click(within(login).getByRole("link", { name: /^shell/ }));
    const peek = await screen.findByRole("complementary", { name: "Peek at shell in fix login" });
    expect(router.state.location.pathname).toBe("/");
    expect(within(login).getByRole("link", { name: /^shell/ }).getAttribute("href")).toBe("/terminals/t2");
    fireEvent.click(within(peek).getByRole("link", { name: "Open terminal" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
  });

  it("closes a peek with Esc, its close button or a click outside it, and moves it to another session clicked", async () => {
    await show(fleet(records(), settings()));
    const login = card("fix login");
    const peekAt = (name: string) => screen.queryByRole("complementary", { name });
    fireEvent.click(within(login).getByRole("link", { name: /^shell/ }));
    expect(await screen.findByRole("complementary", { name: "Peek at shell in fix login" })).toBeDefined();
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(peekAt("Peek at shell in fix login")).toBeNull());

    fireEvent.click(within(login).getByRole("link", { name: /^shell/ }));
    fireEvent.click(within(screen.getByRole("complementary", { name: "Peek at shell in fix login" })).getByRole("button", { name: "Close peek" }));
    await waitFor(() => expect(peekAt("Peek at shell in fix login")).toBeNull());

    fireEvent.click(within(login).getByRole("link", { name: /^shell/ }));
    fireEvent.pointerDown(document.body);
    await waitFor(() => expect(peekAt("Peek at shell in fix login")).toBeNull());

    fireEvent.click(within(login).getByRole("link", { name: /^shell/ }));
    fireEvent.click(within(login).getByRole("link", { name: /^opus/ }));
    expect(await screen.findByRole("complementary", { name: "Peek at opus in fix login" })).toBeDefined();
    expect(peekAt("Peek at shell in fix login")).toBeNull();
  });

  it("closes a peek when the session it shows is clicked again, from its row or its card's title", async () => {
    await show(fleet(records(), settings()));
    const login = card("fix login");
    const peekAt = (name: string) => screen.queryByRole("complementary", { name });
    const row = within(login).getByRole("link", { name: /^opus/ });
    fireEvent.pointerDown(row);
    fireEvent.click(row);
    expect(await screen.findByRole("complementary", { name: "Peek at opus in fix login" })).toBeDefined();
    fireEvent.pointerDown(row);
    fireEvent.click(row);
    await waitFor(() => expect(peekAt("Peek at opus in fix login")).toBeNull());

    const title = within(within(login).getByRole("heading")).getByRole("link");
    fireEvent.click(title);
    expect(await screen.findByRole("complementary", { name: "Peek at opus in fix login" })).toBeDefined();
    fireEvent.click(title);
    await waitFor(() => expect(peekAt("Peek at opus in fix login")).toBeNull());
  });

  it("closes a peek with Esc from inside its terminal, and the session never gets the Esc", async () => {
    typed.length = 0;
    await show(fleet(records(), settings()));
    fireEvent.click(within(card("fix login")).getByRole("link", { name: /^opus/ }));
    const peek = await screen.findByRole("complementary", { name: "Peek at opus in fix login" });
    const input = within(peek).getByRole("textbox", { name: "Terminal input" });
    input.focus();
    fireEvent.keyDown(input, { key: "a" });
    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("complementary")).toBeNull());
    expect(typed).toEqual(["a"]);
  });

  it("shows the peeked session's live terminal in the peek, with a command box only for the terminal with no session", async () => {
    await show(fleet(records(), settings()));
    fireEvent.click(within(card("fix login")).getByRole("link", { name: /^opus/ }));
    const peek = await screen.findByRole("complementary", { name: "Peek at opus in fix login" });
    expect(within(peek).getByTestId("terminal-pane").dataset).toMatchObject({ terminal: "t1", command: "false" });
    fireEvent.click(within(card("fix login")).getByRole("link", { name: /^shell/ }));
    const moved = await screen.findByRole("complementary", { name: "Peek at shell in fix login" });
    expect(within(moved).getByTestId("terminal-pane").dataset).toMatchObject({ terminal: "t2", command: "true" });
  });

  it("takes the keyboard into a peek as it opens, and gives it back to the row that opened it as it closes", async () => {
    await show(fleet(records(), settings()));
    const row = within(card("fix login")).getByRole("link", { name: /^shell/ });
    row.focus();
    fireEvent.click(row);
    const peek = await screen.findByRole("complementary", { name: "Peek at shell in fix login" });
    await waitFor(() => expect(document.activeElement).toBe(within(peek).getByRole("link", { name: "Open terminal" })));
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("complementary")).toBeNull());
    expect(document.activeElement).toBe(row);
  });

  it("keeps the board behind a peek out of reach on a narrow screen, where the peek covers it", async () => {
    let wide = false;
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 768px)" && wide, addEventListener: () => {}, removeEventListener: () => {} }));
    await show(fleet(records(), settings()));
    const login = card("fix login");
    expect(login.closest("[inert]")).toBeNull();
    fireEvent.click(within(login).getByRole("link", { name: /^shell/ }));
    await screen.findByRole("complementary", { name: "Peek at shell in fix login" });
    expect(login.closest("[inert]")).not.toBeNull();
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(login.closest("[inert]")).toBeNull());
    cleanup();
    wide = true;
    await show(fleet(records(), settings()));
    fireEvent.click(within(card("fix login")).getByRole("link", { name: /^shell/ }));
    await screen.findByRole("complementary", { name: "Peek at shell in fix login" });
    expect(card("fix login").closest("[inert]")).toBeNull();
  });

  it("leaves a click with ⌘ or Ctrl on a row or a title to its link, with no peek", async () => {
    await show(fleet(records(), settings()));
    const login = card("fix login");
    const row = within(login).getByRole("link", { name: /^shell/ });
    expect(fireEvent.click(row, { metaKey: true })).toBe(true);
    expect(fireEvent.click(row, { ctrlKey: true })).toBe(true);
    expect(fireEvent.click(within(within(login).getByRole("heading")).getByRole("link"), { metaKey: true })).toBe(true);
    expect(screen.queryByRole("complementary")).toBeNull();
    expect(fireEvent.click(row)).toBe(false);
    expect(await screen.findByRole("complementary", { name: "Peek at shell in fix login" })).toBeDefined();
  });

  it("says beside a session's state how long it has held it, marked once it has kept you waiting half an hour", async () => {
    const MIN = 60_000;
    const timed: AnyRecord[] = [
      sample(ME, 1),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1"),
      session(ME, "s1", "w1", "t1", "working", { since: Date.now() - 14 * MIN }),
      workspace(ME, "w2", "tidy readme"),
      terminal(ME, "t3", "w2"),
      session(ME, "s3", "w2", "t3", "waiting_for_you", { since: Date.now() - 125 * MIN }),
      workspace(ME, "w3", "far away"),
      terminal(ME, "t4", "w3"),
      session(ME, "s4", "w3", "t4", "waiting_for_you", { since: Date.now() - 5 * MIN }),
      terminal(ME, "t5", "w3"),
    ];
    await show(fleet(timed, settings()));
    const held = (name: string) => card(name).querySelector("[data-in-state]");
    expect(held("fix login")?.textContent).toBe("14m");
    expect(held("fix login")?.hasAttribute("data-long")).toBe(false);
    expect(held("tidy readme")?.textContent).toBe("2h 5m");
    expect(held("tidy readme")?.hasAttribute("data-long")).toBe(true);
    expect(held("far away")?.textContent).toBe("5m");
    expect(held("far away")?.hasAttribute("data-long")).toBe(false);
    expect(card("far away").querySelectorAll("[data-in-state]")).toHaveLength(1);
  });

  it("shows no time for a session from a daemon that does not say when its state began", async () => {
    await show(fleet(records(), settings()));
    expect(document.querySelector("[data-in-state]")).toBeNull();
  });

  it("shows under an idle session what Claude said at the end of its turn, and nothing under a working one", async () => {
    const said = "Fixed the login check. All tests pass.";
    const briefs = { s1: { title: null, now: null, said: "left over" }, s4: { title: null, now: null, said } };
    await show(fleet(records(), settings(), briefs));
    expect(within(card("far away")).getByRole("button", { name: said })).toBeDefined();
    expect(within(card("fix login")).queryByText("left over")).toBeNull();
    fireEvent.click(within(card("far away")).getByRole("button", { name: said }));
    expect(within(card("far away")).getByRole("textbox", { name: "Reply to opus" })).toBeDefined();
  });

  it("keeps a card to its sessions and its PR: no line counts, files or commits, though it reads its changes for an idle session's next steps", async () => {
    const { client } = await show(fleet(records("idle"), settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    await waitFor(() => expect(changed(client, "w3")?.error).toBeTruthy());
    expect(changesOf("w2")).toBe(0);
    const login = card("fix login");
    for (const text of ["+34", "4 files", "2 commits", "1 uncommitted", "login.ts", "abc1234", "Check the session on login"]) expect(within(login).queryByText(text)).toBeNull();
    expect(within(login).queryByRole("button", { name: "Changes in fix login" })).toBeNull();
    expect(within(card("tidy readme")).queryByText("No changes yet")).toBeNull();
    expect(within(card("far away")).queryByText(/can.t be read from here/i)).toBeNull();
  });

  const threeMachines = () =>
    fleet(
      [...records(), workspace(ME, "w9", "empty one"), sample(OTHER, 1), workspace(OTHER, "w8", "empty there"), sample("machine-3", 1), workspace("machine-3", "w7", "asleep there")],
      settings({
        machines: [
          { id: ME, name: "studio", address: "127.0.0.1", key: "" },
          { id: OTHER, name: "laptop", address: "127.0.0.2", key: "" },
          { id: "machine-3", name: "mini", address: "127.0.0.3", key: "" },
        ],
      }),
      {},
      [ME, OTHER],
    );

  it("offers a new session or shell on an empty workspace of any online machine, so its card is not a dead end", async () => {
    answers["/api/workspaces/w9/pr"] = () => json(200, { branch: "empty-one", pushed: false, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
    answers["/api/workspaces/w9/changes"] = () => json(200, { base: "main", commits: [], files: [] });
    await show(threeMachines(), vi.fn(), {}, true);
    const empty = card("empty one");
    expect(within(empty).getByText(/No terminals/)).toBeDefined();
    expect(await within(empty).findByRole("button", { name: "New session in empty one" })).toBeDefined();
    expect(within(empty).getByRole("button", { name: "New shell in empty one" })).toBeDefined();
    expect(within(card("fix login")).queryByRole("button", { name: /^New (session|shell) in/ })).toBeNull();
    expect(within(card("empty there")).getByRole("button", { name: "New session in empty there" })).toBeDefined();
    expect(within(card("empty there")).getByRole("button", { name: "New shell in empty there" })).toBeDefined();
    expect(within(card("asleep there")).getByText(/No terminals/)).toBeDefined();
    expect(within(card("asleep there")).queryByRole("button", { name: /^New (session|shell) in/ })).toBeNull();
  });

  it("opens a workspace's menu on a right-click anywhere on its card, and a terminal's on its row", async () => {
    answers["/api/workspaces/w8/shells"] = () => json(201, { id: "t-new" });
    await show(threeMachines(), vi.fn(), {}, true);
    fireEvent.contextMenu(card("empty there"));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Changes in empty there", "New session in empty there", "New shell in empty there", "Archive empty there"]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "New shell in empty there" }));
    await waitFor(() => expect(reads).toContain("/api/workspaces/w8/shells"));
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    fireEvent.contextMenu(card("asleep there"));
    const asleep = await screen.findByRole("menu");
    expect(within(asleep).queryByRole("menuitem", { name: /^New (session|shell) in/ })).toBeNull();
    fireEvent.keyDown(asleep, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    fireEvent.contextMenu(within(card("fix login")).getByRole("link", { name: /^opus/ }));
    const row = await screen.findByRole("menu");
    expect(within(row).getByRole("menuitem", { name: "Rename" })).toBeDefined();
    expect(screen.getAllByRole("menu")).toHaveLength(1);
  });

  it("opens only a row's terminal menu when the row is pressed and held on a touch screen", async () => {
    await show(threeMachines(), vi.fn(), {}, true);
    fireEvent.pointerDown(within(card("fix login")).getByRole("link", { name: /^opus/ }), { pointerType: "touch", clientX: 10, clientY: 10 });
    const row = await screen.findByRole("menu", {}, { timeout: 2000 });
    expect(within(row).getByRole("menuitem", { name: "Rename" })).toBeDefined();
    await new Promise((done) => setTimeout(done, 300));
    expect(screen.getAllByRole("menu")).toHaveLength(1);
  });

  it("opens a card's workspace menu when the card is pressed and held on a touch screen", async () => {
    await show(threeMachines(), vi.fn(), {}, true);
    fireEvent.pointerDown(within(card("empty there")).getByText("empty there"), { pointerType: "touch", clientX: 10, clientY: 10 });
    const menu = await screen.findByRole("menu", {}, { timeout: 2000 });
    expect(within(menu).getByRole("menuitem", { name: "Changes in empty there" })).toBeDefined();
  });

  it("opens no menu once a touch hold on a card or a row is let go, cancelled or moved", async () => {
    await show(threeMachines(), vi.fn(), {}, true);
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const targets = [() => within(card("empty there")).getByText("empty there"), () => within(card("fix login")).getByRole("link", { name: /^opus/ })];
    const ends = [(at: Element) => fireEvent.pointerUp(at), (at: Element) => fireEvent.pointerCancel(at), (at: Element) => fireEvent.pointerMove(at, { pointerType: "touch" })];
    for (const target of targets) {
      for (const end of ends) {
        fireEvent.pointerDown(target(), { pointerType: "touch", clientX: 10, clientY: 10 });
        end(target());
        await act(() => vi.advanceTimersByTimeAsync(1_000));
        expect(screen.queryByRole("menu")).toBeNull();
      }
    }
    fireEvent.pointerDown(targets[0](), { pointerType: "touch", clientX: 10, clientY: 10 });
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(await screen.findByRole("menu")).toBeDefined();
  });

  it("opens no workspace menu when the held card's workspace leaves the fleet before the hold ends", async () => {
    const { update } = await show(threeMachines(), vi.fn(), {}, true);
    vi.useFakeTimers({ shouldAdvanceTime: true });
    fireEvent.pointerDown(within(card("empty there")).getByText("empty there"), { pointerType: "touch", clientX: 10, clientY: 10 });
    update(threeMachines().map((m) => ({ ...m, workspaces: m.workspaces.filter((w) => w.id !== "w8") })));
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(screen.queryByText("empty there")).toBeNull();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("names a card's newest ended session where its terminals are all closed, instead of saying it has none", async () => {
    const HOUR = 3_600_000;
    await show(
      fleet(
        [
          ...records(),
          workspace(ME, "w6", "dead build"),
          terminal(ME, "t6", "w6", "exited", { deleted: true }),
          session(ME, "s6", "w6", "t6", "finished", { version: 2 }),
          terminal(ME, "t7", "w6", "exited", { deleted: true }),
          session(ME, "s7", "w6", "t7", "failed", { version: 5, since: Date.now() - 11 * HOUR }),
        ],
        settings(),
      ),
      vi.fn(),
      {},
      true,
    );
    const dead = card("dead build");
    expect(within(dead).queryByText(/No terminals/)).toBeNull();
    const ended = within(dead).getByRole("listitem", { name: "opus Failed" });
    expect(within(ended).getByText("Failed")).toBeDefined();
    expect(ended.querySelector("[data-in-state]")?.textContent).toBe("11h 0m");
    expect(within(ended).queryByRole("link")).toBeNull();
    expect(await within(dead).findByRole("button", { name: "New session in dead build" })).toBeDefined();
  });

  it("names the ended session with the highest version, whichever order the records come in", async () => {
    await show(
      fleet(
        [
          ...records(),
          workspace(ME, "w6", "dead build"),
          terminal(ME, "t7", "w6", "exited", { deleted: true }),
          session(ME, "s7", "w6", "t7", "failed", { version: 5 }),
          terminal(ME, "t6", "w6", "exited", { deleted: true }),
          session(ME, "s6", "w6", "t6", "finished", { version: 2 }),
        ],
        settings(),
      ),
    );
    const dead = card("dead build");
    expect(within(dead).getByRole("listitem", { name: "opus Failed" })).toBeDefined();
    expect(within(dead).queryByRole("listitem", { name: "opus Finished" })).toBeNull();
  });

  it("stops offering a new session or shell on an empty workspace once it is archiving", async () => {
    answers["/api/workspaces/w9/pr"] = () => json(200, { branch: "empty-one", pushed: false, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
    answers["/api/workspaces/w9/changes"] = () => json(200, { base: "main", commits: [], files: [] });
    answers["/api/workspaces/w9/archive"] = () => new Promise<Response>(() => {});
    const { client } = await show(fleet([...records(), workspace(ME, "w9", "empty one")], settings()), vi.fn(), {}, true);
    expect(await within(card("empty one")).findByRole("button", { name: "New session in empty one" })).toBeDefined();

    void client.getMutationCache().build(client, archiveOf("w9")).execute(false);
    await waitFor(() => expect(within(card("empty one")).getByText("Archiving…")).toBeDefined());
    expect(within(card("empty one")).queryByRole("button", { name: /^New (session|shell) in/ })).toBeNull();
  });

  it("leaves new sessions, new shells and Archive out of an archiving card's menu", async () => {
    answers["/api/workspaces/w9/pr"] = () => json(200, { branch: "empty-one", pushed: false, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
    answers["/api/workspaces/w9/changes"] = () => json(200, { base: "main", commits: [], files: [] });
    answers["/api/workspaces/w9/archive"] = () => new Promise<Response>(() => {});
    const { client } = await show(fleet([...records(), workspace(ME, "w9", "empty one")], settings()), vi.fn(), {}, true);
    void client.getMutationCache().build(client, archiveOf("w9")).execute(false);
    await waitFor(() => expect(within(card("empty one")).getByText("Archiving…")).toBeDefined());
    fireEvent.contextMenu(card("empty one"));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Changes in empty one"]);
  });

  it("reads no changes for a card whose agents work or wait on you, and reads them once a session in it goes idle, as when a turn ends", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { client, update } = await show(fleet(records("working"), settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w3")?.error).toBeTruthy());
    await act(() => vi.advanceTimersByTimeAsync(BOARD_BUSY_EVERY * 2 + 100));
    expect(changesOf("w1")).toBe(0);
    expect(changesOf("w2")).toBe(0);
    update(fleet(records("idle"), settings()));
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    expect(changesOf("w1")).toBe(1);
    expect(changesOf("w2")).toBe(0);
  });

  it("reads an idle card's changes again when one of its terminals changes state", async () => {
    const { client, update } = await show(fleet(records("idle"), settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    const before = changesOf("w1");
    update(fleet(shellClosed(records("idle")), settings()));
    await waitFor(() => expect(changesOf("w1")).toBe(before + 1));
  });

  it("reads a card's changes again when one of its agents rests while another works, though another view read them a moment before", async () => {
    const client = new QueryClient();
    client.setQueryData(["changes", "w1"], { base: "main", commits: [], files: [] } satisfies Changes);
    const two = (state: SessionState) => [...records(state), session(ME, "s2", "w1", "t2", "working")];
    const { update } = await show(fleet(two("working"), settings()), vi.fn(), {}, true, "/", client);
    await act(async () => {});
    expect(changesOf("w1")).toBe(0);
    update(fleet(two("idle"), settings()));
    await waitFor(() => expect(changesOf("w1")).toBe(1));
  });

  it("reads nothing again for a workspace the daemon answered 404 when one of its terminals changes state", async () => {
    const shell = (state: "running" | "exited") => (state === "running" ? terminal(ME, "t9", "w3") : terminal(ME, "t9", "w3", "exited", { exit_code: 0 }));
    const { client, update } = await show(fleet([...records("idle"), shell("running")], settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w3")?.error).toBeTruthy());
    await waitFor(() => expect(reads).toContain("/api/workspaces/w3/pr"));
    const far = readsOf("w3");
    expect(far).toBe(2);
    const login = changesOf("w1");

    update(fleet([...shellClosed(records("idle")), shell("exited")], settings()));
    await waitFor(() => expect(changesOf("w1")).toBe(login + 1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(readsOf("w3")).toBe(far);
  });

  it("reads a workspace's changes again when a terminal changes state, but not where its branch stands once that answered 404", async () => {
    answers["/api/workspaces/w1/pr"] = () => json(404, { error: "workspace not found" });
    const prOf = (workspace: string) => reads.filter((u) => u === `/api/workspaces/${workspace}/pr`).length;
    const { client, update } = await show(fleet(records("idle"), settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    await waitFor(() => expect(prOf("w1")).toBeGreaterThan(0));
    const changes = changesOf("w1");
    const pr = prOf("w1");

    update(fleet(shellClosed(records("idle")), settings()));
    await waitFor(() => expect(changesOf("w1")).toBe(changes + 1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w1")).toBe(pr);
  });

  it("reads a card's changes only once the card is on screen", async () => {
    startOnScreen = false;
    const { client } = await show(fleet(records("idle"), settings()), vi.fn(), {}, true);
    await act(async () => {});
    expect(reads.filter((u) => u.startsWith("/api/workspaces/"))).toEqual([]);
    scroll("fix login", true);
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    expect(changesOf("w1")).toBe(1);
    expect(readsOf("w2")).toBe(0);
  });

  it("reads an idle card again on a timer only while another agent in it works, and never a quiet one", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const quiet = alsoWorking().map((r) => (r.kind === "session" && r.body.id === "s3" ? session(ME, "s3", "w2", "t3", "idle") : r));
    const { client } = await show(fleet(quiet, settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    await waitFor(() => expect(changed(client, "w2")?.data).toBeDefined());
    const working = changesOf("w1");
    const waiting = changesOf("w2");
    const twoMinutes = 120_000;
    await act(() => vi.advanceTimersByTimeAsync(twoMinutes + 100));
    expect(changesOf("w1")).toBe(working + Math.floor(twoMinutes / BOARD_BUSY_EVERY));
    expect(changesOf("w2")).toBe(waiting);
  });

  it("keeps reading an idle card whose other agent works after a failed read, and stops for a workspace the daemon does not have", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    answers["/api/workspaces/w1/changes"] = () => json(500, { error: "git hiccup" });
    const { client } = await show(fleet(alsoWorking(), settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w3")?.error).toBeTruthy());
    const twoMinutes = 120_000;
    await act(() => vi.advanceTimersByTimeAsync(twoMinutes + 100));
    expect(changesOf("w1")).toBe(1 + Math.floor(twoMinutes / Math.max(BOARD_BUSY_EVERY, RETRY_EVERY)));
    expect(changesOf("w3")).toBe(1);
  });

  it("reads a card whose terminal changed state off screen when it comes back on screen, not before", async () => {
    const { client, update } = await show(fleet(records("idle"), settings()), vi.fn(), {}, true);
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    const before = changesOf("w1");
    scroll("fix login", false);
    update(fleet(shellClosed(records("idle")), settings()));
    await act(async () => {});
    expect(changesOf("w1")).toBe(before);
    scroll("fix login", true);
    await waitFor(() => expect(changesOf("w1")).toBe(before + 1));
  });

  it("stops reading a card's changes once its workspace is archiving or archived", async () => {
    let archived: (done: Response) => void = () => {};
    const archive = new Promise<Response>((resolve) => (archived = resolve));
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        reads.push(url);
        return url.endsWith("/archive") ? archive : answers[url]();
      }),
    );
    const { client, update } = await show(fleet(records("idle"), settings()), vi.fn(), {}, true);
    const login = card("fix login");
    await waitFor(() => expect(changed(client, "w1")?.data).toBeDefined());
    answers["/api/workspaces/w1/changes"] = () => json(200, { base: "main", commits: [], files: [file("src/login.ts", 0, 24986)] } satisfies Changes);
    const before = changesOf("w1");

    void client.getMutationCache().build(client, archiveOf("w1")).execute(true);
    await waitFor(() => expect(within(login).getByText(/archiving/i)).toBeDefined());
    const closed = records("idle").filter((r) => !(r.kind === "session" && r.body.workspace === "w1") && !(r.kind === "terminal" && r.body.workspace === "w1"));
    update(fleet(closed, settings()));
    await act(async () => {});

    archived(new Response(null, { status: 204 }));
    await act(async () => {});
    update(fleet(shellClosed(records("idle")), settings()));
    await act(async () => {});
    expect(changesOf("w1") - before).toBe(0);
    expect(reads.filter((u) => u === "/api/workspaces/w1/archive")).toHaveLength(1);
    expect(within(card("fix login")).getByText(/archiving/i)).toBeDefined();
  });

  it("shows the timeline of every session's turns on /timeline, and keeps nothing in the browser for it", async () => {
    await show(fleet(records(), settings()), vi.fn(), {}, false, "/timeline");
    expect(await screen.findByRole("region", { name: "Timeline" })).toBeDefined();
    expect(screen.queryByRole("region", { name: "Working" })).toBeNull();
  });

  it("has one lens control of three links: Lanes, Shipping and Timeline, the current one marked", async () => {
    await show(fleet(records(), settings()));
    const lens = screen.getByRole("navigation", { name: "View" });
    expect(within(lens).getAllByRole("link").map((l) => [l.textContent, l.getAttribute("href")])).toEqual([
      ["Lanes", "/"],
      ["Shipping", "/shipping"],
      ["Timeline", "/timeline"],
    ]);
    expect(within(lens).getByRole("link", { name: "Lanes" }).getAttribute("aria-current")).toBe("page");
    expect(within(lens).getByRole("link", { name: "Shipping" }).getAttribute("aria-current")).toBeNull();
    expect(screen.queryByRole("radiogroup", { name: "View" })).toBeNull();
    expect(screen.queryByRole("group", { name: "Group cards by" })).toBeNull();
  });

  it.each([
    ["/shipping", "Shipping"],
    ["/timeline", "Timeline"],
  ])("marks %s's link as the current one", async (path, name) => {
    await show(fleet(records(), settings()), vi.fn(), {}, false, path);
    const lens = screen.getByRole("navigation", { name: "View" });
    expect(within(lens).getByRole("link", { name }).getAttribute("aria-current")).toBe("page");
    expect(within(lens).getByRole("link", { name: "Lanes" }).getAttribute("aria-current")).toBeNull();
  });
});

describe("The Board peek's Esc", () => {
  const open = async () => {
    await show(fleet(records(), settings()));
    fireEvent.click(within(card("fix login")).getByRole("link", { name: /^opus/ }));
    return screen.findByRole("complementary", { name: "Peek at opus in fix login" });
  };

  it("leaves an Esc in a text box outside the peek to the text box", async () => {
    await open();
    const box = screen.getByRole("textbox", { name: "New task" });
    box.focus();
    fireEvent.keyDown(box, { key: "Escape" });
    await act(async () => {});
    expect(screen.getByRole("complementary", { name: "Peek at opus in fix login" })).toBeDefined();
  });

  it("leaves an Esc to a dialog that is open, wherever it is pressed outside the peek", async () => {
    await open();
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    const field = document.createElement("button");
    dialog.append(field);
    document.body.append(dialog);
    fireEvent.keyDown(field, { key: "Escape" });
    fireEvent.keyDown(document.body, { key: "Escape" });
    await act(async () => {});
    dialog.remove();
    expect(screen.getByRole("complementary", { name: "Peek at opus in fix login" })).toBeDefined();
  });

  it("stays open on an Esc something on the board already handled", async () => {
    await open();
    const handled = (event: KeyboardEvent) => event.preventDefault();
    document.body.addEventListener("keydown", handled);
    fireEvent.keyDown(document.body, { key: "Escape" });
    document.body.removeEventListener("keydown", handled);
    await act(async () => {});
    expect(screen.getByRole("complementary", { name: "Peek at opus in fix login" })).toBeDefined();
  });

  it("closes on an Esc inside the peek, its terminal included, and keeps the key from the session", async () => {
    typed.length = 0;
    const peek = await open();
    const reached = vi.fn();
    peek.addEventListener("keydown", reached);
    expect(fireEvent.keyDown(within(peek).getByRole("button", { name: "Close peek" }), { key: "Escape" })).toBe(false);
    await waitFor(() => expect(screen.queryByRole("complementary")).toBeNull());
    expect(reached).not.toHaveBeenCalled();

    fireEvent.click(within(card("fix login")).getByRole("link", { name: /^opus/ }));
    const again = await screen.findByRole("complementary", { name: "Peek at opus in fix login" });
    const input = within(again).getByRole("textbox", { name: "Terminal input" });
    input.focus();
    expect(fireEvent.keyDown(input, { key: "Escape" })).toBe(false);
    await waitFor(() => expect(screen.queryByRole("complementary")).toBeNull());
    expect(typed).toEqual([]);
  });

  it("closes on an Esc pressed on the board", async () => {
    await open();
    fireEvent.keyDown(document.body, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("complementary")).toBeNull());
  });
});

describe("As a list", () => {
  const asList = () => fireEvent.click(within(screen.getByRole("group", { name: "Show workspaces as" })).getByRole("button", { name: "List" }));

  it("shows each workspace as one line in the same lanes, and keeps the choice for next time", async () => {
    await show(fleet(records(), settings()));
    asList();
    const needs = screen.getByRole("region", { name: "Needs you" });
    const line = within(needs).getByRole("article", { name: "tidy readme" });
    expect(within(line).getByRole("link", { name: "tidy readme" }).getAttribute("href")).toBe("/terminals/t3");
    expect(within(line).getByText("Needs you")).toBeDefined();
    expect(within(screen.getByRole("region", { name: "Working" })).getByRole("article", { name: "fix login" })).toBeDefined();
    expect(within(screen.getByRole("group", { name: "Show workspaces as" })).getByRole("button", { name: "List" }).getAttribute("aria-pressed")).toBe("true");
    expect(localStorage.getItem("foundry.layout")).toBe("list");
    for (const each of within(screen.getByRole("group", { name: "Show workspaces as" })).getAllByRole("button")) {
      expect(`${buttonShape} ${pressed}`.split(" ").filter((c) => !each.classList.contains(c))).toEqual([]);
    }
    expect(within(card("fix login")).queryByRole("list")).toBeNull();
  });

  it("marks each line with its project's face, as a card is", async () => {
    await show(fleet(records(), settings()));
    asList();
    expect(within(card("fix login")).getByTitle("demo").textContent).toBe("DE");
  });

  it("leaves a click with ⌘ or Ctrl on a glyph to its link, with no peek", async () => {
    await show(fleet(records(), settings()));
    asList();
    const glyph = within(card("fix login")).getByRole("link", { name: "shell Open" });
    expect(fireEvent.click(glyph, { metaKey: true })).toBe(true);
    expect(fireEvent.click(glyph, { ctrlKey: true })).toBe(true);
    expect(screen.queryByRole("complementary")).toBeNull();
    expect(fireEvent.click(glyph)).toBe(false);
    expect(await screen.findByRole("complementary", { name: "Peek at shell in fix login" })).toBeDefined();
  });

  it("opens each terminal from its glyph and the changes from the line's count", async () => {
    const onChanges = vi.fn();
    const { router } = await show(fleet(records(), settings()), onChanges, {}, true);
    asList();
    const login = card("fix login");
    fireEvent.click(within(login).getByRole("link", { name: "shell Open" }));
    fireEvent.click(within(await screen.findByRole("complementary", { name: "Peek at shell in fix login" })).getByRole("link", { name: "Open terminal" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t2"));
    await waitFor(() => expect(within(login).getByText("+34")).toBeDefined());
    expect(within(login).getByText("−5")).toBeDefined();
    expect(within(login).getByText("1 uncommitted")).toBeDefined();
    fireEvent.click(within(login).getByRole("button", { name: "Changes in fix login" }));
    expect(onChanges).toHaveBeenCalledWith("w1");
    await waitFor(() => expect(within(card("tidy readme")).getByText("No changes")).toBeDefined());
  });

  it("keeps a line's glyphs to three, and with more shows two and how many others", async () => {
    await show(fleet([...records(), terminal(ME, "t5", "w1"), terminal(ME, "t6", "w1")], settings()));
    asList();
    const login = card("fix login");
    expect(within(login).getAllByRole("link", { name: /Open|Working/ })).toHaveLength(2);
    expect(within(login).getByText("+2")).toBeDefined();
    expect(within(card("tidy readme")).queryByText(/^\+\d$/)).toBeNull();
  });

  it("says on the line what its first terminal is doing: the question, the tool, or the first line Claude said", async () => {
    const briefs = {
      s1: { title: null, now: { kind: "tool" as const, text: "Edit src/login.ts" }, said: undefined },
      s3: { title: null, now: { kind: "ask" as const, text: "May I run the migration?" } },
      s4: { title: null, now: null, said: "Fixed the login check.\nAll tests pass." },
    };
    await show(fleet(records(), settings(), briefs));
    asList();
    expect(within(card("fix login")).getByText("Edit src/login.ts")).toBeDefined();
    expect(within(card("tidy readme")).getByText("May I run the migration?")).toBeDefined();
    const said = within(card("far away")).getByText("Fixed the login check.");
    expect(said.getAttribute("title")).toBe("Fixed the login check.\nAll tests pass.");
  });

  it("reads a line's changes only once it is on screen, as a card does", async () => {
    startOnScreen = false;
    localStorage.setItem("foundry.layout", "list");
    await show(fleet(records(), settings()), vi.fn(), {}, true);
    await act(async () => {});
    expect(reads.filter((u) => u.startsWith("/api/workspaces/"))).toEqual([]);
    scroll("fix login", true);
    await waitFor(() => expect(within(card("fix login")).getByText("+34")).toBeDefined());
    expect(readsOf("w2")).toBe(0);
  });

  it("reads changes only for a line of this machine's workspace, as a card does, and shows a peer's line no count", async () => {
    localStorage.setItem("foundry.layout", "list");
    answers["/api/workspaces/w8/changes"] = () => json(200, { base: "main", commits: [], files: [file("src/far.ts", 7, 1)] } satisfies Changes);
    answers["/api/workspaces/w8/pr"] = () => json(200, { branch: "on-the-laptop", pushed: true, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
    const peer = (state: SessionState) => [sample(OTHER, 1), workspace(OTHER, "w8", "on the laptop"), terminal(OTHER, "t8", "w8"), session(OTHER, "s8", "w8", "t8", state)];
    const machines = settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "127.0.0.2", key: "" }] });
    const { update } = await show(fleet([...records("waiting_for_you"), ...peer("working")], machines), vi.fn(), {}, true);
    await waitFor(() => expect(within(card("fix login")).getByText("+34")).toBeDefined());
    expect(changesOf("w1")).toBe(1);
    expect(changesOf("w8")).toBe(0);
    const there = card("on the laptop");
    expect(within(there).queryByRole("button", { name: "Changes in on the laptop" })).toBeNull();
    expect(within(there).queryByText("+7")).toBeNull();
    const login = changesOf("w1");
    update(fleet([...records("failed"), ...peer("waiting_for_you")], machines));
    await waitFor(() => expect(changesOf("w1")).toBe(login + 1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(changesOf("w8")).toBe(0);
  });

  it("says on a peer workspace's line that it is archiving while its archive runs, and still reads none of its changes", async () => {
    localStorage.setItem("foundry.layout", "list");
    answers["/api/workspaces/w8/archive"] = () => new Promise<Response>(() => {});
    answers["/api/workspaces/w8/pr"] = () => json(200, { branch: "on-the-laptop", pushed: true, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
    const machines = settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "127.0.0.2", key: "" }] });
    const { client } = await show(fleet([...records(), sample(OTHER, 1), workspace(OTHER, "w8", "on the laptop"), terminal(OTHER, "t8", "w8")], machines), vi.fn(), {}, true);
    await waitFor(() => expect(within(card("fix login")).getByText("+34")).toBeDefined());
    expect(within(card("on the laptop")).queryByText(/archiving/i)).toBeNull();

    void client.getMutationCache().build(client, archiveOf("w8")).execute(false);
    await waitFor(() => expect(within(card("on the laptop")).getByText("Archiving…")).toBeDefined());
    expect(besidesPr("w8")).toBe(1);
  });

  it("opens as a list for a browser that kept it, and goes back to cards", async () => {
    localStorage.setItem("foundry.layout", "list");
    await show(fleet(records(), settings()));
    expect(within(card("fix login")).queryByText("Open")).toBeNull();
    fireEvent.click(within(screen.getByRole("group", { name: "Show workspaces as" })).getByRole("button", { name: "Cards" }));
    expect(within(card("fix login")).getByText("Open")).toBeDefined();
    expect(localStorage.getItem("foundry.layout")).toBe("cards");
  });
});

describe("Grouped by shipping", () => {
  const commit = (hash: string, subject: string) => ({ hash, subject });
  const shipping = (extra: Partial<Shipping> = {}): Shipping => ({ branch: "b", pushed: false, unpushed: 0, pr: null, unreachable: false, ...extra });
  const pr = (number: number, state: "open" | "merged", checks: "failing" | "passing") => ({ number, title: `PR ${number}`, url: `https://github.com/o/r/pull/${number}`, state, draft: false, checks, review: "none" as const });
  const fleetOf = (draft: SessionState = "idle"): AnyRecord[] => [
    sample(ME, 1),
    sample(OTHER, 1),
    workspace(ME, "w1", "draft login"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", draft),
    workspace(ME, "w2", "push docs"),
    terminal(ME, "t2", "w2"),
    session(ME, "s2", "w2", "t2", "working"),
    workspace(ME, "w3", "fix footer"),
    terminal(ME, "t3", "w3"),
    session(ME, "s3", "w3", "t3", "idle"),
    workspace(ME, "w4", "rename api"),
    terminal(ME, "t4", "w4"),
    workspace(ME, "w5", "say hi"),
    terminal(ME, "t5", "w5"),
    workspace(OTHER, "w6", "far off"),
    terminal(OTHER, "t6", "w6"),
  ];
  const lane = (name: string) => screen.getByRole("region", { name });
  const listed = () => settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });

  beforeEach(() => {
    FakeSocket.all = [];
    vi.stubGlobal("WebSocket", FakeSocket);
    answers["/api/machine"] = () => json(200, { id: ME });
    answers["/api/workspaces/w1/changes"] = () => json(200, { base: "main", commits: [commit("aaa1111", "Draft the login form")], files: [file("src/login.ts", 40, 2), file("README.md", 3, 0, true)] } satisfies Changes);
    answers["/api/workspaces/w1/pr"] = () => json(200, shipping({ unpushed: 1 }));
    answers["/api/workspaces/w2/changes"] = () => json(200, { base: "main", commits: [commit("bbb2222", "Document the API")], files: [file("docs/api.md", 12, 1)] } satisfies Changes);
    answers["/api/workspaces/w2/pr"] = () => json(200, shipping({ pushed: true }));
    answers["/api/workspaces/w3/changes"] = () => json(200, { base: "main", commits: [commit("ccc3333", "Show the version")], files: [file("src/footer.tsx", 5, 1)] } satisfies Changes);
    answers["/api/workspaces/w3/pr"] = () => json(200, shipping({ pushed: true, pr: pr(12, "open", "failing") }));
    answers["/api/workspaces/w4/changes"] = () => json(200, { base: "main", commits: [commit("ddd4444", "Rename the API")], files: [file("src/api.ts", 9, 9)] } satisfies Changes);
    answers["/api/workspaces/w4/pr"] = () => json(200, shipping({ pushed: true, pr: pr(9, "merged", "passing") }));
    answers["/api/workspaces/w5/changes"] = () => json(200, { base: "main", commits: [], files: [] } satisfies Changes);
    answers["/api/workspaces/w5/pr"] = () => json(200, shipping());
    answers["/api/workspaces/w6/pr"] = () => json(200, shipping({ pushed: true }));
  });

  it("keeps a workspace whose changes could not be read in Not read from here, and does not read it again and again", async () => {
    answers["/api/workspaces/w1/changes"] = () => new Promise((resolve) => setTimeout(() => resolve(json(500, { error: "git hiccup" })), 5));
    await show(fleet(fleetOf("working"), listed()), vi.fn(), {}, true, "/shipping");
    await waitFor(() => expect(within(lane("Not read from here")).getByRole("article", { name: "draft login" })).toBeDefined());
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(reads.filter((url) => url === "/api/workspaces/w1/changes").length).toBeLessThanOrEqual(2);
    expect(within(lane("Not read from here")).getByRole("article", { name: "draft login" })).toBeDefined();
  });

  it("moves a workspace whose changes could not be read to its stage once a later read answers, and counts its work", async () => {
    let asked = 0;
    const answer = () => (asked++ === 0 ? json(500, { error: "git hiccup" }) : json(200, { base: "main", commits: [commit("aaa1111", "Draft the login form")], files: [file("src/login.ts", 40, 2)] } satisfies Changes));
    answers["/api/workspaces/w1/changes"] = () => new Promise((resolve) => setTimeout(() => resolve(answer()), 5));
    const { update } = await show(fleet(fleetOf(), listed()), vi.fn(), {}, true, "/shipping");
    await waitFor(() => expect(within(lane("Not read from here")).getByRole("article", { name: "draft login" })).toBeDefined());
    update(fleet(fleetOf("working"), listed()));
    await waitFor(() => expect(within(lane("Only here")).getByRole("article", { name: "draft login" })).toBeDefined());
    expect(within(lane("Not read from here")).queryByRole("article", { name: "draft login" })).toBeNull();
    const sum = screen.getByText((_, el) => el?.tagName === "P" && /only here/.test(el.textContent ?? ""));
    expect(sum.textContent).toContain("+66 −13");
    expect(sum.textContent).toContain("4 commits");
  });

  it("keeps a workspace whose branch could not be read in its lane, and does not read its branch again and again", async () => {
    answers["/api/workspaces/w1/pr"] = () => new Promise((resolve) => setTimeout(() => resolve(json(500, { error: "gh hiccup" })), 5));
    await show(fleet(fleetOf(), listed()), vi.fn(), {}, true, "/shipping");
    await waitFor(() => expect(within(lane("Only here")).getByRole("article", { name: "draft login" })).toBeDefined());
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(reads.filter((url) => url === "/api/workspaces/w1/pr").length).toBeLessThanOrEqual(2);
    expect(within(lane("Only here")).getByRole("article", { name: "draft login" })).toBeDefined();
  });

  it("puts the cards in lanes by how far their work has gone, counts each, and sums the fleet's work", async () => {
    await show(fleet(fleetOf(), listed()), vi.fn(), {}, true, "/shipping");
    await waitFor(() => expect(within(lane("Merged")).getByRole("article", { name: "rename api" })).toBeDefined());
    expect(within(lane("Only here")).getByRole("article", { name: "draft login" })).toBeDefined();
    expect(within(lane("Pushed")).getByRole("article", { name: "push docs" })).toBeDefined();
    expect(within(lane("In review")).getByRole("article", { name: "fix footer" })).toBeDefined();
    expect(within(lane("No changes yet")).getByRole("article", { name: "say hi" })).toBeDefined();
    expect(within(lane("Not read from here")).getByRole("article", { name: "far off" })).toBeDefined();
    expect(reads).toContain("/api/workspaces/w6/pr");
    expect(changesOf("w6")).toBe(0);
    expect(screen.queryByRole("region", { name: "Quiet" })).toBeNull();
    const sum = screen.getByText((_, el) => el?.tagName === "P" && /only here/.test(el.textContent ?? ""));
    expect(sum.textContent).toContain("1 only here›1 pushed›1 in review›1 merged");
    expect(sum.textContent).toContain("+69 −13");
    expect(sum.textContent).toContain("4 commits");
    expect(within(card("fix footer")).getByText("Checks failing")).toBeDefined();
  });

  it("offers an idle session the step that takes its work further, under it on its card, and types it into its terminal", async () => {
    const { client } = await show(fleet(fleetOf(), listed()), vi.fn(), {}, true);
    const draft = card("draft login");
    const step = await within(draft).findByRole("button", { name: "Commit 1 file" });
    expect(within(draft).getByRole("group", { name: "Next for opus" })).toBeDefined();
    fireEvent.click(step);
    const socket = FakeSocket.all.at(-1)!;
    expect(socket.url).toContain("/api/terminals/t1");
    act(() => socket.open());
    expect(new TextDecoder().decode(socket.sent[0] as Uint8Array)).toContain("Commit the uncommitted changes");
    expect(await within(card("fix footer")).findByRole("button", { name: "Fix failing checks" })).toBeDefined();
    expect(changed(client, "w3")?.data).toBeDefined();
    expect(changesOf("w2")).toBe(0);
    expect(within(card("push docs")).queryByRole("group", { name: /Next for/ })).toBeNull();
    expect(within(card("far off")).queryByRole("group", { name: /Next for/ })).toBeNull();
  });

  it("offers Archive on the card of a workspace on another machine, and opens its dialog without reading its changes", async () => {
    answers["/api/workspaces/w6/changes"] = () => json(404, { error: "workspace w6 is not a live workspace of this machine" });
    await show(fleet(fleetOf(), listed()), vi.fn(), {}, true);
    const far = card("far off");
    const button = await within(far).findByRole("button", { name: "Archive far off" });
    await waitFor(() => expect(changesOf("w1")).toBeGreaterThan(0));
    fireEvent.click(button);
    const dialog = await screen.findByRole("dialog", { name: "Archive far off?" });
    expect(within(dialog).getByRole("region", { name: "Kept on far-off" }).textContent).toContain("laptop lists any work that would be lost");
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(besidesPr("w6")).toBe(0);
  });

  it("says on the card of a workspace on another machine that it is archiving while its archive runs", async () => {
    answers["/api/workspaces/w6/archive"] = () => new Promise<Response>(() => {});
    const { client } = await show(fleet(fleetOf(), listed()), vi.fn(), {}, true);
    await waitFor(() => expect(changesOf("w1")).toBeGreaterThan(0));
    expect(within(card("far off")).queryByText(/archiving/i)).toBeNull();

    void client.getMutationCache().build(client, archiveOf("w6")).execute(false);
    await waitFor(() => expect(within(card("far off")).getByText("Archiving…")).toBeDefined());
    expect(besidesPr("w6")).toBe(1);
  });

  it("moves a card to its new lane when one of its terminals changes state, and lights it up once there", async () => {
    const { update } = await show(fleet(fleetOf("working"), listed()), vi.fn(), {}, true, "/shipping");
    await waitFor(() => expect(within(lane("Only here")).getByRole("article", { name: "draft login" })).toBeDefined());
    answers["/api/workspaces/w1/changes"] = () => json(200, { base: "main", commits: [commit("aaa1111", "Draft the login form")], files: [file("src/login.ts", 40, 2)] } satisfies Changes);
    answers["/api/workspaces/w1/pr"] = () => json(200, shipping({ pushed: true }));
    update(fleet(fleetOf("idle"), listed()));
    await waitFor(() => expect(within(lane("Pushed")).getByRole("article", { name: "draft login" })).toBeDefined());
    expect(within(lane("Pushed")).getByRole("article", { name: "draft login" }).dataset.arrived).toBe("true");
    expect(within(lane("Pushed")).getByRole("article", { name: "push docs" }).dataset.arrived).toBeUndefined();
    expect(reads.filter((u) => u === "/api/workspaces/w3/pr").length).toBe(1);
  });
});

describe("The home's head", () => {
  it("stays the same over the lanes, the shipping grouping and the timeline, and keeps a task being typed while the lens changes", async () => {
    const { router } = await show(fleet(records(), settings()));
    const task = () => screen.getByRole("textbox", { name: "New task" }) as HTMLTextAreaElement;
    fireEvent.change(task(), { target: { value: "make the footer say the version" } });
    const element = task();

    for (const [name, path] of [["Shipping", "/shipping"], ["Timeline", "/timeline"], ["Lanes", "/"]] as const) {
      fireEvent.click(within(screen.getByRole("navigation", { name: "View" })).getByRole("link", { name }));
      await waitFor(() => expect(router.state.location.pathname).toBe(path));
      expect(task()).toBe(element);
      expect(task().value).toBe("make the footer say the version");
      expect(screen.getByRole("button", { name: "Jump to a session or shell" })).toBeDefined();
      expect(screen.getByText("1 needs you · 1 working · 1 quiet")).toBeDefined();
      expect(screen.getByText("3 sessions · 1 shell · 3 workspaces · 1 machine")).toBeDefined();
    }
  });

  it("says when a machine is offline in the counts", async () => {
    const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    await show(fleet([...records(), sample(OTHER, 1), workspace(OTHER, "w9", "far off"), terminal(OTHER, "t9", "w9", "unreachable")], two, {}, [ME]));
    expect(screen.getByText(/2 machines · 1 offline$/)).toBeDefined();
  });
});

describe("On a phone", () => {
  it("says at the top what needs you, what works and what rests", async () => {
    await show(fleet(records(), settings()));
    expect(screen.getByText("1 needs you · 1 working · 1 quiet")).toBeDefined();
  });

  it("counts at the top the terminals that need you, as the Needs you section does, not the cards", async () => {
    const twice: AnyRecord[] = [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you"), terminal(ME, "t2", "w1"), session(ME, "s2", "w1", "t2", "waiting_for_you")];
    await show(fleet(twice, settings()));
    expect(screen.getByText("2 need you")).toBeDefined();
    const needs = screen.getByRole("region", { name: "Needs you" });
    expect(within(needs).getAllByText(/^\d+$/)[0].textContent).toBe("2");
  });

  it("keeps the lens links, which the phone bar does not carry, and hides only the counts beside them", async () => {
    await show(fleet(records(), settings()));
    const lens = screen.getByRole("navigation", { name: "View" });
    for (let element: HTMLElement | null = lens; element && element !== document.body; element = element.parentElement) {
      expect(element.className.split(" "), element.outerHTML.slice(0, 80)).not.toContain("hidden");
    }
    const counts = lens.parentElement!.querySelector("p")!;
    expect(counts.className.split(" ")).toEqual(expect.arrayContaining(["hidden", "md:block"]));
  });
});

describe("The task bar", () => {
  const bar = () => screen.getByRole("textbox", { name: "New task" });
  const start = () => screen.getByRole("button", { name: /^Start/ }) as HTMLButtonElement;
  function creating() {
    const posts: { url: string; body: unknown }[] = [];
    answers["/api/workspaces"] = () => json(201, { id: "w9" });
    answers["/api/workspaces/w9/sessions"] = () => json(201, { id: "s9" });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        if (init.method === "POST" && init.body !== undefined) posts.push({ url, body: JSON.parse(String(init.body)) });
        else reads.push(url);
        return answers[url]();
      }),
    );
    return posts;
  }

  it("is one line with a way to jump until it is used, then shows where the task will run", async () => {
    const jump = vi.fn();
    await show(fleet(records(), settings()), vi.fn(), { onJump: jump });

    expect(bar().getAttribute("placeholder")).toBe("Give Claude a new task…");
    expect(screen.queryByRole("radio", { name: "demo" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Jump to a session or shell" }));
    expect(jump).toHaveBeenCalled();

    fireEvent.focus(bar());
    expect(screen.getByRole("radio", { name: "demo" })).toBeDefined();
    expect(start().disabled).toBe(true);
    fireEvent.blur(bar());
    expect(screen.queryByRole("radio", { name: "demo" })).toBeNull();

    fireEvent.change(bar(), { target: { value: "Add a footer" } });
    fireEvent.blur(bar());
    expect(screen.getByLabelText("Branch").textContent).toBe("add-a-footer");
  });

  it("makes a workspace for the task and starts Claude on it, then hands over the session", async () => {
    const posts = creating();
    const created = vi.fn();
    await show(fleet(records(), settings()), vi.fn(), { onCreated: created });

    fireEvent.focus(bar());
    fireEvent.change(bar(), { target: { value: "Add a footer.\nKeep it small." } });
    fireEvent.keyDown(bar(), { key: "Enter", metaKey: true });

    await waitFor(() => expect(created).toHaveBeenCalledWith("s9", null));
    expect(posts).toEqual([
      { url: "/api/workspaces", body: { project: "p1", base: "", name: "add a footer" } },
      { url: "/api/workspaces/w9/sessions", body: { model: "opus", prompt: "Add a footer.\nKeep it small." } },
    ]);
  });

  it("numbers a name the project already has a workspace for, and refuses a typed one", async () => {
    const posts = creating();
    await show(fleet(records(), settings()));

    fireEvent.focus(bar());
    fireEvent.change(bar(), { target: { value: "Fix login" } });
    expect(screen.getByLabelText("Branch").textContent).toBe("fix-login-2");

    fireEvent.change(screen.getByLabelText("Workspace name"), { target: { value: "Tidy README" } });
    expect(screen.getByText("demo already has a workspace on tidy-readme. Pick another name.")).toBeDefined();
    expect(start().disabled).toBe(true);
    fireEvent.keyDown(bar(), { key: "Enter", metaKey: true });
    await act(async () => {});
    expect(posts).toEqual([]);
  });
});

describe("Board and the factory", () => {
  const factoryRecords = (second: SessionState = "finished"): AnyRecord[] => [
    sample(ME, 1),
    workspace(ME, "w1", "fac 162"),
    terminal(ME, "t1", "w1"),
    session(ME, "s1", "w1", "t1", "stuck"),
    workspace(ME, "w2", "fac 170"),
    terminal(ME, "t2", "w2"),
    session(ME, "s2", "w2", "t2", second),
    onCommit(ME, "w3", "far away"),
  ];
  beforeEach(() => {
    answers["/api/workspaces/w1/changes"] = () => json(200, { base: "main", commits: [], files: [] } satisfies Changes);
  });

  it("marks a factory run's card and links it to its issue", async () => {
    await show(withFactory(fleet(factoryRecords(), settings()), factoryStatuses()));
    const mark = within(card("fac 162")).getByRole("link", { name: "factory #162" });
    expect(mark.getAttribute("href")).toBe("https://github.com/original-solutions/foundry/issues/162");
    expect(within(card("far away")).queryByRole("link", { name: /^factory/ })).toBeNull();
  });

  it("marks a run whose id names no issue as plain text, with no link", async () => {
    await show(withFactory(fleet(factoryRecords(), settings()), factoryStatus("p1", { "not-a-run": ["w1"] })));
    const run = card("fac 162");
    expect(within(run).getByText("factory").tagName).toBe("SPAN");
    expect(within(run).queryByRole("link", { name: /^factory/ })).toBeNull();
  });

  it("keeps a factory session P1 marks stuck under its run's step, quiet 10+ min, and leaves a held-up run with nothing to answer off the lanes", async () => {
    await show(withFactory(fleet(factoryRecords(), settings()), factoryStatuses()));
    const working = screen.getByRole("region", { name: "Building" });
    expect(within(within(working).getByRole("article", { name: "fac 162" })).getByText("Quiet 10+ min")).toBeDefined();
    expect(screen.queryByRole("article", { name: "fac 170" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Needs you" })).toBeNull();
  });

  it("still shows a held-up run with nothing to answer on the Shipping lens", async () => {
    await show(withFactory(fleet(factoryRecords(), settings()), factoryStatuses()), vi.fn(), {}, true, "/shipping");
    expect(await screen.findByRole("article", { name: "fac 170" })).toBeDefined();
    expect(screen.getByRole("article", { name: "fac 162" })).toBeDefined();
  });

  describe("a gate workspace's terminal", () => {
    it("is named gate on the gate workspace's card in the Gate lane, and no row there is named shell", async () => {
      const gateRecords = [sample(ME, 1), workspace(ME, "w9", "fac/22-1-g1"), terminal(ME, "t9", "w9")];
      await show(withFactory(fleet(gateRecords, settings()), factoryStatus("p1", { "original-solutions__foundry__22__1": ["w1"] })));
      const gate = within(screen.getByRole("region", { name: "Gate" })).getByRole("article", { name: "fac/22-1-g1" });
      expect(within(gate).getByRole("link", { name: /^gate/ }).getAttribute("href")).toBe("/terminals/t9");
      expect(within(gate).queryByRole("link", { name: /^shell/ })).toBeNull();
    });
  });

  describe("a held-up run's stage", () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const stuck = () => factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }, { "original-solutions__foundry__170__1": { kind: "stuck", workspaces: ["w2"], reason } });
    it("says what the run is stuck on where its card names its failed session's state, with the whole reason on hover", async () => {
      await show(withFactory(fleet(factoryRecords("failed"), settings()), stuck()));
      const label = within(card("fac 170")).getByText("Stuck · gate red: make check…");
      expect(label.getAttribute("title")).toBe(`Failed — Stuck · ${reason}`);
      expect(within(card("fac 170")).queryByText("Ended")).toBeNull();
    });

    it("says it on the line's lead terminal and its glyph in the list too", async () => {
      localStorage.setItem("foundry.layout", "list");
      await show(withFactory(fleet(factoryRecords("failed"), settings()), stuck()));
      const label = within(card("fac 170")).getByText("Stuck · gate red: make check…");
      expect(label.getAttribute("title")).toBe(`Failed — Stuck · ${reason}`);
      expect(within(card("fac 170")).getByRole("link", { name: `opus Failed — Stuck · ${reason}` })).toBeDefined();
    });
  });

  it("puts a needs-info run's card under needs you when its terminal waits, and counts terminals, not cards", async () => {
    const records = [...factoryRecords("waiting_for_you"), terminal(ME, "t9", "w2"), session(ME, "s9", "w2", "t9", "waiting_for_you")];
    await show(withFactory(fleet(records, settings()), factoryStatuses("needs_info")));
    const needs = screen.getByRole("region", { name: "Needs you" });
    expect(within(needs).getByRole("article", { name: "fac 170" })).toBeDefined();
    expect(within(needs).getByText("2")).toBeDefined();
    expect(within(screen.getByRole("region", { name: "Building" })).getByText("1")).toBeDefined();
  });

  it("heads a factory run's card with its project, issue, pull request and machine, and never its workspace's name", async () => {
    const statuses = factoryStatuses();
    statuses.p1.runs[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    await show(withFactory(fleet(factoryRecords(), settings()), statuses));
    const run = card("fac 162");
    const head = within(run).getByRole("heading");
    expect(head.textContent).toContain("demo");
    expect(run.textContent).not.toContain("fac 162");
    expect(run.textContent).not.toContain("fac-162");
    expect(within(run).getByRole("link", { name: "factory #162" }).textContent).toBe("#162");
    expect(within(run).getByRole("link", { name: "PR #12" })).toBeDefined();
    expect(within(run).getByText("studio")).toBeDefined();
    expect(within(run).queryByText("Building")).toBeNull();
  });

  it("links a held-up run's card to the pull request it reported", async () => {
    const statuses = factoryStatuses();
    statuses.p1.held_up[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    await show(withFactory(fleet(factoryRecords("waiting_for_you"), settings()), statuses));
    const run = within(screen.getByRole("region", { name: "Needs you" })).getByRole("article", { name: "fac 170" });
    expect(within(run).getByRole("link", { name: "PR #12" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
  });

  it("links a factory run's card to the pull request its run names, beside its issue", async () => {
    const statuses = factoryStatuses();
    statuses.p1.runs[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    await show(withFactory(fleet(factoryRecords(), settings()), statuses));
    const run = card("fac 162");
    expect(within(run).getByRole("link", { name: "factory #162" })).toBeDefined();
    expect(within(run).getByRole("link", { name: "PR #12" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
  });

  it("keeps a run whose pull request is open in Waiting for merge by its issue, once its build workspace has left the board", async () => {
    const statuses = factoryStatus("p1", { "original-solutions__foundry__175__1": ["archived"] });
    statuses.p1.runs[0].step = "pr-open";
    statuses.p1.runs[0].title = "feat: the clock";
    statuses.p1.runs[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    await show(fleet(factoryRecords(), settings()), vi.fn(), { factory: statuses });
    const prs = screen.getByRole("region", { name: "Waiting for merge" });
    const run = within(prs).getByRole("article", { name: "feat: the clock" });
    expect(within(run).getByRole("link", { name: "factory #175" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/issues/175");
    expect(within(run).getByText("demo")).toBeDefined();
    expect(within(run).getByRole("link", { name: "feat: the clock" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
    expect(within(run).getByRole("link", { name: "PR #12" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
  });

  it("offers to merge a run waiting for merge on GitHub, and says what ends the run", async () => {
    const statuses = factoryStatus("p1", { "original-solutions__foundry__175__1": ["archived"] });
    statuses.p1.runs[0].step = "pr-open";
    statuses.p1.runs[0].title = "feat: the clock";
    statuses.p1.runs[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    await show(fleet(factoryRecords(), settings()), vi.fn(), { factory: statuses });
    const run = within(screen.getByRole("region", { name: "Waiting for merge" })).getByRole("article", { name: "feat: the clock" });
    const merge = within(run).getByRole("link", { name: "Merge on GitHub" });
    expect(merge.getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
    expect(merge.getAttribute("title")).toBe("Open PR #12 on GitHub to review and merge it");
    expectButtonShape(merge);
    expect(screen.getByTitle("The factory's work is done. Merging or closing the pull request ends the run")).toBeDefined();
  });

  const readyForReview = () => {
    const statuses = factoryStatus("p1", { "original-solutions__foundry__175__1": ["archived"], "original-solutions__foundry__162__1": ["w1"] });
    for (const run of statuses.p1.runs) run.step = "pr-open";
    statuses.p1.runs[0].title = "feat: the clock";
    statuses.p1.runs[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    return statuses;
  };

  it("marks a run waiting for merge as every factory card is, and counts it with the lane's cards and in the glance", async () => {
    const statuses = readyForReview();
    await show(withFactory(fleet(factoryRecords(), settings()), statuses), vi.fn(), { factory: statuses });
    const prs = screen.getByRole("region", { name: "Waiting for merge" });
    expect(within(prs).getByRole("article", { name: "fac 162" })).toBeDefined();
    const run = within(prs).getByRole("article", { name: "feat: the clock" });
    expect(within(prs).getByText("2")).toBeDefined();
    expect(screen.getByText(/· 2 waiting for merge/)).toBeDefined();
    expect(within(run).getByRole("link", { name: "factory #175" }).getAttribute("title")).toBe("Factory run, Waiting for merge: open its issue");
    const project = within(run).getByText("demo");
    expect(project.parentElement?.contains(within(run).getByRole("link", { name: "PR #12" }))).toBe(false);
    expect(within(run).getByRole("link", { name: "PR #12" }).getAttribute("title")).toBe("Open its pull request");
  });

  it("draws a run waiting for merge as a line in the list, its title and its number opening its pull request", async () => {
    localStorage.setItem("foundry.layout", "list");
    const statuses = readyForReview();
    await show(withFactory(fleet(factoryRecords(), settings()), statuses), vi.fn(), { factory: statuses });
    const run = within(screen.getByRole("region", { name: "Waiting for merge" })).getByRole("article", { name: "feat: the clock" });
    expect(within(run).getByRole("link", { name: "feat: the clock" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
    expect(within(run).getByRole("link", { name: "PR #12" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
    expect(within(run).getByRole("link", { name: "factory #175" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/issues/175");
  });

  it("shows a run waiting for merge only on the board of the machine it built on, on ?machine=", async () => {
    const statuses = readyForReview();
    const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    const machines = withFactory(fleet([...factoryRecords(), sample(OTHER, 1)], two), statuses);
    await show(machines, vi.fn(), { factory: statuses }, false, `/?machine=${OTHER}`);
    expect(screen.queryByRole("article", { name: "feat: the clock" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Waiting for merge" })).toBeNull();
    cleanup();
    await show(machines, vi.fn(), { factory: statuses }, false, `/?machine=${ME}`);
    expect(within(screen.getByRole("region", { name: "Waiting for merge" })).getByRole("article", { name: "feat: the clock" })).toBeDefined();
  });

  it("names a run waiting for merge from an older daemon by its issue, with no pull request to link", async () => {
    const statuses = factoryStatus("p1", { "original-solutions__foundry__175__1": ["archived"] });
    statuses.p1.runs[0].step = "pr-open";
    statuses.p1.runs[0].title = "";
    await show(fleet(factoryRecords(), settings()), vi.fn(), { factory: statuses });
    const run = within(screen.getByRole("region", { name: "Waiting for merge" })).getByRole("article", { name: "Issue 175" });
    expect(within(run).queryByRole("link", { name: "Issue 175" })).toBeNull();
    expect(within(run).queryByRole("link", { name: /^PR #/ })).toBeNull();
    expect(within(run).queryByText("Merge on GitHub")).toBeNull();
    expect(within(run).getByRole("link", { name: "factory #175" })).toBeDefined();
  });

  it("draws no card from a run's status on the board of the machine it built on while its build workspace is on another", async () => {
    const statuses = factoryStatus("p1", { "original-solutions__foundry__175__1": ["w9"] });
    statuses.p1.runs[0].step = "pr-open";
    statuses.p1.runs[0].title = "feat: the clock";
    const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    const machines = withFactory(fleet([...factoryRecords(), sample(OTHER, 1), workspace(OTHER, "w9", "fac 175"), terminal(OTHER, "t9", "w9")], two), statuses);
    await show(machines, vi.fn(), { factory: statuses }, false, `/?machine=${ME}`);
    expect(screen.queryByRole("article", { name: "feat: the clock" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Waiting for merge" })).toBeNull();
    cleanup();
    await show(machines, vi.fn(), { factory: statuses }, false, `/?machine=${OTHER}`);
    expect(within(screen.getByRole("region", { name: "Waiting for merge" })).getByRole("article", { name: "fac 175" })).toBeDefined();
    expect(screen.queryByRole("article", { name: "feat: the clock" })).toBeNull();
  });

  it("marks a factory run's line and shows a commit's line by its commit in the list too", async () => {
    localStorage.setItem("foundry.layout", "list");
    await show(withFactory(fleet(factoryRecords(), settings()), factoryStatuses()));
    expect(within(card("fac 162")).getByRole("link", { name: "factory #162" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/issues/162");
    expect(within(card("fac 162")).getByRole("heading").textContent).toBe("demo");
    expect(card("fac 162").textContent?.match(/demo/g)).toHaveLength(1);
    expect(within(card("far away")).queryByRole("link", { name: /^factory/ })).toBeNull();
    expect(within(card("far away")).getByText("demo · fedcba9")).toBeDefined();
  });

  it("shows a workspace with no branch by its commit", async () => {
    await show(fleet(factoryRecords(), settings()));
    expect(within(card("far away")).getByText("demo · fedcba9")).toBeDefined();
  });
});

describe("Needs you and the fleet alerts", () => {
  const diskLow = {
    id: "disk_low:" + ME,
    kind: "disk_low",
    machine: ME,
    machine_name: "this-mac",
    what: "this-mac has 2 GB of disk free",
    todo: "Free some disk",
    terminal: null,
    issue_url: null,
    pr_url: null,
  };
  const calm = (): AnyRecord[] => [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];

  it("puts the Fleet alerts group in the Needs you section, under the session cards, with its own count", async () => {
    attention = [diskLow, { ...diskLow, id: "gateway_unhealthy:" + ME, kind: "gateway_unhealthy", what: "The gateway cannot be checked" }];
    await show(fleet(records(), settings()));
    const needs = screen.getByRole("region", { name: "Needs you" });
    const group = await within(needs).findByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByText(diskLow.what)).toBeDefined();
    expect(within(group).getByText("2")).toBeDefined();
    const cardEl = within(needs).getByRole("article", { name: "tidy readme" });
    expect(cardEl.compareDocumentPosition(group) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("leaves the section's amber count at the terminals that need you, not adding the alerts", async () => {
    attention = [diskLow, { ...diskLow, id: "x", kind: "update_refused" }];
    await show(fleet(records(), settings()));
    const needs = screen.getByRole("region", { name: "Needs you" });
    await within(needs).findByRole("region", { name: "Fleet alerts" });
    const counts = within(needs).getAllByText(/^\d+$/).map((e) => e.textContent);
    expect(counts).toEqual(["1", "2"]);
  });

  it("shows the section with only fleet alerts, saying 0 of its own", async () => {
    attention = [diskLow];
    await show(fleet(calm(), settings()));
    const needs = await screen.findByRole("region", { name: "Needs you" });
    expect(within(needs).getByRole("region", { name: "Fleet alerts" })).toBeDefined();
    expect(within(needs).queryByRole("article")).toBeNull();
    expect(within(needs).getAllByText(/^\d+$/).map((e) => e.textContent)).toEqual(["0", "1"]);
  });

  it("shows the section with only fleet alerts as a list too, with no empty list of workspaces above the group", async () => {
    localStorage.setItem("foundry.layout", "list");
    attention = [diskLow];
    await show(fleet(calm(), settings()));
    const needs = await screen.findByRole("region", { name: "Needs you" });
    const group = await within(needs).findByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByText(diskLow.what)).toBeDefined();
    const lists = within(needs).getAllByRole("list");
    expect(lists.length).toBeGreaterThan(0);
    for (const list of lists) expect(group.contains(list)).toBe(true);
  });

  it("does not show the section when the only listed item is a run the Factory view holds", async () => {
    attention = [{ ...diskLow, id: "run_stuck:r1", kind: "run_stuck" }];
    await show(fleet(calm(), settings()));
    await waitFor(() => expect(attentionReads).toBeGreaterThan(0));
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.queryByRole("region", { name: "Needs you" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Fleet alerts" })).toBeNull();
  });

  it("shows the section with only sessions, and no Fleet alerts group", async () => {
    await show(fleet(records(), settings()));
    const needs = screen.getByRole("region", { name: "Needs you" });
    await waitFor(() => expect(attentionReads).toBeGreaterThan(0));
    expect(within(needs).queryByRole("region", { name: "Fleet alerts" })).toBeNull();
  });

  it("does not show the section with neither", async () => {
    await show(fleet(calm(), settings()));
    await waitFor(() => expect(attentionReads).toBeGreaterThan(0));
    expect(screen.queryByRole("region", { name: "Needs you" })).toBeNull();
    expect(screen.queryByRole("region", { name: "Fleet alerts" })).toBeNull();
  });

  it("shows the section, saying it could not check, when the first read of the alerts fails", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => (url === "/api/attention" ? json(500, { error: "the store cannot be read" }) : url === "/api/placements" ? json(200, { requests: [] }) : answers[url]())),
    );
    await show(fleet(calm(), settings()));
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(screen.getByRole("region", { name: "Needs you" })).getByRole("region", { name: "Fleet alerts" })).toBe(group);
    expect(group.textContent).toContain("Could not check what needs attention: the store cannot be read.");
  });

  it("shows the section on the Lanes lens only", async () => {
    attention = [diskLow];
    await show(fleet(calm(), settings()), vi.fn(), {}, false, "/shipping");
    await waitFor(() => expect(attentionReads).toBeGreaterThan(0));
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(screen.queryByRole("region", { name: "Fleet alerts" })).toBeNull();
  });
});

describe("The waiting list under the task box", () => {
  const held = { id: "r1", project: "p1", name: "docs", state: "waiting", waiting_since: Date.now(), reasons: ["laptop: offline"], error: null };

  for (const path of ["/", "/shipping", "/timeline"]) {
    it(`sits directly under the task box on ${path}, unfolded`, async () => {
      placements = [held];
      await show(fleet(records(), settings()), vi.fn(), {}, false, path);
      const list = await screen.findByRole("region", { name: "Waiting for a machine" });
      expect(within(list).getByText("laptop: offline")).toBeDefined();
      const box = screen.getByRole("textbox", { name: "New task" });
      expect(box.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(within(list).getByRole("button", { name: "Cancel docs" })).toBeDefined();
    });
  }
});

describe("Filtered to one machine", () => {
  const two = () => settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
  const both = () => [
    ...records(),
    sample(OTHER, 1),
    workspace(OTHER, "w9", "elsewhere"),
    terminal(OTHER, "t9", "w9"),
    session(OTHER, "s9", "w9", "t9", "idle"),
  ];
  const all = ["elsewhere", "far away", "fix login", "tidy readme"];
  const names = () => all.filter((name) => screen.queryByRole("article", { name }));
  beforeEach(() => {
    answers["/api/workspaces/w9/changes"] = () => json(200, { base: "main", commits: [], files: [] } satisfies Changes);
    answers["/api/workspaces/w9/pr"] = () => json(200, { branch: "b", pushed: false, unpushed: 0, pr: null, unreachable: false } satisfies Shipping);
  });

  it("shows every machine's workspaces without the param", async () => {
    await show(fleet(both(), two()));
    expect(names()).toEqual(all);
    expect(screen.queryByRole("button", { name: "Show every machine" })).toBeNull();
  });

  it("shows only that machine's cards on ?machine=, names it in a chip and counts only its workspaces", async () => {
    await show(fleet(both(), two()), vi.fn(), {}, false, `/?machine=${OTHER}`);
    expect(names()).toEqual(["elsewhere"]);
    const chip = screen.getByRole("button", { name: "Show every machine" }).parentElement!;
    expect(chip.textContent).toContain("laptop");
    expect(screen.getByText(/1 workspace · 1 machine/)).toBeDefined();
  });

  it("filters the shipping grouping too", async () => {
    await show(fleet(both(), two()), vi.fn(), {}, true, `/shipping?machine=${OTHER}`);
    expect(await screen.findByRole("article", { name: "elsewhere" })).toBeDefined();
    expect(names()).toEqual(["elsewhere"]);
    expect(screen.getByRole("button", { name: "Show every machine" })).toBeDefined();
  });

  it("reads the timeline of only that machine's sessions", async () => {
    const turn = (minutes: number) => ({ steps: [{ kind: "prompt", text: "go", at: Date.now() - minutes * 60_000 }, { kind: "done", text: "", at: Date.now() - (minutes - 1) * 60_000 }] });
    answers["/api/sessions/s1/trail"] = () => json(200, turn(10));
    answers["/api/sessions/s9/trail"] = () => json(200, turn(10));
    await show(fleet(both(), two()), vi.fn(), {}, false, `/timeline?machine=${ME}`);
    expect(await screen.findByRole("region", { name: "Timeline" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Show every machine" }).parentElement!.textContent).toContain("studio");
    expect(await screen.findByText(/2 more sessions took no turns/)).toBeDefined();
    expect(screen.queryByText("elsewhere")).toBeNull();
  });

  it("drops the param on the lens the chip is removed from", async () => {
    const { router } = await show(fleet(both(), two()), vi.fn(), {}, true, `/shipping?machine=${OTHER}`);
    fireEvent.click(screen.getByRole("button", { name: "Show every machine" }));
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(router.state.location.pathname).toBe("/shipping");
    expect(screen.queryByRole("button", { name: "Show every machine" })).toBeNull();
    expect(await screen.findByRole("article", { name: "fix login" })).toBeDefined();
    expect(names()).toEqual(all);
  });

  it("filters to a machine whose id is all digits", async () => {
    const digits = both().map((r) => (r.owner === OTHER ? { ...r, owner: "123" } : r)) as AnyRecord[];
    await show(fleet(digits, settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: "123", name: "laptop", address: "", key: "" }] })), vi.fn(), {}, false, "/?machine=123");
    expect(names()).toEqual(["elsewhere"]);
    expect(screen.getByRole("button", { name: "Show every machine" }).parentElement!.textContent).toContain("laptop");
  });

  it("still names the machine on a card of the filtered board", async () => {
    await show(fleet(both(), two()), vi.fn(), {}, false, `/?machine=${OTHER}`);
    expect(within(screen.getByRole("article", { name: "elsewhere" })).getByText("laptop")).toBeDefined();
  });

  it("shows every card again and drops the param when the chip is removed", async () => {
    const { router } = await show(fleet(both(), two()), vi.fn(), {}, false, `/?machine=${OTHER}`);
    fireEvent.click(screen.getByRole("button", { name: "Show every machine" }));
    await waitFor(() => expect(names()).toEqual(all));
    expect(router.state.location.search).toEqual({});
    expect(router.state.location.pathname).toBe("/");
    expect(screen.queryByRole("button", { name: "Show every machine" })).toBeNull();
  });

  it("shows every card and no chip for an unknown machine id", async () => {
    await show(fleet(both(), two()), vi.fn(), {}, false, "/?machine=nope");
    expect(names()).toEqual(all);
    expect(screen.queryByRole("button", { name: "Show every machine" })).toBeNull();
  });

  it("keeps the machine when the lens changes", async () => {
    const { router } = await show(fleet(both(), two()), vi.fn(), {}, false, `/?machine=${OTHER}`);
    const link = within(screen.getByRole("navigation", { name: "View" })).getByRole("link", { name: "Shipping" });
    expect(link.getAttribute("href")).toBe(`/shipping?machine=${OTHER}`);
    fireEvent.click(link);
    await waitFor(() => expect(router.state.location.pathname).toBe("/shipping"));
    expect(screen.getByRole("button", { name: "Show every machine" })).toBeDefined();
  });
});

describe("The Quiet lane's sweep", () => {
  const two = () => settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
  const swept = (): AnyRecord[] => [
    ...records(),
    terminal(ME, "t5", "w1", "exited", { exit_code: 0 }),
    terminal(ME, "t6", "w1", "exited", { exit_code: 0 }),
    workspace(ME, "w7", "empty here"),
    sample(OTHER, 1),
    workspace(OTHER, "w8", "far off"),
    terminal(OTHER, "t9", "w8", "exited", { exit_code: 0 }),
    workspace(OTHER, "w9", "far empty"),
  ];
  const quiet = () => within(screen.getByRole("region", { name: "Quiet" }));
  const closed = () => reads.filter((u) => u.endsWith("/close")).sort();
  const archived = () => reads.filter((u) => u.endsWith("/archive")).sort();

  beforeEach(() => {
    for (const id of ["t5", "t6", "t9"]) answers[`/api/terminals/${id}/close`] = () => new Response(null, { status: 204 });
    for (const id of ["w7", "w9"]) answers[`/api/workspaces/${id}/archive`] = () => new Response(null, { status: 204 });
  });

  it("puts Clear N ended and Archive N empty in the Quiet lane's header, counted across every machine, before its cards", async () => {
    await show(fleet(swept(), two()), vi.fn(), {}, true);
    const heading = quiet().getByRole("heading", { name: "Quiet" });
    const head = heading.closest("section > div")!;
    const cards = quiet().getAllByRole("article");
    expect(cards.length).toBeGreaterThan(0);
    for (const name of ["Clear 3 ended", "Archive 2 empty"]) {
      const button = quiet().getByRole("button", { name });
      expect(head.contains(button)).toBe(true);
      expect(button.compareDocumentPosition(cards[0]!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }
  });

  it("clears every ended terminal of every machine in one click, asking nothing", async () => {
    await show(fleet(swept(), two()), vi.fn(), {}, true);
    fireEvent.click(quiet().getByRole("button", { name: "Clear 3 ended" }));
    await waitFor(() => expect(closed()).toEqual(["/api/terminals/t5/close", "/api/terminals/t6/close", "/api/terminals/t9/close"]));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("archives every empty workspace of every machine in one click, asking nothing, and says it is archiving", async () => {
    answers["/api/workspaces/w7/archive"] = () => new Promise<Response>(() => {});
    answers["/api/workspaces/w9/archive"] = () => new Promise<Response>(() => {});
    await show(fleet(swept(), two()), vi.fn(), {}, true);
    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));
    const busy = await quiet().findByRole("button", { name: "Archiving 2…" });
    expect(busy.hasAttribute("disabled")).toBe(true);
    expect(archived()).toEqual(["/api/workspaces/w7/archive", "/api/workspaces/w9/archive"]);
    expect(archiveBodies.map((a) => a.body)).toEqual([{ force: false }, { force: false }]);
    await waitFor(() => expect(within(card("empty here")).getByText("Archiving…")).toBeDefined());
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("says how many it kept and could not archive, and why", async () => {
    answers["/api/workspaces/w7/archive"] = () => json(409, { uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false });
    answers["/api/workspaces/w9/archive"] = () => json(500, { error: "disk full" });
    await show(fleet(swept(), two()), vi.fn(), {}, true);
    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));
    expect((await quiet().findByRole("status")).textContent).toBe(
      "1 kept: it has work archiving would lose. Archive it from its card. Could not archive 1 of the 2 empty workspaces: disk full.",
    );
  });

  it("keeps a sweep under way, and what it said, across leaving the lanes or the board and coming back", async () => {
    const answer: Record<string, (r: Response) => void> = {};
    answers["/api/workspaces/w7/archive"] = () => new Promise<Response>((done) => (answer.w7 = done));
    answers["/api/workspaces/w9/archive"] = () => new Promise<Response>((done) => (answer.w9 = done));
    const first = await show(fleet(swept(), two()), vi.fn(), {}, true);
    fireEvent.click(quiet().getByRole("button", { name: "Archive 2 empty" }));
    await quiet().findByRole("button", { name: "Archiving 2…" });
    await act(() => first.router.navigate({ to: "/shipping" }));
    expect(screen.queryByRole("region", { name: "Quiet" })).toBeNull();
    await act(() => first.router.navigate({ to: "/" }));
    expect(quiet().getByRole("button", { name: "Archiving 2…" }).hasAttribute("disabled")).toBe(true);
    first.unmount();
    const { unmount, client } = await show(fleet(swept(), two()), vi.fn(), {}, true, "/", first.client);
    const busy = quiet().getByRole("button", { name: "Archiving 2…" });
    expect(busy.hasAttribute("disabled")).toBe(true);
    fireEvent.click(busy);
    expect(archived()).toEqual(["/api/workspaces/w7/archive", "/api/workspaces/w9/archive"]);
    unmount();
    await act(async () => {
      answer.w7!(json(409, { uncommitted: ["a.txt"], unpushed: [], submodules: [], detached: false }));
      answer.w9!(json(500, { error: "disk full" }));
    });
    await show(fleet(swept(), two()), vi.fn(), {}, true, "/", client);
    expect((await quiet().findByRole("status")).textContent).toBe(
      "1 kept: it has work archiving would lose. Archive it from its card. Could not archive 1 of the 2 empty workspaces: disk full.",
    );
  });

  it("leaves a workspace already being archived out of Archive N empty", async () => {
    answers["/api/workspaces/w7/archive"] = () => new Promise<Response>(() => {});
    const { client } = await show(fleet(swept(), two()), vi.fn(), {}, true);
    act(() => void client.getMutationCache().build(client, archiveOf("w7")).execute(false));
    fireEvent.click(await quiet().findByRole("button", { name: "Archive 1 empty" }));
    await waitFor(() => expect(archived()).toEqual(["/api/workspaces/w7/archive", "/api/workspaces/w9/archive"]));
    expect(archiveBodies.filter((a) => a.url.endsWith("/w7/archive"))).toHaveLength(1);
  });

  it("waits while the fleet shown is stale, both buttons disabled", async () => {
    await show(fleet(swept(), two()), vi.fn(), { stale: true }, true);
    expect(quiet().getByRole("button", { name: "Clear 3 ended" }).hasAttribute("disabled")).toBe(true);
    expect(quiet().getByRole("button", { name: "Archive 2 empty" }).hasAttribute("disabled")).toBe(true);
  });

  it("leaves a workspace of a live factory run out of Archive N empty, and counts a held-up run's", async () => {
    const run = withFactory(fleet(swept(), two()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w7"] }));
    await show(run, vi.fn(), {}, true);
    expect(quiet().getByRole("button", { name: "Archive 1 empty" })).toBeDefined();
  });

  it("shows the Quiet lane, with no cards, while only a sweep has something to do", async () => {
    const working = [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working"), terminal(ME, "t5", "w1", "exited", { exit_code: 0 })];
    await show(fleet(working, settings()), vi.fn(), {}, true);
    expect(screen.queryByRole("article", { name: "fix login" })).not.toBeNull();
    expect(within(quiet().getByRole("heading", { name: "Quiet" }).closest("section")!).queryAllByRole("article")).toEqual([]);
    expect(quiet().getByRole("button", { name: "Clear 1 ended" })).toBeDefined();
  });

  it("shows no sweep, and no Quiet lane it has no cards for, when there is nothing to clear or archive", async () => {
    await show(fleet([sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")], settings()), vi.fn(), {}, true);
    expect(screen.queryByRole("region", { name: "Quiet" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^(Clear \d+ ended|Archive \d+ empty)$/ })).toBeNull();
  });

  it("narrows its counts to the machine the board is filtered to", async () => {
    await show(fleet(swept(), two()), vi.fn(), {}, true, `/?machine=${OTHER}`);
    expect(quiet().getByRole("button", { name: "Clear 1 ended" })).toBeDefined();
    expect(quiet().getByRole("button", { name: "Archive 1 empty" })).toBeDefined();
  });

  it.each([
    ["/shipping", "article"],
    ["/timeline", "region"],
  ] as const)("is on the lanes only, not on %s", async (path, role) => {
    await show(fleet(swept(), two()), vi.fn(), {}, true, path);
    await screen.findAllByRole(role);
    expect(screen.queryByRole("button", { name: /^(Clear \d+ ended|Archive \d+ empty)$/ })).toBeNull();
  });
});

describe("A card's pull request", () => {
  const two = () => settings({ machines: [{ id: ME, name: "studio", address: "127.0.0.1", key: "" }, { id: OTHER, name: "laptop", address: "127.0.0.2", key: "" }] });
  const peer = (state: SessionState = "idle"): AnyRecord[] => [...records(state), sample(OTHER, 1), workspace(OTHER, "w8", "on the laptop"), terminal(OTHER, "t8", "w8"), session(OTHER, "s8", "w8", "t8", state)];
  const shipping = (pr: Shipping["pr"] = null): Shipping => ({ branch: "on-the-laptop", pushed: true, unpushed: 0, pr, unreachable: false });
  const pr = (number: number, state: "open" | "merged" | "closed", draft = false) => ({ number, title: `PR ${number}`, url: `https://github.com/o/r/pull/${number}`, state, draft, checks: "none" as const, review: "none" as const });
  const prOf = (workspace: string) => reads.filter((u) => u === `/api/workspaces/${workspace}/pr`).length;

  beforeEach(() => {
    answers["/api/workspaces/w8/pr"] = () => json(200, shipping(pr(7, "open")));
  });

  it("links another machine's workspace's open pull request beside its title, read through the machine that owns it", async () => {
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    const there = card("on the laptop");
    const link = await within(there).findByRole("link", { name: "PR #7" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/7");
    expect(within(there).getByRole("heading").parentElement?.contains(link)).toBe(true);
    expect(prOf("w8")).toBe(1);
  });

  it("reads a pull request again when a terminal's change moves its card to another lane", async () => {
    const { update } = await show(fleet(peer("working"), two()), vi.fn(), {}, true);
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #7" })).toBeDefined();
    const working = () => {
      const lane = screen.queryByRole("region", { name: /^Working/ });
      return lane && within(lane).queryByRole("article", { name: "on the laptop" });
    };
    expect(working()).not.toBeNull();
    answers["/api/workspaces/w8/pr"] = () => json(200, shipping(pr(9, "open")));
    update(fleet(peer("idle"), two()));
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #9" })).toBeDefined();
    expect(working()).toBeNull();
    expect(prOf("w8")).toBe(2);
  });

  it("opens no menu for a touch hold whose card moves to another lane before the hold ends", async () => {
    const { update } = await show(fleet(peer("working"), two()), vi.fn(), {}, true);
    vi.useFakeTimers({ shouldAdvanceTime: true });
    fireEvent.pointerDown(within(card("on the laptop")).getByText("on the laptop"), { pointerType: "touch", clientX: 10, clientY: 10 });
    update(fleet(peer("idle"), two()));
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(card("on the laptop")).toBeDefined();
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("links a draft pull request too", async () => {
    answers["/api/workspaces/w8/pr"] = () => json(200, shipping(pr(8, "open", true)));
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    expect((await within(card("on the laptop")).findByRole("link", { name: "PR #8" })).getAttribute("href")).toBe("https://github.com/o/r/pull/8");
  });

  it.each([
    ["no pull request", shipping()],
    ["a merged pull request", shipping(pr(7, "merged"))],
    ["a closed pull request", shipping(pr(7, "closed"))],
  ])("shows no link in the head of a card whose workspace has %s", async (_, answer) => {
    answers["/api/workspaces/w8/pr"] = () => json(200, answer);
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(within(card("on the laptop")).queryByRole("link", { name: /^PR #/ })).toBeNull();
  });

  describe("on a factory run's card", () => {
    const run = (prUrl?: string) => {
      const statuses = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w8"] });
      if (prUrl) statuses.p1.runs[0].pr_url = prUrl;
      return withFactory(fleet([...records(), sample(OTHER, 1), workspace(OTHER, "w8", "fac 162"), terminal(OTHER, "t8", "w8"), session(OTHER, "s8", "w8", "t8", "working")], two()), statuses);
    };

    it("links the pull request its workspace's read finds beside its issue, when its status names none", async () => {
      await show(run(), vi.fn(), {}, true);
      const head = within(card("fac 162")).getByRole("link", { name: "factory #162" }).parentElement!;
      expect((await within(head).findByRole("link", { name: "PR #7" })).getAttribute("href")).toBe("https://github.com/o/r/pull/7");
    });

    it("links the pull request its status names and never reads its workspace's", async () => {
      await show(run("https://github.com/original-solutions/foundry/pull/12"), vi.fn(), {}, true);
      const fac = card("fac 162");
      expect(within(fac).getByRole("link", { name: "PR #12" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
      await waitFor(() => expect(prOf("w1")).toBe(1));
      await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
      expect(prOf("w8")).toBe(0);
      expect(within(fac).queryByRole("link", { name: "PR #7" })).toBeNull();
    });
  });

  it("heads this machine's factory card with the pull request its status names, not the one its footer read finds", async () => {
    answers["/api/workspaces/w1/changes"] = () => json(200, { base: "main", commits: [], files: [] } satisfies Changes);
    answers["/api/workspaces/w1/pr"] = () => json(200, { ...shipping(pr(7, "open")), branch: "fac-162" });
    const statuses = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] });
    statuses.p1.runs[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    await show(withFactory(fleet([sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")], two()), statuses), vi.fn(), {}, true);
    const fac = card("fac 162");
    expect(await within(fac).findByRole("link", { name: "PR #7" })).toBeDefined();
    const head = within(fac).getByRole("link", { name: "factory #162" }).parentElement!;
    expect(within(head).getByRole("link", { name: "PR #12" }).getAttribute("href")).toBe("https://github.com/original-solutions/foundry/pull/12");
    expect(within(head).queryByRole("link", { name: "PR #7" })).toBeNull();
  });

  it("reads again where this machine's factory card's branch stands when one of its terminals changes state, though its status names its pull request", async () => {
    answers["/api/workspaces/w1/changes"] = () => json(200, { base: "main", commits: [], files: [] } satisfies Changes);
    answers["/api/workspaces/w1/pr"] = () => json(200, { ...shipping(pr(12, "open")), branch: "fac-162" });
    const statuses = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] });
    statuses.p1.runs[0].pr_url = "https://github.com/original-solutions/foundry/pull/12";
    const mine = (state: SessionState) => withFactory(fleet([sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", state)], two()), statuses);
    const { update } = await show(mine("working"), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w1")).toBe(1));
    update(mine("failed"));
    await waitFor(() => expect(prOf("w1")).toBe(2));
  });

  it("reads this machine's card's branch once for each change of one of its terminals' states, though its card and its line both read it", async () => {
    const { update } = await show(fleet(records("waiting_for_you"), settings()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w1")).toBe(1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w1")).toBe(1);
    update(fleet(records("failed"), settings()));
    await waitFor(() => expect(prOf("w1")).toBe(2));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w1")).toBe(2);
    update(fleet(records("waiting_for_you"), settings()));
    await waitFor(() => expect(prOf("w1")).toBe(3));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w1")).toBe(3);
  });

  it("reads a card's pull request only once the card is on screen", async () => {
    startOnScreen = false;
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w8")).toBe(0);
    scroll("on the laptop", true);
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #7" })).toBeDefined();
    expect(prOf("w8")).toBe(1);
  });

  it("reads a card's pull request again when one of its terminals changes state", async () => {
    const { update } = await show(fleet(peer("waiting_for_you"), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    answers["/api/workspaces/w8/pr"] = () => json(200, shipping(pr(9, "open")));
    update(fleet(peer("failed"), two()));
    await waitFor(() => expect(prOf("w8")).toBe(2));
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #9" })).toBeDefined();
  });

  it("does not read again a card whose pull request read was answered 404, when one of its terminals changes state", async () => {
    answers["/api/workspaces/w8/pr"] = () => json(404, { error: "workspace w8 is not a live workspace of this machine" });
    const { update } = await show(fleet(peer("idle"), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    await waitFor(() => expect(changesOf("w1")).toBe(1));
    const login = changesOf("w1");
    update(fleet(shellClosed(peer("idle")), two()));
    await waitFor(() => expect(changesOf("w1")).toBe(login + 1));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w8")).toBe(1);
    expect(within(card("on the laptop")).queryByRole("link", { name: /^PR #/ })).toBeNull();
  });

  it("does not read again a card answered 404 when it scrolls off screen and back", async () => {
    answers["/api/workspaces/w8/pr"] = () => json(404, { error: "workspace w8 is not a live workspace of this machine" });
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    scroll("on the laptop", false);
    scroll("on the laptop", true);
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w8")).toBe(1);
  });

  it("does not read a card's pull request again when it scrolls off screen and back soon after, but does once the read is old", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    scroll("on the laptop", false);
    scroll("on the laptop", true);
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(prOf("w8")).toBe(1);
    scroll("on the laptop", false);
    await act(() => vi.advanceTimersByTimeAsync(SHIPPING_STALE + 1_000));
    expect(prOf("w8")).toBe(1);
    answers["/api/workspaces/w8/pr"] = () => json(200, shipping(pr(9, "open")));
    scroll("on the laptop", true);
    await waitFor(() => expect(prOf("w8")).toBe(2));
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #9" })).toBeDefined();
  });

  it("reads a card's pull request when it comes back on screen after one of its terminals changed state off screen", async () => {
    const { update } = await show(fleet(peer("waiting_for_you"), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    scroll("on the laptop", false);
    answers["/api/workspaces/w8/pr"] = () => json(200, shipping(pr(9, "open")));
    update(fleet(peer("failed"), two()));
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w8")).toBe(1);
    scroll("on the laptop", true);
    await waitFor(() => expect(prOf("w8")).toBe(2));
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #9" })).toBeDefined();
  });

  it("does not ask again a workspace answered 404 when its card comes back after a long while off the board", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    answers["/api/workspaces/w8/pr"] = () => json(404, { error: "workspace w8 is not a live workspace of this machine" });
    const client = new QueryClient();
    const first = await show(fleet(peer(), two()), vi.fn(), {}, true, "/", client);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    first.unmount();
    await act(() => vi.advanceTimersByTimeAsync(10 * 60_000));
    await show(fleet(peer(), two()), vi.fn(), {}, true, "/", client);
    await waitFor(() => expect(prOf("w1")).toBe(2));
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(prOf("w8")).toBe(1);
  });

  it("does not read a card's pull request again when the window comes back into focus", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    await act(() => vi.advanceTimersByTimeAsync(SHIPPING_STALE + 1_000));
    try {
      act(() => {
        focusManager.setFocused(false);
        focusManager.setFocused(true);
      });
      await act(() => vi.advanceTimersByTimeAsync(50));
      expect(prOf("w8")).toBe(1);
    } finally {
      focusManager.setFocused(undefined);
    }
  });

  it("does not read a card's pull request again when the browser comes back online", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    await waitFor(() => expect(prOf("w8")).toBe(1));
    await act(() => vi.advanceTimersByTimeAsync(SHIPPING_STALE + 1_000));
    try {
      act(() => {
        onlineManager.setOnline(false);
        onlineManager.setOnline(true);
      });
      await act(() => vi.advanceTimersByTimeAsync(50));
      expect(prOf("w8")).toBe(1);
    } finally {
      onlineManager.setOnline(true);
    }
  });

  it("reads no pull request of a workspace being archived, even once its card comes on screen", async () => {
    startOnScreen = false;
    answers["/api/workspaces/w8/archive"] = () => new Promise<Response>(() => {});
    const { client } = await show(fleet(peer(), two()), vi.fn(), {}, true);
    void client.getMutationCache().build(client, archiveOf("w8")).execute(false);
    scroll("on the laptop", true);
    await waitFor(() => expect(within(card("on the laptop")).getByText("Archiving…")).toBeDefined());
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w8")).toBe(0);
  });

  it("reads no pull request on a board served by a daemon until it knows its own machine", async () => {
    let known: (answer: Response) => void = () => {};
    answers["/api/machine"] = () => new Promise<Response>((resolve) => (known = resolve));
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
    expect(prOf("w8")).toBe(0);
    expect(prOf("w1")).toBe(0);
    await act(async () => known(json(200, { id: ME })));
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #7" })).toBeDefined();
    await waitFor(() => expect(prOf("w1")).toBe(1));
  });

  it("links this machine's workspace's open pull request in its card's head too", async () => {
    answers["/api/workspaces/w1/pr"] = () => json(200, { ...shipping(pr(5, "open")), branch: "fix-login" });
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    const login = card("fix login");
    const head = within(login).getByRole("heading").parentElement!;
    expect((await within(head).findByRole("link", { name: "PR #5" })).getAttribute("href")).toBe("https://github.com/o/r/pull/5");
  });

  it("links the pull request its workspace's read finds on a factory run's line of the list, beside its issue", async () => {
    localStorage.setItem("foundry.layout", "list");
    const statuses = factoryStatus("p1", { "original-solutions__foundry__162__1": ["w8"] });
    await show(withFactory(fleet([...records(), sample(OTHER, 1), workspace(OTHER, "w8", "fac 162"), terminal(OTHER, "t8", "w8"), session(OTHER, "s8", "w8", "t8", "working")], two()), statuses), vi.fn(), {}, true);
    const beside = within(card("fac 162")).getByRole("link", { name: "factory #162" }).parentElement!;
    expect((await within(beside).findByRole("link", { name: "PR #7" })).getAttribute("href")).toBe("https://github.com/o/r/pull/7");
  });

  it("reads a pull request again on a line of the list when one of its terminals changes state", async () => {
    localStorage.setItem("foundry.layout", "list");
    const { update } = await show(fleet(peer("waiting_for_you"), two()), vi.fn(), {}, true);
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #7" })).toBeDefined();
    answers["/api/workspaces/w8/pr"] = () => json(200, shipping(pr(9, "open")));
    update(fleet(peer("failed"), two()));
    expect(await within(card("on the laptop")).findByRole("link", { name: "PR #9" })).toBeDefined();
    expect(prOf("w8")).toBe(2);
  });

  it("links the open pull request on a line of the list, beside its title", async () => {
    localStorage.setItem("foundry.layout", "list");
    await show(fleet(peer(), two()), vi.fn(), {}, true);
    const there = card("on the laptop");
    const link = await within(there).findByRole("link", { name: "PR #7" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/7");
    expect(within(there).getByRole("heading").parentElement?.contains(link)).toBe(true);
  });
});

describe("A Vims run on the board", () => {
  const vimsRuns = (machine = ME) => {
    const statuses = factoryStatus("p1", {
      "original-solutions__foundry__161__1": ["v1"],
      "original-solutions__foundry__162__1": ["v2"],
      "original-solutions__foundry__163__1": ["v3"],
      "original-solutions__foundry__164__1": ["v4"],
    });
    const [claimed, building, gating, review] = statuses.p1.runs;
    claimed.step = "claimed";
    claimed.title = "feat: claimed";
    claimed.host = { kind: "vims", workspace: "fac-161", unreachable: false, power: "running" };
    building.title = "feat: building";
    building.gate_retries_used = 1;
    building.host = { kind: "vims", workspace: "fac-162", unreachable: false, power: "asleep", waits_on: "the quota" };
    gating.title = "feat: gating";
    gating.gating = true;
    gating.host = { kind: "vims", workspace: "fac-163", unreachable: false, power: "paused" };
    review.step = "pr-open";
    review.title = "feat: in review";
    review.host = { kind: "vims", workspace: "fac-164", unreachable: false };
    for (const run of statuses.p1.runs) run.machine = machine;
    return statuses;
  };
  const events = (run: string, list: unknown[]) => {
    answers[`/api/factory/runs/${run}`] = () => json(200, { run, events: list });
  };
  beforeEach(() => {
    events("original-solutions__foundry__162__1", [
      { run: "original-solutions__foundry__162__1", generation: 1, ts: "", ms: 0, event: "step_changed", data: { step: "gate-requested 1 1 abc def machine-1" } },
      { run: "original-solutions__foundry__162__1", generation: 1, ts: "", ms: 1, event: "gate_cleanup_failed", data: { dir: "fac/162-1-g1", error: "test login ... FAILED" } },
      { run: "original-solutions__foundry__162__1", generation: 1, ts: "", ms: 2, event: "step_changed", data: { step: "gate-ended 1 101" } },
      { run: "original-solutions__foundry__162__1", generation: 1, ts: "", ms: 3, event: "gate_sent_back", data: { attempt: 1, run_ordinal: 1 } },
    ]);
    events("original-solutions__foundry__163__1", [
      { run: "original-solutions__foundry__163__1", generation: 1, ts: "", ms: 0, event: "step_changed", data: { step: "gate-requested 1 1 abc def machine-1" } },
      { run: "original-solutions__foundry__163__1", generation: 1, ts: "", ms: 1, event: "gate_cleanup_failed", data: { dir: "fac/163-1-g1", error: "cargo fmt --check\nok" } },
    ]);
  });

  it("puts each in its step's lane with its workspace, power, wait and vims shell command, and asks nothing of the workspace", async () => {
    const statuses = vimsRuns();
    await show(withFactory(fleet([sample(ME, 1)], settings()), statuses), vi.fn(), { factory: statuses });
    const placed: [string, string, string, string][] = [
      ["Triage", "feat: claimed", "fac-161", "running"],
      ["Building", "feat: building", "fac-162", "asleep"],
      ["Gate", "feat: gating", "fac-163", "paused"],
      ["Waiting for merge", "feat: in review", "fac-164", "unknown"],
    ];
    for (const [lane, title, name, power] of placed) {
      const run = within(screen.getByRole("region", { name: lane })).getByRole("article", { name: title });
      expect(within(run).getByText(name)).toBeDefined();
      expect(within(run).getByText(power)).toBeDefined();
      expect(within(run).getByText(`vims shell ${name}`)).toBeDefined();
    }
    expect(within(card("feat: building")).getByText("Waits on the quota")).toBeDefined();
    expect((await within(card("feat: building")).findByRole("region", { name: "Gate output" })).textContent).toContain("test login ... FAILED");
    expect((await within(card("feat: gating")).findByRole("region", { name: "Gate output" })).textContent).toContain("cargo fmt --check");
    expect(within(screen.getByRole("region", { name: "Waiting for merge" })).getByText("1")).toBeDefined();
    expect(reads.filter((url) => url !== "/api/machine").sort()).toEqual(["/api/factory/runs/original-solutions__foundry__162__1", "/api/factory/runs/original-solutions__foundry__163__1"]);
  });

  it("counts Vims runs in the glance", async () => {
    const statuses = vimsRuns();
    await show(withFactory(fleet([sample(ME, 1)], settings()), statuses), vi.fn(), { factory: statuses });
    expect(screen.getByText("Nothing needs you · 3 working · 1 waiting for merge")).toBeDefined();
  });

  it("draws a Vims run as a line in the list", async () => {
    localStorage.setItem("foundry.layout", "list");
    const statuses = vimsRuns();
    await show(withFactory(fleet([sample(ME, 1)], settings()), statuses), vi.fn(), { factory: statuses });
    const run = within(screen.getByRole("region", { name: "Gate" })).getByRole("article", { name: "feat: gating" });
    expect(within(run).getByText("vims shell fac-163")).toBeDefined();
  });

  it("names the machine that runs a Vims run on its card when the board shows several machines", async () => {
    const statuses = vimsRuns(OTHER);
    const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    await show(withFactory(fleet([sample(ME, 1), sample(OTHER, 1)], two), statuses), vi.fn(), { factory: statuses });
    const run = within(screen.getByRole("region", { name: "Triage" })).getByRole("article", { name: "feat: claimed" });
    expect(run.textContent).toContain("laptop");
    expect(run.textContent).not.toContain("studio");
  });

  it("shows a Vims run only on the board of the machine that runs it, on ?machine=", async () => {
    const statuses = vimsRuns(OTHER);
    const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    const machines = withFactory(fleet([sample(ME, 1), sample(OTHER, 1)], two), statuses);
    await show(machines, vi.fn(), { factory: statuses }, false, `/?machine=${ME}`);
    expect(screen.queryByRole("article", { name: "feat: claimed" })).toBeNull();
    cleanup();
    await show(machines, vi.fn(), { factory: statuses }, false, `/?machine=${OTHER}`);
    expect(within(screen.getByRole("region", { name: "Triage" })).getByRole("article", { name: "feat: claimed" })).toBeDefined();
  });
});

describe("A manual Vims session on the board", () => {
  const relay = (overrides: Partial<HostSession> = {}): HostSession => ({
    session: "sv1",
    generation: 1,
    owner: ME,
    workspace: "wv1",
    project: "p1",
    task: { kind: "manual" },
    state: "working",
    offset: 0,
    prompts: 1,
    steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
    keyboard: { holder: "person" },
    power: "running",
    ...overrides,
  });
  const made = (overrides: Partial<ManualWorkspace> = {}): ManualWorkspace => ({
    workspace: "wv1",
    owner: ME,
    vims_id: "wsp_9f3a",
    name: "foundry-manual-ab12",
    project: "p1",
    branch: "tom/relay",
    source: "tpl_foundry@sha256:aa",
    power: "running",
    ...overrides,
  });
  const relayCard = () => screen.getByRole("article", { name: "foundry-manual-ab12" });
  const showRelay = (session: Partial<HostSession> = {}, workspace: Partial<ManualWorkspace> = {}, online?: string[]) =>
    show(fleet(records(), settings(), {}, online), vi.fn(), { hostSessions: [relay(session)], hostWorkspaces: [made(workspace)] });
  function posting(answer: (url: string) => Response | Promise<Response>) {
    const posts: { url: string; body: unknown }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        if (url === "/api/attention") return json(200, { items: [] });
        if (url === "/api/placements") return json(200, { requests: [] });
        if (init.method === "POST") {
          if (!/^\/api\/(sessions\/sv1|workspaces\/wv1)\//.test(url)) return new Response(null, { status: 204 });
          posts.push({ url, body: init.body === undefined ? undefined : JSON.parse(String(init.body)) });
          return answer(url);
        }
        reads.push(url);
        return answers[url] ? answers[url]() : json(404, {});
      }),
    );
    return posts;
  }

  it("reads the attach command with -r for a factory session and without it for a manual one", () => {
    const factory = relay({ session: "sf1", task: { kind: "factory", run: "o__r__1__1" } });
    expect(attachCommand("fac-1", factory)).toBe("vims exec fac-1 --tty -- tmux attach-session -r -t foundry-sf1");
    expect(attachCommand("wsp_9f3a", relay())).toBe("vims exec wsp_9f3a --tty -- tmux attach-session -t foundry-sv1");
  });

  it("draws a card with its state, model, branch, attach command and the two notices, and no vims shell", async () => {
    await showRelay();
    const c = within(relayCard());
    expect(c.getByText("Working")).toBeDefined();
    expect(c.getByText("model: Vims")).toBeDefined();
    expect(c.getByText(/tom\/relay/)).toBeDefined();
    expect(c.getByText("vims exec wsp_9f3a --tty -- tmux attach-session -t foundry-sv1")).toBeDefined();
    expect(c.queryByText(/vims exec foundry-manual-ab12/)).toBeNull();
    expect(c.getByText("This command does not go through Foundry's fence.")).toBeDefined();
    expect(c.getByText("Vims keeps the end of what the terminal shows for 7 days, readable by its organisation's admins.")).toBeDefined();
    expect(c.queryByText(/vims shell/)).toBeNull();
    expect(c.queryByText("It works only while the workspace runs.")).toBeNull();
    expect(within(screen.getByRole("region", { name: "Working" })).getByRole("article", { name: "foundry-manual-ab12" })).toBeDefined();
  });

  it("puts a card in the lane its state says, and counts it there", async () => {
    await showRelay({ state: "waiting_for_you" });
    expect(within(screen.getByRole("region", { name: "Needs you" })).getByRole("article", { name: "foundry-manual-ab12" })).toBeDefined();
    cleanup();
    await showRelay({ state: "idle" });
    expect(within(screen.getByRole("region", { name: "Quiet" })).getByRole("article", { name: "foundry-manual-ab12" })).toBeDefined();
    for (const state of ["failed", "stuck"] as const) {
      cleanup();
      await showAlone({ state });
      expect(within(screen.getByRole("region", { name: "Needs you" })).getByRole("article", { name: "foundry-manual-ab12" })).toBeDefined();
      expect(laneCount("Needs you")).toBe("1");
    }
  });

  it("shows no attach command, fence note or 7-day notice while the workspace has no Vims id yet", async () => {
    await showRelay({}, { vims_id: undefined });
    const c = within(relayCard());
    expect(c.queryByText(/vims exec/)).toBeNull();
    expect(c.queryByRole("button", { name: "Copy" })).toBeNull();
    expect(c.queryByText("This command does not go through Foundry's fence.")).toBeNull();
    expect(c.queryByText(/Vims keeps the end of what the terminal shows/)).toBeNull();
    expect(c.getByRole("button", { name: "Stop" })).toBeDefined();
  });

  it("draws the newest generation of a session once, and no card for a factory session", async () => {
    await show(fleet(records(), settings()), vi.fn(), {
      hostSessions: [relay({ generation: 1, state: "failed" }), relay({ generation: 2, state: "working" }), relay({ session: "sf1", workspace: "wf", task: { kind: "factory", run: "o__r__1__1" } })],
      hostWorkspaces: [made(), made({ workspace: "wf", name: "fac-1" })],
    });
    expect(screen.getAllByRole("article", { name: "foundry-manual-ab12" })).toHaveLength(1);
    expect(within(relayCard()).getByText("Working")).toBeDefined();
    expect(screen.queryByRole("article", { name: "fac-1" })).toBeNull();
  });

  it("shows power by the table: only the state while running, asleep for asleep or paused, stopped, unknown", async () => {
    await showRelay({ power: "running" });
    expect(within(relayCard()).queryByText(/^(asleep|stopped|unknown)$/)).toBeNull();
    for (const [power, text] of [["asleep", "asleep"], ["paused", "asleep"], ["stopped", "stopped"], ["unknown", "unknown"]] as const) {
      cleanup();
      await showRelay({ power });
      expect(within(relayCard()).getByText(text)).toBeDefined();
      expect(within(relayCard()).getByText("It works only while the workspace runs.")).toBeDefined();
    }
  });

  it("says unreachable, with the attach command, for a session whose owner machine is offline", async () => {
    const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    await show(fleet([...records(), sample(OTHER, 1)], two, {}, [ME]), vi.fn(), { hostSessions: [relay({ owner: OTHER })], hostWorkspaces: [made({ owner: OTHER })] });
    const c = within(within(screen.getByRole("region", { name: "Quiet" })).getByRole("article", { name: "foundry-manual-ab12" }));
    expect(c.getByText("Unreachable")).toBeDefined();
    expect(c.getByText("vims exec wsp_9f3a --tty -- tmux attach-session -t foundry-sv1")).toBeDefined();
  });

  it("labels each record field: Stop pending, first prompt unconfirmed, a fresh session on resume, a failed launch with its output", async () => {
    await showRelay({ stop_pending: true, prompt_unconfirmed: true, fresh_resume: true, state: "failed", failure: "vims exec: no such workspace" });
    const c = within(relayCard());
    expect(c.getByText("Stop pending")).toBeDefined();
    expect(c.getByText("First prompt unconfirmed")).toBeDefined();
    expect(c.getByText("Resume started a fresh session")).toBeDefined();
    expect(c.getByText("Launch failed")).toBeDefined();
    expect(c.getByText("vims exec: no such workspace").tagName).toBe("PRE");
    cleanup();
    await showRelay();
    for (const label of ["Stop pending", "First prompt unconfirmed", "Resume started a fresh session", "Launch failed"]) expect(within(relayCard()).queryByText(label)).toBeNull();
  });

  it("opens the session's terminal", async () => {
    const { router } = await showRelay();
    fireEvent.click(within(relayCard()).getByRole("link", { name: "Open terminal" }));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/sv1"));
  });

  it("calls the stop route for Stop and the resume route for Resume", async () => {
    const posts = posting(() => new Response(null, { status: 204 }));
    await showRelay();
    expect(within(relayCard()).queryByRole("button", { name: "Resume" })).toBeNull();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(posts.map((p) => p.url)).toEqual(["/api/sessions/sv1/stop"]));
    cleanup();
    await showRelay({ state: "finished" });
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(posts.map((p) => p.url)).toEqual(["/api/sessions/sv1/stop", "/api/sessions/sv1/resume"]));
  });

  it("shows what a refused Stop said", async () => {
    posting(() => json(409, { error: "the session is not running" }));
    await showRelay();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Stop" }));
    expect((await screen.findByRole("alert")).textContent).toContain("the session is not running");
  });

  const laneCount = (name: string) => screen.getByRole("region", { name }).querySelector("h2")?.nextElementSibling?.textContent;
  const emptyFleet = () => fleet([sample(ME, 1)], settings());
  const showAlone = (session: Partial<HostSession> = {}, workspace: Partial<ManualWorkspace> = {}, path = "/") =>
    show(emptyFleet(), vi.fn(), { hostSessions: [relay(session)], hostWorkspaces: [made(workspace)] }, false, path);

  it("archives, and on blockers shows them with Archive anyway, which archives with force", async () => {
    const posts = posting(() => (posts.length === 1 ? json(409, { error: "it has work archiving would lose", uncommitted: ["a.txt"] }) : new Response(null, { status: 204 })));
    await showRelay();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(posts).toEqual([{ url: "/api/workspaces/wv1/archive", body: { force: false } }]));
    expect(await within(relayCard()).findByText(/it has work archiving would lose/)).toBeDefined();
    expect(within(relayCard()).getByText(/a\.txt/)).toBeDefined();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive anyway" }));
    await waitFor(() => expect(posts.at(-1)).toEqual({ url: "/api/workspaces/wv1/archive", body: { force: true } }));
  });

  it("names each reason a refused archive gives, under the heading the archive dialog uses", async () => {
    posting(() => json(409, { error: "", uncommitted: ["a.txt"], unpushed: ["abc1234 wip"], submodules: ["lib"], detached: true }));
    await showRelay();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    const c = within(relayCard());
    expect(await c.findByText("Archiving now would lose this work")).toBeDefined();
    expect(c.getByText("Uncommitted files")).toBeDefined();
    expect(c.getByText("a.txt")).toBeDefined();
    expect(c.getByText("Unpushed commits")).toBeDefined();
    expect(c.getByText("abc1234 wip")).toBeDefined();
    expect(c.getByText("Submodules")).toBeDefined();
    expect(c.getByText("lib")).toBeDefined();
    expect(relayCard().textContent).toContain("Its folder is no longer a git worktree, so what is in it can't be checked. Archive anyway deletes the folder; branch tom/relay stays.");
  });

  it("keeps the checked Archive beside Archive anyway, and Cancel clears the blockers", async () => {
    const posts = posting(() => json(409, { error: "", uncommitted: ["a.txt"] }));
    await showRelay();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    expect(await within(relayCard()).findByText("a.txt")).toBeDefined();
    expect(within(relayCard()).getByRole("button", { name: "Archive anyway" })).toBeDefined();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(posts.map((p) => p.body)).toEqual([{ force: false }, { force: false }]));
    fireEvent.click(await within(relayCard()).findByRole("button", { name: "Cancel" }));
    expect(within(relayCard()).queryByText("a.txt")).toBeNull();
    expect(within(relayCard()).queryByRole("button", { name: "Archive anyway" })).toBeNull();
  });

  const refusedThen = async (change: (props: { hostSessions: HostSession[]; hostWorkspaces: ManualWorkspace[] }) => void, first: Partial<HostSession> = {}) => {
    const posts = posting(() => json(409, { error: "stop it first, or archive anyway", uncommitted: [] }));
    const props = { hostSessions: [relay(first)], hostWorkspaces: [made()] };
    const { update } = await show(emptyFleet(), vi.fn(), props);
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    expect(await within(relayCard()).findByRole("button", { name: "Archive anyway" })).toBeDefined();
    change(props);
    update(emptyFleet());
    await waitFor(() => expect(within(relayCard()).queryByRole("button", { name: "Archive anyway" })).toBeNull());
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(posts).toHaveLength(2));
    expect(posts[1].body).toEqual({ force: false });
    return { props, update };
  };

  it("drops a stale refusal when the session's state changes with its generation unchanged, as Stop does", async () => {
    await refusedThen(
      (props) => {
        props.hostSessions = [relay({ state: "finished" })];
      },
      { state: "idle" },
    );
  });

  it("drops a stale refusal when the session's generation moves with its state unchanged", async () => {
    await refusedThen((props) => {
      props.hostSessions = [relay({ generation: 2 })];
    });
  });

  it("drops a stale refusal when the workspace's removal is asked", async () => {
    const { props, update } = await refusedThen((props) => {
      props.hostSessions = [relay({ generation: 2 })];
    });
    await within(relayCard()).findByRole("button", { name: "Archive anyway" });
    props.hostWorkspaces = [made({ removal_asked: true })];
    update(emptyFleet());
    await waitFor(() => expect(within(relayCard()).queryByRole("button", { name: "Archive anyway" })).toBeNull());
  });

  it("does not stamp a refusal with a state the session reached while the archive was pending", async () => {
    let land: (r: Response) => void = () => undefined;
    const posts = posting(() => new Promise<Response>((resolve) => (land = resolve)));
    const props = { hostSessions: [relay({ state: "idle" })], hostWorkspaces: [made()] };
    const { update } = await show(emptyFleet(), vi.fn(), props);
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(posts).toHaveLength(1));
    props.hostSessions = [relay({ state: "finished" })];
    update(emptyFleet());
    await waitFor(() => expect(within(relayCard()).getByRole("button", { name: "Resume" })).toBeDefined());
    expect(within(relayCard()).getByRole("button", { name: "Archive" }).hasAttribute("disabled")).toBe(true);
    land(json(409, { error: "it has work archiving would lose", uncommitted: ["a.txt"] }));
    await waitFor(() => expect(within(relayCard()).getByRole("button", { name: "Archive" }).hasAttribute("disabled")).toBe(false));
    expect(within(relayCard()).queryByRole("button", { name: "Archive anyway" })).toBeNull();
  });

  it("shows the newest action's error only: a later success clears an earlier failure", async () => {
    let refuse = true;
    posting((url) => (url.endsWith("/stop") && refuse ? json(409, { error: "the session is not running" }) : new Response(null, { status: 204 })));
    await showRelay();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Stop" }));
    expect((await screen.findByRole("alert")).textContent).toContain("the session is not running");
    refuse = false;
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("clears a failed Archive when a later Stop succeeds, and a failed Archive when a later Resume succeeds", async () => {
    let refuse = true;
    posting((url) => (url.endsWith("/archive") && refuse ? json(500, { error: "vims is down" }) : new Response(null, { status: 204 })));
    await showRelay();
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    expect((await screen.findByRole("alert")).textContent).toContain("vims is down");
    refuse = false;
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
    cleanup();
    refuse = true;
    await showRelay({ state: "finished" });
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Archive" }));
    expect((await screen.findByRole("alert")).textContent).toContain("vims is down");
    refuse = false;
    fireEvent.click(within(relayCard()).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("keeps a session of an archived or archiving workspace out of Needs you and out of its count", async () => {
    for (const workspace of [{ removed: true }, { removal_asked: true }]) {
      cleanup();
      await showAlone({ state: "waiting_for_you" }, workspace);
      expect(within(screen.getByRole("region", { name: "Quiet" })).getByRole("article", { name: "foundry-manual-ab12" })).toBeDefined();
      expect(screen.queryByRole("region", { name: "Needs you" })).toBeNull();
      expect(screen.getByText("Nothing needs you · 1 quiet")).toBeDefined();
    }
  });

  it("counts a working session in the mobile glance line", async () => {
    await showAlone({ state: "working" });
    expect(screen.getByText("Nothing needs you · 1 working")).toBeDefined();
  });

  it("counts a waiting session in Needs you and the glance line, and an idle one in Quiet", async () => {
    await showAlone({ state: "waiting_for_you" });
    expect(laneCount("Needs you")).toBe("1");
    expect(screen.getByText(/1 needs you/)).toBeDefined();
    cleanup();
    await showAlone({ state: "idle" });
    expect(laneCount("Quiet")).toBe("1");
  });

  it("offers Resume and not Stop for a failed session, and no Stop for a finished one", async () => {
    await showRelay({ state: "failed" });
    expect(within(relayCard()).getByRole("button", { name: "Resume" })).toBeDefined();
    expect(within(relayCard()).queryByRole("button", { name: "Stop" })).toBeNull();
    cleanup();
    await showRelay({ state: "finished" });
    expect(within(relayCard()).queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("shows no card for a relay another machine owns when the board is filtered to a machine", async () => {
    const two = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });
    await show(fleet([...records(), sample(OTHER, 1)], two, {}, [ME, OTHER]), vi.fn(), { hostSessions: [relay({ owner: ME })], hostWorkspaces: [made()] }, false, `/?machine=${OTHER}`);
    expect(screen.queryByRole("article", { name: "foundry-manual-ab12" })).toBeNull();
  });

  it("says Archiving while the removal is asked, and Archived with no actions once removed", async () => {
    await showRelay({}, { removal_asked: true });
    expect(within(relayCard()).getByText("Archiving")).toBeDefined();
    cleanup();
    await showRelay({}, { removed: true });
    expect(within(relayCard()).getByText("Archived")).toBeDefined();
    expect(within(relayCard()).queryByRole("button")).toBeNull();
    expect(within(relayCard()).queryByRole("link", { name: "Open terminal" })).toBeNull();
    cleanup();
    await showRelay({}, { removal_asked: true });
    expect(within(relayCard()).queryByRole("button", { name: /^(Stop|Resume|Archive|Archive anyway|Cancel|Copy)$/ })).toBeNull();
    expect(within(relayCard()).queryByRole("link", { name: "Open terminal" })).toBeNull();
    expect(within(relayCard()).queryByText(/vims exec/)).toBeNull();
    expect(within(relayCard()).queryByText("This command does not go through Foundry's fence.")).toBeNull();
    expect(within(relayCard()).queryByText(/Vims keeps the end of what the terminal shows/)).toBeNull();
  });
});
