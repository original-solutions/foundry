import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { emptyState, type MachineView } from "./fleet";
import type { MachineSample } from "./api";
import { SettingsAccounts } from "./SettingsAccounts";
import { settings } from "./test-fixtures";
import { accountField, accountOption, accountOptions, endTest, fakeDaemon, FakeSocket, isOff, isPicked, json, pageProps, renderApp, type Routes, withFleet } from "./test-utils";

vi.mock("./TerminalPane", () => ({
  TerminalPane: ({ onEnded }: { onEnded: () => void }) => (
    <button type="button" onClick={onEnded}>
      end the terminal
    </button>
  ),
}));

const KEY = "sk-secret-0123456789";
const sample: MachineSample = { load_per_core: 0.1, free_memory: 1, free_disk: 1, sessions: 0, update_refused: null, version: null, update_ready: null };
const machine = (id: string, status: MachineView["status"] = "online"): MachineView => ({
  id,
  name: `name-${id}`,
  listed: true,
  status,
  sample,
  workspaces: [],
});
const fleet = [machine("w4"), machine("w5"), machine("mac"), machine("vps", "offline")];

const dialog = () => screen.getByRole("dialog");
const input = (label: string) => within(dialog()).getByLabelText<HTMLInputElement>(label, { selector: "input" });
const type = (label: string, value: string) => fireEvent.change(input(label), { target: { value } });
const press = (name: string) => fireEvent.click(within(dialog()).getByRole("button", { name }));
const pick = (name: string) => fireEvent.click(accountOption(name));
const results = () => within(within(dialog()).getByRole("list", { name: "Results" })).getAllByRole("listitem").map((li) => li.textContent);

let now: (machines: MachineView[]) => void = () => undefined;

function Accounts() {
  const [machines, setMachines] = useState(fleet);
  useEffect(() => {
    now = setMachines;
  }, []);
  const state = { ...emptyState, synced: true, accounts: [], records: [], settings: settings({}) };
  return <SettingsAccounts {...pageProps({ state, machines, here: "w4" })} />;
}

const drops = (...ids: string[]) => act(() => now(fleet.map((m) => (ids.includes(m.id) ? { ...m, status: "offline" } : m))));

async function opened(routes: Routes = {}) {
  const fake = fakeDaemon({
    "POST /api/machines/:id/accounts/sign-in": () => json(200, { sign_in: "s1", terminal: "t1" }),
    "POST /api/machines/:id/accounts/key": () => json(200, {}),
    ...routes,
  });
  await renderApp(withFleet(<Accounts />), "/settings/accounts");
  fireEvent.click(screen.getByRole("button", { name: "Add account" }));
  return fake;
}

beforeEach(() => FakeSocket.install());
afterEach(endTest);

