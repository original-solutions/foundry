import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus, MachineHeld, ProjectFactory } from "./api";
import { FactoryContext } from "./factory";
import { emptyState, type MachineView } from "./fleet";
import { BUILDER_SINCE, FACTORY_DEFAULTS, PROJECT_DEFAULTS_SINCE } from "./generated/limits";
import type { FactorySettings } from "./generated/wire";
import { settingsToFind } from "./settingSpots";
import { SettingsProjects } from "./SettingsProjects";
import { TerminalActions } from "./TerminalMenu";
import { ME, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, withFleet } from "./test-utils";

beforeEach(() => void fakeDaemon({}));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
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
    const summary = within(screen.getByRole("group", { name: "Projects summary" }));
    expect(summary.getByText("1 follows every default")).toBeDefined();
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
    expect(screen.getByRole("group", { name: "Projects summary" }).textContent).toBe(`${projects.length} projects`);
  });
});

describe("the phone pages", () => {
  const overriding = { p1: { ...working, priority: "high" as const, follows: { ...following, priority: false } }, p2: { ...working, follows: following } };
  const at = { factory: overriding, fleet: seeded, path: "/settings/projects#project:p1" };

  beforeEach(() => void vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} })));

  const more = () => {
    const trigger = screen.getByRole("button", { name: "More for demo" });
    fireEvent.pointerDown(trigger);
    fireEvent.click(trigger);
    return within(screen.getByRole("dialog", { name: "More for demo" }));
  };

  it("lands a Build workflow link on its select", async () => {
    await show({ ...at, path: "/settings/projects#project:p1/build-workflow" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Build workflow for demo")));
  });

  it("puts a chosen Build workflow in the bar", async () => {
    await show({ ...at, factory: { ...overriding, p1: { ...overriding.p1, builder: "my-build" } } });
    fireEvent.change(screen.getByLabelText("Build workflow for demo"), { target: { value: "" } });
    expect(lines()).toEqual([" · demo build workflow my-build → factory-build"]);
  });

  it("clears every override with one press", async () => {
    await show(at);
    fireEvent.click(screen.getByRole("button", { name: "Reset all to defaults" }));
    expect(lines()).toEqual([" · demo priority High → Normal (All projects)"]);
    expect((screen.getByRole("button", { name: "Reset all to defaults" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows a refused save", async () => {
    fakeDaemon({ "POST /api/projects/p1/factory": () => json(400, { error: "the factory is busy" }) });
    await show(at);
    fireEvent.click(screen.getByRole("button", { name: "Use default for Priority" }));
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    expect((await screen.findAllByText("the factory is busy")).some((said) => said.closest("[role=alert]"))).toBe(true);
    expect(lines()).toHaveLength(1);
  });

  it("offers Rename and Remove in its menu, and shows a refused Remove", async () => {
    fakeDaemon({ "POST /api/projects/p1/remove": () => json(409, { error: "a run is using it" }) });
    await show(at);
    const menu = more();
    expect(menu.getByRole("button", { name: "Rename demo" })).toBeDefined();
    fireEvent.click(menu.getByRole("button", { name: "Remove demo" }));
    fireEvent.click(menu.getByRole("button", { name: "Remove from every machine" }));
    expect((await screen.findByText(/a run is using it/)).closest("[role=alert]")).not.toBeNull();
  });

  it("disables what an older coordinator cannot save, and says why", async () => {
    const since = Math.min(PROJECT_DEFAULTS_SINCE, BUILDER_SINCE) - 1;
    const acting: MachineView = { ...machine, id: "m2", name: "peer", acting: true };
    const state = { ...emptyState, synced: true, settings: settings({ projects, factory: seeded }), held: held(["bot"]), protocol: BUILDER_SINCE, protocols: { m2: since } };
    await renderApp(
      <FactoryContext.Provider value={overriding}>
        <SettingsProjects {...pageProps({ state, machines: [machine, acting], here: "m1" })} />
      </FactoryContext.Provider>,
      at.path,
    );
    const disabled = (control: HTMLElement) => (control as HTMLButtonElement).disabled;
    const overrides = screen.getAllByRole("button", { name: /^Override / });
    expect(overrides.length).toBeGreaterThan(0);
    expect(disabled(screen.getByRole("button", { name: "Override GitHub login" }))).toBe(true);
    expect(disabled(screen.getByRole("button", { name: "Reset all to defaults" }))).toBe(true);
    expect(disabled(screen.getByLabelText("Build workflow for demo"))).toBe(true);
    expect(screen.getByText(`A default for every project can be edited once the acting coordinator speaks protocol ${PROJECT_DEFAULTS_SINCE}`)).toBeDefined();
  });

  it("shows a value that overrides nothing without the override colour", async () => {
    await show({ factory: { p1: working, p2: working } });
    const value = within(screen.getByRole("button", { name: "Edit demo" })).getByText(/^bot, .*Normal/);
    expect(value.className).toContain("text-(--set-muted)");
    cleanup();
    await show({ factory: overriding, fleet: seeded });
    expect(within(screen.getByRole("button", { name: "Edit demo" })).getByText("High").className).toContain("text-(--set-accent-text)");
  });

  describe("a project's council review", () => {
    const own = { ...overriding, p2: { ...working, follows: following, council_gate: "advises" as const } };
    const foundry = { ...at, path: "/settings/projects#project:p2" };
    const config = (review: object) => fakeDaemon({ "GET /api/projects/p2/factory-config": () => json(200, { text: "", head: "", branch: "main", errors: [], ...review }) });
    const council = () => screen.getByText("Council review").closest<HTMLElement>(".relative")!;
    const resetAll = () => screen.getByRole<HTMLButtonElement>("button", { name: "Reset all to defaults" });

    it("starts an override at the default, and goes back to it", async () => {
      config({});
      await show({ ...foundry });
      const start = await within(council()).findByRole<HTMLButtonElement>("button", { name: "Override Council review" });
      await waitFor(() => expect(start.disabled).toBe(false));
      expect(within(council()).getByText("Off · Inherited from All projects")).toBeDefined();
      fireEvent.click(start);
      expect(screen.getByLabelText<HTMLSelectElement>("Council review for foundry").value).toBe("off");
      expect(screen.getByText("1 override · 5 inherited settings")).toBeDefined();
      fireEvent.click(within(council()).getByRole("button", { name: "Use default for Council review" }));
      expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
    });

    it("is cleared with the other overrides", async () => {
      config({});
      await show({ ...foundry, factory: own });
      await waitFor(() => expect(resetAll().disabled).toBe(false));
      fireEvent.click(resetAll());
      expect(within(council()).getByText("Off · Inherited from All projects")).toBeDefined();
    });

    it("reads the config file's value when the file sets it", async () => {
      config({ review: "council", review_set: true });
      await show({ ...foundry, factory: own });
      expect(await within(council()).findByText("Set in .dw/config.yml")).toBeDefined();
      expect(within(council()).getByText("Decides")).toBeDefined();
      expect(within(council()).getByText("The Advises saved here is not used. Use default clears it.")).toBeDefined();
      expect(screen.getByText("1 override · 5 inherited settings")).toBeDefined();
      expect(resetAll().disabled).toBe(false);
      fireEvent.click(within(council()).getByRole("button", { name: "Use default for Council review" }));
      expect(within(council()).queryByRole("button")).toBeNull();
      expect(within(council()).queryByText(/saved here/)).toBeNull();
      expect(screen.getByText("0 overrides · 5 inherited settings")).toBeDefined();
      expect(resetAll().disabled).toBe(true);
    });

    it("offers another read when the config file cannot be read", async () => {
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => json(502, { error: "GitHub is away" }) });
      await show({ ...foundry });
      expect(await within(council()).findByRole("button", { name: "Try again" })).toBeDefined();
      expect(within(council()).getByRole<HTMLButtonElement>("button", { name: "Override Council review" }).disabled).toBe(true);
    });

    it("lists a project that overrides only this under Project overrides, with its value", async () => {
      await show({ factory: { ...own, p1: { ...working, follows: following } }, fleet: seeded });
      expect(screen.getByText("1 follows every default")).toBeDefined();
      expect(screen.getByText("1 project has overrides.")).toBeDefined();
      const heading = screen.getByRole("heading", { name: "Project overrides" });
      const row = within(heading.parentElement!.nextElementSibling as HTMLElement).getByRole("button", { name: "Edit foundry" });
      expect(within(row).getByText("Council review: Advises").className).toContain("text-(--set-accent-text)");
      expect(within(heading.parentElement!.nextElementSibling as HTMLElement).queryByRole("button", { name: "Edit demo" })).toBeNull();
    });
  });

  it("counts an unsaved override with the groups it moves between", async () => {
    await show(at);
    fireEvent.click(screen.getByRole("button", { name: "Use default for Priority" }));
    fireEvent.click(within(screen.getByRole("navigation", { name: "Breadcrumb" })).getByRole("button", { name: "All projects" }));
    expect(await screen.findByText("2 follow every default")).toBeDefined();
    expect(screen.queryByRole("heading", { name: "Project overrides" })).toBeNull();
  });
});

const resizable = () => {
  const heard = new Set<() => void>();
  const media = { matches: true, addEventListener: (_: string, listener: () => void) => void heard.add(listener), removeEventListener: (_: string, listener: () => void) => void heard.delete(listener) };
  vi.stubGlobal("matchMedia", () => media);
  return (wide: boolean) =>
    act(() => {
      media.matches = wide;
      heard.forEach((listener) => listener());
    });
};

describe("a project with no factory config", () => {
  const TASK = "Add .dw/config.yml to o/foundry.";
  const status = (project: string, extra: object): FactoryStatus => ({ project, pass: 1, holds: true, generation: 1, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: { kind: "app", slug: "bot" }, ...extra });

  const list = async (extra: object, answer?: Promise<void>, path = "/settings/projects") => {
    const factory = { p1: working, p2: working };
    const daemon = fakeDaemon({
      "GET /api/factory": () =>
        json(200, {
          settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high", pool: "ignore" },
          projects: projects.map(({ id, name }) => ({ id, name, factory: working, writer: ME, status: status(id, id === "p2" ? extra : {}) })),
        }),
      [`POST /api/machines/${ME}/github/repo-config`]: async () => {
        await answer;
        return json(200, { state: "absent", default_branch: "main", setup_task: TASK });
      },
    });
    const onNewTask = vi.fn();
    const state = { ...emptyState, synced: true, settings: settings({ projects, factory: seeded }), held: { [ME]: held(["bot"]).m1! } };
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()} onNewTask={onNewTask}>
          <FactoryContext.Provider value={factory}>
            <SettingsProjects {...pageProps({ state, machines: [{ ...machine, id: ME, rank: 1 }], here: ME })} />
          </FactoryContext.Provider>
        </TerminalActions>,
      ),
      path,
    );
    return { daemon, onNewTask };
  };
  const rowOf = (button: HTMLElement) => within(button.closest("div:has([data-opens])") as HTMLElement).getAllByRole("button", { name: /^Edit / }).map((b) => b.getAttribute("aria-label"));
  const missing = { idle: "the .dw/config.yml on main is missing", config_missing: true };

  it.each([
    ["Add config", true],
    ["Create the config", false],
  ])("offers %s on its own row, and opens New task with the setup task", async (name, wide) => {
    vi.stubGlobal("matchMedia", () => ({ matches: wide, addEventListener: () => {}, removeEventListener: () => {} }));
    const { daemon, onNewTask } = await list(missing);
    const button = await screen.findByRole("button", { name });
    expect(rowOf(button)).toEqual(["Edit foundry"]);
    fireEvent.click(button);
    await waitFor(() => expect(onNewTask).toHaveBeenCalledWith({ project: "p2", task: TASK, name: "" }));
    expect(daemon.reads.filter((call) => call.method === "POST")).toEqual([{ url: `/api/machines/${ME}/github/repo-config`, method: "POST", body: { login: "bot", owner: "o", name: "foundry" } }]);
  });

  const checking = async (path?: string) => {
    const resize = resizable();
    let answer = () => {};
    const shown = await list(missing, new Promise<void>((done) => (answer = done)), path);
    fireEvent.click(await screen.findByRole("button", { name: "Add config" }));
    return { ...shown, resize, answer: () => act(async () => answer()) };
  };
  const checks = (daemon: Awaited<ReturnType<typeof list>>["daemon"]) => daemon.reads.filter((call) => call.method === "POST").length;

  it("keeps a check going when the window crosses between the two layouts", async () => {
    const { daemon, onNewTask, resize, answer } = await checking();
    for (const wide of [false, true, false]) {
      resize(wide);
      expect((screen.getByRole("button", { name: "Checking…" }) as HTMLButtonElement).disabled).toBe(true);
    }
    await answer();
    await waitFor(() => expect(onNewTask).toHaveBeenCalledWith({ project: "p2", task: TASK, name: "" }));
    expect([onNewTask.mock.calls.length, checks(daemon)]).toEqual([1, 1]);
    expect(screen.getByRole("button", { name: "Create the config" })).toBeDefined();
  });

  it("stops a check when a project opens, and offers it again", async () => {
    const { onNewTask, answer } = await checking();
    fireEvent.click(screen.getByRole("button", { name: "Edit demo" }));
    const again = await screen.findByRole("button", { name: "Add config", hidden: true });
    await answer();
    expect((again as HTMLButtonElement).disabled).toBe(false);
    expect(onNewTask).not.toHaveBeenCalled();
    expect(screen.queryByText(/abort/i)).toBeNull();
  });

  it("keeps a check going when another project is picked in the side list", async () => {
    const { daemon, onNewTask, answer } = await checking("/settings/projects#project:p1");
    fireEvent.click(screen.getByRole("button", { name: "Edit foundry" }));
    await project("foundry");
    expect((screen.getByRole("button", { name: "Checking…" }) as HTMLButtonElement).disabled).toBe(true);
    await answer();
    await waitFor(() => expect(onNewTask).toHaveBeenCalledWith({ project: "p2", task: TASK, name: "" }));
    expect([onNewTask.mock.calls.length, checks(daemon)]).toEqual([1, 1]);
  });

  it("says Stopped on a phone only for what stops the factory", async () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }));
    await list({ owner_ignored: true });
    const edit = screen.getByRole("button", { name: "Edit foundry" });
    await waitFor(() => expect(edit.querySelector("[id$=about-status]")?.className).toContain("text-(--set-err)"));
    expect(within(edit).queryByText("Stopped")).toBeNull();
    cleanup();
    await list(missing);
    expect(await within(screen.getByRole("button", { name: "Edit foundry" })).findByText("Stopped")).toBeDefined();
  });
});

