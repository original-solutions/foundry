import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState, fleet, type FleetState } from "./fleet";
import { INSTALL_CLI_SINCE, INSTALL_GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { MachineProviders } from "./MachineProviders";
import { ME, OTHER, settings } from "./test-fixtures";
import { json, mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const listed = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
  priority: [ME, OTHER],
});

const account = (extra: Partial<AccountRecord>): AccountRecord => ({ id: "a1", owner: OTHER, provider: "claude", identity: "org/ann@acme.dev", email: "ann@acme.dev", directory: "/h/a1", status: "signed_out", ...extra });

function show({ accounts = [], agents = [], protocol = INSTALL_GROK_SINCE, online = [ME, OTHER] }: { accounts?: AccountRecord[]; agents?: AgentHeld[]; protocol?: number; online?: string[] } = {}) {
  const state: FleetState = {
    ...emptyState,
    synced: true,
    settings: listed,
    accounts,
    protocol,
    protocols: { [OTHER]: protocol },
    held: { [OTHER]: { logins: [], skill: true, default: null, gateway: null, vims: null, agents } },
  };
  const machines = fleet([], listed, {}, online);
  return renderApp(<MachineProviders state={state} machine={machines.find((m) => m.id === OTHER)!} machines={machines} here={ME} />);
}

const unfold = (provider: string) => fireEvent.keyDown(screen.getByRole("button", { name: new RegExp(`: ${provider}$`) }), { key: "Enter" });
const item = (name: string) => screen.getByRole("menuitem", { name });
const install = (provider: string) => screen.getByRole<HTMLButtonElement>("button", { name: `Install ${provider}` });
const picked = () => within(within(screen.getByRole("dialog")).getByRole("radiogroup", { name: "Machine" })).getAllByRole("radio").find((r) => r.getAttribute("aria-checked") === "true")?.textContent;

describe("MachineProviders", () => {
  it.each([
    ["Claude", { provider: "claude" }],
    ["Codex", { provider: "codex", label: "ann@acme.dev" }],
  ])("signs a signed-out %s account in again on this machine, under its own email", async (label, body) => {
    const calls = mockFetch(json(500, { error: "stop here" }));
    await show({ accounts: [account({ provider: label === "Claude" ? "claude" : "codex" })], agents: [{ provider: "codex" }] });
    unfold(label);
    fireEvent.click(item("Sign in ann@acme.dev again"));
    expect(screen.getByRole("dialog", { name: "Sign in as ann@acme.dev" })).toBeDefined();
    expect(picked()).toContain("laptop");
    fireEvent.click(screen.getByRole("button", { name: "Open sign-in terminal" }));
    await waitFor(() => expect(calls).toEqual([{ url: expect.stringContaining(`/api/machines/${OTHER}/`), method: "POST", body }]));
  });

  it("sends a failed key account to AI accounts, with no sign-in under its label", async () => {
    await show({ accounts: [account({ kind: "api_key", identity: "key/k1", email: "Factory key", status: "failed" })] });
    unfold("Claude");
    expect(screen.getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Sign in here", "Open AI accounts"]);
    expect(item("Open AI accounts").getAttribute("href")).toBe("/settings/accounts");
  });

  it("starts Antigravity's sign-in on this machine at once", async () => {
    const calls = mockFetch(json(500, { error: "stop here" }));
    await show({ agents: [{ provider: "antigravity", signed_in: false }] });
    unfold("Antigravity");
    fireEvent.click(item("Sign in here"));
    await waitFor(() => expect(calls).toEqual([{ url: expect.stringContaining(`/api/machines/${OTHER}/`), method: "POST", body: { provider: "antigravity" } }]));
  });

  it("installs an agent through its sign-in on this machine", async () => {
    await show();
    fireEvent.click(install("Codex"));
    expect(screen.getByRole("dialog", { name: "Add account" })).toBeDefined();
    expect(picked()).toContain("laptop");
  });

  it("offers no install until the machine's Foundry can do it, and says why", async () => {
    await show({ protocol: INSTALL_CLI_SINCE - 1 });
    for (const provider of ["Codex", "Antigravity", "Grok"]) {
      expect(install(provider).disabled).toBe(true);
      expect(install(provider).title).toBe("Needs a newer Foundry on laptop");
    }
  });

  it("offers no install and no sign-in while the machine is offline, and says why", async () => {
    await show({ accounts: [account({})], online: [ME] });
    expect(install("Codex").disabled).toBe(true);
    expect(install("Codex").title).toBe("laptop is offline");
    unfold("Claude");
    for (const name of ["Sign in ann@acme.dev again", "Sign in to another account"]) expect(item(name).getAttribute("aria-disabled")).toBe("true");
    expect(within(screen.getByRole("menu")).getByText("laptop is offline")).toBeDefined();
  });
});