describe("the drawn Add account dialog", () => {
  it.each([
    ["Claude", "Sign-in", "Sign in to Claude", "Complete sign-in with the provider. Foundry never sees the token.", "The terminal runs claude auth login on name-w5.", "Open terminal"],
    ["Codex", "Sign-in", "Sign in to Codex", "Complete sign-in with the provider. Foundry never sees the token.", "The terminal runs codex login --device-auth on name-w5. It shows a link and a code.", "Sign in with a device code"],
    ["Grok", undefined, "Sign in to Grok", "Connect an account on the machine where sessions will run.", "Return here after signing in to check the connection.", "Sign in"],
    ["Claude", "API key", "Add account", "Connect Claude, Codex or Grok. Antigravity uses the machine’s Google login.", "Choose Sign-in or API key. Each machine keeps its own credentials.", "Add account"],
    ["Codex", "API key", "Add account", "Connect Claude, Codex or Grok. Antigravity uses the machine’s Google login.", "Choose Sign-in, API key or Endpoint. Each machine keeps its own credentials.", "Add account"],
    ["Codex", "Endpoint", "Add account", "Connect Claude, Codex or Grok. Antigravity uses the machine’s Google login.", "Choose Sign-in, API key or Endpoint. Each machine keeps its own credentials.", "Add account"],
  ])("says what %s %s is, in the drawn places", async (provider, kind, title, subtitle, foot, action) => {
    await opened();
    pick(provider);
    if (kind) pick(kind);
    pick("name-w5");
    expect(within(dialog()).getByRole("heading").textContent).toBe(title);
    expect(document.getElementById(dialog().getAttribute("aria-describedby") ?? "")?.textContent).toBe(subtitle);
    expect(within(dialog()).getByText(foot)).toBeDefined();
    expect(accountField("Provider").textContent).toContain(provider);
    expect(within(dialog()).getByRole("button", { name: "Cancel" })).toBeDefined();
    expect(within(dialog()).getByRole("button", { name: action })).toBeDefined();
  });

  it("shows the one chosen machine's name, and how many with more", async () => {
    await opened();
    pick("Codex");
    pick("API key");
    const shown = () => accountField("Machine").textContent;
    expect(shown()).toContain("Pick a machine");
    pick("name-w4");
    expect(shown()).toContain("name-w4");
    pick("name-w5");
    expect(shown()).toContain("2 machines");
    pick("name-mac");
    expect(shown()).toContain("3 machines");
    pick("name-w4");
    pick("name-mac");
    expect(shown()).toContain("name-w5");
  });

  it("puts the keyboard back on Add account after a long pass through the menus", async () => {
    fakeDaemon({ "POST /api/machines/:id/accounts/key": () => json(200, {}) });
    await renderApp(withFleet(<Accounts />), "/settings/accounts");
    const opener = screen.getByRole("button", { name: "Add account" });
    opener.focus();
    fireEvent.click(opener);
    pick("API key");
    for (let pass = 0; pass < 10; pass++) for (const option of accountOptions("Machine")) option.focus();
    pick("name-w4");
    type("Label", "Work");
    type("API key", KEY);
    press("Add account");
    await waitFor(() => expect(results()[0]).toContain("name-w4Key stored."));
    press("Done");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(opener));
  });

  it("empties the key as it is sent, and shows a failure beside a success with no key in either", async () => {
    await opened({ "POST /api/machines/:id/accounts/key": (_init, path) => (path.includes("/w5/") ? json(409, { error: "This machine is too old for that." }) : json(200, {})) });
    pick("Codex");
    pick("API key");
    type("Label", "Work");
    type("API key", KEY);
    pick("name-w4");
    pick("name-w5");
    press("Add account");
    expect(input("API key").value).toBe("");
    await waitFor(() => expect(results()).toEqual(["name-w4Key stored.", "name-w5This machine is too old for that."]));
    expect(input("API key").value).toBe("");
    expect(document.documentElement.outerHTML).not.toContain(KEY);
  });

  it.each([
    ["Claude", { state: "signed_in", email: "new@x.dev", plan: { name: "max" } }, "signed-in-modal", "Signed in as new@x.dev"],
    ["Claude", { state: "duplicate", email: "new@x.dev" }, "already-signed-in-modal", "new@x.dev is already signed in on name-w5. The new sign-in was discarded."],
    ["Claude", { state: "failed", reason: "claude auth status said not logged in" }, "sign-in-failed-modal", "claude auth status said not logged in"],
    ["Codex", { state: "signed_in", email: "Work", plan: null }, "signed-in-modal", "Signed in as Work"],
    ["Grok", { state: "failed", reason: "grok said not logged in" }, "sign-in-failed-modal", "grok said not logged in"],
  ])("ends a %s sign-in on %o in the drawn style, under the sign-in's title", async (provider, outcome, testId, words) => {
    await opened({ "POST /api/machines/:id/accounts/sign-in/:id": () => json(200, outcome) });
    pick(provider);
    if (provider !== "Claude") type("Label", "Work");
    pick("name-w5");
    press({ Claude: "Open terminal", Codex: "Sign in with a device code", Grok: "Sign in" }[provider] ?? "");
    fireEvent.click(await screen.findByText("end the terminal"));
    const result = await screen.findByTestId(testId);
    expect(within(result).getByRole("heading").textContent).toBe(`Sign in to ${provider}`);
    expect(result.textContent).toContain(words);
    expect(result.className.split(" ")).toEqual(expect.arrayContaining(["md:rounded-[14px]", "md:bg-(--set-card)"]));
    fireEvent.click(within(result).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByTestId(testId)).toBeNull());
  });
});

