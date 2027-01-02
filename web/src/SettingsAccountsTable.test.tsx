import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { AnyRecord, SharedSettings } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { ACCOUNTS_SINCE, ANTIGRAVITY_SINCE, INSTALL_CLI_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld, GatewayKeys } from "./generated/wire";
import { SettingsAccounts } from "./SettingsAccounts";
import { session, settings } from "./test-fixtures";
import { accountOptions, endTest, FakeSocket, isPicked, json, mockFetch, pageProps, renderApp, withFleet } from "./test-utils";

beforeEach(() => FakeSocket.install());
afterEach(endTest);

const machine = (id: string, status: MachineView["status"] = "online"): MachineView => ({ id, name: `name-${id}`, listed: true, status, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
const holds = (gateway: GatewayKeys | null, ...agents: AgentHeld[]) => ({ logins: [], skill: false, default: null, gateway, vims: null, agents });
const claude = (owner: string, email: string, status: AccountRecord["status"] = "ready", extra: Partial<AccountRecord> = {}): AccountRecord => ({
  id: `${owner}-${email}`,
  owner,
  provider: "claude",
  identity: `org/${email}`,
  email,
  plan: { subscription: "max" },
  directory: `/h/${email}`,
  status,
  ...extra,
});
const codex = (owner: string, label: string, status: AccountRecord["status"] = "ready", extra: Partial<AccountRecord> = {}): AccountRecord => ({ id: `${owner}/${label}`, owner, provider: "codex", kind: "subscription", identity: `codex/${label}`, email: label, directory: `/h/${label}`, status, ...extra });
const key = (owner: string, label: string, status: AccountRecord["status"] = "ready"): AccountRecord => ({ ...codex(owner, label, status), id: `${owner}/key/${label}`, kind: "api_key", identity: `key/${label}` });

interface Given {
  shared?: Partial<SharedSettings>;
  records?: AnyRecord[];
  machines?: MachineView[];
  held?: Record<string, ReturnType<typeof holds>>;
  protocols?: Record<string, number>;
}

let change: (shared: Partial<SharedSettings>) => void;

function Page({ accounts, given }: { accounts: AccountRecord[]; given: Given }) {
  const [shared, setShared] = useState(given.shared);
  useEffect(() => {
    change = setShared;
  }, []);
  const state = { ...emptyState, synced: true, accounts, records: given.records ?? [], settings: settings(shared), ...(given.held && { held: given.held }), ...(given.protocols && { protocols: given.protocols }), protocol: INSTALL_CLI_SINCE };
  return withFleet(<SettingsAccounts {...pageProps({ state, machines: given.machines ?? [machine("w4"), machine("w5"), machine("mac")], here: "w4" })} />);
}
const page = (accounts: AccountRecord[], given: Given = {}) => renderApp(<Page accounts={accounts} given={given} />, "/settings/accounts");
const ran = (owner: string, terminal: string, identity: string): AnyRecord => {
  const record = session(owner, `s-${terminal}`, "ws", terminal);
  if (record.kind !== "session") throw new Error("not a session");
  return { ...record, body: { ...record.body, account: { identity, directory: "/h" } } };
};
const ordered = (...emails: string[]) => ({ accounts: { providers: { claude: { order: emails.map((e) => `org/${e}`) } } } });
const cell = (name: string) => screen.getByRole("button", { name });
const row = (provider: string, name: string) => within(screen.getByRole("list", { name: `${provider} accounts` })).getAllByRole("listitem").find((li) => within(li).queryByTestId("account-email")?.textContent === name)!;
const cells = (provider: string, name: string) => within(row(provider, name)).getAllByTestId("account-cell").map((b) => b.getAttribute("aria-label"));
const menuOf = async (button: HTMLElement) => {
  fireEvent.keyDown(button, { key: "Enter" });
  return within(await screen.findByRole("menu"));
};
const legend = () => within(screen.getByTestId("account-legend"));

describe("the table of accounts and machines", () => {
  it("names each cell by its account, its machine and its state", async () => {
    await page([claude("w4", "a@x.dev"), claude("w4", "b@x.dev"), claude("w5", "b@x.dev", "signed_out"), claude("mac", "b@x.dev", "unknown")], { shared: ordered("a@x.dev", "b@x.dev") });
    expect(cells("Claude", "a@x.dev")).toEqual(["a@x.dev on name-w4: First choice", "a@x.dev on name-w5: Sign in", "a@x.dev on name-mac: Sign in"]);
    expect(cells("Claude", "b@x.dev")).toEqual(["b@x.dev on name-w4: Not in use", "b@x.dev on name-w5: Signed out", "b@x.dev on name-mac: Not known yet"]);
  });

  it("gives each state its own shape, so that colour is never the only sign", async () => {
    await page([claude("w4", "a@x.dev"), claude("w4", "b@x.dev"), claude("w5", "b@x.dev", "signed_out"), claude("mac", "a@x.dev", "at_limit"), claude("mac", "b@x.dev", "unknown"), key("w4", "team", "failed")], { shared: ordered("a@x.dev", "b@x.dev") });
    const shape = (name: string) => cell(name).querySelector("svg")?.innerHTML ?? "empty";
    const shapes = ["a@x.dev on name-w4: First choice", "b@x.dev on name-w4: Not in use", "a@x.dev on name-w5: Sign in", "a@x.dev on name-mac: At limit", "b@x.dev on name-mac: Not known yet", "team on name-w4: Failed"].map(shape);
    expect(new Set(shapes).size).toBe(shapes.length);
    expect(shape("b@x.dev on name-w5: Signed out")).toBe(shape("a@x.dev on name-w5: Sign in"));
  });

  it("puts the plan, or the kind, under the name, and nothing where there is neither", async () => {
    await page([claude("w4", "a@x.dev"), claude("w4", "bare@x.dev", "ready", { plan: undefined }), key("w4", "team")]);
    expect(within(row("Claude", "a@x.dev")).getByTestId("account-plan").textContent).toBe("Max");
    expect(within(row("Claude", "bare@x.dev")).queryByTestId("account-plan")).toBeNull();
    expect(within(row("Codex", "team")).getByTestId("account-plan").textContent).toBe("API key");
  });

  it("cuts a long name and keeps all of it in the title and in each cell's name", async () => {
    const long = `${"a".repeat(54)}@x.dev`;
    await page([claude("w4", long)]);
    const name = within(row("Claude", long)).getByTestId("account-email");
    expect(name.className.split(" ")).toContain("truncate");
    expect(name.title).toBe(long);
    expect(cells("Claude", long)[0]).toBe(`${long} on name-w4: First choice`);
  });

  it("has one column for each listed machine, in the coordinator's order", async () => {
    await page([claude("w4", "a@x.dev")], { machines: [machine("z"), { ...machine("left"), listed: false }, machine("w4")] });
    expect(screen.getAllByTestId("machine-column").map((c) => c.textContent)).toEqual(["name-z", "name-w4"]);
  });

  it("puts the columns in the coordinator's order when the fleet lists its machines in another, with unranked machines last", async () => {
    await page([claude("w4", "a@x.dev")], { machines: [machine("new"), { ...machine("w4"), rank: 2 }, { ...machine("w5"), rank: 0 }, { ...machine("mac"), rank: 1 }] });
    expect(screen.getAllByTestId("machine-column").map((c) => c.textContent)).toEqual(["name-w5", "name-mac", "name-w4", "name-new"]);
    expect(cells("Claude", "a@x.dev")[2]).toBe("a@x.dev on name-w4: First choice");
  });

  it("dims an offline machine and its cells, which do nothing", async () => {
    await page([claude("vps", "a@x.dev"), claude("w4", "b@x.dev")], { machines: [machine("w4"), machine("vps", "offline")] });
    expect(screen.getAllByTestId("machine-column")[1].className).toContain("opacity-50");
    const first = cell("a@x.dev on name-vps: First choice");
    expect(first.getAttribute("aria-disabled")).toBe("true");
    expect(first.title).toContain("name-vps is offline");
    fireEvent.keyDown(first, { key: "Enter" });
    fireEvent.click(cell("b@x.dev on name-vps: Sign in"));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.queryByTestId("add-account-modal")).toBeNull();
  });

  it("gives no Claude account the first choice on a machine with a gateway, and says why", async () => {
    await page([claude("w4", "a@x.dev"), codex("w4", "work")], { held: { w4: holds({ key: true, management: false, url: "stored" }) } });
    expect(cell("a@x.dev on name-w4: Not in use").title).toContain("through its gateway");
    expect(cell("work on name-w4: First choice").title).not.toContain("gateway");
  });
});

describe("what a cell does", () => {
  it("opens the dialog with the provider, the account and the machine filled in, from a machine the account was never added on", async () => {
    await page([claude("w4", "a@x.dev")]);
    fireEvent.click(cell("a@x.dev on name-w5: Sign in"));
    const modal = within(await screen.findByTestId("add-account-modal"));
    await waitFor(() => expect(modal.getByText(/a@x\.dev/)).toBeTruthy());
    expect(modal.getByRole("button", { name: "Machine name-w5" })).toBeTruthy();
  });

  it("opens the same dialog from a signed-out cell", async () => {
    await page([codex("w4", "work", "signed_out")]);
    fireEvent.click(cell("work on name-w4: Signed out"));
    expect(await screen.findByTestId("add-account-modal")).toBeTruthy();
  });

  it("opens the menu of a cell that is a first choice, with the account's actions", async () => {
    await page([claude("w4", "a@x.dev")]);
    const menu = await menuOf(cell("a@x.dev on name-w4: First choice"));
    expect(menu.getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Sign in on another machine", "Disable", "Remove"]);
  });

  it("offers Try again from a cell at its limit, in the session that hit it", async () => {
    const records: AnyRecord[] = [session("w4", "s1", "ws", "t9")];
    await page([claude("w4", "a@x.dev", "at_limit", { at_limit: { session: "s1", name: "fix" } })], { records });
    const menu = await menuOf(cell("a@x.dev on name-w4: At limit"));
    expect(menu.getByRole("menuitem", { name: "Try again" }).getAttribute("href")).toBe("/terminals/t9");
  });

  it("offers Try again from a cell whose key failed, in the last session that used the key there", async () => {
    await page([key("w4", "team", "failed")], { records: [ran("w5", "t7", "key/team"), ran("w4", "t9", "key/team")] });
    const menu = await menuOf(cell("team on name-w4: Failed"));
    expect(menu.getByRole("menuitem", { name: "Try again" }).getAttribute("href")).toBe("/terminals/t9");
  });

  it("offers no Try again for a failed key that no session on the machine used", async () => {
    await page([key("w4", "team", "failed")], { records: [ran("w5", "t7", "key/team")] });
    expect(screen.getAllByTestId("status-line").map((l) => l.textContent)).toEqual(["teamFailed on name-w4."]);
    const menu = await menuOf(cell("team on name-w4: Failed"));
    expect(menu.queryByRole("menuitem", { name: "Try again" })).toBeNull();
  });

  it("opens the key's form with the cell's machine picked", async () => {
    await page([key("w4", "team")]);
    fireEvent.click(cell("team on name-w5: Sign in"));
    await screen.findByTestId("add-account-modal");
    expect(accountOptions("Machine").filter(isPicked).map((option) => option.textContent)).toEqual([expect.stringContaining("name-w5")]);
  });

  it.each([
    [INSTALL_CLI_SINCE - 1, "Not installed", false],
    [INSTALL_CLI_SINCE, "Sign in", true],
  ] as const)("on a machine without codex at protocol %s has the cell %s", async (w5, state, opens) => {
    await page([codex("w4", "work")], { machines: [machine("w4"), machine("w5")], held: { w4: holds(null, { provider: "codex" }), w5: holds(null) }, protocols: { w5 } });
    const other = cell(`work on name-w5: ${state}`);
    expect(other.getAttribute("aria-disabled")).toBe(opens ? null : "true");
    fireEvent.click(other);
    expect(screen.queryByTestId("add-account-modal") !== null).toBe(opens);
  });

  it("opens no Antigravity sign-in on a machine with an older Foundry, and says why", async () => {
    await page([], { machines: [machine("w4"), machine("w5")], held: { w5: holds(null, { provider: "antigravity", signed_in: false }) }, protocols: { w5: ANTIGRAVITY_SINCE - 1 } });
    const old = cell("Google account on name-w5: Sign in");
    expect(old.getAttribute("aria-disabled")).toBe("true");
    expect(old.title).toMatch(/older Foundry/);
    fireEvent.click(old);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("does nothing on a cell that is not known yet", async () => {
    await page([claude("w4", "a@x.dev", "unknown")]);
    const unknown = cell("a@x.dev on name-w4: Not known yet");
    expect(unknown.getAttribute("aria-disabled")).toBe("true");
    fireEvent.keyDown(unknown, { key: "Enter" });
    fireEvent.click(unknown);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("an account's menu", () => {
  it("disables, removes after a confirmation, and signs in on another machine", async () => {
    const reads = mockFetch(json(200, {}), json(200, {}));
    await page([claude("w4", "a@x.dev"), claude("w4", "b@x.dev")], { shared: ordered("a@x.dev", "b@x.dev") });
    const menu = await menuOf(screen.getByRole("button", { name: "Actions for a@x.dev" }));
    expect(menu.getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Sign in on another machine", "Disable", "Remove"]);
    fireEvent.click(menu.getByRole("menuitem", { name: "Remove" }));
    const dialog = within(await screen.findByRole("alertdialog", { name: "Remove a@x.dev?" }));
    expect(reads).toHaveLength(0);
    fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(row("Claude", "a@x.dev")).toBeTruthy();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Actions for a@x.dev" })));
  });

  it("offers a key to another machine in the words of a key", async () => {
    await page([key("w4", "team")]);
    const menu = await menuOf(screen.getByRole("button", { name: "Actions for team" }));
    expect(menu.getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Add to another machine", "Disable", "Remove"]);
  });
});

describe("a problem on a machine", () => {
  const both = (status: AccountRecord["status"]) => [claude("w4", "a@x.dev", status), claude("w4", "b@x.dev")];

  it.each([["signed_out", "Signed out"], ["at_limit", "At limit"]] as const)("keeps the account below one that is %s out of use, and says so in words", async (status, words) => {
    await page(both(status), { shared: ordered("a@x.dev", "b@x.dev") });
    expect(cell(`a@x.dev on name-w4: ${words}`)).toBeTruthy();
    expect(cell("b@x.dev on name-w4: Not in use")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /on name-w4: First choice/ })).toBeNull();
    expect(screen.getByTestId("settings-main").textContent).not.toMatch(/backup|fallback/i);
  });

  it("writes one line for each account and machine, with today's words and action", async () => {
    const records: AnyRecord[] = [session("w5", "s1", "ws", "t9"), ran("w4", "t8", "key/team")];
    await page([claude("w4", "a@x.dev", "signed_out"), claude("w5", "a@x.dev", "at_limit", { at_limit: { session: "s1", name: "fix" } }), key("w4", "team", "failed")], { records });
    const lines = screen.getAllByTestId("status-line");
    expect(lines.map((l) => l.textContent)).toEqual([
      "a@x.devSigned out on name-w4.Sign in again",
      "a@x.devHit its usage limit on name-w5 during session fix. Starts on name-w5 stop until a model turn completes.Try again",
      "teamFailed on name-w4.Try again",
    ]);
    fireEvent.click(within(lines[0]).getByRole("button", { name: "Sign in again" }));
    expect(await screen.findByTestId("add-account-modal")).toBeTruthy();
  });

  it("has no line when nothing is wrong", async () => {
    await page([claude("w4", "a@x.dev")]);
    expect(screen.queryAllByTestId("status-line")).toHaveLength(0);
  });
});

describe("the legend", () => {
  it("has the drawn states, and the others only while one is on the page", async () => {
    await page([claude("w4", "a@x.dev")]);
    expect(legend().getAllByRole("listitem").map((i) => i.textContent)).toEqual(["First choice", "Not in use", "Sign in", "Not installed"]);
  });

  it("adds the states of the problems on the page", async () => {
    await page([claude("w4", "a@x.dev", "signed_out"), claude("w5", "a@x.dev", "at_limit"), key("w4", "team", "failed")]);
    expect(legend().getAllByRole("listitem").map((i) => i.textContent)).toEqual(["First choice", "Not in use", "Sign in", "Not installed", "Signed out", "At limit", "Failed"]);
  });

  it("counts the accounts and the machines", async () => {
    await page([claude("w4", "a@x.dev"), claude("w5", "b@x.dev"), codex("w4", "work")]);
    expect(screen.getByText("4 accounts across 3 machines")).toBeTruthy();
  });
});

describe("the sections", () => {
  it("opens the dialog for the section's own provider, and has no such button for Antigravity", async () => {
    await page([claude("w4", "a@x.dev"), codex("w4", "work")]);
    expect(within(screen.getByRole("region", { name: "Claude" })).getByText("1 account")).toBeTruthy();
    expect(within(screen.getByRole("region", { name: "Antigravity" })).queryByRole("button", { name: /Add account/ })).toBeNull();
    fireEvent.click(within(screen.getByRole("region", { name: "Codex" })).getByRole("button", { name: "Add account for Codex" }));
    const modal = within(await screen.findByTestId("add-account-modal"));
    expect(modal.getByRole("button", { name: "Provider Codex" })).toBeTruthy();
  });

  it("shows any number of accounts", async () => {
    await page(Array.from({ length: 14 }, (_, n) => claude("w4", `a${n}@x.dev`)));
    expect(within(screen.getByRole("list", { name: "Claude accounts" })).getAllByRole("listitem")).toHaveLength(14);
  });

  it("has one Antigravity row, with each machine's own sign-in", async () => {
    const agy = (signed_in?: boolean): AgentHeld => ({ provider: "antigravity", version: "1.6.4", signed_in });
    const given = {
      machines: [machine("w4"), machine("w5"), machine("mac"), machine("bare")],
      held: { w4: holds(null, agy(true)), w5: holds(null, agy(false)), mac: holds(null, agy()), bare: holds(null, { provider: "codex" }) },
      protocols: { w5: INSTALL_CLI_SINCE, mac: INSTALL_CLI_SINCE, bare: ANTIGRAVITY_SINCE },
    };
    await page([], given);
    const section = within(screen.getByRole("region", { name: "Antigravity" }));
    expect(section.getAllByTestId("account-cell").map((c) => c.getAttribute("aria-label"))).toEqual([
      "Google account on name-w4: First choice",
      "Google account on name-w5: Sign in",
      "Google account on name-mac: Not known yet",
      "Google account on name-bare: Not installed",
    ]);
    fireEvent.click(cell("Google account on name-w5: Sign in"));
    expect(await screen.findByRole("dialog")).toBeTruthy();
    expect(section.queryByRole("button", { name: /Switch login/ })).toBeNull();
  });

  it("links to Account access by the accounts that are off, which are not in the table", async () => {
    await page([claude("w4", "a@x.dev"), claude("w4", "off@x.dev")], { shared: { accounts: { providers: { claude: { order: [], disabled: ["org/off@x.dev"] } } } } });
    expect(row("Claude", "off@x.dev")).toBeUndefined();
    expect(screen.getByRole("link", { name: "1 disabled" }).getAttribute("href")).toBe("/settings/accounts/access");
    expect(screen.getByRole("link", { name: /Provider access/ }).getAttribute("href")).toBe("/settings/accounts/access");
  });
});

describe("the order", () => {
  it("moves the first choice with the order", async () => {
    const reads = mockFetch(json(200, {}));
    await page([claude("w4", "a@x.dev"), claude("w4", "b@x.dev")], { shared: ordered("a@x.dev", "b@x.dev") });
    fireEvent.keyDown(within(row("Claude", "b@x.dev")).getByRole("button", { name: "Drag to reorder" }), { key: "ArrowUp" });
    await waitFor(() => expect(cell("b@x.dev on name-w4: First choice")).toBeTruthy());
    expect(cell("a@x.dev on name-w4: Not in use")).toBeTruthy();
    await waitFor(() => expect(reads.filter((r) => r.url === "/api/accounts/order")).toHaveLength(1));
  });

  it("does not take an account dragged from another provider", async () => {
    const reads = mockFetch();
    await page([claude("w4", "a@x.dev"), codex("w4", "work"), codex("w4", "home")]);
    fireEvent.dragStart(within(row("Claude", "a@x.dev")).getByRole("button", { name: "Drag to reorder" }));
    fireEvent.drop(row("Codex", "home"));
    expect(reads).toHaveLength(0);
  });

  it("follows an order another browser saved", async () => {
    await page([claude("w4", "a@x.dev"), claude("w4", "b@x.dev")], { shared: ordered("a@x.dev", "b@x.dev") });
    act(() => change(ordered("b@x.dev", "a@x.dev")));
    expect(cell("b@x.dev on name-w4: First choice")).toBeTruthy();
  });
});

describe("the lock and a refusal", () => {
  it("says once by the defaults and once by the table why an older coordinator takes no edit, and sends none", async () => {
    const reads = mockFetch();
    await page([claude("w4", "a@x.dev"), claude("w4", "b@x.dev")], { machines: [machine("w4"), { ...machine("w5"), acting: true }], protocols: { w5: ACCOUNTS_SINCE - 1 }, shared: ordered("a@x.dev", "b@x.dev") });
    expect(screen.getAllByText(`An account setting can be edited once the acting coordinator speaks protocol ${ACCOUNTS_SINCE}`)).toHaveLength(2);
    const menu = await menuOf(screen.getByRole("button", { name: "Actions for a@x.dev" }));
    for (const name of ["Disable", "Remove"]) {
      expect(menu.getByRole("menuitem", { name }).getAttribute("aria-disabled")).toBe("true");
      fireEvent.click(menu.getByRole("menuitem", { name }));
    }
    fireEvent.keyDown(within(row("Claude", "b@x.dev")).getByLabelText("Drag to reorder"), { key: "ArrowUp" });
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(reads).toHaveLength(0);
  });

  it("says why an edit was refused, above the table", async () => {
    mockFetch(json(409, { error: "the coordinator is busy" }));
    await page([claude("w4", "a@x.dev"), claude("w4", "b@x.dev")], { shared: ordered("a@x.dev", "b@x.dev") });
    fireEvent.keyDown(within(row("Claude", "b@x.dev")).getByRole("button", { name: "Drag to reorder" }), { key: "ArrowUp" });
    expect((await screen.findByRole("alert")).textContent).toBe("the coordinator is busy");
    expect(cell("a@x.dev on name-w4: First choice")).toBeTruthy();
  });
});