describe("a window that crosses between the two layouts", () => {
  it("keeps the Factory config text being written", async () => {
    const resize = resizable();
    fakeDaemon({ "GET /api/projects/p1/factory-config": () => json(200, { text: "factory:\n", head: "abc", branch: "main", errors: [], gate: { commands: 1, in_ci: false }, review: "review-gate" }) });
    await show({ path: "/settings/projects#project:p1" });
    fireEvent.change(await screen.findByLabelText("Factory config for demo"), { target: { value: "factory: mine" } });
    for (const wide of [false, true]) {
      resize(wide);
      expect(screen.queryByRole("heading", { name: "Project settings" }) === null).toBe(wide);
      expect((screen.getByLabelText("Factory config for demo") as HTMLTextAreaElement).value).toBe("factory: mine");
    }
  });

  it("keeps the Add project dialog open with what was typed", async () => {
    const resize = resizable();
    await show();
    fireEvent.click(screen.getByRole("button", { name: "Add project" }));
    fireEvent.change(screen.getByPlaceholderText("https://github.com/org/repo"), { target: { value: "https://github.com/o/new" } });
    fireEvent.change(screen.getByPlaceholderText("foundry"), { target: { value: "fresh" } });
    for (const wide of [false, true]) {
      resize(wide);
      const dialog = within(screen.getByRole("dialog", { name: "Add project" }));
      expect((dialog.getByPlaceholderText("https://github.com/org/repo") as HTMLInputElement).value).toBe("https://github.com/o/new");
      expect((dialog.getByPlaceholderText("foundry") as HTMLInputElement).value).toBe("fresh");
    }
  });

  it("keeps the menu open with the new name being typed, until another page of the settings shows", async () => {
    const resize = resizable();
    await show({ path: "/settings/projects#project:p1" });
    const trigger = () => screen.getByRole("button", { name: "More for demo" });
    fireEvent.pointerDown(trigger());
    fireEvent.click(trigger());
    const menu = () => within(screen.getByRole("dialog", { name: "More for demo" }));
    for (const wide of [false, true]) {
      resize(wide);
      expect(menu().getByRole("button", { name: "Rename demo" })).toBeDefined();
    }
    fireEvent.click(menu().getByRole("button", { name: "Rename demo" }));
    fireEvent.change(menu().getByLabelText("Name for demo"), { target: { value: "renamed" } });
    for (const wide of [false, true]) {
      resize(wide);
      expect((menu().getByLabelText("Name for demo") as HTMLInputElement).value).toBe("renamed");
    }
    fireEvent.click(menu().getByRole("button", { name: "Cancel" }));
    fireEvent.click(menu().getByRole("button", { name: "Rename demo" }));
    expect((menu().getByLabelText("Name for demo") as HTMLInputElement).value).toBe("demo");
    fireEvent.click(screen.getByRole("button", { name: "All projects" }));
    fireEvent.click(await screen.findByRole("button", { name: "Edit demo" }));
    await screen.findByRole("button", { name: "More for demo" });
    expect(screen.queryByRole("dialog", { name: "More for demo" })).toBeNull();
  });

  it("does not land a Build workflow link a second time", async () => {
    const resize = resizable();
    await show({ path: "/settings/projects#project:p1/build-workflow" });
    await waitFor(() => expect(document.activeElement?.getAttribute("aria-label")).toBe("Build workflow for demo"));
    (document.activeElement as HTMLElement).blur();
    for (const wide of [false, true]) {
      resize(wide);
      expect(document.activeElement).toBe(document.body);
    }
  });
});

