import { Link, useRouterState } from "@tanstack/react-router";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState, type ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Project } from "./api";
import { Composer, useCreateWorkspace, type Launch } from "./Composer";
import { useComposerDraft } from "./composerDraft";
import { FactoryContext } from "./factory";
import { emptyState } from "./fleet";
import { inlineField, primaryButton } from "./Modal";
import { SettingsProjects } from "./SettingsProjects";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const api = { id: "p9", name: "api", repo: "git@github.com:o/api.git" };

function Harness({ initial, onDone, onCreated = () => {}, shared }: { initial: Project[]; onDone?: () => void; onCreated?: (session: string) => void; shared?: Launch }) {
  const own = useCreateWorkspace();
  const launch = shared ?? own;
  const [projects, setProjects] = useState(initial);
  return (
    <>
      <button type="button" onClick={() => setProjects([...initial, api])}>
        Settings arrive
      </button>
      <Composer mode="page" id="task" projects={projects} workspaces={[]} launch={launch} onCreated={onCreated} onDone={onDone} doneLabel="Close" />
    </>
  );
}

const taskBox = () => document.getElementById("task") as HTMLTextAreaElement;
const radio = (name: string) => screen.getByRole("radio", { name }) as HTMLInputElement;

describe("Composer projects", () => {
  it("shows each project with its face, the one its workspaces carry everywhere", async () => {
    await renderApp(<Harness initial={[demo, api]} />);
    const radio = screen.getByRole("radio", { name: "api" });
    expect(radio.closest("label")?.querySelector("[title='api']")?.textContent).toBe("AP");
  });

  it("offers to add a project when there are none, and that opens the Projects dialog", async () => {
    await renderApp(<Harness initial={[]} />);

    expect(screen.getByText(/No projects yet/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Add a project" }));

    const dialog = await screen.findByRole("dialog", { name: "Projects" });
    expect(within(dialog).getByLabelText("Name")).toBeDefined();
  });

  it("shows the Projects control in the options row with no projects, and after the project radios when there are some", async () => {
    const { unmount } = await renderApp(<Harness initial={[]} />);
    expect(screen.getByRole("button", { name: "Projects" })).toBeDefined();
    unmount();

    await renderApp(<Harness initial={[demo]} />);
    const radios = screen.getByRole("radiogroup", { name: "Project" });
    const control = screen.getByRole("button", { name: "Projects" });
    expect(radios.compareDocumentPosition(control) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(control);
    expect(await screen.findByRole("dialog", { name: "Projects" })).toBeDefined();
  });

  it("selects a project once it is added and arrives in the settings", async () => {
    mockFetch(json(201, { id: "p9" }));
    await renderApp(<Harness initial={[demo]} />);
    expect((screen.getByRole("radio", { name: "demo" }) as HTMLInputElement).checked).toBe(true);

    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    const dialog = await screen.findByRole("dialog", { name: "Projects" });
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "api" } });
    fireEvent.change(within(dialog).getByLabelText("Repo URL"), { target: { value: "git@github.com:o/api.git" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add" }));
    await waitFor(() => expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe(""));

    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Settings arrive" }));

    expect((screen.getByRole("radio", { name: "api" }) as HTMLInputElement).checked).toBe(true);
    expect((screen.getByRole("radio", { name: "demo" }) as HTMLInputElement).checked).toBe(false);
  });

  it("does not start a workspace when a project is added", async () => {
    const calls = mockFetch(json(201, { id: "p9" }));
    await renderApp(<Harness initial={[demo]} />);
    fireEvent.change(document.getElementById("task") as HTMLTextAreaElement, { target: { value: "Fix it" } });

    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    const dialog = await screen.findByRole("dialog", { name: "Projects" });
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "api" } });
    fireEvent.change(within(dialog).getByLabelText("Repo URL"), { target: { value: "/srv/api.git" } });
    fireEvent.submit(within(dialog).getByLabelText("Name"));

    await waitFor(() => expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe(""));
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(calls.map((c) => c.url)).toEqual(["/api/projects"]);
    expect(screen.queryByText(/^Making /)).toBeNull();
  });

  it("keeps the bar's options row open while the Projects dialog is up", async () => {
    function Bar() {
      const launch = useCreateWorkspace();
      return <Composer mode="bar" id="bar" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Clear" />;
    }
    await renderApp(<Bar />);
    fireEvent.focus(document.getElementById("bar") as HTMLTextAreaElement);
    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    const dialog = await screen.findByRole("dialog", { name: "Projects" });

    fireEvent.focus(within(dialog).getByLabelText("Name"));
    fireEvent.blur(document.getElementById("bar") as HTMLTextAreaElement, { relatedTarget: within(dialog).getByLabelText("Name") });

    expect(screen.getByRole("button", { name: "Projects", hidden: true })).toBeDefined();
  });
});

