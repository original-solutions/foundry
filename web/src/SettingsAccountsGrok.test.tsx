import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyState, type MachineView } from "./fleet";
import { GROK_SINCE, INSTALL_CLI_SINCE, INSTALL_GROK_SINCE } from "./generated/limits";
import type { AccountRecord, AgentHeld } from "./generated/wire";
import { SettingsAccounts } from "./SettingsAccounts";
import { settings } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, pageProps, renderApp, withFleet, type Routes } from "./test-utils";

const opened = vi.hoisted(() => ({ grok: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  get GROK_OPEN() {
    return opened.grok;
  },
}));
vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, machine, onEnded }: { id: string; machine: string; onEnded: () => void }) => (
    <button type="button" onClick={onEnded}>{`terminal ${id} on ${machine}`}</button>
  ),
}));

beforeEach(() => FakeSocket.install());
afterEach(async () => {
  await endTest();
  opened.grok = true;
});

const HELP = "A Grok plan runs the sessions you start on this machine, and council seats set to Grok, which start on their own. Use your own plan: xAI does not allow an account to be shared.";
const machine = (id: string): MachineView => ({ id, name: `name-${id}`, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
const holds = (...agents: AgentHeld[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents });
const grok: AgentHeld = { provider: "grok", version: "1.0.116" };
const grokAccount = (owner: string, label: string, extra: Partial<AccountRecord> = {}): AccountRecord => ({ id: `${owner}/${label}`, owner, provider: "grok", kind: "subscription", identity: `grok/${owner}-${label}`, email: label, directory: `/h/${label}`, status: "ready", ...extra });
const held = [grokAccount("w5", "work", { status: "signed_out" }), grokAccount("w4", "work"), grokAccount("w4", "Home", { status: "failed" }), grokAccount("w4", "gone", { removed: true })];

let sync: (accounts: AccountRecord[]) => void;

function Page({ accounts: first, w5, bare, offline }: { accounts: AccountRecord[]; w5: number; bare: number; offline: string[] }) {
  const [accounts, setAccounts] = useState(first);
  useEffect(() => {
    sync = setAccounts;
  }, []);
  const state = {
    ...emptyState,
    synced: true,
    accounts,
    records: [],
    settings: settings({}),
    held: { w4: holds(grok), w5: holds(grok), bare: holds() },
    protocol: GROK_SINCE,
    protocols: { w5, bare },
  };
  const machines = ["w4", "w5", "bare"].map((id) => ({ ...machine(id), ...(offline.includes(id) ? { status: "offline" as const } : {}) }));
  return withFleet(<SettingsAccounts {...pageProps({ state, machines, here: "w4" })} />);
}
const page = ({ accounts = held, w5 = GROK_SINCE, bare = GROK_SINCE, offline = [] }: { accounts?: AccountRecord[]; w5?: number; bare?: number; offline?: string[] } = {}) => renderApp(<Page accounts={accounts} w5={w5} bare={bare} offline={offline} />, "/settings/accounts");
const section = async () => within(await screen.findByRole("region", { name: "Grok" }));
const rows = async () => (await section()).getAllByRole("listitem");
const rowOf = async (words: string) => within((await rows()).find((row) => row.textContent?.startsWith(words))!);
const removeRow = async (words: string) => {
  fireEvent.click((await rowOf(words)).getByRole("button", { name: "Remove" }));
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
};
const posts = (reads: { url: string; method: string; body?: unknown }[]) => reads.filter((c) => c.method === "POST").map(({ url, body }) => ({ url, body }));

const SIGN_IN = "POST /api/machines/w5/accounts/sign-in";
const signingIn = (routes: Routes = {}) => fakeDaemon({ [SIGN_IN]: () => json(200, { sign_in: "s1", terminal: "t1" }), [`${SIGN_IN}/s1`]: () => json(200, { state: "pending" }), [`${SIGN_IN}/s1/cancel`]: () => json(200, {}), ...routes });
const modal = async () => within(await screen.findByTestId("add-account-modal"));
async function adding() {
  fireEvent.click(await screen.findByRole("button", { name: "Add account" }));
  const add = await modal();
  fireEvent.click(add.getByRole("radio", { name: "Grok" }));
  return add;
}

describe("Settings, AI accounts, before Grok opens", () => {
  it("shows nothing of it, on the page or in Add account", async () => {
    opened.grok = false;
    await page();
    await screen.findByRole("heading", { level: 3, name: "Codex" });
    fireEvent.click(screen.getByRole("button", { name: "Add account" }));
    await modal();
    expect(document.body.textContent).not.toMatch(/grok/i);
  });
});

describe("Settings, AI accounts, Grok", () => {
  it("has one row for each account and machine, by label, with its status", async () => {
    await page();
    expect((await section()).getByRole("heading", { level: 3 }).textContent).toBe("Grok");
    expect((await rows()).map((row) => row.textContent)).toEqual([
      "Homename-w4FailedSign in againRemove",
      "workname-w4ReadySign in againRemove",
      "workname-w5Signed outSign in againRemove",
    ]);
  });

  it("has no control but Sign in again and Remove", async () => {
    await page();
    expect(new Set((await section()).getAllByRole("button").map((b) => b.textContent))).toEqual(new Set(["Sign in again", "Remove"]));
    for (const row of await rows()) expect(row.getAttribute("draggable")).toBeNull();
  });

  it("says so where no machine has an account", async () => {
    await page({ accounts: [] });
    expect((await section()).queryByRole("listitem")).toBeNull();
    expect((await section()).getByText("No Grok accounts")).toBeDefined();
  });

  it("says a machine below the protocol runs an older Foundry, with nothing to press", async () => {
    await page({ w5: GROK_SINCE - 1 });
    const row = await rowOf("workname-w5");
    expect(row.getByText("name-w5 runs an older Foundry, which cannot run Grok. Update it first.")).toBeDefined();
    expect(row.queryByRole("button")).toBeNull();
  });

  it("removes one account on its own machine, by its record", async () => {
    const { reads } = fakeDaemon({ "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => json(200, {}) });
    await page();
    fireEvent.click((await rowOf("workname-w5")).getByRole("button", { name: "Remove" }));
    const ask = await screen.findByRole("alertdialog");
    expect(ask.textContent).toContain("Remove work?");
    expect(ask.textContent).toContain("Its folder on name-w5 stays, with its sign-in and conversations. Running sessions are not touched.");
    expect(posts(reads)).toEqual([]);
    fireEvent.click(within(ask).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(posts(reads)).toEqual([{ url: "/api/machines/w5/accounts/w5%2Fwork/remove", body: undefined }]));
  });

  it("says why a Remove was refused", async () => {
    fakeDaemon({ "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => json(404, { error: "name-w5 holds no such account" }) });
    await page();
    fireEvent.click((await rowOf("workname-w5")).getByRole("button", { name: "Remove" }));
    fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Remove" }));
    expect(await (await section()).findByText(/name-w5 holds no such account/)).toBeDefined();
  });

  it("says why a Remove was refused in its own row, with another under way", async () => {
    let refuse: (answer: Response) => void = () => {};
    const { reads } = fakeDaemon({
      "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => new Promise<Response>((answer) => (refuse = answer)),
      "POST /api/machines/w4/accounts/w4%2FHome/remove": () => json(200, {}),
    });
    await page();
    await removeRow("workname-w5");
    await removeRow("Homename-w4");
    await waitFor(() => expect(posts(reads)).toHaveLength(2));
    refuse(json(404, { error: "name-w5 holds no such account" }));
    expect((await (await rowOf("workname-w5")).findByRole("alert")).textContent).toContain("name-w5 holds no such account");
    expect((await section()).getAllByRole("alert")).toHaveLength(1);
  });

  it("puts the keyboard on Add account once a removed account leaves the list", async () => {
    const { reads } = fakeDaemon({ "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => json(200, {}) });
    await page();
    await removeRow("workname-w5");
    await waitFor(() => expect(posts(reads)).toHaveLength(1));
    act(() => sync(held.filter((account) => account.id !== "w5/work")));
    expect(await rows()).toHaveLength(2);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add account" })));
  });

  it("does not move the keyboard for an account whose Remove was refused", async () => {
    fakeDaemon({ "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => json(404, { error: "name-w5 holds no such account" }) });
    await page();
    await removeRow("workname-w5");
    await (await section()).findByRole("alert");
    act(() => sync(held.filter((account) => account.id !== "w5/work")));
    expect(await rows()).toHaveLength(2);
    expect(document.activeElement).toBe(document.body);
  });

  it("leaves the keyboard where the person moved it", async () => {
    const { reads } = fakeDaemon({ "POST /api/machines/w5/accounts/w5%2Fwork/remove": () => json(200, {}) });
    await page();
    await removeRow("workname-w5");
    await waitFor(() => expect(posts(reads)).toHaveLength(1));
    const other = (await rowOf("Homename-w4")).getByRole("button", { name: "Sign in again" });
    other.focus();
    act(() => sync(held.filter((account) => account.id !== "w5/work")));
    expect(await rows()).toHaveLength(2);
    expect(document.activeElement).toBe(other);
  });

  it("signs in again on the row's machine with the row's label", async () => {
    const { reads } = signingIn();
    await page();
    fireEvent.click((await rowOf("workname-w5")).getByRole("button", { name: "Sign in again" }));
    const again = await modal();
    expect(again.getByText("Sign in as work")).toBeDefined();
    expect(again.getByRole("radio", { name: "name-w5" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(again.getByRole("button", { name: "Open sign-in terminal" }));
    expect(within(await screen.findByTestId("sign-in-terminal-modal")).getByText("terminal t1 on w5")).toBeDefined();
    expect(posts(reads).filter((c) => c.url.endsWith("/sign-in"))).toEqual([{ url: "/api/machines/w5/accounts/sign-in", body: { provider: "grok", label: "work" } }]);
  });

  it("offers no machine but the row's to sign in again", async () => {
    await page();
    fireEvent.click((await rowOf("workname-w5")).getByRole("button", { name: "Sign in again" }));
    expect((await modal()).getAllByRole("radio").map((radio) => radio.getAttribute("aria-label") ?? radio.textContent)).toEqual([expect.stringContaining("name-w5")]);
  });

  it("does not sign in on another machine while the row's is offline", async () => {
    const { reads } = signingIn();
    await page({ offline: ["w5", "bare"] });
    fireEvent.click((await rowOf("workname-w5")).getByRole("button", { name: "Sign in again" }));
    const again = await modal();
    expect(again.queryByRole("radio", { name: "name-w4" })).toBeNull();
    expect(again.getByRole("radio", { name: "name-w5" }).hasAttribute("disabled")).toBe(true);
    for (const name of ["Open sign-in terminal", "Sign in with a device code"]) {
      const button = again.getByRole<HTMLButtonElement>("button", { name });
      expect(button.disabled).toBe(true);
      expect(button.title).toBe("Pick a machine to sign in on");
      fireEvent.click(button);
    }
    expect(posts(reads)).toEqual([]);
  });
});

describe("Add account for Grok", () => {
  it("takes a label and a machine, with the help and no key form", async () => {
    await page();
    const add = await adding();
    expect(add.getByText(HELP)).toBeDefined();
    expect(add.getAllByRole("textbox")).toHaveLength(1);
    expect(add.getByRole("textbox", { name: "Label" })).toBeDefined();
    expect(add.queryByRole("radiogroup", { name: "Account type" })).toBeNull();
    expect(add.queryByText(/API key|OpenAI|codex login/i)).toBeNull();
  });

  it("keeps the sign-in form after an API key was being added for another provider", async () => {
    await page();
    fireEvent.click(await screen.findByRole("button", { name: "Add account" }));
    const add = await modal();
    fireEvent.click(add.getByRole("radio", { name: "API key" }));
    fireEvent.click(add.getByRole("radio", { name: "Grok" }));
    expect(add.getByRole("button", { name: "Open sign-in terminal" })).toBeDefined();
  });

  it.each([
    ["Open sign-in terminal", { provider: "grok", label: "lab" }],
    ["Sign in with a device code", { provider: "grok", label: "lab", device_auth: true }],
  ])("%s sends the label to the machine picked", async (button, body) => {
    const { reads } = signingIn();
    await page();
    const add = await adding();
    fireEvent.click(add.getByRole("radio", { name: "name-w5" }));
    fireEvent.click(add.getByRole("button", { name: button }));
    expect(posts(reads)).toEqual([]);
    fireEvent.change(add.getByRole("textbox", { name: "Label" }), { target: { value: " lab " } });
    fireEvent.click(add.getByRole("button", { name: button }));
    await screen.findByTestId("sign-in-terminal-modal");
    expect(posts(reads).filter((c) => c.url.endsWith("/sign-in"))).toEqual([{ url: "/api/machines/w5/accounts/sign-in", body }]);
  });

  it("does not offer a machine without Grok or with an older Foundry", async () => {
    await page({ w5: GROK_SINCE - 1 });
    const add = await adding();
    const bare = add.getByRole("radio", { name: "name-bare" });
    expect(bare.hasAttribute("disabled")).toBe(true);
    expect(bare.textContent).toContain("Grok not installed");
    const older = add.getByRole("radio", { name: "name-w5" });
    expect(older.hasAttribute("disabled")).toBe(true);
    expect(add.getByText("name-w5 runs an older Foundry, which cannot run Grok. Update it first.")).toBeDefined();
  });

  it("does not offer to install Grok on a machine that installs other CLIs", async () => {
    await page({ bare: INSTALL_CLI_SINCE });
    const bare = (await adding()).getByRole("radio", { name: "name-bare" });
    expect(bare.hasAttribute("disabled")).toBe(true);
    expect(bare.textContent).toContain("Grok not installed");
  });
});

describe("Grok on a machine that installs it", () => {
  const BARE = "POST /api/machines/bare/accounts/sign-in";
  const signingInThere = () => signingIn({ [BARE]: () => json(200, { sign_in: "s1", terminal: "t1" }), [`${BARE}/s1`]: () => json(200, { state: "pending" }), [`${BARE}/s1/cancel`]: () => json(200, {}) });

  it.each([
    ["Open sign-in terminal", { provider: "grok", label: "lab" }],
    ["Sign in with a device code", { provider: "grok", label: "lab", device_auth: true }],
  ])("says so in Add account, and %s starts there", async (button, body) => {
    const { reads } = signingInThere();
    await page({ bare: INSTALL_GROK_SINCE });
    const add = await adding();
    const bare = add.getByRole<HTMLButtonElement>("radio", { name: "name-bare" });
    expect([bare.textContent, bare.disabled]).toEqual(["name-bareonline, installs Grok", false]);
    expect(add.getByRole("radio", { name: "name-w5" }).textContent).toBe("name-w5online");
    fireEvent.click(bare);
    fireEvent.change(add.getByRole("textbox", { name: "Label" }), { target: { value: "lab" } });
    fireEvent.click(add.getByRole("button", { name: button }));
    await screen.findByTestId("sign-in-terminal-modal");
    expect(posts(reads).filter((c) => c.url.endsWith("/sign-in"))).toEqual([{ url: "/api/machines/bare/accounts/sign-in", body }]);
  });

  it("cannot be picked one protocol below, and reads Grok not installed", async () => {
    await page({ bare: INSTALL_GROK_SINCE - 1 });
    const bare = (await adding()).getByRole<HTMLButtonElement>("radio", { name: "name-bare" });
    expect([bare.textContent, bare.disabled]).toEqual(["name-bareGrok not installed", true]);
  });

  it("is where Sign in again starts for an account there", async () => {
    const { reads } = signingInThere();
    await page({ accounts: [grokAccount("bare", "work", { status: "signed_out" })], bare: INSTALL_GROK_SINCE });
    fireEvent.click((await rowOf("workname-bare")).getByRole("button", { name: "Sign in again" }));
    const again = await modal();
    const bare = again.getByRole("radio", { name: "name-bare" });
    expect([bare.textContent, bare.getAttribute("aria-checked")]).toEqual(["name-bareonline, installs Grok", "true"]);
    fireEvent.click(again.getByRole("button", { name: "Open sign-in terminal" }));
    await screen.findByTestId("sign-in-terminal-modal");
    expect(posts(reads).filter((c) => c.url.endsWith("/sign-in"))).toEqual([{ url: "/api/machines/bare/accounts/sign-in", body: { provider: "grok", label: "work" } }]);
  });
});

describe("Closing a Grok sign-in", () => {
  const cancels = (reads: Parameters<typeof posts>[0]) => posts(reads).filter((c) => c.url.endsWith("/cancel"));
  const one = [{ url: "/api/machines/w5/accounts/sign-in/s1/cancel", body: undefined }];
  const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 50)));
  const terminal = async () => within(await screen.findByTestId("sign-in-terminal-modal"));
  async function start() {
    const add = await adding();
    fireEvent.click(add.getByRole("radio", { name: "name-w5" }));
    fireEvent.change(add.getByRole("textbox", { name: "Label" }), { target: { value: "lab" } });
    fireEvent.click(add.getByRole("button", { name: "Open sign-in terminal" }));
    return add;
  }

  it("cancels it once while it is pending", async () => {
    const { reads } = signingIn();
    await page();
    await start();
    fireEvent.click((await terminal()).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(cancels(reads)).toEqual(one));
    await settle();
    expect(cancels(reads)).toEqual(one);
  });

  it.each([
    ["signed-in-modal", { state: "signed_in", email: "lab", plan: {} }],
    ["sign-in-failed-modal", { state: "failed", reason: "not logged in" }],
  ])("cancels nothing once it shows %s", async (result, outcome) => {
    const { reads } = signingIn({ [`${SIGN_IN}/s1`]: () => json(200, outcome) });
    await page();
    await start();
    fireEvent.click(within(await screen.findByTestId(result)).getByRole("button", { name: "Done" }));
    await settle();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(cancels(reads)).toEqual([]);
  });

  it("cancels nothing when the page goes after the terminal ended, while the machine checks the sign-in", async () => {
    const { reads } = signingIn();
    const view = await page();
    await start();
    const shown = await terminal();
    fireEvent.click(shown.getByRole("button", { name: "terminal t1 on w5" }));
    expect(shown.getByText("Checking the sign-in on name-w5.")).toBeDefined();
    view.unmount();
    await settle();
    expect(cancels(reads)).toEqual([]);
  });

  it("cancels the next sign-in after one whose terminal ended", async () => {
    let started = 0;
    const { reads } = signingIn({
      [SIGN_IN]: () => json(200, { sign_in: `s${++started}`, terminal: `t${started}` }),
      [`${SIGN_IN}/s1`]: () => json(200, { state: "failed", reason: "not logged in" }),
      [`${SIGN_IN}/s2`]: () => json(200, { state: "pending" }),
      [`${SIGN_IN}/s2/cancel`]: () => json(200, {}),
    });
    await page();
    await start();
    fireEvent.click((await terminal()).getByRole("button", { name: "terminal t1 on w5" }));
    fireEvent.click(within(await screen.findByTestId("sign-in-failed-modal")).getByRole("button", { name: "Done" }));
    await start();
    fireEvent.click((await terminal()).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(cancels(reads).map((c) => c.url)).toEqual(["/api/machines/w5/accounts/sign-in/s2/cancel"]));
  });

  it("cancels it once when the page goes while its terminal runs", async () => {
    const { reads } = signingIn();
    const view = await page();
    await start();
    await terminal();
    view.unmount();
    await waitFor(() => expect(cancels(reads)).toEqual(one));
  });

  it("cancels a start answered after the dialog closed, and opens on the form again", async () => {
    let answer: (response: Response) => void = () => {};
    const { reads } = signingIn({ [SIGN_IN]: () => new Promise<Response>((done) => (answer = done)) });
    await page();
    const add = await start();
    await waitFor(() => expect(posts(reads)).toHaveLength(1));
    fireEvent.click(add.getByRole("button", { name: "Cancel" }));
    expect(cancels(reads)).toEqual([]);
    await act(async () => answer(json(200, { sign_in: "s1", terminal: "t1" })));
    await waitFor(() => expect(cancels(reads)).toEqual(one));
    expect((await adding()).getByRole("button", { name: "Open sign-in terminal" })).toBeDefined();
    expect(screen.queryByTestId("sign-in-terminal-modal")).toBeNull();
  });
});
