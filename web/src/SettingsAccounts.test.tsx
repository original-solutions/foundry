import { screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { AnyRecord, MachineSample, SharedSettings } from "./api";
import { emptyState, type MachineView } from "./fleet";
import type { AccountRecord } from "./generated/wire";
import { SettingsAccounts } from "./SettingsAccounts";
import { session, settings } from "./test-fixtures";
import { pageProps, renderApp } from "./test-utils";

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
  it("marks every button disabled until #1423 and #1424 wire it, and keeps Try again a working link", async () => {
    await page([account("w4", "a@x.dev"), account("w4", "b@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("w5", "ci@x.dev", "signed_out"), account("w4", "old@x.dev")], {
      shared: { accounts: { providers: { claude: { disabled: ["org/old@x.dev"] } } } },
      records: [session("w4", "s9", "ws1", "t9")],
    });
    const buttons = screen.getAllByRole("button");
    expect(buttons.map((b) => b.textContent)).toEqual(expect.arrayContaining(["Add Claude account", "Sign in on another machine", "Sign in again", "Disable", "Remove", "Enable"]));
    expect(buttons.filter((b) => b.getAttribute("aria-disabled") !== "true").map((b) => b.textContent)).toEqual([]);
    expect(within(rows()[1]).getByRole("link", { name: "Try again" }).getAttribute("aria-disabled")).toBeNull();
  });

  it("shows a not-allowed cursor on every unwired button and on the drag handle, and not on Try again", async () => {
    await page([account("w4", "a@x.dev"), account("w4", "b@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("w5", "ci@x.dev", "signed_out"), account("w4", "old@x.dev")], {
      shared: { accounts: { providers: { claude: { disabled: ["org/old@x.dev"] } } } },
      records: [session("w4", "s9", "ws1", "t9")],
    });
    const notAllowed = (el: Element) => el.classList.contains("aria-disabled:cursor-not-allowed") || el.classList.contains("cursor-not-allowed");
    expect(screen.getAllByRole("button").filter((b) => !b.classList.contains("aria-disabled:cursor-not-allowed")).map((b) => b.textContent)).toEqual([]);
    expect(screen.getAllByLabelText("Drag to reorder").filter((h) => !notAllowed(h))).toEqual([]);
    expect(notAllowed(within(rows()[1]).getByRole("link", { name: "Try again" }))).toBe(false);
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
