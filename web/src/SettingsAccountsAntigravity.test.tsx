import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyState, type MachineView } from "./fleet";
import { ANTIGRAVITY_SINCE, INSTALL_CLI_SINCE } from "./generated/limits";
import type { AgentHeld } from "./generated/wire";
import { SettingsAccounts } from "./SettingsAccounts";
import { settings } from "./test-fixtures";
import { endTest, fakeDaemon, FakeSocket, json, pageProps, renderApp, withFleet, type Routes } from "./test-utils";

const opened = vi.hoisted(() => ({ antigravity: true }));
vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  get ANTIGRAVITY_OPEN() {
    return opened.antigravity;
  },
}));
vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ id, machine, onEnded }: { id: string; machine: string; onEnded: () => void }) => (
    <button type="button" onClick={onEnded}>{`terminal ${id} on ${machine}`}</button>
  ),
}));

beforeEach(() => FakeSocket.install());
async function endThisTest() {
  await endTest();
  opened.antigravity = true;
}
afterEach(endThisTest);

const HELP = "Each machine uses the one Google account that Antigravity is signed in to there. To change it, run /logout in an Antigravity session, then sign in again.";
const machine = (id: string): MachineView => ({ id, name: `name-${id}`, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
const holds = (...agents: AgentHeld[]) => ({ logins: [], skill: false, default: null, gateway: null, vims: null, agents });
const agy = (signed_in?: boolean): AgentHeld => ({ provider: "antigravity", version: "1.6.4", models: [{ model: "gemini-4-neon-low" }], signed_in });

function page(protocols: Record<string, number> = { w5: ANTIGRAVITY_SINCE, mac: ANTIGRAVITY_SINCE, bare: ANTIGRAVITY_SINCE }, w4SignedIn = true, offline: string[] = []) {
  const state = {
    ...emptyState,
    synced: true,
    accounts: [],
    records: [],
    settings: settings({}),
    held: { w4: holds(agy(w4SignedIn)), w5: holds(agy(false)), mac: holds(agy()), bare: holds({ provider: "codex" }) },
    protocol: ANTIGRAVITY_SINCE,
    protocols,
  };
  return renderApp(withFleet(<SettingsAccounts {...pageProps({ state, machines: ["w4", "w5", "mac", "bare"].map((id) => ({ ...machine(id), status: offline.includes(id) ? ("offline" as const) : ("online" as const) })), here: "w4" })} />), "/settings/accounts");
}
const section = () => screen.findByRole("region", { name: "Antigravity" });
const rowOf = async (id: string) => within(await section()).getAllByRole("listitem").find((row) => row.textContent?.startsWith(`name-${id}`))!;

const START = "POST /api/machines/w5/accounts/sign-in";
const ASK = "POST /api/machines/w5/accounts/sign-in/s1";
const CANCEL = "POST /api/machines/w5/accounts/sign-in/s1/cancel";
const w5Cancel = { url: "/api/machines/w5/accounts/sign-in/s1/cancel", method: "POST", body: undefined };
const started = () => json(200, { sign_in: "s1", terminal: "t1" });
const answering = (routes: Routes = {}) => fakeDaemon({ [START]: started, [ASK]: () => json(200, { state: "pending" }), [CANCEL]: () => json(200, {}), ...routes });
const signIn = async () => fireEvent.click(within(await rowOf("w5")).getByRole("button", { name: "Sign in" }));
const ends = (reads: { url: string }[]) => reads.filter((c) => /\/(cancel|close)$/.test(c.url));

describe("Settings, AI accounts, before Antigravity opens", () => {
  it("shows nothing of it", async () => {
    opened.antigravity = false;
    await page();
    await screen.findByRole("heading", { level: 3, name: "Codex" });
    expect(document.body.textContent).not.toMatch(/antigravity/i);
  });
});

describe("Settings, AI accounts, Antigravity", () => {
  it("has a row for each machine with agy, and its help", async () => {
    await page();
    const shown = await section();
    expect(within(shown).getByRole("heading", { level: 3 }).textContent).toBe("Antigravity");
    expect(within(shown).getAllByRole("listitem").map((row) => row.textContent)).toEqual(["name-w4Signed in", "name-w5Signed outSign in", "name-macNot known yet"]);
    const help = [...shown.querySelectorAll("p")].find((p) => p.textContent === HELP);
    expect(help?.querySelector("code")?.textContent).toBe("/logout");
  });

  it("has no control but Sign in", async () => {
    await page();
    const shown = within(await section());
    expect(shown.getAllByRole("button").map((b) => b.textContent)).toEqual(["Sign in"]);
    expect(shown.queryByRole("textbox")).toBeNull();
  });

  it("says a machine below the protocol runs an older Foundry, with no Sign in", async () => {
    await page({ w5: ANTIGRAVITY_SINCE - 1, mac: ANTIGRAVITY_SINCE, bare: ANTIGRAVITY_SINCE });
    const row = await rowOf("w5");
    expect(row.textContent).toContain("name-w5 runs an older Foundry, which cannot run Antigravity. Update it first.");
    expect(within(row).queryByRole("button")).toBeNull();
  });
});

describe("Settings, AI accounts, an agy that has not been read yet", () => {
  it("has a row that says it is not known yet, with no button", async () => {
    const state = {
      ...emptyState,
      synced: true,
      accounts: [],
      records: [],
      settings: settings({}),
      held: { w4: { ...holds({ provider: "codex" }), unread_agents: ["antigravity" as const] } },
      protocol: INSTALL_CLI_SINCE,
      protocols: {},
    };
    await renderApp(withFleet(<SettingsAccounts {...pageProps({ state, machines: [machine("w4")], here: "w4" })} />), "/settings/accounts");
    const row = await rowOf("w4");
    expect(row.textContent).toBe("name-w4Not known yet");
    expect(within(row).queryByRole("button")).toBeNull();
  });
});

describe("Settings, AI accounts, Antigravity on a machine without agy", () => {
  const since = (bare: number) => ({ w5: ANTIGRAVITY_SINCE, mac: ANTIGRAVITY_SINCE, bare });
  const names = async () => within(await section()).getAllByRole("listitem").map((row) => row.textContent);

  it("has a row that signs in there", async () => {
    const { reads } = answering({
      "POST /api/machines/bare/accounts/sign-in": started,
      "POST /api/machines/bare/accounts/sign-in/s1": () => json(200, { state: "pending" }),
      "POST /api/machines/bare/accounts/sign-in/s1/cancel": () => json(200, {}),
    });
    await page(since(INSTALL_CLI_SINCE));
    expect(await names()).toEqual(["name-w4Signed in", "name-w5Signed outSign in", "name-macNot known yet", "name-bareNot installedSign in"]);
    fireEvent.click(within(await rowOf("bare")).getByRole("button", { name: "Sign in" }));
    const terminal = within(await screen.findByTestId("sign-in-terminal-modal"));
    expect(terminal.getByText("terminal t1 on bare")).toBeDefined();
    expect(reads.filter((c) => c.url.endsWith("/sign-in")).map((c) => [c.url, c.body])).toEqual([["/api/machines/bare/accounts/sign-in", { provider: "antigravity" }]]);
    fireEvent.click(terminal.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(ends(reads).map((c) => c.url)).toEqual(["/api/machines/bare/accounts/sign-in/s1/cancel"]));
  });

  it.each([
    ["it runs an older Foundry", since(INSTALL_CLI_SINCE - 1), []],
    ["it is offline", since(INSTALL_CLI_SINCE), ["bare"]],
  ] as const)("has no row while %s", async (_, protocols, offline) => {
    await page(protocols, true, [...offline]);
    expect(await names()).toEqual(["name-w4Signed in", "name-w5Signed outSign in", "name-macNot known yet"]);
  });

  it("shows nothing before Antigravity opens", async () => {
    opened.antigravity = false;
    await page(since(INSTALL_CLI_SINCE));
    await screen.findByRole("heading", { level: 3, name: "Codex" });
    expect(document.body.textContent).not.toMatch(/antigravity|not installed/i);
  });
});

describe("the Antigravity sign-in", () => {
  it("shows the terminal and what to do, then the outcome", async () => {
    let state = "pending";
    const { reads } = answering({ [ASK]: () => json(200, { state }) });
    await page();
    await signIn();
    const dialog = await screen.findByTestId("sign-in-terminal-modal");
    expect(within(dialog).getByText("terminal t1 on w5")).toBeDefined();
    const words = [...dialog.querySelectorAll("p")].find((p) => p.textContent === "Sign in, finish the setup, then type /exit.");
    expect(words?.querySelector("code")?.textContent).toBe("/exit");
    expect(reads.filter((c) => c.url.endsWith("/sign-in")).map((c) => c.body)).toEqual([{ provider: "antigravity" }]);
    state = "machine_signed_in";
    fireEvent.click(within(dialog).getByText("terminal t1 on w5"));
    const done = await screen.findByTestId("signed-in-modal");
    expect(done.textContent).toContain("Antigravity is signed in on name-w5.");
    fireEvent.click(within(done).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(ends(reads)).toEqual([]);
  });

  it("ends the terminal when the dialog is closed", async () => {
    const { reads } = answering();
    await page();
    await signIn();
    const dialog = await screen.findByTestId("sign-in-terminal-modal");
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(ends(reads)).toEqual([w5Cancel]));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("ends one on the machine that serves the page in the same way", async () => {
    const { reads } = answering({
      "POST /api/machines/w4/accounts/sign-in": started,
      "POST /api/machines/w4/accounts/sign-in/s1": () => json(200, { state: "pending" }),
      "POST /api/machines/w4/accounts/sign-in/s1/cancel": () => json(200, {}),
    });
    await page(undefined, false);
    fireEvent.click(within(await rowOf("w4")).getByRole("button", { name: "Sign in" }));
    fireEvent.click(within(await screen.findByTestId("sign-in-terminal-modal")).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(ends(reads)).toEqual([{ ...w5Cancel, url: "/api/machines/w4/accounts/sign-in/s1/cancel" }]));
  });

  it("asks again when the machine could not be reached", async () => {
    let status = 503;
    const { reads } = answering({ [CANCEL]: () => json(status, { error: "w5 is not reachable." }) });
    await page();
    await signIn();
    fireEvent.click(within(await screen.findByTestId("sign-in-terminal-modal")).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(ends(reads)).toEqual([w5Cancel]));
    status = 200;
    await waitFor(() => expect(ends(reads)).toEqual([w5Cancel, w5Cancel]), { timeout: 5000 });
  });

  it("ends a terminal that starts after the dialog was closed", async () => {
    let answer: (response: Response) => void = () => undefined;
    const { reads } = answering({ [START]: () => new Promise<Response>((done) => (answer = done)) });
    await page();
    await signIn();
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(ends(reads)).toEqual([]);
    answer(started());
    await waitFor(() => expect(ends(reads)).toEqual([w5Cancel]));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps the sign-in that is open when an earlier one starts late, and ends only the earlier one", async () => {
    let answer: (response: Response) => void = () => undefined;
    const { reads } = answering({
      [START]: () => new Promise<Response>((done) => (answer = done)),
      "POST /api/machines/w4/accounts/sign-in": () => json(200, { sign_in: "s2", terminal: "t2" }),
      "POST /api/machines/w4/accounts/sign-in/s2": () => json(200, { state: "pending" }),
      "POST /api/machines/w4/accounts/sign-in/s2/cancel": () => json(200, {}),
    });
    await page(undefined, false);
    await signIn();
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(within(await rowOf("w4")).getByRole("button", { name: "Sign in" }));
    expect(await screen.findByText("terminal t2 on w4")).toBeDefined();
    answer(started());
    await waitFor(() => expect(ends(reads)).toEqual([w5Cancel]));
    expect(within(screen.getByTestId("sign-in-terminal-modal")).getByText("terminal t2 on w4")).toBeDefined();
    expect(screen.queryByText(/terminal t1/)).toBeNull();
  });

  it("ends the terminal when the page goes away under the dialog", async () => {
    const { reads } = answering();
    const view = await page();
    await signIn();
    await screen.findByTestId("sign-in-terminal-modal");
    expect(ends(reads)).toEqual([]);
    view.unmount();
    await waitFor(() => expect(ends(reads)).toEqual([w5Cancel]));
  });

  it("ends a terminal that starts after the page went away", async () => {
    let answer: (response: Response) => void = () => undefined;
    const { reads } = answering({ [START]: () => new Promise<Response>((done) => (answer = done)) });
    const view = await page();
    await signIn();
    await screen.findByRole("dialog");
    view.unmount();
    answer(started());
    await waitFor(() => expect(ends(reads)).toEqual([w5Cancel]));
  });

  it("leaves a finished sign-in alone when the page goes away", async () => {
    const { reads } = answering({ [ASK]: () => json(200, { state: "machine_signed_in" }) });
    const view = await page();
    await signIn();
    await screen.findByTestId("signed-in-modal");
    view.unmount();
    await new Promise((done) => setTimeout(done, 20));
    expect(ends(reads)).toEqual([]);
  });

  it("shows why a sign-in did not start, and starts again", async () => {
    let refuse = true;
    const { reads } = answering({ [START]: () => (refuse ? json(409, { error: "Another sign-in is open." }) : started()) });
    await page();
    await signIn();
    const dialog = await screen.findByRole("dialog");
    expect((await within(dialog).findByRole("alert")).textContent).toBe("Another sign-in is open.");
    refuse = false;
    fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(ends(reads)).toEqual([]);
    await signIn();
    expect(await screen.findByTestId("sign-in-terminal-modal")).toBeDefined();
  });

  it("shows the reason a sign-in failed", async () => {
    answering({ [ASK]: () => json(200, { state: "failed", reason: "Antigravity is still signed out." }) });
    await page();
    await signIn();
    expect((await screen.findByTestId("sign-in-failed-modal")).textContent).toContain("Antigravity is still signed out.");
  });

  it("sends no cancel to the next test's daemon when it is still open as its test ends", async () => {
    const { reads } = answering();
    await page();
    await signIn();
    await screen.findByTestId("sign-in-terminal-modal");
    await endThisTest();
    vi.useFakeTimers();
    cleanup();
    await vi.advanceTimersByTimeAsync(500);
    const next = answering();
    await vi.advanceTimersByTimeAsync(60_000);
    expect(ends(next.reads)).toEqual([]);
    expect(ends(reads)).toEqual([w5Cancel]);
  });
});
