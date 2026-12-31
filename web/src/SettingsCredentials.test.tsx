import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, FactoryOverview, MachineHeld } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { SettingsCredentials } from "./SettingsCredentials";
import { ME, OTHER, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type FakeDaemon } from "./test-utils";

const ATTIC = "machine-3";
const OLD = "machine-4";
const TOKEN = "ghp_known_token";

let phone = false;

beforeEach(() => {
  phone = false;
  localStorage.clear();
  sessionStorage.clear();
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 768px)" && !phone, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
});
afterEach(() => vi.unstubAllGlobals());

const machine = (id: string, name: string, rank: number | undefined, status: MachineView["status"] = "online"): MachineView => ({ id, name, listed: rank !== undefined, rank, status, sample: null, workspaces: [] });

const studio = machine(ME, "studio", 0);
const laptop = machine(OTHER, "laptop", 1);
const attic = machine(ATTIC, "attic", 2, "offline");
const old = machine(OLD, "old", 3);
const mixed = [old, laptop, attic, studio];
const tower = machine(ATTIC, "tower", 2);
const three = [studio, laptop, tower];

const holding = (logins: string[], login: string | null = logins[0] ?? null): MachineHeld => ({ logins, skill: true, default: login, gateway: null, vims: null });

const speaking: Record<string, Capabilities> = {
  [OTHER]: { machine_settings: true, hosts: true },
  [OLD]: { machine_settings: false, hosts: false },
};
const allSpeaking: Record<string, Capabilities> = { ...speaking, [ATTIC]: { machine_settings: true, hosts: true } };

const overview = (login: string) => () =>
  json(200, { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high", project_defaults: { login, on: false, priority: "normal" } }, projects: [] } satisfies FactoryOverview);

const stored = () => new Response(null, { status: 204 });
const refusal = (reason: string) => json(400, { error: reason });

interface Setup {
  machines?: MachineView[];
  held?: Record<string, MachineHeld>;
  capabilities?: Record<string, Capabilities>;
  fallback?: string;
  answers?: (Response | Promise<Response>)[];
}

async function show({ machines = mixed, held = { [ME]: holding(["octo"]), [OTHER]: holding(["Work-Bot"]) }, capabilities = speaking, fallback = "octo", answers = [] }: Setup = {}) {
  const daemon: FakeDaemon = fakeDaemon({ "GET /api/factory": overview(fallback) }, ...answers);
  let report: (next: Record<string, MachineHeld>) => void = () => {};
  function Shell() {
    const [now, setNow] = useState(held);
    report = (next) => setNow((was) => ({ ...was, ...next }));
    const state = { ...emptyState, synced: true, settings: settings(), held: now, capabilities };
    return <SettingsCredentials {...pageProps({ state, machines, here: ME })} />;
  }
  const view = await renderApp(<Shell />, "/settings/credentials");
  await waitFor(() => expect(view.client.getQueryData(["factory"])).toBeTruthy());
  return { ...view, ...daemon, report: (next: Record<string, MachineHeld>) => act(async () => report(next)) };
}

const accounts = () => within(screen.getByRole("list", { name: "GitHub accounts" })).queryAllByRole("button");
const account = (name: RegExp) => within(screen.getByRole("list", { name: "GitHub accounts" })).getByRole("button", { name });
const bar = (name: RegExp) => [...account(name).querySelectorAll("[data-segment]")].map((s) => s.getAttribute("data-segment"));
const list = () => screen.getByRole("list", { name: "Machine access" });
const row = (name: string) => within(list()).getByRole("listitem", { name });
const choices = () => screen.getByRole("list", { name: "Choose machines" });
const choice = (name: string) => within(choices()).getByRole("listitem", { name });
const boxes = () => within(choices()).getAllByRole<HTMLInputElement>("checkbox");
const box = (name: string) => within(choice(name)).getByRole<HTMLInputElement>("checkbox");
const ticked = () => boxes().filter((b) => b.checked).map((b) => b.closest("li")!.getAttribute("aria-label"));
const field = (label: string) => screen.getByLabelText<HTMLInputElement>(label);
const login = () => field("GitHub login");
const token = () => field("Personal access token");
const type = (input: HTMLInputElement, value: string) => fireEvent.change(input, { target: { value } });
const press = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));
const add = () => screen.getByRole<HTMLButtonElement>("button", { name: /^Add token on/ });
const body = () => document.body.textContent ?? "";
const allInputs = () => [...document.querySelectorAll("input")].map((i) => i.value);

