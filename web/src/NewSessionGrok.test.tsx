import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NewSession } from "./NewSession";
import { emptyState } from "./fleet";
import { EFFORTS, GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { endTest, fakeDaemon, FakeSocket, json, mockFetch, renderApp, withFleet } from "./test-utils";

vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, machine, onEnded }: { id: string; machine: string; onEnded: () => void }) => (
    <button type="button" onClick={onEnded}>{`terminal ${id} on ${machine}`}</button>
  ),
}));

beforeEach(() => FakeSocket.install());
afterEach(async () => {
  await endTest();
});

const grokAccount = (label: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({ id: `r-${label}`, owner: "m1", provider: "grok", kind: "subscription", identity: `grok/${label}`, email: label, directory: `/h/${label}`, status: "ready", ...extra });
const home = grokAccount("home");
const work = grokAccount("Work");
const grok: AgentHeld = { provider: "grok", version: "1.0.116" };
const HUB = [{ name: "weekly-deps", description: "Bump every dependency." }];
const GATEWAY = { key: true, management: false, url: "stored" as const };

interface Machine {
  agents?: AgentHeld[];
  accounts?: AccountRecord[];
  hub?: typeof HUB;
  gateway?: typeof GATEWAY | null;
  protocol?: number;
}

function page({ agents = [grok], accounts = [work, home], hub, gateway = null, protocol = GROK_SINCE }: Machine) {
  return withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "studio" }} />, {
    here: "m1",
    machines: [{ id: "m1", name: "studio", listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] }],
    state: {
      ...emptyState,
      synced: true,
      protocol,
      capabilities: { m1: { machine_settings: true, hosts: true, start_choices: true } },
      accounts,
      held: { m1: { logins: [], skill: false, default: null, gateway, vims: null, hub, agents } },
    },
  });
}

async function dialogOf(machine: Machine = {}) {
  await renderApp(page(machine));
  fireEvent.click(await screen.findByRole("button", { name: "New session" }));
  return screen.findByRole("dialog");
}
const triggerOf = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^(Claude|Codex|Grok)( · |$)/ });
async function picker(dialog: HTMLElement) {
  if (screen.queryByTestId("model-picker-popover") === null) fireEvent.click(triggerOf(dialog));
  return within(await screen.findByTestId("model-picker-popover"));
}
async function onGrok(machine?: Machine) {
  const dialog = await dialogOf(machine);
  const popover = await picker(dialog);
  fireEvent.click(popover.getByRole("button", { name: "Grok" }));
  return { dialog, popover };
}
const accountButton = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^Account/ });
async function pickAccount(dialog: HTMLElement, label: string) {
  fireEvent.keyDown(accountButton(dialog), { key: "Enter" });
  const menu = within(await screen.findByTestId("account-menu"));
  const labels = menu.getAllByRole("menuitemradio").map((item) => item.textContent);
  fireEvent.click(menu.getByRole("menuitemradio", { name: new RegExp(label) }));
  return labels;
}
const startButton = (dialog: HTMLElement) => within(dialog).getByRole<HTMLButtonElement>("button", { name: "Start session" });
async function sent(dialog: HTMLElement, calls: { body?: unknown }[]) {
  fireEvent.click(startButton(dialog));
  await waitFor(() => expect(calls).toHaveLength(1));
  return calls[0]!.body;
}

describe("New Session on Grok", () => {
  it("starts on Grok's own default model and the first account by label, named in the request", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog } = await onGrok({ gateway: GATEWAY });
    expect(accountButton(dialog).textContent).toContain("home");
    expect(accountButton(dialog).textContent).not.toContain("automatic");
    expect(within(dialog).queryByText("Gateway")).toBeNull();
    expect(await sent(dialog, calls)).toEqual({ model: "", provider: "grok", account: "grok/home" });
  });

  it("takes any model by name and every effort", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onGrok();
    fireEvent.change(popover.getByRole("textbox", { name: "Model" }), { target: { value: " grok-next " } });
    const effort = popover.getByRole("combobox", { name: "Effort" });
    const offered = within(effort).getAllByRole("option").map((option) => option.textContent?.toLowerCase());
    expect(offered).toEqual(["auto", ...EFFORTS]);
    fireEvent.change(effort, { target: { value: "max" } });
    expect(await sent(dialog, calls)).toEqual({ model: "grok-next", provider: "grok", effort: "max", account: "grok/home" });
  });

  it("offers this machine's accounts by label, without the removed ones, and sends the one picked", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog } = await onGrok({ accounts: [work, grokAccount("gone", { removed: true }), grokAccount("elsewhere", { owner: "m2" }), home] });
    expect(await pickAccount(dialog, "Work")).toEqual([expect.stringContaining("home"), expect.stringContaining("Work")]);
    expect(await sent(dialog, calls)).toEqual({ model: "", provider: "grok", account: "grok/Work" });
  });

  it("says it reads its own skills folders only where the machine has a hub", async () => {
    const words = "Grok reads its own skills folders, not this machine's skills hub.";
    const { dialog, popover } = await onGrok({ hub: HUB });
    expect(within(dialog).getByText(words)).toBeDefined();
    fireEvent.click(popover.getByRole("button", { name: "Claude" }));
    expect(within(dialog).queryByText(words)).toBeNull();
  });

  it("shows no skills note without a hub", async () => {
    const { dialog } = await onGrok();
    expect(within(dialog).queryByText(/skills folders/)).toBeNull();
  });
});

