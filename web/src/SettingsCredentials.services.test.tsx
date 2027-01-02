import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Capabilities, FactoryOverview, MachineHeld } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { SERVICE_ACCOUNT_RULE, SERVICE_HOST_RULE } from "./generated/limits";
import { SettingsCredentials } from "./SettingsCredentials";
import { ME, OTHER, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp } from "./test-utils";

const TOKEN = "glpat_known_token";
const LINE = "Select an account to see which machines have its token.";

let phone = false;

beforeEach(() => {
  phone = false;
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: !phone && /min-width/.test(query), media: query, addEventListener: () => {}, removeEventListener: () => {} }));
});
afterEach(() => vi.unstubAllGlobals());

const machine = (id: string, name: string, rank: number, status: MachineView["status"] = "online"): MachineView => ({ id, name, listed: true, rank, status, sample: null, workspaces: [] });
const studio = machine(ME, "studio", 0);
const laptop = machine(OTHER, "laptop", 1);
const tower = machine("machine-3", "tower", 2);

const holding = (service_tokens?: string[], logins: string[] = []): MachineHeld => ({ logins, skill: true, default: null, gateway: null, vims: null, ...(service_tokens && { service_tokens }) });
const capabilities: Record<string, Capabilities> = { [OTHER]: { machine_settings: true, hosts: true }, "machine-3": { machine_settings: true, hosts: true } };
const overview = () => json(200, { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high", project_defaults: { login: "octo", on: false, priority: "normal" } }, projects: [] } satisfies FactoryOverview);
const stored = () => new Response(null, { status: 204 });

type Reports = Record<string, MachineHeld>;
const fleet: Reports = {
  [ME]: holding(["gitlab:packages", "gitlab:build-bot", "bitbucket:team-ci", "service:npm.example.org"], ["octo"]),
  [OTHER]: holding(["gitlab:build-bot"], ["octo", "work"]),
  "machine-3": holding([]),
};

async function show(held: Reports = fleet, answers: (Response | Promise<Response>)[] = [], { machines = [studio, laptop, tower], factory = overview }: { machines?: MachineView[]; factory?: () => Response | Promise<Response> } = {}) {
  const daemon = fakeDaemon({ "GET /api/factory": factory }, ...answers);
  let report: (next: Reports) => void = () => {};
  let relist: (next: MachineView[]) => void = () => {};
  function Shell() {
    const [now, setNow] = useState(held);
    const [listed, setListed] = useState(machines);
    relist = setListed;
    report = (next) => setNow((was) => ({ ...was, ...next }));
    const state = { ...emptyState, synced: true, settings: settings(), held: now, capabilities };
    return <SettingsCredentials {...pageProps({ state, machines: listed, here: ME })} />;
  }
  const view = await renderApp(<Shell />, "/settings/credentials");
  return { ...view, ...daemon, report: (next: Reports) => act(async () => report(next)), relist: (next: MachineView[]) => act(async () => relist(next)) };
}

const selector = (name: RegExp) => within(screen.getByRole("heading", { name })).getByRole<HTMLButtonElement>("button");
const openMenu = () => fireEvent.keyDown(selector(/^(GitHub|GitLab|Bitbucket|Other services)$/), { key: "Enter" });
const offered = () => screen.getAllByRole("menuitemradio").map((item) => item.textContent);
async function choose(name: string) {
  await screen.findByRole("heading", { name: /^(GitHub|GitLab|Bitbucket|Other services)$/ });
  openMenu();
  await act(async () => fireEvent.click(screen.getByRole("menuitemradio", { name: new RegExp(`^${name}`) })));
}
const accounts = (service: string) => within(screen.getByRole("list", { name: service })).queryAllByRole("button");
const row = (name: string) => within(screen.getByRole("list", { name: "Machine access" })).getByRole("listitem", { name });
const choice = (name: string) => within(screen.getByRole("list", { name: "Choose machines" })).getByRole("listitem", { name });
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>("button", { name });
const press = (name: string | RegExp) => act(async () => fireEvent.click(button(name)));
const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const body = () => document.body.textContent ?? "";

function pending() {
  let resolve: (r: Response) => void = () => {};
  const promise = new Promise<Response>((r) => (resolve = r));
  return { promise, resolve: (r: Response) => act(async () => resolve(r)) };
}

describe("the services a credential is for", () => {
  it("opens on GitHub and offers the four services, each with its number of accounts", async () => {
    await show();
    await waitFor(() => expect(accounts("GitHub accounts")).toHaveLength(2));
    openMenu();
    expect(screen.getByRole("menu", { name: "Choose a service" })).toBeTruthy();
    expect(offered()).toEqual(["GitHub2 accounts", "GitLab2 accounts", "Bitbucket1 account", "Other services1 account"]);
    expect(screen.getByRole("menuitemradio", { name: /^GitHub/ }).getAttribute("aria-checked")).toBe("true");
  });

  it("counts a service with no account as 0", async () => {
    await show({ [ME]: holding([], ["octo"]) });
    openMenu();
    expect(offered().slice(1)).toEqual(["GitLab0 accounts", "Bitbucket0 accounts", "Other services0 accounts"]);
  });

  it.each([
    ["GitLab", "GitLab accounts", ["build-bot2 of 3", "packages1 of 3"], LINE, "Add account"],
    ["Bitbucket", "Bitbucket accounts", ["team-ci1 of 3"], LINE, "Add account"],
    ["Other services", "Other services", ["npm.example.org1 of 3"], "Store a token for a service by hostname.", "Add service"],
  ])("lists the accounts of %s by name with its own words", async (service, list, rows, line, action) => {
    await show();
    await choose(service);
    expect(accounts(list).map((a) => a.textContent)).toEqual(rows);
    expect(screen.getByText(line)).toBeTruthy();
    expect(body()).not.toContain("Choose a service and account");
    expect(button(action)).toBeTruthy();
    for (const words of ["Project default", "Available for project overrides", "Project login settings →", "Project defaults →"]) expect(body()).not.toContain(words);
  });

  it("shows each machine of a GitLab account as it reports", async () => {
    await show();
    await choose("GitLab");
    await press(/^packages/);
    expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
    expect([...button(/^packages/).querySelectorAll("[data-segment]")].map((s) => s.getAttribute("data-segment"))).toEqual(["confirmed", "none", "none"]);
  });

  it("does not wait for the project default, which these services do not have", async () => {
    await show(fleet, [stored()], { factory: () => new Promise<Response>(() => {}) });
    await choose("Bitbucket");
    await press("Add token");
    type("API token", TOKEN);
    expect(button("Add token on 2 machines").disabled).toBe(false);
    expect(body()).not.toContain("Loading…");
  });
});

describe("the form of a service", () => {
  it.each([
    ["GitLab", "GitLab login", "Personal access token", "Fm.Bot", "gitlab:fm.bot"],
    ["Bitbucket", "Bitbucket account", "API token", "Team_CI", "bitbucket:team_ci"],
    ["Other services", "Service hostname", "Access token", "Git.Example.org", "service:git.example.org"],
  ])("opens for %s with no account, and sends the name in lower case to the ticked machines alone", async (service, name, secret, typed, sent) => {
    const { calls } = await show({ [ME]: holding([]), [OTHER]: holding([]), "machine-3": holding([]) }, [stored(), stored()]);
    await choose(service);
    type(name, typed);
    type(secret, TOKEN);
    fireEvent.click(within(choice("laptop")).getByRole("checkbox"));
    await press("Add token on 2 machines");
    expect(calls.map(({ url, body }) => [url, body])).toEqual([
      [`/api/machines/${ME}/secrets`, { name: sent, value: TOKEN }],
      ["/api/machines/machine-3/secrets", { name: sent, value: TOKEN }],
    ]);
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
    expect(document.documentElement.outerHTML).not.toContain(TOKEN);
  });

  it.each([
    ["GitLab", "GitLab login", "Personal access token", "team/bot", `A GitLab login is ${SERVICE_ACCOUNT_RULE}.`],
    ["Bitbucket", "Bitbucket account", "API token", "me@example.org", `A Bitbucket account is ${SERVICE_ACCOUNT_RULE}.`],
    ["Other services", "Service hostname", "Access token", "GitHub.com", `A service hostname is ${SERVICE_HOST_RULE}.`],
  ])("refuses a name the daemon would refuse for %s", async (service, name, secret, typed, says) => {
    const { calls } = await show({ [ME]: holding([]) }, [], { machines: [studio] });
    await choose(service);
    type(name, typed);
    type(secret, TOKEN);
    expect(screen.getByRole("alert").textContent).toBe(says);
    expect(button("Add token on 1 machine").disabled).toBe(true);
    fireEvent.submit(button("Add token on 1 machine").closest("form")!);
    expect(calls).toEqual([]);
  });

  it("calls a new account and a new service by their words", async () => {
    await show();
    await choose("GitLab");
    await press("Add account");
    expect(screen.getByRole("heading", { name: "Add GitLab account" })).toBeTruthy();
    expect(accounts("GitLab accounts").at(-1)!.textContent).toContain("New account");
    await choose("Other services");
    await press("Add service");
    expect(screen.getByRole("heading", { name: "Add service" })).toBeTruthy();
    expect(accounts("Other services").at(-1)!.textContent).toContain("New service");
  });

  it("drops a typed token when another service is chosen", async () => {
    await show();
    await choose("GitLab");
    await press("Add account");
    type("Personal access token", TOKEN);
    await choose("Bitbucket");
    await choose("GitLab");
    await press("Add account");
    expect(screen.getByLabelText<HTMLInputElement>("Personal access token").value).toBe("");
  });

  it("keeps the service while a token is being sent", async () => {
    const first = pending();
    await show(fleet, [first.promise, stored()]);
    await choose("GitLab");
    await press(/^packages/);
    await press("Add token");
    type("Personal access token", TOKEN);
    await press("Add token on 2 machines");
    expect(selector(/^GitLab$/).disabled).toBe(true);
    await first.resolve(stored());
    expect(selector(/^GitLab$/).disabled).toBe(false);
  });

  it("retries a machine that refused the token", async () => {
    const { calls } = await show(fleet, [json(400, { error: "disk is full" }), stored(), stored()]);
    await choose("GitLab");
    await press(/^packages/);
    await press("Add token");
    type("Personal access token", TOKEN);
    await press("Add token on 2 machines");
    expect(row("laptop").textContent).toContain("Save failedRetrydisk is full");
    await press("Retry laptop");
    type("Personal access token", TOKEN);
    await press("Add token on 1 machine");
    expect(calls.at(-1)).toMatchObject({ url: `/api/machines/${OTHER}/secrets`, body: { name: "gitlab:packages" } });
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
  });

  it("keeps what was typed when the service already shown is chosen again", async () => {
    await show();
    await choose("GitLab");
    await press("Add account");
    type("GitLab login", "new-bot");
    type("Personal access token", TOKEN);
    await choose("GitLab");
    expect(screen.getByLabelText<HTMLInputElement>("GitLab login").value).toBe("new-bot");
    expect(screen.getByLabelText<HTMLInputElement>("Personal access token").value).toBe(TOKEN);
  });
});

describe("a machine whose record has no service tokens", () => {
  it("needs an update for these services, is never sent one, and reads as before under GitHub", async () => {
    const { calls } = await show({ ...fleet, [OTHER]: holding(undefined, ["octo"]) }, [stored()]);
    expect(within(await screen.findByRole("listitem", { name: "laptop" })).getByText("Token stored")).toBeTruthy();
    await choose("GitLab");
    await press(/^packages/);
    expect(within(row("laptop")).getByText("Update needed")).toBeTruthy();
    await press("Add token");
    expect(within(choice("laptop")).getByText("Update needed")).toBeTruthy();
    expect(within(choice("laptop")).queryByRole("checkbox")).toBeNull();
    expect(choice("laptop").querySelector("[data-lock]")).toBeTruthy();
    type("Personal access token", TOKEN);
    await press("Add token on 1 machine");
    expect(calls.map((call) => call.url)).toEqual(["/api/machines/machine-3/secrets"]);
  });

  it("reads Offline while it is offline", async () => {
    await show({ ...fleet, [OTHER]: holding() }, [], { machines: [studio, { ...laptop, status: "offline" }] });
    await choose("GitLab");
    expect(within(row("laptop")).getByText("Offline")).toBeTruthy();
  });
});

describe("removing a service's token", () => {
  const removal = (name: string) => within(row(name)).queryByRole("button", { name: /^Remove token/ });
  const ask = (name: string) => act(async () => fireEvent.click(removal(name)!));
  const answer = (name: string, word: string) => act(async () => fireEvent.click(within(row(name)).getByRole("button", { name: word })));

  it("is offered only on a machine that holds the token, and never under GitHub", async () => {
    await show();
    await waitFor(() => expect(row("studio")).toBeTruthy());
    expect(screen.queryByRole("button", { name: /^Remove token/ })).toBeNull();
    await choose("GitLab");
    await press(/^packages/);
    expect(removal("studio")).toBeTruthy();
    expect(removal("laptop")).toBeNull();
  });

  it("is not offered on a locked machine", async () => {
    await show(fleet, [], { machines: [studio, { ...laptop, status: "offline" }] });
    await choose("GitLab");
    expect(removal("studio")).toBeTruthy();
    expect(removal("laptop")).toBeNull();
  });

  it("asks first, and sends nothing after Cancel", async () => {
    const { calls } = await show();
    await choose("GitLab");
    await ask("laptop");
    expect(row("laptop").textContent).toContain("Remove this token from laptop?");
    await answer("laptop", "Cancel");
    expect(row("laptop").textContent).not.toContain("Remove this token");
    expect(document.activeElement).toBe(removal("laptop"));
    expect(calls).toEqual([]);
  });

  it("does not carry a question to another account", async () => {
    await show();
    await choose("GitLab");
    await ask("studio");
    await press(/^packages/);
    expect(row("studio").textContent).not.toContain("Remove this token");
  });

  it("clears the token on that machine alone and reads No token before the machine reports again", async () => {
    const sent = pending();
    const { calls, report } = await show(fleet, [sent.promise]);
    await choose("GitLab");
    await ask("laptop");
    await answer("laptop", "Remove");
    expect(within(row("laptop")).getByText("Removing…")).toBeTruthy();
    await ask("laptop");
    expect(row("laptop").textContent).not.toContain("Remove this token");
    await sent.resolve(stored());
    expect(calls.map(({ url, body }) => [url, body])).toEqual([[`/api/machines/${OTHER}/secrets/clear`, { name: "gitlab:build-bot" }]]);
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
    expect(button(/^build-bot/).textContent).toContain("1 of 3");
    expect(document.activeElement).toBe(screen.getByRole("heading", { name: "build-bot" }));
    await report({ [OTHER]: { ...holding(["gitlab:build-bot"]), skill: false } });
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
    await report({ [OTHER]: holding([]) });
    await report({ [OTHER]: holding(["gitlab:build-bot"]) });
    expect(within(row("laptop")).getByText("Token stored")).toBeTruthy();
  });

  it("says why a removal failed and still counts the token as held", async () => {
    await show(fleet, [json(400, { error: "the keychain is locked" }), stored()]);
    await choose("GitLab");
    await ask("laptop");
    await answer("laptop", "Remove");
    expect(within(row("laptop")).getByText("Remove failed")).toBeTruthy();
    expect(within(row("laptop")).getByText("the keychain is locked")).toBeTruthy();
    expect(within(row("laptop")).queryByRole("button", { name: /^Retry/ })).toBeNull();
    expect(button(/^build-bot/).textContent).toContain("2 of 3");
    await ask("laptop");
    await answer("laptop", "Remove");
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
  });

  it("reads Not confirmed, not Remove failed, when a removal gets no answer, and forgets it once the machine reports the token gone", async () => {
    const { report } = await show(fleet, [new Response(null, { status: 504 })]);
    await choose("GitLab");
    await ask("laptop");
    await answer("laptop", "Remove");
    expect(within(row("laptop")).getByText("Not confirmed")).toBeTruthy();
    expect(row("laptop").textContent).not.toContain("Remove failed");
    expect(within(row("laptop")).getByRole("alert").textContent).toContain("Clear could not be confirmed.");
    expect(within(row("laptop")).queryByRole("button", { name: /^Retry/ })).toBeNull();
    expect(removal("laptop")).toBeTruthy();
    expect(button(/^build-bot/).textContent).toContain("2 of 3");
    await report({ [OTHER]: holding([]) });
    expect(row("laptop").textContent).not.toContain("Clear could not be confirmed.");
    await report({ [OTHER]: holding(["gitlab:build-bot"]) });
    expect(within(row("laptop")).getByText("Token stored")).toBeTruthy();
  });

  it("takes an account no machine holds off the list, and reads No token until another is chosen", async () => {
    const { report } = await show({ ...fleet, [OTHER]: holding([]) }, [stored(), stored()]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    expect(accounts("GitLab accounts").map((a) => a.textContent)).toEqual(["packages1 of 3"]);
    expect(screen.getByRole("heading", { name: "build-bot" })).toBeTruthy();
    expect(within(row("studio")).getByText("No token")).toBeTruthy();
    await report({ [ME]: holding(["gitlab:packages"]) });
    expect(within(row("studio")).getByText("No token")).toBeTruthy();
    await press(/^packages/);
    expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "build-bot" })).toBeNull();
  });

  it("opens on the form once the last account's token is removed and the service is chosen again", async () => {
    await show({ [ME]: holding(["gitlab:packages"]), [OTHER]: holding([]) }, [stored()]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    expect(within(row("studio")).getByText("No token")).toBeTruthy();
    expect(removal("studio")).toBeNull();
    expect(screen.queryByLabelText("GitLab login")).toBeNull();
    await choose("GitHub");
    await choose("GitLab");
    expect(screen.getByLabelText("GitLab login")).toBeTruthy();
  });

  it("leaves an emptied account when another is added and the form is cancelled", async () => {
    await show({ [ME]: holding(["gitlab:packages"]), [OTHER]: holding([]) }, [stored()]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    await press("Add account");
    await press("Cancel");
    expect(screen.getByLabelText("GitLab login")).toBeTruthy();
  });

  it("does not show an emptied account again when the one chosen after it goes too", async () => {
    const { report } = await show({ ...fleet, [OTHER]: holding([]) }, [stored()]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    await press(/^packages/);
    await report({ [ME]: holding([]) });
    expect(screen.queryByRole("heading", { name: "build-bot" })).toBeNull();
    expect(screen.getByLabelText("GitLab login")).toBeTruthy();
  });

  it("stores a token again for an account whose last one was just removed", async () => {
    const { calls } = await show({ [ME]: holding(["gitlab:packages"]), [OTHER]: holding([]) }, [stored(), stored()]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    await press("Add token");
    type("Personal access token", TOKEN);
    fireEvent.click(within(choice("laptop")).getByRole("checkbox"));
    await press("Add token on 1 machine");
    expect(calls[1].body).toEqual({ name: "gitlab:packages", value: TOKEN });
    expect(accounts("GitLab accounts").map((a) => a.textContent)).toEqual([expect.stringContaining("packages")]);
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
  });

  it("does not come back to an account its removal left empty after another was chosen", async () => {
    const sent = pending();
    await show({ ...fleet, [OTHER]: holding([]) }, [sent.promise]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    await press(/^packages/);
    await sent.resolve(stored());
    expect(screen.getByRole("heading", { name: "packages" })).toBeTruthy();
  });

  it("takes an account added here off the list once its only copy is removed", async () => {
    const { report } = await show(fleet, [stored(), stored()]);
    await choose("Bitbucket");
    await press("Add account");
    type("Bitbucket account", "new-bot");
    type("API token", TOKEN);
    fireEvent.click(within(choice("laptop")).getByRole("checkbox"));
    fireEvent.click(within(choice("tower")).getByRole("checkbox"));
    await press("Add token on 1 machine");
    expect(removal("studio")).toBeNull();
    await report({ [ME]: holding(["bitbucket:team-ci", "bitbucket:new-bot"]) });
    await ask("studio");
    await answer("studio", "Remove");
    expect(accounts("Bitbucket accounts").map((a) => a.textContent)).toEqual(["team-ci1 of 3"]);
  });

  it("keeps an account whose other copy is saved but not yet reported", async () => {
    const { report } = await show(fleet, [stored(), stored(), stored()]);
    await choose("Bitbucket");
    await press("Add account");
    type("Bitbucket account", "new-bot");
    type("API token", TOKEN);
    fireEvent.click(within(choice("tower")).getByRole("checkbox"));
    await press("Add token on 2 machines");
    await report({ [ME]: holding(["bitbucket:new-bot"]) });
    await ask("studio");
    await answer("studio", "Remove");
    expect(button(/^new-bot/)).toBeTruthy();
    expect(within(row("laptop")).getByText("Token saved")).toBeTruthy();
  });

  it("does not carry a question to an account of the same name on another service", async () => {
    const { calls } = await show({ ...fleet, [ME]: holding(["gitlab:build-bot", "bitbucket:build-bot"]) });
    await choose("GitLab");
    await ask("studio");
    expect(row("studio").textContent).toContain("Remove this token");
    await choose("Bitbucket");
    expect(screen.getByRole("heading", { name: "build-bot" })).toBeTruthy();
    expect(removal("studio")).toBeTruthy();
    expect(row("studio").textContent).not.toContain("Remove this token");
    expect(calls).toEqual([]);
  });

  it.each([
    ["confirmed", 204],
    ["not confirmed", 504],
  ])("believes the machine when it reports the token gone before the removal is %s", async (_, status) => {
    const sent = pending();
    const { report } = await show(fleet, [sent.promise]);
    await choose("GitLab");
    await ask("laptop");
    await answer("laptop", "Remove");
    await report({ [OTHER]: holding([]) });
    await sent.resolve(new Response(null, { status }));
    expect(within(row("laptop")).getByText("No token")).toBeTruthy();
    expect(row("laptop").textContent).not.toContain("Remove failed");
    expect(row("laptop").textContent).not.toContain("Not confirmed");
    await report({ [OTHER]: holding(["gitlab:build-bot"]) });
    expect(within(row("laptop")).getByText("Token stored")).toBeTruthy();
    expect(removal("laptop")).toBeTruthy();
  });

  async function saveAgain(name: string) {
    await press(/^(Add token|Manage tokens)$/);
    type("Personal access token", TOKEN);
    for (const other of ["studio", "laptop", "tower"]) {
      const box = within(choice(other)).getByRole<HTMLInputElement>("checkbox");
      if ((box.getAttribute("aria-checked") === "true" || box.checked) !== (other === name)) fireEvent.click(box);
    }
    await press("Add token on 1 machine");
  }

  it("offers Retry when a save right after a removal is refused", async () => {
    const { calls } = await show(fleet, [stored(), json(400, { error: "the keychain is locked" })]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    await saveAgain("studio");
    expect(calls[1]).toMatchObject({ body: { name: "gitlab:build-bot", value: TOKEN } });
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
    expect(within(row("studio")).getByText("the keychain is locked")).toBeTruthy();
    expect(within(row("studio")).getByRole("button", { name: "Retry studio" })).toBeTruthy();
    expect(removal("studio")).toBeNull();
  });

  it("gives the refused save's reason, not the failed removal's before it", async () => {
    await show(fleet, [json(400, { error: "the keychain is locked" }), json(400, { error: "the disk is full" })]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    expect(within(row("studio")).getByText("Remove failed")).toBeTruthy();
    await saveAgain("studio");
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
    expect(within(row("studio")).getByText("the disk is full")).toBeTruthy();
    expect(row("studio").textContent).not.toContain("the keychain is locked");
  });

  it("gives the refused save's reason, not the unanswered removal's before it", async () => {
    await show(fleet, [new Response(null, { status: 504 }), json(400, { error: "the disk is full" })]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    expect(within(row("studio")).getByText("Not confirmed")).toBeTruthy();
    await saveAgain("studio");
    expect(within(row("studio")).getByText("Save failed")).toBeTruthy();
    expect(within(row("studio")).getByText("the disk is full")).toBeTruthy();
    expect(row("studio").textContent).not.toContain("Clear could not be confirmed.");
  });

  it("counts the token as held again when one is saved right after a removal", async () => {
    await show(fleet, [stored(), stored()]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    expect(button(/^build-bot/).textContent).toContain("1 of 3");
    await saveAgain("studio");
    expect(within(row("studio")).getByText("Token saved")).toBeTruthy();
    expect(removal("studio")).toBeTruthy();
    expect(button(/^build-bot/).textContent).toContain("2 of 3");
  });

  it("offers the removal again when a save right after one could not be confirmed", async () => {
    await show(fleet, [stored(), new Response(null, { status: 504 })]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    await saveAgain("studio");
    expect(within(row("studio")).getByText("Not confirmed")).toBeTruthy();
    expect(removal("studio")).toBeTruthy();
  });

  it("keeps an emptied account when the service already shown is chosen again", async () => {
    await show({ [ME]: holding(["gitlab:packages"]), [OTHER]: holding([]) }, [stored()]);
    await choose("GitLab");
    await ask("studio");
    await answer("studio", "Remove");
    await choose("GitLab");
    expect(screen.getByRole("heading", { name: "packages" })).toBeTruthy();
  });

  it("reads and replaces a token whose account matches the machine's GitHub default but for case", async () => {
    const { calls } = await show({ ...fleet, [ME]: { ...holding(["gitlab:alice"], ["Alice"]), default: "Alice" }, [OTHER]: holding([]) }, [stored()]);
    await choose("GitLab");
    expect(within(row("studio")).getByText("Token stored")).toBeTruthy();
    expect(removal("studio")).toBeTruthy();
    await saveAgain("studio");
    expect(calls.map((call) => call.body)).toEqual([{ name: "gitlab:alice", value: TOKEN }]);
  });

  it("does not send a token to a machine whose removal is still out", async () => {
    const sent = pending();
    const { calls } = await show(fleet, [sent.promise, stored()]);
    await choose("GitLab");
    await ask("laptop");
    await answer("laptop", "Remove");
    await press("Add token");
    type("Personal access token", TOKEN);
    fireEvent.click(within(choice("laptop")).getByRole("checkbox"));
    expect(button("Add token on 2 machines").disabled).toBe(true);
    expect(calls).toHaveLength(1);
    await sent.resolve(stored());
    expect(button("Add token on 2 machines").disabled).toBe(false);
  });
});

describe("a service at phone width", () => {
  it("shows its accounts and machines without the links to project logins", async () => {
    phone = true;
    await show();
    await choose("GitLab");
    expect(screen.getByText(LINE)).toBeTruthy();
    expect(accounts("GitLab accounts")).toHaveLength(2);
    expect(screen.queryByRole("link", { name: "Project logins" })).toBeNull();
    expect(screen.getByRole("link", { name: "Machine settings" })).toBeTruthy();
  });
});