function pending() {
  let resolve: (r: Response) => void = () => {};
  const promise = new Promise<Response>((r) => (resolve = r));
  return { promise, resolve: (r: Response) => act(async () => resolve(r)) };
}

async function send(value = TOKEN) {
  type(token(), value);
  await act(async () => fireEvent.click(add()));
}

function expectNoToken(client: { getQueryCache: () => { getAll: () => { state: unknown }[] }; getMutationCache: () => { getAll: () => { state: unknown }[] } }, value = TOKEN) {
  expect(document.documentElement.outerHTML).not.toContain(value);
  expect(allInputs()).not.toContain(value);
  expect(JSON.stringify([client.getQueryCache().getAll().map((q) => q.state), client.getMutationCache().getAll().map((m) => m.state)])).not.toContain(value);
  expect(JSON.stringify([{ ...localStorage }, { ...sessionStorage }])).not.toContain(value);
  expect(window.location.href).not.toContain(value);
}

describe("the accounts", () => {
  it("lists the project default first, then the others by name, and joins names that differ only in case", async () => {
    await show({ held: { [ME]: holding(["zed", "octo"]), [OTHER]: holding(["Work-Bot", "OCTO"]), [ATTIC]: holding(["work-bot"]) } });
    expect(accounts().map((a) => a.textContent)).toEqual(["octoProject default2 of 4", "Work-BotAvailable for project overrides1 of 4", "zedAvailable for project overrides1 of 4"]);
  });

  it("lists the default login no machine holds, and no login only an unlisted machine holds", async () => {
    await show({ machines: [studio, machine("gone", "gone", undefined)], held: { gone: holding(["ghost"]) }, fallback: "bot" });
    expect(accounts().map((a) => a.textContent)).toEqual(["botProject default0 of 1"]);
  });

  it("gives each account one bar segment for each listed machine, in the fleet's order", async () => {
    await show();
    expect(bar(/^Work-Bot/)).toEqual(["none", "confirmed", "none", "none"]);
    expect(bar(/^octo/)).toEqual(["confirmed", "none", "none", "none"]);
  });

  it("does not count a machine's default login it holds no token for", async () => {
    await show({ held: { [ME]: holding([], "octo") } });
    expect(account(/^octo/).textContent).toContain("0 of 4");
    expect(within(row("studio")).getByText("No token")).toBeTruthy();
  });

  it("links to the default login in Settings → Projects and says each machine keeps its own copy", async () => {
    await show();
    expect(screen.getByRole("link", { name: "Project login settings →" }).getAttribute("href")).toBe("/settings/projects");
    expect(screen.getByRole("heading", { name: "GitHub" })).toBeTruthy();
    expect(screen.getByText("One entry, local copies")).toBeTruthy();
    expect(screen.getByText("Each selected machine stores its own copy. New machines need the token entered again. Replacing a token on one machine leaves the others alone.")).toBeTruthy();
  });

  it("marks the chosen account and shows the one clicked", async () => {
    await show();
    expect(account(/^octo/).getAttribute("aria-current")).toBe("true");
    press(/^Work-Bot/);
    expect(account(/^Work-Bot/).getAttribute("aria-current")).toBe("true");
    expect(account(/^octo/).getAttribute("aria-current")).toBeNull();
    expect(screen.getByRole("heading", { name: "Work-Bot" })).toBeTruthy();
  });
});

