import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld, ProjectFactory } from "./api";
import { FactoryContext } from "./factory";
import { emptyState, type MachineView } from "./fleet";
import { FACTORY_DEFAULTS } from "./generated/limits";
import type { FactorySettings } from "./generated/wire";
import { settingsToFind } from "./settingSpots";
import { SettingsProjects } from "./SettingsProjects";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp } from "./test-utils";

beforeEach(() => void fakeDaemon({}));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const projects = [
  { id: "p1", name: "demo", repo: "https://github.com/o/demo" },
  { id: "p2", name: "foundry", repo: "https://github.com/o/foundry" },
];
const working: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
const machine: MachineView = { id: "m1", name: "mini", listed: true, status: "online", sample: null, workspaces: [] };
const held = (logins: string[]): Record<string, MachineHeld> => ({ m1: { logins, skill: true, default: null, gateway: { key: true, management: false }, vims: null } });
const seeded: FactorySettings = { ...FACTORY_DEFAULTS, project_defaults: { login: "bot", on: true, priority: "normal" } };
const following = { login: true, on: true, priority: true };

interface Given {
  factory?: Record<string, ProjectFactory>;
  fleet?: FactorySettings;
  logins?: string[];
  path?: string;
  projects?: typeof projects;
  machines?: MachineView[];
}

const show = ({ factory = { p1: working, p2: working }, fleet, logins = ["bot"], path = "/settings/projects", projects: listed = projects, machines = [machine] }: Given = {}) =>
  renderApp(
    <FactoryContext.Provider value={factory}>
      <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects: listed, ...(fleet && { factory: fleet }) }), held: held(logins) }, machines })} />
    </FactoryContext.Provider>,
    path,
  );

const open = (name: string) => fireEvent.click(screen.getByRole("button", { name: `Edit ${name}` }));
const project = (name: string) => screen.findByRole("region", { name });
const row = (region: HTMLElement, setting: string) => within(region).getByText(setting, { selector: "td p" }).closest("tbody")!;
const press = (region: HTMLElement, setting: string, name: string) => fireEvent.click(within(row(region, setting)).getByRole("button", { name: name === "Override" ? `Override ${setting}` : `Use default for ${setting}` }));
const bar = () => screen.getByRole("region", { name: "Unsaved changes" });
const lines = () => within(bar()).getAllByRole("listitem").map((li) => li.textContent);

describe("the open project", () => {
  it("is in the address, so a link opens it and Back returns to the list", async () => {
    const { router } = await show();
    open("demo");
    await project("demo");
    expect(router.state.location.hash).toBe("project:p1");
    router.history.back();
    expect(await screen.findByRole("button", { name: "Edit demo" })).toBeDefined();
    await waitFor(() => expect(screen.queryByRole("region", { name: "demo" })).toBeNull());
    cleanup();
    await show({ path: "/settings/projects#project:p2" });
    expect(await project("foundry")).toBeDefined();
  });

  it("shows the list for a project that is gone", async () => {
    await show({ path: "/settings/projects#project:left" });
    expect(screen.getByText("2 projects")).toBeDefined();
  });

  it("opens with unsaved changes kept and no question asked, and leaving the page still asks", async () => {
    const confirm = vi.fn(() => false);
    vi.stubGlobal("confirm", confirm);
    const { router } = await show();
    fireEvent.change(screen.getByLabelText("Effort for all projects"), { target: { value: "max" } });
    open("demo");
    await project("demo");
    expect(confirm).not.toHaveBeenCalled();
    expect(lines()).toHaveLength(1);
    void router.navigate({ to: "/machines" });
    await waitFor(() => expect(confirm).toHaveBeenCalledOnce());
  });

  it("takes the focus when it opens, and gives it back to its row", async () => {
    await show();
    open("demo");
    const region = await project("demo");
    expect(document.activeElement).toBe(within(region).getByRole("heading", { name: "demo" }));
    fireEvent.click(within(screen.getByRole("navigation", { name: "Breadcrumb" })).getByRole("button"));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Edit demo" })));
  });

  it("names its own model as the one in effect", async () => {
    await show({ factory: { p1: { ...working, model: "sonnet" }, p2: working } });
    open("demo");
    const effect = within(await project("demo")).getByTestId("in-effect-block");
    expect(effect.textContent).toContain("sonnetproject · highfleet");
    expect(effect.textContent).not.toContain("opus");
  });

  it("shows the project's own effort for the Director, whose rulings start with it", async () => {
    await show({ factory: { p1: { ...working, effort: "max" }, p2: working } });
    open("demo");
    const effect = within(await project("demo")).getByTestId("in-effect-block");
    expect(effect.textContent).toContain("Directorfable · max");
  });

  it("says which machines hold its GitHub login", async () => {
    await show();
    open("demo");
    expect(row(await project("demo"), "GitHub login").textContent).toContain("held on 1/1 machines");
  });
});

