import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { NewSession } from "./NewSession";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_ACCOUNTS_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { FakeSocket, json, mockFetch, renderApp, withFleet } from "./test-utils";

vi.mock("./generated/limits", async (original) => ({ ...(await original<object>()), ANTIGRAVITY_ACCOUNTS_OPEN: true }));
vi.mock("./TerminalPane", () => ({ TerminalPane: ({ id }: { id: string }) => <span>{`terminal ${id}`}</span> }));

beforeEach(() => FakeSocket.install());
afterEach(() => {
  vi.unstubAllGlobals();
});

const added = (local: string, label: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({
  id: local,
  owner: "m1",
  provider: "antigravity",
  kind: "subscription",
  identity: `antigravity/${local}`,
  email: label,
  directory: `/h/${local}`,
  status: "ready",
  ...extra,
});
const claude: AccountRecord = { id: "c", owner: "m1", provider: "claude", identity: "org/a", email: "alex@acme.dev", directory: "/h/c", status: "ready" };
const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }, { model: "gemini-4-neon-high" }], signed_in: true, accounts: true };
const signedOut: AgentHeld = { ...agy, signed_in: false };
const work = added("w", "Work");
const personal = added("p", "Personal");
const OWN_SETTINGS = "This account has its own Antigravity settings and skills.";

interface Facts {
  agent: AgentHeld;
  accounts: AccountRecord[];
  away?: boolean;
}
let refresh: (facts: Facts) => void;

function Page(start: Facts) {
  const [{ agent, accounts, away }, set] = useState(start);
  useEffect(() => {
    refresh = (facts) => act(() => set(facts));
  }, []);
  return withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />, {
    here: away ? "m0" : "m1",
    state: {
      ...emptyState,
      synced: true,
      protocol: ANTIGRAVITY_ACCOUNTS_SINCE,
      protocols: { m1: ANTIGRAVITY_ACCOUNTS_SINCE },
      capabilities: { m1: { machine_settings: true, hosts: true, start_choices: true } },
      accounts: away ? accounts : [claude, ...accounts],
      held: { m1: { logins: [], skill: false, default: null, gateway: null, vims: null, agents: [agent] } },
    },
  });
}

async function opened(facts: Facts) {
  await renderApp(<Page {...facts} />);
  fireEvent.click(await screen.findByRole("button", { name: "New session" }));
  const dialog = await screen.findByRole("dialog");
  fireEvent.click(within(dialog).getByRole("button", { name: /^Claude · / }));
  fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "Antigravity" }));
  return dialog;
}
const account = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^Account/, hidden: true });
async function menu(dialog: HTMLElement) {
  fireEvent.keyDown(account(dialog), { key: "Enter" });
  return within(await screen.findByTestId("account-menu"));
}
const labels = (shown: ReturnType<typeof within>) => shown.getAllByRole("menuitemradio").map((item: HTMLElement) => item.textContent);
async function pick(dialog: HTMLElement, label: RegExp) {
  fireEvent.click((await menu(dialog)).getByRole("menuitemradio", { name: label }));
  await waitFor(() => expect(screen.queryByTestId("account-menu")).toBeNull());
}
const startButton = (dialog: HTMLElement) => within(dialog).getByRole<HTMLButtonElement>("button", { name: "Start session", hidden: true });
async function sent(dialog: HTMLElement, calls: { body?: unknown }[]) {
  fireEvent.click(startButton(dialog));
  await waitFor(() => expect(calls).toHaveLength(1));
  return calls[0]!.body;
}

