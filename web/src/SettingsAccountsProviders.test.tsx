import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyState, type FleetState, type MachineView } from "./fleet";
import { AGENT_PROVIDERS_SINCE, INSTALL_CLI_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld, MachineHeld } from "./generated/wire";
import type { MachineSample, SharedSettings } from "./api";
import { fieldLook } from "./Modal";
import { SettingsAccounts } from "./SettingsAccounts";
import { settings } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, pageProps, renderApp, withFleet, type Routes } from "./test-utils";

const open = vi.hoisted(() => ({ sessions: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  ANTIGRAVITY_OPEN: false,
  GROK_OPEN: false,
  CODEX_OPEN: {
    builds: false,
    seats: false,
    get sessions() {
      return open.sessions;
    },
  },
}));
vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, machine, onEnded }: { id: string; machine: string; onEnded: () => void }) => (
    <button type="button" onClick={onEnded}>{`terminal ${id} on ${machine}`}</button>
  ),
}));

const sample: MachineSample = { load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null };
const machine = (id: string, status: MachineView["status"] = "online"): MachineView => ({
  id,
  name: `name-${id}`,
  listed: true,
  status,
  sample,
  workspaces: [],
});
const machines = [machine("w4"), machine("w5"), machine("mac"), machine("vps", "offline")];

