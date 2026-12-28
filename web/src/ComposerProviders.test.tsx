import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Composer, useCreateWorkspace } from "./Composer";
import { ComposerDraftsContext, createComposerDrafts } from "./composerDraft";
import { emptyState } from "./fleet";
import { AGENT_PROVIDERS_SINCE, EFFORTS } from "./generated/limits";
import type { AgentHeld, Provider } from "./generated/wire";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

const codexOpen = vi.hoisted(() => ({ sessions: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  CODEX_OPEN: {
    builds: false,
    seats: false,
    get sessions() {
      return codexOpen.sessions;
    },
  },
}));

beforeEach(() => localStorage.clear());
afterEach(() => {
  codexOpen.sessions = true;
  vi.unstubAllGlobals();
});

const HUB_NOTE = "Codex reads its own skills folder, not this machine's skills hub.";
const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const shop = { ...demo, repo: "https://github.com/o/shop" };
const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low", "high"] }, { model: "gpt-5-mini", efforts: ["low"] }] };
const hub = [{ name: "review", description: "Reviews" }];
const machine = (agents?: AgentHeld[], skills?: typeof hub) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents, hub: skills });
const machines = [
  { id: "m1", name: "studio", online: true },
  { id: "m2", name: "laptop", online: true },
  { id: "m3", name: "foundry-w4", online: true },
  { id: "m4", name: "older", online: true },
  { id: "m5", name: "oldest", online: true },
];
const choices = { machine_settings: true, hosts: true, start_choices: true };