describe("New Session with the models this machine's Grok accounts can use", () => {
  const listing: AgentHeld = { ...grok, models: [{ model: "grok-4.7" }, { model: "grok-4.5" }] };
  const rows = (popover: ReturnType<typeof within>) => within(popover.getByRole("group", { name: "Models" })).getAllByRole("button");
  const pressed = (popover: ReturnType<typeof within>) => rows(popover).filter((row) => row.getAttribute("aria-pressed") === "true").map((row) => row.textContent);

  it("offers them under Grok's own default, with every effort, and sends the one picked", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onGrok({ agents: [listing] });
    expect(popover.queryByRole("textbox", { name: "Model" })).toBeNull();
    expect(rows(popover).map((row) => row.textContent)).toEqual(["Grok's own default", "grok-4.7", "grok-4.5"]);
    expect(pressed(popover)).toEqual(["Grok's own default"]);
    const effort = popover.getByRole("combobox", { name: "Effort" });
    expect(within(effort).getAllByRole("option").map((option) => option.textContent?.toLowerCase())).toEqual(["auto", ...EFFORTS]);
    fireEvent.change(effort, { target: { value: "max" } });
    fireEvent.click(popover.getByRole("button", { name: "grok-4.5" }));
    expect(pressed(await picker(dialog))).toEqual(["grok-4.5"]);
    expect(await sent(dialog, calls)).toEqual({ model: "grok-4.5", provider: "grok", effort: "max", account: "grok/home" });
  });

  it("goes back to Grok's own default after another model was picked", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onGrok({ agents: [listing] });
    fireEvent.click(popover.getByRole("button", { name: "grok-4.5" }));
    const again = await picker(dialog);
    fireEvent.change(again.getByRole("textbox", { name: "Search models" }), { target: { value: "own default" } });
    fireEvent.click(again.getByRole("button", { name: "Grok's own default" }));
    expect(pressed(await picker(dialog))).toEqual(["Grok's own default"]);
    expect(await sent(dialog, calls)).toEqual({ model: "", provider: "grok", account: "grok/home" });
  });

  it("still shows and sends a typed model that the machine's list does not have when it arrives", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    function ListArrives() {
      const [agents, setAgents] = useState([grok]);
      return (
        <>
          <button type="button" onClick={() => setAgents([listing])}>
            the list arrives
          </button>
          {page({ agents })}
        </>
      );
    }
    await renderApp(<ListArrives />);
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    const popover = await picker(dialog);
    fireEvent.click(popover.getByRole("button", { name: "Grok" }));
    fireEvent.change(popover.getByRole("textbox", { name: "Model" }), { target: { value: "grok-next" } });
    fireEvent.click(screen.getByText("the list arrives"));
    const listed = await picker(dialog);
    expect(rows(listed).map((row) => row.textContent)).toEqual(["Grok's own default", "grok-4.7", "grok-4.5", "grok-next"]);
    expect(pressed(listed)).toEqual(["grok-next"]);
    expect(await sent(dialog, calls)).toEqual({ model: "grok-next", provider: "grok", account: "grok/home" });
  });
});