describe("a picked machine that goes offline", () => {
  const shown = () => accountField("Machine").textContent;
  const button = (name: string) => within(dialog()).getByRole<HTMLButtonElement>("button", { name });

  it("is named offline in a sign-in's closed field, and not in the words about the terminal", async () => {
    await opened();
    pick("name-w5");
    expect(button("Open terminal").disabled).toBe(false);
    drops("w5");
    expect(shown()).toContain("name-w5 · Offline");
    expect(within(dialog()).getByText("The terminal runs claude auth login on the machine you pick.")).toBeDefined();
    expect(button("Open terminal").disabled).toBe(true);
    drops();
    expect(shown()).not.toContain("Offline");
    expect(within(dialog()).getByText("The terminal runs claude auth login on name-w5.")).toBeDefined();
  });

  it("is named offline in a key's closed field, and can be unticked but not ticked again", async () => {
    await opened();
    pick("API key");
    pick("name-w4");
    pick("name-w5");
    drops("w5");
    expect(shown()).toContain("2 machines · 1 offline");
    pick("name-w4");
    expect(shown()).toContain("name-w5 · Offline");
    expect(isOff(accountOption("name-vps"))).toBe(true);
    expect(isOff(accountOption("name-w5"))).toBe(false);
    pick("name-w5");
    expect(isOff(accountOption("name-w5"))).toBe(true);
    expect(shown()).toContain("Pick a machine");
  });

  it("is not named offline once the key is stored there", async () => {
    await opened();
    pick("API key");
    type("Label", "Work");
    type("API key", KEY);
    pick("name-w5");
    press("Add account");
    await waitFor(() => expect(results()).toHaveLength(1));
    drops("w5");
    expect(shown()).toContain("name-w5");
    expect(shown()).not.toContain("Offline");
    expect(isOff(accountOption("name-w5"))).toBe(true);
  });
});