function Box({ here = codex, unread, schedulable = false, vims = false, attachable = false }: { here?: AgentHeld; unread?: Provider[]; schedulable?: boolean; vims?: boolean; attachable?: boolean }) {
  const launch = useCreateWorkspace();
  const given = settings({
    accounts: { defaults: { provider: "claude", model: "opus", effort: "medium" } },
    project_host: vims ? { p1: { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" } } : {},
  });
  return withFleet(<Composer id="task" projects={[vims ? shop : demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={given} held={{ ...machine([here], hub), vims }} schedulable={schedulable} attachable={attachable} />, {
    state: {
      ...emptyState,
      synced: true,
      settings: given,
      capabilities: { m2: choices, m3: choices, m4: choices },
      held: { m1: machine([here], hub), m2: machine([codex]), m3: { ...machine(), unread_agents: unread }, m4: machine([codex]), m5: machine() },
      protocol: AGENT_PROVIDERS_SINCE,
      protocols: { m2: AGENT_PROVIDERS_SINCE, m3: AGENT_PROVIDERS_SINCE, m4: AGENT_PROVIDERS_SINCE - 1, m5: AGENT_PROVIDERS_SINCE - 1 },
    },
    here: "m1",
  });
}

const daemon = () =>
  fakeDaemon({
    "/api/machines": () => json(200, { me: "m1", machines }),
    "/api/workspaces": () => json(201, { id: "w9" }),
    "/api/workspaces/w9/sessions": () => json(201, { id: "s9" }),
    "/api/schedules": () => json(201, { id: "s1", next: null }),
  }).reads;

const type = (value: string) => fireEvent.change(document.getElementById("task") as HTMLElement, { target: { value } });
const effortBox = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Effort" });
const efforts = () => [...effortBox().options].map((o) => o.textContent);
const modelButton = () => screen.getByRole("button", { name: /^Model / });
const on = async (id: string) => {
  const box = await screen.findByRole("combobox", { name: "Machine" });
  fireEvent.change(box, { target: { value: id } });
};

async function openPicker() {
  if (!screen.queryByTestId("model-picker-popover")) fireEvent.click(modelButton());
  return within(await screen.findByTestId("model-picker-popover"));
}

async function pickCodex(model?: string) {
  const popover = await openPicker();
  fireEvent.click(popover.getByRole("button", { name: "Codex" }));
  if (model) fireEvent.click(within(popover.getByRole("group", { name: "Models" })).getByRole("button", { name: model }));
  else fireEvent.click(modelButton());
}

const sessions = (calls: { url: string; body?: unknown }[]) => calls.filter((c) => c.url.endsWith("/sessions")).map((c) => c.body);
const created = (calls: { url: string; body?: unknown }[]) => calls.find((c) => c.url === "/api/workspaces" && c.body !== undefined)?.body;

const attachNotes = () => fireEvent.change(document.querySelector('input[type="file"]') as HTMLElement, { target: { files: [new File(["x"], "notes.txt")] } });
const startButton = () => screen.getByRole<HTMLButtonElement>("button", { name: "Start" });

describe("the Composer before Codex opens", () => {
  it("asks what Claude should do with the files", async () => {
    codexOpen.sessions = false;
    daemon();
    await renderApp(<Box attachable />);
    attachNotes();
    expect(await screen.findByText("Say what Claude should do with the files")).toBeDefined();
    expect(startButton().title).toBe("Say what Claude should do with the files");
  });

  it("names Claude alone and says nothing of Codex", async () => {
    codexOpen.sessions = false;
    daemon();
    await renderApp(<Box />);
    await on("m3");
    const popover = await openPicker();
    expect(popover.getByTestId("provider").textContent).toBe("Claude");
    expect(document.body.textContent).not.toContain("Codex");
    expect(efforts()).toEqual(EFFORTS);
  });

  it("shows the default model name as stored, an empty one included", async () => {
    codexOpen.sessions = false;
    daemon();
    await renderApp(
      <ComposerDraftsContext.Provider value={createComposerDrafts("")}>
        <Box />
      </ComposerDraftsContext.Provider>,
    );
    expect((await screen.findByRole("button", { name: /^Model/ })).textContent).toBe("");
  });
});

describe("where the Composer offers Codex", () => {
  it("offers it on this machine and on a named machine that reports it", async () => {
    daemon();
    await renderApp(<Box />);
    expect((await openPicker()).getByRole("button", { name: "Codex" })).toBeDefined();
    fireEvent.click(modelButton());
    await on("m2");
    expect((await openPicker()).getByRole("button", { name: "Codex" })).toBeDefined();
  });

  it("says Codex is not installed on a named machine that reports none", async () => {
    daemon();
    await renderApp(<Box />);
    await on("m3");
    const popover = await openPicker();
    expect(popover.getByText("Codex is not installed on foundry-w4.")).toBeDefined();
    expect(popover.queryByRole("button", { name: "Codex" })).toBeNull();
  });

  it.each(["choose", "m4", "m5"])("does not offer it for %s", async (id) => {
    daemon();
    await renderApp(<Box />);
    await on(id);
    const popover = await openPicker();
    expect(popover.queryByRole("button", { name: "Codex" })).toBeNull();
    expect(popover.queryByText(/not installed/)).toBeNull();
  });

  it("does not offer it for Vims, which starts on Claude's model", async () => {
    const calls = daemon();
    await renderApp(<Box vims />);
    await pickCodex("gpt-5-mini");
    await on("vims");
    expect(modelButton().getAttribute("aria-label")).toBe("Model opus");
    const popover = await openPicker();
    expect(popover.queryByText(/Codex/)).toBeNull();
    fireEvent.click(modelButton());
    type("Fix it");
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(created(calls)).toBeDefined());
    const sent = JSON.stringify([created(calls), sessions(calls)]);
    expect(sent).toContain('"model":"opus"');
    expect(sent).not.toMatch(/codex|provider|gpt-/);
  });

  it("does not offer it for a schedule, which keeps Claude's model and effort", async () => {
    const calls = daemon();
    await renderApp(<Box schedulable />);
    await pickCodex("gpt-5-mini");
    type("Bump the deps");
    fireEvent.change(screen.getByLabelText("Repeat"), { target: { value: "day" } });
    expect(modelButton().getAttribute("aria-label")).toBe("Model opus");
    const popover = await openPicker();
    expect(popover.queryByRole("button", { name: "Codex" })).toBeNull();
    fireEvent.click(modelButton());
    fireEvent.click(screen.getByRole("button", { name: "Schedule" }));
    await waitFor(() => expect(calls.some((c) => c.url === "/api/schedules")).toBe(true));
    const body = calls.find((c) => c.url === "/api/schedules")?.body;
    expect(body).toMatchObject({ model: "opus", effort: "medium" });
    expect(JSON.stringify(body)).not.toContain("codex");
  });
});

describe("a Codex start from the Composer", () => {
  it("sends the provider, the picked model and one of its efforts on the start alone", async () => {
    const calls = daemon();
    await renderApp(<Box />);
    await on("m2");
    await pickCodex();
    expect(modelButton().getAttribute("aria-label")).toBe("Model gpt-5-codex");
    expect(efforts()).toEqual(["auto", "low", "high"]);
    expect(effortBox().value).toBe("");
    fireEvent.change(effortBox(), { target: { value: "high" } });
    type("Fix it");
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(sessions(calls)).toHaveLength(1));
    expect(sessions(calls)[0]).toEqual({ model: "gpt-5-codex", effort: "high", provider: "codex", prompt: "Fix it" });
    expect(created(calls)).toMatchObject({ machine: "m2" });
    expect(JSON.stringify(created(calls))).not.toContain("codex");
  });

  it("sends no effort for auto, and drops one the next model does not take", async () => {
    const calls = daemon();
    await renderApp(<Box />);
    await pickCodex();
    fireEvent.change(effortBox(), { target: { value: "high" } });
    fireEvent.click(within((await openPicker()).getByRole("group", { name: "Models" })).getByRole("button", { name: "gpt-5-mini" }));
    expect(efforts()).toEqual(["auto", "low"]);
    type("Fix it");
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(sessions(calls)).toHaveLength(1));
    expect(sessions(calls)[0]).toEqual({ model: "gpt-5-mini", provider: "codex", prompt: "Fix it" });
  });

  it("takes any model name and every effort when the machine reports none, and does not start without a name", async () => {
    const calls = daemon();
    await renderApp(<Box here={{ provider: "codex", models: [] }} />);
    const popover = await openPicker();
    fireEvent.click(popover.getByRole("button", { name: "Codex" }));
    type("Fix it");
    expect(efforts()).toEqual(["auto", ...EFFORTS]);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Start" }).disabled).toBe(true);
    fireEvent.change(popover.getByRole("textbox", { name: "Model" }), { target: { value: " gpt-next " } });
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(sessions(calls)).toHaveLength(1));
    expect(sessions(calls)[0]).toEqual({ model: "gpt-next", provider: "codex", prompt: "Fix it" });
  });

  it("goes back to Claude's own model on a machine without Codex, and sends no provider", async () => {
    const calls = daemon();
    await renderApp(<Box />);
    await pickCodex("gpt-5-mini");
    await on("m3");
    expect(modelButton().getAttribute("aria-label")).toBe("Model opus");
    expect(effortBox().value).toBe("medium");
    type("Fix it");
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(sessions(calls)).toHaveLength(1));
    expect(sessions(calls)[0]).toEqual({ model: "opus", effort: "medium", prompt: "Fix it" });
  });

  it("stays picked on a machine that has not read its Codex yet, and never starts Claude instead", async () => {
    const calls = daemon();
    await renderApp(<Box unread={["codex"]} />);
    await pickCodex("gpt-5-mini");
    await on("m3");
    expect(modelButton().getAttribute("aria-label")).toBe("Model gpt-5-mini");
    type("Fix it");
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() => expect(sessions(calls)).toHaveLength(1));
    expect(sessions(calls)[0]).toEqual({ model: "gpt-5-mini", provider: "codex", prompt: "Fix it" });
  });

  it("starts each item of a split task on Codex", async () => {
    const calls = daemon();
    await renderApp(<Box />);
    await pickCodex();
    type("- Fix the footer\n- Tidy the readme");
    fireEvent.click(screen.getByRole("button", { name: "Split into 2 tasks" }));
    expect(screen.getByText("A workspace for each item, with Codex at work on it.")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Start 2" }));
    await waitFor(() => expect(sessions(calls)).toHaveLength(2));
    for (const body of sessions(calls)) expect(body).toMatchObject({ model: "gpt-5-codex", provider: "codex" });
  });
});