describe("New Session with Antigravity accounts", () => {
  it("lists the machine login and then the added accounts by label, and names no account for the machine login", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await opened({ agent: agy, accounts: [work, personal, added("o", "Elsewhere", { owner: "m2" }), added("r", "Removed", { removed: true })] });
    expect(account(dialog).textContent).toBe("AccountMachine login");
    expect(labels(await menu(dialog))).toEqual(["Machine loginReady", "PersonalReady", "WorkReady"]);
    fireEvent.keyDown(screen.getByTestId("account-menu"), { key: "Escape" });
    expect(within(dialog).queryByText(OWN_SETTINGS)).toBeNull();
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-4-neon-low", provider: "antigravity" });
  });

  it("names the added account it starts on, and says that account has its own settings", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await opened({ agent: agy, accounts: [work] });
    await pick(dialog, /^Work/);
    expect(within(dialog).getByText(OWN_SETTINGS)).toBeDefined();
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-4-neon-low", provider: "antigravity", account: "antigravity/w" });
  });

  it("picks the first Ready added account by label when the machine's own login is signed out", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await opened({ agent: signedOut, accounts: [work, personal, added("a", "Archive", { status: "signed_out" })] });
    expect(account(dialog).textContent).toBe("AccountPersonal");
    expect(await sent(dialog, calls)).toMatchObject({ account: "antigravity/p" });
  });

  it("stays on the machine login, with its sign-in, when nothing is signed in", async () => {
    const dialog = await opened({ agent: signedOut, accounts: [added("a", "Archive", { status: "signed_out" })] });
    expect(account(dialog).textContent).toBe("AccountMachine login");
    expect(within(dialog).getByText("Antigravity is not signed in on foundry-w4.")).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Sign in" })).toBeDefined();
    expect(startButton(dialog).disabled).toBe(true);
  });

  it("keeps the picked account when it becomes signed out, blocks the start and offers to sign in again", async () => {
    const dialog = await opened({ agent: agy, accounts: [work, personal] });
    await pick(dialog, /^Work/);
    refresh({ agent: agy, accounts: [{ ...work, status: "signed_out" }, personal] });
    expect(account(dialog).textContent).toBe("AccountWork");
    expect(within(dialog).getByText("Work is signed out on foundry-w4.")).toBeDefined();
    expect(startButton(dialog).disabled).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in again" }));
    const form = await screen.findByRole("dialog", { name: "Sign in as Work" });
    expect(within(form).getByRole("note", { name: "About this sign-in" })).toBeDefined();
  });

  it("keeps a picked machine login when that login becomes signed out", async () => {
    const dialog = await opened({ agent: agy, accounts: [work] });
    await pick(dialog, /^Work/);
    await pick(dialog, /^Machine login/);
    expect(account(dialog).textContent).toBe("AccountMachine login");
    refresh({ agent: signedOut, accounts: [work] });
    expect(account(dialog).textContent).toBe("AccountMachine login");
    expect(startButton(dialog).disabled).toBe(true);
  });

  it("keeps the account it showed when only the model was picked", async () => {
    await renderApp(<Page agent={agy} accounts={[work]} away />);
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: /^Antigravity · / }));
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "gemini-4-neon-high" }));
    expect(account(dialog).textContent).toBe("AccountMachine login");
    refresh({ agent: signedOut, accounts: [work], away: true });
    expect(account(dialog).textContent).toBe("AccountMachine login");
    expect(startButton(dialog).disabled).toBe(true);
  });

  it("keeps the account it showed when Antigravity was picked", async () => {
    const dialog = await opened({ agent: agy, accounts: [work] });
    refresh({ agent: signedOut, accounts: [work] });
    expect(account(dialog).textContent).toBe("AccountMachine login");
    expect(startButton(dialog).disabled).toBe(true);
  });

  it("blocks the start when the machine stops reporting accounts, until the machine login is picked", async () => {
    const dialog = await opened({ agent: agy, accounts: [work] });
    await pick(dialog, /^Work/);
    refresh({ agent: { ...agy, accounts: undefined }, accounts: [work] });
    expect(within(dialog).getByText("No Antigravity account on foundry-w4.")).toBeDefined();
    expect(startButton(dialog).disabled).toBe(true);
    await pick(dialog, /^Machine login/);
    expect(startButton(dialog).disabled).toBe(false);
  });

  it("does not move to another login when the picked account is removed", async () => {
    const dialog = await opened({ agent: agy, accounts: [work, personal] });
    await pick(dialog, /^Work/);
    refresh({ agent: agy, accounts: [{ ...work, removed: true }, personal] });
    expect(account(dialog).textContent).toBe("AccountPick an account");
    expect(within(dialog).getByText("No Antigravity account on foundry-w4.")).toBeDefined();
    expect(startButton(dialog).disabled).toBe(true);
  });

  it("shows no added account on a machine that does not report it takes them", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await opened({ agent: { ...agy, accounts: undefined }, accounts: [work] });
    expect(within(dialog).getByText("Google account on foundry-w4")).toBeDefined();
    expect(within(dialog).queryByRole("button", { name: /^Account/ })).toBeNull();
    expect(await sent(dialog, calls)).toEqual({ model: "gemini-4-neon-low", provider: "antigravity" });
  });
});