const record = (owner: string, provider: AccountRecord["provider"], identity: string, email: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({
  id: `${owner}-${identity}`,
  owner,
  provider,
  identity,
  email,
  directory: `/h/accounts/${identity}`,
  status: "ready",
  ...extra,
});
const claude = (owner: string, email: string, extra: Partial<AccountRecord> = {}) => record(owner, "claude", `org/${email}`, email, extra);
const codex = (owner: string, label: string, extra: Partial<AccountRecord> = {}) => record(owner, "codex", `chatgpt/${label}`, label, extra);
const key = (owner: string, provider: AccountRecord["provider"], id: string, label: string, extra: Partial<AccountRecord> = {}) => record(owner, provider, `key/${id}`, label, { kind: "api_key", ...extra });

const KEY = "sk-secret-0123456789";
const URL_ = "https://codex.example.com/v1";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

async function page(accounts: AccountRecord[] = [], accountSettings?: SharedSettings["accounts"], { shown = machines, ...report }: Partial<FleetState> & { shown?: MachineView[] } = {}) {
  const state = { ...emptyState, synced: true, accounts, records: [], settings: settings(accountSettings ? { accounts: accountSettings } : {}), ...report };
  let show: (fleet: MachineView[]) => void = () => undefined;
  function Page() {
    const [fleet, setFleet] = useState(shown);
    show = setFleet;
    return withFleet(<SettingsAccounts {...pageProps({ state, machines: fleet, here: "w4" })} />);
  }
  const view = await renderApp(<Page />, "/settings/accounts");
  return { ...view, goes: (id: string, status: MachineView["status"]) => act(() => show(shown.map((m) => (m.id === id ? machine(id, status) : m)))) };
}

const dialog = () => screen.getByRole("dialog");
const pick = (name: string) => fireEvent.click(within(dialog()).getByRole("radio", { name }));
const type = (label: string, value: string) => fireEvent.change(within(dialog()).getByLabelText(label), { target: { value } });
const press = (name: string) => fireEvent.click(within(dialog()).getByRole("button", { name }));
const box = (name: string) => within(dialog()).getByRole("checkbox", { name }) as HTMLInputElement;
const tick = (name: string) => fireEvent.click(box(name));
const input = (label: string) => within(dialog()).getByLabelText(label) as HTMLInputElement;
const results = () => within(within(dialog()).getByRole("list", { name: "Machines" })).getAllByRole("listitem").map((li) => li.textContent);
const row = (text: string) => {
  const found = screen.getAllByRole("listitem").find((li) => li.textContent?.includes(text));
  if (!found) throw new Error(`no row for ${text}`);
  return found;
};
const tasks = () => act(async () => new Promise((resolve) => setTimeout(resolve, 20)));
const escape = async () => {
  fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
  await tasks();
};
const clickOutside = async () => {
  await tasks();
  fireEvent.pointerDown(document.body);
  fireEvent.pointerUp(document.body);
  fireEvent.click(document.body);
  await tasks();
};
const listed = (name: string) => within(screen.getByRole("list", { name })).getAllByTestId("account-email").map((e) => e.textContent);

const openAdd = () => fireEvent.click(screen.getByRole("button", { name: "Add account" }));
const openForm = (provider: "Claude" | "Codex", kind: "Sign-in" | "API key" | "Endpoint") => {
  openAdd();
  pick(provider);
  pick(kind);
};

const started = { sign_in: "s1", terminal: "t1" };
const bodies = (fake: ReturnType<typeof fakeDaemon>, part: string) => fake.reads.filter((c) => c.url.endsWith(part)).map((c) => [c.url, c.body]);

function daemon(routes: Routes = {}) {
  return fakeDaemon({
    "POST /api/machines/:id/accounts/sign-in": () => json(200, started),
    "POST /api/machines/:id/accounts/sign-in/:id": () => json(200, { state: "signed_in", email: "Work", plan: {} }),
    "POST /api/machines/:id/accounts/key": () => json(200, {}),
    ...routes,
  });
}

beforeEach(() => FakeSocket.install());
afterEach(async () => {
  await endTest();
  open.sessions = true;
  localStorage.clear();
  sessionStorage.clear();
  vi.restoreAllMocks();
});

describe("SettingsAccounts while Codex is not open", () => {
  it("shows today's page and dialog, with no Codex section, account or control", async () => {
    open.sessions = false;
    daemon();
    await page([claude("w4", "a@x.dev"), codex("w4", "Work", { status: "signed_out" })]);
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Manual sessions and schedules start with", "Claude"]);
    expect(screen.queryByRole("button", { name: "Add account" })).toBeNull();
    expect(screen.queryByText("Work")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Add Claude account" }));
    expect(within(dialog()).getByRole("heading", { name: "Add Claude account" })).toBeDefined();
    expect(within(dialog()).getAllByRole("radiogroup").map((g) => g.getAttribute("aria-label"))).toEqual(["Machine"]);
    expect(within(dialog()).queryAllByRole("textbox")).toEqual([]);
  });

  it("shows a ready Claude key as today's account, with the sign-in's Remove words", async () => {
    open.sessions = false;
    daemon();
    await page([key("w4", "claude", "1", "Work key")]);
    expect(within(row("Work key")).queryByRole("button", { name: "Add to another machine" })).toBeNull();
    fireEvent.click(within(row("Work key")).getByRole("button", { name: "Remove" }));
    expect(within(screen.getByRole("alertdialog")).getByText("Foundry stops using it on every machine. Its directories stay, with their sign-in and transcripts, and running sessions are untouched.")).toBeDefined();
  });
});

describe("SettingsAccounts Codex sign-in", () => {
  it("offers both providers, and an endpoint for Codex only", async () => {
    daemon();
    await page();
    openAdd();
    expect(within(dialog()).getByRole("heading", { name: "Add account" })).toBeDefined();
    const names = (group: string) => within(within(dialog()).getByRole("radiogroup", { name: group })).getAllByRole("radio").map((r) => r.textContent);
    expect(names("Provider")).toEqual(["Claude", "Codex"]);
    expect(names("Account type")).toEqual(["Sign-in", "API key"]);
    pick("Codex");
    expect(names("Account type")).toEqual(["Sign-in", "API key", "Endpoint"]);
    pick("Endpoint");
    pick("Claude");
    expect(names("Account type")).toEqual(["Sign-in", "API key"]);
    expect(within(dialog()).getByRole("radio", { name: "Sign-in" }).getAttribute("aria-checked")).toBe("true");
  });

  it("starts a Claude sign-in exactly as today", async () => {
    const fake = daemon();
    await page();
    openAdd();
    expect(within(dialog()).queryByLabelText("Label")).toBeNull();
    expect(dialog().textContent).toContain("Pick the machine to sign in on. A terminal opens there running claude auth login.");
    pick("name-w5");
    press("Open sign-in terminal");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "claude" }]]);
  });

  it("needs a label, says what a ChatGPT plan runs, and opens the terminal dialog", async () => {
    const fake = daemon();
    await page();
    openForm("Codex", "Sign-in");
    expect(within(dialog()).getByText("Use the same name on each machine for the same ChatGPT account.")).toBeDefined();
    expect(within(dialog()).getByText("A ChatGPT plan runs the sessions you start. Factory work needs an OpenAI API key.")).toBeDefined();
    expect(dialog().textContent).not.toContain("claude auth login");
    pick("name-w5");
    const go = () => within(dialog()).getByRole("button", { name: "Open sign-in terminal" }) as HTMLButtonElement;
    const device = () => within(dialog()).getByRole("button", { name: "Sign in with a device code" }) as HTMLButtonElement;
    expect([go().disabled, device().disabled]).toEqual([true, true]);
    type("Label", "   ");
    expect([go().disabled, device().disabled]).toEqual([true, true]);
    type("Label", "x".repeat(65));
    expect([go().disabled, device().disabled]).toEqual([true, true]);
    type("Label", "  Work ");
    fireEvent.click(go());
    expect(await screen.findByRole("button", { name: "terminal t1 on w5" })).toBeDefined();
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "codex", label: "Work" }]]);
    expect(await screen.findByText("Signed in as Work on name-w5.")).toBeDefined();
  });

  it("sends device_auth from the second button", async () => {
    const fake = daemon();
    await page();
    openForm("Codex", "Sign-in");
    type("Label", "Work");
    pick("name-w5");
    press("Sign in with a device code");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "codex", label: "Work", device_auth: true }]]);
  });

  it("shows the refusal of a sign-in, and opens no terminal", async () => {
    daemon({ "POST /api/machines/:id/accounts/sign-in": () => json(503, { error: "Foundry could not reach the rest of the fleet. Try again." }) });
    await page();
    openForm("Codex", "Sign-in");
    type("Label", "Work");
    pick("name-w5");
    press("Open sign-in terminal");
    expect((await within(dialog()).findByRole("alert")).textContent).toBe("Foundry could not reach the rest of the fleet. Try again.");
    expect(screen.queryByTestId("sign-in-terminal-modal")).toBeNull();
  });

  it.each([
    ["signed_out", "Signed out on name-w5."],
    ["failed", "Failed on name-w5."],
  ] as const)("offers Sign in again on a Codex sign-in that is %s, and sends that row's label", async (status, line) => {
    const fake = daemon();
    await page([codex("w4", "Work"), codex("w5", "Work", { status })]);
    expect(within(row("Work")).getByText(line)).toBeDefined();
    fireEvent.click(within(row("Work")).getByRole("button", { name: "Sign in again" }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in as Work" })).toBeDefined();
    expect(within(dialog()).queryByLabelText("Label")).toBeNull();
    expect(within(dialog()).queryByRole("radiogroup", { name: "Provider" })).toBeNull();
    expect(within(dialog()).getByRole("radio", { name: "name-w5" }).getAttribute("aria-checked")).toBe("true");
    press("Open sign-in terminal");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "codex", label: "Work" }]]);
  });

  it("offers no Sign in again on a ready Codex sign-in, a failed Claude one, or any key", async () => {
    daemon();
    await page([codex("w4", "Work"), claude("w4", "a@x.dev", { status: "failed" }), key("w4", "codex", "1", "Codex key", { status: "failed" }), key("w4", "claude", "2", "Claude key", { status: "signed_out" })]);
    expect(screen.queryByRole("button", { name: "Sign in again" })).toBeNull();
    expect(screen.getAllByRole("button", { name: "Sign in on another machine" })).toHaveLength(1);
  });

  it("signs a ready Codex account in on another machine under its label", async () => {
    const fake = daemon();
    await page([codex("w4", "Work")]);
    fireEvent.click(within(row("Work")).getByRole("button", { name: "Sign in on another machine" }));
    expect((within(dialog()).getByRole("radio", { name: "name-w4" }) as HTMLButtonElement).disabled).toBe(true);
    pick("name-mac");
    press("Open sign-in terminal");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/mac/accounts/sign-in", { provider: "codex", label: "Work" }]]);
  });
});

