import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Composer, useCreateWorkspace } from "./Composer";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_ACCOUNTS_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { NewSession } from "./NewSession";
import { settings } from "./test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, withFleet } from "./test-utils";

vi.mock("./generated/limits", async (original) => ({ ...(await original<object>()), ANTIGRAVITY_ACCOUNTS_OPEN: false }));
vi.mock("./TerminalPane", () => ({ TerminalPane: ({ id }: { id: string }) => <span>{`terminal ${id}`}</span> }));

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});
afterEach(() => {
  vi.unstubAllGlobals();
});

const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }], signed_in: true, accounts: true };
const work: AccountRecord = { id: "w", owner: "m1", provider: "antigravity", kind: "subscription", identity: "antigravity/w", email: "Work", directory: "/h/w", status: "ready" };
const claude: AccountRecord = { id: "c", owner: "m1", provider: "claude", identity: "org/a", email: "alex@acme.dev", directory: "/h/c", status: "ready" };
const held = { logins: [], skill: false, default: null, gateway: null, vims: null, agents: [agy] };
const given = settings({ accounts: { defaults: { provider: "claude", model: "opus", effort: "medium" } } });
const state = {
  ...emptyState,
  synced: true,
  settings: given,
  accounts: [claude, work],
  capabilities: { m1: { machine_settings: true, hosts: true, start_choices: true } },
  held: { m1: held },
  protocol: ANTIGRAVITY_ACCOUNTS_SINCE,
};

function Box() {
  const launch = useCreateWorkspace();
  const project = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
  return <Composer id="task" projects={[project]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={given} held={held} />;
}

const daemon = () =>
  fakeDaemon({
    "/api/machines": () => json(200, { me: "m1", machines: [{ id: "m1", name: "studio", online: true }] }),
    "/api/workspaces": () => json(201, { id: "w9" }),
    "/api/workspaces/w9/sessions": () => json(201, { id: "s9" }),
  }).reads;

async function onAntigravity(model: RegExp) {
  fireEvent.click(await screen.findByRole("button", { name: model }));
  fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "Antigravity" }));
}
async function sent(reads: ReturnType<typeof daemon>) {
  const bodies = () => reads.filter((call) => call.method === "POST" && call.url.endsWith("/sessions")).map((call) => call.body);
  await waitFor(() => expect(bodies()).toHaveLength(1));
  return bodies()[0];
}

describe("a start on Antigravity while its accounts are closed", () => {
  it("names the machine's Google account in New Session and picks none", async () => {
    const reads = daemon();
    await renderApp(withFleet(<NewSession workspace="w9" project="demo" branch="main" machine={{ id: "m1", name: "studio" }} />, { here: "m1", state }));
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const dialog = await screen.findByRole("dialog");
    await onAntigravity(/^Claude · /);
    expect(within(dialog).getByText("Google account on studio")).toBeDefined();
    expect(within(dialog).queryByRole("button", { name: /^Account/, hidden: true })).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Start session", hidden: true }));
    expect(await sent(reads)).toEqual({ provider: "antigravity", model: "gemini-4-neon-low" });
  });

  it("names the machine's Google account in the composer and picks none", async () => {
    const reads = daemon();
    await renderApp(withFleet(<Box />, { here: "m1", state }));
    fireEvent.change(document.getElementById("task") as HTMLElement, { target: { value: "look" } });
    await onAntigravity(/^Model/);
    expect(screen.getByText("Google account on studio")).toBeDefined();
    expect(screen.queryByRole("combobox", { name: "Account" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    const body = await sent(reads);
    expect(body).toMatchObject({ provider: "antigravity" });
    expect(body).not.toHaveProperty("account");
  });
});
