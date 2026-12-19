import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { searchIssues } from "./api";
import { fleet } from "./fleet";
import { JumpPalette } from "./JumpPalette";
import { TerminalActions } from "./TerminalMenu";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

vi.mock("./api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./api")>()),
  searchIssues: vi.fn(),
}));

const projects = [
  { id: "p1", name: "docs-site", repo: "/tmp/docs.git" },
  { id: "p2", name: "storefront", repo: "/tmp/shop.git" },
  { id: "p3", name: "billing-api", repo: "/tmp/billing.git" },
];

const machines = fleet(
  [sample(ME, 1), workspace(ME, "w1", "fix login", { project: "p2" }), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working", { model: "sonnet" })],
  settings({ projects }),
  {},
  [ME],
);

const listed = (dialog: HTMLElement) => within(within(dialog).getByRole("listbox"));

beforeEach(() => {
  vi.mocked(searchIssues).mockResolvedValue({ items: [], skipped: [] });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
});

async function show(current?: string) {
  fakeDaemon({ "/api/machine": () => json(200, { id: ME }) });
  const onCreate = vi.fn();
  const onNewTask = vi.fn();
  function Shown() {
    const [open, setOpen] = useState(true);
    return (
      <TerminalActions current={current} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()} onNewTask={onNewTask}>
        <JumpPalette machines={machines} open={open} onOpenChange={setOpen} onCreate={onCreate} current={current ? { terminal: current, title: "fix login / sonnet" } : undefined} projects={projects} />
      </TerminalActions>
    );
  }
  await renderApp(withFleet(<Shown />, { machines }), current ? `/terminals/${current}` : "/");
  const dialog = await screen.findByRole("dialog", { name: "Jump to" });
  return { dialog, input: within(dialog).getByRole("combobox"), onCreate, onNewTask };
}

describe("a new task from the palette", () => {
  it("names the project the task goes to, and Enter opens the task box set to it", async () => {
    const { dialog, input, onCreate } = await show();
    fireEvent.change(input, { target: { value: "storefront add a dark mode toggle" } });

    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["New task “add a dark mode toggle” in storefront"]);
    expect(await within(dialog).findByText("Nothing matches “storefront add a dark mode toggle”. ↵ makes it a task for Claude in storefront.")).toBeDefined();
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onCreate).toHaveBeenCalledWith("add a dark mode toggle", "p2");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("makes what was typed a task in the open terminal's project with Cmd+Enter, whichever row is picked", async () => {
    const { dialog, input, onCreate } = await show("t1");
    fireEvent.change(input, { target: { value: "login" } });
    expect(listed(dialog).getAllByRole("option")[0].getAttribute("aria-selected")).toBe("true");
    expect(listed(dialog).getAllByRole("option")[0].textContent).not.toMatch(/^New task/);

    fireEvent.keyDown(input, { key: "Enter", metaKey: true });

    expect(onCreate).toHaveBeenCalledWith("login", "p2");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("opens an empty task box with Ctrl+Enter when nothing is typed", async () => {
    const { onCreate, input } = await show();
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
    expect(onCreate).toHaveBeenCalledWith("", "p1");
  });

  it("lists every project on Tab, its own first, and opens the task box in the one picked", async () => {
    const { dialog, input, onNewTask } = await show();
    fireEvent.change(input, { target: { value: "storefront add search" } });
    fireEvent.keyDown(input, { key: "Tab" });

    expect(within(dialog).getByRole("listbox", { name: "Actions for New task “add search” in storefront" })).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Back to the list (Esc)" }).querySelectorAll("path")[1]?.getAttribute("d")).toBe("M8 3v10M3 8h10");
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["New task in storefront", "New task in docs-site", "New task in billing-api"]);
    fireEvent.change(input, { target: { value: "billing" } });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onNewTask).toHaveBeenCalledWith({ project: "p3", task: "add search", name: "" });
  });

  it("does nothing on Cmd+Enter for a lone number that matches nothing", async () => {
    const { dialog, input, onCreate } = await show();
    fireEvent.change(input, { target: { value: "4242" } });
    expect(await within(dialog).findByText("No issue or pull request #4242 in any project.")).toBeDefined();

    fireEvent.keyDown(input, { key: "Enter", metaKey: true });

    expect(onCreate).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
  });

  it("does nothing on Cmd+Enter while a row's actions are listed", async () => {
    const { dialog, input, onCreate, onNewTask } = await show();
    fireEvent.change(input, { target: { value: "storefront add search" } });
    fireEvent.keyDown(input, { key: "Tab" });
    expect(listed(dialog).getAllByRole("option")[0].getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(input, { key: "Enter", metaKey: true });
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });

    expect(onNewTask).not.toHaveBeenCalled();
    expect(onCreate).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
    expect(within(dialog).getByRole("listbox", { name: "Actions for New task “add search” in storefront" })).toBeDefined();
  });

  it("previews the task with its project, why that one, and the projects Tab offers", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 768px)", addEventListener: () => {}, removeEventListener: () => {} }));
    const { dialog, input } = await show("t1");
    fireEvent.change(input, { target: { value: "add search" } });

    const peek = await within(dialog).findByRole("region", { name: "Preview of New task “add search” in storefront" });
    expect(peek.textContent).toContain("In storefront. The project of the terminal you have open.");
    expect(peek.textContent).toContain("Opens the task box with this as Claude's task, set to storefront.");
    expect(within(within(peek).getByRole("list", { name: "Tab lists" })).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "New task in storefront",
      "New task in docs-site",
      "New task in billing-api",
    ]);
  });

  it("names the key at the foot", async () => {
    const { dialog } = await show();
    expect(within(dialog).getByText(/^(⌘↵|Ctrl ↵) new task$/)).toBeDefined();
  });
});
