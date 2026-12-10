import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "./api";
import { fleet, locate } from "./fleet";
import { TerminalActions, TerminalMenu, TerminalMenuButton, WorkspaceMenu } from "./TerminalMenu";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp } from "./test-utils";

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
    <TerminalActions machines={machines} stale={false} current={current} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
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
    current ? `/terminals/${current}` : "/",
  );
}

const row = (name: string) => screen.getByRole("link", { name });
const more = () => screen.getByRole("button", { name: "More" });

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

  it("defers menu DOM work until opened and respects row claim over card menu", async () => {
    daemon();
    const machines = fleet(ended, settings(), {}, [ME]);
    const machine = machines[0];
    const ws = machine.workspaces[0];
    await renderApp(
      <TerminalActions machines={machines} stale={false} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
        <WorkspaceMenu workspace={ws} machine={machine} leaving={false}>
          <article aria-label={ws.name}>
            <TerminalMenu id="t1">
              <a href="/terminals/t1">row t1</a>
            </TerminalMenu>
          </article>
        </WorkspaceMenu>
      </TerminalActions>,
      "/",
    );

    const card = screen.getByRole("article", { name: ws.name });
    const link = screen.getByRole("link", { name: "row t1" });
    expect(card.getAttribute("data-state")).toBeNull();
    expect(link.getAttribute("data-state")).toBeNull();

    fireEvent.contextMenu(link);
    const termMenu = await screen.findByRole("menu");
    expect(within(termMenu).getAllByRole("menuitem").map((i) => i.textContent)).toContain("Open");

    fireEvent.keyDown(termMenu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    fireEvent.contextMenu(card);
    const wsMenu = await screen.findByRole("menu");
    const wsItems = within(wsMenu).getAllByRole("menuitem").map((i) => i.textContent);
    expect(wsItems).toContain("Changes in fix login");
    expect(wsItems).not.toContain("Open");
  });
});
