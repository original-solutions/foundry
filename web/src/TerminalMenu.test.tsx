import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { DropdownMenu } from "radix-ui";
import { useEffect, useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, SessionState } from "./api";
import { emptyState, fleet, locate, type MachineView } from "./fleet";
import { ActItems, menu, TerminalActions, TerminalMenu, TerminalMenuButton, useTerminalActions, WorkspaceMenu, type Context } from "./TerminalMenu";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

type Answer = Response | Promise<Response>;

const live: AnyRecord[] = [
  sample(ME, 1),
  workspace(ME, "w1", "fix login"),
  terminal(ME, "t1", "w1", "running"),
  session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }),
  terminal(ME, "t2", "w1", "running"),
];

const ended: AnyRecord[] = [...live, terminal(ME, "t3", "w1", "exited", { exit_code: 0 }), terminal(ME, "t4", "w1", "exited", { exit_code: 2 })];

const daemon = (...answers: Answer[]) => fakeDaemon({ "/api/machine": () => json(200, { id: ME }) }, ...answers).calls;

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => vi.unstubAllGlobals());

async function show(records: AnyRecord[], current?: string) {
  const machines = fleet(records, settings(), {}, [ME]);
  const ids = records.flatMap((r) => (r.kind === "terminal" ? [r.body.id] : []));
  await renderApp(
    withFleet(
      <TerminalActions current={current} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
        <nav>
          {ids.map((id) => {
            const found = locate(machines, id)!;
            return (
              <TerminalMenu key={id} id={id}>
                <a href={`/terminals/${id}`}>{`${found.workspace.name} / ${found.name}`}</a>
              </TerminalMenu>
            );
          })}
        </nav>
        {current && <TerminalMenuButton id={current} />}
      </TerminalActions>,
      { machines },
    ),
    current ? `/terminals/${current}` : "/",
  );
}

const row = (name: string) => screen.getByRole("link", { name });
const more = () => screen.getByRole("button", { name: "More" });

describe("the fleet it reads", () => {
  const doneHere: AnyRecord[] = [...live, workspace(ME, "w2", "done here"), terminal(ME, "t3", "w2", "exited", { exit_code: 0 })];

  it("lists a terminal's actions from the machines of the fleet view, with no machines passed to it", async () => {
    daemon();
    const machines = fleet(ended, settings(), {}, [ME]);
    await renderApp(
      withFleet(
        <TerminalActions current={undefined} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalMenu id="t3">
            <a href="/terminals/t3">fix login / shell 2</a>
          </TerminalMenu>
        </TerminalActions>,
        { machines },
      ),
      "/",
    );

    fireEvent.contextMenu(row("fix login / shell 2"));
    const items = within(await screen.findByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent);
    expect(items).toEqual(["Open", "Changes in fix login", "New session in fix login", "New shell in fix login", "Clear", "Clear 2 ended in fix login", "Archive fix login…"]);
  });

  async function archiveLabel(stale: boolean) {
    daemon();
    const machines = fleet(doneHere, settings(), {}, [ME]);
    await renderApp(
      withFleet(
        <TerminalActions current={undefined} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <WorkspaceMenu workspace={machines[0].workspaces.find((w) => w.id === "w2")!}>
            <article aria-label="done here" />
          </WorkspaceMenu>
        </TerminalActions>,
        { machines, stale },
      ),
      "/",
    );
    fireEvent.contextMenu(screen.getByRole("article", { name: "done here" }));
    const items = within(await screen.findByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent);
    return items.filter((item) => item?.startsWith("Archive"));
  }

  it("archives a workspace with nothing to lose at once while the fleet view is live", async () => {
    expect(await archiveLabel(false)).toEqual(["Archive done here"]);
  });

  it("asks before archiving any workspace while the fleet view is stale", async () => {
    expect(await archiveLabel(true)).toEqual(["Archive done here…"]);
  });
});

