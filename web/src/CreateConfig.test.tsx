import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, FactoryOverview, FactoryStatus, MachineHeld, ProjectFactory } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { SettingsFactory } from "./SettingsFactory";
import { TerminalActions } from "./TerminalMenu";
import { ME, OTHER, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Reply, withFleet } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const ATTIC = "machine-3";
const TASK = "Add .dw/config.yml to acme/foundry.";
const UNCHECKED = "The config could not be checked.";
const HAS_CONFIG = "The repo has a config now. The factory reads it within a few minutes.";
const ON: ProjectFactory = { on: true, logins: ["bot", "second"], login: "bot", paused: false, priority: "normal" };
const MISSING: Partial<FactoryStatus> = { idle: "the .dw/config.yml on main is missing", config_missing: true };

const repos = settings({ projects: [{ id: "p1", name: "foundry", repo: "https://github.com/acme/foundry.git" }] });
const able: Capabilities = { machine_settings: true, hosts: true };
const holding = (...logins: string[]): MachineHeld => ({ logins, skill: true, default: null, gateway: null, vims: null });
const machine = (id: string, rank: number, status: MachineView["status"] = "online"): MachineView => ({ id, name: id, listed: true, rank, status, sample: null, workspaces: [] });
const path = (id: string) => `/api/machines/${id}/github/repo-config`;
const absent: Reply = () => json(200, { state: "absent", default_branch: "main", setup_task: TASK });
const says = (state: string): Reply => () => json(200, { state, default_branch: "main" });

function overview(extra: Partial<FactoryStatus>, factory: ProjectFactory): FactoryOverview {
  const status: FactoryStatus = {
    project: "p1",
    pass: 3,
    holds: true,
    generation: 7,
    not_holding: null,
    idle: null,
    owner_ignored: false,
    ready: [],
    feedback_waiting: [],
    runs: [],
    held_up: [],
    gate_infra: [],
    finished: [],
    foreign: [],
    credential: null,
    ...extra,
  };
  return {
    settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high", pool: "ignore" },
    projects: [{ id: "p1", name: "foundry", factory, writer: ME, status }],
  };
}

interface Given {
  status?: Partial<FactoryStatus>;
  factory?: ProjectFactory;
  held?: Record<string, MachineHeld>;
  machines?: MachineView[];
  answers?: Record<string, Reply>;
  shared?: typeof repos;
}

async function show({ status = MISSING, factory = ON, held = { [ME]: holding("bot") }, machines = [machine(ME, 1), machine(OTHER, 2), machine(ATTIC, 3)], answers = {}, shared = repos }: Given = {}) {
  const routes = Object.fromEntries(Object.entries(answers).map(([id, reply]) => [`POST ${path(id)}`, reply]));
  const daemon = fakeDaemon({ "GET /api/factory": () => json(200, overview(status, factory)), ...routes });
  const onNewTask = vi.fn();
  const state = { ...emptyState, synced: true, settings: shared, held, capabilities: { [OTHER]: able, [ATTIC]: able } };
  await renderApp(
    withFleet(<TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()} onNewTask={onNewTask}>
      <SettingsFactory {...pageProps({ state, machines, here: ME })} />
    </TerminalActions>),
  );
  const region = await screen.findByRole("region", { name: "Status" });
  const card = await within(region).findByRole("region", { name: "foundry" });
  return { daemon, onNewTask, card, asked: () => daemon.reads.filter((call) => call.method === "POST") };
}

const press = (card: HTMLElement, name = "Create the config") => fireEvent.click(within(card).getByRole("button", { name }));