describe("files attached for Codex in the Composer", () => {
  it("asks what the chosen agent should do with them, on screen and on Start", async () => {
    daemon();
    await renderApp(<Box attachable />);
    attachNotes();
    expect(await screen.findByText("Say what Claude should do with the files")).toBeDefined();
    await pickCodex();
    expect(screen.getByText("Say what Codex should do with the files")).toBeDefined();
    expect(startButton().title).toBe("Say what Codex should do with the files");
    expect(screen.queryByText("Say what Claude should do with the files")).toBeNull();
    type("Look");
    expect(startButton().disabled).toBe(false);
    expect(screen.queryByText("Say what Codex should do with the files")).toBeNull();
  });
});

describe("Codex's skills in the Composer", () => {
  it("suggests the hub's commands to Claude and not to Codex, and says why", async () => {
    daemon();
    await renderApp(<Box />);
    type("/rev");
    expect(await screen.findByRole("listbox", { name: "Skills" })).toBeDefined();
    expect(screen.queryByText(HUB_NOTE)).toBeNull();
    await pickCodex();
    type("/revi");
    expect(screen.queryByRole("listbox", { name: "Skills" })).toBeNull();
    expect(screen.getByText(HUB_NOTE)).toBeDefined();
  });

  it("starts a skill's command on Codex where the machine's hub has no such skill", async () => {
    const calls = daemon();
    await renderApp(<Box />);
    await on("m2");
    type("/review the diff");
    const start = screen.getByRole<HTMLButtonElement>("button", { name: "Start" });
    expect(await screen.findByText("laptop has no review skill. Pick a machine that has it, or let Foundry choose.")).toBeDefined();
    expect(start.disabled).toBe(true);
    await pickCodex();
    expect(screen.queryByText(/has no review skill/)).toBeNull();
    expect(start.disabled).toBe(false);
    fireEvent.click(start);
    await waitFor(() => expect(sessions(calls)).toHaveLength(1));
    expect(sessions(calls)[0]).toEqual({ model: "gpt-5-codex", provider: "codex", prompt: "/review the diff" });
  });

  it("says nothing of a hub on a machine without one", async () => {
    daemon();
    await renderApp(<Box />);
    await on("m2");
    await pickCodex();
    expect(modelButton().getAttribute("aria-label")).toBe("Model gpt-5-codex");
    expect(screen.queryByText(HUB_NOTE)).toBeNull();
  });
});