describe("a link to a part of an open project", () => {
  const until = <T,>() => {
    let give: (value: T) => void = () => {};
    const waited = new Promise<T>((done) => (give = done));
    return { waited, give: (value: T) => act(async () => give(value)) };
  };
  const inPart = (part: string) => document.activeElement?.closest(`[data-land="project:p1/${part}"]`) != null;

  it("lands on Build workflow in a pane that turns out to be narrow", async () => {
    resizable();
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 560 } as DOMRect);
    await show({ path: "/settings/projects#project:p1/build-workflow" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("Build workflow for demo")));
    expect(screen.getByRole("heading", { name: "Project settings" })).toBeDefined();
  });

  it.each([
    ["factory-config", "GET /api/projects/p1/factory-config", { text: "factory:\n", head: "abc", branch: "main", errors: [], gate: { commands: 1, in_ci: false }, review: "review-gate" }],
    ["merge-queue", "GET /api/projects/p1/merge-queue", { open: true, waits_for: [], refused: "" }],
  ])("lands on %s once, when its answer is late", async (part, route, body) => {
    const { waited, give } = until<Response>();
    const focused = vi.spyOn(HTMLElement.prototype, "focus");
    const landings = () => focused.mock.contexts.filter((on) => (on as HTMLElement).closest(`[data-land="project:p1/${part}"]`)).length;
    const daemon = fakeDaemon({ [route]: () => waited });
    await show({ path: `/settings/projects#project:p1/${part}` });
    await waitFor(() => expect(daemon.reads.length).toBeGreaterThan(0));
    expect(inPart(part)).toBe(false);
    await give(json(200, body));
    await waitFor(() => expect(inPart(part)).toBe(true));
    const director = screen.getByLabelText("Director login for demo");
    director.focus();
    fireEvent.change(director, { target: { value: "ruler" } });
    expect(lines()).toHaveLength(1);
    expect(document.activeElement).toBe(director);
    expect(landings()).toBe(1);
  });
});
