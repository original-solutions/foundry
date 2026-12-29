import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NewSession } from "./NewSession";
import { emptyState } from "./fleet";
import { AGENT_PROVIDERS_SINCE, EFFORTS } from "./generated/limits";
import type { AccountKind, AccountRecord, AccountSettings, AgentHeld, MachineHeld, Provider } from "./generated/wire";
import { fakeDaemon, json, mockFetch, renderApp, withFleet } from "./test-utils";

const codexOpen = vi.hoisted(() => ({ sessions: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  ANTIGRAVITY_OPEN: false,
  GROK_OPEN: false,
  CODEX_OPEN: {
    builds: false,
    seats: false,
    get sessions() {
      return codexOpen.sessions;
    },
  },
}));

afterEach(() => {
  codexOpen.sessions = true;
  vi.unstubAllGlobals();
});

const account = (provider: Provider, identity: string, label: string, kind?: AccountKind, owner = "m1"): AccountRecord => ({
  id: `${owner}-${identity}`,
  owner,
  provider,
  identity,
  email: label,
  directory: `/h/${identity}`,
  status: "ready",
  ...(kind ? { kind } : {}),
});
const login = account("claude", "org/a", "alex@acme.dev");
const claudeKey = account("claude", "key/1", "Billing", "api_key");
const plan = account("codex", "chatgpt/Work", "Work");
const openaiKey = account("codex", "key/2", "Metered", "api_key");
const endpoint = account("codex", "key/3", "Local vLLM", "endpoint");

const codexCli: AgentHeld = {
  provider: "codex",
  version: "0.50.0",
  models: [
    { model: "gpt-5-codex", efforts: ["low", "high"] },
    { model: "gpt-5-mini", efforts: ["medium"] },
  ],
};
const GATEWAY = { key: true, management: false, url: "stored" as const };
const HUB = [{ name: "weekly-deps", description: "Bump every dependency." }];

interface Machine {
  accounts?: AccountRecord[];
  agents?: AgentHeld[];
  gateway?: typeof GATEWAY | null;
  hub?: typeof HUB;
  protocol?: number;
  here?: string;
  startChoices?: boolean;
  settings?: AccountSettings;
  others?: string[];
  unread?: Provider[];
}

const without: MachineHeld = { logins: [], skill: false, default: null, gateway: null, vims: null, agents: [] };

function page({ accounts = [login, plan, openaiKey], agents = [codexCli], gateway = null, hub, protocol = AGENT_PROVIDERS_SINCE, here = "m1", startChoices = true, settings, others = [], unread }: Machine = {}) {
  const speaks = here === "m1" ? { protocol } : { protocol: AGENT_PROVIDERS_SINCE, protocols: { m1: protocol } };
  const spoken = Object.fromEntries(others.map((id) => [id, AGENT_PROVIDERS_SINCE]));
  return withFleet(<NewSession workspace="w1" project="acme-web" branch="main" machine={{ id: "m1", name: "foundry-w4" }} />, {
    here,
    machines: others.map((id) => ({ id, name: `name-${id}`, listed: true, status: "online" as const, sample: null, workspaces: [] })),
    state: {
      ...emptyState,
      synced: true,
      ...speaks,
      protocols: { ...spoken, ...speaks.protocols },
      capabilities: { m1: { machine_settings: true, hosts: true, start_choices: startChoices } },
      accounts,
      settings: { ...emptyState.settings, accounts: settings },
      held: { m1: { logins: [], skill: false, default: null, gateway, vims: null, hub, agents, unread_agents: unread }, ...Object.fromEntries(others.map((id) => [id, without])) },
    },
  });
}

async function dialogOf(machine?: Machine) {
  await renderApp(page(machine));
  fireEvent.click(await screen.findByRole("button", { name: "New session" }));
  return screen.findByRole("dialog");
}

