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
}

const show = ({ factory = { p1: working, p2: working }, fleet, logins = ["bot"], path = "/settings/projects" }: Given = {}) =>
  renderApp(
    <FactoryContext.Provider value={factory}>
      <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects, ...(fleet && { factory: fleet }) }), held: held(logins) }, machines: [machine] })} />
    </FactoryContext.Provider>,
    path,
  );

const open = (name: string) => fireEvent.click(screen.getByRole("button", { name: `Edit ${name}` }));
const project = (name: string) => screen.findByRole("region", { name });
const row = (region: HTMLElement, setting: string) => within(region).getByText(setting, { selector: "td p" }).closest("tr")!;
const press = (region: HTMLElement, setting: string, name: string) => fireEvent.click(within(row(region, setting)).getByRole("button", { name }));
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

  it("says which machines hold its GitHub login", async () => {
    await show();
    open("demo");
    expect(row(await project("demo"), "GitHub login").textContent).toContain("held on 1/1 machines");
  });
});

describe("an override", () => {
  it("opens its control before the fleet has project defaults, and is saved with no follows", async () => {
    const calls = fakeDaemon({ "POST /api/projects/p1/factory": () => json(200, { factory: { ...working, priority: "high" }, unreadable: false }) }).reads;
    await show();
    open("demo");
    const region = await project("demo");
    press(region, "Priority", "Override");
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

  it("goes back to the default with no follows while the fleet has none", async () => {
    await show({ factory: { p1: { ...working, priority: "high" }, p2: working } });
    open("demo");
    press(await project("demo"), "Priority", "Use default");
    expect(lines()).toEqual([" · demo priority High → Normal"]);
  });
});

describe("a default", () => {
  it("names how many projects follow a change to it", async () => {
    await show({ fleet: seeded, factory: { p1: { ...working, follows: following }, p2: { ...working, follows: { ...following, priority: false } } } });
    fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
    expect(lines()).toEqual([" · All projects priority (1 project follows) Normal → Low"]);
  });

  it("reads as none while no login is chosen, so a held one can be picked", async () => {
    await show({ factory: { p1: { ...working, logins: [], login: "" }, p2: { ...working, logins: [], login: "" } } });
    const pick = screen.getByLabelText<HTMLSelectElement>("Default GitHub login");
    expect(pick.selectedOptions[0].textContent).toBe("None");
    fireEvent.change(pick, { target: { value: "bot" } });
    expect(lines()).toEqual([" · Default GitHub login (2 projects follow) (none) → bot"]);
  });

  it("says how to add a login when no other is held", async () => {
    await show({ logins: [] });
    expect(screen.getByText("foundryd secret set github:<login>")).toBeDefined();
    cleanup();
    await show({ logins: ["bot", "ops"] });
    expect(screen.queryByText("foundryd secret set github:<login>")).toBeNull();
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
