import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { focusManager, onlineManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AddClaudeAccount } from "./AddAccount";
import appCss from "./index.css?raw";
import type { AnyRecord, MachineSample, SharedSettings } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { ACCOUNTS_SINCE } from "./generated/limits";
import type { AccountRecord } from "./generated/wire";
import { SettingsAccounts } from "./SettingsAccounts";
import { settingsToFind } from "./settingSpots";
import { session, settings } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, mockFetch, pageProps, renderApp, withFleet, type Routes } from "./test-utils";

vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  ANTIGRAVITY_OPEN: false,
  GROK_OPEN: false,
}));
vi.mock("@xterm/xterm", async () => (await import("./test-xterm")).xtermMock(1));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class { onContextLoss() {} dispose() {} } }));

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
const effortControl = () => screen.getByRole("combobox", { name: "Effort" }) as HTMLSelectElement;
const pickModel = (button: string, value: string) => {
  fireEvent.click(screen.getByRole("button", { name: button }));
  fireEvent.click(within(within(screen.getByTestId("model-picker-popover")).getByRole("group", { name: "Models" })).getByRole("button", { name: value }));
};
const order = (...emails: string[]) => ({ accounts: { providers: { claude: { order: emails.map((e) => `org/${e}`) } } } });
const listed = (name: string) => {
  const found = screen.queryByRole("list", { name });
  return found ? within(found).getAllByRole("listitem").map((r) => /[a-z]+@x\.dev/.exec(r.textContent ?? "")?.[0]) : [];
};

describe("SettingsAccounts on a phone", () => {
  it("fits a phone's width: the page's margins close, the defaults' pickers and the Claude note wrap under their words, and rows wrap rather than run off the side", async () => {
    await page([account("mac", "a@x.io")]);
    const classes = (el: Element) => el.className.split(" ");
    expect(classes(screen.getByTestId("settings-main"))).toEqual(expect.arrayContaining(["max-md:px-4", "max-md:py-5"]));
    const provider = screen.getByRole("button", { name: /^Provider/ });
    const row = provider.closest("div.border-b")!;
    expect(classes(row)).toEqual(expect.arrayContaining(["max-md:h-auto", "max-md:flex-wrap"]));
    expect(classes(provider.parentElement!)).toContain("max-md:w-auto");
    const note = screen.getByText(/Each account is its own Claude Code home/);
    expect(classes(note)).toEqual(expect.arrayContaining(["max-md:w-full", "max-md:text-left"]));
    const head = note.closest("div.border-b")!;
    expect(classes(head)).toEqual(expect.arrayContaining(["max-md:h-auto!", "max-md:flex-wrap"]));
    expect(classes(note.parentElement!)).toContain("max-md:flex-wrap");
    expect(classes(rows()[0])).toContain("max-md:flex-wrap");
  });

  it("lets a listed account's chips, status line and email wrap, and lets the page's column shrink to the phone", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s1", name: "fix" } }), account("w5", "a@x.dev", "signed_out"), account("mac", "a@x.dev")]);
    const classes = (el: Element) => el.className.split(" ");
    expect(classes(screen.getByTestId("settings-main").firstElementChild!)).toContain("min-w-0");
    const row = rows()[0];
    const chips = within(row).getAllByTestId("machine-chip")[0].parentElement!;
    expect(classes(chips)).toContain("max-md:flex-wrap");
    expect(classes(chips.parentElement!)).toContain("min-w-0");
    const email = within(row).getByTestId("account-email");
    expect(classes(email)).toEqual(expect.arrayContaining(["max-md:whitespace-normal", "max-md:break-all"]));
    expect(classes(email.parentElement!)).toContain("max-md:flex-wrap");
    for (const line of within(row).getAllByTestId("status-line")) {
      expect(classes(line)).toContain("max-md:flex-wrap");
      expect(classes(line.firstElementChild!)).toContain("max-md:whitespace-normal");
    }
    expect(classes(screen.getByText("The factory keeps its own model and effort."))).toContain("max-md:whitespace-normal");
    expect(classes(within(row).getByRole("button", { name: "Disable" }).parentElement!)).toEqual(expect.arrayContaining(["max-md:w-full", "max-md:pl-[52px]"]));
  });

  it("puts a disabled account's buttons under its email on a phone", async () => {
    await page([account("w4", "a@x.dev"), account("w4", "off@x.dev")], { shared: { accounts: { providers: { claude: { order: ["org/a@x.dev", "org/off@x.dev"], disabled: ["org/off@x.dev"] } } } } });
    const classes = (el: Element) => el.className.split(" ");
    const row = within(screen.getByRole("list", { name: "Disabled accounts" })).getByRole("listitem");
    expect(classes(row)).toContain("max-md:flex-wrap");
    expect(classes(within(row).getByRole("button", { name: "Enable" }).parentElement!)).toEqual(expect.arrayContaining(["max-md:w-full", "max-md:pl-[52px]"]));
  });
});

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

  it("leaves Try again off the at-limit line when the session it hit its limit in is not known", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } })]);
    const row = rows()[0];
    expect(within(row).getByText("Hit its usage limit on name-w4 during session fix. Starts on name-w4 stop until a model turn completes.")).toBeDefined();
    expect(within(row).queryByText("Try again")).toBeNull();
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

  it("shows the at-limit line and then the signed-out line with Sign in again when one sign-in is at limit and another is signed out", async () => {
    await page([account("w4", "a@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("w5", "a@x.dev", "signed_out")], { records: [session("w4", "s9", "ws1", "t9")] });
    const row = rows()[0];
    const atLimit = within(row).getByText("Hit its usage limit on name-w4 during session fix. Starts on name-w4 stop until a model turn completes.");
    const signedOut = within(row).getByText("Signed out on name-w5.");
    expect(atLimit.compareDocumentPosition(signedOut) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(within(row).getByRole("button", { name: "Sign in again" }));
    const modal = screen.getByTestId("add-account-modal");
    expect(within(modal).getByRole("radio", { name: "name-w5" }).getAttribute("aria-checked")).toBe("true");
    expect(within(modal).getByRole("button", { name: "Open sign-in terminal" }).hasAttribute("disabled")).toBe(false);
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

describe("SettingsAccounts wired actions", () => {
  const busy = async () =>
    page([account("w4", "a@x.dev"), account("w4", "b@x.dev", "at_limit", { at_limit: { session: "s9", name: "fix" } }), account("w5", "ci@x.dev", "signed_out"), account("w4", "old@x.dev")], {
      shared: { accounts: { providers: { claude: { disabled: ["org/old@x.dev"] } } } },
      records: [session("w4", "s9", "ws1", "t9")],
    });

  it("wires Add account, the sign-in links and every other button", async () => {
    await busy();
    const buttons = screen.getAllByRole("button");
    expect(buttons.filter((b) => b.getAttribute("aria-disabled") === "true").map((b) => b.textContent)).toEqual([]);
    expect(buttons.map((b) => b.textContent)).toEqual(expect.arrayContaining(["Add account", "Sign in again", "Sign in on another machine", "Disable", "Remove", "Enable", "Claude", "opus"]));
    expect(effortControl().getAttribute("aria-disabled")).toBeNull();
    expect(within(rows()[1]).getByRole("link", { name: "Try again" }).getAttribute("aria-disabled")).toBeNull();
  });

  it("shows a not-allowed cursor on no button, the drag handle or Try again", async () => {
    await busy();
    const notAllowed = (el: Element) => el.classList.contains("aria-disabled:cursor-not-allowed") || el.classList.contains("cursor-not-allowed");
    expect(screen.getAllByRole("button").filter(notAllowed)).toEqual([]);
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
    if (button.startsWith("Effort")) return void fireEvent.change(effortControl(), { target: { value } });
    if (button.startsWith("Model")) return pickModel(button, value);
    fireEvent.keyDown(screen.getByRole("button", { name: button }), { key: "Enter" });
    const menu = await screen.findByRole("menu");
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: value }));
  }

  describe("where the keyboard lands after an account moves or goes", () => {
    it("lands on the account's Enable once Disable moves it under Disabled", async () => {
      mockFetch(done());
      await page(three, { shared });
      const disable = within(rows()[1]).getByRole("button", { name: "Disable" });
      disable.focus();
      fireEvent.click(disable);
      const moved = within(screen.getByRole("list", { name: "Disabled accounts" })).getAllByRole("listitem").find((r) => r.textContent?.includes("b@x.dev"))!;
      await waitFor(() => expect(document.activeElement).toBe(within(moved).getByRole("button", { name: "Enable" })));
    });

    it("lands on the account's Disable again when Disable is refused", async () => {
      mockFetch(json(409, { error: "the coordinator is busy" }));
      await page(three, { shared });
      const disable = within(rows()[1]).getByRole("button", { name: "Disable" });
      disable.focus();
      fireEvent.click(disable);
      await screen.findByRole("alert");
      await waitFor(() => expect(document.activeElement).toBe(within(rows()[1]).getByRole("button", { name: "Disable" })));
    });

    it("lands on Add account once a removed account leaves the list", async () => {
      mockFetch(done());
      await page(three, { shared });
      fireEvent.click(within(rows()[1]).getByRole("button", { name: "Remove" }));
      fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
      await waitFor(() => expect(emails()).toEqual(["a@x.dev", "c@x.dev"]));
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add account" })));
    });

    it("leaves the keyboard where it is when it did not fall to the page", async () => {
      mockFetch(done());
      await page(three, { shared });
      fireEvent.click(within(rows()[1]).getByRole("button", { name: "Disable" }));
      const handle = within(rows()[0]).getByLabelText("Drag to reorder");
      handle.focus();
      await waitFor(() => expect(within(screen.getByRole("list", { name: "Disabled accounts" })).getAllByRole("listitem")).toHaveLength(2));
      expect(document.activeElement).toBe(handle);
    });
  });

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
    ["Disable", "Claude accounts", "/api/accounts/disable", ["a@x.dev", "c@x.dev"], ["old@x.dev", "b@x.dev"]],
    ["Remove", "Claude accounts", "/api/accounts/remove", ["a@x.dev", "c@x.dev"], ["old@x.dev"]],
    ["Enable", "Disabled accounts", "/api/accounts/enable", ["a@x.dev", "old@x.dev", "b@x.dev", "c@x.dev"], []],
    ["Remove", "Disabled accounts", "/api/accounts/remove", ["a@x.dev", "b@x.dev", "c@x.dev"], []],
  ])("sends %s from a row of %s to %s with its identity, and moves the row at once", async (action, listName, url, enabledAfter, disabledAfter) => {
    const calls = mockFetch(done());
    await page(three, { shared });
    const row = within(screen.getByRole("list", { name: listName })).getAllByRole("listitem")[listName === "Claude accounts" ? 1 : 0];
    fireEvent.click(within(row).getByRole("button", { name: action }));
    if (action === "Remove") fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(calls).toHaveLength(1));
    const identity = listName === "Claude accounts" ? "org/b@x.dev" : "org/old@x.dev";
    expect(calls[0]).toEqual({ url, method: "POST", body: { provider: "claude", identity } });
    await waitFor(() => expect(listed("Claude accounts")).toEqual(enabledAfter));
    expect(listed("Disabled accounts")).toEqual(disabledAfter);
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

  it("offers every known effort, and the known models with a custom default opened as Custom", async () => {
    mockFetch();
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "claude-sonnet-5-5[1m]", effort: "low" } } } });
    expect([...effortControl().options].map((o) => o.textContent)).toEqual(["low", "medium", "high", "xhigh", "max"]);
    expect(effortControl().value).toBe("low");
    fireEvent.click(screen.getByRole("button", { name: "Model claude-sonnet-5-5[1m]" }));
    const popover = within(await screen.findByTestId("model-picker-popover"));
    expect(within(popover.getByRole("group", { name: "Models" })).getAllByRole("button").map((b) => b.textContent)).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1"]);
    expect((popover.getByRole("textbox", { name: "Custom model" }) as HTMLInputElement).value).toBe("claude-sonnet-5-5[1m]");
  });

  it("shows a stored effort outside the list as its own option, marked", async () => {
    mockFetch();
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "opus", effort: "hihg" } } } });
    expect(effortControl().value).toBe("hihg");
    expect(within(effortControl()).getByRole("option", { name: "hihg (not a known effort)" })).toBeDefined();
  });

  describe("the effort a new session starts with, for a stored effort outside the list", () => {
    it("says under Effort that a new session starts at high", async () => {
      mockFetch();
      await page([], { shared: { accounts: { defaults: { provider: "claude", model: "opus", effort: "hihg" } } } });
      expect(screen.getByText("Not a known effort, so a new session starts at high.")).toBeDefined();
      expect(screen.queryByText("The effort a new session starts with.")).toBeNull();
    });

    it("keeps the plain line for a known effort", async () => {
      mockFetch();
      await page([], { shared: { accounts: { defaults: { provider: "claude", model: "opus", effort: "low" } } } });
      expect(screen.getByText("The effort a new session starts with.")).toBeDefined();
      expect(screen.queryByText("Not a known effort, so a new session starts at high.")).toBeNull();
    });
  });

  it("marks the picked model with a check, not only bold", async () => {
    mockFetch();
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "opus", effort: "low" } } } });
    fireEvent.click(screen.getByRole("button", { name: "Model opus" }));
    const popover = within(await screen.findByTestId("model-picker-popover"));
    const marked = within(popover.getByRole("group", { name: "Models" })).getAllByRole("button").filter((b) => b.querySelector("svg"));
    expect(marked.map((b) => b.textContent)).toEqual(["opus"]);
  });

  it("shows the defaults it sent until the settings move on", async () => {
    mockFetch(done());
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } } });
    await choose("Effort medium", "max");
    await waitFor(() => expect(effortControl().value).toBe("max"));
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
    expect(effortControl().value).toBe("medium");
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