describe("the chosen account", () => {
  it("shows one status for each listed machine, with Offline over what the machine last reported", async () => {
    await show({ held: { [ME]: holding(["octo"]), [ATTIC]: holding(["octo"]), [OLD]: holding(["octo"]) } });
    expect(within(list()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["studioToken stored", "laptopNo token", "atticOffline", "oldUpdate needed"]);
    expect(screen.getByText("1 of 4 machines confirmed")).toBeTruthy();
    expect(screen.getByText("Last reported status")).toBeTruthy();
  });

  it("reads Offline for a machine whose capabilities are still kept", async () => {
    await show({ machines: [studio, machine(OTHER, "laptop", 1, "offline")], held: { [OTHER]: holding(["octo"]) } });
    expect(within(row("laptop")).getByText("Offline")).toBeTruthy();
    expect(screen.getByText("0 of 2 machines confirmed")).toBeTruthy();
  });

  it("links only a row that holds the token to that machine's page", async () => {
    await show();
    expect(within(row("studio")).getByRole("link", { name: "studio" }).getAttribute("href")).toBe(`/settings/machines/${ME}`);
    for (const name of ["laptop", "attic", "old"]) expect(within(row(name)).queryByRole("link")).toBeNull();
  });

  it("names the machines that can receive the login", async () => {
    await show({ machines: three, capabilities: allSpeaking, held: {} });
    expect(screen.getByText("3 machines can receive this login")).toBeTruthy();
    expect(screen.getByText("Add a token once for studio, laptop and tower.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Add token" })).toBeTruthy();
  });

  it("counts one machine in the singular", async () => {
    await show();
    expect(screen.getByText("1 machine can receive this login")).toBeTruthy();
    expect(screen.getByText("Add a token once for laptop.")).toBeTruthy();
  });

  it("offers Manage tokens and the project defaults once no machine is missing the default", async () => {
    await show({ machines: [studio, laptop], held: { [ME]: holding(["octo"]), [OTHER]: holding(["octo", "zed"]) } });
    expect(screen.getByText("Default for new projects")).toBeTruthy();
    expect(screen.getByText("Override the login for a single repository in its project settings.")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Project defaults →" }).getAttribute("href")).toBe("/settings/projects");
    press("Manage tokens");
    expect(ticked()).toEqual([]);
    expect(within(choice("studio")).getByText("Already stored")).toBeTruthy();
    press("Cancel");
    press(/^zed/);
    expect(screen.queryByRole("link", { name: "Project defaults →" })).toBeNull();
  });

  it("says what stops a machine and links to Settings → Machines", async () => {
    await show();
    expect(screen.getByText("Offline machines cannot receive a token. Update older machines before trying again.")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Machine settings →" }).getAttribute("href")).toBe("/settings/machines");
  });
});

describe("the form", () => {
  it("takes the place of the list, with only machines without a token checked and a lock for each that cannot take one", async () => {
    await show();
    press("Add token");
    expect(screen.queryByRole("list", { name: "Machine access" })).toBeNull();
    expect(screen.getByRole("heading", { name: "octo" })).toBeTruthy();
    expect(login().value).toBe("octo");
    expect(login().readOnly).toBe(true);
    expect(within(choices()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["studioAlready stored", "laptopAdd token", "atticOffline", "oldUpdate needed"]);
    expect(ticked()).toEqual(["laptop"]);
    for (const name of ["attic", "old"]) {
      expect(within(choice(name)).queryByRole("checkbox")).toBeNull();
      expect(choice(name).querySelector("[data-lock]")).toBeTruthy();
    }
    expect(screen.getByText("1 selected")).toBeTruthy();
    for (const said of ["Enter the token once. Only checked machines will receive it.", "Selecting a machine with an existing token will replace its copy.", "The token field clears after this transfer."]) expect(screen.getByText(said)).toBeTruthy();
    expect(screen.queryByText("Offline machines cannot receive a token. Update older machines before trying again.")).toBeNull();
  });

  it("colours the bar for the machines checked", async () => {
    await show();
    press("Add token");
    expect(bar(/^octo/)).toEqual(["confirmed", "checked", "none", "none"]);
    fireEvent.click(box("studio"));
    expect(bar(/^octo/)).toEqual(["checked", "checked", "none", "none"]);
  });

  it("names the count on its button and is disabled with no token or no machine", async () => {
    const { calls } = await show();
    press("Add token");
    expect(add().textContent).toBe("Add token on 1 machine");
    expect(add().disabled).toBe(true);
    type(token(), TOKEN);
    expect(add().disabled).toBe(false);
    fireEvent.click(box("studio"));
    expect(add().textContent).toBe("Add token on 2 machines");
    fireEvent.click(box("studio"));
    fireEvent.click(box("laptop"));
    expect(add().textContent).toBe("Add token on 0 machines");
    expect(add().disabled).toBe(true);
    fireEvent.submit(add().closest("form")!);
    expect(calls).toEqual([]);
  });

  it("takes the token in a password field the browser does not fill", async () => {
    await show();
    press("Add token");
    expect(token().type).toBe("password");
    expect(token().autocomplete).toBe("new-password");
    expect(login().autocomplete).toBe("off");
  });

  it("clears the token on Cancel", async () => {
    const { client } = await show();
    press("Add token");
    type(token(), TOKEN);
    press("Cancel");
    expect(list()).toBeTruthy();
    expectNoToken(client);
    press("Add token");
    expect(token().value).toBe("");
  });

  it("is titled Share a token on a phone", async () => {
    phone = true;
    await show();
    press("Add token");
    expect(screen.getByRole("heading", { name: "Share a token" })).toBeTruthy();
  });
});

describe("a new account", () => {
  it("opens the same form with an empty login and is in the list as New account", async () => {
    await show();
    press("Add account");
    expect(screen.getByRole("heading", { name: "Add GitHub account" })).toBeTruthy();
    expect(login().value).toBe("");
    expect(accounts().at(-1)!.textContent).toContain("New account");
    expect(ticked()).toEqual(["studio", "laptop"]);
    type(login(), "fresh");
    expect(accounts().at(-1)!.textContent).toBe("freshNew account0 of 4");
    expect(bar(/^fresh/)).toEqual(["checked", "checked", "none", "none"]);
  });

  it("unticks a machine that holds the typed login in any letter case, and marks the account it already is", async () => {
    await show();
    press("Add account");
    type(login(), "work-bot");
    expect(within(choice("laptop")).getByText("Already stored")).toBeTruthy();
    expect(ticked()).toEqual(["studio"]);
    expect(accounts()).toHaveLength(2);
    expect(account(/^Work-Bot/).getAttribute("aria-current")).toBe("true");
  });

  it("says nothing of holding until the typed login is valid", async () => {
    await show({ held: { [ME]: holding(["octo."]) } });
    press("Add account");
    type(login(), "octo.");
    expect(within(choice("studio")).getByText("Add token")).toBeTruthy();
  });

  it("keeps a person's choice for a machine while they keep typing", async () => {
    await show();
    press("Add account");
    type(login(), "octo");
    fireEvent.click(box("studio"));
    fireEvent.click(box("laptop"));
    expect(ticked()).toEqual(["studio"]);
    type(login(), "octo2");
    expect(ticked()).toEqual(["studio"]);
  });

  it("says what a GitHub login may hold, and sends nothing for one it may not", async () => {
    const { calls } = await show();
    press("Add account");
    type(login(), "octo/bot");
    type(token(), TOKEN);
    expect(screen.getByRole("alert").textContent).toMatch(/^A GitHub login is /);
    expect(add().disabled).toBe(true);
    fireEvent.submit(add().closest("form")!);
    expect(calls).toEqual([]);
  });

  it("is what the page opens on with no account at all, and keeps what is typed when one appears", async () => {
    const { report } = await show({ held: {}, fallback: "" });
    await waitFor(() => expect(screen.getByRole("heading", { name: "Add GitHub account" })).toBeTruthy());
    type(login(), "fresh");
    type(token(), TOKEN);
    await report({ [ME]: holding(["octo"]) });
    expect(login().value).toBe("fresh");
    expect(token().value).toBe(TOKEN);
  });

  it("clears the token on Cancel when there is no account to go back to", async () => {
    const { client } = await show({ held: {}, fallback: "" });
    await waitFor(() => expect(login()).toBeTruthy());
    type(token(), TOKEN);
    press("Cancel");
    expect(token().value).toBe("");
    expectNoToken(client);
  });

  it("reads Added to the fleet once saved", async () => {
    const { report } = await show({ answers: [stored(), stored()] });
    press("Add account");
    type(login(), "fresh");
    await send();
    expect(account(/^fresh/).getAttribute("aria-current")).toBe("true");
    expect(account(/^fresh/).textContent).toBe("freshAdded to the fleet0 of 4");
    await report({ [ME]: holding(["octo", "fresh"]) });
    expect(account(/^fresh/).textContent).toBe("freshAdded to the fleet1 of 4");
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
  });

  it("stays in the list to retry when no machine saved it", async () => {
    await show({ answers: [refusal("no"), refusal("no")] });
    press("Add account");
    type(login(), "fresh");
    await send();
    expect(account(/^fresh/).textContent).toBe("freshNew account0 of 4");
    expect(bar(/^fresh/)).toEqual(["failed", "failed", "none", "none"]);
  });
});

describe("sending", () => {
  it("sends to each checked machine in turn, under the spelling each holds, and says so once the last has answered", async () => {
    const first = pending();
    const second = pending();
    const { calls, client } = await show({ answers: [first.promise, second.promise], held: { [ME]: holding(["work-bot"]), [OTHER]: holding(["Work-Bot"]) }, fallback: "" });
    press("Add account");
    type(login(), "WORK-BOT");
    fireEvent.click(box("studio"));
    fireEvent.click(box("laptop"));
    await send();
    expect(calls).toEqual([{ url: `/api/machines/${ME}/secrets`, method: "POST", body: { name: "github:work-bot", value: TOKEN } }]);
    expect(within(choice("studio")).getByText("Storing…")).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Cancel" }).disabled).toBe(true);
    expect(accounts().every((a) => (a as HTMLButtonElement).disabled)).toBe(true);
    expect(token().readOnly).toBe(true);
    await first.resolve(stored());
    expect(calls[1]).toEqual({ url: `/api/machines/${OTHER}/secrets`, method: "POST", body: { name: "github:Work-Bot", value: TOKEN } });
    await second.resolve(stored());
    expect(screen.getByText("Token saved on 2 machines")).toBeTruthy();
    expect(screen.getByText("Offline and outdated machines were skipped.")).toBeTruthy();
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
    expectNoToken(client);
  });

  it("does not speak of skipped machines when none were", async () => {
    await show({ machines: [studio, laptop], answers: [stored()] });
    press("Add token");
    await send();
    expect(screen.getByText("Token saved on 1 machine")).toBeTruthy();
    expect(screen.queryByText("Offline and outdated machines were skipped.")).toBeNull();
  });

  it("goes on after a machine refuses, and Retry sends to that machine alone", async () => {
    const { calls, client } = await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [stored(), refusal("The store is locked."), stored(), stored()] });
    press("Add token");
    await send();
    expect(calls.map((c) => c.url)).toEqual([ME, OTHER, ATTIC].map((id) => `/api/machines/${id}/secrets`));
    const notice = screen.getByRole("alert");
    expect(within(notice).getByText("2 saved · 1 failed")).toBeTruthy();
    expect(within(notice).getByText("laptop did not save the token. Enter it again to retry only that machine.")).toBeTruthy();
    expect(within(row("laptop")).getByText("Save failed")).toBeTruthy();
    expect(within(row("laptop")).getByText("The store is locked.")).toBeTruthy();
    expect(bar(/^octo/)).toEqual(["none", "failed", "none"]);
    expect(screen.queryByRole("button", { name: "Retry failed machines" })).toBeNull();
    expectNoToken(client);

    fireEvent.click(within(row("laptop")).getByRole("button", { name: "Retry laptop" }));
    expect(ticked()).toEqual(["laptop"]);
    expect(token().value).toBe("");
    await send();
    expect(calls.slice(3).map((c) => c.url)).toEqual([`/api/machines/${OTHER}/secrets`]);
    expect(screen.getByText("Token saved on 1 machine")).toBeTruthy();
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
  });

  it("retries every failed machine from the head when several failed", async () => {
    const { calls } = await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [stored(), refusal("no"), refusal("no"), stored(), refusal("no")] });
    press("Add token");
    await send();
    expect(screen.getByText("1 saved · 2 failed")).toBeTruthy();
    expect(screen.getByText("laptop and tower did not save the token. Enter it again to retry only those machines.")).toBeTruthy();
    press("Retry failed machines");
    expect(ticked()).toEqual(["laptop", "tower"]);
    await send();
    expect(calls).toHaveLength(5);
    expect(screen.getByText("1 saved · 1 failed")).toBeTruthy();
  });

  it("drops each old refusal as the retry starts", async () => {
    const first = pending();
    await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [stored(), refusal("no"), refusal("no"), first.promise, stored()] });
    press("Add token");
    await send();
    press("Retry failed machines");
    await send();
    expect(within(choice("laptop")).getByText("Storing…")).toBeTruthy();
    expect(within(choice("tower")).getByText("Add token")).toBeTruthy();
    await first.resolve(stored());
    expect(screen.getByText("Token saved on 2 machines")).toBeTruthy();
  });

  it("drops a refusal once the machine reports that it holds the login after all", async () => {
    const { report } = await show({ machines: [studio, laptop], answers: [refusal("no")] });
    press("Add token");
    await send();
    await report({ [OTHER]: holding(["Work-Bot"]) });
    expect(within(row("laptop")).getByText("Save failed")).toBeTruthy();
    await report({ [OTHER]: holding(["Work-Bot", "octo"]) });
    expect(within(row("laptop")).getByText("Token stored")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("reads Not confirmed for a save with no answer, in neither number, until the machine reports again", async () => {
    const { report, client } = await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [stored(), json(504, { error: "no answer" }), refusal("no")] });
    press("Add token");
    await send();
    expect(screen.getByText("1 saved · 1 failed")).toBeTruthy();
    expect(within(row("laptop")).getByText("Not confirmed")).toBeTruthy();
    expect(within(row("laptop")).getByText("Save could not be confirmed. Check laptop's page once it reports again.")).toBeTruthy();
    expectNoToken(client);
    await report({ [ME]: holding(["octo"]) });
    expect(within(row("laptop")).getByText("Not confirmed")).toBeTruthy();
    await report({ [OTHER]: holding(["octo"]) });
    expect(within(row("laptop")).getByText("Token stored")).toBeTruthy();
    expect(screen.getByText("2 of 3 machines confirmed")).toBeTruthy();
  });

  it("claims no save when the only machine sent to gave no answer", async () => {
    await show({ machines: [studio, laptop], answers: [json(504, { error: "no answer" })] });
    press("Add token");
    await send();
    expect(within(row("laptop")).getByText("Not confirmed")).toBeTruthy();
    expect(body()).not.toMatch(/Token saved|failed/);
  });

  it("reads No token once a machine that saved it reports it gone", async () => {
    const { report } = await show({ machines: [studio, laptop], answers: [stored()] });
    press("Add token");
    await send();
    await report({ [OTHER]: holding(["octo"]) });
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
    await report({ [OTHER]: holding([]) });
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
  });

  it("leaves the token nowhere after a success, a refusal and a lost answer", async () => {
    const lines: unknown[] = [];
    const spies = (["log", "info", "warn", "error", "debug"] as const).map((level) => vi.spyOn(console, level).mockImplementation((...said) => void lines.push(said)));
    const lost = Promise.reject<Response>(new TypeError(`failed ${TOKEN}`));
    lost.catch(() => {});
    const { client, router } = await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [stored(), refusal("no"), lost] });
    press("Add token");
    await send();
    expect(screen.getByText("1 saved · 1 failed")).toBeTruthy();
    expect(within(row("tower")).getByText("Not confirmed")).toBeTruthy();
    expectNoToken(client);
    expect(router.state.location.href).toBe("/settings/credentials");
    expect(JSON.stringify(lines)).not.toContain(TOKEN);
    for (const spy of spies) spy.mockRestore();
  });

  it("sends to no machine left once the page is left", async () => {
    const first = pending();
    const { calls, unmount } = await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [first.promise, stored(), stored()] });
    press("Add token");
    await send();
    unmount();
    await first.resolve(stored());
    expect(calls).toHaveLength(1);
  });

  it("keeps sending when the first save is reported while the rest are out", async () => {
    const second = pending();
    const { calls, report } = await show({ machines: [studio, laptop], held: {}, fallback: "", answers: [stored(), second.promise] });
    await waitFor(() => expect(login()).toBeTruthy());
    type(login(), "octo");
    await send();
    await report({ [ME]: holding(["octo"]) });
    expect(within(choice("laptop")).getByText("Storing…")).toBeTruthy();
    await second.resolve(stored());
    expect(calls).toHaveLength(2);
    expect(screen.getByText("Token saved on 2 machines")).toBeTruthy();
  });
});
