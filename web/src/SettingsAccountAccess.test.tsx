import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { SharedSettings } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { ACCOUNTS_SINCE, ANTIGRAVITY_SINCE, GROK_SINCE, INSTALL_CLI_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { SettingsAccountAccess } from "./SettingsAccountAccess";
import { settings } from "./test-fixtures";
import { endTest, FakeSocket, json, mockFetch, pageProps, renderApp, withFleet } from "./test-utils";

beforeEach(() => FakeSocket.install());
afterEach(endTest);

const machine = (id: string, extra: Partial<MachineView> = {}): MachineView => ({ id, name: `name-${id}`, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [], ...extra });
const holds = (...agents: AgentHeld[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents });
const record = (provider: "claude" | "codex" | "grok", owner: string, label: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({
  id: `${provider}/${owner}/${label}`,
  owner,
  provider,
  kind: "subscription",
  identity: `${provider}/${provider === "grok" ? `${owner}-` : ""}${label}`,
  email: label,
  directory: `/h/${label}`,
  status: "ready",
  ...extra,
});
const claudeOrder = (order: string[], disabled: string[] = []) => ({ accounts: { providers: { claude: { order: order.map((l) => `claude/${l}`), disabled: disabled.map((l) => `claude/${l}`) } } } });

interface Given {
  shared?: Partial<SharedSettings>;
  machines?: MachineView[];
  held?: Record<string, ReturnType<typeof holds>>;
  protocols?: Record<string, number>;
  protocol?: number;
}
const page = (accounts: AccountRecord[], { shared, machines = [machine("w4"), machine("w5")], held = {}, protocols = { w5: INSTALL_CLI_SINCE }, protocol = INSTALL_CLI_SINCE }: Given = {}) =>
  renderApp(withFleet(<SettingsAccountAccess {...pageProps({ state: { ...emptyState, synced: true, accounts, records: [], settings: settings(shared), held, protocols, protocol }, machines, here: "w4" })} />), "/settings/accounts/access");
const region = (name: string) => within(screen.getByRole("region", { name }));
const rows = (name: string) => region(name).getAllByRole("listitem");
const rowOf = (name: string, words: string) => within(rows(name).find((li) => li.textContent?.includes(words))!);
const buttons = (row: ReturnType<typeof within>) => [...row.queryAllByRole("button"), ...row.queryAllByRole("link")].map((b) => b.textContent);

describe("Account access", () => {
  it("goes back to the order of the accounts", async () => {
    await page([]);
    expect(screen.getByRole("heading", { level: 2 }).textContent).toBe("Account access");
    expect(screen.getByRole("link", { name: /Account priority/ }).getAttribute("href")).toBe("/settings/accounts");
  });

  it("adds an account from the button under the cards", async () => {
    await page([]);
    fireEvent.click(screen.getByRole("button", { name: "+ Add account" }));
    expect(await screen.findByRole("dialog", { name: "Sign in to Claude" })).toBeTruthy();
  });

  it("lists each Claude and Codex account in its order, with the disabled ones after the enabled of their provider", async () => {
    await page([record("claude", "w4", "home"), record("claude", "w4", "work"), record("claude", "w5", "work"), record("claude", "w4", "off"), record("codex", "w4", "team", { kind: "api_key", identity: "key/team" })], { shared: claudeOrder(["off", "work", "home"], ["off"]) });
    expect(rows("Claude and Codex").map((li) => within(li).getByTestId("access-account").textContent?.replace(/\s+/g, " "))).toEqual(["Claude / work", "Claude / home", "Claude / off", "Codex / team"]);
    expect(rows("Claude and Codex").map((li) => within(li).getByTestId("access-detail").textContent?.replace(/\s+/g, " "))).toEqual(["Sign-in · 2 machines", "Sign-in · 1 machine", "Sign-in · 1 machine", "API key · 1 machine"]);
    expect(rowOf("Claude and Codex", "work").getByLabelText("Drag to reorder")).toBeTruthy();
    expect(rowOf("Claude and Codex", "off").queryByLabelText("Drag to reorder")).toBeNull();
  });

  it("turns an account off and on with its switch, and the focus stays on it", async () => {
    const reads = mockFetch(json(200, {}));
    await page([record("claude", "w4", "work"), record("claude", "w4", "home")], { shared: claudeOrder(["work", "home"]) });
    const toggle = () => screen.getByRole("switch", { name: "Use Claude work" }) as HTMLInputElement;
    expect(toggle().checked).toBe(true);
    toggle().focus();
    fireEvent.click(toggle());
    await waitFor(() => expect(toggle().checked).toBe(false));
    expect(rows("Claude and Codex").map((li) => within(li).getByTestId("access-account").textContent?.replace(/\s+/g, " "))).toEqual(["Claude / home", "Claude / work"]);
    await waitFor(() => expect(document.activeElement).toBe(toggle()));
    expect(reads).toHaveLength(1);
    expect(reads[0]).toMatchObject({ url: "/api/accounts/disable", body: { provider: "claude", identity: "claude/work" } });
  });

  it("keeps an account on, and says why, when turning it off is refused", async () => {
    mockFetch(json(409, { error: "the coordinator is busy" }));
    await page([record("claude", "w4", "work")]);
    fireEvent.click(screen.getByRole("switch", { name: "Use Claude work" }));
    expect((await screen.findByRole("alert")).textContent).toBe("the coordinator is busy");
    expect((screen.getByRole("switch", { name: "Use Claude work" }) as HTMLInputElement).checked).toBe(true);
  });

  it("removes an account only after the confirmation", async () => {
    const reads = mockFetch(json(200, {}));
    await page([record("claude", "w4", "work")]);
    fireEvent.click(rowOf("Claude and Codex", "work").getByRole("button", { name: "Remove" }));
    const dialog = within(await screen.findByRole("alertdialog", { name: "Remove work?" }));
    expect(reads).toHaveLength(0);
    fireEvent.click(dialog.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(reads).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId("access-account")).toBeNull());
  });

  it("signs an account in on another machine, unless it is on each of them or off", async () => {
    await page([record("claude", "w4", "work"), record("claude", "w4", "both"), record("claude", "w5", "both"), record("claude", "w4", "off")], { shared: claudeOrder([], ["off"]) });
    expect(buttons(rowOf("Claude and Codex", "both"))).not.toContain("Sign in elsewhere");
    expect(buttons(rowOf("Claude and Codex", "off"))).not.toContain("Sign in elsewhere");
    fireEvent.click(rowOf("Claude and Codex", "work").getByRole("button", { name: "Sign in elsewhere" }));
    expect(await screen.findByTestId("add-account-modal")).toBeTruthy();
  });

  it("gives each Grok account its sign-in, in the words of its state, and Remove", async () => {
    await page([record("grok", "w4", "work"), record("grok", "w5", "home", { status: "signed_out" })]);
    expect(buttons(rowOf("Grok", "work"))).toEqual(["Remove", "Sign in again"]);
    expect(rowOf("Grok", "work").getByText(/name-w4/).textContent?.replace(/\s+/g, " ")).toBe("name-w4 · Signed in");
    expect(buttons(rowOf("Grok", "home"))).toEqual(["Remove", "Sign in"]);
    expect(region("Grok").queryByText("Prefer Work when available")).toBeNull();
  });

  it("says that a Grok machine runs an older Foundry in place of its buttons", async () => {
    await page([record("grok", "w5", "work")], { protocols: { w5: GROK_SINCE - 1 } });
    expect(buttons(rowOf("Grok", "work"))).toEqual([]);
    expect(rowOf("Grok", "work").getByText(/older Foundry/)).toBeTruthy();
  });

  it("gives each Antigravity machine nothing, Sign in or its settings", async () => {
    const agy = (signed_in?: boolean): AgentHeld => ({ provider: "antigravity", version: "1.6.4", signed_in });
    await page([], {
      machines: [machine("w4"), machine("w5"), machine("mac"), machine("bare"), machine("none")],
      held: { w4: holds(agy(true)), w5: holds(agy(false)), mac: holds({ provider: "codex" }), bare: holds({ provider: "codex" }) },
      protocols: { w5: INSTALL_CLI_SINCE, mac: INSTALL_CLI_SINCE, bare: INSTALL_CLI_SINCE - 1 },
    });
    const of = (id: string) => rowOf("Antigravity", `name-${id}`);
    expect(rows("Antigravity")).toHaveLength(4);
    expect(buttons(of("w4"))).toEqual([]);
    expect(of("w4").getByText("Signed in")).toBeTruthy();
    expect(buttons(of("w5"))).toEqual(["Sign in"]);
    expect(buttons(of("mac"))).toEqual(["Sign in"]);
    expect(of("bare").getByText("Not installed")).toBeTruthy();
    expect(of("bare").getByRole("link", { name: /Machine settings/ }).getAttribute("href")).toBe("/settings/machines/bare");
  });

  it.each([
    ["it is signed in", true, INSTALL_CLI_SINCE, [], []],
    ["it is signed out", false, INSTALL_CLI_SINCE, ["Sign in"], []],
    ["its sign-in is not known yet", undefined, INSTALL_CLI_SINCE, [], ["Machine settings →"]],
    ["it is signed in on an older Foundry", true, ANTIGRAVITY_SINCE - 1, [], []],
    ["it is signed out on an older Foundry", false, ANTIGRAVITY_SINCE - 1, [], ["Machine settings →"]],
    ["its sign-in is not known yet on an older Foundry", undefined, ANTIGRAVITY_SINCE - 1, [], ["Machine settings →"]],
  ] as const)("gives a machine with agy what the design says when %s", async (_, signed_in, w5, signIns, links) => {
    await page([], { machines: [machine("w5")], held: { w5: holds({ provider: "antigravity", version: "1.6.4", signed_in }) }, protocols: { w5 } });
    const row = rowOf("Antigravity", "name-w5");
    expect(row.queryAllByRole("button").map((b) => b.textContent)).toEqual(signIns);
    expect(row.queryAllByRole("link").map((link) => link.textContent)).toEqual(links);
    for (const link of row.queryAllByRole("link")) expect(link.getAttribute("href")).toBe("/settings/machines/w5");
  });

  it("holds the switch, the order and Remove while the coordinator is older, and says why", async () => {
    const reads = mockFetch();
    await page([record("claude", "w4", "work")], { machines: [machine("w4"), { ...machine("w5"), acting: true }], protocols: { w5: ACCOUNTS_SINCE - 1 } });
    expect(screen.getByText(`An account setting can be edited once the acting coordinator speaks protocol ${ACCOUNTS_SINCE}`)).toBeTruthy();
    const toggle = screen.getByRole("switch", { name: "Use Claude work" }) as HTMLInputElement;
    expect(toggle.disabled).toBe(true);
    fireEvent.click(rowOf("Claude and Codex", "work").getByRole("button", { name: "Remove" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(reads).toHaveLength(0);
  });

  it("holds the grips while the coordinator is older, and an arrow key on one sends nothing", async () => {
    const reads = mockFetch();
    await page([record("claude", "w4", "work"), record("claude", "w4", "home")], { shared: claudeOrder(["work", "home"]), machines: [machine("w4"), { ...machine("w5"), acting: true }], protocols: { w5: ACCOUNTS_SINCE - 1 } });
    const grips = screen.getAllByRole("button", { name: "Drag to reorder" });
    expect(grips.map((grip) => [grip.getAttribute("aria-disabled"), grip.getAttribute("draggable")])).toEqual([["true", "false"], ["true", "false"]]);
    fireEvent.keyDown(grips[1], { key: "ArrowUp" });
    expect(reads).toHaveLength(0);
  });

  it("turns an account off with Enter on its switch", async () => {
    const reads = mockFetch(json(200, {}));
    await page([record("claude", "w4", "work")]);
    fireEvent.keyDown(screen.getByRole("switch", { name: "Use Claude work" }), { key: "Enter" });
    await waitFor(() => expect(reads).toMatchObject([{ url: "/api/accounts/disable", body: { provider: "claude", identity: "claude/work" } }]));
  });

  it("lists the Grok accounts and the Antigravity machines in the coordinator's order", async () => {
    const agy: AgentHeld = { provider: "antigravity", signed_in: true };
    await page([record("grok", "w4", "one"), record("grok", "w5", "two")], { machines: [machine("w4", { rank: 1 }), machine("w5", { rank: 0 })], held: { w4: holds(agy), w5: holds(agy) } });
    expect(rows("Grok").map((li) => /name-w\d/.exec(li.textContent ?? "")?.[0])).toEqual(["name-w5", "name-w4"]);
    expect(rows("Antigravity").map((li) => /name-w\d/.exec(li.textContent ?? "")?.[0])).toEqual(["name-w5", "name-w4"]);
  });

  it("removes a Grok account while the acting coordinator is older, for its machine does the removal", async () => {
    const reads = mockFetch(json(200, {}));
    await page([record("grok", "w4", "work")], { machines: [machine("w4"), machine("w5", { acting: true })], protocols: { w5: ACCOUNTS_SINCE - 1 } });
    fireEvent.click(rowOf("Grok", "work").getByRole("button", { name: "Remove" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: /Remove/ }));
    await waitFor(() => expect(reads).toMatchObject([{ url: `/api/machines/w4/accounts/${encodeURIComponent("grok/w4/work")}/remove`, method: "POST" }]));
  });

  describe("the order on the access page", () => {
    const two = () => page([record("claude", "w4", "work"), record("claude", "w4", "home")], { shared: claudeOrder(["work", "home"]) });
    const grip = (at: number) => within(rows("Claude and Codex")[at]).getByLabelText("Drag to reorder");
    const swapped = { url: "/api/accounts/order", method: "POST", body: { provider: "claude", order: ["claude/home", "claude/work"] } };

    it("moves an account up with the arrow key, in one request", async () => {
      const reads = mockFetch(json(200, {}));
      await two();
      fireEvent.keyDown(grip(1), { key: "ArrowUp" });
      await waitFor(() => expect(reads).toEqual([swapped]));
    });

    it("moves an account dropped on another, in one request", async () => {
      const reads = mockFetch(json(200, {}));
      await two();
      const [first, second] = rows("Claude and Codex");
      fireEvent.dragStart(grip(0));
      fireEvent.dragEnter(second);
      fireEvent.dragOver(second);
      fireEvent.drop(second);
      fireEvent.dragEnd(first);
      await waitFor(() => expect(reads).toEqual([swapped]));
    });
  });
});
