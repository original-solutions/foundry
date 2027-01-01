import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Composer, useCreateWorkspace } from "./Composer";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_SINCE, GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld, GatewayKeys } from "./generated/wire";
import { settings } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, renderApp, withFleet } from "./test-utils";

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});
afterEach(endTest);

const NOTICE = "No Claude account is signed in on studio.";
const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const machines = [
  { id: "m1", name: "studio", online: true },
  { id: "m2", name: "laptop", online: true },
];
const views = machines.map(({ id, name }) => ({ id, name, listed: true, status: "online" as const, sample: null, workspaces: [] }));
const codex: AgentHeld = { provider: "codex", models: [{ model: "gpt-5-codex", efforts: ["low"] }] };
const antigravity: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-high" }], signed_in: true };
const grok: AgentHeld = { provider: "grok", version: "1.0.116" };
const account = (provider: "codex" | "grok", over: Partial<AccountRecord> = {}): AccountRecord => ({ id: `r-${provider}`, owner: "m1", provider, kind: "subscription", identity: `${provider}/work`, email: "work", directory: "/h/work", status: "ready", ...over });
const loggedOut = (machine = "m1") => ({ id: `claude_logged_out:${machine}`, kind: "claude_logged_out", project: null, machine, machine_name: "studio", what: "not logged in", todo: "log in", terminal: null, issue_url: null, pr_url: null, retryable: false, no_account: true });

interface Fleet {
  agents?: AgentHeld[];
  elsewhere?: AgentHeld[];
  accounts?: AccountRecord[];
  gateway?: GatewayKeys | null;
}

let update: (next: Fleet) => void;

function Box({ first, schedulable }: { first: Fleet; schedulable: boolean }) {
  const launch = useCreateWorkspace();
  const [{ agents = [], elsewhere = [], accounts = [], gateway = null }, setFleet] = useState(first);
  useEffect(() => {
    update = setFleet;
  }, []);
  const given = settings();
  const held = { logins: [], skill: false, default: null, gateway, vims: null, agents };
  const protocol = Math.max(ANTIGRAVITY_SINCE, GROK_SINCE);
  return withFleet(<Composer id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={given} held={held} schedulable={schedulable} />, {
    state: { ...emptyState, synced: true, settings: given, accounts, held: { m1: held, m2: { ...held, agents: elsewhere } }, protocol, protocols: { m2: protocol } },
    here: "m1",
    machines: views,
  });
}

async function show(first: Fleet, { items = [loggedOut()], schedulable = false } = {}) {
  const { reads } = fakeDaemon({
    "/api/machines": () => json(200, { me: "m1", machines }),
    "/api/attention": () => json(200, { items }),
    "/api/workspaces": () => json(201, { id: "w9" }),
    "/api/workspaces/w9/sessions": () => json(201, { id: "s9" }),
  });
  await renderApp(<Box first={first} schedulable={schedulable} />);
  await waitFor(() => expect(reads.some((c) => c.url.endsWith("/api/attention"))).toBe(true));
  await act(() => new Promise((done) => setTimeout(done, 20)));
  return reads;
}
const modelButton = (name: string) => screen.findByRole("button", { name: `Model ${name}` });
const type = (value: string) => fireEvent.change(document.getElementById("task") as HTMLElement, { target: { value } });
async function started(reads: { url: string; method: string; body: unknown }[]) {
  type("look");
  fireEvent.click(screen.getByRole("button", { name: "Start" }));
  const session = () => reads.find((c) => c.method === "POST" && c.url.endsWith("/sessions"));
  await waitFor(() => expect(session()).toBeDefined());
  return session()?.body;
}
async function pick(agent: string) {
  if (screen.queryByTestId("model-picker-popover") === null) fireEvent.click(screen.getByRole("button", { name: /^Model/ }));
  fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: agent }));
}
const moveTo = async (machine: string) => fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: machine } });

