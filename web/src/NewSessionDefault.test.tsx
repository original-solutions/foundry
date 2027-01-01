import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { NewSession } from "./NewSession";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_SINCE, GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld, GatewayKeys } from "./generated/wire";
import { endTest, fakeDaemon, FakeSocket, json, renderApp, withFleet } from "./test-utils";

beforeEach(() => FakeSocket.install());
afterEach(endTest);

const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low"] }] };
const antigravity: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-high" }], signed_in: true };
const grok: AgentHeld = { provider: "grok", version: "1.0.116" };
const account = (provider: "claude" | "codex" | "grok", over: Partial<AccountRecord> = {}): AccountRecord => ({ id: `r-${provider}`, owner: "m1", provider, kind: "subscription", identity: `${provider}/work`, email: "work", directory: "/h/work", status: "ready", ...over });
const loggedOut = { id: "claude_logged_out:m1", kind: "claude_logged_out", project: null, machine: "m1", machine_name: "studio", what: "not logged in", todo: "log in", terminal: null, issue_url: null, pr_url: null, retryable: false, no_account: true };
const stored: GatewayKeys = { key: true, management: false, url: "stored" };
const codexes = [account("codex", { id: "r-a", identity: "codex/a", email: "a", status: "failed" }), account("codex")];

interface Fleet {
  agents?: AgentHeld[];
  accounts?: AccountRecord[];
  gateway?: GatewayKeys | null;
  machine?: { id: string; name: string } | null;
}

let update: (next: Fleet) => void;

function Page({ first }: { first: Fleet }) {
  const [{ agents = [], accounts, gateway = null, machine = { id: "m1", name: "studio" } }, setFleet] = useState(first);
  useEffect(() => {
    update = setFleet;
  }, []);
  const held = { logins: [], skill: false, default: null, gateway, vims: null, agents };
  const protocol = Math.max(ANTIGRAVITY_SINCE, GROK_SINCE);
  const capable = { machine_settings: true, hosts: true, start_choices: true };
  return withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={machine ?? undefined} />, {
    here: "m1",
    machines: [{ id: "m1", name: "studio", listed: true, status: "online", sample: null, workspaces: [] }],
    state: {
      ...emptyState,
      synced: true,
      protocol,
      protocols: { m2: protocol },
      capabilities: { m1: capable, m2: capable },
      accounts,
      held: { m1: held, m2: held },
    },
  });
}

async function dialogOf(first: Fleet, { items = [loggedOut], replies = [json(201, { id: "s2" })] } = {}) {
  const { calls, reads } = fakeDaemon({ "/api/attention": () => json(200, { items }) }, ...replies);
  await renderApp(<Page first={first} />);
  fireEvent.click(await screen.findByRole("button", { name: "New session" }));
  const dialog = await screen.findByRole("dialog");
  await waitFor(() => expect(reads.some((c) => c.url.endsWith("/api/attention"))).toBe(true));
  await act(() => new Promise((done) => setTimeout(done, 20)));
  return { dialog, calls };
}
const trigger = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^(Claude|Codex|Antigravity|Grok)( · |$)/ });
const accountButton = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^Account/ });
async function sent(dialog: HTMLElement, calls: { body?: unknown }[]) {
  fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));
  await waitFor(() => expect(calls).toHaveLength(1));
  return calls[0]!.body;
}
async function pick(dialog: HTMLElement, name: string) {
  if (screen.queryByTestId("model-picker-popover") === null) fireEvent.click(trigger(dialog));
  fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name }));
}