describe("SettingsAccounts Codex sign-in on an older machine without Codex", () => {
  const OLDER = INSTALL_CLI_SINCE - 1;
  const holding = (...agents: AgentHeld[]): MachineHeld => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents });
  const cli: AgentHeld = { provider: "codex", version: "0.50.0", models: [] };
  const unreadable: MachineHeld = { ...holding(), unread_agents: ["codex"] };
  const report = {
    held: { w4: holding(cli), w5: holding(), mac: holding(cli), vps: holding() },
    protocol: OLDER,
    protocols: { w5: OLDER, mac: OLDER, vps: OLDER },
  };
  const radio = (name: string) => within(dialog()).getByRole<HTMLButtonElement>("radio", { name });
  const chosen = () => within(dialog()).getAllByRole("radio").filter((r) => r.getAttribute("aria-checked") === "true" && r.closest("[aria-label=Machine]")).map((r) => r.getAttribute("aria-label"));
  const reads = (name: string) => [radio(name).textContent, radio(name).disabled];
  const start = () => within(dialog()).getByRole<HTMLButtonElement>("button", { name: "Open sign-in terminal" });

  it("shows it as Codex not installed in Add account, and a click does not choose it", async () => {
    const fake = daemon();
    await page([], undefined, report);
    openForm("Codex", "Sign-in");
    type("Label", "Work");
    expect(["name-w4", "name-w5", "name-mac", "name-vps"].map(reads)).toEqual([
      ["name-w4online", false],
      ["name-w5Codex not installed", true],
      ["name-maconline", false],
      ["name-vpsOffline", true],
    ]);
    pick("name-w5");
    expect(chosen()).toEqual([]);
    expect(start().disabled).toBe(true);
    pick("name-mac");
    press("Open sign-in terminal");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in").map(([url]) => url)).toEqual(["/api/machines/mac/accounts/sign-in"]);
  });

  it("shows it as Codex not installed in Sign in on another machine, and signed in where the account is", async () => {
    daemon();
    await page([codex("w4", "Work"), codex("mac", "Work")], undefined, { ...report, held: { ...report.held, mac: holding() } });
    fireEvent.click(within(row("Work")).getByRole("button", { name: "Sign in on another machine" }));
    expect(["name-w4", "name-w5", "name-mac", "name-vps"].map(reads)).toEqual([
      ["name-w4signed in", true],
      ["name-w5Codex not installed", true],
      ["name-macsigned in", true],
      ["name-vpsOffline", true],
    ]);
    pick("name-w5");
    expect(chosen()).toEqual([]);
    expect(start().title).toBe("Pick a machine to sign in on");
  });

  it("is skipped by the arrow keys", async () => {
    daemon();
    await page([], undefined, report);
    openForm("Codex", "Sign-in");
    pick("name-w4");
    fireEvent.keyDown(radio("name-w4"), { key: "ArrowDown" });
    expect(chosen()).toEqual(["name-mac"]);
    fireEvent.keyDown(radio("name-mac"), { key: "ArrowUp" });
    expect(chosen()).toEqual(["name-w4"]);
  });

  it("is not the opening selection of Sign in again", async () => {
    daemon();
    await page([codex("w5", "Work", { status: "signed_out" })], undefined, report);
    fireEvent.click(within(row("Work")).getByRole("button", { name: "Sign in again" }));
    expect(within(dialog()).getByRole("heading", { name: "Sign in as Work" })).toBeDefined();
    expect(chosen()).toEqual([]);
    expect(start().disabled).toBe(true);
    expect(radio("name-w4").tabIndex).toBe(0);
  });

  it("is not chosen as the only online machine, which one with Codex is", async () => {
    daemon();
    const { unmount } = await page([], undefined, { ...report, shown: [machine("w5"), machine("vps", "offline")] });
    openForm("Codex", "Sign-in");
    expect(chosen()).toEqual([]);
    unmount();
    await page([], undefined, { ...report, shown: [machine("mac"), machine("vps", "offline")] });
    openForm("Codex", "Sign-in");
    expect(chosen()).toEqual(["name-mac"]);
  });

  it.each([
    ["the fleet is not synced", { synced: false }],
    ["the machine runs an older Foundry", { protocols: { ...report.protocols, w5: AGENT_PROVIDERS_SINCE - 1 } }],
    ["the machine has reported nothing", { held: { w4: holding(cli) } }],
    ["the machine has a Codex it could not read", { held: { ...report.held, w5: unreadable } }],
  ] as const)("can be picked and reads online while %s", async (_, unknown) => {
    daemon();
    await page([], undefined, { ...report, ...unknown });
    openForm("Codex", "Sign-in");
    expect(reads("name-w5")).toEqual(["name-w5online", false]);
    pick("name-w5");
    expect(chosen()).toEqual(["name-w5"]);
  });

  it("can still be picked for a Claude sign-in", async () => {
    const fake = daemon();
    await page([], undefined, report);
    openForm("Claude", "Sign-in");
    expect(reads("name-w5")).toEqual(["name-w5online", false]);
    pick("name-w5");
    press("Open sign-in terminal");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "claude" }]]);
  });

  it.each(["Open sign-in terminal", "Sign in with a device code"])("shows the machine's own refusal after %s", async (button) => {
    const words = "the sign-in could not start; see the daemon log";
    daemon({ "POST /api/machines/:id/accounts/sign-in": () => json(500, { error: words }) });
    await page([], undefined, report);
    openForm("Codex", "Sign-in");
    type("Label", "Work");
    pick("name-mac");
    press(button);
    expect((await within(dialog()).findByRole("alert")).textContent).toBe(words);
    expect(screen.queryByTestId("sign-in-terminal-modal")).toBeNull();
  });
});