describe("SettingsAccounts one edit at a time", () => {
  const done = () => new Response(null, { status: 200 });
  const three = [account("w4", "a@x.dev"), account("w4", "b@x.dev"), account("w4", "c@x.dev")];
  const later = () => {
    let answer: (response: Response) => void = () => {};
    const response = new Promise<Response>((resolve) => {
      answer = resolve;
    });
    return { response, answer };
  };

  it("sends nothing for a second edit while the first is unanswered, and shows the first one's refusal and the settings it was refused against", async () => {
    const first = later();
    const daemon = fakeDaemon({}, first.response, done());
    await page(three);
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Disable" }));
    await waitFor(() => expect(daemon.calls).toHaveLength(1));
    fireEvent.keyDown(within(rows()[1]).getByLabelText("Drag to reorder"), { key: "ArrowUp" });
    fireEvent.click(within(rows()[1]).getByRole("button", { name: "Disable" }));
    first.answer(json(409, { error: "the coordinator is busy" }));
    expect((await screen.findByRole("alert")).textContent).toBe("the coordinator is busy");
    expect(daemon.calls).toHaveLength(1);
    expect(listed("Claude accounts")).toEqual(["a@x.dev", "b@x.dev", "c@x.dev"]);
    fireEvent.click(within(rows()[1]).getByRole("button", { name: "Disable" }));
    await waitFor(() => expect(daemon.calls).toHaveLength(2));
    expect(daemon.calls[1]).toEqual({ url: "/api/accounts/disable", method: "POST", body: { provider: "claude", identity: "org/b@x.dev" } });
  });

  it("sends one set of defaults when a second is chosen before the first is answered", async () => {
    const first = later();
    const daemon = fakeDaemon({}, first.response);
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } } });
    pickModel("Model sonnet", "opus");
    await waitFor(() => expect(daemon.calls).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
    fireEvent.change(effortControl(), { target: { value: "max" } });
    expect(effortControl().value).toBe("medium");
    first.answer(done());
    await waitFor(() => expect(screen.getByRole("button", { name: "Model opus" })).toBeDefined());
    expect(daemon.calls).toHaveLength(1);
    expect(effortControl().value).toBe("medium");
  });

  it("sends a second edit once the first is accepted, and keeps the accepted one when the second is refused", async () => {
    const calls = mockFetch(done(), json(409, { error: "the coordinator is busy" }));
    await page(three);
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Disable" }));
    await waitFor(() => {
      expect(calls).toHaveLength(1);
      expect(within(rows()[1]).getByRole("button", { name: "Disable" }).getAttribute("aria-disabled")).toBeNull();
    });
    fireEvent.keyDown(within(rows()[1]).getByLabelText("Drag to reorder"), { key: "ArrowUp" });
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toEqual({ url: "/api/accounts/order", method: "POST", body: { provider: "claude", order: ["org/c@x.dev", "org/b@x.dev", "org/a@x.dev"] } });
    expect((await screen.findByRole("alert")).textContent).toBe("the coordinator is busy");
    expect(listed("Claude accounts")).toEqual(["b@x.dev", "c@x.dev"]);
    expect(listed("Disabled accounts")).toEqual(["a@x.dev"]);
  });

  it("marks every edit control aria-disabled and dims it while an edit is unanswered, keeps it focusable, and opens no dialog or menu from it", async () => {
    const first = later();
    const daemon = fakeDaemon({}, first.response);
    await page([...three, account("w4", "old@x.dev")], { shared: { accounts: { providers: { claude: { disabled: ["org/old@x.dev"] } } } } });
    const controls = () => [
      ...screen.getAllByRole("button", { name: /^(Disable|Enable|Remove)$/ }),
      ...screen.getAllByLabelText("Drag to reorder"),
      ...screen.getAllByRole("button", { name: /^(Provider|Model) / }),
      effortControl(),
    ];
    expect(controls()).toHaveLength(14);
    expect(controls().filter((c) => c.hasAttribute("aria-disabled"))).toEqual([]);
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Disable" }));
    await waitFor(() => expect(controls().filter((c) => c.getAttribute("aria-disabled") !== "true")).toEqual([]));
    expect(controls().filter((c) => c.hasAttribute("disabled"))).toEqual([]);
    expect(controls().filter((c) => c !== effortControl() && !c.classList.contains("aria-disabled:opacity-50"))).toEqual([]);
    expect(effortControl().parentElement!.classList.contains("opacity-50")).toBe(true);
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Remove" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    fireEvent.keyDown(screen.getByRole("button", { name: /^Provider / }), { key: "Enter" });
    fireEvent.click(screen.getByRole("button", { name: /^Model / }));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.queryByTestId("model-picker-popover")).toBeNull();
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Disable" }));
    fireEvent.click(screen.getAllByRole("button", { name: "Enable" })[0]);
    fireEvent.keyDown(within(rows()[1]).getByLabelText("Drag to reorder"), { key: "ArrowUp" });
    expect(daemon.calls).toHaveLength(1);
    first.answer(done());
    await waitFor(() => expect(controls().filter((c) => c.hasAttribute("aria-disabled"))).toEqual([]));
    expect(daemon.calls).toHaveLength(1);
  });

  it("keeps focus on the grip a keyboard user moved a row with, so the next arrow moves it again", async () => {
    const first = later();
    const daemon = fakeDaemon({}, first.response, done());
    await page(three);
    const grip = within(rows()[2]).getByLabelText("Drag to reorder");
    grip.focus();
    fireEvent.keyDown(grip, { key: "ArrowUp" });
    await waitFor(() => expect(grip.getAttribute("aria-disabled")).toBe("true"));
    expect(grip.hasAttribute("disabled")).toBe(false);
    expect(document.activeElement).toBe(grip);
    first.answer(done());
    await waitFor(() => expect(grip.getAttribute("aria-disabled")).toBeNull());
    expect(document.activeElement).toBe(grip);
    fireEvent.keyDown(grip, { key: "ArrowUp" });
    await waitFor(() => expect(daemon.calls).toHaveLength(2));
    expect(daemon.calls[1]).toEqual({ url: "/api/accounts/order", method: "POST", body: { provider: "claude", order: ["org/c@x.dev", "org/a@x.dev", "org/b@x.dev"] } });
  });

  function blurOnMove() {
    const blurred: Element[] = [];
    const moved = (node: Node) => {
      const active = document.activeElement;
      if (!(node.isConnected && active instanceof HTMLElement && node.contains(active))) return undefined;
      blurred.push(active);
      return active;
    };
    const insertBefore = Node.prototype.insertBefore;
    const appendChild = Node.prototype.appendChild;
    vi.spyOn(Node.prototype, "insertBefore").mockImplementation(function <T extends Node>(this: Node, node: T, child: Node | null): T {
      const active = moved(node);
      insertBefore.call(this, node, child);
      active?.blur();
      return node;
    });
    vi.spyOn(Node.prototype, "appendChild").mockImplementation(function <T extends Node>(this: Node, node: T): T {
      const active = moved(node);
      appendChild.call(this, node);
      active?.blur();
      return node;
    });
    return blurred;
  }

  describe("in a browser that drops focus from a moved element", () => {
    afterEach(() => {
      vi.restoreAllMocks();
    });

    it("drops focus when the focused grip's row is moved", async () => {
      await page(three);
      const blurred = blurOnMove();
      const grip = within(rows()[0]).getByLabelText("Drag to reorder");
      grip.focus();
      const list = screen.getByRole("list", { name: "Claude accounts" });
      list.insertBefore(rows()[0], rows()[2]);
      expect(document.activeElement).not.toBe(grip);
      grip.focus();
      list.appendChild(rows()[1]);
      expect(document.activeElement).not.toBe(grip);
      expect(blurred).toEqual([grip, grip]);
    });

    it("keeps focus on the grip of a row moved down with the keyboard, through its answer and a second step", async () => {
      const blurred = blurOnMove();
      const daemon = fakeDaemon({}, done(), done());
      await page(three);
      const grip = within(rows()[0]).getByLabelText("Drag to reorder");
      grip.focus();
      fireEvent.keyDown(grip, { key: "ArrowDown" });
      await waitFor(() => expect(listed("Claude accounts")).toEqual(["b@x.dev", "a@x.dev", "c@x.dev"]));
      expect(blurred).toEqual([grip]);
      expect(document.activeElement).toBe(grip);
      await waitFor(() => expect(grip.getAttribute("aria-disabled")).toBeNull());
      expect(document.activeElement).toBe(grip);
      fireEvent.keyDown(grip, { key: "ArrowDown" });
      await waitFor(() => expect(listed("Claude accounts")).toEqual(["b@x.dev", "c@x.dev", "a@x.dev"]));
      expect(blurred).toEqual([grip, grip]);
      expect(document.activeElement).toBe(grip);
      expect(daemon.calls.map((c) => c.body)).toEqual([
        { provider: "claude", order: ["org/b@x.dev", "org/a@x.dev", "org/c@x.dev"] },
        { provider: "claude", order: ["org/b@x.dev", "org/c@x.dev", "org/a@x.dev"] },
      ]);
    });

    it("puts focus back on the grip when a refused step moves its row back", async () => {
      const blurred = blurOnMove();
      mockFetch(json(409, { error: "the coordinator is busy" }));
      await page(three);
      const grip = within(rows()[1]).getByLabelText("Drag to reorder");
      grip.focus();
      fireEvent.keyDown(grip, { key: "ArrowUp" });
      expect((await screen.findByRole("alert")).textContent).toBe("the coordinator is busy");
      expect(listed("Claude accounts")).toEqual(["a@x.dev", "b@x.dev", "c@x.dev"]);
      expect(blurred).toEqual([grip]);
      expect(document.activeElement).toBe(grip);
    });
  });


  it("lets Tab and Shift+Tab leave the effort select while an edit is unanswered, and opens no list from it", async () => {
    const first = later();
    fakeDaemon({}, first.response);
    await page([]);
    pickModel("Model opus", "sonnet");
    const effort = effortControl();
    await waitFor(() => expect(effort.getAttribute("aria-disabled")).toBe("true"));
    for (const key of ["Tab", "Escape"]) expect(fireEvent.keyDown(effort, { key })).toBe(true);
    expect(fireEvent.keyDown(effort, { key: "Tab", shiftKey: true })).toBe(true);
    for (const key of ["Enter", " ", "ArrowDown", "ArrowUp"]) expect(fireEvent.keyDown(effort, { key })).toBe(false);
    first.answer(done());
    await waitFor(() => expect(effort.getAttribute("aria-disabled")).toBeNull());
  });
});