describe("the agent the new task form starts on", () => {
  it("is Antigravity where only it is signed in, and Start sends it with its model", async () => {
    const reads = await show({ agents: [antigravity] });
    await modelButton("gemini-4-neon-high");
    expect(screen.queryByText(NOTICE)).toBeNull();
    expect(await started(reads)).toMatchObject({ provider: "antigravity", model: "gemini-4-neon-high" });
  });

  it("is Codex where only a Codex account is Ready, and Start sends it with its model", async () => {
    const reads = await show({ agents: [codex, { ...antigravity, signed_in: false }], accounts: [account("codex")] });
    await modelButton("gpt-5-codex");
    expect(screen.queryByText(NOTICE)).toBeNull();
    expect(await started(reads)).toMatchObject({ provider: "codex", model: "gpt-5-codex" });
  });

  it("is Claude, with the line and its Sign in, where the only Codex account is Failed", async () => {
    await show({ agents: [codex], accounts: [account("codex", { status: "failed" })] });
    expect(await screen.findByText(NOTICE)).toBeDefined();
    expect(screen.getByRole("button", { name: "Sign in" })).toBeDefined();
    expect(screen.queryByRole("button", { name: "Model gpt-5-codex" })).toBeNull();
  });

  it("is Grok on an account that can start, not on a Failed one before it", async () => {
    const failed = account("grok", { id: "r-a", identity: "grok/a", email: "a", status: "failed" });
    const reads = await show({ agents: [grok], accounts: [failed, account("grok")] });
    await modelButton("Grok's own default");
    await pick("Grok");
    expect(await started(reads)).toMatchObject({ provider: "grok", model: "", account: "grok/work" });
  });

  it("is Claude where the machine has a Claude account, or uses a gateway", async () => {
    const all = { agents: [codex], accounts: [account("codex")] };
    await show(all, { items: [] });
    expect(screen.queryByRole("button", { name: "Model gpt-5-codex" })).toBeNull();
    await endTest();
    FakeSocket.install();
    await show({ ...all, gateway: { key: true, management: false, url: "stored" } });
    expect(screen.queryByRole("button", { name: "Model gpt-5-codex" })).toBeNull();
  });

  it("follows the fleet until an agent is picked, and keeps what is typed", async () => {
    await show({ agents: [codex, antigravity] });
    await modelButton("gemini-4-neon-high");
    type("fix the login page");
    fireEvent.change(screen.getByLabelText("Base"), { target: { value: "develop" } });
    fireEvent.change(screen.getByLabelText("Workspace name"), { target: { value: "login" } });
    act(() => update({ agents: [codex, antigravity], accounts: [account("codex")] }));
    await modelButton("gpt-5-codex");
    expect((document.getElementById("task") as HTMLTextAreaElement).value).toBe("fix the login page");
    expect((screen.getByLabelText("Base") as HTMLInputElement).value).toBe("develop");
    expect((screen.getByLabelText("Workspace name") as HTMLInputElement).value).toBe("login");
  });

  it.each(["Claude", "Antigravity"])("stays on %s once it is picked", async (agent) => {
    await show({ agents: [codex, antigravity] });
    await modelButton("gemini-4-neon-high");
    await pick(agent);
    act(() => update({ agents: [codex, antigravity], accounts: [account("codex")] }));
    await pick(agent);
    expect(within(screen.getByTestId("model-picker-popover")).getByRole("button", { name: agent }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByRole("button", { name: "Model gpt-5-codex" })).toBeNull();
    expect(screen.queryByText(NOTICE) !== null).toBe(agent === "Claude");
  });

  it("applies the rule to the machine it is moved to, and is Claude while none is chosen", async () => {
    await show({ agents: [codex], accounts: [account("codex")], elsewhere: [antigravity] }, { items: [loggedOut(), loggedOut("m2")] });
    await modelButton("gpt-5-codex");
    await moveTo("m2");
    await modelButton("gemini-4-neon-high");
    await moveTo("choose");
    expect(screen.queryByRole("button", { name: /^Model (gpt|gemini)/ })).toBeNull();
    await moveTo("");
    await modelButton("gpt-5-codex");
  });

  it("keeps the agent a model was picked from", async () => {
    await show({ agents: [codex, antigravity] });
    fireEvent.click(await modelButton("gemini-4-neon-high"));
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "gemini-4-neon-high" }));
    act(() => update({ agents: [codex, antigravity], accounts: [account("codex")] }));
    await modelButton("gemini-4-neon-high");
  });

  it("is Claude for a repeating task", async () => {
    await show({ agents: [codex], accounts: [account("codex")] }, { schedulable: true });
    await modelButton("gpt-5-codex");
    fireEvent.change(screen.getByLabelText("Repeat"), { target: { value: "day" } });
    await waitFor(() => expect(screen.queryByRole("button", { name: "Model gpt-5-codex" })).toBeNull());
  });
});
