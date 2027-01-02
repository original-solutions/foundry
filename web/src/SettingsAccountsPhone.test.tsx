import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { closeMenu, menuWords, openRowMenu, problemLines } from "./test-accounts";
import type { AnyRecord, SharedSettings } from "./api";
import { emptyState, type FleetState, type MachineView } from "./fleet";
import { ACCOUNTS_SINCE, ANTIGRAVITY_SINCE, INSTALL_CLI_SINCE } from "./generated/limits";
import type { AccountRecord } from "./generated/wire";
import { SettingsAccountAccess } from "./SettingsAccountAccess";
import { SettingsAccounts } from "./SettingsAccounts";
import { session, settings } from "./test-fixtures";
import { endTest, FakeSocket, json, mockFetch, pageProps, renderApp, withFleet } from "./test-utils";

beforeEach(() => {
  FakeSocket.install();
  vi.stubGlobal("matchMedia", (media: string) => ({ matches: false, media, addEventListener: () => {}, removeEventListener: () => {} }));
});
afterEach(endTest);

const machine = (id: string): MachineView => ({ id, name: `name-${id}`, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
const record = (provider: "claude" | "codex" | "grok", owner: string, email: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({
  id: `${provider}/${owner}/${email}`,
  owner,
  provider,
  kind: "subscription",
  identity: `org/${email}`,
  email,
  directory: `/h/${email}`,
  status: "ready",
  ...extra,
});
const order = (emails: string[], disabled: string[] = []) => ({ accounts: { providers: { claude: { order: emails.map((e) => `org/${e}`), disabled: disabled.map((e) => `org/${e}`) } } } });

const page = (Shown: typeof SettingsAccounts, accounts: AccountRecord[], shared?: Partial<SharedSettings>, w5 = INSTALL_CLI_SINCE, held: FleetState["held"] = {}, records: AnyRecord[] = []) =>
  renderApp(
    withFleet(<Shown {...pageProps({ state: { ...emptyState, synced: true, accounts, records, settings: settings(shared), held, protocols: { w5 }, protocol: INSTALL_CLI_SINCE }, machines: [machine("w4"), { ...machine("w5"), acting: true }], here: "w4" })} />),
    Shown === SettingsAccounts ? "/settings/accounts" : "/settings/accounts/access",
  );
const ran = (owner: string, terminal: string, identity: string): AnyRecord => {
  const made = session(owner, `s-${terminal}`, "ws", terminal);
  if (made.kind !== "session") throw new Error("not a session");
  return { ...made, body: { ...made.body, account: { identity, directory: "/h" } } };
};
const list = (name: string) => screen.getByRole("list", { name });
const rows = (name: string) => within(list(name)).getAllByRole("listitem");
const names = (name: string) => within(list(name)).getAllByTestId("account-email").map((e) => e.textContent);
const sent = (calls: ReturnType<typeof mockFetch>) => calls.filter((call) => call.method !== "GET");
const signedOutAgy: FleetState["held"] = { w5: { logins: [], skill: false, default: null, gateway: null, vims: null, agents: [{ provider: "antigravity", signed_in: false }] } };
const settle = () => act(() => new Promise<void>((done) => setTimeout(done, 0)));
const signIns = (calls: ReturnType<typeof mockFetch>) => sent(calls).filter((call) => call.url.endsWith("/sign-in")).map((call) => [call.url, call.body]);
const withDefaults = (effort: string): Partial<SharedSettings> => ({ accounts: { defaults: { provider: "claude", model: "sonnet", effort } } });
const effort = (name: string) => within(screen.getByRole("radiogroup", { name: "Effort" })).getByRole("radio", { name });
const openLine = (row: HTMLElement) => fireEvent.keyDown(within(row).getByTestId("account-email").closest("button")!, { key: "Enter" });

describe("AI accounts on a phone", () => {
  it("lists each provider's accounts in order with their place, their first choice and their machines, and no table", async () => {
    await page(SettingsAccounts, [record("claude", "w4", "home"), record("claude", "w4", "work"), record("claude", "w5", "work"), record("codex", "w4", "team"), record("claude", "w4", "off")], order(["work", "home", "off"], ["off"]));
    expect(screen.queryAllByTestId("machine-column")).toEqual([]);
    expect(names("Claude accounts")).toEqual(["work", "home"]);
    expect(rows("Claude accounts").map((li) => li.textContent)).toEqual(["01workFirst choice2 machines", "02home1 machine"]);
    expect(rows("Codex accounts").map((li) => li.textContent)).toEqual(["01teamFirst choice1 machine"]);
    expect(screen.getByRole("link", { name: "1 disabled" }).getAttribute("href")).toBe("/settings/accounts/access");
  });

  it("ends with a list of the two other pages, each row with its focus ring inside the card", async () => {
    await page(SettingsAccounts, []);
    const links = within(screen.getByRole("navigation", { name: "More about accounts" })).getAllByRole("listitem").map((item) => within(item).getByRole("link"));
    expect(links.map((link) => [link.textContent, link.getAttribute("href")])).toEqual([
      ["Grok and provider access", "/settings/accounts/access"],
      ["Machine sign-ins", "/settings/machines"],
    ]);
    for (const link of links) expect(link.className).toContain("focus-visible:after:-outline-offset-2");
  });

  it("draws each account row's focus ring inside the card", async () => {
    await page(SettingsAccounts, [record("claude", "w4", "home"), record("codex", "w4", "team")], undefined, INSTALL_CLI_SINCE, signedOutAgy);
    for (const name of ["Claude accounts", "Codex accounts", "Antigravity accounts"])
      for (const row of rows(name)) expect(within(row).getByTestId("account-email").closest("button")!.className).toContain("focus-visible:-outline-offset-2");
  });

  it("keeps a phone's margins and lets a long account name shorten", async () => {
    const long = `${"a".repeat(50)}@acme.dev`;
    await page(SettingsAccounts, [record("claude", "w4", long)]);
    expect(screen.getByTestId("settings-main").className).toContain("max-md:px-4");
    const email = within(rows("Claude accounts")[0]).getByTestId("account-email");
    expect(email.className).toContain("truncate");
    expect(email.title).toBe(long);
  });

  it("says each machine's state in the account's menu, with the actions of the table's cells and row", async () => {
    await page(SettingsAccounts, [record("claude", "w4", "work", { status: "signed_out" })]);
    openLine(rows("Claude accounts")[0]);
    const menu = screen.getByRole("menu");
    expect(menu.textContent).toContain("name-w4: Signed out");
    expect(menu.textContent).toContain("name-w5: Sign in");
    expect(menuWords()).toEqual(["Sign in again on name-w4", "Sign in on name-w5", "Disable", "Remove"]);
    closeMenu();
    expect(problemLines()).toHaveLength(1);
    expect(document.body.textContent).not.toMatch(/backup|fallback/i);
  });

  it("opens the dialog for the account on the machine chosen in its menu", async () => {
    await page(SettingsAccounts, [record("claude", "w4", "work")]);
    openLine(rows("Claude accounts")[0]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign in on name-w5" }));
    const modal = within(await screen.findByTestId("add-account-modal"));
    await waitFor(() => expect(modal.getByText(/work/)).toBeTruthy());
    expect(modal.getByRole("button", { name: "Machine name-w5" })).toBeTruthy();
  });

  it("opens the session a failed Claude account ran in, from Try again on its machine", async () => {
    await page(SettingsAccounts, [record("claude", "w4", "work", { status: "failed" })], undefined, INSTALL_CLI_SINCE, {}, [ran("w4", "t9", "org/work"), ran("w5", "t5", "org/work")]);
    openLine(rows("Claude accounts")[0]);
    expect(screen.getByRole("menuitem", { name: "Try again on name-w4" }).getAttribute("href")).toBe("/terminals/t9");
    expect(menuWords()).toEqual(["Try again on name-w4", "Sign in on name-w5", "Disable", "Remove"]);
  });

  it.each([
    ["claude", "signed_out", "Claude accounts"],
    ["codex", "signed_out", "Codex accounts"],
    ["codex", "failed", "Codex accounts"],
  ] as const)("signs a %s account that is %s in again on its machine", async (provider, status, label) => {
    await page(SettingsAccounts, [record(provider, "w4", "kim@acme.dev", { status })]);
    openLine(rows(label)[0]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign in again on name-w4" }));
    const dialog = await screen.findByTestId("add-account-modal");
    const modal = within(dialog);
    expect(dialog.textContent).toContain("kim@acme.dev");
    expect(modal.getByRole("button", { name: "Machine name-w4" })).toBeTruthy();
  });

  it("offers no Antigravity sign-in on a machine with an older Foundry", async () => {
    await page(SettingsAccounts, [], undefined, ANTIGRAVITY_SINCE - 1, signedOutAgy);
    openLine(rows("Antigravity accounts")[0]);
    expect(screen.getByRole("menu").textContent).toContain("name-w5: Sign in");
    expect(menuWords()).not.toContain("Sign in on name-w5");
  });

  it("starts the Antigravity sign-in on the machine chosen in its menu", async () => {
    const reads = mockFetch(json(409, { error: "no" }));
    await page(SettingsAccounts, [], undefined, INSTALL_CLI_SINCE, signedOutAgy);
    openLine(rows("Antigravity accounts")[0]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign in on name-w5" }));
    await waitFor(() => expect(signIns(reads)).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "antigravity" }]]));
    expect(screen.queryByTestId("add-account-modal")).toBeNull();
  });

  it("saves the effort picked, and nothing for the one already set", async () => {
    const reads = mockFetch(json(200, {}));
    await page(SettingsAccounts, [], withDefaults("medium"));
    expect(effort("medium").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(effort("medium"));
    fireEvent.click(effort("max"));
    await waitFor(() => expect(sent(reads)).toMatchObject([{ url: "/api/accounts/defaults", method: "POST", body: { provider: "claude", model: "sonnet", effort: "max" } }]));
  });

  it("saves no effort while a coordinator is older", async () => {
    const reads = mockFetch(json(200, {}));
    await page(SettingsAccounts, [], withDefaults("medium"), ACCOUNTS_SINCE - 1);
    expect(screen.getByRole("radiogroup", { name: "Effort" }).getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(effort("max"));
    await settle();
    expect(sent(reads)).toEqual([]);
  });

  it("keeps the efforts reachable with Tab, and warns, when the stored one is not known", async () => {
    await page(SettingsAccounts, [], withDefaults("hihg"));
    expect(within(screen.getByRole("radiogroup", { name: "Effort" })).getAllByRole("radio").map((radio) => [radio.tabIndex, radio.getAttribute("aria-checked")])).toEqual([[0, "false"], ...Array(4).fill([-1, "false"])]);
    expect(screen.getByText("hihg: Not a known effort, so a new session starts at high.")).toBeTruthy();
  });

  it("moves an account with the arrow keys and sends the order once", async () => {
    const reads = mockFetch(json(200, {}));
    await page(SettingsAccounts, [record("claude", "w4", "work"), record("claude", "w4", "home")], order(["work", "home"]));
    fireEvent.keyDown(within(rows("Claude accounts")[0]).getByRole("button", { name: "Drag to reorder" }), { key: "ArrowDown" });
    await waitFor(() => expect(names("Claude accounts")).toEqual(["home", "work"]));
    expect(sent(reads)).toHaveLength(1);
  });

  it("locks Disable and the order while a coordinator is older, and says why", async () => {
    const reads = mockFetch(json(200, {}));
    await page(SettingsAccounts, [record("claude", "w4", "work"), record("claude", "w4", "home")], order(["work", "home"]), ACCOUNTS_SINCE - 1);
    fireEvent.keyDown(within(rows("Claude accounts")[0]).getByRole("button", { name: "Drag to reorder" }), { key: "ArrowDown" });
    expect(names("Claude accounts")).toEqual(["work", "home"]);
    openLine(rows("Claude accounts")[0]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Disable" }));
    await settle();
    expect(sent(reads)).toEqual([]);
    expect(screen.getAllByText(`An account setting can be edited once the acting coordinator speaks protocol ${ACCOUNTS_SINCE}`).length).toBeGreaterThan(0);
  });
});

describe("Account access on a phone", () => {
  it("groups Grok, Antigravity, then Claude and Codex, with a switch and a menu on each account", async () => {
    await page(SettingsAccountAccess, [record("claude", "w4", "work"), record("claude", "w4", "off"), record("grok", "w5", "gk")], order(["work", "off"], ["off"]));
    expect(screen.getByTestId("settings-main").className).toContain("max-md:px-4");
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Grok", "Antigravity", "Claude and Codex"]);
    expect(screen.getAllByRole<HTMLInputElement>("switch").map((s) => s.checked)).toEqual([true, false]);
    openRowMenu(rows("Claude and Codex accounts")[0]);
    expect(menuWords()).toEqual(["Sign in elsewhere", "Remove"]);
    closeMenu();
    openRowMenu(rows("Claude and Codex accounts")[1]);
    expect(menuWords()).toEqual(["Remove"]);
  });

  it.each([
    ["Signed in", true, INSTALL_CLI_SINCE, [], []],
    ["Signed out", false, INSTALL_CLI_SINCE, ["Sign in"], []],
    ["Not known yet", undefined, INSTALL_CLI_SINCE, [], ["Not known yet. Machine settings for name-w5"]],
    ["Signed out", false, ANTIGRAVITY_SINCE - 1, [], ["Signed out. Machine settings for name-w5"]],
  ] as const)("says %s once on a machine with agy, with Sign in or its settings", async (words, signed_in, w5, signIns, links) => {
    await page(SettingsAccountAccess, [], undefined, w5, { w5: { logins: [], skill: false, default: null, gateway: null, vims: null, agents: [{ provider: "antigravity", signed_in }] } });
    const row = within(rows("Antigravity machines").find((li) => li.textContent?.startsWith("name-w5"))!);
    expect(row.getAllByText(words)).toHaveLength(1);
    expect(row.queryAllByRole("button").map((b) => b.textContent)).toEqual(signIns);
    expect(row.queryAllByRole("link").map((l) => l.getAttribute("aria-label"))).toEqual(links);
    for (const link of row.queryAllByRole("link")) expect(link.getAttribute("href")).toBe("/settings/machines/w5");
  });

  it("starts the Antigravity sign-in on its machine", async () => {
    const reads = mockFetch(json(409, { error: "no" }));
    await page(SettingsAccountAccess, [], undefined, INSTALL_CLI_SINCE, signedOutAgy);
    fireEvent.click(within(rows("Antigravity machines").find((li) => li.textContent?.startsWith("name-w5"))!).getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(signIns(reads)).toEqual([["/api/machines/w5/accounts/sign-in", { provider: "antigravity" }]]));
  });

  it("opens the dialog for the account from Sign in elsewhere, and says which machine has it", async () => {
    await page(SettingsAccountAccess, [record("claude", "w4", "work")]);
    openRowMenu(rows("Claude and Codex accounts")[0]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Sign in elsewhere" }));
    const modal = within(await screen.findByTestId("add-account-modal"));
    expect(modal.getByText(/work/)).toBeTruthy();
    fireEvent.keyDown(modal.getByRole("button", { name: "Machine Pick a machine" }), { key: "Enter" });
    expect(screen.getAllByRole("menuitemradio").map((item) => item.textContent)).toEqual(["name-w4signed in", "name-w5online"]);
  });

  it("signs a Grok account in on its machine, and removes it after the confirmation", async () => {
    const reads = mockFetch(json(200, {}));
    await page(SettingsAccountAccess, [record("grok", "w5", "gk", { status: "signed_out" })]);
    const grok = () => within(rows("Grok accounts")[0]);
    fireEvent.click(grok().getByRole("button", { name: "Sign in" }));
    const modal = await screen.findByTestId("add-account-modal");
    expect(within(modal).getByText("Sign in as gk")).toBeTruthy();
    expect(within(modal).getByRole("button", { name: "Machine name-w5" })).toBeTruthy();
    fireEvent.click(within(modal).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByTestId("add-account-modal")).toBeNull());
    const before = sent(reads).length;
    fireEvent.click(grok().getByRole("button", { name: "Remove" }));
    const confirm = within(await screen.findByRole("alertdialog"));
    expect(sent(reads)).toHaveLength(before);
    fireEvent.click(confirm.getByRole("button", { name: /Remove/ }));
    await waitFor(() => expect(sent(reads).slice(before)).toMatchObject([{ url: `/api/machines/w5/accounts/${encodeURIComponent("grok/w5/gk")}/remove`, method: "POST" }]));
  });

  it("removes an account from its menu after the confirmation", async () => {
    const reads = mockFetch(json(200, {}));
    await page(SettingsAccountAccess, [record("claude", "w4", "work")]);
    openRowMenu(rows("Claude and Codex accounts")[0]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Remove" }));
    const confirm = within(await screen.findByRole("alertdialog", { name: "Remove work?" }));
    expect(sent(reads)).toEqual([]);
    fireEvent.click(confirm.getByRole("button", { name: /Remove/ }));
    await waitFor(() => expect(sent(reads)).toMatchObject([{ url: "/api/accounts/remove", method: "POST", body: { provider: "claude", identity: "org/work" } }]));
  });

  it("turns an account off, and shows a refused edit's reason", async () => {
    mockFetch(json(409, { error: "the coordinator is away" }));
    await page(SettingsAccountAccess, [record("claude", "w4", "work")]);
    fireEvent.click(screen.getByRole("switch", { name: "Use Claude work" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("the coordinator is away"));
    expect(screen.getByRole<HTMLInputElement>("switch").checked).toBe(true);
  });
});