describe("SettingsAccounts Codex sign-in on a machine that installs Codex", () => {
  const holding = (...agents: AgentHeld[]): MachineHeld => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents });
  const cli: AgentHeld = { provider: "codex", version: "0.50.0", models: [] };
  const report = {
    held: { w4: holding(), w5: holding(), mac: holding(cli), vps: holding() },
    protocol: INSTALL_CLI_SINCE,
    protocols: { w5: INSTALL_CLI_SINCE, mac: INSTALL_CLI_SINCE, vps: INSTALL_CLI_SINCE },
  };
  const radio = (name: string) => within(dialog()).getByRole<HTMLButtonElement>("radio", { name });
  const chosen = () => within(dialog()).getAllByRole("radio").filter((r) => r.getAttribute("aria-checked") === "true" && r.closest("[aria-label=Machine]")).map((r) => r.getAttribute("aria-label"));
  const reads = (name: string) => [radio(name).textContent, radio(name).disabled];

  it("says so in Add account, and the sign-in starts there", async () => {
    const fake = daemon();
    await page([], undefined, report);
    openForm("Codex", "Sign-in");
    type("Label", "Work");
    expect(["name-w4", "name-w5", "name-mac", "name-vps"].map(reads)).toEqual([
      ["name-w4online, installs Codex", false],
      ["name-w5online, installs Codex", false],
      ["name-maconline", false],
      ["name-vpsOffline", true],
    ]);
    pick("name-w5");
    expect(chosen()).toEqual(["name-w5"]);
    press("Open sign-in terminal");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "codex", label: "Work" }]]);
  });

  it("says so in Sign in on another machine, and the sign-in starts there with a device code", async () => {
    const fake = daemon();
    await page([codex("mac", "Work")], undefined, report);
    fireEvent.click(within(row("Work")).getByRole("button", { name: "Sign in on another machine" }));
    expect(["name-w5", "name-mac"].map(reads)).toEqual([
      ["name-w5online, installs Codex", false],
      ["name-macsigned in", true],
    ]);
    pick("name-w5");
    press("Sign in with a device code");
    await screen.findByTestId("sign-in-terminal-modal");
    expect(bodies(fake, "/sign-in")).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "codex", label: "Work", device_auth: true }]]);
  });

  it("is the opening selection of Sign in again, and of a fleet with no other machine online", async () => {
    daemon();
    const { unmount } = await page([codex("w5", "Work", { status: "signed_out" })], undefined, report);
    fireEvent.click(within(row("Work")).getByRole("button", { name: "Sign in again" }));
    expect(chosen()).toEqual(["name-w5"]);
    unmount();
    await page([], undefined, { ...report, shown: [machine("w5"), machine("vps", "offline")] });
    openForm("Codex", "Sign-in");
    expect(chosen()).toEqual(["name-w5"]);
  });

  it("reads online for a Claude sign-in", async () => {
    daemon();
    await page([], undefined, report);
    openForm("Claude", "Sign-in");
    expect(reads("name-w5")).toEqual(["name-w5online", false]);
  });
});

