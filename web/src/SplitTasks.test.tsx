import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState, type ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { fleet } from "./fleet";
import { Composer, useCreateWorkspace } from "./Composer";
import { buttonShape, pressed } from "./Modal";
import { NewTask } from "./NewTask";
import { SplitEnded } from "./SplitTasks";
import { ME, session, settings, terminal, workspace } from "./test-fixtures";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const projects = settings().projects;
const open = fleet(
  [workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "idle")],
  settings({ projects }),
).flatMap((m) => m.workspaces);

function Harness(props: Partial<ComponentProps<typeof NewTask>>) {
  const [shown, setShown] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setShown(true)}>
        New task
      </button>
      <NewTask projects={projects} workspaces={open} open={shown} onOpenChange={setShown} onCreated={() => {}} {...props} />
    </>
  );
}

const show = async () => {
  fireEvent.click(await screen.findByRole("button", { name: "New task" }));
  return screen.getByRole("dialog", { name: "New task" });
};
const taskBox = (dialog: HTMLElement) => within(dialog).getByLabelText("What should Claude work on?") as HTMLTextAreaElement;
const list = "- Fix the footer\n  It overlaps the cart.\n- Tidy the README\n- Add CSV export";

describe("a task written as a list", () => {
  it("offers to start each item as its own workspace only when the task is a list", async () => {
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: "Fix the footer." } });
    expect(within(dialog).queryByRole("button", { name: /^Split into/ })).toBeNull();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    const split = within(dialog).getByRole("button", { name: "Split into 3 tasks" });
    expect(split.getAttribute("aria-pressed")).toBe("false");
    expect(`${buttonShape} ${pressed}`.split(" ").filter((c) => !split.classList.contains(c))).toEqual([]);
    expect(within(dialog).getByRole("button", { name: "Start" })).toBeDefined();
  });

  it("split, shows the workspace and branch each item makes, and Start makes them one after another, each on its item, without landing", async () => {
    const calls = mockFetch(json(201, { id: "w7" }), json(201, { id: "s7" }), json(201, { id: "w8" }), json(201, { id: "s8" }), json(201, { id: "w9" }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));

    expect(within(dialog).getByRole("button", { name: "Split into 3 tasks" }).getAttribute("aria-pressed")).toBe("true");
    const planned = within(dialog).getByRole("list", { name: "Workspaces to make" });
    expect(within(planned).getAllByLabelText("Branch").map((b) => b.textContent)).toEqual(["fix-the-footer", "tidy-the-readme", "add-csv-export"]);
    expect(within(dialog).queryByLabelText("Workspace name")).toBeNull();

    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));

    await waitFor(() => expect(calls).toHaveLength(6));
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w7/sessions", "/api/workspaces", "/api/workspaces/w8/sessions", "/api/workspaces", "/api/workspaces/w9/sessions"]);
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "fix the footer" });
    expect(calls[1].body).toEqual({ model: "opus", effort: "high", prompt: "Fix the footer\nIt overlaps the cart." });
    expect(calls[2].body).toEqual({ project: "p1", base: "", name: "tidy the readme" });
    expect(calls[5].body).toEqual({ model: "opus", effort: "high", prompt: "Add CSV export" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(created).not.toHaveBeenCalled();
  });

  it("numbers names a project already has, and names the items share", async () => {
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: "- Fix login\n- Fix login" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 2 tasks" }));

    const planned = within(dialog).getByRole("list", { name: "Workspaces to make" });
    expect(within(planned).getAllByLabelText("Branch").map((b) => b.textContent)).toEqual(["fix-login-2", "fix-login-3"]);
  });

  it("unsplit, Start makes one workspace with the whole list as its task, named from its first item", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: "- Fix the footer\n- Tidy the README" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "fix the footer" });
    expect(calls[1].body).toEqual({ model: "opus", effort: "high", prompt: "- Fix the footer\n- Tidy the README" });
  });

  it("keeps the items that did not start in the box, says why, and stays open", async () => {
    const calls = mockFetch(json(201, { id: "w7" }), json(201, { id: "s7" }), json(400, { error: "no base branch dev" }), json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.keyDown(taskBox(dialog), { key: "Enter", metaKey: true });

    await waitFor(() => expect(calls).toHaveLength(5));
    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("Started 2 of 3.");
    expect(alert.textContent).toContain("tidy the readme: no base branch dev");
    expect(taskBox(dialog).value).toBe("Tidy the README");
    expect(screen.getByRole("dialog", { name: "New task" })).toBeDefined();
  });

  it("says a reason every item shares once, naming the items, and points at the project's repo when git cannot fetch it", async () => {
    const fetchFailed = () => json(500, { error: "git fetch failed: fatal: 'notaurl' does not appear to be a git repository", reason: "git_fetch" });
    mockFetch(fetchFailed(), fetchFailed(), fetchFailed());
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("Started 0 of 3.");
    expect(alert.textContent!.split("does not appear to be a git repository")).toHaveLength(2);
    expect(alert.textContent).toContain("fix the footer, tidy the readme, add csv export: git fetch failed");
    expect(alert.textContent).toMatch(/could not fetch the repo of/i);
    fireEvent.click(within(alert).getByRole("button", { name: "Projects" }));
    expect(await screen.findByRole("dialog", { name: "Projects" })).toBeDefined();
  });

  it("says to replace or clear the stored token when the items' fetch used one", async () => {
    const refused = () => json(500, { error: "git fetch failed: denied\nFoundry used the stored token gitlab:alice.", reason: "git_fetch_token" });
    mockFetch(refused(), refused(), refused());
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent!.split("foundryd secret clear <name>")).toHaveLength(2);
    expect(alert.textContent).not.toContain("gh auth login");
  });

  it("gives each reason its own line, naming its items, in the order each reason first came", async () => {
    const fetchFailed = () => json(500, { error: "git fetch failed: fatal: 'notaurl' does not appear to be a git repository", reason: "git_fetch" });
    mockFetch(fetchFailed(), json(500, { error: "no space left on device" }), fetchFailed());
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));

    const alert = await within(dialog).findByRole("alert");
    const lines = Array.from(alert.querySelectorAll("p"), (p) => p.textContent).filter((t) => t !== null && /: /.test(t) && !t.startsWith("Foundry"));
    expect(lines).toEqual(["fix the footer, add csv export: git fetch failed: fatal: 'notaurl' does not appear to be a git repository", "tidy the readme: no space left on device"]);
  });

  it("numbers an item whose name the daemon refuses as taken, as a single task's suggested name is", async () => {
    const taken = json(409, { error: "a branch or worktree named tidy-the-readme already exists in this project" });
    const calls = mockFetch(json(201, { id: "w7" }), json(201, { id: "s7" }), taken, json(201, { id: "w8" }), json(201, { id: "s8" }), json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));

    await waitFor(() => expect(calls).toHaveLength(7));
    const names = calls.filter((c) => c.url === "/api/workspaces").map((c) => (c.body as { name: string }).name);
    expect(names).toEqual(["fix the footer", "tidy the readme", "tidy the readme 2", "add csv export"]);
    expect(within(dialog).queryByRole("alert")).toBeNull();
  });

  it("drops an item whose workspace was made from the box even when its session did not start", async () => {
    mockFetch(json(201, { id: "w7" }), json(500, { error: "no claude" }), json(201, { id: "w8" }), json(201, { id: "s8" }), json(400, { error: "no base branch dev" }));
    await renderApp(<Harness />);
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("Started 1 of 3.");
    expect(alert.textContent).toContain("fix the footer: The workspace was made, but its session did not start: no claude.");
    expect(taskBox(dialog).value).toBe("Add CSV export");
  });

  it("says how it ended through the layout when the box closed before the last item was done", async () => {
    mockFetch(json(201, { id: "w7" }), json(201, { id: "s7" }), json(400, { error: "no base branch dev" }), json(201, { id: "w9" }), json(201, { id: "s9" }));
    const answered = fetch;
    let release = () => {};
    const held = new Promise<void>((resolve) => (release = resolve));
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => (init?.method === "POST" ? held.then(() => answered(url, init)) : answered(url, init))));
    const report = vi.fn();
    function Closing() {
      const [shown, setShown] = useState(true);
      return (
        <SplitEnded.Provider value={report}>
          <button type="button" onClick={() => setShown(false)}>
            Leave
          </button>
          <NewTask projects={projects} workspaces={open} open={shown} onOpenChange={setShown} onCreated={() => {}} />
        </SplitEnded.Provider>
      );
    }
    await renderApp(<Closing />);
    const dialog = screen.getByRole("dialog", { name: "New task" });

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));
    fireEvent.click(screen.getByRole("button", { name: "Leave", hidden: true }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull());
    release();

    await waitFor(() => expect(report).toHaveBeenCalledTimes(1));
    expect(report.mock.calls[0][0]).toBe("Started 2 of 3 split tasks.\ntidy the readme: no base branch dev");
  });

  it("says nothing through the layout while the box that started it is still open", async () => {
    mockFetch(json(201, { id: "w7" }), json(201, { id: "s7" }), json(400, { error: "no base branch dev" }), json(201, { id: "w9" }), json(201, { id: "s9" }));
    const report = vi.fn();
    await renderApp(
      <SplitEnded.Provider value={report}>
        <Harness />
      </SplitEnded.Provider>,
    );
    const dialog = await show();

    fireEvent.change(taskBox(dialog), { target: { value: list } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 3 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 3" }));

    expect((await within(dialog).findByRole("alert")).textContent).toContain("Started 2 of 3.");
    expect(report).not.toHaveBeenCalled();
  });

  it("with no onDone, empties the box once every item started, ready for the next task", async () => {
    const calls = mockFetch(json(201, { id: "w7" }), json(201, { id: "s7" }), json(201, { id: "w8" }), json(201, { id: "s8" }));
    function Box() {
      const launch = useCreateWorkspace();
      return <Composer id="board-task" projects={projects} workspaces={open} launch={launch} onCreated={() => {}} doneLabel="Clear" />;
    }
    await renderApp(<Box />);
    const box = document.getElementById("board-task") as HTMLTextAreaElement;

    fireEvent.change(box, { target: { value: "1. Fix the footer\n2. Tidy the README" } });
    fireEvent.click(screen.getByRole("button", { name: "Split into 2 tasks" }));
    fireEvent.click(screen.getByRole("button", { name: "Start 2" }));

    await waitFor(() => expect(box.value).toBe(""));
    expect(calls).toHaveLength(4);
    expect(screen.queryByRole("list", { name: "Workspaces to make" })).toBeNull();
  });
});