describe("a menu of a long workspace name", () => {
  it("fits the window: each item cuts its label to one line with the whole label as its tooltip, and the menu scrolls past the room it has", async () => {
    const long = `Archive ${"a very long workspace name ".repeat(12)}…`;
    await renderApp(
      <DropdownMenu.Root open modal={false}>
        <DropdownMenu.Trigger>open</DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content className={menu}>
            <ActItems acts={[{ key: "archive", label: long, icon: "M0 0", run: () => {}, group: "end" }]} />
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>,
    );
    const label = within(screen.getByRole("menuitem")).getByText(long);
    expect(label.classList.contains("truncate")).toBe(true);
    expect(label.getAttribute("title")).toBe(long);
    expect(screen.getByRole("menuitem").textContent).toBe(long);
    expect(menu.split(" ")).toEqual(expect.arrayContaining(["max-h-(--radix-dropdown-menu-content-available-height)", "overflow-y-auto"]));
    expect(menu.split(" ")).not.toContain("overflow-hidden");
  });
});

describe("TerminalMenu", () => {
  it("right-clicking a terminal lists what can be done with it, and clearing an exited shell needs no asking", async () => {
    const calls = daemon(new Response(null, { status: 204 }));
    await show(ended, "t1");

    fireEvent.contextMenu(row("fix login / shell 2"));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Open",
      "Open beside",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "Clear",
      "Clear 2 ended in fix login",
      "Archive fix login…",
    ]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Clear" }));

    await waitFor(() => expect(calls).toEqual([{ url: "/api/terminals/t3/close", method: "POST", body: undefined }]));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("clears every ended terminal of a workspace at once from a terminal's menu", async () => {
    const calls = daemon(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await show(ended, "t1");

    fireEvent.contextMenu(row("fix login / shell 2"));
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Clear 2 ended in fix login" }));

    await waitFor(() => expect(calls.map((c) => c.url).sort()).toEqual(["/api/terminals/t3/close", "/api/terminals/t4/close"]));
  });

  it("asks to end a named session by its name, not its model, so two sessions on one model are told apart", async () => {
    daemon();
    await show(
      live.map((r) => (r.kind === "session" ? session(ME, "s1", "w1", "t1", "working", { model: "sonnet", name: "Fix the login redirect" }) : r)),
      "t1",
    );
    fireEvent.keyDown(more(), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End Fix the login redirect…" }));
    expect(await screen.findByRole("dialog", { name: "End Fix the login redirect?" })).toBeDefined();
  });

  it("names Archive without an ellipsis in the menu when it will not ask first", async () => {
    daemon();
    await show([...live, workspace(ME, "w2", "done here"), terminal(ME, "t3", "w2", "exited", { exit_code: 0 })]);

    fireEvent.contextMenu(row("done here / shell"));

    const items = within(await screen.findByRole("menu")).getAllByRole("menuitem").map((item) => item.textContent);
    expect(items).toContain("Archive done here");
    expect(items).not.toContain("Archive done here…");
  });

  it("does not end or clear anything when the button that opened the menu is let go over that item", async () => {
    const calls = daemon();
    await show(ended, "t1");

    for (const name of ["Clear", "Clear 2 ended in fix login"]) {
      fireEvent.contextMenu(row("fix login / shell 2"));
      fireEvent.pointerUp(within(await screen.findByRole("menu")).getByRole("menuitem", { name }));
    }
    fireEvent.contextMenu(row("fix login / sonnet"));
    fireEvent.pointerUp(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));
    fireEvent.keyDown(more(), { key: "Enter" });
    fireEvent.pointerUp(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));

    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(calls).toEqual([]);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("defers menu DOM work until opened, lets a row's menu win over its card's, and returns focus to the row on Escape", async () => {
    daemon();
    await showCard(ended);
    const card = screen.getByRole("article", { name: "fix login" });
    const link = row("row t1");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(link.getAttribute("data-state")).toBe("closed");

    link.focus();
    fireEvent.contextMenu(link);
    const termMenu = await screen.findByRole("menu");
    expect(within(termMenu).getAllByRole("menuitem").map((i) => i.textContent)).toContain("Open");
    expect(link.getAttribute("data-state")).toBe("open");
    expect(card.getAttribute("data-state")).toBe("closed");

    fireEvent.keyDown(termMenu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(link.getAttribute("data-state")).toBe("closed");
    expect(document.activeElement).toBe(link);

    fireEvent.contextMenu(card);
    const wsMenu = await screen.findByRole("menu");
    const wsItems = within(wsMenu).getAllByRole("menuitem").map((i) => i.textContent);
    expect(wsItems).toContain("Changes in fix login");
    expect(wsItems).not.toContain("Open");
  });

  it("marks open only the trigger that opened the menu, not other rows for the same terminal", async () => {
    daemon();
    await showCard(ended, ["t1", "t1"]);
    const [first, second] = screen.getAllByRole("link", { name: "row t1" });
    const card = screen.getByRole("article", { name: "fix login" });
    fireEvent.contextMenu(first);
    await screen.findByRole("menu");
    expect([first, second, card].map((el) => el.getAttribute("data-state"))).toEqual(["open", "closed", "closed"]);

    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    fireEvent.contextMenu(card);
    await screen.findByRole("menu");
    expect([first, second, card].map((el) => el.getAttribute("data-state"))).toEqual(["closed", "closed", "open"]);
  });

  it("opens the card's menu when a row's terminal is not in the fleet", async () => {
    daemon();
    await showCard(ended, ["t1", "gone"]);
    fireEvent.contextMenu(row("row gone"));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toContain("Changes in fix login");
  });

  it("keeps an open card menu in step with the fleet and closes it when the workspace goes", async () => {
    daemon();
    await showCard(ended);
    fireEvent.contextMenu(screen.getByRole("article", { name: "fix login" }));
    const menu = await screen.findByRole("menu");
    expect(within(menu).getByRole("menuitem", { name: "Clear 2 ended in fix login" })).toBeDefined();

    act(() => setRecords([...ended, terminal(ME, "t5", "w1", "exited", { exit_code: 0 })]));
    expect(await within(menu).findByRole("menuitem", { name: "Clear 3 ended in fix login" })).toBeDefined();

    act(() => setRecords([sample(ME, 1)]));
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    act(() => setRecords(ended));
    await new Promise((done) => setTimeout(done, 50));
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("keeps one Terminals context while the parent passes new handlers, and calls the newest ones", async () => {
    daemon();
    const machines = fleet(ended, settings(), {}, [ME]);
    const seen: (Context | undefined)[] = [];
    const finds: number[] = [];
    let rerender: () => void = () => {};
    function Spy() {
      seen.push(useTerminalActions());
      return null;
    }
    function Parent() {
      const [tick, setTick] = useState(0);
      useEffect(() => {
        rerender = () => setTick((n) => n + 1);
      }, []);
      return (
        <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => finds.push(tick)} onNewSession={() => {}}>
          <Spy />
        </TerminalActions>
      );
    }
    await renderApp(withFleet(<Parent />, { machines }), "/");
    await waitFor(() => expect(seen.at(-1)?.here).toBe(ME));
    const settled = seen.at(-1);
    act(() => rerender());
    act(() => rerender());
    expect(seen.at(-1)).toBe(settled);
    settled!.onFind();
    expect(finds).toEqual([2]);
  });

  it("opens no menu on a touch screen when a press ends, moves or is cancelled before the hold", async () => {
    daemon();
    await showCard(ended, ["t1", "t2"]);
    const card = screen.getByRole("article", { name: "fix login" });
    const touch = { pointerType: "touch", clientX: 10, clientY: 10 };
    fireEvent.pointerDown(row("row t1"), touch);
    fireEvent.pointerUp(row("row t1"), touch);
    fireEvent.pointerDown(row("row t2"), touch);
    fireEvent.pointerMove(row("row t2"), touch);
    fireEvent.pointerDown(card, touch);
    fireEvent.pointerCancel(card, touch);
    await new Promise((done) => setTimeout(done, 900));
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

const fleetControl: { set?: (records: AnyRecord[]) => void } = {};
const setRecords = (records: AnyRecord[]) => fleetControl.set?.(records);

function Fleet({ initial, children }: { initial: AnyRecord[]; children: (machines: MachineView[]) => ReactNode }) {
  const [records, set] = useState(initial);
  const [machines] = useState(() => new Map<AnyRecord[], MachineView[]>());
  useEffect(() => {
    fleetControl.set = set;
  }, [set]);
  if (!machines.has(records)) machines.set(records, fleet(records, settings(), {}, [ME]));
  return children(machines.get(records)!);
}

async function showCard(records: AnyRecord[], rows = ["t1"]) {
  await renderApp(
    <Fleet initial={records}>
      {(machines) =>
        withFleet(
          <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
            <WorkspaceMenu workspace={machines[0].workspaces[0]}>
              <article aria-label="fix login">
                {rows.map((id, i) => (
                  <TerminalMenu key={`${id}-${i}`} id={id}>
                    <a href={`/terminals/${id}`}>{`row ${id}`}</a>
                  </TerminalMenu>
                ))}
              </article>
            </WorkspaceMenu>
          </TerminalActions>,
          { machines },
        )
      }
    </Fleet>,
    "/",
  );
}

describe("the End dialog of a session with a conversation", () => {
  const talked = (conversation: string, run?: string) => {
    const r = session(ME, "s1", "w1", "t1", "working", { model: "sonnet" });
    return { ...r, body: { ...r.body, conversation, ...(run && { run }) } } as AnyRecord;
  };
  async function ending(conversation: string, run?: string) {
    daemon();
    const records = live.map((r) => (r.kind === "session" ? talked(conversation, run) : r));
    const machines = fleet(records, settings(), {}, [ME]);
    const state = { ...emptyState, synced: true, records };
    await renderApp(
      withFleet(
        <TerminalActions current="t1" onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalMenuButton id="t1" />
        </TerminalActions>,
        { state, sent: state, machines },
      ),
      "/terminals/t1",
    );
    fireEvent.keyDown(more(), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));
    return screen.findByRole("dialog", { name: "End sonnet?" });
  }

  it("says it can be resumed for 7 days", async () => {
    const dialog = await ending("c1");
    expect(dialog.textContent).toMatch(/^End sonnet\?You can resume it for 7 days\. It is in the middle of a turn/);
  });

  it("says nothing of resuming when the session has no conversation", async () => {
    const dialog = await ending("");
    expect(dialog.textContent).not.toMatch(/resume/);
  });

  describe("factory build session", () => {
    it("says nothing of resuming a session a factory run started", async () => {
      const dialog = await ending("c1", "o__r__12__1");
      expect(dialog.textContent).not.toMatch(/resume/);
    });
  });
});

describe("the End dialog names the session's agent", () => {
  const run = (state: SessionState, provider?: string) => {
    const r = session(ME, "s1", "w1", "t1", state, { model: "sonnet" });
    return { ...r, body: { ...r.body, ...(provider && { provider }) } } as AnyRecord;
  };
  async function said(state: SessionState, provider?: string, others: AnyRecord[] = []) {
    daemon();
    const records = [...others, ...live.map((r) => (r.kind === "session" ? run(state, provider) : r))];
    const machines = fleet(records, settings(), {}, [ME]);
    const held = { ...emptyState, synced: true, records };
    await renderApp(
      withFleet(
        <TerminalActions current="t1" onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <TerminalMenuButton id="t1" />
        </TerminalActions>,
        { state: held, sent: held, machines },
      ),
      "/terminals/t1",
    );
    fireEvent.keyDown(more(), { key: "Enter" });
    fireEvent.click(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "End sonnet…" }));
    return (await screen.findByRole("dialog", { name: "End sonnet?" })).textContent;
  }
  const lines: [SessionState, (agent: string) => string][] = [
    ["working", (agent) => `It is in the middle of a turn: the turn stops where it is and ${agent} closes.`],
    ["waiting_for_you", (agent) => `It is waiting for your answer: ${agent} closes without one.`],
    ["idle", (agent) => `${agent} closes, and so does its terminal.`],
  ];

  describe.each([
    [undefined, "Claude Code"],
    ["claude", "Claude Code"],
    ["codex", "Codex"],
    ["antigravity", "Antigravity"],
    ["grok", "Grok"],
    ["newagent", "newagent"],
  ])("with provider %s", (provider, agent) => {
    it.each(lines)("while %s", async (state, line) => {
      expect(await said(state, provider)).toContain(`End sonnet?${line(agent)} The workspace, its worktree and its branch stay.`);
    });
  });

  it("reads the session it ends, not another one's agent", async () => {
    const other = session(ME, "s0", "w1", "t0", "idle", { model: "gpt-5-codex" });
    const beside = [terminal(ME, "t0", "w1", "running"), { ...other, body: { ...other.body, provider: "codex" } } as AnyRecord];
    expect(await said("idle", "antigravity", beside)).toContain("End sonnet?Antigravity closes, and so does its terminal.");
  });
});