const triggerOf = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^(Claude|Codex) · / });
async function picker(dialog: HTMLElement) {
  if (screen.queryByTestId("model-picker-popover") === null) fireEvent.click(triggerOf(dialog));
  return within(await screen.findByTestId("model-picker-popover"));
}
async function onCodex(machine?: Machine) {
  const dialog = await dialogOf(machine);
  const popover = await picker(dialog);
  fireEvent.click(popover.getByRole("button", { name: "Codex" }));
  return { dialog, popover };
}
const accountTrigger = (dialog: HTMLElement) => within(dialog).getByRole("button", { name: /^Account/ });
async function accountMenu(dialog: HTMLElement) {
  fireEvent.pointerDown(accountTrigger(dialog), { button: 0, ctrlKey: false });
  return within(await screen.findByTestId("account-menu"));
}
type Menu = Awaited<ReturnType<typeof picker>>;
const listed = (menu: Menu) => menu.getAllByRole("menuitemradio").map((item) => item.querySelector("span")?.textContent);
const models = (popover: Menu) => within(popover.getByRole("group", { name: "Models" })).getAllByRole("button").map((b) => b.textContent);
const effortOf = (popover: Menu) => popover.getByRole<HTMLSelectElement>("combobox", { name: "Effort" });
const efforts = (popover: Menu) => [...effortOf(popover).options].map((o) => o.value).filter((v) => v !== "");
const startButton = (dialog: HTMLElement) => within(dialog).getByRole<HTMLButtonElement>("button", { name: "Start session" });
const UNSURE = "This machine's own Claude login if it has one that is not disabled or removed in Foundry, otherwise Billing (API key). Pick an account to be sure.";

describe("New Session before Codex opens", () => {
  it("offers Claude alone and names no payer, whatever the machine reports", async () => {
    codexOpen.sessions = false;
    const dialog = await dialogOf({ hub: HUB });

    expect(triggerOf(dialog).textContent).toBe("Claude · opus · high");
    expect(accountTrigger(dialog).textContent).toBe("Accountalex@acme.dev (automatic)");
    const popover = await picker(dialog);
    expect(popover.getByTestId("provider").textContent).toBe("Claude");
    expect(popover.queryByRole("group", { name: "Provider" })).toBeNull();
    expect(document.body.textContent).not.toMatch(/Codex|Subscription/);
  });

  it("says nothing of a machine without Codex", async () => {
    codexOpen.sessions = false;
    const dialog = await dialogOf({ agents: [] });
    await picker(dialog);
    expect(document.body.textContent).not.toMatch(/Codex|Subscription/);
  });

  it("reads a refusal it has no words for as any other failure", async () => {
    codexOpen.sessions = false;
    mockFetch(json(503, { error: "Work has completed no turn.", reason: "account_turn_failed" }));
    const dialog = await dialogOf();
    fireEvent.click(startButton(dialog));
    expect((await within(dialog).findByRole("alert")).textContent).toContain("Could not start a session in acme-web");
    expect(within(dialog).queryByRole("button", { name: "Try again" })).toBeNull();
  });

  it("still takes another account while a start is pending", async () => {
    codexOpen.sessions = false;
    fakeDaemon({}, new Promise<Response>(() => {}));
    const dialog = await dialogOf({ accounts: [login, account("claude", "org/b", "sam@acme.dev")] });
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(startButton(dialog).disabled).toBe(true));
    fireEvent.click((await accountMenu(dialog)).getByRole("menuitemradio", { name: /sam@acme\.dev/ }));
    expect(accountTrigger(dialog).textContent).toBe("Accountsam@acme.dev");
    await waitFor(() => expect(startButton(dialog).disabled).toBe(false));
  });

  it("leaves the accounts enabled while a start is pending", async () => {
    codexOpen.sessions = false;
    fakeDaemon({}, new Promise<Response>(() => {}));
    const dialog = await dialogOf();
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(startButton(dialog).disabled).toBe(true));
    expect((accountTrigger(dialog) as HTMLButtonElement).disabled).toBe(false);
    expect((await accountMenu(dialog)).getAllByRole("menuitemradio").map((item) => item.getAttribute("aria-disabled"))).not.toContain("true");
  });

  it("shows the default model name as stored, an empty one included", async () => {
    codexOpen.sessions = false;
    const dialog = await dialogOf({ settings: { defaults: { provider: "claude", model: "", effort: "high" } } });
    expect(triggerOf(dialog).textContent).toBe("Claude ·  · high");
  });
});