describe("SettingsAccounts key and endpoint", () => {
  const fill = () => {
    type("Label", " Work key ");
    type("API key", KEY);
  };

  it.each(["Claude", "Codex"] as const)("sends a %s key for two machines under one random id", async (provider) => {
    const fake = daemon();
    await page();
    openForm(provider, "API key");
    expect(within(dialog()).getByText("A new key is used after every sign-in, until you move it in Settings.")).toBeDefined();
    expect(within(dialog()).getByText("Set a spending limit with the vendor. Factory builds in this fleet can reach this key.")).toBeDefined();
    expect(dialog().textContent).not.toContain("Responses API");
    expect(within(dialog()).queryByLabelText("Endpoint URL")).toBeNull();
    const add = () => within(dialog()).getByRole("button", { name: "Add key" }) as HTMLButtonElement;
    expect(add().disabled).toBe(true);
    fill();
    expect(add().disabled).toBe(true);
    tick("name-w4");
    tick("name-w5");
    expect((within(dialog()).getByRole("checkbox", { name: "name-vps" }) as HTMLInputElement).disabled).toBe(true);
    fireEvent.click(add());
    await waitFor(() => expect(within(dialog()).getAllByText("Key stored.")).toHaveLength(2));
    const sent = bodies(fake, "/key") as [string, Record<string, string>][];
    const id = sent[0][1].id;
    expect(id).toMatch(UUID);
    const body = { provider: provider.toLowerCase(), id, label: "Work key", key: KEY };
    expect(sent).toEqual([
      ["/api/machines/w4/accounts/key", body],
      ["/api/machines/w5/accounts/key", body],
    ]);
  });

  it("makes a new id for the next account", async () => {
    const fake = daemon();
    await page();
    for (let n = 0; n < 2; n++) {
      openForm("Codex", "API key");
      fill();
      tick("name-w4");
      press("Add key");
      await within(dialog()).findByText("Key stored.");
      press("Done");
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    }
    const ids = (bodies(fake, "/key") as [string, { id: string }][]).map(([, b]) => b.id);
    expect(new Set(ids).size).toBe(2);
  });

  it("sends an endpoint's url, and says what an endpoint must speak and what it is for", async () => {
    const fake = daemon();
    await page();
    openForm("Codex", "Endpoint");
    for (const words of [
      "A new key is used after every sign-in, until you move it in Settings.",
      "Set a spending limit with the vendor. Factory builds in this fleet can reach this key.",
      "Codex needs an endpoint that speaks OpenAI's Responses API.",
      "An endpoint is for upstreams you are permitted to call, and never for one that routes calls through a subscription. Foundry does not check what is behind it.",
    ])
      expect(within(dialog()).getByText(words)).toBeDefined();
    fill();
    tick("name-w5");
    const add = within(dialog()).getByRole("button", { name: "Add endpoint" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    type("Endpoint URL", ` ${URL_} `);
    fireEvent.click(add);
    expect(await within(dialog()).findByText("Endpoint stored.")).toBeDefined();
    expect(bodies(fake, "/key")).toEqual([["/api/machines/w5/accounts/key", { provider: "codex", id: expect.stringMatching(UUID), label: "Work key", key: KEY, url: URL_ }]]);
  });

  it.each([
    ["API key", "Add key", "Key stored.", undefined],
    ["Endpoint", "Add endpoint", "Endpoint stored.", URL_],
  ] as const)("shows each machine's own result for %s, and sends the same id again to the one that refused", async (kind, button, stored, url) => {
    let refusing = true;
    const fake = daemon({
      "POST /api/machines/:id/accounts/key": (_init, path) => (refusing && path.includes("/w5/") ? json(409, { error: "This machine is too old for that." }) : json(200, {})),
    });
    await page();
    openForm("Codex", kind);
    fill();
    if (url) type("Endpoint URL", url);
    tick("name-w4");
    tick("name-w5");
    press(button);
    await waitFor(() => expect(results()).toEqual([`name-w4${stored}`, "name-w5This machine is too old for that.", "name-mac", "name-vpsOffline"]));
    expect(within(dialog()).getByRole("alert").textContent).toBe("This machine is too old for that.");
    expect([box("name-w4").disabled, box("name-w5").checked]).toEqual([true, true]);
    expect(input("Label").readOnly).toBe(true);
    if (url) expect(input("Endpoint URL").readOnly).toBe(true);
    refusing = false;
    press(button);
    await waitFor(() => expect(results().slice(0, 2)).toEqual([`name-w4${stored}`, `name-w5${stored}`]));
    const sent = bodies(fake, "/key") as [string, { id: string }][];
    expect(sent.map(([path]) => path)).toEqual(["/api/machines/w4/accounts/key", "/api/machines/w5/accounts/key", "/api/machines/w5/accounts/key"]);
    const body = { provider: "codex", id: sent[0][1].id, label: "Work key", key: KEY, ...(url ? { url } : {}) };
    expect(sent.map(([, b]) => b)).toEqual([body, body, body]);
  });

  it("locks the form and every way of closing it while a key is being stored", async () => {
    let answer: (response: Response) => void = () => undefined;
    const fake = daemon({ "POST /api/machines/:id/accounts/key": () => new Promise<Response>((resolve) => (answer = resolve)) });
    await page();
    openForm("Codex", "API key");
    fill();
    tick("name-w4");
    press("Add key");
    expect(results()).toEqual(["name-w4Storing…", "name-w5", "name-mac", "name-vpsOffline"]);
    const button = (name: string) => within(dialog()).getByRole("button", { name }) as HTMLButtonElement;
    const radios = () => within(dialog()).getAllByRole("radio") as HTMLButtonElement[];
    expect(radios().map((r) => [r.textContent, r.disabled])).toEqual([["Claude", true], ["Codex", true], ["Sign-in", true], ["API key", true], ["Endpoint", true]]);
    expect(["name-w4", "name-w5", "name-mac"].map((name) => box(name).disabled)).toEqual([true, true, true]);
    expect([input("Label").readOnly, input("API key").readOnly]).toEqual([true, true]);
    expect([button("Add key").disabled, button("Cancel").disabled]).toEqual([true, true]);
    expect(within(dialog()).queryByRole("button", { name: "Close" })).toBeNull();
    fireEvent.submit(input("Label").form as HTMLFormElement);
    await escape();
    expect(screen.queryByRole("dialog")).not.toBeNull();
    await clickOutside();
    expect(screen.queryByRole("dialog")).not.toBeNull();
    expect(bodies(fake, "/key")).toHaveLength(1);
    await act(async () => answer(json(200, {})));
    expect(await within(dialog()).findByText("Key stored.")).toBeDefined();
    expect([button("Done").disabled, box("name-w5").disabled, radios().some((r) => r.disabled)]).toEqual([false, false, false]);
    expect(button("Close")).toBeDefined();
    await clickOutside();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("closes on Escape when no key is being stored", async () => {
    daemon();
    await page();
    openForm("Codex", "API key");
    await escape();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("says a ticked machine that went offline has no key, and keeps the key for it", async () => {
    const fake = daemon();
    const view = await page();
    openForm("Codex", "API key");
    fill();
    tick("name-w4");
    tick("name-w5");
    view.goes("w5", "offline");
    press("Add key");
    await waitFor(() => expect(results().slice(0, 2)).toEqual(["name-w4Key stored.", "name-w5Offlinename-w5 went offline before the key was sent, so it is not stored there."]));
    expect(within(dialog()).getByRole("alert").textContent).toBe("name-w5 went offline before the key was sent, so it is not stored there.");
    expect(input("API key").value).toBe(KEY);
    view.goes("w5", "online");
    press("Add key");
    await waitFor(() => expect(results().slice(0, 2)).toEqual(["name-w4Key stored.", "name-w5Key stored."]));
    expect(bodies(fake, "/key").map(([path]) => path)).toEqual(["/api/machines/w4/accounts/key", "/api/machines/w5/accounts/key"]);
    expect(input("API key").value).toBe("");
  });

  const unsure = "Foundry could not confirm that name-w5 stored it. Check whether the account's row shows name-w5 before you add it there again.";

  it.each([
    ["an answer that never came", () => Promise.reject(new TypeError("Failed to fetch"))],
    ["a 504", () => json(504, { error: "name-w5 did not answer." })],
  ] as const)("does not call %s a refusal, and sends again only when the machine is ticked again", async (_name, lost) => {
    let losing = true;
    const fake = daemon({ "POST /api/machines/:id/accounts/key": (_init, path) => (losing && path.includes("/w5/") ? lost() : json(200, {})) });
    await page();
    openForm("Codex", "API key");
    fill();
    tick("name-w5");
    press("Add key");
    expect((await within(dialog()).findByRole("alert")).textContent).toBe(unsure);
    expect([box("name-w5").checked, box("name-w5").disabled]).toEqual([false, false]);
    expect([input("Label").readOnly, input("API key").value]).toEqual([true, KEY]);
    expect(within(dialog()).getByRole("button", { name: "Done" })).toBeDefined();
    losing = false;
    tick("name-w5");
    press("Add key");
    await within(dialog()).findByText("Key stored.");
    const sent = bodies(fake, "/key") as [string, { id: string }][];
    expect(sent).toHaveLength(2);
    expect(sent[1]).toEqual(sent[0]);
  });

  const lostOnce = async (then: () => Response) => {
    let sent = 0;
    const fake = daemon({ "POST /api/machines/:id/accounts/key": (_init, path) => (!path.includes("/w5/") ? json(200, {}) : sent++ === 0 ? json(504, {}) : then()) });
    const view = await page();
    openForm("Codex", "Endpoint");
    type("Label", "Work");
    type("API key", KEY);
    type("Endpoint URL", URL_);
    tick("name-w5");
    press("Add endpoint");
    await waitFor(() => expect(results()[1]).toBe(`name-w5${unsure}`));
    return { ...view, fake };
  };
  const stillLocked = () => {
    expect([input("Label").readOnly, input("Endpoint URL").readOnly]).toEqual([true, true]);
    expect(within(dialog()).getByRole("button", { name: "Done" })).toBeDefined();
    expect(within(dialog()).queryByRole("button", { name: "Cancel" })).toBeNull();
    expect(input("API key").value).toBe(KEY);
  };

  it("still cannot say whether a machine has the key when it goes offline before the retry", async () => {
    const { goes, fake } = await lostOnce(() => json(200, {}));
    tick("name-w5");
    tick("name-w4");
    goes("w5", "offline");
    press("Add endpoint");
    await waitFor(() => expect(results().slice(0, 2)).toEqual(["name-w4Endpoint stored.", `name-w5Offline${unsure}`]));
    expect(box("name-w5").checked).toBe(false);
    expect(bodies(fake, "/key").map(([path]) => path)).toEqual(["/api/machines/w5/accounts/key", "/api/machines/w4/accounts/key"]);
    stillLocked();
  });

  it("keeps the doubt and the locks when the retry is refused, until the machine stores it", async () => {
    let refusing = true;
    await lostOnce(() => (refusing ? json(409, { error: "Work is already on name-w5. Remove it to use another key." }) : json(200, {})));
    const doubted = "name-w5Work is already on name-w5. Remove it to use another key.An earlier try may have stored it. Check whether the account's row shows name-w5 before you remove it or add it there again.";
    const refusedAgain = async () => {
      tick("name-w5");
      press("Add endpoint");
      await waitFor(() => expect(results()[1]).toBe(doubted));
      expect(box("name-w5").checked).toBe(false);
      stillLocked();
    };
    await refusedAgain();
    await refusedAgain();
    refusing = false;
    tick("name-w5");
    press("Add endpoint");
    await waitFor(() => expect(results()[1]).toBe("name-w5Endpoint stored."));
    expect(box("name-w5").checked).toBe(true);
  });

  it("stops waiting for a machine that never answers, and cannot say whether it stored the key", async () => {
    const limit = new AbortController();
    const timeout = vi.spyOn(AbortSignal, "timeout").mockReturnValue(limit.signal);
    daemon({ "POST /api/machines/:id/accounts/key": (init) => new Promise<Response>((_resolve, reject) => init?.signal?.addEventListener("abort", () => reject(new DOMException("timed out", "TimeoutError")))) });
    await page();
    openForm("Codex", "API key");
    fill();
    tick("name-w5");
    press("Add key");
    expect(timeout).toHaveBeenCalledWith(60_000);
    expect(within(dialog()).getByText("Storing…")).toBeDefined();
    await act(async () => limit.abort());
    expect((await within(dialog()).findByRole("alert")).textContent).toBe(unsure);
    expect((within(dialog()).getByRole("button", { name: "Done" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("draws its fields with the look the app's other fields have", async () => {
    daemon();
    await page();
    openForm("Codex", "Endpoint");
    for (const label of ["Label", "Endpoint URL", "API key"]) expect(input(label).className.split(" ")).toEqual(expect.arrayContaining(fieldLook.split(" ")));
  });

  it("says how a Claude key gets its first use, on the machine that stored it only", async () => {
    daemon({ "POST /api/machines/:id/accounts/key": (_init, url) => (url.includes("/w5/") ? json(503, { error: "name-w5 is offline." }) : json(200, {})) });
    await page([key("w4", "claude", "1", "Stored key", { status: "failed" })]);
    expect(within(row("Stored key")).getByTestId("machine-chip").textContent).toBe("name-w4Failed");
    const first = (name: string) => `Before the factory can use this key on ${name}, start one session there with it picked and choose Try again. Claude Code asks once whether to use the key. This costs one short model call.`;
    openForm("Claude", "API key");
    fill();
    tick("name-w4");
    tick("name-w5");
    expect(dialog().textContent).not.toContain("Before the factory");
    press("Add key");
    expect(await within(dialog()).findByText(first("name-w4"))).toBeDefined();
    await within(dialog()).findByText("name-w5 is offline.");
    expect(within(dialog()).queryByText(first("name-w5"))).toBeNull();
  });

  it("says nothing about a first use for a Codex key", async () => {
    daemon();
    await page();
    openForm("Codex", "API key");
    fill();
    tick("name-w4");
    press("Add key");
    await within(dialog()).findByText("Key stored.");
    expect(dialog().textContent).not.toContain("Before the factory");
  });

  it.each([
    ["a key", "claude", { kind: "api_key", status: "failed" }, "Add key", undefined],
    ["an endpoint", "codex", { kind: "endpoint" }, "Add endpoint", URL_],
  ] as const)("adds %s to another machine from its row, with the row's id and the key asked for again", async (_name, provider, extra, button, url) => {
    const fake = daemon();
    await page([key("w4", provider, "11111111-2222-4333-8444-555555555555", "Work key", extra)]);
    fireEvent.click(within(row("Work key")).getByRole("button", { name: "Add to another machine" }));
    expect(within(dialog()).getByRole("heading", { name: "Add Work key to another machine" })).toBeDefined();
    expect(within(dialog()).queryByRole("radiogroup", { name: "Provider" })).toBeNull();
    expect(within(dialog()).queryByLabelText("Label")).toBeNull();
    expect((within(dialog()).getByRole("checkbox", { name: "name-w4" }) as HTMLInputElement).disabled).toBe(true);
    const field = within(dialog()).getByLabelText("API key") as HTMLInputElement;
    expect(field.value).toBe("");
    tick("name-mac");
    if (url) type("Endpoint URL", url);
    type("API key", KEY);
    press(button);
    await within(dialog()).findByText(url ? "Endpoint stored." : "Key stored.");
    expect(bodies(fake, "/key")).toEqual([["/api/machines/mac/accounts/key", { provider, id: "11111111-2222-4333-8444-555555555555", label: "Work key", key: KEY, ...(url ? { url } : {}) }]]);
  });

  it("keeps the key in the request body only, and clears the field when the dialog closes", async () => {
    const fake = daemon({ "POST /api/machines/:id/accounts/key": () => json(409, { error: "Not now." }) });
    const view = await page();
    openForm("Codex", "API key");
    fill();
    const field = within(dialog()).getByLabelText("API key") as HTMLInputElement;
    expect(field.type).toBe("password");
    expect(field.name).toBe("");
    tick("name-w4");
    press("Add key");
    await within(dialog()).findByRole("alert");
    expect(fake.reads.filter((c) => c.url.includes(KEY))).toEqual([]);
    expect(location.href).not.toContain(KEY);
    expect(document.body.textContent).not.toContain(KEY);
    expect(JSON.stringify({ ...localStorage })).not.toContain(KEY);
    expect(JSON.stringify({ ...sessionStorage })).not.toContain(KEY);
    press("Cancel");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    openForm("Codex", "API key");
    expect((within(dialog()).getByLabelText("API key") as HTMLInputElement).value).toBe("");
    view.unmount();
  });

  it("clears the key when every ticked machine has it, and when the provider or the type changes", async () => {
    daemon();
    await page();
    openForm("Claude", "API key");
    const field = () => within(dialog()).getByLabelText("API key") as HTMLInputElement;
    fill();
    pick("Codex");
    expect(field().value).toBe("");
    fill();
    pick("Endpoint");
    expect(field().value).toBe("");
    pick("API key");
    fill();
    tick("name-w4");
    press("Add key");
    await within(dialog()).findByText("Key stored.");
    expect(field().value).toBe("");
  });
});

describe("SettingsAccounts lists by provider", () => {
  const all = [
    key("w4", "codex", "b", "Key b"),
    codex("w4", "Zed"),
    key("w4", "codex", "a", "Key a", { kind: "endpoint" }),
    codex("w4", "Alpha"),
    codex("w4", "Mine"),
    codex("w4", "Off"),
    claude("w4", "a@x.dev"),
    claude("w4", "b@x.dev"),
  ];
  const shared = { providers: { claude: { order: ["org/b@x.dev", "org/a@x.dev"] }, codex: { order: ["chatgpt/Mine", "chatgpt/Off"], disabled: ["chatgpt/Off"] } } };

  it("gives each provider its own list and order, a sign-in outside the order before a key or an endpoint", async () => {
    await page(all, shared);
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Manual sessions and schedules start with", "Claude", "Codex"]);
    expect(listed("Claude accounts")).toEqual(["b@x.dev", "a@x.dev"]);
    expect(listed("Codex accounts")).toEqual(["Mine", "Alpha", "Zed", "Key a", "Key b"]);
    expect(within(screen.getByRole("list", { name: "Disabled Codex accounts" })).getAllByRole("listitem").map((r) => r.textContent)).toEqual([expect.stringContaining("Off")]);
    expect(screen.queryByRole("list", { name: "Disabled accounts" })).toBeNull();
  });

  it("saves the whole Codex list as shown after a drag, for Codex", async () => {
    const fake = daemon({ "POST /api/accounts/order": () => new Response(null, { status: 200 }) });
    await page(all, shared);
    const handle = within(row("Key b")).getByLabelText("Drag to reorder");
    fireEvent.dragStart(handle);
    fireEvent.dragOver(row("Zed"));
    fireEvent.drop(row("Zed"));
    fireEvent.dragEnd(handle);
    await waitFor(() => expect(listed("Codex accounts")).toEqual(["Mine", "Alpha", "Key b", "Zed", "Key a"]));
    expect(bodies(fake, "/order")).toEqual([["/api/accounts/order", { provider: "codex", order: ["chatgpt/Mine", "chatgpt/Off", "chatgpt/Alpha", "key/b", "chatgpt/Zed", "key/a"] }]]);
  });

  it("takes no drop from the other provider's list", async () => {
    const fake = daemon();
    await page(all, shared);
    const handle = within(row("a@x.dev")).getByLabelText("Drag to reorder");
    fireEvent.dragStart(handle);
    expect(fireEvent.dragOver(row("Zed"))).toBe(true);
    fireEvent.drop(row("Zed"));
    fireEvent.dragEnd(handle);
    expect(bodies(fake, "/order")).toEqual([]);
  });

  it("disables a Codex account for Codex, and shows a refusal under Codex", async () => {
    const fake = daemon({ "POST /api/accounts/disable": () => json(409, { error: "Every machine must be up to date." }) });
    await page(all, shared);
    fireEvent.click(within(row("Zed")).getByRole("button", { name: "Disable" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("Every machine must be up to date.");
    expect(alert.closest("section")?.querySelector("h3")?.textContent).toBe("Codex");
    expect(bodies(fake, "/disable")).toEqual([["/api/accounts/disable", { provider: "codex", identity: "chatgpt/Zed" }]]);
  });

  it.each([
    ["Key b", "Foundry deletes this key on every machine that has it. An offline machine deletes it when it next joins. To stop the key now, revoke it with its vendor."],
    ["Key a", "Foundry deletes this key on every machine that has it. An offline machine deletes it when it next joins. To stop the key now, revoke it with its vendor."],
    ["Zed", "Foundry stops using it on every machine. Its directories stay, with their sign-in and transcripts, and running sessions are untouched."],
    ["a@x.dev", "Foundry stops using it on every machine. Its directories stay, with their sign-in and transcripts, and running sessions are untouched."],
  ])("says what Remove does to %s", async (name, words) => {
    const fake = daemon({ "POST /api/accounts/remove": () => new Response(null, { status: 200 }) });
    await page(all, shared);
    fireEvent.click(within(row(name)).getByRole("button", { name: "Remove" }));
    const confirm = screen.getByRole("alertdialog");
    expect(within(confirm).getByText(words)).toBeDefined();
    await act(async () => {
      fireEvent.click(within(confirm).getByRole("button", { name: "Remove" }));
    });
    expect(bodies(fake, "/remove")).toHaveLength(1);
  });

  it("keeps the key's Remove words on a disabled key", async () => {
    await page([key("w4", "claude", "1", "Old key")], { providers: { claude: { disabled: ["key/1"] } } });
    fireEvent.click(within(screen.getByRole("list", { name: "Disabled accounts" })).getByRole("button", { name: "Remove" }));
    expect(screen.getByRole("alertdialog").textContent).toContain("Foundry deletes this key on every machine that has it.");
  });
});