describe("Composer flow palette", () => {
  it("keeps the board's classes on the open box when it has no look", async () => {
    const skill = { id: "weekly-deps", name: "weekly-deps", description: "Bump every dependency.", digest: "a".repeat(64), size: 10, files: 1 };
    const other = { ...skill, id: "tidy-up", name: "tidy-up", description: "Tidy the repo." };
    function Bar() {
      const launch = useCreateWorkspace();
      return (
        <Composer mode="bar" id="bar" projects={[demo, api]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Clear" settings={settings({ skills: { [skill.id]: skill, [other.id]: other } })} />
      );
    }
    fakeDaemon({ "/api/machines": () => json(200, { me: "me", machines: [{ id: "m2", name: "laptop", online: true }] }) });
    await renderApp(<Bar />);
    const box = document.getElementById("bar") as HTMLTextAreaElement;
    fireEvent.focus(box);
    fireEvent.change(box, { target: { value: "/" } });
    const listbox = screen.getByRole("listbox", { name: "Skills" });
    const row = screen.getByRole("button", { name: "Projects" }).parentElement!;
    const chip = radio("demo").closest("label")!;
    expect(listbox.className).toBe("max-h-64 overflow-y-auto border-t border-neutral-800 py-1");
    const [first, second] = within(listbox).getAllByRole("option");
    expect(first.className).toBe("flex cursor-pointer items-baseline gap-3 px-4 py-1.5 text-sm bg-neutral-800");
    expect(second.className).toBe("flex cursor-pointer items-baseline gap-3 px-4 py-1.5 text-sm hover:bg-neutral-800/60");
    expect(listbox.querySelector("code")?.className).toBe("shrink-0 font-mono text-emerald-300");
    expect(listbox.querySelector("span")?.className).toBe("min-w-0 truncate text-neutral-400");
    expect(row.className).toBe("flex flex-wrap items-center gap-x-3 gap-y-2 border-t border-neutral-800 px-3 py-2.5 text-xs text-neutral-400");
    expect(chip.className).toBe(
      "flex cursor-pointer items-center gap-1.5 rounded-full border py-1 pr-2.5 pl-1 font-medium has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-neutral-400 border-neutral-300 bg-neutral-100 text-neutral-900",
    );
    expect(screen.getByRole("button", { name: "Projects" }).className).toBe("rounded-full border border-dashed border-neutral-700 px-2.5 py-1 text-neutral-400 hover:border-neutral-500 hover:text-neutral-200");
    expect(screen.getByRole("textbox", { name: "Base" }).className).toBe(inlineField);
    expect(screen.getByRole("combobox", { name: "Model" }).className).toBe(`${inlineField} [&::-webkit-calendar-picker-indicator]:hidden`);
    expect(row.querySelector("kbd")?.className).toBe("rounded border border-neutral-700 px-1.5 py-0.5 text-[10px] text-neutral-500 pointer-coarse:hidden");
    expect(screen.getByRole("button", { name: "Start" }).className).toBe(`${primaryButton} px-3 py-1`);
    expect(radio("api").closest("label")!.className).toBe(
      "flex cursor-pointer items-center gap-1.5 rounded-full border py-1 pr-2.5 pl-1 font-medium has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-neutral-400 border-neutral-700 text-neutral-300 hover:border-neutral-500",
    );
    expect((await screen.findByRole("combobox", { name: "Machine" })).className).toBe(`${inlineField} font-sans`);
  });
});

describe("Composer bar on a phone", () => {
  function Bar() {
    const launch = useCreateWorkspace();
    return <Composer mode="bar" id="bar" projects={[demo, api]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Clear" />;
  }
  const barBox = () => document.getElementById("bar") as HTMLTextAreaElement;
  const chip = (name: string) => radio(name).closest("label") as HTMLLabelElement;

  function tap(target: Element) {
    fireEvent.pointerDown(target);
    fireEvent.blur(barBox(), { relatedTarget: null });
    fireEvent.click(target);
  }

  it("chooses a tapped project chip and stays open, with no task typed", async () => {
    await renderApp(<Bar />);
    fireEvent.focus(barBox());
    expect(radio("demo").checked).toBe(true);

    tap(chip("api"));

    expect(radio("api").checked).toBe(true);
    expect(radio("demo").checked).toBe(false);
    expect(screen.getByRole("radiogroup", { name: "Project" })).toBeDefined();
  });

  it("opens the Projects dialog from a tapped Projects button and stays open, with no task typed", async () => {
    await renderApp(<Bar />);
    fireEvent.focus(barBox());

    tap(screen.getByRole("button", { name: "Projects" }));

    expect(await screen.findByRole("dialog", { name: "Projects" })).toBeDefined();
    expect(screen.getByRole("radiogroup", { name: "Project", hidden: true })).toBeDefined();
  });

  it("closes on a tap outside the bar with no task typed", async () => {
    await renderApp(<Bar />);
    act(() => barBox().focus());
    expect(document.activeElement).toBe(barBox());

    tap(document.body);

    expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();
  });

  it("closes on a tap outside the bar after a chip was tapped, with focus already gone", async () => {
    await renderApp(<Bar />);
    fireEvent.focus(barBox());
    tap(chip("api"));
    expect(screen.getByRole("radiogroup", { name: "Project" })).toBeDefined();

    fireEvent.pointerDown(document.body);
    fireEvent.click(document.body);

    expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();
  });

  it("stays open on a press outside that leaves focus in the task box, such as a scroll of the Board", async () => {
    await renderApp(<Bar />);
    act(() => barBox().focus());

    fireEvent.pointerDown(document.body);
    fireEvent.pointerCancel(document.body);

    expect(document.activeElement).toBe(barBox());
    expect(screen.getByRole("radiogroup", { name: "Project" })).toBeDefined();
  });

  it("closes when focus moves to a control outside the bar, even during a press inside it", async () => {
    const elsewhere = document.body.appendChild(document.createElement("button"));
    try {
      await renderApp(<Bar />);
      fireEvent.focus(barBox());
      fireEvent.pointerDown(chip("api"));

      fireEvent.blur(barBox(), { relatedTarget: elsewhere });

      expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();
    } finally {
      elsewhere.remove();
    }
  });

  it("closes on a later blur to nothing after a press inside ended with focus moved outside the bar", async () => {
    const elsewhere = document.body.appendChild(document.createElement("button"));
    try {
      await renderApp(<Bar />);
      fireEvent.focus(barBox());
      fireEvent.pointerDown(chip("api"));
      fireEvent.blur(barBox(), { relatedTarget: elsewhere });
      expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();

      fireEvent.focus(barBox());
      expect(screen.getByRole("radiogroup", { name: "Project" })).toBeDefined();
      fireEvent.blur(barBox(), { relatedTarget: null });

      expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();
    } finally {
      elsewhere.remove();
    }
  });

  it("closes on a blur to nothing once a press inside has finished with its click", async () => {
    await renderApp(<Bar />);
    fireEvent.focus(barBox());
    fireEvent.pointerDown(barBox());
    fireEvent.click(barBox());

    fireEvent.blur(barBox(), { relatedTarget: null });

    expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();
  });

  it("closes on a blur to nothing once a press inside was cancelled", async () => {
    await renderApp(<Bar />);
    fireEvent.focus(barBox());
    fireEvent.pointerDown(chip("api"));
    fireEvent.pointerCancel(chip("api"));

    fireEvent.blur(barBox(), { relatedTarget: null });

    expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();
  });

  it("closes on Escape in an empty bar, even after a press inside it", async () => {
    await renderApp(<Bar />);
    act(() => barBox().focus());
    fireEvent.pointerDown(barBox());
    expect(screen.getByRole("radiogroup", { name: "Project" })).toBeDefined();

    fireEvent.keyDown(barBox(), { key: "Escape" });

    expect(screen.queryByRole("radiogroup", { name: "Project" })).toBeNull();
  });
});

describe("Composer base", () => {
  it("starts from the repo's default branch: the base starts empty, reads default branch, and Start needs no base", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness initial={[demo]} />);
    const base = screen.getByLabelText("Base") as HTMLInputElement;
    expect(base.value).toBe("");
    expect(base.placeholder).toBe("default branch");
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    expect(calls[0].body).toMatchObject({ project: "p1", base: "" });
  });

  it("sends a base that was typed", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness initial={[demo]} />);
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: " develop " } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    expect(calls[0].body).toMatchObject({ base: "develop" });
  });
});