describe("where New Session offers Codex", () => {
  it("offers Claude and Codex on a machine that reports Codex, Claude chosen", async () => {
    const popover = await picker(await dialogOf());
    const group = within(popover.getByRole("group", { name: "Provider" }));
    expect(group.getAllByRole("button").map((b) => [b.textContent, b.getAttribute("aria-pressed")])).toEqual([
      ["Claude", "true"],
      ["Codex", "false"],
    ]);
    expect(popover.queryByText(/is not installed on/)).toBeNull();
  });

  it("says Codex is not installed on a named machine with no entry", async () => {
    const popover = await picker(await dialogOf({ agents: [] }));
    expect(popover.getByText("Codex is not installed on foundry-w4.")).toBeDefined();
    expect(popover.queryByRole("button", { name: "Codex" })).toBeNull();
  });

  it("offers Codex, and does not call it missing, on a machine that has not read its Codex yet", async () => {
    const popover = await picker(await dialogOf({ agents: [], unread: ["codex"] }));
    expect(popover.getByRole("button", { name: "Codex" })).toBeDefined();
    expect(popover.queryByText(/is not installed on/)).toBeNull();
  });

  it.each(["m1", "m2"])("offers no Codex on a machine older than the wire's agents, though it reports one, seen from %s", async (here) => {
    const popover = await picker(await dialogOf({ protocol: AGENT_PROVIDERS_SINCE - 1, here }));
    expect(popover.queryByRole("button", { name: "Codex" })).toBeNull();
    expect(popover.queryByText(/is not installed on/)).toBeNull();
  });

  it.each(["m1", "m2"])("does not say Codex is missing from a machine too old to report it, seen from %s", async (here) => {
    const popover = await picker(await dialogOf({ agents: [], protocol: AGENT_PROVIDERS_SINCE - 1, here }));
    expect(popover.getByTestId("provider").textContent).toBe("Claude");
    expect(popover.queryByText(/Codex/)).toBeNull();
  });

  it("offers it on another machine by that machine's own protocol", async () => {
    const popover = await picker(await dialogOf({ here: "m2" }));
    expect(popover.getByRole("button", { name: "Codex" })).toBeDefined();
  });

  it("offers no Codex when no machine is named", async () => {
    await renderApp(withFleet(<NewSession workspace="w1" project="acme-web" branch="main" />, { state: { ...emptyState, synced: true, protocol: AGENT_PROVIDERS_SINCE } }));
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    const popover = await picker(await screen.findByRole("dialog"));
    expect(popover.queryByText(/Codex/)).toBeNull();
  });
});

describe("Codex's models and efforts in New Session", () => {
  it("lists the machine's models and only the efforts of the one chosen", async () => {
    const { dialog, popover } = await onCodex({ settings: { defaults: { provider: "claude", model: "sonnet", effort: "high" } } });
    expect(models(popover)).toEqual(["gpt-5-codex", "gpt-5-mini"]);
    expect(popover.queryByRole("button", { name: "Custom model…" })).toBeNull();
    expect(efforts(popover)).toEqual(["low", "high"]);
    expect(triggerOf(dialog).textContent).toBe("Codex · gpt-5-codex · auto");

    fireEvent.change(effortOf(popover), { target: { value: "high" } });
    expect(triggerOf(dialog).textContent).toBe("Codex · gpt-5-codex · high");
    fireEvent.click(popover.getByRole("button", { name: "gpt-5-mini" }));
    expect(efforts(popover)).toEqual(["medium"]);
    expect(triggerOf(dialog).textContent).toBe("Codex · gpt-5-mini · auto");
  });

  it("takes any model name and offers every effort when the machine reports no models", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onCodex({ agents: [{ provider: "codex" }], settings: { defaults: { provider: "claude", model: "sonnet", effort: "high" } } });
    const name = popover.getByRole<HTMLInputElement>("textbox", { name: "Model" });
    expect(name.value).toBe("");
    expect(efforts(popover)).toEqual([...EFFORTS]);
    expect(startButton(dialog).disabled).toBe(true);

    fireEvent.change(name, { target: { value: "   " } });
    expect(startButton(dialog).disabled).toBe(true);
    fireEvent.change(name, { target: { value: " gpt-next " } });
    fireEvent.change(effortOf(popover), { target: { value: "max" } });
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.body).toEqual({ model: "gpt-next", provider: "codex", effort: "max" });
  });

  it("keeps Claude's own choices when it goes back to Claude", async () => {
    const dialog = await dialogOf();
    const popover = await picker(dialog);
    fireEvent.click(popover.getByRole("button", { name: "sonnet" }));
    fireEvent.click(popover.getByRole("button", { name: "Codex" }));
    fireEvent.click(popover.getByRole("button", { name: "Claude" }));
    expect(triggerOf(dialog).textContent).toBe("Claude · sonnet · high");
    expect(models(popover)).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1"]);
  });
});