describe("an override", () => {
  it("is not offered before the fleet has project defaults: the project's own value is edited as it is, and saved with no follows", async () => {
    const calls = fakeDaemon({ "POST /api/projects/p1/factory": () => json(200, { factory: { ...working, priority: "high" }, unreadable: false }) }).reads;
    await show();
    open("demo");
    const region = await project("demo");
    expect(within(region).queryByRole("button", { name: "Override Priority" })).toBeNull();
    fireEvent.change(within(region).getByLabelText("Priority for demo"), { target: { value: "high" } });
    expect(lines()).toEqual([" · demo priority Normal → High"]);
    fireEvent.click(within(bar()).getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "POST")).toHaveLength(1));
    const sent = calls.find((c) => c.method === "POST")!.body;
    expect(sent).toMatchObject({ priority: "high" });
    expect(sent).not.toHaveProperty("follows");
  });

  it("goes back to the default as one change", async () => {
    await show({ fleet: seeded, factory: { p1: { ...working, priority: "high", follows: { ...following, priority: false } }, p2: { ...working, follows: following } } });
    open("demo");
    press(await project("demo"), "Priority", "Use default");
    expect(lines()).toEqual([" · demo priority High → Normal (All projects)"]);
  });
});

const HIGH_LOW: FactorySettings = { ...seeded, project_defaults: { login: "bot", on: true, priority: "low" } };

describe("a project saved together with a default", () => {
  const follower: ProjectFactory = { ...working, follows: following };
  const saved = async (given: Given, settingsAnswer: Response, edit: () => Promise<void>) => {
    const calls = fakeDaemon({
      "POST /api/factory/settings": () => settingsAnswer,
      "POST /api/projects/p1/factory": () => json(200, { factory: follower, unreadable: false }),
    }).reads;
    await show({ fleet: seeded, ...given });
    await edit();
    fireEvent.click(within(bar()).getByRole("button", { name: /^Save/ }));
    await waitFor(() => expect(calls.filter((c) => c.url === "/api/projects/p1/factory")).toHaveLength(1));
    return calls.find((c) => c.url === "/api/projects/p1/factory")!.body as Record<string, unknown>;
  };
  const pick = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
  const direct = async (login: string) => {
    open("demo");
    await project("demo");
    pick("Director login for demo", login);
  };

  it("still follows it when the project's own edit is to another setting", async () => {
    const sent = await saved({ factory: { p1: follower, p2: follower } }, json(200, { settings: HIGH_LOW }), async () => {
      pick("Priority for all projects", "low");
      await direct("boss");
    });
    expect(sent).toMatchObject({ director: "boss", follows: following });
    expect(sent).not.toHaveProperty("priority");
  });

  it("keeps the value it showed when it stops following the default that changes", async () => {
    const sent = await saved({ factory: { p1: follower, p2: follower } }, json(200, { settings: HIGH_LOW }), async () => {
      open("demo");
      press(await project("demo"), "Priority", "Override");
      fireEvent.click(within(screen.getByRole("navigation", { name: "Breadcrumb" })).getByRole("button"));
      await screen.findByLabelText("Priority for all projects");
      pick("Priority for all projects", "low");
    });
    expect(sent).toMatchObject({ priority: "normal", follows: { ...following, priority: false } });
  });

  it.each([
    ["does not start to follow a new default its own value equals", json(200, { settings: HIGH_LOW })],
    ["does not follow a new default that was refused", json(409, { error: "no", field: "project_defaults" })],
  ])("%s", async (_, answer) => {
    const own: ProjectFactory = { ...working, priority: "low", follows: { ...following, priority: false } };
    const sent = await saved({ factory: { p1: own, p2: follower } }, answer, async () => {
      pick("Priority for all projects", "low");
      await direct("boss");
    });
    expect(sent.follows).toEqual({ login: true, on: true });
  });

  it("does not start to follow a default login that is its Director login", async () => {
    const own: ProjectFactory = { ...working, on: false, logins: [], login: "", director: "Boss", follows: { ...following, login: false } };
    const next: FactorySettings = { ...seeded, project_defaults: { login: "boss", on: true, priority: "normal" } };
    const sent = await saved({ factory: { p1: own, p2: follower }, logins: ["bot", "boss"] }, json(200, { settings: next }), async () => {
      pick("Default GitHub login", "boss");
      open("demo");
      press(await project("demo"), "Effort", "Override");
    });
    expect(sent.follows).toEqual({ on: true, priority: true });
  });
});

