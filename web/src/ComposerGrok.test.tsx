import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyState, type MachineView } from "./fleet";
import { EFFORTS, GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { Composer, useCreateWorkspace } from "./Composer";
import { settings } from "./test-fixtures";
import { accountOption, endTest, fakeDaemon, FakeSocket, isOff, json, renderApp, withFleet } from "./test-utils";

vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, machine, onEnded }: { id: string; machine: string; onEnded: () => void }) => (
    <button type="button" onClick={onEnded}>{`terminal ${id} on ${machine}`}</button>
  ),
}));

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});
afterEach(async () => {
  await endTest();
});

const NOTE = "Grok reads its own skills folders, not this machine's skills hub.";
const demo = { id: "p1", name: "demo", repo: "/tmp/demo.git" };
const grok: AgentHeld = { provider: "grok", version: "1.0.116" };
const grokAccount = (owner: string, label: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({ id: `${owner}-${label}`, owner, provider: "grok", kind: "subscription", identity: `grok/${owner}-${label}`, email: label, directory: `/h/${label}`, status: "ready", ...extra });
const both = [grokAccount("m1", "Work"), grokAccount("m1", "home"), grokAccount("m2", "lab"), grokAccount("m3", "home")];
const hub = [{ name: "review", description: "Reviews" }];
const holds = (agents?: AgentHeld[], skills?: typeof hub) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents, hub: skills });
const machines = [
  { id: "m1", name: "studio", online: true },
  { id: "m2", name: "laptop", online: true },
  { id: "m3", name: "older", online: true },
];
const listed = machines.map(({ id, name }): MachineView => ({ id, name, listed: true, status: id === "m2" ? "offline" : "online", sample: null, workspaces: [] }));
const choices = { machine_settings: true, hosts: true, start_choices: true };

function Box({ here, accounts }: { here: AgentHeld[]; accounts: AccountRecord[] }) {
  const launch = useCreateWorkspace();
  const given = settings({ accounts: { defaults: { provider: "claude", model: "opus", effort: "medium" } } });
  return withFleet(<Composer id="task" projects={[demo]} workspaces={[]} launch={launch} onCreated={() => {}} doneLabel="Close" settings={given} held={holds(here, hub)} />, {
    state: {
      ...emptyState,
      synced: true,
      accounts,
      settings: given,
      capabilities: { m2: choices, m3: choices },
      held: { m1: holds(here, hub), m2: holds([grok]), m3: holds([grok]) },
      protocol: GROK_SINCE,
      protocols: { m2: GROK_SINCE, m3: GROK_SINCE - 1 },
    },
    here: "m1",
    machines: listed,
  });
}

const daemon = () =>
  fakeDaemon({
    "/api/machines": () => json(200, { me: "m1", machines }),
    "/api/workspaces": () => json(201, { id: "w9" }),
    "/api/workspaces/w9/sessions": () => json(201, { id: "s9" }),
    "POST /api/machines/m1/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }),
    "POST /api/machines/m1/accounts/sign-in/s1/cancel": () => json(200, {}),
  }).reads;
const show = (here = [grok], accounts = both) => renderApp(<Box here={here} accounts={accounts} />);
const type = (value: string) => fireEvent.change(document.getElementById("task") as HTMLElement, { target: { value } });
const send = () => fireEvent.keyDown(document.getElementById("task") as HTMLElement, { key: "Enter", ctrlKey: true });
const on = async (id: string) => fireEvent.change(await screen.findByRole("combobox", { name: "Machine" }), { target: { value: id } });
async function openPicker() {
  if (!screen.queryByTestId("model-picker-popover")) fireEvent.click(screen.getByRole("button", { name: /^Model/ }));
  return within(await screen.findByTestId("model-picker-popover"));
}
async function pick(provider: string) {
  const popover = await openPicker();
  fireEvent.click(popover.getByRole("button", { name: provider }));
  return popover;
}
const effort = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Effort" });
const account = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Account" });
const start = () => screen.getByRole<HTMLButtonElement>("button", { name: "Start" });
const sessions = (calls: { url: string; body?: unknown }[]) => calls.filter((c) => c.url.endsWith("/sessions")).map((c) => c.body);