describe("a start from New Session with a provider", () => {
  it("sends Codex as the provider, with the model the machine reports first", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog } = await onCodex();
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "gpt-5-codex", provider: "codex" } });
  });

  it("sends Codex from a machine that has not read its Codex yet, which decides for itself", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const { dialog, popover } = await onCodex({ agents: [], unread: ["codex"] });
    expect(popover.queryByText(/is not installed on/)).toBeNull();
    expect(startButton(dialog).disabled).toBe(true);
    fireEvent.change(popover.getByRole("textbox", { name: "Model" }), { target: { value: "gpt-next" } });
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.body).toEqual({ model: "gpt-next", provider: "codex" });
  });

  it("sends no provider for Claude", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    fireEvent.click(startButton(await dialogOf()));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.body).toEqual({ model: "opus", effort: "high" });
  });

  it("starts on Claude again the next time it opens", async () => {
    const { dialog } = await onCodex();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(await screen.findByRole("button", { name: "New session" }));
    expect(triggerOf(await screen.findByRole("dialog")).textContent).toBe("Claude · opus · high");
  });
});

describe("the accounts New Session lists for a provider", () => {
  it("lists the chosen provider's accounts alone, in the order of that provider's settings", async () => {
    const settings: AccountSettings = { providers: { codex: { order: ["key/3", "chatgpt/Work"], disabled: [] } } };
    const { dialog } = await onCodex({ accounts: [login, claudeKey, openaiKey, plan, endpoint], settings });
    expect(listed(await accountMenu(dialog))).toEqual(["Local vLLM", "Work", "Metered"]);
  });

  it("drops an account picked for the other provider", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await dialogOf({ accounts: [login, claudeKey, plan] });
    fireEvent.click((await accountMenu(dialog)).getByRole("menuitemradio", { name: /Billing/ }));
    await waitFor(() => expect(document.activeElement).toBe(accountTrigger(dialog)));
    fireEvent.click((await picker(dialog)).getByRole("button", { name: "Codex" }));
    expect(accountTrigger(dialog).textContent).toBe("AccountWork (automatic)Subscription");
    fireEvent.click((await picker(dialog)).getByRole("button", { name: "Claude" }));
    expect(accountTrigger(dialog).textContent).toBe("Accountalex@acme.dev (automatic)Subscription");
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.body).toEqual({ model: "opus", effort: "high" });
  });

  it("sends the Codex account picked, on a machine whose gateway pays for Claude", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await dialogOf({ gateway: GATEWAY });
    expect(within(dialog).getByText("Gateway")).toBeDefined();
    fireEvent.click((await picker(dialog)).getByRole("button", { name: "Codex" }));
    expect(within(dialog).queryByText("Gateway")).toBeNull();
    fireEvent.click((await accountMenu(dialog)).getByRole("menuitemradio", { name: /Metered/ }));
    expect(accountTrigger(dialog).textContent).toBe("AccountMeteredAPI key");
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.body).toEqual({ model: "gpt-5-codex", provider: "codex", account: "key/2" });
  });

  it("says no Codex account is signed in where only Claude's are", async () => {
    const { dialog } = await onCodex({ accounts: [login] });
    expect(within(dialog).getByText("None signed in on foundry-w4")).toBeDefined();
  });
});