describe("a default", () => {
  it("marks every edited default's control the same way, the model's among them", async () => {
    await show({ fleet: { ...seeded, effort: "hihg" } });
    for (const label of ["Factory", "Priority", "Model", "Effort"]) expect(screen.getByLabelText(`${label} for all projects`).closest("[data-row]"), label).not.toBeNull();
    expect(screen.getByLabelText("Model for all projects").className).not.toContain("border-l-transparent");
    expect(screen.getByLabelText<HTMLSelectElement>("Effort for all projects").selectedOptions[0].textContent).toBe("hihg (not a known effort)");
  });

  it("names how many projects follow a change to it", async () => {
    await show({ fleet: seeded, factory: { p1: { ...working, follows: following }, p2: { ...working, follows: { ...following, priority: false } } } });
    fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
    expect(lines()).toEqual([" · All projects priority (1 project follows) Normal → Low"]);
  });

  it("reads as none while no login is chosen, so a held one can be picked", async () => {
    const none: ProjectFactory = { ...working, logins: [], login: "", follows: following };
    await show({ fleet: { ...seeded, project_defaults: { login: "", on: true, priority: "normal" } }, factory: { p1: none, p2: none } });
    const pick = screen.getByLabelText<HTMLSelectElement>("Default GitHub login");
    expect(pick.selectedOptions[0].textContent).toBe("None");
    fireEvent.change(pick, { target: { value: "bot" } });
    expect(lines()).toEqual([" · Default GitHub login (2 projects follow) (none) → bot"]);
  });

  it("offers no way back to none once a login is chosen", async () => {
    await show({ fleet: seeded, logins: ["bot", "ops"] });
    expect(Array.from(screen.getByLabelText<HTMLSelectElement>("Default GitHub login").options).map((o) => o.text)).toEqual(["bot", "ops"]);
  });

  it("says how to add a login when no other is held", async () => {
    await show({ fleet: seeded, logins: [] });
    expect(screen.getByText("foundryd secret set github:<login>").parentElement?.textContent).toMatch(/^To offer another login here, open .+ in Settings → Machines, click Add login, then Sign in with GitHub\. Or run /);
    cleanup();
    await show({ fleet: seeded, logins: ["bot", "ops"] });
    expect(screen.queryByText("foundryd secret set github:<login>")).toBeNull();
  });

  it("links the login hint to the acting coordinator's page, and names no machine when none acts", async () => {
    const hint = () => within(screen.getByText("foundryd secret set github:<login>").parentElement!);
    await show({ fleet: seeded, logins: [], machines: [machine, { ...machine, id: "m2", name: "studio", acting: true }] });
    expect(hint().getAllByRole("link").map((link) => [link.textContent, link.getAttribute("href")])).toEqual([["studio", "/settings/machines/m2"]]);
    cleanup();
    await show({ fleet: seeded, logins: [] });
    expect(hint().queryByRole("link")).toBeNull();
    expect(screen.getByText(/open the coordinator in Settings → Machines/)).toBeDefined();
  });
});

it("does not call a project's factory quiet when its status could not be read", async () => {
  fakeDaemon({ "/api/factory": () => json(500, { error: "down" }) });
  await show();
  await waitFor(() => expect(screen.getAllByText("status could not be read")).toHaveLength(2));
  expect(screen.queryByText("nothing ready")).toBeNull();
});