describe("the agent the New session form starts on", () => {
  it("is Antigravity where only it is signed in, and Start sends it with its model", async () => {
    const { dialog, calls } = await dialogOf({ agents: [antigravity] });
    expect(trigger(dialog).textContent).toBe("Antigravity · gemini-4-neon-high");
    expect(await sent(dialog, calls)).toEqual({ provider: "antigravity", model: "gemini-4-neon-high" });
  });

  it("is Codex where only a Codex account is Ready, and Start sends it with its model", async () => {
    const { dialog, calls } = await dialogOf({ agents: [codex, { ...antigravity, signed_in: false }], accounts: [account("codex")] });
    expect(trigger(dialog).textContent).toContain("Codex · gpt-5-codex");
    expect(await sent(dialog, calls)).toMatchObject({ provider: "codex", model: "gpt-5-codex" });
  });

  it("is Claude where the only Codex account is Failed", async () => {
    const { dialog, calls } = await dialogOf({ agents: [codex], accounts: [account("codex", { status: "failed" })] });
    expect(trigger(dialog).textContent).toContain("Claude · ");
    expect(await sent(dialog, calls)).not.toHaveProperty("provider");
  });

  it("is Grok on an account that can start, not on a Failed one before it", async () => {
    const failed = account("grok", { id: "r-a", identity: "grok/a", email: "a", status: "failed" });
    const { dialog, calls } = await dialogOf({ agents: [grok], accounts: [failed, account("grok")] });
    await pick(dialog, "Grok");
    expect(await sent(dialog, calls)).toEqual({ provider: "grok", model: "", account: "grok/work" });
  });

  it("is Claude where the machine has a Claude account, uses a gateway or is not known", async () => {
    const all = { agents: [codex], accounts: [account("codex")] };
    const { dialog } = await dialogOf(all, { items: [] });
    expect(trigger(dialog).textContent).toContain("Claude · ");
    await endTest();
    FakeSocket.install();
    const gatewayed = await dialogOf({ ...all, gateway: { key: true, management: false, url: "stored" } });
    expect(trigger(gatewayed.dialog).textContent).toContain("Claude · ");
    act(() => update({ ...all, machine: null }));
    expect(trigger(gatewayed.dialog).textContent).toContain("Claude · ");
  });

  it("is the agent of a workspace's own machine where that machine has no Claude account, and Start sends it", async () => {
    const laptop = { id: "m2", name: "laptop" };
    const { dialog, calls } = await dialogOf({ agents: [codex], accounts: [account("codex", { owner: "m2" })], machine: laptop }, { items: [] });
    expect(trigger(dialog).textContent).toContain("Codex · gpt-5-codex");
    expect(await sent(dialog, calls)).toMatchObject({ provider: "codex", model: "gpt-5-codex", account: "codex/work" });
  });

  it("is Antigravity on another machine of a fleet with no account record at all", async () => {
    const { dialog } = await dialogOf({ agents: [antigravity], machine: { id: "m2", name: "laptop" } }, { items: [] });
    expect(trigger(dialog).textContent).toContain("Antigravity · ");
  });

  it("is Claude in a workspace on another machine whose default login is Ready", async () => {
    const accounts = [account("codex", { owner: "m2" }), account("claude", { owner: "m2", default_login: true })];
    const { dialog } = await dialogOf({ agents: [codex], accounts, machine: { id: "m2", name: "laptop" } });
    expect(trigger(dialog).textContent).toContain("Claude · ");
  });

  it("follows the fleet until an agent is picked, and keeps the prompt", async () => {
    const { dialog } = await dialogOf({ agents: [codex, antigravity] });
    const prompt = within(dialog).getByLabelText<HTMLTextAreaElement>("Prompt");
    fireEvent.change(prompt, { target: { value: "fix the login page" } });
    act(() => update({ agents: [codex, antigravity], accounts: [account("codex")] }));
    expect(trigger(dialog).textContent).toContain("Codex · ");
    expect(prompt.value).toBe("fix the login page");
  });

  it.each(["Claude", "Antigravity", "gemini-4-neon-high"])("stays where it is once %s is picked", async (name) => {
    const { dialog } = await dialogOf({ agents: [codex, antigravity] });
    await pick(dialog, name);
    const before = trigger(dialog).textContent;
    expect(before).toContain(name);
    act(() => update({ agents: [codex, antigravity], accounts: [account("codex")] }));
    expect(trigger(dialog).textContent).toBe(before);
  });

  it.each([
    ["again", [grok], ["Claude", "Grok"]],
    ["from Antigravity", [antigravity, grok], ["Grok"]],
  ])("picks the Grok account that can start when Grok is picked %s, and keeps it once Claude can start", async (_, agents, picks) => {
    const fleet = { agents, accounts: [account("grok", { id: "r-a", identity: "grok/a", email: "a", status: "failed" }), account("grok")] };
    const { dialog, calls } = await dialogOf(fleet);
    for (const agent of picks) await pick(dialog, agent);
    expect(accountButton(dialog).textContent).toContain("work");
    act(() => update({ ...fleet, gateway: stored }));
    expect(accountButton(dialog).textContent).toContain("work");
    expect(await sent(dialog, calls)).toEqual({ provider: "grok", model: "", account: "grok/work" });
  });

  it("starts Codex on the account that can start, not on a Failed one before it", async () => {
    const { dialog, calls } = await dialogOf({ agents: [codex], accounts: codexes });
    expect(accountButton(dialog).textContent).toContain("work");
    expect(await sent(dialog, calls)).toMatchObject({ provider: "codex", account: "codex/work" });
  });

  it.each(["Codex", "gpt-5-codex"])("keeps the Codex account that can start once %s is picked and Claude can start", async (name) => {
    const { dialog, calls } = await dialogOf({ agents: [codex], accounts: codexes });
    await pick(dialog, name);
    act(() => update({ agents: [codex], accounts: codexes, gateway: stored }));
    expect(await sent(dialog, calls)).toMatchObject({ provider: "codex", account: "codex/work" });
  });

  it("names no Codex account when Codex is picked where Claude can start", async () => {
    const { dialog, calls } = await dialogOf({ agents: [codex], accounts: codexes }, { items: [] });
    await pick(dialog, "Codex");
    expect(await sent(dialog, calls)).not.toHaveProperty("account");
  });

  it("stays on Grok and the account once only the account is picked", async () => {
    const accounts = [account("grok", { id: "r-a", identity: "grok/a", email: "a" }), account("grok")];
    const { dialog, calls } = await dialogOf({ agents: [{ ...antigravity, signed_in: false }, grok], accounts });
    fireEvent.keyDown(accountButton(dialog), { key: "Enter" });
    fireEvent.click(within(await screen.findByTestId("account-menu")).getByRole("menuitemradio", { name: /^work/ }));
    act(() => update({ agents: [antigravity, grok], accounts }));
    expect(await sent(dialog, calls)).toEqual({ provider: "grok", model: "", account: "grok/work" });
  });

  it("stays on the Grok account a start was refused on when that account then fails", async () => {
    const other = account("grok", { id: "r-z", identity: "grok/z", email: "z" });
    const { dialog } = await dialogOf({ agents: [grok], accounts: [account("grok"), other] }, { replies: [json(409, { error: "work failed.", reason: "account_failed" })] });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));
    await within(dialog).findByText("work failed.");
    act(() => update({ agents: [grok], accounts: [account("grok", { status: "failed" }), other] }));
    expect(accountButton(dialog).textContent).toContain("work");
  });

  it("reads no attention items where no other agent is installed", async () => {
    const { reads } = fakeDaemon({ "/api/attention": () => json(200, { items: [loggedOut] }) });
    await renderApp(<Page first={{ agents: [] }} />);
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    await screen.findByRole("dialog");
    await act(() => new Promise((done) => setTimeout(done, 50)));
    expect(reads.filter((c) => c.url.endsWith("/api/attention"))).toEqual([]);
  });

  it("applies the rule again when it is opened again", async () => {
    const { dialog } = await dialogOf({ agents: [antigravity] });
    await pick(dialog, "Claude");
    expect(trigger(dialog).textContent).toContain("Claude · ");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    expect(trigger(await screen.findByRole("dialog")).textContent).toContain("Antigravity · ");
  });

  it("stays on the agent a start was refused on when its account is then signed out", async () => {
    const { dialog } = await dialogOf({ agents: [codex], accounts: [account("codex")] }, { replies: [json(409, { error: "work is signed out.", reason: "account_signed_out" })] });
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session" }));
    await within(dialog).findByText("work is signed out.");
    act(() => update({ agents: [codex], accounts: [account("codex", { status: "signed_out" })] }));
    expect(trigger(dialog).textContent).toContain("Codex · ");
  });
});