describe("what pays for a session New Session starts", () => {
  it.each([
    ["Work (automatic)Subscription", plan],
    ["Metered (automatic)API key", openaiKey],
    ["Local vLLM (automatic)Endpoint", endpoint],
  ])("names the kind of the first Codex account when none is picked: %s", async (words, first) => {
    const { dialog } = await onCodex({ accounts: [first] });
    expect(accountTrigger(dialog).textContent).toBe(`Account${words}`);
  });

  it("names an API key ahead of a Ready plan in the order", async () => {
    const settings: AccountSettings = { providers: { claude: { order: ["key/1", "org/a"], disabled: [] } } };
    const dialog = await dialogOf({ accounts: [login, claudeKey], settings });
    expect(accountTrigger(dialog).textContent).toBe("AccountBilling (automatic)API key");
    expect(document.body.textContent).not.toContain("Pick an account to be sure.");
  });

  it("takes the login over a key, both outside the order and the key's record first", async () => {
    const dialog = await dialogOf({ accounts: [claudeKey, login] });
    expect(accountTrigger(dialog).textContent).toBe("Accountalex@acme.dev (automatic)Subscription");
    expect(document.body.textContent).not.toContain("Pick an account to be sure.");
  });

  it("names no account as automatic when only Claude keys outside the order are left", async () => {
    const calls = mockFetch(json(201, { id: "s2" }));
    const dialog = await dialogOf({ accounts: [account("claude", "key/9", "Spare", "api_key"), claudeKey] });
    expect(within(dialog).getByText(UNSURE)).toBeDefined();
    expect(dialog.textContent).not.toContain("(automatic)");
    const menu = await accountMenu(dialog);
    expect(menu.getAllByRole("menuitemradio").map((item) => item.getAttribute("aria-checked"))).toEqual(["false", "false"]);

    fireEvent.click(menu.getByRole("menuitemradio", { name: /Billing/ }));
    expect(within(dialog).queryByText(UNSURE)).toBeNull();
    expect(accountTrigger(dialog).textContent).toBe("AccountBillingAPI key");
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]!.body).toEqual({ model: "opus", effort: "high", account: "key/1" });
  });

  it("is sure of a Codex key outside the order, which no login of the machine goes before", async () => {
    const { dialog } = await onCodex({ accounts: [openaiKey] });
    expect(document.body.textContent).not.toContain("Pick an account to be sure.");
    expect(accountTrigger(dialog).textContent).toContain("(automatic)");
  });

  it("says Gateway alone for Claude on a gateway machine, keys or not", async () => {
    const dialog = await dialogOf({ accounts: [claudeKey], gateway: GATEWAY });
    expect(within(dialog).getByText("Gateway")).toBeDefined();
    expect(dialog.textContent).not.toMatch(/API key|automatic/);
  });
});