it.each([
  ["poll interval", "Look for issues every"],
  ["feedback interval", "Check PRs for feedback every"],
  ["model pool is spent", "Hold back"],
])("finds a renamed Factory setting by its old name, %s", (old, label) => {
  const found = settingsToFind({ factory: FACTORY_DEFAULTS, machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" });
  expect(found.filter((s) => s.words.toLowerCase().includes(old)).map((s) => s.label)).toContain(label);
});

describe("the drawn page", () => {
  const phone = () => vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }));
  const mixed = { p1: { ...working, follows: following }, p2: { ...working, priority: "high" as const, follows: { ...following, priority: false } } };
  const headings = () => screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent);
  const links = (region: HTMLElement) => within(region).getAllByRole("link").map((link) => [link.textContent?.replace(/ ?→$/, ""), link.getAttribute("href")]);

  it("counts the projects that follow every default and those that do not", async () => {
    await show({ factory: mixed, fleet: seeded });
    expect(screen.getByRole("heading", { name: "2 projects" })).toBeDefined();
    expect(screen.getByText("1 uses every default · 1 has overrides")).toBeDefined();
  });

  it("links the pages under the list, and names none that is not built", async () => {
    await show({ factory: mixed, fleet: seeded });
    expect(links(screen.getByRole("navigation", { name: "Related settings" }))).toEqual([
      ["Director responses", "/settings/director"],
      ["GitHub logins", "/settings/credentials"],
      ["Factory settings", "/settings/factory"],
    ]);
    expect(screen.queryByText("Check access")).toBeNull();
  });

  it("links an open project's workflow, and builds no link to a page that is not there", async () => {
    await show({ factory: mixed, fleet: seeded, path: "/settings/projects#project:p2" });
    const region = await project("foundry");
    expect(within(region).getByRole("link", { name: "Workflow" }).getAttribute("href")).toBe("/settings/projects/p2/workflow");
    expect(within(region).getByRole("link", { name: "GitHub logins" }).getAttribute("href")).toBe("/settings/credentials");
    expect(within(region).getByRole("link", { name: "Factory settings" }).getAttribute("href")).toBe("/settings/factory");
    expect(within(region).queryByText(/Run settings|Factory config & Vims/)).toBeNull();
  });

  it("says there are no pending changes until there is one", async () => {
    await show({ factory: mixed, fleet: seeded, path: "/settings/projects#project:p2" });
    const region = await project("foundry");
    expect(screen.getByText("No pending changes")).toBeDefined();
    press(region, "Priority", "Use default");
    expect(screen.queryByText("No pending changes")).toBeNull();
    expect(lines()).toEqual([" · foundry priority High → Normal (All projects)"]);
  });

  it("groups the projects on a phone by whether they have an override", async () => {
    phone();
    await show({ factory: mixed, fleet: seeded });
    expect(screen.getByText("1 follows every default")).toBeDefined();
    expect(screen.getByText("1 project has overrides.")).toBeDefined();
    expect(headings()).toEqual(["All projects", "Project overrides", "Using defaults"]);
    const order = screen.getAllByRole("button", { name: /^Edit / }).map((b) => b.getAttribute("aria-label"));
    expect(order).toEqual(["Edit foundry", "Edit demo"]);
    expect(within(screen.getByRole("button", { name: "Edit foundry" })).getByText("High")).toBeDefined();
    expect(links(screen.getByRole("navigation", { name: "Related settings" }))).toEqual([["Director responses", "/settings/director"], ["GitHub logins", "/settings/credentials"], ["Factory settings", "/settings/factory"]]);
  });

  it("edits and takes back an override on a phone", async () => {
    phone();
    await show({ factory: mixed, fleet: seeded, path: "/settings/projects#project:p1" });
    const region = await project("demo");
    expect(headings().slice(0, 3)).toEqual(["GitHub login", "Factory runs", "Project settings"]);
    expect(links(within(region).getByRole("navigation", { name: "Related settings" }))).toEqual([
      ["Workflow", "/settings/projects/p1/workflow"],
      ["GitHub logins", "/settings/credentials"],
      ["Factory defaults", "/settings/factory"],
    ]);
    fireEvent.click(within(region).getByRole("button", { name: "Override Priority" }));
    fireEvent.change(within(region).getByLabelText("Priority for demo"), { target: { value: "low" } });
    expect(lines()).toEqual([" · demo priority Normal → Low"]);
    fireEvent.click(within(region).getByRole("button", { name: "Use default for Priority" }));
    expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
  });

  it("puts every project in one group on a phone before the settings arrive", async () => {
    phone();
    await renderApp(<SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) }, machines: [machine] })} />, "/settings/projects");
    expect(headings()).toEqual(["All projects", "Projects"]);
  });
});