describe("New Session where Grok cannot start", () => {
  it("does not offer it where it is not installed", async () => {
    const popover = await picker(await dialogOf({ agents: [] }));
    expect(popover.queryByRole("button", { name: "Grok" })).toBeNull();
    expect(popover.getByText("Grok is not installed on studio.")).toBeDefined();
  });

  it("asks for a newer Foundry on an older machine", async () => {
    const popover = await picker(await dialogOf({ protocol: GROK_SINCE - 1 }));
    expect(popover.queryByRole("button", { name: "Grok" })).toBeNull();
    expect(popover.getByText("studio runs an older Foundry, which cannot run Grok. Update it first.")).toBeDefined();
  });

  it("refuses a Grok that is too old before it looks at the accounts", async () => {
    const { dialog } = await onGrok({ agents: [{ ...grok, version: "1.0.115" }], accounts: [] });
    expect(within(dialog).getByRole("alert").textContent).toBe("Grok on studio is 1.0.115. Foundry needs 1.0.116 or later. Run grok update there.");
    expect(within(dialog).queryByRole("button", { name: "Add account" })).toBeNull();
    expect(startButton(dialog).disabled).toBe(true);
  });

  it("takes 1.0.1000 as newer than 1.0.116", async () => {
    const { dialog } = await onGrok({ agents: [{ ...grok, version: "1.0.1000" }] });
    expect(within(dialog).queryByRole("alert")).toBeNull();
    expect(startButton(dialog).disabled).toBe(false);
  });

  it("offers Add account where the machine has none, on that machine and on Grok", async () => {
    const { reads } = fakeDaemon({ "POST /api/machines/m1/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }), "POST /api/machines/m1/accounts/sign-in/s1/cancel": () => json(200, {}) });
    const { dialog } = await onGrok({ accounts: [grokAccount("gone", { removed: true }), grokAccount("elsewhere", { owner: "m2" })] });
    expect(within(dialog).getByRole("alert").textContent).toBe("No Grok account on studio.");
    expect(startButton(dialog).disabled).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Add account" }));
    const add = within(await screen.findByTestId("add-account-modal"));
    fireEvent.change(add.getByRole("textbox", { name: "Label" }), { target: { value: "work" } });
    fireEvent.click(add.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(reads.find((r) => r.method === "POST")?.body).toEqual({ provider: "grok", label: "work" }));
  });

  it("offers Sign in again for a signed-out account, with its label", async () => {
    const { dialog } = await onGrok({ accounts: [grokAccount("home", { status: "signed_out" }), work] });
    expect(within(dialog).getByRole("alert").textContent).toBe("home is signed out on studio.");
    expect(startButton(dialog).disabled).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));
    expect(within(await screen.findByTestId("add-account-modal")).getByText("Sign in as home")).toBeDefined();
  });

  it("starts on another account when the first is signed out", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog } = await onGrok({ accounts: [grokAccount("home", { status: "signed_out" }), work] });
    await pickAccount(dialog, "Work");
    expect(within(dialog).queryByRole("alert")).toBeNull();
    expect(await sent(dialog, calls)).toEqual({ model: "", provider: "grok", account: "grok/Work" });
  });

  it("offers Try again for a failed account, and sends it as one", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog } = await onGrok({ accounts: [grokAccount("home", { status: "failed" })] });
    expect(within(dialog).getByRole("alert").textContent).toBe("home has completed no turn on studio since it was added or since the vendor refused it. Try again, or check the account with its vendor.");
    expect(startButton(dialog).disabled).toBe(true);
    fireEvent.keyDown(within(dialog).getByRole("textbox", { name: "Prompt" }), { key: "Enter", ctrlKey: true });
    fireEvent.click(within(dialog).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.body).toEqual({ model: "", provider: "grok", account: "grok/home", try_again: true });
  });

  it("shows the daemon's own refusal with Try again", async () => {
    const calls = mockFetch(json(503, { error: "home was refused by its vendor.", reason: "account_turn_failed" }), json(201, { id: "s2" }));
    const { dialog } = await onGrok();
    fireEvent.click(startButton(dialog));
    expect((await within(dialog).findByRole("alert")).textContent).toBe("home was refused by its vendor.");
    fireEvent.click(within(dialog).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]!.body).toEqual({ model: "", provider: "grok", account: "grok/home", try_again: true });
  });
});

describe("New Session when the daemon refuses the Grok account", () => {
  it("signs in again as Grok, on its machine and under its label", async () => {
    const { reads } = fakeDaemon({
      "POST /api/workspaces/w1/sessions": () => json(503, { error: "home is signed out on studio.", reason: "account_signed_out" }),
      "POST /api/machines/m1/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }),
      "POST /api/machines/m1/accounts/sign-in/s1/cancel": () => json(200, {}),
      "POST /api/machines/m1/accounts/sign-in/s1": () => json(200, { state: "pending" }),
    });
    const { dialog } = await onGrok();
    fireEvent.click(startButton(dialog));
    const notice = within(await within(dialog).findByTestId("signed-out-notice"));
    fireEvent.click(notice.getByRole("button", { name: "Sign in again" }));
    const again = within(await screen.findByTestId("add-account-modal"));
    expect(again.getByText("Sign in as home")).toBeDefined();
    fireEvent.click(again.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(reads.filter((c) => c.url.endsWith("/sign-in")).map(({ url, body }) => ({ url, body }))).toEqual([{ url: "/api/machines/m1/accounts/sign-in", body: { provider: "grok", label: "home" } }]));
  });
});