describe("the Codex sign-in with a device code", () => {
  const DEVICE = "Sign in with a device code";
  const BROWSER = "Use this computer's browser";
  const LOST = "Page did not load? This browser is not on name-w5. Pasting its address here does nothing. Close this and sign in with a device code.";
  const pending = { "POST /api/machines/:id/accounts/sign-in/:id": () => json(200, { state: "pending" }), "POST /api/machines/:id/accounts/sign-in/:id/cancel": () => json(200, {}) };
  const buttons = () => within(dialog()).getAllByRole<HTMLButtonElement>("button");
  const button = (name: string) => within(dialog()).getByRole<HTMLButtonElement>("button", { name });
  const accents = () => buttons().filter((b) => b.className.split(" ").includes("bg-(--set-accent)")).map((b) => b.textContent);
  const pressedByEnter = (label: string) => input(label).form?.querySelector<HTMLButtonElement>("button:not([type=button]):not([type=reset])") ?? null;
  const sent = (fake: Awaited<ReturnType<typeof opened>>) => fake.reads.filter((c) => c.url.endsWith("/accounts/sign-in")).map((c) => c.body);

  async function form(routes: Routes = pending) {
    const fake = await opened(routes);
    pick("Codex");
    type("Label", "Work");
    pick("name-w5");
    return fake;
  }

  it("makes the device code the accent button, last in the form", async () => {
    await form();
    expect(accents()).toEqual([DEVICE]);
    expect(buttons().at(-1)?.textContent).toBe(DEVICE);
    expect(within(dialog()).queryByRole("button", { name: "Open terminal" })).toBeNull();
  });

  it.each([
    [DEVICE, { provider: "codex", label: "Work", device_auth: true }],
    [BROWSER, { provider: "codex", label: "Work" }],
  ])("sends one request from %s", async (name, request) => {
    const fake = await form();
    press(name);
    await screen.findByTestId("sign-in-terminal-modal");
    expect(sent(fake)).toEqual([request]);
  });

  it.each([DEVICE, BROWSER])("sends nothing more while the request from %s is not answered", async (name) => {
    let answer: (response: Response) => void = () => undefined;
    const held = new Promise<Response>((resolve) => {
      answer = resolve;
    });
    const fake = await form({ ...pending, "POST /api/machines/:id/accounts/sign-in": () => held });
    press(name);
    await waitFor(() => expect([button(DEVICE).disabled, button(BROWSER).disabled]).toEqual([true, true]));
    expect(pressedByEnter("Label")?.disabled).toBe(true);
    press(DEVICE);
    press(BROWSER);
    await act(async () => answer(json(200, { sign_in: "s1", terminal: "t1" })));
    await screen.findByTestId("sign-in-terminal-modal");
    expect(sent(fake)).toHaveLength(1);
  });

  it("presses the device code on Enter, and nothing while the form is not ready", async () => {
    const fake = await form();
    type("Label", "");
    expect(pressedByEnter("Label")?.disabled).toBe(true);
    fireEvent.submit(input("Label"));
    expect(sent(fake)).toEqual([]);
    type("Label", "Work");
    expect(pressedByEnter("Label")?.textContent).toBe(DEVICE);
    fireEvent.click(pressedByEnter("Label")!);
    await screen.findByTestId("sign-in-terminal-modal");
    expect(sent(fake)).toEqual([{ provider: "codex", label: "Work", device_auth: true }]);
  });

  it("names the picked machine beside the other way", async () => {
    await opened();
    pick("Codex");
    const words = (name: string) => within(dialog()).queryByText(`Only works when this browser runs on ${name}. OpenAI sends the sign-in back to that computer.`);
    expect(words("the machine you pick")).not.toBeNull();
    pick("name-w4");
    expect(words("name-w4")).not.toBeNull();
    pick("name-mac");
    expect([words("name-w4"), words("name-mac")?.tagName]).toEqual([null, "P"]);
  });

  it("says what ChatGPT may ask for, and that the terminal shows a link and a code", async () => {
    await form();
    expect(within(dialog()).getByText("ChatGPT may ask you to turn on device code sign-in in its security settings first.")).toBeDefined();
    expect(dialog().textContent).toContain("running codex login --device-auth. It shows a link and a code.");
    expect(dialog().textContent).not.toMatch(/codex login(?! --device-auth)/);
  });

  it("says what to do about a page that did not load, for the other way only and while it is open", async () => {
    await form();
    press(BROWSER);
    await screen.findByTestId("sign-in-terminal-modal");
    expect(within(dialog()).getByText(LOST)).toBeDefined();
    fireEvent.click(screen.getByText("end the terminal"));
    expect(within(dialog()).queryByText(LOST)).toBeNull();
  });

  it("says nothing about a page after a device code", async () => {
    await form();
    press(DEVICE);
    await screen.findByTestId("sign-in-terminal-modal");
    expect(dialog().textContent).not.toContain("Page did not load?");
  });

  it.each([
    ["Claude", "Open terminal"],
    ["Grok", "Sign in"],
  ])("leaves the %s form and its terminal as they were", async (provider, action) => {
    await opened(pending);
    pick(provider);
    if (provider === "Grok") type("Label", "Work");
    pick("name-w5");
    expect(accents()).toEqual([action]);
    expect(within(dialog()).queryByRole("button", { name: BROWSER })).toBeNull();
    expect(dialog().querySelector("form")).toBeNull();
    expect(dialog().textContent).not.toMatch(/ChatGPT|Only works when/);
    fireEvent.click(button(action));
    await screen.findByTestId("sign-in-terminal-modal");
    expect(dialog().textContent).not.toContain("Page did not load?");
  });
});