describe("Composer draft", () => {
  function Trip({ initial, shared = false }: { initial: Project[]; shared?: boolean }) {
    const path = useRouterState({ select: (s) => s.location.pathname });
    const held = useCreateWorkspace();
    const [projects, setProjects] = useState(initial);
    return (
      <FactoryContext.Provider value={{}}>
        <output aria-label="Path">{path}</output>
        <button type="button" onClick={() => setProjects([...initial, api])}>
          Settings arrive
        </button>
        {path === "/" ? (
          <>
            <Link to="/settings/$category" params={{ category: "projects" }}>
              Settings
            </Link>
            <Harness initial={projects} shared={shared ? held : undefined} />
          </>
        ) : (
          <>
            <Link to="/">Back</Link>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </>
        )}
      </FactoryContext.Provider>
    );
  }
  const path = () => screen.getByRole("status", { name: "Path" }).textContent;

  it("keeps a typed task and a chosen project through a trip to /settings/projects and back", async () => {
    mockFetch();
    await renderApp(<Trip initial={[demo, api]} />);
    fireEvent.change(taskBox(), { target: { value: "Fix the login redirect" } });
    fireEvent.click(radio("api"));
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: "develop" } });

    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    expect(document.getElementById("task")).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("Fix the login redirect");
    expect(radio("api").checked).toBe(true);
    expect(radio("demo").checked).toBe(false);
    expect((screen.getByLabelText("Base") as HTMLInputElement).value).toBe("develop");
  });

  it("forgets the draft when the box leaves with a start in flight, so coming back cannot send it again", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>(() => {})),
    );
    await renderApp(<Trip initial={[demo]} />);
    fireEvent.change(taskBox(), { target: { value: "Fix the login redirect" } });
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });
    await waitFor(() => expect(screen.getByRole("button", { name: /^Start/ }).hasAttribute("disabled")).toBe(true));

    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("");
  });

  it("forgets the draft when the box leaves with a split start in flight", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>(() => {})),
    );
    await renderApp(<Trip initial={[demo]} />);
    fireEvent.change(taskBox(), { target: { value: "- Fix the footer\n- Tidy the readme" } });
    fireEvent.click(screen.getByRole("button", { name: "Split into 2 tasks" }));
    fireEvent.click(screen.getByRole("button", { name: "Start 2" }));
    await waitFor(() => expect(screen.getByRole("button", { name: /^Start/ }).hasAttribute("disabled")).toBe(true));

    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("");
  });

  it("forgets the draft when the box leaves after its workspace was made and its session did not start", async () => {
    mockFetch(json(201, { id: "w9" }), json(500, { error: "the agent did not start" }));
    await renderApp(<Trip initial={[demo]} />);
    fireEvent.change(taskBox(), { target: { value: "Fix the login redirect" } });
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });
    await screen.findByText(/The workspace was made, but its session did not start/);

    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("");
  });

  it("keeps a task typed after a start in the same box, without leaving, through a trip", async () => {
    mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Trip initial={[demo]} />);
    fireEvent.change(taskBox(), { target: { value: "First task" } });
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });
    await waitFor(() => expect(taskBox().value).toBe(""));
    fireEvent.change(taskBox(), { target: { value: "Second task, not sent" } });

    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("Second task, not sent");
  });

  it("keeps a new unsent draft through a trip when a create held above the box succeeded before", async () => {
    mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Trip initial={[demo]} shared />);
    fireEvent.change(taskBox(), { target: { value: "First task" } });
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });
    await waitFor(() => expect(taskBox().value).toBe(""));
    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    fireEvent.change(taskBox(), { target: { value: "Second task, not sent" } });
    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("Second task, not sent");
  });

  it("keeps an unsent draft that a refused start left in the box", async () => {
    mockFetch(json(400, { error: "the base does not exist" }));
    await renderApp(<Trip initial={[demo]} />);
    fireEvent.change(taskBox(), { target: { value: "Fix the login redirect" } });
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });
    expect((await screen.findByRole("alert")).textContent).toContain("the base does not exist");

    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(taskBox().value).toBe("Fix the login redirect");
  });

  it("chooses a project added in Settings when the box is back and the project has arrived", async () => {
    mockFetch(json(201, { id: "p9" }));
    await renderApp(<Trip initial={[demo]} />);
    expect(radio("demo").checked).toBe(true);

    fireEvent.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(path()).toBe("/settings/projects"));
    fireEvent.click(screen.getByRole("button", { name: "Add project" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "api" } });
    fireEvent.change(screen.getByLabelText("Repo URL"), { target: { value: "git@github.com:o/api.git" } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add project" })).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Settings arrive" }));
    fireEvent.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(path()).toBe("/"));

    expect(radio("api").checked).toBe(true);
    expect(radio("demo").checked).toBe(false);
  });

  it("clears the draft when a task starts, so the next opening is empty", async () => {
    mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const created = vi.fn();
    function Probe() {
      return <output aria-label="Kept">{useComposerDraft("task")[0].task}</output>;
    }
    await renderApp(
      <>
        <Probe />
        <Harness initial={[demo]} onCreated={created} />
      </>,
    );
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    expect(screen.getByRole("status", { name: "Kept" }).textContent).toBe("Fix it");
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });

    await waitFor(() => expect(created).toHaveBeenCalledWith("s9", null));
    expect(screen.getByRole("status", { name: "Kept" }).textContent).toBe("");
    expect(taskBox().value).toBe("");
  });

  it("clears the whole draft when a task starts: project, base, model and machine go back with the task", async () => {
    mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<Harness initial={[demo, api]} onCreated={created} />);
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    fireEvent.click(radio("api"));
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: "develop" } });
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "sonnet" } });
    fireEvent.keyDown(taskBox(), { key: "Enter", metaKey: true });

    await waitFor(() => expect(created).toHaveBeenCalled());
    expect(radio("demo").checked).toBe(true);
    expect(radio("api").checked).toBe(false);
    expect((screen.getByLabelText("Base") as HTMLInputElement).value).toBe("");
    expect((screen.getByLabelText("Model") as HTMLInputElement).value).toBe("opus");
    expect(taskBox().value).toBe("");
  });

  it("keeps its project and base when it resets in place after a split started every item, with only the task and name cleared", async () => {
    mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }), json(201, { id: "w2" }), json(201, { id: "s2" }));
    await renderApp(<Harness initial={[demo, api]} />);
    fireEvent.change(taskBox(), { target: { value: "- Fix the footer\n- Tidy the readme" } });
    fireEvent.click(radio("api"));
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: "develop" } });
    fireEvent.click(screen.getByRole("button", { name: "Split into 2 tasks" }));
    fireEvent.click(screen.getByRole("button", { name: "Start 2" }));

    await waitFor(() => expect(taskBox().value).toBe(""));
    expect(screen.queryByRole("button", { name: "Start 2" })).toBeNull();
    expect(radio("api").checked).toBe(true);
    expect((screen.getByLabelText("Base") as HTMLInputElement).value).toBe("develop");
  });

  it("clears the draft when a split task has started every item, even though the page handles done itself", async () => {
    mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }), json(201, { id: "w2" }), json(201, { id: "s2" }));
    const done = vi.fn();
    function Probe() {
      return <output aria-label="Kept">{useComposerDraft("task")[0].task}</output>;
    }
    await renderApp(
      <>
        <Probe />
        <Harness initial={[demo]} onDone={done} />
      </>,
    );
    fireEvent.change(taskBox(), { target: { value: "- Fix the footer\n- Tidy the readme" } });
    fireEvent.click(screen.getByRole("button", { name: "Split into 2 tasks" }));
    fireEvent.click(screen.getByRole("button", { name: "Start 2" }));

    await waitFor(() => expect(done).toHaveBeenCalled());
    expect(screen.getByRole("status", { name: "Kept" }).textContent).toBe("");
  });

  it("opens on a task it is given, over nothing kept, and keeps what is typed after", async () => {
    function Open({ task }: { task?: string }) {
      const launch = useCreateWorkspace();
      return <Composer mode="page" id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" initialTask={task} />;
    }
    function Away() {
      const [shown, setShown] = useState(true);
      const [back, setBack] = useState(false);
      return (
        <>
          <button onClick={() => (setShown(false), setBack(true))}>Leave</button>
          <button onClick={() => setShown(true)}>Return</button>
          {shown && <Open task={back ? undefined : "fix auth"} />}
        </>
      );
    }
    await renderApp(<Away />);
    expect(taskBox().value).toBe("fix auth");
    fireEvent.change(taskBox(), { target: { value: "fix auth now" } });
    fireEvent.click(screen.getByRole("button", { name: "Leave" }));
    expect(document.getElementById("task")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Return" }));
    expect(taskBox().value).toBe("fix auth now");
  });
});

