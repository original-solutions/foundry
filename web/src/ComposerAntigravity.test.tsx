import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Composer, useCreateWorkspace } from "./Composer";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_SINCE } from "./generated/limits";
import type { AgentHeld, Provider } from "./generated/wire";
import { settings } from "./test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, withFleet } from "./test-utils";

const opened = vi.hoisted(() => ({ antigravity: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  CODEX_OPEN: { builds: false, seats: false, sessions: true },
  get ANTIGRAVITY_OPEN() {
    return opened.antigravity;
  },
}));
vi.mock("./TerminalPane", () => ({ TerminalPane: ({ id, machine }: { id: string; machine: string }) => <span>{`terminal ${id} on ${machine}`}</span> }));

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});
afterEach(() => {
  opened.antigravity = true;
  vi.unstubAllGlobals();
});

const NOTE = "Antigravity reads its own skills folder, not this machine's skills hub.";
const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low", "high"] }] };
const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }, { model: "gemini-4-neon-high" }], signed_in: true };
const hub = [{ name: "review", description: "Reviews" }];
const holds = (agents?: AgentHeld[], skills?: typeof hub) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents, hub: skills });
const machines = [
  { id: "m1", name: "studio", online: true },
  { id: "m2", name: "laptop", online: true },
  { id: "m3", name: "older", online: true },
];
const choices = { machine_settings: true, hosts: true, start_choices: true };

function Box({ here, there, unread }: { here: AgentHeld[]; there: AgentHeld[]; unread?: Provider[] }) {
  const launch = useCreateWorkspace();
  const given = settings({ accounts: { defaults: { provider: "claude", model: "opus", effort: "medium" } } });
  return withFleet(<Composer id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={given} held={holds(here, hub)} />, {
    state: {
      ...emptyState,
      synced: true,
      settings: given,
      capabilities: { m2: choices, m3: choices },
      held: { m1: holds(here, hub), m2: { ...holds(there), unread_agents: unread }, m3: holds([codex]) },
      protocol: ANTIGRAVITY_SINCE,
      protocols: { m2: ANTIGRAVITY_SINCE, m3: ANTIGRAVITY_SINCE - 1 },
    },
    here: "m1",
  });
}

const daemon = () =>
  fakeDaemon({
    "/api/machines": () => json(200, { me: "m1", machines }),
    "/api/workspaces": () => json(201, { id: "w9" }),
    "/api/workspaces/w9/sessions": () => json(201, { id: "s9" }),
    "POST /api/machines/m2/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }),
    "POST /api/machines/m2/accounts/sign-in/s1": () => json(200, { state: "machine_signed_in" }),
  }).reads;
const show = (here = [codex, agy], there = here, unread?: Provider[]) => renderApp(<Box here={here} there={there} unread={unread} />);
const type = (value: string) => fireEvent.change(document.getElementById("task") as HTMLElement, { target: { value } });
const modelButton = () => screen.getByRole("button", { name: /^Model/ });
const on = async (id: string) => fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: id } });
async function openPicker() {
  if (!screen.queryByTestId("model-picker-popover")) fireEvent.click(modelButton());
  return within(await screen.findByTestId("model-picker-popover"));
}
async function pick(provider: string, model?: string) {
  const popover = await openPicker();
  fireEvent.click(popover.getByRole("button", { name: provider }));
  if (model) fireEvent.click(within(popover.getByRole("group", { name: "Models" })).getByRole("button", { name: model }));
}
const effort = () => screen.queryByRole<HTMLSelectElement>("combobox", { name: "Effort" });
const start = () => screen.getByRole<HTMLButtonElement>("button", { name: "Start" });
const sessions = (calls: { url: string; body?: unknown }[]) => calls.filter((c) => c.url.endsWith("/sessions")).map((c) => c.body);

describe("the composer before Antigravity opens", () => {
  it("shows nothing of it, on any machine", async () => {
    opened.antigravity = false;
    daemon();
    await show();
    for (const id of ["m1", "m2", "m3"]) {
      await on(id);
      await openPicker();
      expect(document.body.textContent).not.toMatch(/antigravity/i);
    }
  });
});

