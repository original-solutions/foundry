import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState, type ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useComposerDraft } from "./composerDraft";
import { emptyState, fleet } from "./fleet";
import { ANTIGRAVITY_SINCE } from "./generated/limits";
import type { AgentHeld } from "./generated/wire";
import { field, fieldLook, inlineField } from "./Modal";
import { NewTask, useNewTask } from "./NewTask";
import { ME, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, renderApp, withFleet, type Call } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

function pickModel(model: string) {
  fireEvent.click(screen.getByRole("button", { name: /^Model / }));
  fireEvent.click(within(within(screen.getByTestId("model-picker-popover")).getByRole("group", { name: "Models" })).getByRole("button", { name: model }));
}

const projects = [...settings().projects, { id: "p2", name: "other", repo: "/tmp/other.git" }];
const open = fleet(
  [workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "idle", { model: "haiku-test" })],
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

describe("NewTask", () => {
  it("is the task box, open: the task names the workspace, Cmd+Enter makes it and starts Claude on it, then closes and hands over the session", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);

    const dialog = await show();
    expect(document.activeElement).toBe(taskBox(dialog));
    fireEvent.change(taskBox(dialog), { target: { value: "Add search to the board." } });
    expect(within(dialog).getByLabelText("Branch").textContent).toBe("add-search-to-the-board");
    fireEvent.click(within(dialog).getByRole("radio", { name: "other" }));
    fireEvent.keyDown(taskBox(dialog), { key: "Enter", metaKey: true });

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0]).toEqual({ url: "/api/workspaces", method: "POST", body: { project: "p2", base: "", name: "add search to the board" } });
    expect(calls[1]).toEqual({ url: "/api/workspaces/w9/sessions", method: "POST", body: { model: "opus", effort: "high", prompt: "Add search to the board." } });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(created).toHaveBeenCalledWith("s9");
  });

  it("starts on Cmd+Enter from the other fields too, since the hint beside Start promises it", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness onCreated={() => {}} />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Add search to the board." } });
    fireEvent.keyDown(within(dialog).getByLabelText("Base"), { key: "Enter", metaKey: true });
    await waitFor(() => expect(calls).toHaveLength(2));
  });

  describe("what it keeps", () => {
    function TwoWays() {
      const [shown, setShown] = useState(false);
      const [machine, setMachine] = useState<string | undefined>(undefined);
      return (
        <>
          <button type="button" onClick={() => (setMachine("m2"), setShown(true))}>
            Open on m2
          </button>
          <button type="button" onClick={() => (setMachine(undefined), setShown(true))}>
            Open plain
          </button>
          <output aria-label="Machine">{String(useComposerDraft("new-task")[0].machine)}</output>
          <NewTask projects={projects} workspaces={open} open={shown} onOpenChange={setShown} machine={machine} onCreated={() => {}} />
        </>
      );
    }

    it("opens on what it is given each time, not on the machine of the opening before", async () => {
      mockFetch();
      await renderApp(<TwoWays />);
      fireEvent.click(screen.getByRole("button", { name: "Open on m2" }));
      const dialog = await screen.findByRole("dialog", { name: "New task" });
      fireEvent.keyDown(dialog, { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

      fireEvent.click(screen.getByRole("button", { name: "Open plain" }));
      const plain = await screen.findByRole("dialog", { name: "New task" });
      fireEvent.change(taskBox(plain), { target: { value: "x" } });
      expect(screen.getByRole("status", { name: "Machine", hidden: true }).textContent).toBe("undefined");
    });

    it("opens empty after a task was typed and the dialog closed with Escape", async () => {
      await renderApp(<Harness />);
      let dialog = await show();
      fireEvent.change(taskBox(dialog), { target: { value: "abandoned" } });
      fireEvent.keyDown(dialog, { key: "Escape" });
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

      dialog = await show();
      expect(taskBox(dialog).value).toBe("");
    });

    it("opens empty after a split task started every item", async () => {
      mockFetch(json(201, { id: "w1" }), json(201, { id: "s1" }), json(201, { id: "w2" }), json(201, { id: "s2" }));
      await renderApp(<Harness />);
      let dialog = await show();
      fireEvent.change(taskBox(dialog), { target: { value: "- Fix the footer\n- Tidy the readme" } });
      fireEvent.click(within(dialog).getByRole("button", { name: "Split into 2 tasks" }));
      fireEvent.click(within(dialog).getByRole("button", { name: "Start 2" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

      dialog = await show();
      expect(taskBox(dialog).value).toBe("");
    });
  });

  it("hides its skill list on the first Escape and closes on the next", async () => {
    mockFetch();
    const held = { m1: { logins: [], skill: false, default: null, gateway: null, vims: null, hub: [{ name: "weekly-deps", description: "Bump every dependency" }] } };
    await renderApp(withFleet(<Harness />, { state: { ...emptyState, synced: true, held } }));
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "/wee" } });
    expect(within(dialog).getByRole("listbox", { name: "Skills" })).toBeDefined();

    fireEvent.keyDown(taskBox(dialog), { key: "Escape" });
    expect(screen.getByRole("dialog", { name: "New task" })).toBe(dialog);
    expect(within(dialog).queryByRole("listbox", { name: "Skills" })).toBeNull();
    expect(taskBox(dialog).value).toBe("/wee");

    fireEvent.keyDown(taskBox(dialog), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("opens on the task it is given, as typed in the jump palette", async () => {
    await renderApp(<Harness task="fix auth" />);

    const dialog = await show();
    expect(taskBox(dialog).value).toBe("fix auth");
    expect(within(dialog).getByLabelText("Branch").textContent).toBe("fix-auth");
  });

  it("says why Start is off while there is no task or name yet; a blank base starts from the default branch", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    const start = within(dialog).getByRole("button", { name: "Start" });
    expect(start.getAttribute("title")).toBe("Write a task, or name the workspace, to start");
    fireEvent.change(taskBox(dialog), { target: { value: "fix auth" } });
    expect(start.hasAttribute("title")).toBe(false);
    fireEvent.change(within(dialog).getByLabelText("Base"), { target: { value: " " } });
    expect(start.hasAttribute("title")).toBe(false);
    expect((start as HTMLButtonElement).disabled).toBe(false);
  });

  it("makes a workspace with Claude idle in it when no task is written and a name is", async () => {
    const calls = mockFetch(json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness />);

    const dialog = await show();
    const start = within(dialog).getByRole("button", { name: "Start" }) as HTMLButtonElement;
    expect(start.disabled).toBe(true);
    fireEvent.change(within(dialog).getByLabelText("Workspace name"), { target: { value: "e2e work" } });
    pickModel("sonnet");
    fireEvent.click(start);

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "e2e work" });
    expect(calls[1].body).toEqual({ model: "sonnet", effort: "high" });
  });

  it("offers the known models and a custom one in the model picker", async () => {
    await renderApp(<Harness />);

    const dialog = await show();
    fireEvent.click(within(dialog).getByRole("button", { name: "Model opus" }));
    const popover = screen.getByTestId("model-picker-popover");
    expect(within(within(popover).getByRole("group", { name: "Models" }).parentElement!).getAllByRole("button").map((b) => b.textContent)).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1", "Custom model…"]);
  });

  it("names no machine picker it cannot honour, and says where the task runs", async () => {
    await renderApp(<Harness />);

    const dialog = await show();
    expect(within(dialog).queryByLabelText("Machine")).toBeNull();
    expect(within(dialog).getByText(/on this machine/)).toBeDefined();
  });

  it("offers each other machine by name, an offline one shown but not pickable, and makes the workspace on the one picked", async () => {
    const machines = {
      me: ME,
      machines: [
        { id: ME, name: "studio", online: true },
        { id: "m2", name: "laptop", online: true },
        { id: "m3", name: "old mini", online: false },
      ],
    };
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) }, json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness />);

    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    expect(Array.from(machine.options).map((o) => [o.textContent, o.disabled])).toEqual([
      ["this machine", false],
      ["let Foundry choose", false],
      ["laptop", false],
      ["old mini (offline)", true],
    ]);
    expect(machine.value).toBe("");
    expect(within(dialog).queryByText(/on this machine/)).toBeNull();

    fireEvent.change(taskBox(dialog), { target: { value: "Far work" } });
    fireEvent.change(machine, { target: { value: "m2" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "far work", machine: "m2" });
    expect(calls[1]).toEqual({ url: "/api/workspaces/w9/sessions", method: "POST", body: { model: "opus", prompt: "Far work" } });
  });

  it("sends no machine after the machine picked is put back to this machine", async () => {
    const machines = { me: ME, machines: [{ id: ME, name: "studio", online: true }, { id: "m2", name: "laptop", online: true }] };
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) }, json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<Harness />);
    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(taskBox(dialog), { target: { value: "Near work" } });
    fireEvent.change(machine, { target: { value: "m2" } });
    fireEvent.change(machine, { target: { value: "" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "near work" });
    expect(Object.keys(calls[0].body as object)).not.toContain("machine");
  });

  function fleetOf(...answers: Response[]): Call[] {
    const machines = {
      me: ME,
      machines: [
        { id: ME, name: "studio", online: true },
        { id: "m2", name: "laptop", online: true },
      ],
    };
    return fakeDaemon({ "/api/machines": () => json(200, machines) }, ...answers).calls;
  }

  it("letting Foundry choose sends the model and task with the create, then starts the session where it was made", async () => {
    const calls = fleetOf(json(201, { id: "w9", machine: "m2" }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);

    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(taskBox(dialog), { target: { value: "Fix the footer." } });
    fireEvent.change(machine, { target: { value: "choose" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "fix the footer", machine: "choose", model: "opus", effort: "high", prompt: "Fix the footer." });
    expect(calls[1]).toEqual({ url: "/api/workspaces/w9/sessions", method: "POST", body: { model: "opus", prompt: "Fix the footer." } });
    await waitFor(() => expect(created).toHaveBeenCalledWith("s9"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it.each([
    ["the machine picked", "m2"],
    ["Foundry choosing, with each item's own prompt", "choose"],
  ])("starts each item of a split list on %s", async (_, picked) => {
    const placement = (prompt: string) => (picked === "choose" ? { machine: "choose", model: "opus", effort: "high", prompt } : { machine: picked });
    const calls = fleetOf(json(201, { id: "w7", machine: "m2" }), json(201, { id: "s7" }), json(201, { id: "w8", machine: "m2" }), json(201, { id: "s8" }));
    await renderApp(<Harness />);

    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(taskBox(dialog), { target: { value: "- Fix the footer\n- Tidy the README" } });
    fireEvent.change(machine, { target: { value: picked } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Split into 2 tasks" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Start 2" }));

    await waitFor(() => expect(calls).toHaveLength(4));
    expect(calls[0]).toEqual({ url: "/api/workspaces", method: "POST", body: { project: "p1", base: "", name: "fix the footer", ...placement("Fix the footer") } });
    expect(calls[2]).toEqual({ url: "/api/workspaces", method: "POST", body: { project: "p1", base: "", name: "tidy the readme", ...placement("Tidy the README") } });
  });

  it("opens set to the machine it was given, as the machines view asks for one", async () => {
    const calls = fleetOf(json(201, { id: "w9", machine: "m2" }), json(201, { id: "s9" }));
    await renderApp(<Harness machine="m2" />);

    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    expect(machine.value).toBe("m2");
    fireEvent.change(taskBox(dialog), { target: { value: "Far work" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(calls.length).toBeGreaterThan(0));
    expect(calls[0].body).toMatchObject({ name: "far work", machine: "m2" });
  });

  it("closes on a request that waits for a machine, starts no session, and asks for the waiting list again", async () => {
    const calls = fleetOf(json(202, { request: "r1", reasons: ["laptop: load 1.8 over limit 1.0"] }));
    const created = vi.fn();
    const { client } = await renderApp(<Harness onCreated={created} />);
    const refreshed = vi.spyOn(client, "invalidateQueries");

    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(taskBox(dialog), { target: { value: "Later work" } });
    fireEvent.change(machine, { target: { value: "choose" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls).toHaveLength(1);
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "later work", machine: "choose", model: "opus", effort: "high", prompt: "Later work" });
    expect(created).not.toHaveBeenCalled();
    expect(refreshed).toHaveBeenCalledWith({ queryKey: ["placements"] });
  });

  it("shows the warning of a machine picked over its limits and stays open on it", async () => {
    fleetOf(json(201, { id: "w9", warning: "laptop is over its limits: load 1.5 over limit 1.0" }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);

    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(taskBox(dialog), { target: { value: "Anyway" } });
    fireEvent.change(machine, { target: { value: "m2" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    expect(await within(dialog).findByText("laptop is over its limits: load 1.5 over limit 1.0")).toBeDefined();
    expect(created).toHaveBeenCalledWith("s9");
    expect(screen.getByRole("dialog")).toBeDefined();
  });

  it("still makes the workspace on this machine when the machine list cannot be read", async () => {
    const read = vi.fn(async () => json(500, { error: "store unreadable" }));
    vi.stubGlobal("fetch", read);
    await renderApp(<Harness />);

    const dialog = await show();
    await waitFor(() => expect(read).toHaveBeenCalledWith("/api/machines"));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(within(dialog).queryByLabelText("Machine")).toBeNull();
    expect(within(dialog).getByText(/on this machine/)).toBeDefined();
  });

  it("stays open with the daemon's words when the workspace is refused", async () => {
    mockFetch(json(400, { error: "no such branch dev" }));
    await renderApp(<Harness />);

    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    expect((await within(dialog).findByRole("alert")).textContent).toContain("no such branch dev");
    expect(screen.getByRole("dialog")).toBeDefined();
  });

  it("points at the project's repo, with Projects one click away, when git cannot fetch it", async () => {
    mockFetch(json(500, { error: "git fetch failed: fatal: '/nope.git' does not appear to be a git repository", reason: "git_fetch" }));
    await renderApp(<Harness />);

    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("does not appear to be a git repository");
    expect(alert.textContent).toMatch(/could not fetch the repo of/i);
    fireEvent.click(within(alert).getByRole("button", { name: "Projects" }));
    expect(await screen.findByRole("dialog", { name: "Projects" })).toBeDefined();
  });

  it("says a private repo needs a git login on the machine, since git's own words read the same as for a wrong address", async () => {
    mockFetch(json(500, { error: "git fetch failed: fatal: could not read Username for 'https://github.com': terminal prompts disabled", reason: "git_fetch" }));
    await renderApp(<Harness />);

    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("If the repo is private, git on this machine also needs a login that can read it, such as the one gh auth login makes.");
  });

  it("says to replace or clear the stored token when a fetch with one fails, not to log git in", async () => {
    mockFetch(json(500, { error: "git fetch failed: remote: HTTP Basic: Access denied\nFoundry used the stored token gitlab:alice.", reason: "git_fetch_token" }));
    await renderApp(<Harness />);

    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("Foundry used the stored token gitlab:alice.");
    expect(alert.textContent).toContain("If the host refused the stored token named above, store a new one on this machine with foundryd secret set <name>, or remove it with foundryd secret clear <name>.");
    expect(alert.textContent).not.toContain("gh auth login");
    fireEvent.click(within(alert).getByRole("button", { name: "Projects" }));
    expect(await screen.findByRole("dialog", { name: "Projects" })).toBeDefined();
  });

  it("points at the repo only when the daemon names the failure as a fetch, not when its words merely read like one", async () => {
    mockFetch(json(500, { error: "git fetch failed: fatal: '/nope.git' does not appear to be a git repository" }));
    await renderApp(<Harness />);

    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("does not appear to be a git repository");
    expect(alert.textContent).not.toMatch(/could not fetch the repo of/i);
  });

  it("stays open with the daemon's words when the workspace was made but its setup did not start, and still hands over the session", async () => {
    const said = "workspace w9 was made, but its setup could not be started: no holder";
    mockFetch(json(201, { id: "w9", error: said }), json(201, { id: "s9" }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);

    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));

    expect((await within(dialog).findByRole("status")).textContent).toBe(`${said}Close`);
    expect(created).toHaveBeenCalledWith("s9");
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("says the workspace was made when its session does not start, offers Close, and opens fresh after", async () => {
    mockFetch(json(201, { id: "w9" }), json(500, { error: "agent missing" }));
    await renderApp(<Harness />);

    let dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "x" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    const alert = await within(dialog).findByRole("alert");
    expect(alert.textContent).toContain("The workspace was made");
    expect((within(dialog).getByRole("button", { name: "Start" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    dialog = await show();
    expect(taskBox(dialog).value).toBe("");
    expect(within(dialog).queryByRole("alert")).toBeNull();
  });

  it("keeps a visible focus on every shared field look", () => {
    for (const look of [field, inlineField, fieldLook]) {
      const classes = look.split(" ");
      expect(classes).not.toContain("outline-none");
      expect(classes.some((c) => c.startsWith("focus:"))).toBe(true);
    }
  });
});

describe("NewTask repeat", () => {
  afterEach(() => vi.restoreAllMocks());

  const TUE_9AM_BRISBANE = Date.UTC(2026, 10, 30, 23, 0);
  const repeat = (dialog: HTMLElement) => within(dialog).getByLabelText("Repeat") as HTMLSelectElement;
  const choose = (dialog: HTMLElement, value: string) => fireEvent.change(repeat(dialog), { target: { value } });
  const button = (dialog: HTMLElement, name: string) => within(dialog).getByRole("button", { name }) as HTMLButtonElement;
  const inZone = (timeZone: string) => {
    const real = Intl.DateTimeFormat.prototype.resolvedOptions;
    vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockImplementation(function (this: Intl.DateTimeFormat) {
      return { ...real.call(this), timeZone };
    });
  };

  it("offers Don't repeat, Every day, Weekdays and Every week, and starts on Don't repeat, which starts the task now", async () => {
    await renderApp(<Harness />);
    const dialog = await show();
    expect(Array.from(repeat(dialog).options).map((o) => o.textContent)).toEqual(["Don't repeat", "Every day", "Weekdays", "Every week"]);
    expect(Array.from(repeat(dialog).selectedOptions).map((o) => o.textContent)).toEqual(["Don't repeat"]);
    expect(within(dialog).queryByLabelText("Time")).toBeNull();
    expect(within(dialog).queryByLabelText("Day")).toBeNull();
    expect(within(dialog).getByText(/on this machine/)).toBeDefined();
    expect(button(dialog, "Start")).toBeDefined();
  });

  it("opens on the repeat it is given, so a schedule picked in Settings arrives with its day and time set", async () => {
    await renderApp(<Harness repeat={{ every: "week", day: "wed", hour: 14, minute: 15 }} />);
    const dialog = await show();
    expect(Array.from(repeat(dialog).selectedOptions).map((o) => o.textContent)).toEqual(["Every week"]);
    expect((within(dialog).getByLabelText("Day") as HTMLSelectElement).value).toBe("wed");
    expect((within(dialog).getByLabelText("Time") as HTMLInputElement).value).toBe("14:15");
    expect(within(dialog).getByText("Runs on any machine with room")).toBeDefined();
    expect(button(dialog, "Schedule")).toBeDefined();
    expect(document.activeElement).toBe(taskBox(dialog));
  });

  it("asks for a time on Every day and Weekdays, and for a day as well on Every week, and the start reads Schedule", async () => {
    await renderApp(<Harness />);
    const dialog = await show();

    for (const every of ["day", "weekday"]) {
      choose(dialog, every);
      expect((within(dialog).getByLabelText("Time") as HTMLInputElement).value).toBe("09:00");
      expect(within(dialog).queryByLabelText("Day")).toBeNull();
      expect(within(dialog).queryByRole("button", { name: "Start" })).toBeNull();
      expect(button(dialog, "Schedule")).toBeDefined();
    }
    choose(dialog, "week");
    expect(within(dialog).getByLabelText("Time")).toBeDefined();
    const day = within(dialog).getByLabelText("Day") as HTMLSelectElement;
    expect(Array.from(day.options).map((o) => [o.value, o.textContent])).toEqual([
      ["mon", "Mon"],
      ["tue", "Tue"],
      ["wed", "Wed"],
      ["thu", "Thu"],
      ["fri", "Fri"],
      ["sat", "Sat"],
      ["sun", "Sun"],
    ]);

    choose(dialog, "");
    expect(within(dialog).queryByLabelText("Time")).toBeNull();
    expect(within(dialog).queryByLabelText("Day")).toBeNull();
    expect(button(dialog, "Start")).toBeDefined();
  });

  it("says a repeated task runs on any machine with room, in place of the one-machine line and of the machine picker", async () => {
    fakeDaemon({
      "/api/machines": () =>
        json(200, {
          me: ME,
          machines: [
            { id: ME, name: "studio", online: true },
            { id: "m2", name: "laptop", online: true },
          ],
        }),
    });
    await renderApp(<Harness />);
    const dialog = await show();
    await within(dialog).findByLabelText("Machine");

    choose(dialog, "day");
    expect(within(dialog).queryByLabelText("Machine")).toBeNull();
    expect(within(dialog).getByText("Runs on any machine with room")).toBeDefined();
    choose(dialog, "");
    expect(within(dialog).getByLabelText("Machine")).toBeDefined();
    expect(within(dialog).queryByText("Runs on any machine with room")).toBeNull();
  });

  it("hides the split and clears it, so a list is one task that repeats", async () => {
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "- Fix the footer\n- Tidy the readme" } });
    fireEvent.click(button(dialog, "Split into 2 tasks"));
    expect(button(dialog, "Start 2")).toBeDefined();

    choose(dialog, "day");
    expect(within(dialog).queryByRole("button", { name: /Split into|Start 2/ })).toBeNull();
    expect(within(dialog).queryByText("A workspace for each item, with Claude at work on it.")).toBeNull();
    expect(button(dialog, "Schedule")).toBeDefined();

    choose(dialog, "");
    expect(button(dialog, "Start")).toBeDefined();
    expect(button(dialog, "Split into 2 tasks")).toBeDefined();
    expect(within(dialog).queryByRole("button", { name: "Start 2" })).toBeNull();
  });

  it("skips the renumbering past the open workspaces: a schedule's name is a stem, sent as the task names it", async () => {
    inZone("Australia/Brisbane");
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Fix login" } });
    expect(within(dialog).getByLabelText("Branch").textContent).toBe("fix-login-2");

    choose(dialog, "weekday");
    expect(within(dialog).getByLabelText("Branch").textContent).toBe("fix-login-YYMMDD-HHMM");
    fireEvent.click(button(dialog, "Schedule"));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect((calls[0].body as { name: string }).name).toBe("fix login");
  });

  it("skips the open-workspace name check on a typed name", async () => {
    inZone("Australia/Brisbane");
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    fireEvent.change(within(dialog).getByLabelText("Workspace name"), { target: { value: "fix login" } });
    expect(within(dialog).getByText(/already has a workspace on/)).toBeDefined();

    choose(dialog, "weekday");
    expect(within(dialog).queryByText(/already has a workspace on/)).toBeNull();
    expect(button(dialog, "Schedule").disabled).toBe(false);
    fireEvent.click(button(dialog, "Schedule"));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect((calls[0].body as { name: string }).name).toBe("fix login");
  });

  it("sends the project, base, derived name, model, task, preset and the browser's zone to POST /api/schedules", async () => {
    inZone("Australia/Brisbane");
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps\nthen run the tests" } });
    fireEvent.click(within(dialog).getByRole("radio", { name: "other" }));
    fireEvent.change(within(dialog).getByLabelText("Base"), { target: { value: " main " } });
    pickModel("sonnet");
    choose(dialog, "week");
    fireEvent.change(within(dialog).getByLabelText("Day"), { target: { value: "wed" } });
    fireEvent.change(within(dialog).getByLabelText("Time"), { target: { value: "07:45" } });
    fireEvent.keyDown(taskBox(dialog), { key: "Enter", metaKey: true });

    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({
      url: "/api/schedules",
      method: "POST",
      body: { project: "p2", base: "main", name: "bump the deps", model: "sonnet", effort: "high", prompt: "Bump the deps\nthen run the tests", when: { every: "week", day: "wed", hour: 7, minute: 45 }, zone: "Australia/Brisbane" },
    });
  });

  it("sends a typed workspace name as the schedule's name, and a day or weekday preset with no day", async () => {
    inZone("UTC");
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    fireEvent.change(within(dialog).getByLabelText("Workspace name"), { target: { value: "nightly deps" } });
    choose(dialog, "day");
    fireEvent.change(within(dialog).getByLabelText("Time"), { target: { value: "23:05" } });
    fireEvent.click(button(dialog, "Schedule"));

    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ project: "p1", base: "", name: "nightly deps", model: "opus", effort: "high", prompt: "Bump the deps", when: { every: "day", hour: 23, minute: 5 }, zone: "UTC" });
  });

  it("keeps Schedule off while the task is empty, even with a name typed, and while the time is blank", async () => {
    const calls = mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    choose(dialog, "day");
    expect(button(dialog, "Schedule").disabled).toBe(true);
    fireEvent.change(within(dialog).getByLabelText("Workspace name"), { target: { value: "nightly" } });
    fireEvent.change(taskBox(dialog), { target: { value: "   " } });
    expect(button(dialog, "Schedule").disabled).toBe(true);
    fireEvent.keyDown(taskBox(dialog), { key: "Enter", metaKey: true });

    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    expect(button(dialog, "Schedule").disabled).toBe(false);
    fireEvent.change(within(dialog).getByLabelText("Time"), { target: { value: "" } });
    expect(button(dialog, "Schedule").disabled).toBe(true);
    expect(calls).toEqual([]);
  });

  it("stays open on a schedule made and says its next run, with Close", async () => {
    inZone("Australia/Brisbane");
    mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    const created = vi.fn();
    await renderApp(<Harness onCreated={created} />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    choose(dialog, "weekday");
    fireEvent.click(button(dialog, "Schedule"));

    expect((await within(dialog).findByRole("status")).textContent).toContain("Scheduled. Next run Tue 1 Dec, 09:00.");
    expect(button(dialog, "Schedule").disabled).toBe(true);
    expect(created).not.toHaveBeenCalled();
    fireEvent.click(button(dialog, "Close"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("stays open with the API's words when the schedule is refused, and can be sent again", async () => {
    inZone("Australia/Brisbane");
    const calls = mockFetch(json(409, { error: 'a schedule named "bump-the-deps" already exists in this project' }), json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    choose(dialog, "day");
    fireEvent.click(button(dialog, "Schedule"));

    expect((await within(dialog).findByRole("alert")).textContent).toBe('a schedule named "bump-the-deps" already exists in this project');
    expect(screen.getByRole("dialog", { name: "New task" })).toBeDefined();
    fireEvent.change(within(dialog).getByLabelText("Workspace name"), { target: { value: "deps again" } });
    fireEvent.click(button(dialog, "Schedule"));
    expect((await within(dialog).findByRole("status")).textContent).toContain("Scheduled. Next run Tue 1 Dec, 09:00.");
    expect(within(dialog).queryByRole("alert")).toBeNull();
    expect(calls).toHaveLength(2);
  });

  it("names the zone the time is in, the browser's own", async () => {
    inZone("Australia/Brisbane");
    await renderApp(<Harness />);
    const dialog = await show();
    expect(within(dialog).queryByText("Australia/Brisbane")).toBeNull();
    choose(dialog, "day");
    expect(within(dialog).getByText("Australia/Brisbane")).toBeDefined();
  });

  it("keeps Repeat, Day and Time fixed while a schedule is being sent, so its answer is still shown", async () => {
    inZone("Australia/Brisbane");
    let release: (answer: Response) => void = () => {};
    const answer = new Promise<Response>((resolve) => (release = resolve));
    const calls = mockFetch(answer as unknown as Response);
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    choose(dialog, "week");
    fireEvent.click(button(dialog, "Schedule"));
    await waitFor(() => expect(calls).toHaveLength(1));

    for (const label of ["Repeat", "Day", "Time"]) expect((within(dialog).getByLabelText(label) as HTMLInputElement).disabled, label).toBe(true);
    expect(button(dialog, "Schedule").disabled).toBe(true);
    release(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    expect((await within(dialog).findByRole("status")).textContent).toContain("Scheduled. Next run Tue 1 Dec, 09:00.");
  });

  it("cuts a name made from the task to the 40 bytes the daemon allows a schedule's name", async () => {
    inZone("UTC");
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Проверяй размер базы данных каждый день" } });
    choose(dialog, "day");
    fireEvent.click(button(dialog, "Schedule"));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect((calls[0].body as { name: string }).name).toBe("проверяй размер базы");
  });

  it("says Schedule needs a name when the task's first line gives none", async () => {
    const calls = mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "https://ci.example.com/job/nightly\nCheck last night's build" } });
    choose(dialog, "day");
    expect(button(dialog, "Schedule").disabled).toBe(true);
    expect(button(dialog, "Schedule").title).toBe("Name the workspace to schedule it");
    fireEvent.change(within(dialog).getByLabelText("Workspace name"), { target: { value: "nightly build" } });
    expect(button(dialog, "Schedule").disabled).toBe(false);
    expect(calls).toEqual([]);
  });

  it("schedules another once anything that was sent is changed, and keeps Schedule off on what was sent", async () => {
    inZone("Australia/Brisbane");
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }), json(201, { id: "s10", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    choose(dialog, "week");
    fireEvent.change(within(dialog).getByLabelText("Day"), { target: { value: "tue" } });
    fireEvent.click(button(dialog, "Schedule"));
    expect((await within(dialog).findByRole("status")).textContent).toContain("Scheduled. Next run Tue 1 Dec, 09:00.");
    expect(button(dialog, "Schedule").disabled).toBe(true);
    expect(button(dialog, "Schedule").title).toBe("");

    for (const [label, value, back] of [
      ["What should Claude work on?", "Bump the deps again", "Bump the deps"],
      ["Workspace name", "deps again", ""],
      ["Time", "10:30", "09:00"],
      ["Day", "wed", "tue"],
    ]) {
      fireEvent.change(within(dialog).getByLabelText(label), { target: { value } });
      expect(button(dialog, "Schedule").disabled, label).toBe(false);
      expect(within(dialog).queryByRole("status"), label).toBeNull();
      fireEvent.change(within(dialog).getByLabelText(label), { target: { value: back } });
      expect(button(dialog, "Schedule").disabled, label).toBe(true);
    }

    fireEvent.change(within(dialog).getByLabelText("Time"), { target: { value: "10:30" } });
    fireEvent.click(button(dialog, "Schedule"));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect((calls[1].body as { when: unknown }).when).toEqual({ every: "week", day: "tue", hour: 10, minute: 30 });
    await waitFor(() => expect(button(dialog, "Schedule").disabled).toBe(true));
  });

  it("drops the answer to a schedule sent when Repeat is changed, so the same schedule can be sent again", async () => {
    inZone("Australia/Brisbane");
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    choose(dialog, "day");
    fireEvent.click(button(dialog, "Schedule"));
    expect((await within(dialog).findByRole("status")).textContent).toContain("Scheduled. Next run Tue 1 Dec, 09:00.");

    choose(dialog, "");
    choose(dialog, "day");
    expect(within(dialog).queryByRole("status")).toBeNull();
    expect(button(dialog, "Schedule").disabled).toBe(false);
    expect(calls).toHaveLength(1);
  });

  it("drops a refusal when Repeat is changed", async () => {
    mockFetch(json(409, { error: "refused" }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    choose(dialog, "day");
    fireEvent.click(button(dialog, "Schedule"));
    expect((await within(dialog).findByRole("alert")).textContent).toBe("refused");

    choose(dialog, "weekday");
    expect(within(dialog).queryByRole("alert")).toBeNull();
  });

  it("says only Scheduled when the daemon gives no next run", async () => {
    inZone("UTC");
    mockFetch(json(201, { id: "s9", next: null }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    choose(dialog, "day");
    fireEvent.click(button(dialog, "Schedule"));
    const status = await within(dialog).findByRole("status");
    expect(within(status).getByText("Scheduled.")).toBeDefined();
    expect(status.textContent).not.toContain("Next run");
  });
});

describe("unattended work", () => {
  it("keeps Schedule off while Stop after is out of range, and says the range on the button", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    const change = (label: string, value: string) => fireEvent.change(within(dialog).getByLabelText(label), { target: { value } });
    const schedule = () => within(dialog).getByRole("button", { name: "Schedule" }) as HTMLButtonElement;
    fireEvent.change(taskBox(dialog), { target: { value: "Bump the deps" } });
    change("Repeat", "day");
    expect(schedule().disabled).toBe(false);
    change("Stop after", "0");
    expect(schedule().disabled).toBe(true);
    expect(schedule().title).toBe("Stop after is 1 to 1440 minutes.");
  });
});

describe("NewTask attachments", () => {
  const make = vi.fn((file: File) => `blob:${file.name}`);
  const revoke = vi.fn();
  afterEach(() => {
    make.mockClear();
    revoke.mockClear();
  });
  const stubUrls = () => vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: make, revokeObjectURL: revoke }));

  const shot = (name = "shot.png") => new File(["png"], name, { type: "image/png" });
  const sized = (name: string, size: number) => {
    const file = new File(["x"], name);
    Object.defineProperty(file, "size", { value: size });
    return file;
  };
  const pick = (dialog: HTMLElement, ...files: File[]) => fireEvent.change(within(dialog).getByLabelText("Attach files"), { target: { files } });
  const chips = (dialog: HTMLElement) => within(dialog).queryAllByRole("listitem").map((li) => li.textContent);
  const start = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: "Start" }) as HTMLButtonElement;
  const MB = 1024 * 1024;

  const removeFocused = (dialog: HTMLElement, name: string) => {
    const button = within(dialog).getByRole("button", { name: `Remove ${name}` });
    button.focus();
    fireEvent.click(button);
  };

  function recording(...files: Response[]) {
    return fakeDaemon({}, json(201, { id: "w9" }), ...files, json(201, { id: "s9" })).calls;
  }

  it("puts the keyboard on Attach files when the last attached file is removed", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    stubUrls();
    pick(dialog, shot());
    removeFocused(dialog, "shot.png");
    expect(document.activeElement).toBe(within(dialog).getByLabelText("Attach files"));
  });

  it("shows a paperclip beside the task box that opens a multiple file input with no filter", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    const input = within(dialog).getByLabelText("Attach files") as HTMLInputElement;
    expect(input.type).toBe("file");
    expect(input.multiple).toBe(true);
    expect(input.hasAttribute("accept")).toBe(false);
  });

  it("adds a picked file as a chip with its name and size, and the x removes it, releasing its thumbnail", async () => {
    stubUrls();
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    pick(dialog, shot(), new File(["a"], "notes.txt"));
    expect(chips(dialog).map((c) => c?.replace("×", ""))).toEqual(["shot.png3 B", "notes.txt1 B"]);
    expect(make).toHaveBeenCalledTimes(1);
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove shot.png" }));
    expect(chips(dialog)).toHaveLength(1);
    expect(revoke).toHaveBeenCalledWith("blob:shot.png");
  });

  it("releases the thumbnails when the dialog closes, and a reopened dialog starts with no files", async () => {
    stubUrls();
    mockFetch();
    await renderApp(<Harness />);
    let dialog = await show();
    pick(dialog, shot());
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(revoke).toHaveBeenCalledWith("blob:shot.png");
    dialog = await show();
    expect(chips(dialog)).toEqual([]);
  });

  it("adds pasted files and inserts no text, and leaves a text paste alone", async () => {
    stubUrls();
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: { files: [shot()], getData: () => "" } });
    let kept = true;
    act(() => {
      kept = taskBox(dialog).dispatchEvent(event);
    });
    expect(kept).toBe(false);
    expect(chips(dialog)).toHaveLength(1);
    expect(taskBox(dialog).value).toBe("");

    const text = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(text, "clipboardData", { value: { files: [], getData: () => "hello" } });
    expect(taskBox(dialog).dispatchEvent(text)).toBe(true);
    expect(chips(dialog)).toHaveLength(1);
  });

  it("adds files dropped on the dialog and never lets the browser open them", async () => {
    stubUrls();
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: { types: ["Files"], files: [shot(), shot("b.png")] } });
    let kept = true;
    act(() => {
      kept = dialog.dispatchEvent(drop);
    });
    expect(kept).toBe(false);
    expect(chips(dialog)).toHaveLength(2);

    const over = new Event("dragover", { bubbles: true, cancelable: true });
    Object.defineProperty(over, "dataTransfer", { value: { types: ["Files"], dropEffect: "" } });
    expect(dialog.dispatchEvent(over)).toBe(false);
  });

  it("leaves a drop of text alone", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: { types: ["text/plain"], files: [] } });
    expect(dialog.dispatchEvent(drop)).toBe(true);
  });

  it("does not add a file over 25 MB and says so, and refuses an 11th file", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    pick(dialog, sized("video.mov", 25 * MB + 1));
    expect(chips(dialog)).toEqual([]);
    expect(within(dialog).getByRole("alert").textContent).toBe("video.mov is over 25 MB");

    pick(dialog, ...Array.from({ length: 12 }, (_, i) => new File(["x"], `f${i}.txt`)));
    expect(chips(dialog)).toHaveLength(10);
    expect(within(dialog).getAllByRole("alert").map((a) => a.textContent)).toEqual(["At most 10 files. Left out f10.txt, f11.txt."]);

    fireEvent.click(within(dialog).getByRole("button", { name: "Remove f0.txt" }));
    expect(chips(dialog)).toHaveLength(9);
    expect(within(dialog).queryByRole("alert")).toBeNull();
  });

  it("keeps Start off with files and no task, saying what to write, on the button and on screen", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    pick(dialog, shot());
    expect(start(dialog).disabled).toBe(true);
    expect(start(dialog).title).toBe("Say what Claude should do with the files");
    expect(within(dialog).getByText("Say what Claude should do with the files")).toBeTruthy();
    fireEvent.change(taskBox(dialog), { target: { value: "Look" } });
    expect(start(dialog).disabled).toBe(false);
    expect(within(dialog).queryByText("Say what Claude should do with the files")).toBeNull();
  });

  it("keeps Start off while Foundry chooses the machine, saying to pick one", async () => {
    const machines = {
      me: ME,
      machines: [
        { id: ME, name: "studio", online: true },
        { id: "m2", name: "laptop", online: true },
      ],
    };
    fakeDaemon({ "/api/machines": () => json(200, machines) });
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Look" } });
    pick(dialog, shot());
    fireEvent.change(await within(dialog).findByLabelText("Machine"), { target: { value: "choose" } });
    expect(start(dialog).disabled).toBe(true);
    expect(start(dialog).title).toBe("Pick a machine to send files with the task");
    expect(within(dialog).getByText("Pick a machine to send files with the task")).toBeTruthy();
    fireEvent.change(within(dialog).getByLabelText("Machine"), { target: { value: "m2" } });
    expect(start(dialog).disabled).toBe(false);
  });

  it("hides the split on a list task once files are attached, and never splits with them", async () => {
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "- one\n- two" } });
    expect(within(dialog).getByRole("button", { name: /split/i })).toBeTruthy();
    pick(dialog, shot());
    expect(within(dialog).queryByRole("button", { name: /split/i })).toBeNull();
    expect(start(dialog).textContent).toBe("Start");
  });

  it("hides the paperclip and clears the files when a repeat is chosen", async () => {
    stubUrls();
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    pick(dialog, shot());
    fireEvent.change(within(dialog).getByLabelText("Repeat"), { target: { value: "day" } });
    expect(within(dialog).queryByLabelText("Attach files")).toBeNull();
    expect(chips(dialog)).toEqual([]);
    fireEvent.change(within(dialog).getByLabelText("Repeat"), { target: { value: "" } });
    expect(within(dialog).getByLabelText("Attach files")).toBeTruthy();
    expect(chips(dialog)).toEqual([]);
  });

  it("takes no dropped or pasted file while a repeat is chosen, and still keeps the browser from opening a drop", async () => {
    stubUrls();
    mockFetch();
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(within(dialog).getByLabelText("Repeat"), { target: { value: "day" } });
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: { types: ["Files"], files: [shot()] } });
    let kept = true;
    act(() => {
      kept = dialog.dispatchEvent(drop);
    });
    expect(kept).toBe(false);
    expect(chips(dialog)).toEqual([]);
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: { files: [shot()], getData: () => "" } });
    act(() => {
      taskBox(dialog).dispatchEvent(paste);
    });
    expect(chips(dialog)).toEqual([]);
  });

  function fleet() {
    return fakeDaemon({
      "/api/machines": () => json(200, { me: ME, machines: [{ id: ME, name: "studio", online: true }, { id: "m2", name: "laptop", online: true }] }),
    }).calls;
  }

  it("keeps Start off for a file over 4 MB sent to another machine, saying so, and sends nothing; this machine or a 3 MB file is fine", async () => {
    const calls = fleet();
    await renderApp(<Harness />);
    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(taskBox(dialog), { target: { value: "Look" } });
    pick(dialog, sized("big.bin", 5 * MB));
    expect(chips(dialog)).toHaveLength(1);
    expect(start(dialog).disabled).toBe(false);
    fireEvent.change(machine, { target: { value: "m2" } });
    const hint = "big.bin is over 4 MB, the most sent to another machine";
    expect(start(dialog).disabled).toBe(true);
    expect(start(dialog).title).toBe(hint);
    expect(within(dialog).getByText(hint)).toBeTruthy();
    fireEvent.keyDown(taskBox(dialog), { key: "Enter", ctrlKey: true });
    await new Promise((r) => setTimeout(r, 20));
    expect(calls.filter((c) => c.url === "/api/workspaces")).toEqual([]);
    fireEvent.change(machine, { target: { value: "" } });
    expect(start(dialog).disabled).toBe(false);
    expect(within(dialog).queryByText(hint)).toBeNull();
  });

  it("takes a 3 MB file to another machine", async () => {
    fleet();
    await renderApp(<Harness />);
    const dialog = await show();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    fireEvent.change(taskBox(dialog), { target: { value: "Look" } });
    pick(dialog, sized("mid.bin", 3 * MB));
    fireEvent.change(machine, { target: { value: "m2" } });
    expect(start(dialog).disabled).toBe(false);
  });

  it("does not stop a paste of files while the workspace is being made", async () => {
    stubUrls();
    fakeDaemon({ "/api/workspaces": () => new Promise<Response>(() => {}) });
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Look" } });
    fireEvent.click(start(dialog));
    await waitFor(() => expect(start(dialog).disabled).toBe(true));
    const paste = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(paste, "clipboardData", { value: { files: [shot()], getData: () => "" } });
    let kept = false;
    act(() => {
      kept = taskBox(dialog).dispatchEvent(paste);
    });
    expect(kept).toBe(true);
    expect(chips(dialog)).toEqual([]);
    const drop = new Event("drop", { bubbles: true, cancelable: true });
    Object.defineProperty(drop, "dataTransfer", { value: { types: ["Files"], files: [shot()] } });
    let dropKept = true;
    act(() => {
      dropKept = dialog.dispatchEvent(drop);
    });
    expect(dropKept).toBe(false);
    expect(chips(dialog)).toEqual([]);
  });

  it("sends the files before the session, and starts it on the task then a blank line then the paths", async () => {
    const calls = recording(json(201, { path: "/kept/shot.png" }), json(201, { path: "/kept/notes.txt" }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Fix this screen" } });
    pick(dialog, shot(), new File(["a"], "notes.txt"));
    fireEvent.click(start(dialog));
    await waitFor(() => expect(calls).toHaveLength(4));
    expect(calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/files?name=shot.png", "/api/workspaces/w9/files?name=notes.txt", "/api/workspaces/w9/sessions"]);
    expect(calls[0].body).toMatchObject({ name: "fix this screen" });
    expect(calls[3].body).toEqual({ model: "opus", effort: "high", prompt: "Fix this screen\n\n/kept/shot.png /kept/notes.txt" });
  });

  it("says the workspace was made and a file could not be sent, and starts no session", async () => {
    const calls = recording(json(500, { error: "disk full" }));
    await renderApp(<Harness />);
    const dialog = await show();
    fireEvent.change(taskBox(dialog), { target: { value: "Fix this screen" } });
    pick(dialog, shot());
    fireEvent.click(start(dialog));
    const alert = await within(dialog).findByText("The workspace was made, but shot.png could not be sent: disk full. Its session did not start. To archive it or open a shell in it, type fix this screen in Jump to anything.");
    expect(alert).toBeTruthy();
    expect(calls.some((c) => c.url.endsWith("/sessions"))).toBe(false);
  });
});

describe("useNewTask", () => {
  function Hooked() {
    const { openCreate, dialog } = useNewTask({ projects, workspaces: open, settings: settings({ projects }), held: undefined, onCreated: () => {} });
    return (
      <>
        <button type="button" onClick={() => openCreate("fix the flaky test", "m1")}>
          Fix it
        </button>
        {dialog}
      </>
    );
  }

  it("opens New task on the task openCreate is given", async () => {
    mockFetch();
    await renderApp(<Hooked />);
    fireEvent.click(await screen.findByRole("button", { name: "Fix it" }));
    const dialog = screen.getByRole("dialog", { name: "New task" });
    expect(taskBox(dialog).value).toBe("fix the flaky test");
  });

  it("opens New task with the share the address names, then drops it from the address", async () => {
    fakeDaemon({ "/api/shares/5f0c": () => json(200, { title: "", text: "The header overlaps the cart", url: "", files: [] }) });
    const { router } = await renderApp(<Hooked />, "/?share=5f0c");
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect(taskBox(dialog).value).toBe("The header overlaps the cart");
    await waitFor(() => expect(router.state.location.searchStr).toBe(""));
  });
});

describe("NewTask from a card's issue and pull request", () => {
  const issueUrl = "https://github.com/o/r/issues/42";
  const prUrl = "https://github.com/o/r/pull/77";
  const machines = { me: ME, machines: [{ id: ME, name: "studio", online: true }, { id: "m2", name: "laptop", online: true }] };
  function FromCard({ pr }: { pr?: number }) {
    const { openTask, dialog } = useNewTask({ projects, workspaces: open, settings: settings({ projects }), held: undefined, onCreated: () => {} });
    const task = pr === undefined ? `Issue #42: ${issueUrl}\n\n` : `Issue #42: ${issueUrl}\nPR #77: ${prUrl}\n\n`;
    return (
      <>
        <button type="button" onClick={() => openTask({ project: "p2", task, name: pr === undefined ? "issue-42" : "pr-77", pr })}>
          From the card
        </button>
        {dialog}
      </>
    );
  }
  const fromCard = async () => {
    fireEvent.click(await screen.findByRole("button", { name: "From the card" }));
    return screen.getByRole("dialog", { name: "New task" });
  };

  it("opens on the card's project, its task lines then an empty line with the caret at the end, and the pull request's name, and starts nothing", async () => {
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) });
    await renderApp(<FromCard pr={77} />);
    const dialog = await fromCard();
    const box = taskBox(dialog);
    expect(box.value).toBe(`Issue #42: ${issueUrl}\nPR #77: ${prUrl}\n\n`);
    await waitFor(() => expect(box.selectionStart).toBe(box.value.length));
    expect(box.selectionEnd).toBe(box.value.length);
    expect((within(dialog).getByRole("radio", { name: "other" }) as HTMLInputElement).checked).toBe(true);
    expect((within(dialog).getByLabelText("Workspace name") as HTMLInputElement).value).toBe("pr-77");
    expect(calls).toEqual([]);
  });

  it("opens on the issue's name and today's base for a card with no pull request", async () => {
    fakeDaemon({ "/api/machines": () => json(200, machines) });
    await renderApp(<FromCard />);
    const dialog = await fromCard();
    expect(taskBox(dialog).value).toBe(`Issue #42: ${issueUrl}\n\n`);
    expect((within(dialog).getByLabelText("Workspace name") as HTMLInputElement).value).toBe("issue-42");
    expect(within(dialog).getByLabelText("Base")).toBeDefined();
    expect(within(dialog).queryByText(/On PR #/)).toBeNull();
  });

  it("names the pull request's branch in place of Base and the branch line, offers this machine and named machines only, and no split", async () => {
    fakeDaemon({ "/api/machines": () => json(200, machines) });
    await renderApp(<FromCard pr={77} />);
    const dialog = await fromCard();
    expect(within(dialog).getByText("On PR #77's branch")).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Remove PR #77" })).toBeDefined();
    expect(within(dialog).queryByLabelText("Base")).toBeNull();
    expect(within(dialog).queryByLabelText("Branch")).toBeNull();
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    expect(Array.from(machine.options).map((o) => o.textContent)).toEqual(["this machine", "laptop"]);
    fireEvent.change(taskBox(dialog), { target: { value: "- Fix the footer\n- Tidy the readme" } });
    expect(within(dialog).queryByRole("button", { name: /Split into/ })).toBeNull();
  });

  it("offers no Vims while a pull request is set", async () => {
    const shop = { id: "p1", name: "shop", repo: "https://github.com/o/shop" };
    const shared = settings({
      projects: [shop],
      host: { vims: { kind: "vims", login: "", vcpu_limit: 8 } },
      project_host: { p1: { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" } },
    });
    const has = { logins: [], skill: false, default: null, gateway: null, vims: true };
    mockFetch();
    await renderApp(<Harness projects={[shop]} settings={shared} held={has} project="p1" name="pr-77" pr={77} />);
    const dialog = await show();
    expect(within(dialog).getByText("On PR #77's branch")).toBeDefined();
    expect(within(dialog).queryByRole("option", { name: "Vims" })).toBeNull();
    expect(within(dialog).getByText(/on this machine/)).toBeDefined();
  });

  it("sends the pull request and no base on Start", async () => {
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) }, json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<FromCard pr={77} />);
    const dialog = await fromCard();
    fireEvent.change(taskBox(dialog), { target: { value: `${taskBox(dialog).value}Review it` } });
    fireEvent.change(await within(dialog).findByLabelText("Machine"), { target: { value: "m2" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0]).toEqual({ url: "/api/workspaces", method: "POST", body: { project: "p2", name: "pr-77", pr: 77, machine: "m2" } });
    expect(calls[1]).toEqual({ url: "/api/workspaces/w9/sessions", method: "POST", body: { model: "opus", prompt: `Issue #42: ${issueUrl}\nPR #77: ${prUrl}\n\nReview it` } });
  });

  it("sends the base and no pull request for a card with none", async () => {
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) }, json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<FromCard />);
    const dialog = await fromCard();
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p2", base: "", name: "issue-42" });
  });

  it("is today's dialog with Base empty once Remove PR is pressed, and sends no pull request", async () => {
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) }, json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<FromCard pr={77} />);
    const dialog = await fromCard();
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove PR #77" }));
    expect(within(dialog).queryByText(/On PR #/)).toBeNull();
    expect((within(dialog).getByLabelText("Base") as HTMLInputElement).value).toBe("");
    expect(within(dialog).getByLabelText("Branch").textContent).toBe("pr-77");
    const machine = (await within(dialog).findByLabelText("Machine")) as HTMLSelectElement;
    expect(Array.from(machine.options).map((o) => o.textContent)).toEqual(["this machine", "let Foundry choose", "laptop"]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p2", base: "", name: "pr-77" });
  });

  it("hides Repeat while a pull request is set, and shows it again once Remove PR is pressed", async () => {
    fakeDaemon({ "/api/machines": () => json(200, machines) });
    await renderApp(<FromCard pr={77} />);
    const dialog = await fromCard();
    expect(within(dialog).getByText("On PR #77's branch")).toBeDefined();
    expect(within(dialog).queryByLabelText("Repeat")).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Remove PR #77" }));
    expect(within(dialog).getByLabelText("Repeat")).toBeDefined();
  });

  it("drops the pull request when another project is picked, and sends none on Start", async () => {
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) }, json(201, { id: "w9" }), json(201, { id: "s9" }));
    await renderApp(<FromCard pr={77} />);
    const dialog = await fromCard();
    fireEvent.click(within(dialog).getByRole("radio", { name: "demo" }));
    expect(within(dialog).queryByText(/On PR #/)).toBeNull();
    fireEvent.click(within(dialog).getByRole("radio", { name: "other" }));
    expect(within(dialog).queryByText(/On PR #/)).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[0].body).toEqual({ project: "p2", base: "", name: "pr-77" });
  });

  it("stays open with its text and the daemon's words when the create on the pull request is refused", async () => {
    const { calls } = fakeDaemon({ "/api/machines": () => json(200, machines) }, json(422, { error: "pull request #77 is merged" }));
    await renderApp(<FromCard pr={77} />);
    const dialog = await fromCard();
    fireEvent.click(within(dialog).getByRole("button", { name: "Start" }));
    expect((await within(dialog).findByRole("alert")).textContent).toContain("pull request #77 is merged");
    expect(calls).toHaveLength(1);
    expect(screen.getByRole("dialog", { name: "New task" })).toBe(dialog);
    expect(taskBox(dialog).value).toBe(`Issue #42: ${issueUrl}\nPR #77: ${prUrl}\n\n`);
    expect((within(dialog).getByLabelText("Workspace name") as HTMLInputElement).value).toBe("pr-77");
    expect(within(dialog).getByText("On PR #77's branch")).toBeDefined();
  });
});