describe("Composer repeat", () => {
  it("offers no Repeat unless it is schedulable: the box starts a task now, with Start", async () => {
    await renderApp(<Harness initial={[demo]} />);
    fireEvent.change(taskBox(), { target: { value: "Bump the deps" } });
    expect(screen.queryByLabelText("Repeat")).toBeNull();
    expect(screen.queryByLabelText("Time")).toBeNull();
    expect(screen.getByRole("button", { name: "Start" })).toBeDefined();
    expect(screen.queryByRole("button", { name: "Schedule" })).toBeNull();
  });
});

describe("Composer attachments", () => {
  const mount = (extra: Partial<ComponentProps<typeof Composer>> = {}) => {
    function Box() {
      const launch = useCreateWorkspace();
      return <Composer mode="page" id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" {...extra} />;
    }
    return renderApp(<Box />);
  };

  it("shows the chips of the files it is given to open with", async () => {
    mockFetch();
    await mount({ attachable: true, initialFiles: [new File(["a"], "shared.txt")] });
    expect(screen.getByRole("list", { name: "Attached files" }).textContent).toContain("shared.txt");
  });

  it("shows no Attach files control and ignores a pasted file without attachable", async () => {
    mockFetch();
    await mount({ initialFiles: [new File(["a"], "shared.txt")] });
    expect(screen.queryByLabelText("Attach files")).toBeNull();
    expect(screen.queryByRole("list", { name: "Attached files" })).toBeNull();
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: { files: [new File(["a"], "a.png", { type: "image/png" })], getData: () => "" } });
    expect(taskBox().dispatchEvent(event)).toBe(true);
    expect(screen.queryByRole("list", { name: "Attached files" })).toBeNull();
  });
});