describe("the Add account dialog on a phone", () => {
  beforeEach(() => void vi.stubGlobal("matchMedia", (media: string) => ({ matches: false, media, addEventListener: () => {}, removeEventListener: () => {} })));

  it("is a page with a way back, the account type as segments and the phone's words", async () => {
    await opened();
    pick("Codex");
    const kind = within(dialog()).getByRole("radiogroup", { name: "Account type" });
    const segment = (name: string) => within(kind).getByRole("radio", { name });
    expect(within(kind).getAllByRole("radio").map((r) => r.textContent)).toEqual(["Sign-in", "API key", "Endpoint"]);
    expect(within(dialog()).getByText("Finish signing in with the provider. Foundry never sees the token.")).toBeDefined();
    fireEvent.keyDown(segment("Sign-in"), { key: "ArrowLeft" });
    expect(isPicked(segment("Endpoint"))).toBe(true);
    expect(within(dialog()).getByText("The selected machine keeps this credential.")).toBeDefined();
    expect(within(dialog()).queryByText(/Antigravity uses/)).toBeNull();
    expect(within(dialog()).queryByRole("button", { name: "Close" })).toBeNull();
    press("AI accounts");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("has no way back while a key is being stored", async () => {
    let answer: (response: Response) => void = () => undefined;
    await opened({ "POST /api/machines/:id/accounts/key": () => new Promise<Response>((resolve) => (answer = resolve)) });
    fireEvent.click(within(dialog()).getByRole("radio", { name: "API key" }));
    type("Label", "Work");
    type("API key", KEY);
    pick("name-w4");
    press("Add account");
    expect(within(dialog()).queryByRole("button", { name: "AI accounts" })).toBeNull();
    expect(within(dialog()).getAllByRole<HTMLButtonElement>("radio").every((r) => r.disabled)).toBe(true);
    await act(async () => answer(json(200, {})));
    expect(within(dialog()).getByRole("button", { name: "AI accounts" })).toBeDefined();
  });

  it("lists the machines with what each can do", async () => {
    await opened();
    expect(accountOptions("Machine").map((o) => o.textContent)).toEqual(["name-w4online", "name-w5online", "name-maconline", "name-vpsOffline"]);
  });

  const signingIn = async () => {
    const fake = await opened({
      "POST /api/machines/:id/accounts/sign-in/:id": () => json(200, { state: "pending" }),
      "POST /api/machines/:id/accounts/sign-in/:id/cancel": () => json(200, {}),
    });
    pick("name-w5");
    press("Open terminal");
    await screen.findByTestId("sign-in-terminal-modal");
    return fake;
  };

  it("cancels a sign-in once when it is left by the way back", async () => {
    const fake = await signingIn();
    press("AI accounts");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const cancels = () => fake.reads.filter((c) => c.url.endsWith("/cancel"));
    await waitFor(() => expect(cancels()).toMatchObject([{ url: "/api/machines/w5/accounts/sign-in/s1/cancel", method: "POST" }]));
  });

  it("has no way back while an ended sign-in is checked", async () => {
    await signingIn();
    expect(within(dialog()).getByRole("button", { name: "AI accounts" })).toBeDefined();
    fireEvent.click(screen.getByText("end the terminal"));
    expect(await within(dialog()).findByText("Checking the sign-in on name-w5.")).toBeDefined();
    expect(within(dialog()).queryByRole("button", { name: "AI accounts" })).toBeNull();
  });
});
