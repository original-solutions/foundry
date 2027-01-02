import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Composer, useCreateWorkspace } from "./Composer";
import { emptyState } from "./fleet";
import { ANTIGRAVITY_ACCOUNTS_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { settings } from "./test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, withFleet } from "./test-utils";

vi.mock("./generated/limits", async (original) => ({ ...(await original<object>()), ANTIGRAVITY_ACCOUNTS_OPEN: true }));
vi.mock("./TerminalPane", () => ({ TerminalPane: ({ id }: { id: string }) => <span>{`terminal ${id}`}</span> }));

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});
afterEach(() => {
  vi.unstubAllGlobals();
});

const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const agy: AgentHeld = { provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }, { model: "gemini-4-neon-high" }], signed_in: true, accounts: true };
const signedOut: AgentHeld = { ...agy, signed_in: false };
const added = (owner: string, label: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({
  id: `${owner}-${label}`,
  owner,
  provider: "antigravity",
  kind: "subscription",
  identity: `antigravity/${owner}-${label}`,
  email: label,
  directory: `/h/${label}`,
  status: "ready",
  ...extra,
});
const holds = (agent: AgentHeld) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents: [agent] });
const choices = { machine_settings: true, hosts: true, start_choices: true };

interface Facts {
  here?: AgentHeld;
  there?: AgentHeld;
  accounts: AccountRecord[];
}
let refresh: (facts: Facts) => void;

function Box(first: Facts) {
  const [{ here = agy, there = agy, accounts }, set] = useState(first);
  useEffect(() => {
    refresh = (facts) => act(() => set(facts));
  }, []);
  const launch = useCreateWorkspace();
  const given = settings({ accounts: { defaults: { provider: "claude", model: "opus", effort: "medium" } } });
  return withFleet(<Composer id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={given} held={holds(here)} />, {
    state: {
      ...emptyState,
      synced: true,
      settings: given,
      accounts,
      capabilities: { m2: choices },
      held: { m1: holds(here), m2: holds(there) },
      protocol: ANTIGRAVITY_ACCOUNTS_SINCE,
      protocols: { m2: ANTIGRAVITY_ACCOUNTS_SINCE },
    },
    here: "m1",
  });
}

async function show(facts: Facts) {
  const { reads } = fakeDaemon({
    "/api/machines": () => json(200, { me: "m1", machines: [{ id: "m1", name: "studio", online: true }, { id: "m2", name: "laptop", online: true }] }),
    "/api/workspaces": () => json(201, { id: "w9" }),
    "/api/workspaces/w9/sessions": () => json(201, { id: "s9" }),
  });
  await renderApp(<Box {...facts} />);
  fireEvent.change(document.getElementById("task") as HTMLElement, { target: { value: "look" } });
  await screen.findByRole("combobox", { name: "Machine" });
  return reads;
}
async function onAntigravity() {
  fireEvent.click(screen.getByRole("button", { name: /^Model/ }));
  fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "Antigravity" }));
}
const on = (id: string) => fireEvent.change(screen.getByRole("combobox", { name: "Machine" }), { target: { value: id } });
const account = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Account" });
const shown = () => account().selectedOptions[0]?.textContent;
const pick = (label: string) => fireEvent.change(account(), { target: { value: within(account()).getByRole<HTMLOptionElement>("option", { name: label }).value } });
const start = () => screen.getByRole<HTMLButtonElement>("button", { name: "Start" });
async function sent(calls: { url: string; body?: unknown }[]) {
  fireEvent.click(start());
  const bodies = () => calls.filter((c) => c.url.endsWith("/sessions")).map((c) => c.body);
  await waitFor(() => expect(bodies()).toHaveLength(1));
  return bodies()[0];
}