describe("the composer on Antigravity", () => {
  it("starts it on a named machine with a reported model and says what pays", async () => {
    const calls = daemon();
    await show();
    type("look");
    await on("m2");
    await pick("Antigravity", "gemini-4-neon-high");
    expect(effort()).toBeNull();
    expect(screen.getByText("Google account on laptop")).toBeDefined();
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "gemini-4-neon-high", provider: "antigravity", prompt: "look" }]));
  });

  it("takes any model by name when none is reported", async () => {
    const calls = daemon();
    await show([{ ...agy, models: [] }]);
    type("look");
    await pick("Antigravity");
    expect(start().disabled).toBe(true);
    fireEvent.change((await openPicker()).getByRole("textbox", { name: "Model" }), { target: { value: "gemini-next" } });
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "gemini-next", provider: "antigravity", prompt: "look" }]));
  });

  it("stays picked on a machine that has not read its agy yet, and never starts Claude instead", async () => {
    const calls = daemon();
    await show([codex, agy], [codex], ["antigravity"]);
    type("look");
    await pick("Antigravity", "gemini-4-neon-high");
    await on("m2");
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "gemini-4-neon-high", provider: "antigravity", prompt: "look" }]));
  });

  it("says it reads its own skills folder where the machine has a hub", async () => {
    daemon();
    await show();
    await pick("Antigravity");
    expect(screen.getByText(NOTE)).toBeDefined();
    await on("m2");
    expect(screen.queryByText(NOTE)).toBeNull();
  });

  it("is not offered where Foundry chooses the machine", async () => {
    daemon();
    await show();
    await pick("Antigravity");
    await on("choose");
    expect((await openPicker()).queryByRole("button", { name: "Antigravity" })).toBeNull();
    expect(screen.queryByText(/Google account/)).toBeNull();
    expect(effort()).not.toBeNull();
  });

  it("sends each provider its own model and effort after two switches", async () => {
    const calls = daemon();
    await show();
    type("look");
    await pick("Codex", "gpt-5-codex");
    fireEvent.change(effort()!, { target: { value: "high" } });
    await pick("Antigravity", "gemini-4-neon-high");
    await pick("Codex");
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "gpt-5-codex", effort: "high", provider: "codex", prompt: "look" }]));
  });

  it("sends Antigravity nothing of Codex's after two switches", async () => {
    const calls = daemon();
    await show();
    type("look");
    await pick("Antigravity", "gemini-4-neon-high");
    await pick("Codex", "gpt-5-codex");
    fireEvent.change(effort()!, { target: { value: "high" } });
    await pick("Antigravity");
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "gemini-4-neon-high", provider: "antigravity", prompt: "look" }]));
  });
});

describe("the composer where Antigravity cannot start", () => {
  it("says it is not installed, or that the machine is older", async () => {
    daemon();
    await show([codex, agy], [codex]);
    await on("m2");
    expect((await openPicker()).getByText("Antigravity is not installed on laptop.")).toBeDefined();
    await on("m3");
    const popover = await openPicker();
    expect(popover.getByText("older runs an older Foundry, which cannot run Antigravity. Update it first.")).toBeDefined();
    expect(popover.queryByRole("button", { name: "Antigravity" })).toBeNull();
    expect(popover.queryByText(/not installed/)).toBeNull();
  });

  it("refuses an old version, and does not send it from the keyboard either", async () => {
    const calls = daemon();
    await show([{ ...agy, version: "1.6.3" }]);
    type("look");
    await pick("Antigravity");
    expect(screen.getByRole("alert").textContent).toBe("Antigravity CLI on studio is 1.6.3. Foundry needs 1.6.4 or later. Run agy update there.");
    expect(start().disabled).toBe(true);
    fireEvent.submit(document.getElementById("task")!.closest("form")!);
    await new Promise((done) => setTimeout(done, 20));
    expect(sessions(calls)).toEqual([]);
  });

  it("signs in on the machine picked", async () => {
    const calls = daemon();
    await show([agy], [{ ...agy, signed_in: false }]);
    type("look");
    await pick("Antigravity");
    expect(screen.queryByRole("alert")).toBeNull();
    await on("m2");
    expect(screen.getByRole("alert").textContent).toBe("Antigravity is not signed in on laptop.");
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect((await screen.findByTestId("signed-in-modal")).textContent).toContain("Antigravity is signed in on laptop.");
    expect(calls.find((c) => c.url.endsWith("/sign-in"))?.body).toEqual({ provider: "antigravity" });
    expect(sessions(calls)).toEqual([]);
  });
});
