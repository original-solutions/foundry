import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { AnyRecord, MachineSample, SharedSettings } from "./api";
import { emptyState, type MachineView } from "./fleet";
import type { AccountRecord } from "./generated/wire";
import { SettingsAccounts } from "./SettingsAccounts";
import { session, settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

const sample = (): MachineSample => ({ load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null });
const machine = (id: string, status: MachineView["status"] = "online"): MachineView => ({ id, name: `name-${id}`, listed: true, status, sample: sample(), workspaces: [] });
const fleetOf = [machine("w4"), machine("w5"), machine("mac"), machine("vps", "offline")];

const account = (owner: string, email: string, status: AccountRecord["status"] = "ready", extra: Partial<AccountRecord> = {}): AccountRecord => ({
  id: `${owner}-${email}`,
  owner,
  provider: "claude",
  identity: `org/${email}`,
  email,
  plan: { subscription: "max" },
  directory: `/h/accounts/${email}`,
  status,
  ...extra,
});

async function page(accounts: AccountRecord[], extra: { shared?: Partial<SharedSettings>; records?: AnyRecord[]; machines?: MachineView[] } = {}) {
  const state = { ...emptyState, synced: true, accounts, records: extra.records ?? [], settings: settings(extra.shared) };
  return renderApp(<SettingsAccounts {...pageProps({ state, machines: extra.machines ?? fleetOf })} />, "/settings/accounts");
}

const list = () => screen.getByRole("list", { name: "Claude accounts" });
const rows = () => within(list()).getAllByRole("listitem");
const order = (...emails: string[]) => ({ accounts: { providers: { claude: { order: emails.map((e) => `org/${e}`) } } } });

describe("SettingsAccounts ordering and grouping", () => {
  it("lists the identities in the shared order, numbered from 1, with any identity missing from the order after them", async () => {
    await page([account("w4", "late@x.dev"), account("w4", "b@x.dev"), account("w5", "a@x.dev")], { shared: order("b@x.dev", "a@x.dev") });
    expect(rows().map((r) => within(r).getByTestId("account-email").textContent)).toEqual(["b@x.dev", "a@x.dev", "late@x.dev"]);
    expect(rows().map((r) => within(r).getByTestId("account-position").textContent)).toEqual(["1", "2", "3"]);
  });

  it("groups one identity's records from every machine into one row, with a chip per machine in name order showing its status", async () => {
    await page([account("w5", "a@x.dev"), account("mac", "a@x.dev", "signed_out"), account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s1", name: "fix" } })]);
    expect(rows()).toHaveLength(1);
    const chips = within(rows()[0]).getAllByTestId("machine-chip").map((c) => c.textContent);
    expect(chips).toEqual(["name-macSigned out", "name-w4At limit", "name-w5Ready"]);
  });

  it("shows the email, the plan and a drag handle on each row, with Disable and Remove", async () => {
    await page([account("w4", "a@x.dev", "ready", { plan: { subscription: "pro" } })]);
    const row = rows()[0];
    expect(within(row).getByTestId("account-email").textContent).toBe("a@x.dev");
    expect(within(row).getByTestId("account-plan").textContent).toBe("Pro");
    expect(within(row).getByLabelText("Drag to reorder")).toBeDefined();
    expect(within(row).getByRole("button", { name: "Disable" })).toBeDefined();
    expect(within(row).getByRole("button", { name: "Remove" })).toBeDefined();
  });

  it("leaves out a removed identity and a record its machine marked removed", async () => {
    await page([account("w4", "a@x.dev"), account("w5", "a@x.dev", "ready", { removed: true }), account("w4", "gone@x.dev")], {
      shared: { accounts: { providers: { claude: { removed: ["org/gone@x.dev"] } } } },
    });
    expect(rows()).toHaveLength(1);
    expect(within(rows()[0]).getAllByTestId("machine-chip").map((c) => c.textContent)).toEqual(["name-w4Ready"]);
    expect(screen.queryByText("gone@x.dev")).toBeNull();
  });

  it("names a machine the fleet does not list by its id", async () => {
    await page([account("elsewhere", "a@x.dev")]);
    expect(within(rows()[0]).getByTestId("machine-chip").textContent).toBe("elsewhereReady");
  });
});

describe("SettingsAccounts status lines", () => {
  it("says where and in which session an identity hit its limit, with Try again opening that session", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix-login-redirect" } })], { records: [session("w4", "s9", "ws1", "t9")] });
    const row = rows()[0];
    expect(within(row).getByText("Hit its usage limit on name-w4 during session fix-login-redirect. Starts on name-w4 stop until a model turn completes.")).toBeDefined();
    expect(within(row).getByRole("link", { name: "Try again" }).getAttribute("href")).toBe("/terminals/t9");
  });

  it("shows Try again as text when the session it hit its limit in is not known", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } })]);
    expect(within(rows()[0]).queryByRole("link", { name: "Try again" })).toBeNull();
    expect(within(rows()[0]).getByText("Try again")).toBeDefined();
  });

  it("says where an identity is signed out, with Sign in again", async () => {
    await page([account("w5", "ci@x.dev", "signed_out")]);
    const row = rows()[0];
    expect(within(row).getByText("Signed out on name-w5.")).toBeDefined();
    expect(within(row).getByRole("button", { name: "Sign in again" })).toBeDefined();
  });

  it("offers Sign in on another machine when every sign-in is ready and a machine has no record for the identity", async () => {
    await page([account("w4", "a@x.dev"), account("w5", "a@x.dev"), account("mac", "a@x.dev"), account("w4", "b@x.dev"), account("w5", "b@x.dev"), account("mac", "b@x.dev"), account("vps", "b@x.dev")]);
    expect(within(rows()[0]).getByRole("button", { name: "Sign in on another machine" })).toBeDefined();
    expect(within(rows()[1]).queryByRole("button", { name: "Sign in on another machine" })).toBeNull();
  });

  it("puts the status line in place of Sign in on another machine", async () => {
    await page([account("w5", "ci@x.dev", "signed_out")]);
    expect(within(rows()[0]).queryByRole("button", { name: "Sign in on another machine" })).toBeNull();
  });

  it("counts an offline machine with no record as another machine", async () => {
    await page([account("w4", "a@x.dev"), account("w5", "a@x.dev"), account("mac", "a@x.dev")]);
    expect(within(rows()[0]).getByRole("button", { name: "Sign in on another machine" })).toBeDefined();
  });

  it("leaves Sign in on another machine off a row with an at limit sign-in, even with machines that have no record", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("mac", "a@x.dev")]);
    expect(within(rows()[0]).queryByRole("button", { name: "Sign in on another machine" })).toBeNull();
  });

  it.each(["failed", "unknown"] as const)("leaves Sign in on another machine off a row with a %s sign-in", async (status) => {
    await page([account("w4", "a@x.dev"), account("w5", "a@x.dev", status)]);
    expect(within(rows()[0]).queryByRole("button", { name: "Sign in on another machine" })).toBeNull();
  });

  it("draws each status message as one text node, as the reference does", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("w5", "ci@x.dev", "signed_out")]);
    const messages = rows().map((row) => within(row).getByTestId("status-line").firstElementChild!);
    expect(messages.map((message) => message.childNodes.length)).toEqual([1, 1]);
  });

  it("shows only the at-limit line when one sign-in is at limit and another is signed out", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("w5", "a@x.dev", "signed_out")]);
    const lines = within(rows()[0]).getAllByTestId("status-line");
    expect(lines).toHaveLength(1);
    expect(lines[0].textContent).toBe("Hit its usage limit on name-w4 during session fix. Starts on name-w4 stop until a model turn completes.Try again");
  });

  it("adds no status line while every sign-in is ready", async () => {
    await page([account("w4", "a@x.dev")]);
    expect(within(rows()[0]).queryByTestId("status-line")).toBeNull();
  });
});