describe("a Codex start New Session was refused", () => {
  const TURN = "Work has completed no turn on foundry-w4 since it was added or since the vendor refused it. Try again, or check the account with its vendor.";

  it("shows an account that completed no turn as sent, and Try again sends the same start with try_again", async () => {
    const calls = mockFetch(json(503, { error: TURN, reason: "account_turn_failed" }), json(201, { id: "s2" }));
    const { dialog } = await onCodex();
    fireEvent.click(startButton(dialog));
    const notice = await within(dialog).findByTestId("account-refused-notice");
    expect(within(notice).getByRole("alert").textContent).toBe(TURN);
    fireEvent.click(within(notice).getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.map((c) => c.body)).toEqual([
      { model: "gpt-5-codex", provider: "codex" },
      { model: "gpt-5-codex", provider: "codex", try_again: true },
    ]);
  });

  it("sends try_again for Codex on a machine whose gateway pays for Claude", async () => {
    const calls = mockFetch(json(503, { error: TURN, reason: "account_turn_failed" }), json(201, { id: "s2" }));
    const { dialog } = await onCodex({ gateway: GATEWAY });
    fireEvent.click(startButton(dialog));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Try again" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]!.body).toEqual({ model: "gpt-5-codex", provider: "codex", try_again: true });
  });

  it("offers no Try again for an account the vendor refused", async () => {
    mockFetch(json(503, { error: "Work is not usable on foundry-w4.", reason: "account_failed" }));
    const { dialog } = await onCodex();
    fireEvent.click(startButton(dialog));
    const notice = await within(dialog).findByTestId("account-refused-notice");
    expect(within(notice).queryByRole("button", { name: "Try again" })).toBeNull();
  });

  it("signs a signed-out Codex account in again as Codex, under its own label", async () => {
    mockFetch(json(503, { error: "Work is signed out on foundry-w4.", reason: "account_signed_out" }));
    const { dialog } = await onCodex();
    fireEvent.click((await accountMenu(dialog)).getByRole("menuitemradio", { name: /Work/ }));
    fireEvent.click(startButton(dialog));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Sign in again" }));
    expect(await screen.findByText("Use the same name on each machine for the same ChatGPT account.")).toBeDefined();
  });

  it("signs in again the account in use when none was picked", async () => {
    mockFetch(json(503, { error: "Work is signed out on foundry-w4.", reason: "account_signed_out" }));
    const { dialog } = await onCodex();
    fireEvent.click(startButton(dialog));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Sign in again" }));
    expect(await screen.findByRole("heading", { name: "Sign in as Work" })).toBeDefined();
    expect(screen.queryByRole("textbox", { name: "Label" })).toBeNull();
  });

  it("offers no machine without Codex when it signs a Codex account in again", async () => {
    mockFetch(json(503, { error: "Work is signed out on foundry-w4.", reason: "account_signed_out" }));
    const { dialog } = await onCodex({ others: ["m2"] });
    fireEvent.click(startButton(dialog));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Sign in again" }));
    const other = await screen.findByRole<HTMLButtonElement>("radio", { name: "name-m2" });
    expect(other.textContent).toBe("name-m2Codex not installed");
    expect(other.disabled).toBe(true);
  });

  it("clears the refusal when the provider changes", async () => {
    mockFetch(json(503, { error: TURN, reason: "account_turn_failed" }));
    const { dialog, popover } = await onCodex();
    fireEvent.click(startButton(dialog));
    await within(dialog).findByTestId("account-refused-notice");
    fireEvent.click(popover.getByRole("button", { name: "Claude" }));
    expect(within(dialog).queryByTestId("account-refused-notice")).toBeNull();
  });
});