describe("the composer on Grok", () => {
  it("starts on Grok's own default and the machine's first account by label", async () => {
    const calls = daemon();
    await show();
    type("look");
    await pick("Grok");
    expect(start().disabled).toBe(false);
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "", provider: "grok", account: "grok/m1-home", prompt: "look" }]));
  });

  it("takes a model by name, every effort and another account", async () => {
    const calls = daemon();
    await show();
    type("look");
    const popover = await pick("Grok");
    fireEvent.change(popover.getByRole("textbox", { name: "Model" }), { target: { value: "grok-next" } });
    expect([...effort().options].map((o) => o.value).filter((value) => value !== "")).toEqual([...EFFORTS]);
    fireEvent.change(effort(), { target: { value: "xhigh" } });
    expect([...account().options].map((o) => o.textContent)).toEqual(["home", "Work"]);
    fireEvent.change(account(), { target: { value: "grok/m1-Work" } });
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "grok-next", provider: "grok", effort: "xhigh", account: "grok/m1-Work", prompt: "look" }]));
  });

  describe("with the models the machine's accounts can use", () => {
    const listing: AgentHeld = { ...grok, models: [{ model: "grok-4.7" }, { model: "grok-4.5" }] };
    const rows = (popover: ReturnType<typeof within>) => within(popover.getByRole("group", { name: "Models" })).getAllByRole("button");
    const pressed = (popover: ReturnType<typeof within>) => rows(popover).filter((row) => row.getAttribute("aria-pressed") === "true").map((row) => row.textContent);

    it("offers them under Grok's own default and every effort, and sends the one picked", async () => {
      const calls = daemon();
      await show([listing]);
      type("look");
      const popover = await pick("Grok");
      expect(popover.queryByRole("textbox", { name: "Model" })).toBeNull();
      expect(rows(popover).map((row) => row.textContent)).toEqual(["Grok's own default", "grok-4.7", "grok-4.5"]);
      expect(pressed(popover)).toEqual(["Grok's own default"]);
      fireEvent.click(popover.getByRole("button", { name: "grok-4.5" }));
      expect(screen.getByRole("button", { name: "Model grok-4.5" })).toBeDefined();
      expect([...effort().options].map((o) => o.value).filter((value) => value !== "")).toEqual([...EFFORTS]);
      fireEvent.click(start());
      await waitFor(() => expect(sessions(calls)).toEqual([{ model: "grok-4.5", provider: "grok", account: "grok/m1-home", prompt: "look" }]));
    });

    it("goes back to Grok's own default after another model was picked", async () => {
      const calls = daemon();
      await show([listing]);
      type("look");
      fireEvent.click((await pick("Grok")).getByRole("button", { name: "grok-4.5" }));
      fireEvent.click((await openPicker()).getByRole("button", { name: "Grok's own default" }));
      expect(screen.getByRole("button", { name: "Model Grok's own default" })).toBeDefined();
      fireEvent.click(start());
      await waitFor(() => expect(sessions(calls)).toEqual([{ model: "", provider: "grok", account: "grok/m1-home", prompt: "look" }]));
    });

    it("still shows and sends a draft's model that the machine does not list", async () => {
      const calls = daemon();
      await show([listing]);
      type("look");
      await pick("Grok");
      await on("m2");
      const typed = (await openPicker()).getByRole("textbox", { name: "Model" });
      fireEvent.change(typed, { target: { value: "grok-next" } });
      await on("m1");
      expect(screen.getByRole("button", { name: "Model grok-next" })).toBeDefined();
      const popover = await openPicker();
      expect(rows(popover).map((row) => row.textContent)).toEqual(["Grok's own default", "grok-4.7", "grok-4.5", "grok-next"]);
      expect(pressed(popover)).toEqual(["grok-next"]);
      fireEvent.click(start());
      await waitFor(() => expect(sessions(calls)).toEqual([{ model: "grok-next", provider: "grok", account: "grok/m1-home", prompt: "look" }]));
    });
  });

  it("goes to the new machine's first account when the machine changes", async () => {
    const calls = daemon();
    await show();
    type("look");
    await pick("Grok");
    fireEvent.change(account(), { target: { value: "grok/m1-Work" } });
    await on("m2");
    expect([...account().options].map((o) => o.textContent)).toEqual(["lab"]);
    fireEvent.click(start());
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "", provider: "grok", account: "grok/m2-lab", prompt: "look" }]));
  });

  it("says it reads its own skills folders where the machine has a hub", async () => {
    daemon();
    await show();
    await pick("Grok");
    expect(screen.getByText(NOTE)).toBeDefined();
    await on("m2");
    expect(screen.queryByText(NOTE)).toBeNull();
  });

  it("asks for a newer Foundry on an older machine, and does not offer it", async () => {
    daemon();
    await show();
    await on("m3");
    const popover = await openPicker();
    expect(popover.queryByRole("button", { name: "Grok" })).toBeNull();
    expect(popover.getByText("older runs an older Foundry, which cannot run Grok. Update it first.")).toBeDefined();
    expect(screen.queryByRole("combobox", { name: "Account" })).toBeNull();
  });

  it("is not offered where Foundry chooses the machine", async () => {
    daemon();
    await show();
    await screen.findByRole("combobox", { name: "Machine" });
    fireEvent.change(screen.getByRole("combobox", { name: "Machine" }), { target: { value: "choose" } });
    const popover = await openPicker();
    expect(popover.queryByRole("button", { name: "Grok" })).toBeNull();
  });
});

