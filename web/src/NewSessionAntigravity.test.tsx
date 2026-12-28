import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NewSession } from "./NewSession";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld, Provider } from "./generated/wire";
import { fakeDaemon, FakeSocket, json, mockFetch, renderApp, withFleet } from "./test-utils";

const opened = vi.hoisted(() => ({ antigravity: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  CODEX_OPEN: { builds: false, seats: false, sessions: true },
  get ANTIGRAVITY_OPEN() {
    return opened.antigravity;
  },
}));
vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, machine, onEnded }: { id: string; machine: string; onEnded: () => void }) => (
    <button type="button" onClick={onEnded}>{`terminal ${id} on ${machine}`}</button>
  ),
}));

beforeEach(() => FakeSocket.install());
afterEach(() => {
  opened.antigravity = true;
  vi.unstubAllGlobals();
});

const record = (provider: AccountRecord["provider"], identity: string, email: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({ id: `m1-${identity}`, owner: "m1", provider, identity, email, directory: `/h/${identity}`, status: "ready", ...extra });
const login = record("claude", "org/a", "alex@acme.dev");
const plan = record("codex", "chatgpt/Work", "Work");
const metered = record("codex", "key/2", "Metered", { kind: "api_key" });
const codex: AgentHeld = { provider: "codex", version: "0.50.0", models: [{ model: "gpt-5-codex", efforts: ["low", "high"] }, { model: "gpt-5-mini", efforts: ["medium"] }] };
const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }, { model: "gemini-4-neon-high" }], signed_in: true };
const HUB = [{ name: "weekly-deps", description: "Bump every dependency." }];
const GATEWAY = { key: true, management: false, url: "stored" as const };

interface Machine {
  agents?: AgentHeld[];
  unread?: Provider[];
  hub?: typeof HUB;
  gateway?: typeof GATEWAY | null;
  protocol?: number;
}

function page({ agents = [codex, agy], unread, hub, gateway = null, protocol = ANTIGRAVITY_SINCE }: Machine) {
  return withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />, {
    here: "m1",
    state: {
      ...emptyState,
      synced: true,
      protocol,
      capabilities: { m1: { machine_settings: true, hosts: true, start_choices: true } },
      accounts: [login, plan, metered],
      held: { m1: { logins: [], skill: false, default: null, gateway, vims: null, hub, agents, unread_agents: unread } },
    },
  });
}

async function dialogOf(machine: Machine = {}) {
  await renderApp(page(machine));
  fireEvent.click(await screen.findByRole("button", { name: "New session" }));
  return screen.findByRole("dialog");
}
const triggerOf = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^(Claude|Codex|Antigravity)( · |$)/ });
async function picker(dialog: HTMLElement) {
  if (screen.queryByTestId("model-picker-popover") === null) fireEvent.click(triggerOf(dialog));
  return within(await screen.findByTestId("model-picker-popover"));
}
async function provider(dialog: HTMLElement, name: string) {
  const popover = await picker(dialog);
  fireEvent.click(popover.getByRole("button", { name }));
  return popover;
}
async function onAntigravity(machine?: Machine) {
  const dialog = await dialogOf(machine);
  return { dialog, popover: await provider(dialog, "Antigravity") };
}
const startButton = (dialog: HTMLElement) => within(dialog).getByRole<HTMLButtonElement>("button", { name: "Start session" });
async function sent(dialog: HTMLElement, calls: { body?: unknown }[]) {
  fireEvent.click(startButton(dialog));
  await waitFor(() => expect(calls).toHaveLength(1));
  return calls[0]!.body;
}
const providersIn = (popover: ReturnType<typeof within>) => within(popover.getByRole("group", { name: "Provider" })).getAllByRole("button").map((b) => b.textContent);

describe("New Session before Antigravity opens", () => {
  it("shows nothing of it, whatever the machine reports", async () => {
    opened.antigravity = false;
    for (const machine of [{ hub: HUB }, { agents: [codex] }, { protocol: ANTIGRAVITY_SINCE - 1 }, { agents: [] }]) {
      const view = await renderApp(page(machine));
      fireEvent.click(await screen.findByRole("button", { name: "New session" }));
      await picker(await screen.findByRole("dialog"));
      expect(document.body.textContent).not.toMatch(/antigravity/i);
      view.unmount();
    }
  });
});

