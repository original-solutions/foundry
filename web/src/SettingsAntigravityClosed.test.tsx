import { fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { antigravityLogins } from "./accounts";
import { emptyState, type MachineView } from "./fleet";
import { ANTIGRAVITY_ACCOUNTS_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { SettingsAccountAccess } from "./SettingsAccountAccess";
import { SettingsAccounts } from "./SettingsAccounts";
import { menuWords } from "./test-accounts";
import { settings } from "./test-fixtures";
import { endTest, FakeSocket, fakeDaemon, pageProps, renderApp, withFleet } from "./test-utils";

vi.mock("./generated/limits", async (original) => ({ ...(await original<object>()), ANTIGRAVITY_ACCOUNTS_OPEN: false }));

beforeEach(() => FakeSocket.install());
afterEach(async () => {
  vi.unstubAllGlobals();
  await endTest();
});

const machine: MachineView = { id: "w4", name: "name-w4", listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] };
const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }], signed_in: true, accounts: true };
const work: AccountRecord = { id: "w", owner: "w4", provider: "antigravity", kind: "subscription", identity: "antigravity/w", email: "Work", directory: "/h/w", status: "ready" };

const show = (Shown: typeof SettingsAccounts = SettingsAccounts) => {
  fakeDaemon({});
  const state = {
    ...emptyState,
    synced: true,
    accounts: [work],
    settings: settings({}),
    held: { w4: { logins: [], skill: false, default: null, gateway: null, vims: null, agents: [agy] } },
    protocol: ANTIGRAVITY_ACCOUNTS_SINCE,
  };
  return renderApp(withFleet(<Shown {...pageProps({ state, machines: [machine], here: "w4" })} />), Shown === SettingsAccounts ? "/settings/accounts" : "/settings/accounts/access");
};

describe("Antigravity accounts while they are closed", () => {
  it("are not listed, also for a machine that reports it takes them", () => {
    expect(antigravityLogins([work], agy, "w4")).toHaveLength(1);
  });

  it("leave the table with one row and no actions", async () => {
    await show();
    const section = within(await screen.findByRole("region", { name: "Antigravity" }));
    expect(section.getAllByRole("listitem")).toHaveLength(1);
    expect(section.queryByText("Work")).toBeNull();
    expect(section.queryByRole("button", { name: /^Actions for / })).toBeNull();
  });

  it("leave the phone's row with its place and nothing but its machines in its menu", async () => {
    vi.stubGlobal("matchMedia", (media: string) => ({ matches: false, media, addEventListener: () => {}, removeEventListener: () => {} }));
    await show();
    const row = within(screen.getByRole("list", { name: "Antigravity accounts" })).getByRole("listitem");
    expect(row.textContent).toMatch(/^01/);
    fireEvent.keyDown(within(row).getByTestId("account-email").closest("button")!, { key: "Enter" });
    expect(within(screen.getByRole("menu")).queryByRole("separator")).toBeNull();
    expect(menuWords()).toEqual([]);
  });

  it("leave Account access with the machine by its name and nothing to remove", async () => {
    await show(SettingsAccountAccess);
    const card = within(await screen.findByRole("region", { name: "Antigravity" }));
    expect(card.getByText("name-w4")).toBeDefined();
    expect(card.queryByText("Machine login")).toBeNull();
    expect(card.queryByText("Work")).toBeNull();
    expect(card.queryByRole("button", { name: /Remove/ })).toBeNull();
  });
});