describe("the composer with a list of tasks for Grok", () => {
  const split = async (label: string) => {
    fireEvent.click(await screen.findByRole("button", { name: "Split into 2 tasks" }));
    expect(screen.getByText("A workspace for each item, with Grok at work on it.")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: label }));
  };

  it("starts each on the account picked", async () => {
    const calls = daemon();
    await show();
    type("- Fix the footer\n- Tidy the readme");
    await pick("Grok");
    fireEvent.change(account(), { target: { value: "grok/m1-Work" } });
    await split("Start 2");
    await waitFor(() => expect(sessions(calls)).toHaveLength(2));
    expect(sessions(calls)).toEqual(["Fix the footer", "Tidy the readme"].map((prompt) => ({ model: "", provider: "grok", account: "grok/m1-Work", prompt })));
  });

  it("sends each as a try of a failed account", async () => {
    const calls = daemon();
    await show([grok], [grokAccount("m1", "home", { status: "failed" })]);
    type("- Fix the footer\n- Tidy the readme");
    await pick("Grok");
    await split("Try again");
    await waitFor(() => expect(sessions(calls)).toHaveLength(2));
    for (const body of sessions(calls)) expect(body).toMatchObject({ provider: "grok", account: "grok/m1-home", try_again: true });
  });
});

describe("the composer where Grok cannot start", () => {
  const refused = async (here: AgentHeld[], accounts: AccountRecord[]) => {
    const calls = daemon();
    await show(here, accounts);
    type("look");
    await pick("Grok");
    expect(start().disabled).toBe(true);
    return calls;
  };

  it("refuses a Grok that is too old", async () => {
    await refused([{ ...grok, version: "1.0.9" }], []);
    expect(screen.getByRole("alert").textContent).toBe("Grok on studio is 1.0.9. Foundry needs 1.0.116 or later. Run grok update there.");
  });

  it("offers Add account where the machine has none", async () => {
    const calls = await refused([grok], [grokAccount("m2", "lab")]);
    expect(screen.getByRole("alert").textContent).toContain("No Grok account on studio.");
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    const add = within(await screen.findByTestId("add-account-modal"));
    fireEvent.change(add.getByRole("textbox", { name: "Label" }), { target: { value: "work" } });
    fireEvent.click(add.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(calls.filter((c) => c.url.endsWith("/sign-in")).map((c) => c.body)).toEqual([{ provider: "grok", label: "work" }]));
  });

  it("shows in Add account the machines as the rest of the page has them", async () => {
    await refused([grok], [grokAccount("m2", "lab")]);
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    await screen.findByTestId("add-account-modal");
    const laptop = accountOption("laptop");
    expect(laptop.textContent).toContain("Offline");
    expect(isOff(laptop)).toBe(true);
  });

  it("offers Sign in again for a signed-out account", async () => {
    await refused([grok], [grokAccount("m1", "home", { status: "signed_out" })]);
    expect(screen.getByRole("alert").textContent).toContain("home is signed out on studio.");
    fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    expect(within(await screen.findByTestId("add-account-modal")).getByText("Sign in as home")).toBeDefined();
  });

  it("starts only the account that can run when the keyboard sends", async () => {
    const calls = await refused([grok], [grokAccount("m1", "home", { status: "signed_out" }), grokAccount("m1", "work")]);
    send();
    fireEvent.change(screen.getByRole("combobox", { name: "Account" }), { target: { value: "grok/m1-work" } });
    send();
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "", provider: "grok", account: "grok/m1-work", prompt: "look" }]));
  });

  it("offers Try again for a failed account, and sends it as one", async () => {
    const calls = await refused([grok], [grokAccount("m1", "home", { status: "failed" })]);
    send();
    expect(screen.getByRole("alert").textContent).toContain("home has completed no turn on studio since it was added or since the vendor refused it.");
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(sessions(calls)).toEqual([{ model: "", provider: "grok", account: "grok/m1-home", try_again: true, prompt: "look" }]));
  });
});