describe("Composer on Vims", () => {
  const shop = { id: "p1", name: "shop", repo: "https://github.com/o/shop" };
  const held = (vims: boolean | null) => ({ logins: [], skill: false, default: null, gateway: null, vims });
  const shared = (template: string) =>
    settings({
      projects: [shop],
      host: { vims: { kind: "vims", login: "", vcpu_limit: 8 } },
      project_host: { p1: { kind: "vims", on: false, paused: false, login: "", template, gate_template: "" } },
    });
  function OnVims({ shown, has, onDone }: { shown: ReturnType<typeof settings>; has: ReturnType<typeof held> | undefined; onDone?: () => void }) {
    const launch = useCreateWorkspace();
    return <Composer mode="page" id="task" projects={[shop]} workspaces={[]} launch={launch} onCreated={() => {}} onDone={onDone} doneLabel="Close" settings={shown} held={has} />;
  }
  const machine = () => screen.queryByRole("combobox", { name: "Machine" });

  it("offers on: Vims when the machine holds the token, the project has a template and its repo is on GitHub, even with no other machine", async () => {
    mockFetch();
    await renderApp(<OnVims shown={shared("tpl")} has={held(true)} />);
    const select = await screen.findByRole("combobox", { name: "Machine" });
    expect(within(select).getByRole("option", { name: "Vims" })).toBeDefined();
    expect(within(select).queryByRole("option", { name: "let Foundry choose" })).toBeNull();
  });

  it("offers no Vims without the vims token, or without a template", async () => {
    mockFetch();
    for (const [shown, has] of [
      [shared("tpl"), held(false)],
      [shared("tpl"), held(null)],
      [shared("tpl"), undefined],
      [shared(""), held(true)],
    ] as const) {
      const view = await renderApp(<OnVims shown={shown} has={has} />);
      await waitFor(() => expect(screen.getByText("on this machine")).toBeDefined());
      expect(machine()).toBeNull();
      view.unmount();
    }
  });

  it("creates the workspace with machine vims, the model and the prompt, and starts no session", async () => {
    const calls = mockFetch(json(201, { id: "w9" }));
    await renderApp(<OnVims shown={shared("tpl")} has={held(true)} />);
    fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: "vims" } });
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    expect(calls[0].url).toBe("/api/workspaces");
    expect(calls[0].body).toMatchObject({ project: "p1", machine: "vims", prompt: "Fix it" });
    expect((calls[0].body as { model: string }).model).not.toBe("");
    await new Promise((r) => setTimeout(r, 50));
    expect(calls).toHaveLength(1);
  });

  it("keeps the create's warning and error on screen until Close, and closes on Close", async () => {
    for (const [answer, said] of [
      [{ id: "w9", warning: "the template is slow" }, "the template is slow"],
      [{ id: "w9", error: "the first prompt was not sent" }, "the first prompt was not sent"],
      [{ id: "w9", error: "the first prompt was not sent", warning: "the template is slow" }, "the first prompt was not sent the template is slow"],
    ] as const) {
      mockFetch(json(201, answer));
      const onDone = vi.fn();
      const view = await renderApp(<OnVims shown={shared("tpl")} has={held(true)} onDone={onDone} />);
      fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: "vims" } });
      fireEvent.change(taskBox(), { target: { value: "Fix it" } });
      fireEvent.click(screen.getByRole("button", { name: "Start" }));
      expect((await screen.findByRole("status")).textContent).toContain(said);
      await new Promise((r) => setTimeout(r, 50));
      expect(onDone).not.toHaveBeenCalled();
      fireEvent.click(within(screen.getByRole("status")).getByRole("button", { name: "Close" }));
      expect(onDone).toHaveBeenCalledTimes(1);
      view.unmount();
    }
  });

  it("closes at once when the create says nothing more", async () => {
    mockFetch(json(201, { id: "w9" }));
    const onDone = vi.fn();
    await renderApp(<OnVims shown={shared("tpl")} has={held(true)} onDone={onDone} />);
    fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: "vims" } });
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
  });

  it("disables Start and asks for a machine when files are attached and Vims is chosen", async () => {
    mockFetch();
    function WithFile() {
      const launch = useCreateWorkspace();
      return <Composer mode="page" id="task" projects={[shop]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={shared("tpl")} held={held(true)} attachable initialFiles={[new File(["a"], "a.txt")]} />;
    }
    await renderApp(<WithFile />);
    fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: "vims" } });
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    expect((screen.getByRole("button", { name: "Start" }) as HTMLButtonElement).disabled).toBe(true);
    expect(screen.getByText("Pick a machine to send files with the task")).toBeDefined();
  });

  it("sends no machine vims when the draft holds vims on a machine without the vims token", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(200, { session: "s9" }));
    function Losing() {
      const [has, setHas] = useState(held(true));
      return (
        <>
          <button type="button" onClick={() => setHas(held(false))}>
            Lose the token
          </button>
          <OnVims shown={shared("tpl")} has={has} />
        </>
      );
    }
    await renderApp(<Losing />);
    fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: "vims" } });
    fireEvent.click(screen.getByRole("button", { name: "Lose the token" }));
    fireEvent.change(taskBox(), { target: { value: "Fix it" } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    expect(calls[0].body).not.toHaveProperty("machine", "vims");
  });
});