describe("the composer with Antigravity accounts", () => {
  it("lists the machine login and the added accounts, and names no account for the machine login", async () => {
    const calls = await show({ accounts: [added("m1", "Work"), added("m1", "Personal"), added("m2", "Laptop")] });
    await onAntigravity();
    expect(within(account()).getAllByRole("option").map((o) => o.textContent)).toEqual(["Machine login", "Personal", "Work"]);
    expect(shown()).toBe("Machine login");
    expect(await sent(calls)).toEqual({ model: "gemini-4-neon-low", provider: "antigravity", prompt: "look" });
  });

  it("names the added account it starts on", async () => {
    const calls = await show({ accounts: [added("m1", "Work")] });
    await onAntigravity();
    pick("Work");
    expect(await sent(calls)).toEqual({ model: "gemini-4-neon-low", provider: "antigravity", account: "antigravity/m1-Work", prompt: "look" });
  });

  it("picks the first Ready added account when the machine's own login is signed out", async () => {
    await show({ here: signedOut, accounts: [added("m1", "Work"), added("m1", "Archive", { status: "signed_out" })] });
    await onAntigravity();
    expect(shown()).toBe("Work");
    expect(start().disabled).toBe(false);
  });

  it("keeps the picked account when it becomes signed out, and blocks the start", async () => {
    await show({ accounts: [added("m1", "Work")] });
    await onAntigravity();
    pick("Work");
    refresh({ accounts: [added("m1", "Work", { status: "signed_out" })] });
    expect(shown()).toBe("Work");
    expect(screen.getByText("Work is signed out on studio.")).toBeDefined();
    expect(start().disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    expect(await screen.findByRole("dialog", { name: "Sign in as Work" })).toBeDefined();
  });

  it("keeps a picked machine login when it becomes signed out", async () => {
    await show({ accounts: [added("m1", "Work")] });
    await onAntigravity();
    pick("Work");
    pick("Machine login");
    refresh({ here: signedOut, accounts: [added("m1", "Work")] });
    expect(shown()).toBe("Machine login");
    expect(screen.getByText("Antigravity is not signed in on studio.")).toBeDefined();
    expect(start().disabled).toBe(true);
  });

  it("keeps the account it showed when only the model was picked", async () => {
    await show({ accounts: [added("m2", "Work")] });
    on("m2");
    fireEvent.click(screen.getByRole("button", { name: /^Model/ }));
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "gemini-4-neon-high" }));
    expect(shown()).toBe("Machine login");
    refresh({ there: signedOut, accounts: [added("m2", "Work")] });
    expect(shown()).toBe("Machine login");
    expect(start().disabled).toBe(true);
  });

  it("keeps the account it showed on another machine when only the model was picked there", async () => {
    const calls = await show({ accounts: [added("m1", "Home"), added("m2", "Work")] });
    await onAntigravity();
    pick("Home");
    on("m2");
    expect(shown()).toBe("Machine login");
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "gemini-4-neon-high" }));
    refresh({ there: signedOut, accounts: [added("m2", "Work")] });
    expect(shown()).toBe("Machine login");
    expect(start().disabled).toBe(true);
    pick("Work");
    expect(await sent(calls)).toMatchObject({ provider: "antigravity", model: "gemini-4-neon-high", account: "antigravity/m2-Work" });
  });

  it("keeps the account another machine showed when the machine was changed last", async () => {
    const calls = await show({ accounts: [added("m2", "Work")] });
    await onAntigravity();
    on("m2");
    expect(shown()).toBe("Machine login");
    refresh({ there: signedOut, accounts: [added("m2", "Work")] });
    expect(shown()).toBe("Machine login");
    expect(screen.getByText("Antigravity is not signed in on laptop.")).toBeDefined();
    expect(start().disabled).toBe(true);
    pick("Work");
    expect(await sent(calls)).toMatchObject({ provider: "antigravity", account: "antigravity/m2-Work" });
  });

  it("keeps each machine's own pick when the machine changes and changes back", async () => {
    const calls = await show({ accounts: [added("m1", "Work"), added("m2", "Laptop")] });
    await onAntigravity();
    pick("Work");
    on("m2");
    pick("Laptop");
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "gemini-4-neon-high" }));
    on("m1");
    expect(shown()).toBe("Work");
    on("m2");
    expect(shown()).toBe("Laptop");
    on("m1");
    expect(await sent(calls)).toMatchObject({ model: "gemini-4-neon-high", account: "antigravity/m1-Work" });
  });

  it("does not hold an account when the machine changes before Antigravity was picked", async () => {
    await show({ accounts: [added("m2", "Work")] });
    on("m2");
    refresh({ there: signedOut, accounts: [added("m2", "Work")] });
    await onAntigravity();
    expect(shown()).toBe("Work");
    expect(start().disabled).toBe(false);
  });

  it("keeps the picked account when only the model was picked after it", async () => {
    const calls = await show({ accounts: [added("m1", "Work")] });
    await onAntigravity();
    pick("Work");
    fireEvent.click(within(await screen.findByTestId("model-picker-popover")).getByRole("button", { name: "gemini-4-neon-high" }));
    expect(await sent(calls)).toMatchObject({ model: "gemini-4-neon-high", account: "antigravity/m1-Work" });
  });

  it("blocks the start when the picked account's machine stops reporting accounts, until the machine login is picked", async () => {
    await show({ accounts: [added("m1", "Work")] });
    await onAntigravity();
    pick("Work");
    refresh({ here: { ...agy, accounts: undefined }, accounts: [added("m1", "Work")] });
    expect(screen.getByText("No Antigravity account on studio.")).toBeDefined();
    expect(start().disabled).toBe(true);
    pick("Machine login");
    expect(start().disabled).toBe(false);
  });

  it("does not move to another login when the picked account is removed", async () => {
    await show({ accounts: [added("m1", "Work"), added("m1", "Personal")] });
    await onAntigravity();
    pick("Work");
    refresh({ accounts: [added("m1", "Personal")] });
    expect(screen.getByText("No Antigravity account on studio.")).toBeDefined();
    expect(start().disabled).toBe(true);
    pick("Personal");
    expect(start().disabled).toBe(false);
  });

  it("goes to the other machine's own first pick when the machine changes", async () => {
    const calls = await show({ there: signedOut, accounts: [added("m1", "Work"), added("m2", "Laptop")] });
    await onAntigravity();
    pick("Work");
    on("m2");
    expect(shown()).toBe("Laptop");
    expect(await sent(calls)).toMatchObject({ account: "antigravity/m2-Laptop" });
  });

  it("shows no account to pick on a machine that does not report it takes them", async () => {
    await show({ here: { ...agy, accounts: undefined }, accounts: [added("m1", "Work")] });
    await onAntigravity();
    expect(screen.queryByRole("combobox", { name: "Account" })).toBeNull();
    expect(screen.getByText("Google account on studio")).toBeDefined();
  });
});