describe("New Session on Antigravity", () => {
  it("offers it with the reported models, no effort and no account to pick", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onAntigravity({ gateway: GATEWAY });
    expect(providersIn(popover)).toEqual(["Claude", "Codex", "Antigravity"]);
    expect(within(popover.getByRole("group", { name: "Models" })).getAllByRole("button").map((b) => b.textContent)).toEqual(["gemini-4-neon-low", "gemini-4-neon-high"]);
    expect(popover.queryByRole("combobox", { name: "Effort" })).toBeNull();
    expect(triggerOf(dialog).textContent).toBe("Antigravity · gemini-4-neon-low");
    expect(within(dialog).getByText("Google account on foundry-w4")).toBeDefined();
    expect(within(dialog).queryByText("Gateway")).toBeNull();
    expect(within(dialog).queryByRole("button", { name: /^Account/ })).toBeNull();
    fireEvent.click(popover.getByRole("button", { name: "gemini-4-neon-high" }));
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-4-neon-high", provider: "antigravity" });
  });

  it("is offered where Codex is not installed", async () => {
    const { popover } = await onAntigravity({ agents: [agy] });
    expect(providersIn(popover)).toEqual(["Claude", "Antigravity"]);
    expect(popover.getByText("Codex is not installed on foundry-w4.")).toBeDefined();
  });

  it("takes any model by name when none is reported, and needs one", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onAntigravity({ agents: [{ ...agy, models: [] }] });
    expect(startButton(dialog).disabled).toBe(true);
    fireEvent.change(popover.getByRole("textbox", { name: "Model" }), { target: { value: "gemini-next" } });
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-next", provider: "antigravity" });
  });

  it("starts it on a machine that has not read its agy yet, which decides for itself", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onAntigravity({ agents: [codex], unread: ["antigravity"] });
    expect(providersIn(popover)).toEqual(["Claude", "Codex", "Antigravity"]);
    expect(popover.queryByText(/is not installed on/)).toBeNull();
    expect(within(dialog).queryByRole("alert")).toBeNull();
    fireEvent.change(popover.getByRole("textbox", { name: "Model" }), { target: { value: "gemini-next" } });
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-next", provider: "antigravity" });
  });

  it("says it reads its own skills folder only where the machine has a hub", async () => {
    const words = "Antigravity reads its own skills folder, not this machine's skills hub.";
    const { dialog } = await onAntigravity({ hub: HUB });
    expect(within(dialog).getByText(words)).toBeDefined();
    await provider(dialog, "Codex");
    expect(within(dialog).queryByText(words)).toBeNull();
    expect(within(dialog).getByText("Codex reads its own skills folder, not this machine's skills hub.")).toBeDefined();
  });

  it("shows no skills note without a hub", async () => {
    const { dialog } = await onAntigravity();
    expect(within(dialog).queryByText(/skills folder/)).toBeNull();
  });
});

describe("New Session where Antigravity cannot start", () => {
  it("does not offer it where agy is not installed", async () => {
    const popover = await picker(await dialogOf({ agents: [codex] }));
    expect(providersIn(popover)).toEqual(["Claude", "Codex"]);
    expect(popover.getByText("Antigravity is not installed on foundry-w4.")).toBeDefined();
  });

  it("says a machine below the protocol runs an older Foundry, not that agy is missing", async () => {
    const popover = await picker(await dialogOf({ agents: [codex], protocol: ANTIGRAVITY_SINCE - 1 }));
    expect(providersIn(popover)).toEqual(["Claude", "Codex"]);
    expect(popover.getByText("foundry-w4 runs an older Foundry, which cannot run Antigravity. Update it first.")).toBeDefined();
    expect(popover.queryByText(/not installed/)).toBeNull();
  });

  it("refuses a version below 1.6.4 before a missing sign-in", async () => {
    const { dialog } = await onAntigravity({ agents: [{ ...agy, version: "1.6.3", signed_in: false }] });
    const refusal = within(dialog).getByRole("alert");
    expect(refusal.textContent).toBe("Antigravity CLI on foundry-w4 is 1.6.3. Foundry needs 1.6.4 or later. Run agy update there.");
    expect(refusal.querySelector("code")?.textContent).toBe("agy update");
    expect(refusal.querySelector("code")?.className).toContain("bg-(--set-card)");
    expect(startButton(dialog).disabled).toBe(true);
    expect(within(dialog).queryByRole("button", { name: "Sign in" })).toBeNull();
  });

  it("does not send a refused start when the form is submitted another way", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog } = await onAntigravity({ agents: [{ ...agy, signed_in: false }] });
    fireEvent.submit(dialog.querySelector("form")!);
    await new Promise((done) => setTimeout(done, 20));
    expect(calls).toEqual([]);
  });

  it("drops the refusal when Claude is picked", async () => {
    const { dialog } = await onAntigravity({ agents: [{ ...agy, signed_in: false }] });
    expect(within(dialog).getByRole("alert").textContent).toBe("Antigravity is not signed in on foundry-w4.");
    await provider(dialog, "Claude");
    expect(within(dialog).queryByRole("alert")).toBeNull();
    expect(startButton(dialog).disabled).toBe(false);
  });

  it("takes 1.6.10 and refuses nothing for a status that is not known", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog } = await onAntigravity({ agents: [{ ...agy, version: "1.6.10", signed_in: undefined }] });
    expect(within(dialog).queryByRole("alert")).toBeNull();
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-4-neon-low", provider: "antigravity" });
  });

  it("signs in from the refusal", async () => {
    const daemon = fakeDaemon({
      "POST /api/machines/m1/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }),
      "POST /api/machines/m1/accounts/sign-in/s1": () => json(200, { state: "machine_signed_in" }),
    });
    const { dialog } = await onAntigravity({ agents: [{ ...agy, signed_in: false }] });
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in" }));
    const done = await screen.findByTestId("signed-in-modal");
    expect(done.textContent).toContain("Antigravity is signed in on foundry-w4.");
    expect(daemon.reads.find((c) => c.url.endsWith("/sign-in"))?.body).toEqual({ provider: "antigravity" });
  });
});