describe("a start New Session has sent and not heard back from", () => {
  async function pendingStart(machine?: Machine, before: (dialog: HTMLElement) => Promise<unknown> = async () => {}) {
    let answer: (reply: Response) => void = () => {};
    const calls = fakeDaemon({}, new Promise<Response>((resolve) => (answer = resolve))).calls;
    const { dialog, popover } = await onCodex(machine);
    await before(dialog);
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(startButton(dialog).disabled).toBe(true));
    const ends = async () => {
      expect(startButton(dialog).disabled).toBe(true);
      fireEvent.click(startButton(dialog));
      answer(json(201, { id: "s2" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(calls.map((c) => c.body)).toEqual([{ model: "gpt-5-codex", provider: "codex" }]);
    };
    return { dialog, popover, ends };
  }

  it("keeps its provider, and starts once", async () => {
    const { dialog, popover, ends } = await pendingStart();
    fireEvent.click(popover.getByRole("button", { name: "Claude" }));
    expect(triggerOf(dialog).textContent).toMatch(/^Codex · gpt-5-codex/);
    await ends();
  });

  it("keeps its account, and starts once", async () => {
    const { dialog, ends } = await pendingStart(undefined, accountMenu);
    fireEvent.click(within(screen.getByTestId("account-menu")).getByRole("menuitemradio", { name: /Metered/ }));
    expect(accountTrigger(dialog).textContent).toBe("AccountWork (automatic)Subscription");
    await ends();
  });
});

describe("the provider and account choices while a Codex start is pending", () => {
  const providers = (popover: Menu) => within(popover.getByRole("group", { name: "Provider" })).getAllByRole<HTMLButtonElement>("button").map((b) => b.disabled);

  it("show as disabled, and can be used again once it is refused", async () => {
    let answer: (reply: Response) => void = () => {};
    fakeDaemon({}, new Promise<Response>((resolve) => (answer = resolve)));
    const { dialog, popover } = await onCodex();
    const trigger = accountTrigger(dialog) as HTMLButtonElement;
    expect([...providers(popover), trigger.disabled]).toEqual([false, false, false]);
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect([...providers(popover), trigger.disabled]).toEqual([true, true, true]));
    fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false });
    expect(screen.queryByTestId("account-menu")).toBeNull();
    answer(json(503, { error: "Work has completed no turn.", reason: "account_turn_failed" }));
    await within(dialog).findByRole("button", { name: "Try again" });
    expect([...providers(popover), trigger.disabled]).toEqual([false, false, false]);
  });

  it("disable the accounts of a menu that was already open", async () => {
    fakeDaemon({}, new Promise<Response>(() => {}));
    const { dialog } = await onCodex();
    const menu = await accountMenu(dialog);
    const off = () => menu.getAllByRole("menuitemradio").map((item) => item.getAttribute("aria-disabled"));
    expect(off()).toEqual([null, null]);
    fireEvent.click(startButton(dialog));
    await waitFor(() => expect(off()).toEqual(["true", "true"]));
  });
});

describe("New Session on a machine that takes no start choices", () => {
  const older = { here: "m2", startChoices: false };

  it("names the login in use and what pays, with no menu", async () => {
    const dialog = await dialogOf(older);
    expect(within(dialog).getByText("alex@acme.dev (automatic)").parentElement?.textContent).toBe("Accountalex@acme.dev (automatic)Subscription");
    expect(within(dialog).queryByRole("button", { name: /^Account/ })).toBeNull();
  });

  it("says a Claude key outside the order may not be the account, and asks for no pick it cannot take", async () => {
    const dialog = await dialogOf({ ...older, accounts: [claudeKey] });
    expect(within(dialog).getByText(UNSURE.replace(" Pick an account to be sure.", ""))).toBeDefined();
    expect(dialog.textContent).not.toMatch(/\(automatic\)|Pick an account/);
    expect(within(dialog).queryByRole("button", { name: /^Account/ })).toBeNull();
  });

  it("still sends the Codex account picked, and try_again", async () => {
    const calls = mockFetch(json(503, { error: "Metered has completed no turn.", reason: "account_turn_failed" }), json(201, { id: "s2" }));
    const { dialog } = await onCodex(older);
    fireEvent.click((await accountMenu(dialog)).getByRole("menuitemradio", { name: /Metered/ }));
    fireEvent.click(startButton(dialog));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Try again" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls.map((c) => c.body)).toEqual([
      { model: "gpt-5-codex", provider: "codex", account: "key/2" },
      { model: "gpt-5-codex", provider: "codex", account: "key/2", try_again: true },
    ]);
  });
});

describe("Codex's skills in New Session", () => {
  const OWN = "Codex reads its own skills folder, not this machine's skills hub.";

  it("says Codex reads its own folder on a machine with a hub, and nothing of it for Claude", async () => {
    const { dialog, popover } = await onCodex({ hub: HUB });
    expect(within(dialog).getByText(OWN)).toBeDefined();
    fireEvent.click(popover.getByRole("button", { name: "Claude" }));
    expect(within(dialog).queryByText(OWN)).toBeNull();
  });

  it("says nothing of it where the machine has no hub", async () => {
    const { dialog } = await onCodex();
    expect(within(dialog).queryByText(OWN)).toBeNull();
  });
});
