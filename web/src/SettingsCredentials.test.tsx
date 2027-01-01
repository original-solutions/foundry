import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, FactoryOverview, MachineHeld } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { SettingsCredentials } from "./SettingsCredentials";
import { SettingsBack } from "./SettingsMap";
import { ME, OTHER, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type FakeDaemon } from "./test-utils";

const ATTIC = "machine-3";
const OLD = "machine-4";
const TOKEN = "ghp_known_token";

let phone = false;
let menu = false;

beforeEach(() => {
  phone = false;
  menu = false;
  localStorage.clear();
  sessionStorage.clear();
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 720px)" ? menu || !phone : query === "(min-width: 768px)" && !phone, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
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
  waiting?: boolean;
  synced?: boolean;
  factory?: () => Response | Promise<Response>;
}

async function show({ machines = mixed, held = { [ME]: holding(["octo"]), [OTHER]: holding(["Work-Bot"]) }, capabilities = speaking, fallback = "octo", answers = [], factory = overview(fallback), waiting = false, synced = true }: Setup = {}) {
  const daemon: FakeDaemon = fakeDaemon({ "GET /api/factory": factory }, ...answers);
  let report: (next: Record<string, MachineHeld>) => void = () => {};
  let fleet: (next: MachineView[]) => void = () => {};
  function Shell() {
    const [now, setNow] = useState(held);
    const [listed, setListed] = useState(machines);
    fleet = setListed;
    report = (next) => setNow((was) => ({ ...was, ...next }));
    const state = { ...emptyState, synced, settings: settings(), held: now, capabilities };
    return (
      <>
        <SettingsBack groups={[]} where={{ category: "credentials", deeper: false }} parent={undefined} />
        <SettingsCredentials {...pageProps({ state, machines: listed, here: ME })} />
      </>
    );
  }
  const view = await renderApp(<Shell />, "/settings/credentials");
  if (!waiting) await waitFor(() => expect(view.client.getQueryState(["factory"])?.status).toMatch(/success|error/));
  return { ...view, ...daemon, report: (next: Record<string, MachineHeld>) => act(async () => report(next)), relist: (next: MachineView[]) => act(async () => fleet(next)) };
}