describe("New task names the agent picked", () => {
  const agents: AgentHeld[] = [
    { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low", "high"] }] },
    { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }], signed_in: true },
  ];
  const holds = (held: AgentHeld[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents: held });
  const fleetOf = {
    here: ME,
    state: { ...emptyState, synced: true, held: { [ME]: holds(agents), m2: holds([]) }, protocol: ANTIGRAVITY_SINCE, protocols: { m2: ANTIGRAVITY_SINCE } },
  };
  const openDialog = async () => {
    fakeDaemon({ "/api/machines": () => json(200, { me: ME, machines: [{ id: ME, name: "studio", online: true }, { id: "m2", name: "laptop", online: true }] }) });
    await renderApp(withFleet(<Harness />, fleetOf));
    return show();
  };
  const pick = (provider: string) => {
    if (!screen.queryByTestId("model-picker-popover")) fireEvent.click(screen.getByRole("button", { name: /^Model/ }));
    fireEvent.click(within(screen.getByTestId("model-picker-popover")).getByRole("button", { name: provider }));
  };
  const names = (dialog: HTMLElement, heading: string, line: string) => {
    const asked = `What should ${heading} work on?`;
    expect(within(dialog).getByRole("heading", { name: asked, hidden: true })).toBeDefined();
    expect(within(dialog).getByRole("textbox", { name: asked, hidden: true }).id).toBe("new-task");
    expect(document.getElementById(dialog.getAttribute("aria-describedby")!)?.textContent).toBe(`A branch and a folder of its own, with ${line} at work in it.`);
  };

  it("reads Claude until another is picked, follows each pick, and goes back", async () => {
    const dialog = await openDialog();
    names(dialog, "Claude", "Claude Code");
    for (const provider of ["Codex", "Antigravity"]) {
      pick(provider);
      names(dialog, provider, provider);
    }
    pick("Claude");
    names(dialog, "Claude", "Claude Code");
  });

  it("keeps the task typed and its box when the pick changes", async () => {
    const dialog = await openDialog();
    const box = taskBox(dialog);
    fireEvent.change(box, { target: { value: "Add search" } });
    pick("Codex");
    expect(within(dialog).getByRole("textbox", { name: "What should Codex work on?", hidden: true })).toBe(box);
    expect(box.value).toBe("Add search");
  });

  it("names Claude again on a machine without the agent picked, since Claude is what starts there", async () => {
    const dialog = await openDialog();
    pick("Codex");
    names(dialog, "Codex", "Codex");
    fireEvent.change(await within(dialog).findByRole("combobox", { name: "Machine", hidden: true }), { target: { value: "m2" } });
    names(dialog, "Claude", "Claude Code");
  });
});