describe("SettingsAccounts disabled", () => {
  it("lists a disabled identity under Disabled with Enable and Remove, and not in the main list", async () => {
    await page([account("w4", "a@x.dev"), account("w4", "old@x.dev", "ready", { plan: { subscription: "pro" } })], {
      shared: { accounts: { providers: { claude: { disabled: ["org/old@x.dev"] } } } },
    });
    expect(rows()).toHaveLength(1);
    expect(screen.getByText("Disabled", { selector: "p" })).toBeDefined();
    const disabled = within(screen.getByRole("list", { name: "Disabled accounts" })).getAllByRole("listitem");
    expect(disabled).toHaveLength(1);
    expect(within(disabled[0]).getByText("old@x.dev")).toBeDefined();
    expect(within(disabled[0]).getByText("Pro")).toBeDefined();
    expect(within(disabled[0]).getByRole("button", { name: "Enable" })).toBeDefined();
    expect(within(disabled[0]).getByRole("button", { name: "Remove" })).toBeDefined();
  });

  it("shows no Disabled list when nothing is disabled", async () => {
    await page([account("w4", "a@x.dev")]);
    expect(screen.queryByRole("list", { name: "Disabled accounts" })).toBeNull();
  });
});

describe("SettingsAccounts unwired actions", () => {
  const busy = async () =>
    page([account("w4", "a@x.dev"), account("w4", "b@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("w5", "ci@x.dev", "signed_out"), account("w4", "old@x.dev")], {
      shared: { accounts: { providers: { claude: { disabled: ["org/old@x.dev"] } } } },
      records: [session("w4", "s9", "ws1", "t9")],
    });

  it("keeps Add Claude account and the sign-in links disabled until #1424 wires them, and wires every other button", async () => {
    await busy();
    const buttons = screen.getAllByRole("button");
    const unwired = buttons.filter((b) => b.getAttribute("aria-disabled") === "true").map((b) => b.textContent);
    expect(unwired.sort()).toEqual(["Add Claude account", "Sign in again", "Sign in on another machine"].sort());
    expect(buttons.map((b) => b.textContent)).toEqual(expect.arrayContaining(["Disable", "Remove", "Enable", "Claude", "opus", "high"]));
    expect(within(rows()[1]).getByRole("link", { name: "Try again" }).getAttribute("aria-disabled")).toBeNull();
  });

  it("shows a not-allowed cursor only on the unwired buttons, and not on the drag handle or Try again", async () => {
    await busy();
    const notAllowed = (el: Element) => el.classList.contains("aria-disabled:cursor-not-allowed") || el.classList.contains("cursor-not-allowed");
    expect(
      screen
        .getAllByRole("button")
        .filter(notAllowed)
        .map((b) => b.textContent)
        .sort(),
    ).toEqual(["Add Claude account", "Sign in again", "Sign in on another machine"].sort());
    expect(screen.getAllByLabelText("Drag to reorder").filter(notAllowed)).toEqual([]);
    expect(notAllowed(within(rows()[1]).getByRole("link", { name: "Try again" }))).toBe(false);
  });
});

describe("SettingsAccounts edits", () => {
  const done = () => new Response(null, { status: 200 });
  const emails = () => rows().map((r) => within(r).getByTestId("account-email").textContent);
  const handle = (at: number) => within(rows()[at]).getByLabelText("Drag to reorder");
  const three = [account("w4", "a@x.dev"), account("w4", "b@x.dev"), account("w4", "c@x.dev"), account("w4", "old@x.dev")];
  const shared = { accounts: { providers: { claude: { order: ["org/a@x.dev", "org/old@x.dev", "org/b@x.dev", "org/c@x.dev"], disabled: ["org/old@x.dev"] } } } };

  function drag(from: number, to: number) {
    fireEvent.dragStart(handle(from));
    fireEvent.dragEnter(rows()[to]);
    fireEvent.dragOver(rows()[to]);
    fireEvent.drop(rows()[to]);
    fireEvent.dragEnd(handle(from));
  }

  async function choose(button: string, value: string) {
    fireEvent.keyDown(screen.getByRole("button", { name: button }), { key: "Enter" });
    const menu = await screen.findByRole("menu");
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: value }));
  }

  it("sends the new order when a row is dragged by its handle onto another, keeping the disabled identity where it was", async () => {
    const calls = mockFetch(done());
    await page(three, { shared });
    drag(2, 0);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/accounts/order", method: "POST", body: { provider: "claude", order: ["org/c@x.dev", "org/a@x.dev", "org/old@x.dev", "org/b@x.dev"] } });
    await waitFor(() => expect(emails()).toEqual(["c@x.dev", "a@x.dev", "b@x.dev"]));
  });

  it("puts a row dragged down in the place of the row it is dropped on", async () => {
    const calls = mockFetch(done());
    await page(three, { shared });
    drag(0, 1);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ provider: "claude", order: ["org/old@x.dev", "org/b@x.dev", "org/a@x.dev", "org/c@x.dev"] });
  });

  it("adds an identity missing from the shared order to the order it sends", async () => {
    const calls = mockFetch(done());
    await page([account("w4", "a@x.dev"), account("w4", "late@x.dev")], { shared: order("a@x.dev") });
    drag(1, 0);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ provider: "claude", order: ["org/late@x.dev", "org/a@x.dev"] });
  });

  it("sends nothing when a row is dropped on itself", async () => {
    const calls = mockFetch();
    await page(three, { shared });
    drag(1, 1);
    expect(calls).toEqual([]);
    expect(emails()).toEqual(["a@x.dev", "b@x.dev", "c@x.dev"]);
  });

  it("moves a row up and down from its handle with the arrow keys", async () => {
    const calls = mockFetch(done(), done());
    await page(three, { shared });
    fireEvent.keyDown(handle(1), { key: "ArrowUp" });
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toEqual({ provider: "claude", order: ["org/b@x.dev", "org/a@x.dev", "org/old@x.dev", "org/c@x.dev"] });
    await waitFor(() => expect(emails()).toEqual(["b@x.dev", "a@x.dev", "c@x.dev"]));
    fireEvent.keyDown(handle(1), { key: "ArrowDown" });
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1].body).toEqual({ provider: "claude", order: ["org/b@x.dev", "org/old@x.dev", "org/c@x.dev", "org/a@x.dev"] });
  });

  it("sends nothing for ArrowUp on the first row or ArrowDown on the last", async () => {
    const calls = mockFetch();
    await page(three, { shared });
    fireEvent.keyDown(handle(0), { key: "ArrowUp" });
    fireEvent.keyDown(handle(2), { key: "ArrowDown" });
    expect(calls).toEqual([]);
  });

  it.each([
    ["Disable", "Claude accounts", "/api/accounts/disable"],
    ["Remove", "Claude accounts", "/api/accounts/remove"],
    ["Enable", "Disabled accounts", "/api/accounts/enable"],
    ["Remove", "Disabled accounts", "/api/accounts/remove"],
  ])("sends %s from a row of %s to %s with its identity", async (action, listName, url) => {
    const calls = mockFetch(done());
    await page(three, { shared });
    const row = within(screen.getByRole("list", { name: listName })).getAllByRole("listitem")[listName === "Claude accounts" ? 1 : 0];
    fireEvent.click(within(row).getByRole("button", { name: action }));
    await waitFor(() => expect(calls).toHaveLength(1));
    const identity = listName === "Claude accounts" ? "org/b@x.dev" : "org/old@x.dev";
    expect(calls[0]).toEqual({ url, method: "POST", body: { provider: "claude", identity } });
  });

  it.each([
    ["Provider Claude", "Claude", { provider: "claude", model: "sonnet", effort: "medium" }],
    ["Model sonnet", "haiku", { provider: "claude", model: "haiku", effort: "medium" }],
    ["Model sonnet", "opus", { provider: "claude", model: "opus", effort: "medium" }],
    ["Effort medium", "max", { provider: "claude", model: "sonnet", effort: "max" }],
    ["Effort medium", "xhigh", { provider: "claude", model: "sonnet", effort: "xhigh" }],
  ])("sends the defaults when %s is changed to %s", async (button, value, body) => {
    const calls = mockFetch(done());
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } } });
    await choose(button, value);
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/accounts/defaults", method: "POST", body });
  });

  it("offers every effort the daemon takes, and the catalogue models with a custom default among them", async () => {
    mockFetch();
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "claude-sonnet-5-5[1m]", effort: "low" } } } });
    fireEvent.keyDown(screen.getByRole("button", { name: "Effort low" }), { key: "Enter" });
    const efforts = await screen.findByRole("menu");
    expect(within(efforts).getAllByRole("menuitemradio").map((i) => i.textContent)).toEqual(["low", "medium", "high", "xhigh", "max"]);
    expect(within(efforts).getByRole("menuitemradio", { name: "low" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.keyDown(efforts, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    fireEvent.keyDown(screen.getByRole("button", { name: "Model claude-sonnet-5-5[1m]" }), { key: "Enter" });
    const models = await screen.findByRole("menu");
    expect(within(models).getAllByRole("menuitemradio").map((i) => i.textContent)).toEqual(["opus", "sonnet", "haiku", "claude-sonnet-5-5[1m]"]);
  });

  it("shows the defaults it sent until the settings move on", async () => {
    mockFetch(done());
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } } });
    await choose("Effort medium", "max");
    expect(await screen.findByRole("button", { name: "Effort max" })).toBeDefined();
  });

  it("shows a refused order's error and goes on showing the order the settings hold", async () => {
    mockFetch(json(409, { error: "the coordinator refused the order" }));
    await page(three, { shared });
    drag(2, 0);
    expect((await screen.findByRole("alert")).textContent).toBe("the coordinator refused the order");
    expect(emails()).toEqual(["a@x.dev", "b@x.dev", "c@x.dev"]);
  });

  it("shows a refused Disable's error and leaves the row where the settings have it", async () => {
    mockFetch(json(400, { error: "org/b@x.dev is removed" }));
    await page(three, { shared });
    fireEvent.click(within(rows()[1]).getByRole("button", { name: "Disable" }));
    expect((await screen.findByRole("alert")).textContent).toBe("org/b@x.dev is removed");
    expect(emails()).toEqual(["a@x.dev", "b@x.dev", "c@x.dev"]);
  });

  it("shows refused defaults' error and goes on showing the defaults the settings hold", async () => {
    mockFetch(json(400, { error: "the effort is none of low, medium, high, xhigh, max" }));
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } } });
    await choose("Effort medium", "max");
    expect((await screen.findByRole("alert")).textContent).toBe("the effort is none of low, medium, high, xhigh, max");
    expect(screen.getByRole("button", { name: "Effort medium" })).toBeDefined();
  });

  it("clears a refusal when the next edit is accepted", async () => {
    mockFetch(json(400, { error: "org/b@x.dev is removed" }), done());
    await page(three, { shared });
    fireEvent.click(within(rows()[1]).getByRole("button", { name: "Disable" }));
    await screen.findByRole("alert");
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Disable" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("shows no alert before any edit", async () => {
    await page(three, { shared });
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("SettingsAccounts defaults and notes", () => {
  it("shows the shared defaults for new sessions, with the factory note under them", async () => {
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } } });
    expect(screen.getByRole("heading", { name: "AI accounts" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Provider Claude" }).textContent).toBe("Claude");
    expect(screen.getByRole("button", { name: "Model sonnet" }).textContent).toBe("sonnet");
    expect(screen.getByRole("button", { name: "Effort medium" }).textContent).toBe("medium");
    expect(screen.getByText("The factory keeps its own model and effort.")).toBeDefined();
  });

  it("shows Claude, opus and high when the settings hold no defaults", async () => {
    await page([]);
    expect(screen.getByRole("button", { name: "Provider Claude" }).textContent).toBe("Claude");
    expect(screen.getByRole("button", { name: "Model opus" }).textContent).toBe("opus");
    expect(screen.getByRole("button", { name: "Effort high" }).textContent).toBe("high");
  });

  it("puts the separate home note beside Add Claude account, and shows only the Claude section", async () => {
    await page([account("w4", "a@x.dev")]);
    expect(screen.getByRole("button", { name: "Add Claude account" })).toBeDefined();
    expect(screen.getByText("Each account is its own Claude Code home. Your CLAUDE.md, MCP servers and commands in ~/.claude do not follow into it.")).toBeDefined();
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Defaults for new sessions", "Claude"]);
  });
});