describe("SettingsAccounts settings moving on", () => {
  async function live(accounts: AccountRecord[], shared: Partial<SharedSettings>) {
    let push: (next: Partial<SharedSettings>) => void = () => {};
    function Live() {
      const [extra, setExtra] = useState(shared);
      push = setExtra;
      const state = { ...emptyState, synced: true, accounts, records: [], settings: settings(extra) };
      return <SettingsAccounts {...pageProps({ state, machines: fleetOf })} />;
    }
    await renderApp(<Live />, "/settings/accounts");
    return (next: Partial<SharedSettings>) => act(() => push(next));
  }

  it("drops the defaults it sent and shows the pushed ones when the settings move on", async () => {
    mockFetch(new Response(null, { status: 200 }));
    const push = await live([], { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } });
    fireEvent.change(effortControl(), { target: { value: "max" } });
    await waitFor(() => expect(effortControl().value).toBe("max"));
    push({ seq: 2, accounts: { defaults: { provider: "claude", model: "sonnet", effort: "high" } } });
    await waitFor(() => expect(effortControl().value).toBe("high"));
  });

  it("drops the order it sent and shows the pushed one when the settings move on", async () => {
    mockFetch(new Response(null, { status: 200 }));
    const push = await live([account("w4", "a@x.dev"), account("w4", "b@x.dev"), account("w4", "c@x.dev")], order("a@x.dev", "b@x.dev", "c@x.dev"));
    fireEvent.keyDown(within(rows()[1]).getByLabelText("Drag to reorder"), { key: "ArrowUp" });
    await waitFor(() => expect(listed("Claude accounts")).toEqual(["b@x.dev", "a@x.dev", "c@x.dev"]));
    push({ seq: 2, ...order("c@x.dev", "a@x.dev", "b@x.dev") });
    await waitFor(() => expect(listed("Claude accounts")).toEqual(["c@x.dev", "a@x.dev", "b@x.dev"]));
  });
});