const accounts = () => within(screen.getByRole("list", { name: "GitHub accounts" })).queryAllByRole("button");
const account = (name: RegExp) => within(screen.getByRole("list", { name: "GitHub accounts" })).getByRole("button", { name });
const bar = (name: RegExp) => [...account(name).querySelectorAll("[data-segment]")].map((s) => s.getAttribute("data-segment"));
const list = () => screen.getByRole("list", { name: "Machine access" });
const row = (name: string) => within(list()).getByRole("listitem", { name });
const linked = (name: string) => within(row(name)).queryByRole("link", { name })?.getAttribute("href");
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
const add = () => screen.getByRole<HTMLButtonElement>("button", { name: /^Add (token )?on/ });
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

  it("draws a lock only beside a machine that cannot take a token", async () => {
    await show();
    const icons = (name: string) => row(name).querySelectorAll("svg").length;
    expect(icons("attic")).toBe(2);
    expect(icons("old")).toBe(2);
    expect(icons("laptop")).toBe(0);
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

  it("links a machine that last reported the token though it cannot be reached or needs an update", async () => {
    await show({ held: { [ATTIC]: holding(["octo"]), [OLD]: holding(["octo"]) } });
    expect(within(row("attic")).getByText("Offline")).toBeTruthy();
    expect(linked("attic")).toBe(`/settings/machines/${ATTIC}`);
    expect(within(row("old")).getByText("Update needed")).toBeTruthy();
    expect(linked("old")).toBe(`/settings/machines/${OLD}`);
    expect(linked("studio")).toBeUndefined();
  });

  it.each([
    ["Save failed", () => refusal("The store is locked.")],
    ["Not confirmed", () => json(504, { error: "no answer" })],
  ])("links a machine that still holds the earlier token when its replacement reads %s, and not one that holds none", async (word, answer) => {
    await show({ machines: [studio, laptop], held: { [ME]: holding(["octo"]) }, answers: [answer(), answer()] });
    press("Add token");
    fireEvent.click(box("studio"));
    await send();
    for (const name of ["studio", "laptop"]) expect(within(row(name)).getByText(word)).toBeTruthy();
    expect(linked("studio")).toBe(`/settings/machines/${ME}`);
    expect(linked("laptop")).toBeUndefined();
  });

  it("links a machine whose save no report has confirmed yet, also once it is offline", async () => {
    const { relist } = await show({ machines: [studio, laptop], held: {}, answers: [stored(), stored()] });
    press("Add token");
    await send();
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
    expect(linked("laptop")).toBe(`/settings/machines/${OTHER}`);
    await relist([studio, { ...laptop, status: "offline" }]);
    expect(within(row("laptop")).getByText("Offline")).toBeTruthy();
    expect(linked("laptop")).toBe(`/settings/machines/${OTHER}`);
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
    expect(within(choices()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["studioAlready stored", "laptopAdd tokenSelected", "atticOffline", "oldUpdate needed"]);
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

describe("the page on a desktop", () => {
  it("gives every account an arrow, the chosen one too", async () => {
    await show();
    const arrows = [/^octo/, /^Work-Bot/].map((name) => account(name).querySelector("svg")!.getAttribute("viewBox"));
    expect(arrows).toEqual(["0 0 16 16", "0 0 16 16"]);
  });
});

describe("the page on a phone", () => {
  beforeEach(() => {
    phone = true;
  });

  const back = () => screen.queryByRole<HTMLButtonElement>("button", { name: "Credentials" });

  it("gives the page to the form, with a way back to the accounts that empties the token", async () => {
    await show();
    expect(back()).toBeNull();
    press("Add token");
    expect(screen.queryByRole("list", { name: "GitHub accounts" })).toBeNull();
    expect(screen.queryByText("One entry, local copies")).toBeNull();
    type(token(), TOKEN);
    press("Credentials");
    expect(back()).toBeNull();
    expect(accounts()).toHaveLength(2);
    press("Add token");
    expect(token().value).toBe("");
  });

  it("has no way back while a token is sent, and returns to the accounts once it is", async () => {
    const answer = pending();
    await show({ answers: [answer.promise] });
    press("Add token");
    await send();
    expect(back()!.disabled).toBe(true);
    await answer.resolve(stored());
    expect(back()).toBeNull();
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
  });

  it("has no way back from the first account, which has no list behind it", async () => {
    await show({ held: {}, fallback: "" });
    expect(screen.getByRole("heading", { name: "Share a token" })).toBeTruthy();
    expect(back()).toBeNull();
  });

  it("keeps the accounts beside the form where the settings menu hides the back row", async () => {
    menu = true;
    await show();
    press("Add token");
    expect(screen.getByRole("heading", { name: "Share a token" })).toBeTruthy();
    expect(accounts()).toHaveLength(2);
    expect(screen.getByRole("button", { name: "Add account" })).toBeTruthy();
    expect(back()).toBeNull();
    press("Add account");
    expect(login().value).toBe("");
  });

  it("hides the page's head only while the form has the back row above it", async () => {
    const hidden = () => screen.getByRole("region", { name: "Credentials" }).querySelector("header")!.classList.contains("hidden");
    await show();
    expect(hidden()).toBe(false);
    press("Add token");
    expect(hidden()).toBe(true);
    press("Cancel");
    expect(hidden()).toBe(false);
  });

  const projectLinks = () => screen.getAllByRole("link", { name: /^Project login/ }).map((link) => link.getAttribute("href"));

  it("links to the project logins once, beside an account or its form", async () => {
    menu = true;
    await show();
    expect(projectLinks()).toEqual(["/settings/projects"]);
    press("Add token");
    expect(projectLinks()).toEqual(["/settings/projects"]);
  });

  it("links to the project logins before the first account", async () => {
    await show({ held: {}, fallback: "" });
    expect(projectLinks()).toEqual(["/settings/projects"]);
  });

  it("links to the project logins when nothing is stored and the default login cannot be read", async () => {
    await show({ held: {}, factory: () => json(500, { error: "the disk is full" }) });
    expect(screen.getByRole("alert").textContent).toContain("the disk is full");
    expect(projectLinks()).toEqual(["/settings/projects"]);
  });

  it("calls the default account Default, and only speaks the note on project overrides", async () => {
    await show();
    expect(within(account(/^octo/)).getByText("Default")).toBeTruthy();
    expect(within(account(/^octo/)).queryByText("Project default")).toBeNull();
    expect(within(account(/^Work-Bot/)).getByText("Available for project overrides").classList.contains("sr-only")).toBe(true);
  });

  it("ticks the chosen account and gives the others an arrow", async () => {
    await show();
    const icon = (name: RegExp) => account(name).querySelector("svg")!.getAttribute("viewBox");
    const tick = "0 0 14 14";
    const arrow = "0 0 16 16";
    expect([icon(/^octo/), icon(/^Work-Bot/)]).toEqual([tick, arrow]);
    fireEvent.click(account(/^Work-Bot/));
    expect([icon(/^octo/), icon(/^Work-Bot/)]).toEqual([arrow, tick]);
  });

  it("leaves the word Selected off a checked machine", async () => {
    await show();
    press("Add token");
    expect(ticked()).toEqual(["laptop"]);
    expect(choice("laptop").textContent).toBe("laptopAdd token");
  });

  it("counts one machine that needs a token as one", async () => {
    await show({ machines: [studio, laptop] });
    expect(screen.getByText("1 machine needs a token")).toBeTruthy();
  });

  it("says what the phone design says, and keeps every link", async () => {
    await show({ machines: three, capabilities: allSpeaking, held: { [ME]: holding(["octo"]) } });
    expect(screen.getByText("2 machines need a token")).toBeTruthy();
    expect(screen.getByText("Enter once. Each selected machine stores a copy.")).toBeTruthy();
    expect(screen.getByText("Offline machines and machines that need an update cannot receive a token.")).toBeTruthy();
    expect(screen.getByRole("link", { name: "Machine settings" }).getAttribute("href")).toBe("/settings/machines");
    expect(screen.getByRole("link", { name: "Project logins" }).getAttribute("href")).toBe("/settings/projects");
    press("Add token");
    expect(screen.getByRole("button", { name: "Add on 2 machines" })).toBeTruthy();
    expect(screen.getByText("Checking an existing login replaces its token on that machine only.")).toBeTruthy();
  });
});

describe("the parts a pointer and a keyboard reach", () => {
  it("keeps the same checkbox, and the focus on it, when a machine with a token is checked", async () => {
    await show();
    press("Add token");
    const before = box("studio");
    before.focus();
    fireEvent.click(before);
    expect(box("studio")).toBe(before);
    expect(before.checked).toBe(true);
    expect(document.activeElement).toBe(before);
  });

  it("draws an arrow only on a row that opens its machine", async () => {
    await show({ held: { [ME]: holding(["octo"]), [ATTIC]: holding(["octo"]) } });
    const arrows = within(list()).getAllByRole("listitem").filter((li) => li.querySelector("[data-open-machine]")).map((li) => li.getAttribute("aria-label"));
    expect(arrows).toEqual(["studio"]);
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
    expect(screen.getByText("The token field was cleared. Offline and outdated machines were skipped.")).toBeTruthy();
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
    expectNoToken(client);
  });

  it("does not speak of skipped machines when none were", async () => {
    await show({ machines: [studio, laptop], answers: [stored()] });
    press("Add token");
    await send();
    expect(screen.getByText("Token saved on 1 machine")).toBeTruthy();
    expect(screen.getByText("The token field was cleared.")).toBeTruthy();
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

    press("Retry failed machine");
    expect(ticked()).toEqual(["laptop"]);
    press("Cancel");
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

  it("checks one machine alone from its own Retry when several failed", async () => {
    await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [stored(), refusal("no"), refusal("no")] });
    press("Add token");
    await send();
    fireEvent.click(within(row("tower")).getByRole("button", { name: "Retry tower" }));
    expect(ticked()).toEqual(["tower"]);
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

describe("a report", () => {
  const lost = () => json(504, { error: "no answer" });
  const laptopSaves = async (setup: Setup) => {
    const answer = pending();
    const shown = await show({ machines: [studio, laptop], answers: [answer.promise], ...setup });
    press(/^(Add token|Manage tokens)$/);
    if (!box("laptop").checked) fireEvent.click(box("laptop"));
    await send();
    return { ...shown, answer };
  };

  it("is no report when every machine's holdings are only sent again", async () => {
    const holdings = () => ({ [ME]: holding(["octo"]), [OTHER]: holding(["Work-Bot"]), [ATTIC]: holding([]) });
    const { report } = await show({ machines: three, capabilities: allSpeaking, held: holdings(), answers: [lost(), stored()] });
    press("Add token");
    await send();
    await report(holdings());
    expect(within(row("laptop")).getByText("Not confirmed")).toBeTruthy();
    expect(within(row("tower")).getByText("Token saved")).toBeTruthy();
    await report({ [OTHER]: holding(["Work-Bot", "zed"]) });
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
  });

  it("that brings the login before the answer is lost leaves the token stored", async () => {
    const { report, answer } = await laptopSaves({});
    await report({ [OTHER]: holding(["Work-Bot", "octo"]) });
    await answer.resolve(lost());
    expect(within(row("laptop")).getByText("Token stored")).toBeTruthy();
    expect(body()).not.toContain("Not confirmed");
  });

  it("that brings the login before the answer refuses it leaves the save failed, also after the next report", async () => {
    const { report, answer } = await laptopSaves({});
    await report({ [OTHER]: holding(["Work-Bot", "octo"]) });
    await answer.resolve(refusal("no"));
    expect(within(row("laptop")).getByText("Save failed")).toBeTruthy();
    await report({ [OTHER]: holding(["Work-Bot", "octo", "zed"]) });
    expect(within(row("laptop")).getByText("Save failed")).toBeTruthy();
  });

  it("that brings the login before it is saved counts, so a later one without it reads No token", async () => {
    const { report, answer } = await laptopSaves({});
    await report({ [OTHER]: holding(["Work-Bot", "octo"]) });
    await answer.resolve(stored());
    await report({ [OTHER]: holding(["Work-Bot"]) });
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
  });

  it("without the login after it was replaced reads No token", async () => {
    const { report, answer } = await laptopSaves({ held: { [ME]: holding(["octo"]), [OTHER]: holding(["octo"]) } });
    await answer.resolve(stored());
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
    await report({ [OTHER]: holding(["Work-Bot"]) });
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
  });

  it("before a lost answer confirms no replacement on a machine that already held the login", async () => {
    const { report, answer } = await laptopSaves({ held: { [ME]: holding(["octo"]), [OTHER]: holding(["octo"]) } });
    await report({ [OTHER]: holding(["octo", "zed"]) });
    await answer.resolve(lost());
    expect(within(row("laptop")).getByText("Not confirmed")).toBeTruthy();
  });
});

describe("a report about a machine whose turn has not come", () => {
  const turn = async (answers: Response[]) => {
    const first = pending();
    const view = await show({ machines: [studio, laptop], held: {}, answers: [first.promise, ...answers] });
    press("Add token");
    await send();
    await view.report({ [OTHER]: holding(["octo", "OCTO"], "zed") });
    await first.resolve(stored());
    return view;
  };

  it("is what its save goes by, so every copy it now holds is replaced", async () => {
    const { calls } = await turn([stored(), stored()]);
    expect(calls.map((c) => c.body)).toEqual(["octo", "octo", "OCTO"].map((held) => ({ name: `github:${held}`, value: TOKEN })));
  });

  it("does not clear the refusal of a login it reported before its turn", async () => {
    const { report } = await turn([refusal("the disk is full"), refusal("the disk is full")]);
    await report({ [OTHER]: holding(["octo", "OCTO", "bot"], "zed") });
    expect(within(row("laptop")).getByText("Save failed")).toBeTruthy();
  });
});

describe("a machine that goes offline after its save", () => {
  const away = [studio, { ...laptop, status: "offline" as const }, tower];
  const sent = async (...answers: Response[]) => {
    const shown = await show({ machines: three, capabilities: allSpeaking, held: {}, answers });
    press("Add token");
    await send();
    return shown;
  };

  it("reads Offline with no Retry over its refusal, and offers the retry again once it is back", async () => {
    const { relist } = await sent(stored(), refusal("The store is locked."), stored());
    await relist(away);
    expect(row("laptop").textContent).toBe("laptopOffline");
    expect(screen.queryByRole("button", { name: /^Retry/ })).toBeNull();
    expect(bar(/^octo/)).toEqual(["none", "none", "none"]);
    expect(within(screen.getByRole("alert")).getByText("2 saved · 1 failed")).toBeTruthy();
    expect(within(screen.getByRole("alert")).getByText("laptop did not save the token.")).toBeTruthy();
    await relist(three);
    expect(within(row("laptop")).getByRole("button", { name: "Retry laptop" })).toBeTruthy();
  });

  it("is left out of the retry when another machine failed too", async () => {
    const { relist } = await sent(stored(), refusal("no"), refusal("no"));
    await relist(away);
    expect(screen.getByText("laptop and tower did not save the token. Enter it again to retry only tower.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Retry failed machines" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Retry tower" }));
    expect(ticked()).toEqual(["tower"]);
  });

  it("reads Offline over a save that could not be confirmed", async () => {
    const { relist } = await sent(stored(), json(504, { error: "no answer" }), stored());
    await relist(away);
    expect(row("laptop").textContent).toBe("laptopOffline");
  });
});

describe("the login's spelling", () => {
  it("counts a machine as missing the token when its default login is another spelling than the one it holds", async () => {
    const { calls } = await show({ machines: [studio], held: { [ME]: holding(["fm_bot"], "FM_BOT") }, fallback: "FM_BOT", answers: [stored(), stored()] });
    expect(screen.getByText("1 machine can receive this login")).toBeTruthy();
    expect(within(row("studio")).getByText("No token")).toBeTruthy();
    expect(linked("studio")).toBeUndefined();
    expect(account(/^FM_BOT/).textContent).toBe("FM_BOTProject default0 of 1");
    expect(bar(/^FM_BOT/)).toEqual(["none"]);
    expect(screen.getByText("0 of 1 machines confirmed")).toBeTruthy();
    press("Add token");
    expect(within(choice("studio")).getByText("Add token")).toBeTruthy();
    expect(ticked()).toEqual(["studio"]);
    await send();
    expect(calls.map((c) => c.body)).toEqual([{ name: "github:FM_BOT", value: TOKEN }, { name: "github:fm_bot", value: TOKEN }]);
  });

  it("clears a failed save once the machine reports the spelling its default uses", async () => {
    const { report } = await show({ machines: [studio], held: { [ME]: holding(["fm_bot"], "FM_BOT") }, fallback: "FM_BOT", answers: [json(400, { error: "the disk is full" }), stored()] });
    press("Add token");
    await send();
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
    await report({ [ME]: holding(["fm_bot", "zed"], "FM_BOT") });
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
    await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
    expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    expect(account(/^FM_BOT/).textContent).toBe("FM_BOTProject default1 of 1");
  });

  const missing = () => ({ machines: [studio], held: { [ME]: holding(["fm_bot"], "FM_BOT") }, fallback: "FM_BOT" });

  it("reads Token stored when the machine reports its default's spelling before the answer is lost", async () => {
    const answer = pending();
    const { report } = await show({ ...missing(), answers: [answer.promise, stored()] });
    press("Add token");
    await send();
    await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
    await answer.resolve(json(504, { error: "no answer" }));
    expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    expect(screen.getByText("1 of 1 machines confirmed")).toBeTruthy();
  });

  it("still reads Token saved after a report that lacks the spelling just stored", async () => {
    const { report } = await show({ ...missing(), answers: [stored(), stored()] });
    press("Add token");
    await send();
    await report({ [ME]: holding(["fm_bot", "zed"], "FM_BOT") });
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
    await report({ [ME]: holding(["FM_BOT", "fm_bot", "zed"], "FM_BOT") });
    expect(account(/^FM_BOT/).textContent).toBe("FM_BOTProject default1 of 1");
  });

  it.each([
    ["no token", []],
    ["the token only in the case typed", ["fm_bot"]],
  ])("is the listed account's when Add account is given another case and the machine holds %s", async (_, logins) => {
    const { calls, report } = await show({ ...missing(), held: { [ME]: holding(logins, "FM_BOT") }, answers: [stored(), stored()] });
    press("Add account");
    type(login(), " fm_bot ");
    expect(login().value).toBe(" fm_bot ");
    expect(within(choice("studio")).getByText("Add token")).toBeTruthy();
    expect(ticked()).toEqual(["studio"]);
    await send();
    expect(calls.map((c) => c.body)).toEqual(["FM_BOT", ...logins].map((held) => ({ name: `github:${held}`, value: TOKEN })));
    await report({ [ME]: holding(["FM_BOT", ...logins], "FM_BOT") });
    expect(account(/^FM_BOT/).textContent).toBe("FM_BOTProject default1 of 1");
    expect(screen.getByText("1 of 1 machines confirmed")).toBeTruthy();
  });

  describe("on a machine whose own default is another case than the one listed", () => {
    const split = (studioHolds: string[]) => ({ machines: [laptop, studio], held: { [OTHER]: holding(["fm_bot"]), [ME]: holding(studioHolds, "FM_BOT") } });
    const cases: [string, string[]][] = [
      ["no token", []],
      ["the token only in the case listed", ["fm_bot"]],
    ];

    it.each(cases)("is that default's when Add account is given it and the machine holds %s", async (_, logins) => {
      const { calls, report } = await show({ ...split(logins), answers: [stored(), stored()] });
      press("Add account");
      type(login(), "FM_BOT");
      expect(within(choice("laptop")).getByText("Already stored")).toBeTruthy();
      expect(within(choice("studio")).getByText("Add token")).toBeTruthy();
      expect(ticked()).toEqual(["studio"]);
      await send();
      expect(calls.map((c) => c.body)).toEqual(["FM_BOT", ...logins].map((held) => ({ name: `github:${held}`, value: TOKEN })));
      expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", ...logins], "FM_BOT") });
      expect(account(/^fm_bot/i).textContent).toMatch(/2 of 2$/);
      expect(screen.getByText("2 of 2 machines confirmed")).toBeTruthy();
    });

    it.each(cases)("is that default's from the listed account when the machine holds %s", async (_, logins) => {
      const { calls } = await show({ ...split(logins), answers: [stored(), stored(), stored()] });
      press(/^fm_bot/i);
      expect(within(row("studio")).getByText("No token")).toBeTruthy();
      expect(linked("studio")).toBeUndefined();
      expect(bar(/^fm_bot/i)).toEqual(["none", "confirmed"]);
      expect(screen.getByText("1 of 2 machines confirmed")).toBeTruthy();
      press("Add token");
      expect(ticked()).toEqual(["studio"]);
      fireEvent.click(box("laptop"));
      await send();
      expect(calls.map((c) => [c.url.includes(ME) ? "studio" : "laptop", c.body])).toEqual([...["FM_BOT", ...logins].map((held) => ["studio", { name: `github:${held}`, value: TOKEN }]), ["laptop", { name: "github:fm_bot", value: TOKEN }]]);
    });

    it("keeps a failed save until the machine reports that default's spelling", async () => {
      const { report } = await show({ ...split([]), answers: [refusal("the disk is full")] });
      press("Add account");
      type(login(), "FM_BOT");
      await send();
      await report({ [ME]: holding(["fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });
  });

  it("still reads Save failed after a report of its default's when that answer was lost and the copy it held was refused", async () => {
    const { calls, report } = await show({ machines: [studio], held: { [ME]: holding(["fm_bot", "octo"], "FM_BOT") }, answers: [json(504, { error: "no answer" }), refusal("the disk is full")] });
    press(/^fm_bot/i);
    press("Add token");
    await send();
    expect(calls.map((c) => c.body)).toEqual([{ name: "github:FM_BOT", value: TOKEN }, { name: "github:fm_bot", value: TOKEN }]);
    await report({ [ME]: holding(["FM_BOT", "fm_bot", "octo"], "FM_BOT") });
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
  });

  it.each([
    ["its own default is one of them", "FM_BOT"],
    ["its own default is another login", "octo"],
  ])("is every one the machine holds when its token is replaced and %s", async (_, own) => {
    const { calls } = await show({ machines: [studio], held: { [ME]: holding(["FM_BOT", "fm_bot", "octo"], own) }, answers: [stored(), stored()] });
    press(/^fm_bot/i);
    press("Manage tokens");
    fireEvent.click(box("studio"));
    await send();
    expect(calls.map((c) => c.body)).toEqual([{ name: "github:FM_BOT", value: TOKEN }, { name: "github:fm_bot", value: TOKEN }]);
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
  });

  it("keeps a refusal to replace one copy while the machine's reports show no more of it", async () => {
    const { report } = await show({ machines: [studio], held: { [ME]: holding(["fm_bot", "octo"], "FM_BOT") }, answers: [stored(), refusal("the disk is full")] });
    press(/^fm_bot/i);
    press("Add token");
    await send();
    await report({ [ME]: holding(["FM_BOT", "fm_bot", "octo"], "FM_BOT") });
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
    expect(screen.getByText("1 of 1 machines confirmed")).toBeTruthy();
    await report({ [ME]: holding(["FM_BOT", "octo"], "FM_BOT") });
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
    await report({ [ME]: holding(["FM_BOT", "fm_bot", "octo"], "FM_BOT") });
    expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
  });

  describe("on a machine whose own default is another case than the project default", () => {
    const split = (studioHolds: string[], answers: Setup["answers"] = [stored(), stored()]) => ({ machines: [studio, laptop], held: { [ME]: holding(studioHolds, "FM_BOT"), [OTHER]: holding(["fm_bot"]) }, fallback: "fm_bot", answers });
    const both = [
      { name: "github:fm_bot", value: TOKEN },
      { name: "github:FM_BOT", value: TOKEN },
    ];

    const replace = () => {
      press("Manage tokens");
      fireEvent.click(box("studio"));
    };

    it("is stored as both when the machine holds no token, and confirmed once either is reported", async () => {
      const { calls, report, client } = await show(split([]));
      expect(account(/^fm_bot/).textContent).toBe("fm_botProject default1 of 2");
      expect(bar(/^fm_bot/)).toEqual(["none", "confirmed"]);
      expect(within(row("studio")).getByText("No token")).toBeTruthy();
      expect(linked("studio")).toBeUndefined();
      press("Add token");
      expect(within(choice("studio")).getByText("Add token")).toBeTruthy();
      expect(ticked()).toEqual(["studio"]);
      expect(add().textContent).toBe("Add token on 1 machine");
      await send();
      expect(calls.map((c) => c.body)).toEqual(both);
      expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
      expect(screen.getByText("Token saved on 1 machine")).toBeTruthy();
      expectNoToken(client);
      await report({ [ME]: holding(["fm_bot"], "FM_BOT") });
      expect(screen.getByText("2 of 2 machines confirmed")).toBeTruthy();
      await report({ [ME]: holding([], "FM_BOT") });
      expect(within(row("studio")).getByText("No token")).toBeTruthy();
    });

    it.each([
      ["the project default's", ["fm_bot"]],
      ["its own default's", ["FM_BOT"]],
    ])("holds the account's token when it is only in %s, and a replacement is sent as both", async (_, logins) => {
      const { calls, report } = await show(split(logins));
      expect(account(/^fm_bot/).textContent).toBe("fm_botProject default2 of 2");
      expect(bar(/^fm_bot/)).toEqual(["confirmed", "confirmed"]);
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
      expect(linked("studio")).toBe(`/settings/machines/${ME}`);
      expect(screen.getByText("2 of 2 machines confirmed")).toBeTruthy();
      press("Manage tokens");
      expect(within(choice("studio")).getByText("Already stored")).toBeTruthy();
      expect(ticked()).toEqual([]);
      fireEvent.click(box("studio"));
      await send();
      expect(calls.map((c) => c.body)).toEqual(both);
      await report({ [ME]: holding([...logins, "zed"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
      expect(screen.getByText("2 of 2 machines confirmed")).toBeTruthy();
    });

    it("is replaced as both when the machine holds both", async () => {
      const { calls } = await show(split(["FM_BOT", "fm_bot"]));
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
      expect(screen.getByText("2 of 2 machines confirmed")).toBeTruthy();
      replace();
      await send();
      expect(calls.map((c) => c.body)).toEqual(both);
    });

    it("is stored as both when Add account is given the machine's own case", async () => {
      const { calls } = await show(split([]));
      press("Add account");
      type(login(), "FM_BOT");
      expect(ticked()).toEqual(["studio"]);
      await send();
      expect(calls.map((c) => c.body)).toEqual(both);
    });

    it("reads Save failed when only the second is refused, until the machine reports that one, and Retry sends both", async () => {
      const { calls, report, client } = await show(split([], [stored(), refusal("the disk is full"), stored(), stored()]));
      press("Add token");
      await send();
      expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
      expect(screen.getByText("0 saved · 1 failed")).toBeTruthy();
      expectNoToken(client);
      await report({ [ME]: holding(["fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
      press("Retry studio");
      await send();
      expect(calls.map((c) => c.body)).toEqual([...both, ...both]);
      expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
    });

    const lost = () => json(504, { error: "no answer" });
    const outcomes: [string, string, () => Response][] = [
      ["Save failed", "refused", () => refusal("the disk is full")],
      ["Not confirmed", "unanswered", lost],
    ];

    it.each(outcomes)("still reads %s after a report that shows only the first when the second is %s", async (reads, _, second) => {
      const { report } = await show(split(["FM_BOT"], [stored(), second()]));
      replace();
      await send();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText(reads)).toBeTruthy();
      expect(screen.getByText("2 of 2 machines confirmed")).toBeTruthy();
    });

    it.each(outcomes)("reads %s when the first is reported while the second is out and then %s", async (reads, _, second) => {
      const answer = pending();
      const { report } = await show(split(["FM_BOT"], [stored(), answer.promise]));
      replace();
      await send();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      await answer.resolve(second());
      expect(within(row("studio")).getByText(reads)).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", "fm_bot", "zed"], "FM_BOT") });
      expect(within(row("studio")).getByText(reads === "Not confirmed" ? "Token stored" : reads)).toBeTruthy();
    });

    it("sends the second it holds when the answer to the first is lost, and reads Token stored once the first is reported", async () => {
      const { calls, report, client } = await show(split(["FM_BOT"], [lost(), stored()]));
      replace();
      await send();
      expect(calls.map((c) => c.body)).toEqual(both);
      expect(within(row("studio")).getByText("Not confirmed")).toBeTruthy();
      expectNoToken(client);
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    it.each(outcomes)("still reads %s once the first is reported when its answer was lost and the second is %s", async (reads, _, second) => {
      const { report } = await show(split(["FM_BOT"], [lost(), second()]));
      replace();
      await send();
      expect(within(row("studio")).getByText(reads)).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText(reads)).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", "fm_bot", "zed"], "FM_BOT") });
      expect(within(row("studio")).getByText(reads === "Not confirmed" ? "Token stored" : reads)).toBeTruthy();
    });

    it.each(outcomes)("still reads %s when the first is reported before both answers, the first lost and the second %s", async (reads, _, second) => {
      const first = pending();
      const { report } = await show(split(["FM_BOT"], [first.promise, second()]));
      replace();
      await send();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      await first.resolve(lost());
      expect(within(row("studio")).getByText(reads)).toBeTruthy();
    });

    it("reads Not confirmed once the refused one of the two is reported and the unanswered one is not", async () => {
      const { report } = await show(split(["FM_BOT"], [refusal("the disk is full"), lost()]));
      replace();
      await send();
      expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
      expect(row("studio").textContent).toContain("the disk is full");
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Not confirmed")).toBeTruthy();
      expect(row("studio").textContent).not.toContain("the disk is full");
    });

    it.each(outcomes)("stops reading %s once the machine reports the second it did not hold", async (reads, _, second) => {
      const { report } = await show(split([], [stored(), second()]));
      press("Add token");
      await send();
      await report({ [ME]: holding(["fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText(reads)).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    it("stops reading Not confirmed at the report after the one that shows the first", async () => {
      const { report } = await show(split(["FM_BOT"], [stored(), lost()]));
      replace();
      await send();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      await report({ [ME]: holding(["FM_BOT", "fm_bot", "zed"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    it("stops reading Not confirmed at any report when the machine already held both", async () => {
      const { report } = await show(split(["FM_BOT", "fm_bot"], [stored(), lost()]));
      replace();
      await send();
      expect(within(row("studio")).getByText("Not confirmed")).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", "fm_bot", "zed"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    it("stops reading Save failed once the machine reports the first, when the first was refused", async () => {
      const { report } = await show(split(["FM_BOT"], [refusal("the disk is full"), stored()]));
      replace();
      await send();
      await report({ [ME]: holding(["FM_BOT", "zed"], "FM_BOT") });
      expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    it("reads Token stored when the second is reported before its answer is lost", async () => {
      const answer = pending();
      const { report } = await show(split([], [stored(), answer.promise]));
      press("Add token");
      await send();
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      await answer.resolve(lost());
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    it.each(outcomes)("reads %s when the first is %s and it holds neither, without sending the second, and goes on to the next machine", async (reads, _, first) => {
      const { calls } = await show(split([], [first(), stored()]));
      press("Add token");
      fireEvent.click(box("laptop"));
      await send();
      expect(calls.map((c) => [c.url.includes(ME) ? "studio" : "laptop", c.body])).toEqual([
        ["studio", both[0]],
        ["laptop", both[0]],
      ]);
      expect(within(row("studio")).getByText(reads)).toBeTruthy();
      expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
    });

    it.each([
      ["the first", ["fm_bot"]],
      ["neither", []],
    ])("reads Not confirmed through every report that shows %s after an unanswered first, until the second that was held back is there", async (_, logins) => {
      const { report } = await show(split([], [lost()]));
      press("Add token");
      await send();
      for (const others of [[], ["zed"], ["bot", "zed"]]) {
        await report({ [ME]: holding([...logins, ...others], "FM_BOT") });
        expect(within(row("studio")).getByText("Not confirmed")).toBeTruthy();
      }
      await report({ [ME]: holding(["FM_BOT", ...logins], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    it("stops reading Not confirmed once the token is sent again as both", async () => {
      const { calls, report } = await show(split([], [lost(), stored(), stored()]));
      press("Add token");
      await send();
      await report({ [ME]: holding(["fm_bot"], "FM_BOT") });
      await report({ [ME]: holding(["fm_bot", "zed"], "FM_BOT") });
      replace();
      await send();
      expect(calls.slice(1).map((c) => c.body)).toEqual(both);
      expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
    });

    it("cannot be sent while the project default is unknown, and goes as both once it is read", async () => {
      const answer = pending();
      const { calls } = await show({ ...split([]), machines: [studio], waiting: true, factory: () => answer.promise });
      press("Add account");
      type(login(), "fm_bot");
      type(token(), TOKEN);
      expect(ticked()).toEqual(["studio"]);
      expect(add().disabled).toBe(true);
      fireEvent.submit(add().closest("form")!);
      expect(calls).toEqual([]);
      await answer.resolve(overview("fm_bot")());
      await waitFor(() => expect(add().disabled).toBe(false));
      await act(async () => fireEvent.click(add()));
      expect(calls.map((c) => c.body)).toEqual(both);
    });

    it("still reads Save failed when only the refused first is reported, since the second was not sent", async () => {
      const { report } = await show(split([], [refusal("the disk is full")]));
      press("Add token");
      await send();
      await report({ [ME]: holding(["fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
      expect(row("studio").textContent).toContain("the disk is full");
      await report({ [ME]: holding(["FM_BOT", "fm_bot"], "FM_BOT") });
      expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    });

    describe("and which folds a save onto a spelling it holds", () => {
      const starts: { holds: string[]; first: string[]; again: string[]; ends: string[] }[] = [
        { holds: [], first: ["fm_bot"], again: ["fm_bot", "FM_BOT"], ends: ["FM_BOT", "fm_bot"] },
        { holds: ["FM_BOT"], first: ["fm_bot", "FM_BOT"], again: ["fm_bot", "FM_BOT"], ends: ["FM_BOT"] },
        { holds: ["fm_bot"], first: ["fm_bot", "FM_BOT"], again: ["fm_bot", "FM_BOT"], ends: ["FM_BOT", "fm_bot"] },
        { holds: ["FM_BOT", "fm_bot"], first: ["fm_bot", "FM_BOT"], again: ["fm_bot", "FM_BOT"], ends: ["FM_BOT", "fm_bot"] },
        { holds: ["Fm_Bot"], first: ["fm_bot", "Fm_Bot"], again: ["fm_bot", "FM_BOT", "Fm_Bot"], ends: ["FM_BOT", "Fm_Bot"] },
        { holds: ["Fm_Bot", "fm_bot"], first: ["fm_bot", "FM_BOT", "Fm_Bot"], again: ["fm_bot", "FM_BOT", "Fm_Bot"], ends: ["FM_BOT", "Fm_Bot", "fm_bot"] },
        { holds: ["FM_BOT", "Fm_Bot"], first: ["fm_bot", "FM_BOT", "Fm_Bot"], again: ["fm_bot", "FM_BOT", "Fm_Bot"], ends: ["FM_BOT", "Fm_Bot"] },
      ];
      const faults: { fault: string; keeps: boolean; answer: () => Response }[] = [
        { fault: "refused", keeps: false, answer: () => refusal("the disk is full") },
        { fault: "lost on the way there", keeps: false, answer: lost },
        { fault: "stored and its answer lost", keeps: true, answer: lost },
      ];
      const rows = starts.flatMap((start) => faults.map((fault) => ({ ...start, ...fault, start: start.holds.join(" and ") || "none" })));

      it.each(rows)("a retry replaces every copy and adds each spelling it can, holding $start, with the first $fault", async ({ holds, first, again, ends, keeps, answer }) => {
        const { answer: route, report } = await show(split(holds));
        const kept = new Map(holds.map((login) => [login, "old"]));
        let sent: string[] = [];
        let faulty = true;
        route("POST /api/machines/:id/secrets", (init) => {
          const { name, value } = JSON.parse(init.body as string) as { name: string; value: string };
          const login = name.slice("github:".length);
          sent.push(login);
          const same = [...kept.keys()].sort().find((held) => held.toLowerCase() === login.toLowerCase());
          const under = kept.has(login) || login === "FM_BOT" ? login : (same ?? login);
          if (!faulty || keeps) kept.set(under, value);
          if (!faulty) return stored();
          faulty = false;
          return answer();
        });
        const open = () => {
          press(/^(Add token|Manage tokens|Retry failed machine)$/);
          if (!box("studio").checked) fireEvent.click(box("studio"));
        };
        open();
        await send();
        expect(sent).toEqual(first);
        await report({ [ME]: holding([...kept.keys()].sort(), "FM_BOT") });
        sent = [];
        open();
        await send("ghp_second_token");
        expect(sent).toEqual(again);
        expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
        expect([...kept].sort()).toEqual(ends.map((login) => [login, "ghp_second_token"]));
      });
    });

    it("reads Not confirmed when the answer to the second is lost", async () => {
      const { client } = await show(split([], [stored(), json(504, { error: "no answer" })]));
      press("Add token");
      await send();
      expect(within(row("studio")).getByText("Not confirmed")).toBeTruthy();
      expectNoToken(client);
    });

    it("is not sent a second time once the page is left", async () => {
      const first = pending();
      const { calls, unmount } = await show(split([], [first.promise, stored()]));
      press("Add token");
      await send();
      unmount();
      await first.resolve(stored());
      expect(calls).toHaveLength(1);
    });
  });

  it("is stored without the spaces typed around it", async () => {
    const { calls } = await show({ machines: [studio, laptop], answers: [stored(), stored()] });
    press("Add account");
    type(login(), " Docs-Bot ");
    await send();
    expect(calls.map((c) => c.body)).toEqual([
      { name: "github:Docs-Bot", value: TOKEN },
      { name: "github:Docs-Bot", value: TOKEN },
    ]);
  });

  it.each(["constructor", "__proto__"])("may be %s", async (name) => {
    await show({ machines: [studio], answers: [stored()] });
    press("Add account");
    type(login(), name);
    expect(ticked()).toEqual(["studio"]);
    await send();
    expect(account(new RegExp(`^${name}`)).textContent).toBe(`${name}Added to the fleet0 of 1`);
    expect(screen.getByText("Token saved on 1 machine")).toBeTruthy();
  });
});

describe("leaving the form", () => {
  it("for a new account clears the token", async () => {
    const { client } = await show();
    press("Add token");
    type(token(), TOKEN);
    press("Add account");
    expect(login().value).toBe("");
    expect(token().value).toBe("");
    expectNoToken(client);
  });

  it("for another account clears the token", async () => {
    const { client } = await show();
    press("Add token");
    type(token(), TOKEN);
    press(/^Work-Bot/);
    expectNoToken(client);
    press("Add token");
    expect(login().value).toBe("Work-Bot");
    expect(token().value).toBe("");
  });

  it("puts the focus on the account's name after Cancel and after a save", async () => {
    await show({ answers: [stored()] });
    press("Add token");
    expect(document.activeElement).toBe(token());
    press("Cancel");
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "octo" }));
    press("Add token");
    await send();
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "octo" }));
  });

  it("puts the focus on the form's title when there is no account to go back to", async () => {
    await show({ held: {}, fallback: "" });
    await waitFor(() => expect(login()).toBeTruthy());
    expect(document.activeElement).toBe(document.body);
    login().focus();
    press("Cancel");
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "Add GitHub account" }));
  });

  it("leaves the focus where a person moved it", async () => {
    await show();
    press("Add token");
    account(/^Work-Bot/).focus();
    press(/^Work-Bot/);
    expect(document.activeElement).toBe(account(/^Work-Bot/));
  });
});

describe("what a screen reader hears", () => {
  it("is each machine's outcome while the rest are out", async () => {
    const last = pending();
    await show({ machines: three, capabilities: allSpeaking, held: {}, answers: [stored(), refusal("no"), last.promise] });
    press("Add token");
    expect(within(choices()).queryByRole("status")).toBeNull();
    await send();
    expect(within(choice("studio")).getByRole("status").textContent).toBe("Token saved");
    expect(within(choice("laptop")).getByRole("alert").textContent).toBe("Save failed");
    expect(within(choice("tower")).getByRole("status").textContent).toBe("Storing…");
    await last.resolve(stored());
  });

  it("is a lost answer while the rest are out, and again once the form is closed", async () => {
    const last = pending();
    await show({ machines: [studio, laptop], held: {}, answers: [json(504, { error: "no answer" }), last.promise] });
    press("Add token");
    await send();
    expect(within(choice("studio")).getByRole("alert").textContent).toBe("Not confirmed");
    await last.resolve(json(504, { error: "no answer" }));
    expect(screen.getAllByRole("alert").map((a) => a.textContent)).toEqual(["studio", "laptop"].map((name) => `Save could not be confirmed. Check ${name}'s page once it reports again.`));
  });
});

describe("a project default that is still being read", () => {
  it("is Loading… while there is no account to list, until it arrives", async () => {
    const answer = pending();
    await show({ held: {}, waiting: true, factory: () => answer.promise });
    expect(screen.getByText("Loading…")).toBeTruthy();
    await answer.resolve(overview("octo")());
    await waitFor(() => expect(accounts()).toHaveLength(1));
    expect(screen.queryByText("Loading…")).toBeNull();
  });

  it("is Loading… with no account listed while the fleet has not synced", async () => {
    await show({ synced: false });
    expect(screen.getByText("Loading…")).toBeTruthy();
    expect(screen.queryByRole("list", { name: "GitHub accounts" })).toBeNull();
  });

  it("is not Loading… beside the accounts the machines hold", async () => {
    await show({ waiting: true, factory: () => new Promise<Response>(() => {}) });
    expect(accounts()).toHaveLength(2);
    expect(screen.queryByText("Loading…")).toBeNull();
  });
});

describe("a project default that cannot be read", () => {
  const broken = () => json(500, { error: "the store is locked" });

  it("is said, with the accounts the machines hold still listed", async () => {
    await show({ factory: broken });
    expect((await screen.findByRole("alert")).textContent).toBe("The project default login could not be read: the store is locked");
    expect(accounts().map((a) => a.textContent)).toEqual(["octoAvailable for project overrides1 of 4", "Work-BotAvailable for project overrides1 of 4"]);
  });

  it("does not open the form for a new account", async () => {
    await show({ factory: broken, held: {} });
    expect(await screen.findByText("The project default login could not be read: the store is locked")).toBeTruthy();
    expect(screen.queryByText("Loading…")).toBeNull();
    expect(screen.queryByRole("list", { name: "Choose machines" })).toBeNull();
    press("Add account");
    expect(login().value).toBe("");
  });

  it("keeps a token from being sent, says why in the form, and lets it go once a later read succeeds", async () => {
    let factory: () => Response | Promise<Response> = () => new Promise<Response>(() => {});
    const { client, calls } = await show({ waiting: true, held: {}, machines: [studio], answers: [stored()], factory: () => factory() });
    const read = async (next: typeof factory) => {
      factory = next;
      await act(async () => {
        await client.cancelQueries({ queryKey: ["factory"] });
        await client.refetchQueries({ queryKey: ["factory"] });
      });
    };
    press("Add account");
    type(login(), "octo");
    type(token(), TOKEN);
    expect(add().disabled).toBe(true);
    expect(within(add().closest("form")!).getByText("Loading…")).toBeTruthy();
    await read(broken);
    await waitFor(() => expect(within(add().closest("form")!).getByRole("alert").textContent).toBe("The project default login could not be read: the store is locked"));
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(add().disabled).toBe(true);
    fireEvent.submit(add().closest("form")!);
    expect(calls).toEqual([]);
    await read(overview("octo"));
    await waitFor(() => expect(add().disabled).toBe(false));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(token().value).toBe(TOKEN);
    await act(async () => fireEvent.click(add()));
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
  });

  it.each([
    ["the page", undefined],
    ["the form", "Add account"],
  ])("stays said in %s while it is being read again, and focus stays, with no account listed", async (_, opens) => {
    let factory: () => Response | Promise<Response> = broken;
    const { client } = await show({ factory: () => factory(), held: {} });
    const said = "The project default login could not be read: the store is locked";
    await screen.findByText(said);
    if (opens) press(opens);
    const focused = opens ? token() : screen.getByRole("button", { name: "Add account" });
    act(() => focused.focus());
    const again = pending();
    factory = () => again.promise;
    await act(async () => void client.refetchQueries({ queryKey: ["factory"] }));
    await waitFor(() => expect(client.getQueryState(["factory"])).toMatchObject({ fetchStatus: "fetching", status: "pending" }));
    expect(screen.getByText(said)).toBeTruthy();
    expect(screen.queryByText("Loading…")).toBeNull();
    expect(document.activeElement).toBe(focused);
    expect(focused.isConnected).toBe(true);
    await again.resolve(json(500, { error: "the store is gone" }));
    expect(await screen.findByText("The project default login could not be read: the store is gone")).toBeTruthy();
    expect(screen.queryByText(said)).toBeNull();
  });

  it("is not said when the default was read", async () => {
    await show();
    expect(body()).not.toContain("could not be read");
  });
});