describe("New Session when a start on Antigravity fails", () => {
  it.each(["account_turn_failed", "account_signed_out"])("shows %s as plain words, with no account to act on", async (reason) => {
    const calls = mockFetch(json(503, { error: "agy did not answer.", reason }), json(201, { id: "s2" }));
    const { dialog } = await onAntigravity();
    fireEvent.click(startButton(dialog));
    expect((await within(dialog).findByRole("alert")).textContent).toContain("agy did not answer.");
    for (const name of ["Try again", "Sign in again", "Pick another account"]) expect(within(dialog).queryByRole("button", { name })).toBeNull();
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]!.body).toEqual({ model: "gemini-4-neon-low", provider: "antigravity" });
  });

  it("clears the failure once the machine is signed in", async () => {
    fakeDaemon({
      "POST /api/workspaces/w1/sessions": () => json(503, { error: "agy did not answer." }),
      "POST /api/machines/m1/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }),
      "POST /api/machines/m1/accounts/sign-in/s1": () => json(200, { state: "machine_signed_in" }),
    });
    let report: (agents: AgentHeld[]) => void = () => undefined;
    function Reported() {
      const [agents, setAgents] = useState([agy]);
      report = setAgents;
      return page({ agents });
    }
    await renderApp(<Reported />);
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByTestId("new-session-dialog");
    await provider(dialog, "Antigravity");
    fireEvent.click(startButton(dialog));
    expect((await within(dialog).findByRole("alert")).textContent).toContain("agy did not answer.");
    act(() => report([{ ...agy, signed_in: false }]));
    expect(within(dialog).getAllByRole("alert")).toHaveLength(2);
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in" }));
    fireEvent.click(within(await screen.findByTestId("signed-in-modal")).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByTestId("signed-in-modal")).toBeNull());
    expect(within(dialog).getAllByRole("alert").map((a) => a.textContent)).toEqual(["Antigravity is not signed in on foundry-w4."]);
  });
});

describe("New Session when the provider is switched twice", () => {
  const pickCodex = async (dialog: HTMLElement) => {
    const popover = await provider(dialog, "Codex");
    fireEvent.click(popover.getByRole("button", { name: "gpt-5-codex" }));
    const effort = (await picker(dialog)).getByRole("combobox", { name: "Effort" });
    fireEvent.change(effort, { target: { value: "high" } });
    fireEvent.click(triggerOf(dialog));
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    fireEvent.pointerDown(within(dialog).getByRole("button", { name: /^Account/ }), { button: 0, ctrlKey: false });
    fireEvent.click(within(await screen.findByTestId("account-menu")).getByRole("menuitemradio", { name: /Metered/ }));
    await waitFor(() => expect(screen.queryByTestId("account-menu")).toBeNull());
  };

  it("sends Codex its own model, effort and account after Antigravity", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await dialogOf();
    await pickCodex(dialog);
    const popover = await provider(dialog, "Antigravity");
    fireEvent.click(popover.getByRole("button", { name: "gemini-4-neon-high" }));
    await provider(dialog, "Codex");
    expect(await sent(dialog, calls)).toEqual({ model: "gpt-5-codex", provider: "codex", effort: "high", account: "key/2" });
  });

  it("sends Antigravity its own model and nothing of Codex's", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onAntigravity();
    fireEvent.click(popover.getByRole("button", { name: "gemini-4-neon-high" }));
    await pickCodex(dialog);
    await provider(dialog, "Antigravity");
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-4-neon-high", provider: "antigravity" });
  });
});