describe("Composer skill suggestions", () => {
  const skill = (name: string, description: string) => ({ id: name, name, description, digest: "a".repeat(64), size: 10, files: 1 });
  const library = settings({
    skills: Object.fromEntries(
      [skill("weekly-deps", "Bump every dependency.\nThen open a PR."), skill("release-notes", "Write the release notes"), skill("deps-audit", "Audit dependencies")].map((s) => [s.id, s]),
    ),
  });
  function WithSkills({ shared = library, onCreated = () => {} }: { shared?: ReturnType<typeof settings>; onCreated?: (session: string) => void }) {
    const launch = useCreateWorkspace();
    return <Composer mode="page" id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={onCreated} doneLabel="Close" settings={shared} />;
  }
  const type = (value: string) => fireEvent.change(taskBox(), { target: { value } });
  const options = () => within(screen.getByRole("listbox", { name: "Skills" })).getAllByRole("option");
  const optionNames = () => options().map((o) => o.querySelector("code")?.textContent);

  it("lists the fleet's skills, each with its command and the first line of its description, when the task is a slash", async () => {
    await renderApp(<WithSkills />);
    expect(screen.queryByRole("listbox", { name: "Skills" })).toBeNull();

    type("/");

    expect(optionNames()).toEqual(["/foundry:deps-audit", "/foundry:release-notes", "/foundry:weekly-deps"]);
    expect(options()[2]!.textContent).toContain("Bump every dependency.");
    expect(options()[2]!.textContent).not.toContain("Then open a PR.");
    expect(options()[0]!.getAttribute("aria-selected")).toBe("true");
    expect(taskBox().getAttribute("aria-activedescendant")).toBe(options()[0]!.id);
  });

  it("narrows the list as the name is typed and closes it once the command is followed by a space", async () => {
    await renderApp(<WithSkills />);

    type("/dep");
    expect(optionNames()).toEqual(["/foundry:deps-audit", "/foundry:weekly-deps"]);
    type("/wee");
    expect(optionNames()).toEqual(["/foundry:weekly-deps"]);
    type("/weekly-deps now");
    expect(screen.queryByRole("listbox", { name: "Skills" })).toBeNull();
    expect(taskBox().hasAttribute("aria-activedescendant")).toBe(false);
  });

  it("completes the highlighted skill on Tab, keeping the box focused and ready for its arguments", async () => {
    await renderApp(<WithSkills />);
    taskBox().focus();
    type("/wee");

    fireEvent.keyDown(taskBox(), { key: "Tab" });

    expect(taskBox().value).toBe("/foundry:weekly-deps ");
    expect(document.activeElement).toBe(taskBox());
    expect(screen.queryByRole("listbox", { name: "Skills" })).toBeNull();
  });

  it("moves the highlight with the arrow keys and completes it on Enter without starting the task", async () => {
    const calls = mockFetch();
    await renderApp(<WithSkills />);
    type("/");

    fireEvent.keyDown(taskBox(), { key: "ArrowDown" });
    fireEvent.keyDown(taskBox(), { key: "ArrowDown" });
    fireEvent.keyDown(taskBox(), { key: "ArrowDown" });
    expect(options()[0]!.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(taskBox(), { key: "ArrowUp" });
    expect(options()[2]!.getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(taskBox(), { key: "ArrowUp" });
    expect(options()[1]!.getAttribute("aria-selected")).toBe("true");

    fireEvent.keyDown(taskBox(), { key: "Enter" });

    expect(taskBox().value).toBe("/foundry:release-notes ");
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);
  });

  it("still starts the task on ⌘ or Ctrl+Enter while the list shows, and leaves Shift+Enter to the box", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<WithSkills onCreated={created} />);
    type("/wee");

    fireEvent.keyDown(taskBox(), { key: "Enter", shiftKey: true });
    expect(taskBox().value).toBe("/wee");
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);

    fireEvent.keyDown(taskBox(), { key: "Enter", ctrlKey: true });

    await waitFor(() => expect(created).toHaveBeenCalledWith("s9", null));
    expect(calls[1]).toEqual({ url: "/api/workspaces/w9/sessions", method: "POST", body: { model: "opus", prompt: "/wee" } });
  });

  it("completes a skill that is clicked", async () => {
    await renderApp(<WithSkills />);
    type("/");

    fireEvent.click(screen.getByRole("option", { name: /release-notes/ }));

    expect(taskBox().value).toBe("/foundry:release-notes ");
    expect(document.activeElement).toBe(taskBox());
  });

  it("hides the list on Escape, keeps the text, and shows it again when the text changes", async () => {
    await renderApp(<WithSkills />);
    type("/de");

    fireEvent.keyDown(taskBox(), { key: "Escape" });
    expect(screen.queryByRole("listbox", { name: "Skills" })).toBeNull();
    expect(taskBox().value).toBe("/de");

    fireEvent.keyDown(taskBox(), { key: "Tab" });
    expect(taskBox().value).toBe("/de");

    type("/dep");
    expect(optionNames()).toEqual(["/foundry:deps-audit", "/foundry:weekly-deps"]);
  });

  it("starts the session with the completed command as its first prompt", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<WithSkills onCreated={created} />);
    type("/wee");
    fireEvent.keyDown(taskBox(), { key: "Tab" });
    type(`${taskBox().value}bump everything`);

    fireEvent.click(screen.getByRole("button", { name: "Start" }));

    await waitFor(() => expect(created).toHaveBeenCalledWith("s9", null));
    expect(calls[1]).toEqual({ url: "/api/workspaces/w9/sessions", method: "POST", body: { model: "opus", prompt: "/foundry:weekly-deps bump everything" } });
  });

  it("lists nothing when the fleet has no skills", async () => {
    await renderApp(<WithSkills shared={settings()} />);
    type("/");
    expect(screen.queryByRole("listbox", { name: "Skills" })).toBeNull();
  });
});