describe("SettingsAccounts Remove", () => {
  const shared = { accounts: { providers: { claude: { order: ["org/a@x.dev", "org/old@x.dev"], disabled: ["org/old@x.dev"] } } } };
  const two = [account("w4", "a@x.dev"), account("w4", "old@x.dev")];

  it("asks before it sends, naming the identity and what Remove keeps, and Cancel sends nothing", async () => {
    const calls = mockFetch();
    await page(two, { shared });
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Remove" }));
    const dialog = await screen.findByRole("alertdialog", { name: "Remove a@x.dev?" });
    expect(within(dialog).getByText(/^Foundry stops using it/).textContent).toBe("Foundry stops using it on every machine. Its directories stay, with their sign-in and transcripts, and running sessions are untouched.");
    expect(calls).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(calls).toEqual([]);
    expect(listed("Claude accounts")).toEqual(["a@x.dev"]);
  });

  it("dims the page behind the confirm with the theme's scrim, not a fixed black", async () => {
    await page(two, { shared });
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Remove" }));
    await screen.findByRole("alertdialog");
    const overlay = document.querySelector("[data-state=open].fixed.inset-0")!;
    expect(overlay.className.split(" ")).toContain("bg-(--set-scrim)");
    expect(overlay.className).not.toContain("bg-black");
  });

  it("shows a refused Remove's error with nothing to send again", async () => {
    mockFetch(json(503, { error: "the coordinator did not answer" }));
    await page(two, { shared });
    fireEvent.click(within(screen.getByRole("list", { name: "Disabled accounts" })).getByRole("button", { name: "Remove" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("the coordinator did not answer");
    expect(within(alert).queryByRole("button")).toBeNull();
    expect(listed("Disabled accounts")).toEqual(["old@x.dev"]);
  });

  it("offers no resend on a refusal of anything but Remove", async () => {
    mockFetch(json(400, { error: "org/a@x.dev is removed" }));
    await page(two, { shared });
    fireEvent.click(within(rows()[0]).getByRole("button", { name: "Disable" }));
    const alert = await screen.findByRole("alert");
    expect(within(alert).queryByRole("button")).toBeNull();
  });
});

describe("SettingsAccounts landing from the jump palette", () => {
  const scrollIntoView = Element.prototype.scrollIntoView;
  const animate = Element.prototype.animate;
  afterEach(() => {
    Element.prototype.scrollIntoView = scrollIntoView;
    Element.prototype.animate = animate;
  });

  const open = (href: string) => {
    const state = { ...emptyState, synced: true, accounts: [], records: [], settings: settings() };
    return renderApp(<SettingsAccounts {...pageProps({ state, machines: fleetOf })} />, href);
  };

  it("lands on the default model and the default effort the jump palette finds", async () => {
    const found = settingsToFind({ machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" }).filter((s) => s.where === "AI accounts");
    expect(found.map((s) => s.href)).toEqual(["/settings/accounts#model", "/settings/accounts#effort"]);
    const first = await open(found[0].href);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Model opus" })));
    first.unmount();
    await open(found[1].href);
    await waitFor(() => expect(document.activeElement).toBe(effortControl()));
  });

  it("scrolls the effort row into view and lights it once", async () => {
    const scrolled = vi.fn();
    const lit = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    Element.prototype.animate = lit;
    await open("/settings/accounts#effort");
    await waitFor(() => expect(document.activeElement).toBe(effortControl()));
    const target = effortControl().closest("[data-land]");
    expect(target?.getAttribute("data-land")).toBe("effort");
    expect(scrolled.mock.contexts).toEqual([target]);
    expect(lit.mock.contexts).toEqual([target]);
  });
});

describe("SettingsAccounts defaults and notes", () => {
  it("shows the shared defaults for new sessions, with the factory note under them", async () => {
    await page([], { shared: { accounts: { defaults: { provider: "claude", model: "sonnet", effort: "medium" } } } });
    expect(screen.getByRole("heading", { name: "AI accounts" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Provider Claude" }).textContent).toBe("Claude");
    expect(screen.getByRole("button", { name: "Model sonnet" }).textContent).toBe("sonnet");
    expect(effortControl().value).toBe("medium");
    expect(screen.getByText("The factory keeps its own model and effort.")).toBeDefined();
  });

  it("shows Claude, opus and high when the settings hold no defaults", async () => {
    await page([]);
    expect(screen.getByRole("button", { name: "Provider Claude" }).textContent).toBe("Claude");
    expect(screen.getByRole("button", { name: "Model opus" }).textContent).toBe("opus");
    expect(effortControl().value).toBe("high");
  });

  it("puts the separate home note beside Add account, and shows a section for each provider", async () => {
    await page([account("w4", "a@x.dev")]);
    expect(screen.getByRole("button", { name: "Add account" })).toBeDefined();
    expect(screen.getByText("Each account is its own Claude Code home. Your CLAUDE.md, MCP servers and commands in ~/.claude do not follow into it.")).toBeDefined();
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Manual sessions and schedules start with", "Claude", "Codex"]);
  });
});

describe("SettingsAccounts add account", () => {
  beforeEach(() => {
    FakeSocket.install();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
      },
    );
  });

  afterEach(endTest);

  const started = { sign_in: "s1", terminal: "t1" };
  const signedIn = { state: "signed_in", email: "new@x.dev", plan: { subscription: "max" } };

  function daemon(outcome: () => Response | Promise<Response> = () => json(200, signedIn), start: () => Response | Promise<Response> = () => json(200, started)) {
    const routes: Routes = {
      "POST /api/machines/:id/accounts/sign-in": () => start(),
      "POST /api/machines/:id/accounts/sign-in/:id": () => outcome(),
      "POST /api/machines/:id/accounts/sign-in/:id/cancel": () => json(200, {}),
    };
    return fakeDaemon(routes);
  }

  async function shown(accounts: AccountRecord[] = [account("w4", "a@x.dev")], here = "w4") {
    const state = { ...emptyState, synced: true, accounts, records: [], settings: settings() };
    return renderApp(withFleet(<SettingsAccounts {...pageProps({ state, machines: fleetOf, here })} />), "/settings/accounts");
  }

  const modal = () => screen.getByTestId(/^add-(claude-)?account-modal$/);
  const radio = (name: string) => within(modal()).getByRole("radio", { name });
  const machineRadios = () => within(within(modal()).getByRole("radiogroup", { name: "Machine" })).getAllByRole("radio");
  const openTerminal = () => within(modal()).getByRole("button", { name: "Open sign-in terminal" });

  async function signIn(on = "name-w5") {
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    fireEvent.click(radio(on));
    fireEvent.click(openTerminal());
    await waitFor(() => expect(FakeSocket.all.some((s) => s.url.includes("/api/terminals/t1"))).toBe(true));
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.end(1000, "exited"));
    return socket;
  }

  it("asks for a machine, listing the fleet with offline machines disabled, and offers Cancel and Open sign-in terminal", async () => {
    daemon();
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    expect(within(modal()).getByRole("heading", { name: "Add account" })).toBeDefined();
    expect(modal().textContent).toContain("Pick the machine to sign in on. A terminal opens there running claude auth login. Finish the sign-in in your browser, in Anthropic's own flow. Foundry never sees your token.");
    expect(machineRadios().map((r) => r.textContent)).toEqual(["name-w4online", "name-w5online", "name-maconline", "name-vpsOffline"]);
    expect(radio("name-vps").hasAttribute("disabled")).toBe(true);
    expect(radio("name-w5").hasAttribute("disabled")).toBe(false);
    expect(within(modal()).getByRole("button", { name: "Cancel" })).toBeDefined();
    expect(openTerminal()).toBeDefined();
  });

  it("is one Tab stop, and the arrow keys pick the next machine that can be chosen, round at the ends", async () => {
    daemon();
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    expect(machineRadios().map((r) => r.tabIndex)).toEqual([0, -1, -1, -1]);
    radio("name-w4").focus();
    fireEvent.keyDown(radio("name-w4"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(radio("name-w5"));
    expect(radio("name-w5").getAttribute("aria-checked")).toBe("true");
    expect(machineRadios().map((r) => r.tabIndex)).toEqual([-1, 0, -1, -1]);
    fireEvent.keyDown(radio("name-w5"), { key: "ArrowDown" });
    fireEvent.keyDown(radio("name-mac"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(radio("name-w4"));
    expect(radio("name-w4").getAttribute("aria-checked")).toBe("true");
    fireEvent.keyDown(radio("name-w4"), { key: "ArrowUp" });
    expect(radio("name-mac").getAttribute("aria-checked")).toBe("true");
  });

  it("marks the chosen machine, and Cancel closes without starting anything", async () => {
    const fake = daemon();
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    fireEvent.click(radio("name-w5"));
    expect(radio("name-w5").getAttribute("aria-checked")).toBe("true");
    expect(radio("name-w4").getAttribute("aria-checked")).toBe("false");
    fireEvent.click(within(modal()).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByTestId("add-account-modal")).toBeNull());
    expect(fake.reads.filter((c) => c.url.includes("sign-in"))).toEqual([]);
  });

  it("starts a Claude sign-in on the chosen machine and opens its terminal through that machine", async () => {
    const fake = daemon();
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    fireEvent.click(radio("name-w5"));
    fireEvent.click(openTerminal());
    await waitFor(() => expect(FakeSocket.all.length).toBeGreaterThan(0));
    expect(fake.reads.find((c) => c.url === "/api/machines/w5/accounts/sign-in")).toMatchObject({ method: "POST", body: { provider: "claude" } });
    const url = new URL(FakeSocket.last().url);
    expect(url.pathname).toBe("/api/terminals/t1");
    expect(url.searchParams.get("machine")).toBe("w5");
  });

  it("shows the start's refusal and stays on the machine list", async () => {
    daemon(undefined, () => json(500, { error: "the sign-in could not start; see the daemon log" }));
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    fireEvent.click(radio("name-w5"));
    fireEvent.click(openTerminal());
    expect((await within(modal()).findByRole("alert")).textContent).toBe("the sign-in could not start; see the daemon log");
    expect(FakeSocket.all).toEqual([]);
  });

  it("asks for the outcome when the terminal ends, and says who signed in, on which plan and machine, with Done", async () => {
    const fake = daemon();
    await shown();
    await signIn();
    const result = await screen.findByTestId("signed-in-modal");
    expect(fake.reads.find((c) => c.url === "/api/machines/w5/accounts/sign-in/s1")).toMatchObject({ method: "POST" });
    expect(result.textContent).toContain("Signed in as new@x.dev (Max) on name-w5.");
    fireEvent.click(within(result).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByTestId("signed-in-modal")).toBeNull());
  });

  it("asks again while the outcome is pending", async () => {
    let asked = 0;
    daemon(() => (++asked < 2 ? json(200, { state: "pending" }) : json(200, signedIn)));
    await shown();
    await signIn();
    expect((await screen.findByTestId("signed-in-modal", {}, { timeout: 4000 })).textContent).toContain("Signed in as new@x.dev (Max) on name-w5.");
    expect(asked).toBe(2);
  });

  it("says a duplicate sign-in was discarded", async () => {
    daemon(() => json(200, { state: "duplicate", email: "a@x.dev" }));
    await shown();
    await signIn();
    const result = await screen.findByTestId("already-signed-in-modal");
    expect(result.textContent).toContain("a@x.dev is already signed in on name-w5. The new sign-in was discarded.");
    expect(within(result).getByRole("button", { name: "Done" })).toBeDefined();
  });

  it("shows a failed sign-in's reason", async () => {
    daemon(() => json(200, { state: "failed", reason: "claude auth status said not logged in" }));
    await shown();
    await signIn();
    const result = await screen.findByTestId("sign-in-failed-modal");
    expect(result.textContent).toContain("claude auth status said not logged in");
    expect(within(result).getByRole("button", { name: "Done" })).toBeDefined();
  });

  it("opens with the signed-out machine chosen from Sign in again", async () => {
    daemon();
    await shown([account("w4", "a@x.dev"), account("w5", "ci@x.dev", "signed_out")]);
    fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    expect(radio("name-w5").getAttribute("aria-checked")).toBe("true");
    expect(openTerminal().hasAttribute("disabled")).toBe(false);
  });

  it("names the account in the title when Sign in again opens it, and keeps it through the sign-in", async () => {
    daemon();
    await shown([account("w4", "a@x.dev"), account("w5", "ci@x.dev", "signed_out")]);
    fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
    expect(within(modal()).getByRole("heading").textContent).toBe("Sign in as ci@x.dev");
    fireEvent.click(openTerminal());
    expect((await screen.findByTestId("sign-in-terminal-modal", {}, { timeout: 4000 })).querySelector("h2")?.textContent).toBe("Sign in as ci@x.dev");
  });

  it("says a machine that already holds the identity is signed in there, not just online", async () => {
    daemon();
    await shown([account("w4", "a@x.dev"), account("mac", "a@x.dev")]);
    fireEvent.click(screen.getByRole("button", { name: "Sign in on another machine" }));
    expect(within(modal()).getAllByRole("radio").map((r) => r.textContent)).toEqual(["name-w4signed in", "name-w5online", "name-macsigned in", "name-vpsOffline"]);
    expect(within(modal()).getByRole("heading").textContent).toBe("Sign in as a@x.dev");
  });

  it("opens with the machines that already hold the identity disabled from Sign in on another machine", async () => {
    daemon();
    await shown([account("w4", "a@x.dev"), account("mac", "a@x.dev")]);
    fireEvent.click(screen.getByRole("button", { name: "Sign in on another machine" }));
    expect(radio("name-w4").hasAttribute("disabled")).toBe(true);
    expect(radio("name-mac").hasAttribute("disabled")).toBe(true);
    expect(radio("name-w5").hasAttribute("disabled")).toBe(false);
    expect(radio("name-vps").hasAttribute("disabled")).toBe(true);
    expect(within(modal()).getAllByRole("radio").filter((r) => r.getAttribute("aria-checked") === "true")).toEqual([]);
  });

  it("chooses the fleet's only online machine, and says why Open sign-in terminal waits while none is chosen", async () => {
    daemon();
    const client = new QueryClient();
    const { unmount } = render(withFleet(<QueryClientProvider client={client}><AddClaudeAccount open={{}} onClose={() => {}} machines={[machine("w4"), machine("vps", "offline")]} here="w4" /></QueryClientProvider>));
    expect(radio("name-w4").getAttribute("aria-checked")).toBe("true");
    expect(openTerminal().hasAttribute("disabled")).toBe(false);
    unmount();
    render(withFleet(<QueryClientProvider client={client}><AddClaudeAccount open={{}} onClose={() => {}} machines={fleetOf} here="w4" /></QueryClientProvider>));
    expect(machineRadios().filter((r) => r.getAttribute("aria-checked") === "true")).toEqual([]);
    expect(openTerminal().getAttribute("title")).toBe("Pick a machine to sign in on");
  });

  it.each(["Cancel", "Escape"])("gives focus back to Add account on %s", async (how) => {
    daemon();
    await shown();
    const add = screen.getByRole("button", { name: "Add account" });
    add.focus();
    fireEvent.click(add);
    if (how === "Cancel") fireEvent.click(within(modal()).getByRole("button", { name: "Cancel" }));
    else fireEvent.keyDown(document.activeElement ?? modal(), { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("add-account-modal")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(add));
  });

  it("opens with focus on the provider choice, Claude and a sign-in chosen", async () => {
    daemon();
    await shown();
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    await waitFor(() => expect(document.activeElement).toBe(radio("Claude")));
    expect(radio("Claude").getAttribute("aria-checked")).toBe("true");
    expect(radio("Sign-in").getAttribute("aria-checked")).toBe("true");
  });

  it("opens with focus on the machine it was opened with", async () => {
    daemon();
    const client = new QueryClient();
    render(withFleet(<QueryClientProvider client={client}><AddClaudeAccount open={{ selected: "w5" }} onClose={() => {}} machines={fleetOf} here="w4" /></QueryClientProvider>));
    await waitFor(() => expect(document.activeElement).toBe(radio("name-w5")));
  });

  it("opens with focus on Close when no machine can be chosen", async () => {
    daemon();
    const client = new QueryClient();
    render(withFleet(<QueryClientProvider client={client}><AddClaudeAccount open={{ held: ["w4", "w5", "mac"] }} onClose={() => {}} machines={fleetOf} here="w4" /></QueryClientProvider>));
    await waitFor(() => expect(document.activeElement).toBe(within(modal()).getByRole("button", { name: "Close" })));
  });

  it("can be opened by itself with a machine chosen", async () => {
    daemon();
    const client = new QueryClient();
    render(withFleet(<QueryClientProvider client={client}><AddClaudeAccount open={{ selected: "w5" }} onClose={() => {}} machines={fleetOf} here="w4" /></QueryClientProvider>));
    expect(radio("name-w5").getAttribute("aria-checked")).toBe("true");
  });

  describe.each(["Claude", "Codex"])("closing a %s sign-in", (provider) => {
    const pending = () => json(200, { state: "pending" });
    const cancels = (fake: { reads: { url: string; method: string }[] }) => fake.reads.filter((c) => c.url.endsWith("/cancel")).map(({ url, method }) => ({ url, method }));
    const one = [{ url: "/api/machines/w5/accounts/sign-in/s1/cancel", method: "POST" }];
    const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    const terminal = () => screen.findByTestId("sign-in-terminal-modal");

    function start() {
      fireEvent.click(screen.getByRole("button", { name: "Add account" }));
      fireEvent.click(radio(provider));
      fireEvent.click(radio("name-w5"));
      if (provider === "Codex") fireEvent.change(within(modal()).getByLabelText("Label"), { target: { value: "Work" } });
      fireEvent.click(openTerminal());
    }

    function heldBack(outcome = pending) {
      let answer: (response: Response) => void = () => {};
      const fake = daemon(outcome, () => new Promise<Response>((done) => (answer = done)));
      return { fake, answer: () => act(async () => answer(json(200, started))) };
    }

    const startAsked = (fake: { reads: { url: string }[] }) => waitFor(() => expect(fake.reads.some((c) => c.url.endsWith("/w5/accounts/sign-in"))).toBe(true));

    it("cancels it once while it is pending", async () => {
      const fake = daemon(pending);
      await shown();
      start();
      fireEvent.click(within(await terminal()).getByRole("button", { name: "Close" }));
      await waitFor(() => expect(cancels(fake)).toEqual(one));
      await settle();
      expect(cancels(fake)).toEqual(one);
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    it.each([
      ["signed-in-modal", signedIn],
      ["sign-in-failed-modal", { state: "failed", reason: "not logged in" }],
    ])("cancels nothing once it shows %s", async (result, outcome) => {
      const fake = daemon(() => json(200, outcome));
      await shown();
      start();
      fireEvent.click(within(await screen.findByTestId(result)).getByRole("button", { name: "Done" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      await settle();
      expect(cancels(fake)).toEqual([]);
    });

    it("cancels nothing when the page goes after the terminal ended, while the machine checks the sign-in", async () => {
      const fake = daemon(pending);
      const view = await shown();
      start();
      const shownTerminal = await terminal();
      const socket = FakeSocket.last();
      act(() => socket.open());
      act(() => socket.end(1000, "exited"));
      expect(shownTerminal.textContent).toContain("Checking the sign-in on name-w5.");
      view.unmount();
      await settle();
      expect(cancels(fake)).toEqual([]);
    });

    it("cancels it once when the page goes while its terminal runs", async () => {
      const fake = daemon(pending);
      const view = await shown();
      start();
      await terminal();
      view.unmount();
      await waitFor(() => expect(cancels(fake)).toEqual(one));
      await settle();
      expect(cancels(fake)).toEqual(one);
    });

    it("cancels a start answered after the dialog closed, and opens on the form again", async () => {
      const { fake, answer } = heldBack();
      await shown();
      start();
      await startAsked(fake);
      fireEvent.click(within(modal()).getByRole("button", { name: "Cancel" }));
      expect(cancels(fake)).toEqual([]);
      await answer();
      await waitFor(() => expect(cancels(fake)).toEqual(one));
      fireEvent.click(screen.getByRole("button", { name: "Add account" }));
      expect(openTerminal()).toBeDefined();
      expect(screen.queryByTestId("sign-in-terminal-modal")).toBeNull();
      await settle();
      expect(cancels(fake)).toEqual(one);
    });

    it("cancels a start answered after the page went", async () => {
      const { fake, answer } = heldBack();
      const view = await shown();
      start();
      await startAsked(fake);
      view.unmount();
      await answer();
      await waitFor(() => expect(cancels(fake)).toEqual(one));
    });

    it("cancels a start answered after the form changed to another provider, and keeps that form", async () => {
      const { fake, answer } = heldBack();
      await shown();
      start();
      await startAsked(fake);
      fireEvent.click(radio(provider === "Claude" ? "Codex" : "Claude"));
      await answer();
      await waitFor(() => expect(cancels(fake)).toEqual(one));
      expect(openTerminal()).toBeDefined();
      expect(screen.queryByTestId("sign-in-terminal-modal")).toBeNull();
    });
  });

  describe("review round 1", () => {
    async function startOn(on = "name-w5") {
      fireEvent.click(screen.getByRole("button", { name: "Add account" }));
      fireEvent.click(radio(on));
      fireEvent.click(openTerminal());
      await screen.findByTestId("sign-in-terminal-modal");
    }

    it("asks for the outcome while the terminal is shown, so a sign-in whose terminal never attaches still shows its result", async () => {
      daemon();
      await shown();
      await startOn();
      expect((await screen.findByTestId("signed-in-modal", {}, { timeout: 4000 })).textContent).toContain("Signed in as new@x.dev (Max) on name-w5.");
    });

    it("keeps the sign-in terminal open on Escape and on a click outside it", async () => {
      daemon(() => json(200, { state: "pending" }));
      await shown();
      await startOn();
      const terminal = screen.getByTestId("sign-in-terminal-modal");
      fireEvent.keyDown(document.activeElement ?? terminal, { key: "Escape" });
      fireEvent.pointerDown(document.body);
      fireEvent.click(document.body);
      await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
      expect(screen.getByTestId("sign-in-terminal-modal")).toBe(terminal);
    });

    it("chooses no machine, and starts nothing, when Sign in again names an offline machine", async () => {
      const fake = daemon();
      await shown([account("w4", "a@x.dev"), account("vps", "ci@x.dev", "signed_out")]);
      fireEvent.click(screen.getByRole("button", { name: "Sign in again" }));
      expect(within(modal()).getAllByRole("radio").filter((r) => r.getAttribute("aria-checked") === "true")).toEqual([]);
      expect(openTerminal().hasAttribute("disabled")).toBe(true);
      fireEvent.click(openTerminal());
      await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
      expect(fake.reads.filter((c) => c.url.includes("sign-in"))).toEqual([]);
    });

    it("chooses no machine when opened with a machine that already holds the identity", async () => {
      daemon();
      const client = new QueryClient();
      render(withFleet(<QueryClientProvider client={client}><AddClaudeAccount open={{ selected: "w5", held: ["w5"] }} onClose={() => {}} machines={fleetOf} here="w4" /></QueryClientProvider>));
      expect(radio("name-w5").getAttribute("aria-checked")).toBe("false");
      expect(openTerminal().hasAttribute("disabled")).toBe(true);
    });

    it("asks again after one failed request for the outcome instead of showing a failure", async () => {
      let asked = 0;
      daemon(() => (++asked === 1 ? json(502, { error: "the peer is reconnecting" }) : json(200, signedIn)));
      await shown();
      await signIn();
      expect((await screen.findByTestId("signed-in-modal", {}, { timeout: 4000 })).textContent).toContain("Signed in as new@x.dev (Max) on name-w5.");
      expect(screen.queryByTestId("sign-in-failed-modal")).toBeNull();
    });

    it("shows the refusal when the outcome request keeps failing", async () => {
      daemon(() => json(500, { error: "unknown sign-in" }));
      await shown();
      await signIn();
      const result = await screen.findByTestId("sign-in-failed-modal", {}, { timeout: 8000 });
      expect(result.textContent).toContain("unknown sign-in");
      expect(within(result).getByRole("button", { name: "Done" })).toBeDefined();
    }, 12000);

    it("keeps a shown outcome when the window regains focus or the network comes back", async () => {
      let asked = 0;
      daemon(() => (++asked === 1 ? json(200, signedIn) : json(404, { error: "no sign-in s1 was started on this machine" })));
      await shown();
      await signIn();
      const result = await screen.findByTestId("signed-in-modal");
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        act(() => {
          focusManager.setFocused(false);
          focusManager.setFocused(true);
          onlineManager.setOnline(false);
          onlineManager.setOnline(true);
        });
        await act(() => vi.advanceTimersByTimeAsync(1500));
        expect(screen.getByTestId("signed-in-modal")).toBe(result);
        expect(screen.queryByTestId("sign-in-failed-modal")).toBeNull();
      } finally {
        focusManager.setFocused(undefined);
        vi.useRealTimers();
      }
    });
  });

  describe("review round 3", () => {
    const asks = (fake: { reads: { url: string }[] }) => fake.reads.filter((c) => c.url === "/api/machines/w5/accounts/sign-in/s1").length;
    const settle = (ms: number) => act(() => new Promise((resolve) => setTimeout(resolve, ms)));

    it("keeps checking when the terminal ends after polls that failed while it was open", async () => {
      let answer = () => json(200, { state: "pending" });
      const fake = daemon(() => answer());
      await shown();
      fireEvent.click(screen.getByRole("button", { name: "Add account" }));
      fireEvent.click(radio("name-w5"));
      fireEvent.click(openTerminal());
      await waitFor(() => expect(asks(fake)).toBe(1));
      answer = () => json(503, { error: "the peer is down" });
      await waitFor(() => expect(asks(fake)).toBeGreaterThanOrEqual(4), { timeout: 6000 });
      await settle(50);
      const terminal = screen.getByTestId("sign-in-terminal-modal");
      const socket = FakeSocket.last();
      act(() => socket.open());
      answer = () => json(200, { state: "pending" });
      act(() => socket.end(1011, "lost"));
      expect(screen.queryByTestId("sign-in-failed-modal")).toBeNull();
      expect(screen.getByTestId("sign-in-terminal-modal")).toBe(terminal);
      expect(terminal.textContent).toContain("Checking the sign-in on name-w5.");
      await settle(300);
      expect(screen.queryByTestId("sign-in-failed-modal")).toBeNull();
      answer = () => json(200, signedIn);
      expect(await screen.findByTestId("signed-in-modal", {}, { timeout: 3000 })).toBeTruthy();
    }, 15000);

    it("keeps checking through a link outage after the terminal ends", async () => {
      let answer = () => json(200, { state: "pending" });
      const fake = daemon(() => answer());
      await shown();
      answer = () => json(504, { error: "the peer did not answer" });
      await signIn();
      const before = asks(fake);
      await settle(6000);
      expect(asks(fake)).toBeGreaterThan(before + 3);
      expect(screen.queryByTestId("sign-in-failed-modal")).toBeNull();
      expect(screen.getByTestId("sign-in-terminal-modal").textContent).toContain("Checking the sign-in on name-w5.");
      answer = () => json(200, signedIn);
      expect(await screen.findByTestId("signed-in-modal", {}, { timeout: 3000 })).toBeTruthy();
    }, 20000);

    it("keeps checking when the browser cannot reach the daemon after the terminal ends", async () => {
      let answer: () => Response | Promise<Response> = () => json(200, { state: "pending" });
      const fake = daemon(() => answer());
      await shown();
      answer = () => Promise.reject(new TypeError("Failed to fetch"));
      await signIn();
      const before = asks(fake);
      await settle(6000);
      expect(asks(fake)).toBeGreaterThan(before + 3);
      expect(screen.queryByTestId("sign-in-failed-modal")).toBeNull();
      expect(screen.getByTestId("sign-in-terminal-modal").textContent).toContain("Checking the sign-in on name-w5.");
      answer = () => json(200, signedIn);
      expect(await screen.findByTestId("signed-in-modal", {}, { timeout: 3000 })).toBeTruthy();
    }, 20000);

    it("says the sign-in failed when the link stays down long after the terminal ends", async () => {
      daemon(() => json(503, { error: "the peer is down" }));
      await shown();
      await signIn();
      const now = Date.now.bind(Date);
      const later = vi.spyOn(Date, "now").mockImplementation(() => now() + 120000);
      try {
        const failed = await screen.findByTestId("sign-in-failed-modal", {}, { timeout: 8000 });
        expect(failed.textContent).toContain("the peer is down");
      } finally {
        later.mockRestore();
      }
    }, 15000);
  });

  describe("review round 2", () => {
    async function startOn(on = "name-w5") {
      fireEvent.click(screen.getByRole("button", { name: "Add account" }));
      fireEvent.click(radio(on));
      fireEvent.click(openTerminal());
      await screen.findByTestId("sign-in-terminal-modal");
    }

    const asks = (fake: { reads: { url: string }[] }) => fake.reads.filter((c) => c.url === "/api/machines/w5/accounts/sign-in/s1").length;

    it("keeps the terminal and asks again while the link to the machine is down and the terminal is still open", async () => {
      const fake = daemon(() => json(503, { error: "the peer is down" }));
      await shown();
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        await startOn();
        const terminal = screen.getByTestId("sign-in-terminal-modal");
        await act(() => vi.advanceTimersByTimeAsync(3600));
        expect(screen.queryByTestId("sign-in-failed-modal")).toBeNull();
        expect(screen.getByTestId("sign-in-terminal-modal")).toBe(terminal);
        expect(asks(fake)).toBeGreaterThanOrEqual(3);
      } finally {
        vi.useRealTimers();
      }
    }, 10000);

    it("says it is checking the sign-in and asks at once when the terminal ends", async () => {
      const fake = daemon(() => json(200, { state: "pending" }));
      await shown();
      await startOn();
      await waitFor(() => expect(asks(fake)).toBe(1));
      const socket = FakeSocket.last();
      act(() => socket.open());
      expect(screen.getByTestId("sign-in-terminal-modal").textContent).toContain("Signing in on name-w5. Finish the sign-in in your browser.");
      act(() => socket.end(1000, "exited"));
      expect(screen.getByTestId("sign-in-terminal-modal").textContent).toContain("Checking the sign-in on name-w5.");
      await waitFor(() => expect(asks(fake)).toBe(2), { timeout: 400 });
    });

    describe("held open while it checks the sign-in", () => {
      const terminalModal = () => screen.getByTestId("sign-in-terminal-modal");
      const closeButton = () => within(terminalModal()).queryByRole("button", { name: "Close" });

      it("can be closed while the terminal runs, and has no Close, no Clear and no Ended once it checks the sign-in", async () => {
        daemon(() => json(200, { state: "pending" }));
        await shown();
        await startOn();
        const socket = FakeSocket.last();
        act(() => socket.open());
        expect(closeButton()).not.toBeNull();
        act(() => socket.end(1000, "exited"));
        expect(terminalModal().textContent).toContain("Checking the sign-in on name-w5.");
        expect(closeButton()).toBeNull();
        expect(within(terminalModal()).queryByRole("button", { name: "Clear" })).toBeNull();
        expect(within(terminalModal()).queryByText("Ended")).toBeNull();
      });

      it("still says the terminal's link dropped while the sign-in runs", async () => {
        daemon(() => json(200, { state: "pending" }));
        await shown();
        await startOn();
        const socket = FakeSocket.last();
        act(() => socket.open());
        act(() => socket.end(1006));
        expect(within(terminalModal()).getByText("Disconnected; reconnecting")).toBeDefined();
        expect(terminalModal().textContent).toContain("Signing in on name-w5.");
      });

      it("gives the Close back 3 minutes after the terminal ended with no answer, and it closes the dialog", async () => {
        daemon(() => json(200, { state: "pending" }));
        await shown();
        vi.useFakeTimers({ shouldAdvanceTime: true });
        try {
          await startOn();
          const socket = FakeSocket.last();
          act(() => socket.open());
          act(() => socket.end(1000, "exited"));
          await act(() => vi.advanceTimersByTimeAsync(179000));
          expect(terminalModal().textContent).toContain("Checking the sign-in on name-w5.");
          expect(closeButton()).toBeNull();
          await act(() => vi.advanceTimersByTimeAsync(1000));
          fireEvent.click(closeButton() as HTMLElement);
          expect(screen.queryByTestId("sign-in-terminal-modal")).toBeNull();
        } finally {
          vi.useRealTimers();
        }
      }, 20000);

      it("shows the signed-in screen with Done when the check answers after the Close came back", async () => {
        let answer = () => json(200, { state: "pending" });
        daemon(() => answer());
        await shown();
        vi.useFakeTimers({ shouldAdvanceTime: true });
        try {
          await startOn();
          const socket = FakeSocket.last();
          act(() => socket.open());
          act(() => socket.end(1000, "exited"));
          await act(() => vi.advanceTimersByTimeAsync(180000));
          expect(closeButton()).not.toBeNull();
          answer = () => json(200, signedIn);
          await act(() => vi.advanceTimersByTimeAsync(1500));
          const result = await screen.findByTestId("signed-in-modal");
          expect(result.textContent).toContain("Signed in as new@x.dev (Max) on name-w5.");
          expect(within(result).getByRole("button", { name: "Done" })).toBeDefined();
        } finally {
          vi.useRealTimers();
        }
      }, 20000);
    });

    it("dims the page and shadows the modal with the set tokens, which both themes define", async () => {
      daemon();
      await shown();
      fireEvent.click(screen.getByRole("button", { name: "Add account" }));
      const classes = [...document.querySelectorAll("[class]")].map((e) => e.getAttribute("class") ?? "");
      expect(classes.some((c) => c.split(" ").includes("bg-(--set-scrim)"))).toBe(true);
      expect(modal().className.split(" ")).toContain("shadow-[0_16px_48px_var(--set-shadow)]");
      expect(classes.filter((c) => c.includes("data-theme"))).toEqual([]);
      for (const selector of [":root", ':root[data-theme="light"]']) {
        const start = appCss.indexOf(`${selector} {\n  --set-bg`);
        const block = appCss.slice(start, appCss.indexOf("}", start));
        expect(block, selector).toMatch(/--set-scrim:/);
        expect(block, selector).toMatch(/--set-shadow:/);
      }
    });
  });
});

describe("SettingsAccounts setting access", () => {
  const reason = `An account setting can be edited once the acting coordinator speaks protocol ${ACCOUNTS_SINCE}`;
  const two = [account("w4", "a@x.dev"), account("w4", "b@x.dev")];

  async function behind(coordinator: number, accounts = two, shared?: Partial<SharedSettings>) {
    const calls = mockFetch(new Response(null, { status: 200 }));
    const state = { ...emptyState, synced: true, accounts, settings: settings(shared), protocol: 33, protocols: { w5: coordinator } };
    const machines = [machine("w4"), { ...machine("w5"), acting: true }];
    await renderApp(<SettingsAccounts {...pageProps({ state, machines, here: "w4" })} />, "/settings/accounts");
    return calls;
  }

  it("disables Disable and says why on the account's row when the acting coordinator is too old, and a click sends nothing", async () => {
    const calls = await behind(ACCOUNTS_SINCE - 1);
    const disable = within(rows()[0]).getByRole("button", { name: "Disable" });
    expect(disable.getAttribute("aria-disabled")).toBe("true");
    expect(within(rows()[0]).getByText(reason)).toBeDefined();
    fireEvent.click(disable);
    fireEvent.keyDown(within(rows()[1]).getByLabelText("Drag to reorder"), { key: "ArrowUp" });
    await act(async () => {});
    expect(calls).toEqual([]);
    expect(listed("Claude accounts")).toEqual(["a@x.dev", "b@x.dev"]);
  });

  it("sends nothing when an account is dropped on another while the acting coordinator is too old", async () => {
    const calls = await behind(ACCOUNTS_SINCE - 1);
    const grip = within(rows()[1]).getByLabelText("Drag to reorder");
    expect(grip.getAttribute("draggable")).toBe("false");
    fireEvent.dragStart(grip);
    fireEvent.dragOver(rows()[0]);
    fireEvent.drop(rows()[0]);
    fireEvent.dragEnd(grip);
    await act(async () => {});
    expect(calls).toEqual([]);
    expect(listed("Claude accounts")).toEqual(["a@x.dev", "b@x.dev"]);
  });

  it("disables the session defaults and says why on each of their rows", async () => {
    await behind(ACCOUNTS_SINCE - 1);
    expect(screen.getByRole("button", { name: /^Provider/ }).getAttribute("aria-disabled")).toBe("true");
    expect(effortControl().getAttribute("aria-disabled")).toBe("true");
    expect(screen.getAllByText(reason)).toHaveLength(two.length + 3);
  });

  it("disables Enable and Remove on a disabled account and says why on its row, and clicks send nothing", async () => {
    const calls = await behind(ACCOUNTS_SINCE - 1, [...two, account("w4", "old@x.dev")], { accounts: { providers: { claude: { disabled: ["org/old@x.dev"] } } } });
    const row = within(screen.getByRole("list", { name: "Disabled accounts" })).getAllByRole("listitem")[0];
    const enable = within(row).getByRole("button", { name: "Enable" });
    const remove = within(row).getByRole("button", { name: "Remove" });
    expect(enable.getAttribute("aria-disabled")).toBe("true");
    expect(remove.getAttribute("aria-disabled")).toBe("true");
    expect(within(row).getByText(reason)).toBeDefined();
    fireEvent.click(enable);
    fireEvent.click(remove);
    await act(async () => {});
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(calls).toEqual([]);
    expect(listed("Disabled accounts")).toEqual(["old@x.dev"]);
  });

  it("writes the reason in the same type the Factory and Director rows use", async () => {
    await behind(ACCOUNTS_SINCE - 1);
    for (const line of screen.getAllByText(reason)) expect(line.className.split(" ")).toEqual(expect.arrayContaining(["text-xs", "text-(--set-muted)"]));
  });

  it("leaves Disable editable when the acting coordinator speaks the accounts' protocol", async () => {
    await behind(ACCOUNTS_SINCE);
    expect(within(rows()[0]).getByRole("button", { name: "Disable" }).getAttribute("aria-disabled")).toBeNull();
    expect(screen.queryByText(reason)).toBeNull();
  });
});