describe("a project idle for want of a factory config", () => {
  it("has the button, and no project idle for another reason or not idle does", async () => {
    const { card } = await show();
    expect(within(card).getByRole("button", { name: "Create the config" })).toBeDefined();

    const others: Partial<FactoryStatus>[] = [
      { idle: "the .dw/config.yml on main is missing" },
      { idle: "the .dw/config.yml on main does not load: .dw/config.yml: factory: is missing" },
      { idle: null },
      { ...MISSING, holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 8 } },
    ];
    for (const status of others) {
      cleanup();
      const other = await show({ status });
      expect(within(other.card).queryByRole("button", { name: "Create the config" }), JSON.stringify(status)).toBeNull();
    }
  });

  it("is not offered for a project whose factory is off", async () => {
    fakeDaemon({ "GET /api/factory": () => json(200, overview(MISSING, { ...ON, on: false })) });
    await renderApp(<SettingsFactory {...pageProps({ state: { ...emptyState, synced: true, settings: repos }, machines: [machine(ME, 1)], here: ME })} />);
    expect(await screen.findByText("Factory off · 1")).toBeDefined();
    expect(screen.queryByRole("button", { name: "Create the config" })).toBeNull();
  });

  it("asks about the repo on a machine that holds a login, then opens New task with the project and the setup task, starting nothing", async () => {
    const { card, asked, onNewTask } = await show({ answers: { [ME]: absent } });
    press(card);
    await waitFor(() => expect(onNewTask).toHaveBeenCalledWith({ project: "p1", task: TASK, name: "" }));
    expect(onNewTask).toHaveBeenCalledTimes(1);
    expect(asked()).toEqual([{ url: path(ME), method: "POST", body: { login: "bot", owner: "acme", name: "foundry" } }]);
    expect(within(card).queryByRole("status")?.textContent ?? "").toBe("");
  });

  it("asks once while an answer is awaited", async () => {
    let answer: (response: Response) => void = () => {};
    const { card, asked, onNewTask } = await show({ answers: { [ME]: () => new Promise((resolve) => (answer = resolve)) } });
    press(card);
    const button = await within(card).findByRole<HTMLButtonElement>("button", { name: "Checking…" });
    expect(button.disabled).toBe(true);
    fireEvent.click(button);
    await waitFor(() => expect(asked()).toHaveLength(1));
    await act(async () => answer(json(200, { state: "absent", default_branch: "main", setup_task: TASK })));
    await waitFor(() => expect(onNewTask).toHaveBeenCalledTimes(1));
    expect(asked()).toHaveLength(1);
  });

  it("opens nothing when the answer comes after the page is left", async () => {
    let answer: (response: Response) => void = () => {};
    const { card, asked, onNewTask } = await show({ answers: { [ME]: () => new Promise((resolve) => (answer = resolve)) } });
    press(card);
    await waitFor(() => expect(asked()).toHaveLength(1));
    cleanup();
    await act(async () => answer(json(200, { state: "absent", default_branch: "main", setup_task: TASK })));
    expect(onNewTask).not.toHaveBeenCalled();
  });

  it("says the repo has a config now, and opens nothing", async () => {
    const { card, onNewTask } = await show({ answers: { [ME]: says("present") } });
    press(card);
    expect(await within(card).findByText(HAS_CONFIG)).toBeDefined();
    expect(onNewTask).not.toHaveBeenCalled();
  });

  it("says a repo with no commits has none, and opens nothing", async () => {
    const { card, onNewTask } = await show({ answers: { [ME]: says("empty") } });
    press(card);
    expect(await within(card).findByText("acme/foundry has no commits yet.")).toBeDefined();
    expect(onNewTask).not.toHaveBeenCalled();
  });

  it("says the config could not be checked when the answer is unknown, and Try again asks again", async () => {
    const { card, daemon, asked, onNewTask } = await show({ answers: { [ME]: says("unknown") } });
    press(card);
    expect((await within(card).findByRole("alert")).textContent).toBe(UNCHECKED);
    expect(onNewTask).not.toHaveBeenCalled();
    daemon.answer(`POST ${path(ME)}`, absent);
    press(card, "Try again");
    await waitFor(() => expect(onNewTask).toHaveBeenCalledTimes(1));
    expect(asked()).toHaveLength(2);
    expect(within(card).queryByRole("alert")).toBeNull();
  });

  it("says the config could not be checked when a missing config comes without its setup task", async () => {
    const { card, onNewTask } = await show({ answers: { [ME]: says("absent") } });
    press(card);
    expect((await within(card).findByRole("alert")).textContent).toBe(UNCHECKED);
    expect(onNewTask).not.toHaveBeenCalled();
  });

  it.each([
    ["no machine holds a login", { held: { [ME]: holding("stranger") } }],
    ["the machine that holds one is offline", { held: { [OTHER]: holding("bot") }, machines: [machine(ME, 1), machine(OTHER, 2, "offline")] }],
    ["the project has no GitHub repo", { shared: settings({ projects: [{ id: "p1", name: "foundry", repo: "" }] }) }],
  ] satisfies [string, Given][])("says so and asks nothing when %s", async (_, given) => {
    const { card, asked, onNewTask } = await show(given);
    press(card);
    expect((await within(card).findByRole("alert")).textContent).toContain("The config could not be checked");
    expect(within(card).getByRole("button", { name: "Try again" })).toBeDefined();
    expect(asked()).toEqual([]);
    expect(onNewTask).not.toHaveBeenCalled();
  });

  it("takes the project's logins in their order, then the machines in theirs, until one answers", async () => {
    const { card, asked, onNewTask } = await show({
      held: { [ME]: holding("second"), [OTHER]: holding("Bot"), [ATTIC]: holding("bot") },
      answers: { [OTHER]: () => json(503, { error: "older" }), [ATTIC]: says("unknown"), [ME]: absent },
    });
    press(card);
    await waitFor(() => expect(onNewTask).toHaveBeenCalledTimes(1));
    expect(asked().map(({ url, body }) => [url, (body as { login: string }).login])).toEqual([
      [path(OTHER), "bot"],
      [path(ATTIC), "bot"],
      [path(ME), "second"],
    ]);
  });

  const onVims = (login: string) => settings({ projects: repos.projects, project_host: { p1: { kind: "vims", on: true, paused: false, login, template: "t", gate_template: "" } } });

  it.each([
    ["the host's login when the factory runs on Vims alone", { ...ON, on: false, logins: ["second"], login: "second" }, "bot"],
    ["the host's login when the project names none of its own", { ...ON, on: false, logins: [], login: "" }, "bot"],
    ["the project's own logins when its own switch is on too", { ...ON, logins: ["second"], login: "second" }, "second"],
  ] satisfies [string, ProjectFactory, string][])("asks with %s", async (_, factory, login) => {
    const { card, asked, onNewTask } = await show({ factory, shared: onVims("bot"), held: { [ME]: holding("bot", "second") }, answers: { [ME]: absent } });
    press(card);
    await waitFor(() => expect(onNewTask).toHaveBeenCalledTimes(1));
    expect(asked().map(({ body }) => (body as { login: string }).login)).toEqual([login]);
  });

  it.each(["present", "unknown"])("gives the button back the focus it lost while it was checking, when the answer is %s", async (state) => {
    let answer: (response: Response) => void = () => {};
    const { card, asked } = await show({ answers: { [ME]: () => new Promise((resolve) => (answer = resolve)) } });
    press(card);
    await waitFor(() => expect(asked()).toHaveLength(1));
    (document.activeElement as HTMLElement | null)?.blur();
    expect(document.activeElement).toBe(document.body);
    await act(async () => answer(json(200, { state, default_branch: "main" })));
    await waitFor(() => expect(document.activeElement).toBe(within(card).getByRole("button", { name: state === "unknown" ? "Try again" : "Create the config" })));
  });

  it("leaves the focus where the person moved it while it was checking", async () => {
    let answer: (response: Response) => void = () => {};
    const { card, asked } = await show({ answers: { [ME]: () => new Promise((resolve) => (answer = resolve)) } });
    press(card);
    await waitFor(() => expect(asked()).toHaveLength(1));
    const other = within(card).getAllByRole("button").find((found) => found.textContent !== "Checking…")!;
    other.focus();
    await act(async () => answer(json(200, { state: "present", default_branch: "main" })));
    await within(card).findByText(HAS_CONFIG);
    expect(document.activeElement).toBe(other);
  });

  it("goes on past a machine that cannot be reached", async () => {
    const { card, onNewTask } = await show({
      held: { [ME]: holding("bot"), [OTHER]: holding("bot") },
      answers: { [ME]: () => Promise.reject(new TypeError("Failed to fetch")), [OTHER]: absent },
    });
    press(card);
    await waitFor(() => expect(onNewTask).toHaveBeenCalledTimes(1));
  });
});
