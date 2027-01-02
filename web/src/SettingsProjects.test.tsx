import { onlineManager } from "@tanstack/react-query";
import { Link, useRouterState } from "@tanstack/react-router";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type FactoryStatus, type MachineHeld, type Project, type ProjectFactory, type ProjectHost, type VimsHost } from "./api";
import type { FactoryOverview } from "./generated/rest";
import type { ActingAs, CouncilGate, FactorySettings, HostKind } from "./generated/wire";
import { cardKey } from "./cards";
import { useComposerDraft } from "./composerDraft";
import { FactoryContext } from "./factory";
import { emptyState, fleet, type MachineView } from "./fleet";
import { BUILDER_SINCE, COUNCIL_FIRST_SINCE, COUNCIL_GATE_SINCE, FACTORY_DEFAULTS, MIN_PROTOCOL, PROJECT_DEFAULTS_SINCE, PROJECT_MODEL_SINCE } from "./generated/limits";
import { SettingsProjects } from "./SettingsProjects";
import { browserZone, slotText } from "./scheduleApi";
import { factoryStatus, heldUp, liveRun, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import type { FactoryConfig } from "./generated/rest";
import { fakeDaemon as daemonWith, json, pageProps, renderApp, type Routes } from "./test-utils";

beforeEach(() => void mockFetch());
afterEach(() => vi.unstubAllGlobals());

const projects: Project[] = [
  { id: "p1", name: "demo", repo: "/tmp/demo.git" },
  { id: "p2", name: "foundry", repo: "https://github.com/o/foundry.git" },
];
const off: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };
const both: Record<string, ProjectFactory> = { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }, p2: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" } };
const following = { login: true, on: true, priority: true };

const machine = (id: string, name: string, status: MachineView["status"] = "online"): MachineView => ({ id, name, listed: true, status, sample: null, workspaces: [] });
const held = (logins: string[], over: Partial<MachineHeld> = {}): MachineHeld => ({ logins, skill: true, default: "bot", gateway: { key: true, management: false }, vims: null, ...over });
const LOGINS = ["bot", "ops", "robot", "robot2", "robot3", "x", "elsewhere", "ops2", "typed", "fac-default"];
const keeper = machine("m0", "keeper");

type Given = {
  factory?: Record<string, ProjectFactory> | undefined;
  held?: Record<string, MachineHeld>;
  machines?: MachineView[];
  vims?: VimsHost;
  projectHost?: Record<string, ProjectHost>;
  statuses?: Record<string, FactoryStatus>;
  fleetFactory?: FactorySettings;
  projects?: Project[];
  seq?: number;
  dismissed?: string[];
  council?: CouncilGate;
};
let setGiven: (change: Partial<Given>) => void = () => {};

function Harness({ initial }: { initial: Given }) {
  const [given, set] = useState<Given>(initial);
  useEffect(() => {
    setGiven = (change) => set((g) => ({ ...g, ...change }));
  }, []);
  const state = {
    ...emptyState,
    synced: true,
    settings: settings({ projects: given.projects ?? projects, ...(given.council && { council: { gate: given.council } }), ...(given.seq !== undefined && { seq: given.seq }), ...(given.vims && { host: { vims: given.vims } }), ...(given.projectHost && { project_host: given.projectHost }), ...(given.fleetFactory && { factory: given.fleetFactory }), ...(given.dismissed && { dismissed: given.dismissed }) }),
    held: given.held ?? { m0: held(LOGINS) },
    factory: given.statuses,
  };
  return (
    <FactoryContext.Provider value={given.factory}>
      <SettingsProjects {...pageProps({ state, machines: given.machines ?? [keeper] })} />
    </FactoryContext.Provider>
  );
}

const overview = (over: Partial<FactoryOverview> = {}): FactoryOverview => ({ settings: FACTORY_DEFAULTS, projects: [], ...over });
const quiet: Routes = { "GET /api/factory": () => json(200, overview()) };
const fakeDaemon = (routes: Routes, ...answers: (Response | Promise<Response>)[]) => daemonWith({ ...quiet, ...routes }, ...answers);
const mockFetch = (...answers: Response[]) => fakeDaemon({}, ...answers).calls;

async function go(name: string) {
  fireEvent.click(screen.getAllByRole("button", { name: `Edit ${name}` })[0]);
  return screen.findByRole("region", { name });
}

async function show(given: Given = { factory: both }, open?: string) {
  const view = await renderApp(<Harness initial={given} />, "/settings/projects");
  if (open) await go(open);
  return view;
}

async function reopen() {
  await toList();
  await go("foundry");
}

async function toList() {
  fireEvent.click(within(screen.getByRole("navigation", { name: "Breadcrumb" })).getByRole("button", { name: "All projects" }));
  await waitFor(() => expect(screen.queryByRole("navigation", { name: "Breadcrumb" })).toBeNull());
}

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const block = (name: string) => screen.getByRole("region", { name });
const input = (label: string) => screen.getByLabelText(label) as HTMLInputElement;
const type = (label: string, value: string) => fireEvent.change(input(label), { target: { value } });
const statusOf = (name: string) => screen.getByRole("button", { name: `Edit ${name}` }).querySelector<HTMLElement>("[id$='-about-status']")!;
const settingRow = (name: string, setting: string) => within(block(name)).getByText(setting, { selector: "td p" }).closest("tbody") as HTMLElement;
const control = (name: string, setting: string) => within(settingRow(name, setting)).queryByLabelText(`${setting} for ${name}`) as HTMLSelectElement | null;
const press = (name: string, setting: string, button: "Override" | "Use default") => fireEvent.click(within(settingRow(name, setting)).getByRole("button", { name: `${button === "Override" ? button : `${button} for`} ${setting}` }));
function own(name: string, setting: string): HTMLSelectElement {
  if (!control(name, setting)) press(name, setting, "Override");
  return control(name, setting)!;
}
function choose(name: string, setting: string, value: string) {
  const pick = own(name, setting);
  expect(Array.from(pick.options).map((o) => o.value)).toContain(value);
  fireEvent.change(pick, { target: { value } });
}
function shown(name: string, setting: string): string {
  const pick = control(name, setting);
  if (pick) return pick instanceof HTMLSelectElement ? pick.value : (pick as HTMLElement).textContent!;
  const text = settingRow(name, setting).querySelectorAll("td")[1].querySelector("[title]")!.getAttribute("title")!;
  return ({ Enabled: "true", Disabled: "false", None: "" } as Record<string, string>)[text] ?? text;
}
const reads = (name: string) => shown(name, "Factory");
const loginOf = (name: string) => shown(name, "GitHub login");
const flip = (name: string) => {
  const pick = own(name, "Factory");
  fireEvent.change(pick, { target: { value: pick.value === "true" ? "false" : "true" } });
};
const openAdd = () => fireEvent.click(screen.getByRole("button", { name: "Add project" }));
const addClosed = () => expect(screen.queryByRole("dialog", { name: "Add project" })).toBeNull();
const posts = <T extends { method: string }>(calls: T[]) => calls.filter((c) => c.method === "POST");
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const pickModel = (label: string, model: string) => {
  fireEvent.click(screen.getByRole("button", { name: label }));
  fireEvent.click(within(within(screen.getByTestId("model-picker-popover")).getByRole("group", { name: "Models" })).getByRole("button", { name: model }));
};
const seeded = (over: Partial<NonNullable<FactorySettings["project_defaults"]>> = {}): FactorySettings => ({ ...FACTORY_DEFAULTS, project_defaults: { login: "bot", on: true, priority: "normal", ...over } });

describe("SettingsProjects", () => {
  it("lists a row per project that opens it, its name titled with its repo, and shows its factory as the context holds it", async () => {
    await show({ factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" } } });
    const rows = screen.getAllByRole("button", { name: /^Edit / });
    expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual(["Edit demo", "Edit foundry"]);
    expect(within(rows[0]).getByText("demo").getAttribute("title")).toBe("/tmp/demo.git");
    expect(within(rows[1]).getByText("foundry").getAttribute("title")).toBe("https://github.com/o/foundry.git");
    expect(rows[0].textContent).toContain("factory off");

    const region = await go("demo");
    expect(region.id).toBe("project-p1");
    expect(reads("demo")).toBe("false");
    expect(loginOf("demo")).toBe("bot");
    expect(screen.queryByLabelText("Pause claims for demo")).toBeNull();
    expect(bar()).toBeNull();
  });

  it("says so when there are no projects, and still offers the Add form", async () => {
    mockFetch();
    await renderApp(
      <FactoryContext.Provider value={{}}>
        <SettingsProjects {...pageProps()} />
      </FactoryContext.Provider>,
    );
    expect(screen.getByText("No projects yet.")).toBeDefined();
    expect(screen.queryByText(/use every default/)).toBeNull();
    openAdd();
    expect(screen.getByLabelText("Name")).toBeDefined();
  });

  it("offers no factory controls before the settings arrive, so nothing is sent from a guess, and fetches nothing", async () => {
    const calls = mockFetch();
    await show({ factory: undefined });
    expect(screen.queryByText(/use every default/)).toBeNull();
    expect(screen.getByRole("button", { name: "Edit demo" }).querySelectorAll(".border-2")).toHaveLength(0);
    const region = await go("demo");
    expect(within(region).getByText("The factory setting shows once the daemon's settings arrive.")).toBeDefined();
    expect(within(region).queryByRole("combobox")).toBeNull();
    expect(within(region).queryByRole("button", { name: /^Override / })).toBeNull();
    expect(within(region).queryByLabelText("Director login for demo")).toBeNull();
    expect(within(region).queryByText(/inherited setting/)).toBeNull();
    expect(within(region).getByRole<HTMLButtonElement>("button", { name: "Reset all to defaults" }).disabled).toBe(true);
    expect(calls).toHaveLength(0);
  });

  describe("the review bar", () => {
    it("takes a project's Factory and GitHub login, each as old → new, and marks their rows, with no pause claims", async () => {
      await show(undefined, "demo");
      flip("demo");
      choose("demo", "GitHub login", "robot");

      const region = bar()!;
      expect(region.textContent).toContain("2 changes");
      expect(within(region).getAllByLabelText("demo factory")).toHaveLength(1);
      expect(within(region).getByLabelText("demo factory").textContent).toContain("demo factory Enabled → Disabled");
      expect(within(region).getByLabelText("demo GitHub login").textContent).toContain("bot → robot");
      expect(region.textContent).not.toContain("pause claims");
      expect(block("demo").querySelectorAll("[data-changed]")).toHaveLength(2);
      await go("foundry");
      expect(block("foundry").querySelectorAll("[data-changed]")).toHaveLength(0);
    });

    it("lets a field put back to what is saved leave the bar", async () => {
      await show(undefined, "demo");
      flip("demo");
      expect(bar()).not.toBeNull();
      flip("demo");
      expect(bar()).toBeNull();
      choose("demo", "GitHub login", "robot");
      choose("demo", "GitHub login", "bot");
      expect(bar()).toBeNull();
    });

    it("discards every edit, in every project", async () => {
      await show(undefined, "demo");
      flip("demo");
      await go("foundry");
      choose("foundry", "GitHub login", "x");
      fireEvent.click(screen.getByRole("button", { name: "Discard" }));
      expect(bar()).toBeNull();
      expect(loginOf("foundry")).toBe("ops");
      await go("demo");
      expect(reads("demo")).toBe("true");
    });

    it("sends one request per changed project, each the whole object, and the bar leaves", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }), json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: true } }));
      await show(undefined, "demo");
      flip("demo");
      await go("foundry");
      flip("foundry");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(posts(calls)).toEqual(
        expect.arrayContaining([
          { url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: true, logins: ["bot"] } },
          { url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } },
        ]),
      );
      act(() => setGiven({ factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" }, p2: { on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" } } }));
      await waitFor(() => expect(bar()).toBeNull());
    });

    it("shows what the daemon answered before the settings arrive, and builds the next save from it", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: true } }));
      await show(undefined, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(reads("demo")).toBe("false");

      choose("demo", "GitHub login", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["x"] });
    });

    it("drops a kept answer once the settings move off what they held, so they can go back to it", async () => {
      const calls = mockFetch(json(200, { factory: { on: false, logins: ["bot"], login: "bot", paused: false } }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false } }));
      await show(undefined, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      act(() => setGiven({ factory: { ...both, p1: { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }));
      act(() => setGiven({ factory: both }));
      expect(reads("demo")).toBe("true");

      choose("demo", "GitHub login", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["x"] });
    });

    it("keeps the answer to the newest of two saves while the settings catch up to the first, and builds the next save from it", async () => {
      const a1 = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" as const };
      const a2 = { on: true, logins: ["x"], login: "x", paused: true, priority: "normal" as const };
      const calls = mockFetch(json(200, { factory: a1 }), json(200, { factory: a2 }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false } }));
      await show(undefined, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      choose("demo", "GitHub login", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      act(() => setGiven({ factory: { ...both, p1: a1 } }));
      expect(loginOf("demo")).toBe("x");
      expect(bar()).toBeNull();

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(calls[2].body).toEqual({ on: true, paused: false, logins: ["x"] });

      act(() => setGiven({ factory: { ...both, p1: a2 } }));
      expect(reads("demo")).toBe("true");
      expect(loginOf("demo")).toBe("x");
    });

    it("keeps the answer to a save still on its way when the settings catch up to the save before", async () => {
      let answer: (r: Response) => void = () => {};
      const later = new Promise<Response>((resolve) => (answer = resolve));
      const a1 = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" as const };
      const a2 = { on: true, logins: ["x"], login: "x", paused: true, priority: "normal" as const };
      const calls = mockFetch(json(200, { factory: a1 }), later as unknown as Response, json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false } }));
      await show(undefined, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      choose("demo", "GitHub login", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      act(() => setGiven({ factory: { ...both, p1: a1 } }));
      await act(async () => answer(json(200, { factory: a2 })));
      await waitFor(() => expect(bar()).toBeNull());
      expect(loginOf("demo")).toBe("x");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(calls[2].body).toEqual({ on: true, paused: false, logins: ["x"] });
    });

    it("follows a change made elsewhere that reaches the page after its save took effect and before the answer", async () => {
      let answer: (r: Response) => void = () => {};
      const later = new Promise<Response>((resolve) => (answer = resolve));
      const a1 = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" as const };
      const elsewhere = { on: true, logins: ["ops2"], login: "ops2", paused: true, priority: "normal" as const };
      const calls = mockFetch(later as unknown as Response, json(200, { factory: { on: true, logins: ["ops2"], login: "ops2", paused: false } }));
      await show(undefined, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      act(() => setGiven({ factory: { ...both, p1: a1 } }));
      act(() => setGiven({ factory: { ...both, p1: elsewhere } }));
      await act(async () => answer(json(200, { factory: a1 })));
      await waitFor(() => expect(bar()).toBeNull());
      expect(loginOf("demo")).toBe("ops2");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["ops2"] });
    });

    it("never shows or sends the placeholder of an answer that says it is unreadable", async () => {
      const calls = mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } }), json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
      await show({ factory: { p1: { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(loginOf("demo")).toBe("bot");
      expect(document.body.textContent).not.toContain("•••");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    });

    it("keeps the priority the project is held at, never the placeholder, when the answer is unreadable", async () => {
      const calls = mockFetch(
        json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: true, priority: "•••" } }),
        json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "low" } }),
      );
      await show({ factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "low" } } }, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(shown("demo", "Priority")).toBe("low");
      expect(document.body.textContent).not.toContain("•••");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"] });
      expect(JSON.stringify(calls.map((c) => c.body))).not.toContain("•••");
    });

    it("sends a follower of a blank default login no login, and draws the coverage of the login the coordinator picked", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["fac-default"], login: "fac-default", paused: false, follows: following } }));
      const own = { ...following, login: false };
      await show({ factory: { p1: { ...both.p1, follows: own }, p2: { ...both.p2, follows: own } }, fleetFactory: seeded({ login: "" }) }, "demo");
      press("demo", "GitHub login", "Use default");
      expect(loginOf("demo")).toBe("");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls[0].body).toEqual({ on: true, paused: false, follows: following });
      expect(within(settingRow("demo", "GitHub login")).getByTestId("coverage").getAttribute("title")).toBe("fac-default");
    });

    it("keeps a login chosen while a save is on its way, listed against what the save made the saved value", async () => {
      let answer: (r: Response) => void = () => {};
      const later = new Promise<Response>((resolve) => (answer = resolve));
      const calls = mockFetch(later as unknown as Response);
      await show(undefined, "demo");
      choose("demo", "GitHub login", "robot");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      choose("demo", "GitHub login", "robot2");
      await act(async () => answer(json(200, { factory: { on: true, logins: ["robot"], login: "robot", paused: false } })));

      await waitFor(() => expect(bar()?.textContent).toContain("robot → robot2"));
      expect(loginOf("demo")).toBe("robot2");
      expect(settingRow("demo", "GitHub login").getAttribute("data-moved")).toBeNull();
      expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
      expect(screen.queryByRole("button", { name: "Look again" })).toBeNull();
    });

    it("shows a project's two logins as one choice with a coverage line each, and saves the login chosen as its only one", async () => {
      const machines = [machine("m1", "personal-mac"), machine("m2", "studio-mini")];
      const two: ProjectFactory = { on: true, logins: ["tomkaczocha", "rawphp"], login: "tomkaczocha", paused: false, priority: "normal" };
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["rawphp"], login: "rawphp", paused: false } }));
      await show({ factory: { p1: two }, machines, held: { m1: held(["tomkaczocha"]), m2: held(["rawphp"]) } }, "demo");
      expect(own("demo", "GitHub login").value).toBe("tomkaczocha, rawphp");
      const lines = within(settingRow("demo", "GitHub login")).getAllByTestId("coverage");
      expect(lines.map((l) => l.textContent)).toEqual(["tomkaczocha · held on personal-mac · not on studio-mini", "rawphp · held on studio-mini · not on personal-mac"]);
      expect(bar()).toBeNull();

      choose("demo", "GitHub login", "rawphp");
      expect(bar()!.textContent).toContain("tomkaczocha, rawphp → rawphp");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["rawphp"] });
    });

    it("builds each request from the newest context value plus the edits, not from what was there at the edit", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
      await show(undefined, "demo");
      flip("demo");
      act(() => setGiven({ factory: { ...both, p1: { on: true, logins: ["elsewhere"], login: "elsewhere", paused: false, priority: "normal" } } }));
      expect(loginOf("demo")).toBe("elsewhere");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["elsewhere"] });
    });

    it("keeps a refused project in the bar with its reason beside its field, while another project's save leaves", async () => {
      const calls = mockFetch(json(409, { error: "no machine holds a token for robot" }), json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: true } }));
      await show(undefined, "demo");
      choose("demo", "GitHub login", "robot");
      await go("foundry");
      flip("foundry");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      act(() => setGiven({ factory: { ...both, p2: { on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" } } }));

      await waitFor(() => expect(bar()?.textContent).toContain("1 change"));
      expect(bar()?.textContent).toContain("demo GitHub login");
      expect(bar()?.textContent).not.toContain("foundry factory");
      expect(within(block("foundry")).queryByText("no machine holds a token for robot")).toBeNull();
      await go("demo");
      expect(within(settingRow("demo", "GitHub login")).getByText("no machine holds a token for robot")).toBeDefined();
      expect(loginOf("demo")).toBe("robot");
    });

    it("shows a refused Factory-only change in the Factory row, not the login's, and keeps it in the bar", async () => {
      mockFetch(json(400, { error: "the repo is not a GitHub https URL" }));
      await show({ factory: { ...both, p1: off } }, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the repo is not a GitHub https URL");
      expect(settingRow("demo", "Factory").contains(message)).toBe(true);
      expect(settingRow("demo", "GitHub login").contains(message)).toBe(false);
      expect(bar()?.textContent).toContain("demo factory");
    });

    it("places a refusal by the field the daemon names, not beside the login that was edited with it", async () => {
      mockFetch(json(409, { error: "cannot turn the fleet switch on while the host switch is on", field: "on" }));
      await show({ factory: { ...both, p1: off } }, "demo");
      flip("demo");
      choose("demo", "GitHub login", "robot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));

      const message = await within(block("demo")).findByText("cannot turn the fleet switch on while the host switch is on");
      expect(settingRow("demo", "Factory").contains(message)).toBe(true);
      expect(settingRow("demo", "GitHub login").contains(message)).toBe(false);
    });

    it("places a refusal that names the logins beside the login, and one that names no field where the login was edited", async () => {
      mockFetch(json(422, { error: "a login is letters, digits, - and _", field: "logins" }), json(422, { error: "no field named" }));
      await show({ factory: { ...both, p1: off } }, "demo");
      flip("demo");
      choose("demo", "GitHub login", "robot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const named = await within(block("demo")).findByText("a login is letters, digits, - and _");
      expect(settingRow("demo", "GitHub login").contains(named)).toBe(true);
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const unnamed = await within(block("demo")).findByText("no field named");
      expect(settingRow("demo", "GitHub login").contains(unnamed)).toBe(true);
    });

    it("shows a refused turn-off in the Factory row", async () => {
      mockFetch(json(409, { error: "the factory is busy" }));
      await show(undefined, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the factory is busy");
      expect(settingRow("demo", "Factory").contains(message)).toBe(true);
      expect(settingRow("demo", "GitHub login").contains(message)).toBe(false);
    });

    it("places a refusal that names the pause in the Factory row, and one that names the priority in the Priority row", async () => {
      mockFetch(json(409, { error: "the pause is held elsewhere", field: "paused" }), json(409, { error: "the priority is held elsewhere", field: "priority" }));
      await show(undefined, "demo");
      choose("demo", "GitHub login", "robot");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const paused = await within(block("demo")).findByText("the pause is held elsewhere");
      expect(settingRow("demo", "Factory").contains(paused)).toBe(true);
      expect(settingRow("demo", "GitHub login").contains(paused)).toBe(false);

      choose("demo", "Priority", "high");
      fireEvent.click(screen.getByRole("button", { name: /^Save \d+ changes$/ }));
      const priority = await within(block("demo")).findByText("the priority is held elsewhere");
      expect(settingRow("demo", "Priority").contains(priority)).toBe(true);
    });

    it("marks a row whose value changed elsewhere since it was edited, and asks for a look before it sends", async () => {
      const calls = mockFetch();
      await show(undefined, "demo");
      choose("demo", "GitHub login", "robot");
      act(() => setGiven({ factory: { ...both, p1: { on: true, logins: ["ops2"], login: "ops2", paused: false, priority: "normal" } } }));

      const row = settingRow("demo", "GitHub login");
      expect(row.getAttribute("data-moved")).toBe("true");
      expect(row.textContent).toContain("This changed elsewhere, to ops2, since you edited it.");
      fireEvent.click(screen.getByRole("button", { name: "Look again" }));
      expect(calls).toHaveLength(0);
      expect(settingRow("demo", "GitHub login").getAttribute("data-moved")).toBeNull();
      expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
    });
  });

  describe("priority", () => {
    it("shows the stored priority, Normal for a project with none, and says what it does", async () => {
      await show({ factory: { p1: { ...both.p1, priority: "low" }, p2: { on: true, logins: ["ops"], login: "ops", paused: false } as ProjectFactory } });
      expect(screen.getByText("Priority: a free slot goes to the project furthest below its share. High takes about twice Normal's share, Low about half.")).toBeDefined();
      await go("demo");
      expect(shown("demo", "Priority")).toBe("low");
      expect(Array.from(own("demo", "Priority").options).map((o) => [o.value, o.text])).toEqual([
        ["high", "High"],
        ["normal", "Normal"],
        ["low", "Low"],
      ]);
      expect(within(settingRow("demo", "Priority")).getByText("High gets about twice the share of Normal.")).toBeDefined();
      await go("foundry");
      expect(shown("foundry", "Priority")).toBe("normal");
      expect(bar()).toBeNull();
    });

    it("heads a project's table with Setting, All projects and its name, and names each control by its setting and project", async () => {
      await show(undefined, "demo");
      expect(within(block("demo")).getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Setting", "All projects", "demo"]);
      expect(Array.from(block("demo").querySelectorAll("tbody td > p:first-child")).slice(0, 5).map((p) => p.textContent)).toEqual(["GitHub login", "Factory", "Priority", "Model", "Effort"]);
      const pick = own("demo", "Priority");
      expect(within(block("demo")).getByRole("combobox", { name: "Priority for demo" })).toBe(pick);
    });

    it("marks a priority that moved elsewhere and names it as the bar does", async () => {
      await show(undefined, "demo");
      choose("demo", "Priority", "low");
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, priority: "high" } } }));
      const row = settingRow("demo", "Priority");
      expect(row.hasAttribute("data-moved")).toBe(true);
      expect(row.textContent).toContain("This changed elsewhere, to High, since you edited it.");
    });

    it("marks the row changed and lists the change in the bar, and puts it back out when set to what is saved", async () => {
      await show(undefined, "demo");
      choose("demo", "Priority", "high");
      expect(bar()!.textContent).toContain("1 change");
      expect(within(bar()!).getByLabelText("demo priority").textContent).toContain("Normal → High");
      expect(settingRow("demo", "Priority").hasAttribute("data-changed")).toBe(true);
      choose("demo", "Priority", "normal");
      expect(bar()).toBeNull();
    });

    it("sends the priority with the other edited fields on Save", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "high" } }));
      await show(undefined, "demo");
      choose("demo", "Priority", "high");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["bot"], priority: "high" });
    });

    it("sends no priority when only the Factory or the login changed", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "low" } }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false, priority: "low" } }));
      await show({ factory: { ...both, p1: { ...both.p1, priority: "low" }, p2: { ...both.p2, priority: "low" } } }, "demo");
      flip("demo");
      await go("foundry");
      choose("foundry", "GitHub login", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      for (const call of posts(calls) as unknown as { body: object }[]) expect("priority" in call.body).toBe(false);
    });

    it("keeps the new value shown after an accepted save while the context still holds the old one", async () => {
      mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "high" } }));
      await show(undefined, "demo");
      choose("demo", "Priority", "high");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(shown("demo", "Priority")).toBe("high");
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, priority: "high" } } }));
      expect(shown("demo", "Priority")).toBe("high");
    });

    it("shows a refused priority-only save beside Priority and keeps the edit", async () => {
      mockFetch(json(409, { error: "the factory is busy" }));
      await show(undefined, "demo");
      choose("demo", "Priority", "low");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the factory is busy");
      expect(settingRow("demo", "Priority").contains(message)).toBe(true);
      expect(shown("demo", "Priority")).toBe("low");
      expect(bar()?.textContent).toContain("demo priority");
    });
  });

  describe("the retired arbiter login", () => {
    const ARB = "foundry-arbiter";

    it("has no Arbiter setting or field, and shows a project's stored arbiter nowhere", async () => {
      await show({ factory: { ...both, p1: { ...both.p1, arbiter: ARB } } });
      expect(document.body.textContent).not.toContain(ARB);
      await go("demo");
      expect(within(block("demo")).queryByText("Arbiter", { selector: "td p" })).toBeNull();
      expect(screen.queryByRole("textbox", { name: /arbiter/i })).toBeNull();
      expect(document.body.textContent).not.toContain(ARB);
      expect(bar()).toBeNull();
    });

    it("sends no arbiter login for a project that holds one", async () => {
      const calls = mockFetch(json(200, { factory: { ...both.p1, arbiter: ARB, paused: true } }));
      await show({ factory: { ...both, p1: { ...both.p1, arbiter: ARB } } }, "demo");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    });

    it("shows a refusal an older daemon names the arbiter in beside the field that was edited", async () => {
      mockFetch(json(422, { error: "the arbiter must not be one of the project's GitHub logins", field: "arbiter" }));
      await show(undefined, "demo");
      choose("demo", "GitHub login", "ops");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the arbiter must not be one of the project's GitHub logins");
      expect(settingRow("demo", "GitHub login").contains(message)).toBe(true);
      expect(bar()?.textContent).toContain("demo GitHub login");
    });
  });

  describe("director", () => {
    const DIR = "foundry-director";
    const director = (name: string) => input(`Director login for ${name}`);
    const help = "Only for rulings on review-gate findings: the GitHub login the Director posts them under. Answers and retries need no login. It needs write access to the repo. It must not be one of the project's GitHub logins or an instructor.";

    it("shows each project's Director login with what it does, blank for none", async () => {
      await show({ factory: { ...both, p1: { ...both.p1, director: DIR } } }, "demo");
      expect(within(block("demo")).getByRole("textbox", { name: "Director login for demo" })).toBe(director("demo"));
      expect(director("demo").value).toBe(DIR);
      expect(within(director("demo").closest("[data-row]") as HTMLElement).getByText(help)).toBeDefined();
      await go("foundry");
      expect(director("foundry").value).toBe("");
      expect(bar()).toBeNull();
    });

    it("waits in the bar as the project's director, and leaves it when put back to what is saved", async () => {
      await show(undefined, "demo");
      type("Director login for demo", ` ${DIR} `);
      expect(bar()!.textContent).toContain("1 change");
      expect(within(bar()!).getByLabelText("demo director").textContent).toContain(`(none) → ${DIR}`);
      expect(director("demo").closest("[data-row]")!.hasAttribute("data-changed")).toBe(true);
      type("Director login for demo", " ");
      expect(bar()).toBeNull();
    });

    it("sends the director only when it changed, and a blank as none", async () => {
      const calls = mockFetch(
        json(200, { factory: { ...both.p1, director: DIR } }),
        json(200, { factory: { ...both.p1, director: DIR, paused: true } }),
        json(200, { factory: { ...both.p1, paused: true } }),
      );
      await show(undefined, "demo");
      type("Director login for demo", DIR);
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], director: DIR });
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, director: DIR } } }));
      await waitFor(() => expect(bar()).toBeNull());

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect("director" in (posts(calls)[1] as unknown as { body: object }).body).toBe(false);
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, director: DIR, paused: true } } }));
      await waitFor(() => expect(bar()).toBeNull());

      type("Director login for demo", "");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(posts(calls)[2]).toMatchObject({ body: { on: true, paused: true, logins: ["bot"], director: "" } });
    });

    it("keeps the new login shown after an accepted save while the context still holds the old one", async () => {
      mockFetch(json(200, { factory: { ...both.p1, director: DIR } }));
      await show(undefined, "demo");
      type("Director login for demo", DIR);
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(director("demo").value).toBe(DIR);
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, director: DIR } } }));
      expect(director("demo").value).toBe(DIR);
    });

    it("shows a refusal that names the director beside it, not the login, and keeps the edit in the bar", async () => {
      const refusal = "The instructors in .dw/config.yml could not be read, so the Director login was not saved.";
      mockFetch(json(422, { error: refusal, field: "director" }));
      await show(undefined, "demo");
      type("Director login for demo", DIR);
      choose("demo", "GitHub login", "ops");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));

      const message = await within(block("demo")).findByText(refusal);
      expect(director("demo").closest("[data-row]")!.contains(message)).toBe(true);
      expect(settingRow("demo", "GitHub login").contains(message)).toBe(false);
      expect(director("demo").value).toBe(DIR);
      expect(bar()?.textContent).toContain("demo director");
    });
  });

  describe("allowed machines", () => {
    const fleetOf = [machine("m1", "mini"), machine("m2", "studio", "offline"), machine("m3", "tower")];
    const limited = (ids: string[]) => ({ ...both, p1: { ...both.p1, machines: ids } });
    const group = (name: string) => within(block(name)).getByRole("group", { name: `Allowed machines for ${name}` });
    const boxes = (name: string) => within(group(name)).getAllByRole<HTMLInputElement>("checkbox");
    const box = (name: string, label: string) => within(group(name)).getByRole<HTMLInputElement>("checkbox", { name: label });
    const chosen = (name: string) => within(block(name)).getByTestId("allowed-machines").textContent;
    const labels = (name: string) => boxes(name).map((b) => b.closest("label")!.textContent);

    it("lists every machine of the fleet, offline ones included, and reads Any machine when none is chosen", async () => {
      await show({ factory: both, machines: [...fleetOf, { ...machine("m4", "gone"), listed: false }] }, "demo");
      expect(within(block("demo")).getByText("Allowed machines")).toBeDefined();
      expect(within(block("demo")).getByText("Only these machines build this project and run its gate. When none of them can take an issue, it waits, and it does not overflow to Vims. A run already going keeps its machine.")).toBeDefined();
      expect(labels("demo")).toEqual(["mini", "studio", "tower"]);
      expect(boxes("demo").some((b) => b.checked)).toBe(false);
      expect(chosen("demo")).toBe("Any machine");
      expect(bar()).toBeNull();
    });

    it("shows the machines chosen, for a repo on GitHub and one that is not", async () => {
      await show({ factory: { ...limited(["m3", "m1"]), p2: { ...both.p2, machines: ["m2"] } }, machines: fleetOf }, "demo");
      expect(chosen("demo")).toBe("mini, tower");
      expect([box("demo", "mini").checked, box("demo", "studio").checked, box("demo", "tower").checked]).toEqual([true, false, true]);
      await go("foundry");
      expect(chosen("foundry")).toBe("studio");
      expect(bar()).toBeNull();
    });

    it("waits in the bar by the machines' names, and leaves the bar when put back", async () => {
      await show({ factory: both, machines: fleetOf }, "demo");
      fireEvent.click(box("demo", "tower"));
      fireEvent.click(box("demo", "mini"));
      expect(bar()!.textContent).toContain("1 change");
      expect(within(bar()!).getByLabelText("demo allowed machines").textContent).toContain("Any machine → mini, tower");
      expect(group("demo").closest("[data-row]")!.hasAttribute("data-changed")).toBe(true);
      fireEvent.click(box("demo", "mini"));
      fireEvent.click(box("demo", "tower"));
      expect(bar()).toBeNull();
    });

    it("sends the list only when it changed, and an emptied one as no list", async () => {
      const calls = mockFetch(
        json(200, { factory: { ...both.p1, machines: ["m1"] } }),
        json(200, { factory: { ...both.p1, machines: ["m1"], paused: true } }),
        json(200, { factory: { ...both.p1, paused: true } }),
      );
      await show({ factory: both, machines: fleetOf }, "demo");
      fireEvent.click(box("demo", "mini"));
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], machines: ["m1"] });
      await waitFor(() => expect(bar()).toBeNull());
      expect(chosen("demo")).toBe("mini");
      act(() => setGiven({ factory: limited(["m1"]) }));

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect("machines" in (posts(calls)[1] as unknown as { body: object }).body).toBe(false);
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, machines: ["m1"], paused: true } } }));
      await waitFor(() => expect(bar()).toBeNull());

      fireEvent.click(box("demo", "mini"));
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(posts(calls)[2]).toMatchObject({ body: { on: true, paused: true, logins: ["bot"], machines: [] } });
    });

    it("keeps a machine that left the fleet in the list until it is unticked, and never reads it as Any machine", async () => {
      await show({ factory: limited(["gone-id"]), machines: fleetOf }, "demo");
      expect(chosen("demo")).toBe("gone-id (no longer in the fleet)");
      expect(labels("demo")).toEqual(["mini", "studio", "tower", "gone-id (no longer in the fleet)"]);
      fireEvent.click(box("demo", "gone-id (no longer in the fleet)"));
      expect(chosen("demo")).toBe("Any machine");
      expect(within(bar()!).getByLabelText("demo allowed machines").textContent).toContain("gone-id (no longer in the fleet) → Any machine");
      expect(labels("demo")).toHaveLength(4);
    });

    it("shows a refusal that names the machines beside them, not the login, and keeps the edit", async () => {
      const refusal = "no machine studio is in the fleet";
      mockFetch(json(422, { error: refusal, field: "machines" }));
      await show({ factory: both, machines: fleetOf, held: { m1: held(LOGINS) } }, "demo");
      fireEvent.click(box("demo", "studio"));
      choose("demo", "GitHub login", "ops");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const message = await within(block("demo")).findByText(refusal);
      expect(group("demo").closest("[data-row]")!.contains(message)).toBe(true);
      expect(settingRow("demo", "GitHub login").contains(message)).toBe(false);
      expect(box("demo", "studio").checked).toBe(true);
    });

    it("says when the list changed elsewhere since it was edited", async () => {
      await show({ factory: both, machines: fleetOf }, "demo");
      fireEvent.click(box("demo", "mini"));
      act(() => setGiven({ factory: limited(["m3"]) }));
      expect(await within(block("demo")).findByText("This changed elsewhere, to tower, since you edited it.")).toBeDefined();
    });
  });

  describe("leaving", () => {
    function WayOut() {
      const path = useRouterState({ select: (s) => s.location.pathname });
      return (
        <>
          <output aria-label="Path">{path}</output>
          <Link to="/settings/$category" params={{ category: "projects" }}>
            In
          </Link>
          <Link to="/settings">Away</Link>
          <Harness initial={{ factory: both }} />
        </>
      );
    }
    async function opened() {
      mockFetch();
      await renderApp(<WayOut />);
      fireEvent.click(screen.getByRole("link", { name: "In" }));
      await waitFor(() => expect(path()).toBe("/settings/projects"));
    }
    const path = () => screen.getByRole("status", { name: "Path" }).textContent;

    it("asks before leaving with an unsaved edit, and Cancel stays with the edit", async () => {
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      await opened();
      await go("demo");
      choose("demo", "GitHub login", "robot");

      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      expect(path()).toBe("/settings/projects");
      expect(loginOf("demo")).toBe("robot");

      confirm.mockReturnValue(true);
      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(path()).toBe("/settings"));
      confirm.mockRestore();
    });

    it("leaves without asking when nothing is unsaved", async () => {
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      await opened();
      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(path()).toBe("/settings"));
      expect(confirm).not.toHaveBeenCalled();
      confirm.mockRestore();
    });
  });

  describe("Add", () => {
    const nameField = () => input("Name");
    const repoField = () => input("Repo URL");
    const addButton = () => screen.getByRole("button", { name: "Add" }) as HTMLButtonElement;
    const fill = (name: string, repo: string) => {
      fireEvent.change(nameField(), { target: { value: name } });
      fireEvent.change(repoField(), { target: { value: repo } });
    };

    it("keeps Add disabled until both a name and a repo URL are typed", async () => {
      mockFetch();
      await show();
      openAdd();
      expect(addButton().disabled).toBe(true);
      fireEvent.change(nameField(), { target: { value: "api" } });
      expect(addButton().disabled).toBe(true);
      fireEvent.change(repoField(), { target: { value: "   " } });
      expect(addButton().disabled).toBe(true);
      fireEvent.change(repoField(), { target: { value: "git@github.com:o/api.git" } });
      expect(addButton().disabled).toBe(false);
      fireEvent.change(nameField(), { target: { value: "   " } });
      expect(addButton().disabled).toBe(true);
    });

    it("picks the new project in a task box first shown after the add, as when the page was loaded on Settings", async () => {
      mockFetch(json(201, { id: "p9" }));
      function Box() {
        return <output aria-label="Picked">{useComposerDraft("board-task")[0].projectId}</output>;
      }
      function Later() {
        const [shown, setShown] = useState(false);
        return shown ? <Box /> : <button onClick={() => setShown(true)}>Show the box</button>;
      }
      await renderApp(
        <>
          <Later />
          <FactoryContext.Provider value={both}>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </FactoryContext.Provider>
        </>,
      );
      openAdd();
      fill("api", "git@github.com:o/api.git");
      fireEvent.click(addButton());
      await waitFor(addClosed);

      fireEvent.click(screen.getByRole("button", { name: "Show the box" }));
      expect(screen.getByRole("status", { name: "Picked" }).textContent).toBe("p9");
    });

    it("posts the name and repo under a new id at once, with no bar, then clears the form and picks the new project in the task box", async () => {
      const calls = mockFetch(json(201, { id: "p9" }));
      function Draft() {
        return <output aria-label="Picked">{useComposerDraft("task")[0].projectId}</output>;
      }
      await renderApp(
        <>
          <Draft />
          <FactoryContext.Provider value={both}>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </FactoryContext.Provider>
        </>,
      );
      openAdd();
      expect(bar()).toBeNull();
      fill(" api ", "git@github.com:o/api.git");
      expect(bar()).toBeNull();
      fireEvent.click(addButton());

      await waitFor(addClosed);
      expect(calls).toEqual([{ url: "/api/projects", method: "POST", body: { name: "api", repo: "git@github.com:o/api.git", id: expect.stringMatching(uuid), check: true } }]);
      expect(screen.getByRole("status", { name: "Picked" }).textContent).toBe("p9");
      openAdd();
      expect(nameField().value).toBe("");
      expect(repoField().value).toBe("");
    });

    it("opens the project it adds once the settings bring it", async () => {
      mockFetch(json(201, { id: "p9" }));
      const { router } = await show();
      openAdd();
      fill("api", "https://github.com/o/api.git");
      fireEvent.click(addButton());
      await waitFor(addClosed);
      expect(router.state.location.hash).toBe("project:p9");
      expect(screen.queryByRole("region", { name: "api" })).toBeNull();
      act(() => setGiven({ projects: [...projects, { id: "p9", name: "api", repo: "https://github.com/o/api.git" }] }));
      expect((await screen.findByRole("region", { name: "api" })).id).toBe("project-p9");
    });

    it("sends an add again under the same id after an answer that came too late, and under a new one once the typing changes", async () => {
      const late = () => json(504, { error: "no answer from studio, the acting coordinator, in time" });
      const calls = mockFetch(late(), late(), json(201, { id: "p9" }), json(201, { id: "p10" }));
      await show();
      openAdd();

      fill("api", "/srv/api.git");
      fireEvent.click(addButton());
      await screen.findByRole("alert");
      fireEvent.click(addButton());
      await waitFor(() => expect(calls).toHaveLength(2));
      await waitFor(() => expect(addButton().disabled).toBe(false));
      fireEvent.change(nameField(), { target: { value: "api2" } });
      fireEvent.click(addButton());
      await waitFor(addClosed);
      openAdd();
      fill("web", "/srv/web.git");
      fireEvent.click(addButton());
      await waitFor(() => expect(calls).toHaveLength(4));

      const ids = calls.map((call) => (call.body as { id: string }).id);
      expect(ids[1]).toBe(ids[0]);
      expect(ids[2]).not.toBe(ids[1]);
      expect(ids[3]).not.toBe(ids[2]);
    });

    it("keeps Add disabled while the request is pending", async () => {
      let answer: (response: Response) => void = () => {};
      vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))));
      await show();
      openAdd();
      fill("api", "/srv/api.git");
      fireEvent.click(addButton());
      await waitFor(() => expect(addButton().disabled).toBe(true));
      answer(json(201, { id: "p9" }));
      await waitFor(addClosed);
    });

    it("shows a 409's error in the form and keeps what was typed", async () => {
      mockFetch(json(409, { error: 'a project named "demo" already exists' }));
      await show();
      openAdd();
      fill("Demo", "/srv/demo2.git");
      fireEvent.click(addButton());

      expect((await screen.findByRole("alert")).textContent).toBe('a project named "demo" already exists');
      expect(nameField().value).toBe("Demo");
      expect(repoField().value).toBe("/srv/demo2.git");
    });

    it("clears a refused add's error when the next add goes through", async () => {
      mockFetch(json(409, { error: 'a project named "demo" already exists' }), json(201, { id: "p9" }));
      await show();
      openAdd();
      fill("demo", "/srv/demo2.git");
      fireEvent.click(addButton());
      await screen.findByRole("alert");
      fireEvent.change(nameField(), { target: { value: "demo2" } });
      fireEvent.click(addButton());
      await waitFor(addClosed);
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("shows a 422's error in the form and keeps what was typed", async () => {
      mockFetch(json(422, { error: "a repo URL holds no spaces, tabs, line breaks or NULs" }));
      await show();
      openAdd();
      fill("api", "/srv/my repo.git");
      fireEvent.click(addButton());
      expect((await screen.findByRole("alert")).textContent).toMatch(/no spaces/);
      expect(repoField().value).toBe("/srv/my repo.git");
    });
  });

  describe("Remove", () => {
    const trigger = (name: string) => within(block(name)).getByRole("button", { name: `More for ${name}` });
    const more = (name: string) => {
      fireEvent.pointerDown(trigger(name));
      fireEvent.click(trigger(name));
    };
    const menuOf = (name: string) => screen.queryByRole("dialog", { name: `More for ${name}` });
    const inMenu = (name: string) => within(menuOf(name)!);
    const removeAndConfirm = (name: string) => {
      more(name);
      fireEvent.click(inMenu(name).getByRole("button", { name: `Remove ${name}` }));
      fireEvent.click(inMenu(name).getByRole("button", { name: "Remove from every machine" }));
    };
    const shut = () => fireEvent.keyDown(document.body, { key: "Escape" });

    it("asks once more before it removes, and sends nothing when cancelled", async () => {
      const calls = mockFetch();
      await show(undefined, "foundry");
      more("foundry");
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Remove foundry" }));
      expect(inMenu("foundry").getByRole("button", { name: "Remove from every machine" })).toBeDefined();
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Cancel" }));

      expect(inMenu("foundry").getByRole("button", { name: "Remove foundry" })).toBeDefined();
      expect(calls).toEqual([]);
    });

    it("keeps a pending confirm to its own project, and drops it when another project's menu opens", async () => {
      const calls = mockFetch();
      await show(undefined, "foundry");
      more("foundry");
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Remove foundry" }));
      shut();
      await go("demo");
      more("demo");
      expect(menuOf("foundry")).toBeNull();
      expect(inMenu("demo").getByRole("button", { name: "Remove demo" })).toBeDefined();
      expect(inMenu("demo").queryByRole("button", { name: "Remove from every machine" })).toBeNull();
      shut();
      await go("foundry");
      more("foundry");
      expect(menuOf("demo")).toBeNull();
      expect(inMenu("foundry").getByRole("button", { name: "Remove foundry" })).toBeDefined();
      expect(inMenu("foundry").queryByRole("button", { name: "Remove from every machine" })).toBeNull();
      expect(calls).toEqual([]);
    });

    it("closes a menu clicked again, and reopens it without the confirm left pending", async () => {
      const calls = mockFetch();
      await show(undefined, "foundry");
      more("foundry");
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Remove foundry" }));
      more("foundry");
      expect(trigger("foundry").getAttribute("aria-expanded")).toBe("false");
      expect(menuOf("foundry")).toBeNull();
      more("foundry");
      expect(inMenu("foundry").getByRole("button", { name: "Remove foundry" })).toBeDefined();
      expect(inMenu("foundry").queryByRole("button", { name: "Remove from every machine" })).toBeNull();
      expect(calls).toEqual([]);
    });

    it("moves focus into an opened menu, and closes it on Escape or a press elsewhere", async () => {
      mockFetch();
      await show(undefined, "foundry");
      more("foundry");
      expect(document.activeElement).toBe(inMenu("foundry").getByRole("button", { name: "Rename foundry" }));
      fireEvent.keyDown(document.activeElement!, { key: "Escape" });
      expect(menuOf("foundry")).toBeNull();
      await waitFor(() => expect(document.activeElement).toBe(trigger("foundry")));
      more("foundry");
      await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
      fireEvent.pointerDown(document.body);
      fireEvent.click(document.body);
      expect(menuOf("foundry")).toBeNull();
    });

    it("posts a remove for that project once confirmed, at once and outside the bar", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show(undefined, "demo");
      flip("demo");
      await go("foundry");
      removeAndConfirm("foundry");
      await waitFor(() => expect(calls).toEqual([{ url: "/api/projects/p2/remove", method: "POST", body: undefined }]));
      expect(bar()?.textContent).toContain("1 change");
    });

    it("shows a 409 beside that project", async () => {
      mockFetch(json(409, { error: 'foundry still has live workspaces: "fix login" on studio; archive them first' }));
      await show(undefined, "foundry");
      removeAndConfirm("foundry");
      expect((await within(block("foundry")).findByRole("alert")).textContent).toMatch(/fix login/);
      shut();
      await go("demo");
      expect(within(block("demo")).queryByRole("alert")).toBeNull();
    });
  });

  describe("Rename", () => {
    const trigger = (name: string) => within(block(name)).getByRole("button", { name: `More for ${name}` });
    const more = (name: string) => {
      fireEvent.pointerDown(trigger(name));
      fireEvent.click(trigger(name));
    };
    const menuOf = (name: string) => screen.queryByRole("dialog", { name: `More for ${name}` });
    const inMenu = (name: string) => within(menuOf(name)!);
    const startRename = (name: string) => {
      more(name);
      fireEvent.click(inMenu(name).getByRole("button", { name: `Rename ${name}` }));
      return inMenu(name).getByRole("textbox", { name: `Name for ${name}` }) as HTMLInputElement;
    };

    it("puts Rename above Remove in the menu", async () => {
      mockFetch();
      await show(undefined, "foundry");
      more("foundry");
      const rename = inMenu("foundry").getByRole("button", { name: "Rename foundry" });
      const remove = inMenu("foundry").getByRole("button", { name: "Remove foundry" });
      expect(rename.compareDocumentPosition(remove) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });

    it("shows the current name to edit, and posts the new name at once and outside the bar, closing the form", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show(undefined, "demo");
      flip("demo");
      await go("foundry");
      const box = startRename("foundry");
      expect(box.value).toBe("foundry");
      expect(box.className.split(" ")).toContain("font-sans");
      fireEvent.change(box, { target: { value: "forge" } });
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Save" }));
      await waitFor(() => expect(calls).toEqual([{ url: "/api/projects/p2/rename", method: "POST", body: { name: "forge" } }]));
      await waitFor(() => expect(screen.queryByRole("textbox", { name: "Name for foundry" })).toBeNull());
      expect(bar()?.textContent).toContain("1 change");
    });

    it("shows a 409 beside that project and keeps the form", async () => {
      mockFetch(json(409, { error: 'a project named "demo" already exists' }));
      await show(undefined, "foundry");
      const box = startRename("foundry");
      fireEvent.change(box, { target: { value: "Demo" } });
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Save" }));
      expect((await within(block("foundry")).findByRole("alert")).textContent).toBe('a project named "demo" already exists');
      expect(inMenu("foundry").getByRole("textbox", { name: "Name for foundry" })).toBeDefined();
    });

    it("sends nothing when cancelled, and shows the menu's buttons again", async () => {
      const calls = mockFetch();
      await show(undefined, "foundry");
      const box = startRename("foundry");
      fireEvent.change(box, { target: { value: "forge" } });
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Cancel" }));
      expect(inMenu("foundry").queryByRole("textbox", { name: "Name for foundry" })).toBeNull();
      expect(inMenu("foundry").getByRole("button", { name: "Rename foundry" })).toBeDefined();
      expect(calls).toEqual([]);
    });

    it("drops an open form when the menu is opened again", async () => {
      const calls = mockFetch();
      await show(undefined, "foundry");
      startRename("foundry");
      more("foundry");
      more("foundry");
      expect(inMenu("foundry").queryByRole("textbox", { name: "Name for foundry" })).toBeNull();
      expect(inMenu("foundry").getByRole("button", { name: "Rename foundry" })).toBeDefined();
      expect(calls).toEqual([]);
    });
  });

  describe("the coverage line", () => {
    const machines = [machine("m1", "personal-mac"), machine("m2", "studio-mini"), machine("m3", "build-box")];
    const line = (name: string) => within(settingRow(name, "GitHub login")).queryByTestId("coverage");

    it("names the machines that hold the saved login, those that do not and those not known, each a link to its page", async () => {
      await show(
        {
          factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } },
          machines: [...machines, machine("m4", "attic")],
          held: { m1: held(["os-factory"]), m2: held(["os-factory", "x"]), m3: held(["other"]) },
        },
        "demo",
      );
      expect(line("demo")!.textContent).toBe("os-factory · held on personal-mac, studio-mini · not on build-box · unknown on attic");
      expect(within(line("demo")!).getByRole("link", { name: "personal-mac" }).getAttribute("href")).toBe("/settings/machines/m1");
      expect(within(line("demo")!).getByRole("link", { name: "build-box" }).getAttribute("href")).toBe("/settings/machines/m3");
      expect(within(line("demo")!).getByRole("link", { name: "attic" }).getAttribute("href")).toBe("/settings/machines/m4");
      expect(line("demo")!.className).not.toContain("text-(--set-warn)");
    });

    it("leaves out a part with no machines", async () => {
      await show({ factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } }, machines, held: { m1: held(["os-factory"]), m2: held(["os-factory"]), m3: held([]) } }, "demo");
      expect(line("demo")!.textContent).toBe("os-factory · held on personal-mac, studio-mini · not on build-box");
    });

    it("is amber and says no online machine reports it when only an offline one holds it", async () => {
      await show(
        {
          factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } },
          machines: [machine("m1", "personal-mac", "offline"), machine("m3", "build-box")],
          held: { m1: held(["os-factory"]), m3: held([]) },
        },
        "demo",
      );
      expect(line("demo")!.textContent).toBe("No online machine reports holding this login.");
      expect(line("demo")!.className).toContain("text-(--set-warn)");
    });

    it("shows a machine whose record names no default and no gateway as unknown, not as not holding it", async () => {
      await show(
        {
          factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } },
          machines,
          held: { m1: held(["os-factory"]), m2: { logins: [], skill: false, default: null, gateway: null, vims: null }, m3: held([]) },
        },
        "demo",
      );
      expect(line("demo")!.textContent).toBe("os-factory · held on personal-mac · not on build-box · unknown on studio-mini");
    });

    it("has no line for a project with no login, or whose factory is off", async () => {
      await show({ factory: { p1: { on: true, logins: [], login: "", paused: false, priority: "normal" }, p2: { ...off, logins: ["ops"], login: "ops" } }, machines, held: { m1: held(["ops"]) } }, "demo");
      expect(line("demo")).toBeNull();
      await go("foundry");
      expect(line("foundry")).toBeNull();
    });

    it("follows the saved login, not the one being chosen, until a changed login is saved", async () => {
      await show({ factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } }, machines, held: { m1: held(["os-factory"]), m2: held(["typed"]) } }, "demo");
      choose("demo", "GitHub login", "typed");
      expect(line("demo")!.textContent).toMatch(/^os-factory · held on personal-mac/);
      act(() => setGiven({ factory: { p1: { on: true, logins: ["typed"], login: "typed", paused: false, priority: "normal" } } }));
      expect(line("demo")!.textContent).toMatch(/^typed · held on studio-mini/);
    });
  });
});

describe("SettingsProjects: the list and the defaults", () => {
  const allFollow = { p1: { ...both.p1, follows: following }, p2: { ...both.p2, logins: ["bot"], login: "bot", follows: following } };
  const rings = (name: string) => screen.getByRole("button", { name: `Edit ${name}` }).querySelectorAll(".rounded-full.border-2").length;

  it("sums up the projects, marks each setting a ring when it follows the default and a chip when it overrides it, and explains both", async () => {
    await show({ fleetFactory: seeded(), factory: { ...allFollow, p2: { ...allFollow.p2, priority: "high", follows: { ...following, priority: false } } } });
    expect(screen.getByRole("heading", { name: "2 projects" })).toBeDefined();
    expect(screen.getByText("1 uses every default · 1 has overrides")).toBeDefined();
    expect(screen.getByText("Select a project to edit its settings.")).toBeDefined();
    expect(rings("demo")).toBe(4);
    expect(rings("foundry")).toBe(3);
    const foundry = screen.getByRole("button", { name: "Edit foundry" });
    expect(within(foundry).getByText("High")).toBeDefined();
    expect(within(screen.getByRole("button", { name: "Edit demo" })).queryByText("High")).toBeNull();
    expect(screen.getByText("Uses default")).toBeDefined();
    expect(screen.getByText("Project override")).toBeDefined();
    expect(screen.getByText("Priority: a free slot goes to the project furthest below its share. High takes about twice Normal's share, Low about half.")).toBeDefined();
  });

  it("describes each project's button by its status and by what it overrides and follows", async () => {
    await show({ fleetFactory: seeded(), factory: { p1: { ...both.p1, on: false }, p2: { ...allFollow.p2, priority: "high", follows: { ...following, priority: false } } } });
    const describes = (name: string) =>
      screen
        .getByRole("button", { name: `Edit ${name}` })
        .getAttribute("aria-describedby")!
        .split(" ")
        .map((id) => document.getElementById(id)!.textContent);
    expect(describes("demo")[0]).toBe("factory off");
    expect(describes("foundry")[1]).toBe("GitHub login: uses default, Factory: uses default, Priority: High, Model: uses default, Effort: uses default");
  });

  describe("an override that has no column", () => {
    const edit = (name: string) => screen.getByRole("button", { name: `Edit ${name}` });
    const settingsOf = (name: string) => document.getElementById(edit(name).getAttribute("aria-describedby")!.split(" ")[1])!.textContent;

    it("is counted and named beside the project when it is Council review", async () => {
      await show({ fleetFactory: seeded(), factory: { ...allFollow, p2: { ...allFollow.p2, council_gate: "advises" } } });
      expect(screen.getByText("1 uses every default · 1 has overrides")).toBeDefined();
      expect(within(edit("foundry")).getByTitle("Council review: Advises").className).toContain("text-(--set-accent-text)");
      expect(settingsOf("foundry")).toBe("GitHub login: uses default, Factory: uses default, Priority: uses default, Model: uses default, Effort: uses default, Council review: Advises");
      expect(rings("foundry")).toBe(4);
      expect(within(edit("demo")).queryByTitle(/^Council review/)).toBeNull();
      expect(settingsOf("demo")).not.toContain("Council review");
    });

    it("is named beside the project when it is the GitHub login, with Council review after it", async () => {
      await show({ fleetFactory: seeded(), factory: { p1: { ...allFollow.p1, follows: { ...following, login: false } }, p2: { ...allFollow.p2, follows: { ...following, login: false }, council_gate: "off" } } });
      expect(within(edit("demo")).getByTitle("GitHub login: bot")).toBeDefined();
      expect(within(edit("foundry")).getByTitle("GitHub login: bot, Council review: Off")).toBeDefined();
    });

    it("is not named before the fleet has its defaults, when a login is no override", async () => {
      await show({ factory: both });
      expect(within(edit("demo")).queryByTitle(/^GitHub login/)).toBeNull();
    });
  });

  it("holds the defaults of Factory, Priority, Model and Effort for all projects, and the Default GitHub login", async () => {
    await show({ factory: allFollow, fleetFactory: seeded() });
    expect(screen.getByLabelText<HTMLSelectElement>("Factory for all projects").value).toBe("true");
    expect(Array.from(screen.getByLabelText<HTMLSelectElement>("Factory for all projects").options).map((o) => o.text)).toEqual(["Enabled", "Disabled"]);
    expect(screen.getByLabelText<HTMLSelectElement>("Priority for all projects").value).toBe("normal");
    expect(screen.getByRole("button", { name: "Model for all projects" }).textContent).toBe("opus");
    expect(screen.getByLabelText<HTMLSelectElement>("Effort for all projects").value).toBe("high");
    expect(screen.getByLabelText<HTMLSelectElement>("Default GitHub login").value).toBe("bot");
    expect(bar()).toBeNull();
  });

  describe("before the fleet has its defaults", () => {
    const reason = /^The defaults for GitHub login, Factory and Priority are not set yet\./;

    it("shows the three as not set with the reason, takes no change to them, and keeps Model and Effort open", async () => {
      const calls = mockFetch();
      await show({ factory: both });
      for (const label of ["Default GitHub login", "Factory for all projects", "Priority for all projects"]) {
        const pick = screen.getByLabelText<HTMLSelectElement>(label);
        expect(pick.disabled, label).toBe(true);
        expect(Array.from(pick.options).map((o) => o.text), label).toEqual(["Not set yet"]);
        fireEvent.change(pick, { target: { value: "" } });
      }
      expect(screen.getAllByText(reason)).toHaveLength(1);
      expect(screen.getByRole<HTMLButtonElement>("button", { name: "Model for all projects" }).disabled).toBe(false);
      expect(screen.getByLabelText<HTMLSelectElement>("Effort for all projects").disabled).toBe(false);
      expect(bar()).toBeNull();
      expect(posts(calls)).toEqual([]);
    });

    it("counts only Model and Effort as inherited or overridden, and shows a project's own three as plain values", async () => {
      await show({ factory: { p1: both.p1, p2: { ...both.p2, priority: "high", model: "sonnet" } } });
      expect(screen.getByText("1 uses every default · 1 has overrides")).toBeDefined();
      expect(rings("demo")).toBe(2);
      const chip = (text: string) => within(screen.getByRole("button", { name: "Edit foundry" })).getByText(text).parentElement!;
      expect(chip("High").querySelector("svg")).toBeNull();
      expect(chip("sonnet").querySelector("svg")).not.toBeNull();
      await go("foundry");
      expect(within(block("foundry")).getByText("1 override · 1 inherited setting")).toBeDefined();
      expect(within(settingRow("foundry", "Priority")).getByText("Not set yet")).toBeDefined();
      expect(within(settingRow("foundry", "Priority")).getByRole<HTMLButtonElement>("button", { name: "Use default for Priority" }).disabled).toBe(true);
      expect(within(block("foundry")).getAllByText(reason)).toHaveLength(1);
      press("foundry", "Priority", "Use default");
      expect(bar()).toBeNull();
    });

    it("saves a project's own three as they are set, naming no follow, and resets only Model and Effort", async () => {
      const calls = mockFetch(json(200, { factory: { ...both.p1, priority: "low" } }));
      await show({ factory: { ...both, p1: { ...both.p1, model: "sonnet" } } }, "demo");
      choose("demo", "Priority", "low");
      fireEvent.click(within(block("demo")).getByRole("button", { name: "Reset all to defaults" }));
      expect(within(bar()!).getAllByRole("listitem").map((li) => li.textContent)).toEqual([" · demo model sonnet → all projects' default", " · demo priority Normal → Low"]);
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], priority: "low", model: "" });
    });
  });

  it.each([
    ["Priority", "high", { priority: "high", follows: { login: true, on: true, priority: false } }],
    ["GitHub login", "ops", { logins: ["ops"], follows: { login: false, on: true, priority: true } }],
    ["Factory", "false", { paused: true, follows: { login: true, on: false, priority: true } }],
  ])("keeps a project's %s picked before the defaults were set as its own when they are set before the save", async (setting, value, wanted) => {
    const calls = mockFetch(json(200, { factory: both.p1 }));
    await show({ factory: both }, "demo");
    choose("demo", setting, value);
    act(() => setGiven({ fleetFactory: seeded(), factory: { ...both, p1: { ...both.p1, follows: following } } }));
    expect(shown("demo", setting)).toBe(value);
    expect(within(settingRow("demo", setting)).queryByText("Inherited")).toBeNull();
    fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toMatchObject(wanted);
  });

  it("reads the defaults the fleet holds once it has them, and follows them in each project", async () => {
    await show({ fleetFactory: seeded({ login: "ops", on: false, priority: "low" }), factory: { p1: { ...both.p1, follows: { login: false, on: false, priority: false } }, p2: { ...off, logins: ["ops"], login: "ops", priority: "low", follows: following } } });
    expect(screen.getByLabelText<HTMLSelectElement>("Default GitHub login").value).toBe("ops");
    expect(screen.getByLabelText<HTMLSelectElement>("Factory for all projects").value).toBe("false");
    expect(screen.getByLabelText<HTMLSelectElement>("Priority for all projects").value).toBe("low");
    expect(screen.getByText("1 uses every default · 1 has overrides")).toBeDefined();
    await go("demo");
    expect(within(block("demo")).getByText("3 overrides · 2 inherited settings")).toBeDefined();
    expect(shown("demo", "Priority")).toBe("normal");
    await go("foundry");
    expect(within(block("foundry")).getByText("0 overrides · 5 inherited settings")).toBeDefined();
  });

  it("counts the projects that will follow a changed default: not one overridden in the bar, and one put back on it", async () => {
    await show({ fleetFactory: seeded(), factory: { p1: allFollow.p1, p2: { ...allFollow.p2, priority: "high", follows: { ...following, priority: false } } } });
    const lines = () => within(bar()!).getAllByRole("listitem").map((li) => li.textContent);
    fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
    expect(lines()).toEqual([" · All projects priority (1 project follows) Normal → Low"]);
    await go("foundry");
    press("foundry", "Priority", "Use default");
    expect(lines()[0]).toBe(" · All projects priority (2 projects follow) Normal → Low");
    await go("demo");
    press("demo", "Priority", "Override");
    expect(lines()[0]).toBe(" · All projects priority (1 project follows) Normal → Low");
  });

  it("saves a default with every other fleet setting as it is held", async () => {
    const fleet: FactorySettings = { ...seeded(), paused: true, pool: "defer_bulk", model: "sonnet", effort: "max", max_runs: 7, max_gates: 5, poll_seconds: 45, feedback_seconds: 900, codex: { model: "gpt-5.6-sol", effort: "medium" } };
    const defaults = { login: "bot", on: true, priority: "low" as const };
    const daemon = fakeDaemon({ "POST /api/factory/settings": () => json(200, { settings: { ...fleet, project_defaults: defaults } }) });
    await show({ factory: both, fleetFactory: fleet });
    fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
    fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(posts(daemon.reads).at(-1)!.body).toEqual({ paused: true, pool: "defer_bulk", model: "sonnet", effort: "max", max_runs: 7, max_gates: 5, poll_seconds: 45, feedback_seconds: 900, codex: { model: "gpt-5.6-sol", effort: "medium" }, project_defaults: defaults });
  });

  it("lets go of the answer to its own save once newer settings arrive", async () => {
    const answered = { ...seeded({ priority: "low" }), max_runs: 3 };
    const daemon = fakeDaemon({ "POST /api/factory/settings": () => json(200, { settings: answered }) });
    await show({ factory: both, fleetFactory: { ...seeded(), max_runs: 3 }, seq: 1 });
    const priority = () => screen.getByLabelText<HTMLSelectElement>("Priority for all projects");
    const save = async () => {
      fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
    };
    fireEvent.change(priority(), { target: { value: "low" } });
    await save();
    expect(priority().value).toBe("low");
    act(() => setGiven({ seq: 2, fleetFactory: { ...seeded({ priority: "high" }), paused: true, max_runs: 9 } }));
    expect(priority().value).toBe("high");
    fireEvent.change(priority(), { target: { value: "low" } });
    await save();
    expect(posts(daemon.reads).at(-1)!.body).toMatchObject({ paused: true, max_runs: 9, project_defaults: { priority: "low" } });
  });

  describe("a default saved together with an edit of a project", () => {
    const FLEET = "/api/factory/settings";
    const DEMO = "/api/projects/p1/factory";
    async function drafting(edit: () => unknown, given: Partial<Given> = {}, routes: Routes = {}, login?: string) {
      const daemon = fakeDaemon({
        [`POST ${FLEET}`]: () => json(200, { settings: seeded({ priority: "low" }) }),
        [`POST ${DEMO}`]: () => json(200, { factory: { ...both.p1, follows: { ...following, priority: false } } }),
        ...routes,
      });
      await show({ factory: allFollow, fleetFactory: seeded(), ...given });
      fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
      if (login) fireEvent.change(screen.getByLabelText("Default GitHub login"), { target: { value: login } });
      await go("demo");
      await edit();
      const save = () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
      save();
      return { daemon, save, sent: () => posts(daemon.reads).filter((c) => c.url === FLEET || c.url === DEMO) };
    }

    describe("and with Overflow to Vims of that project", () => {
      const FOUNDRY = "/api/projects/p2/factory";
      const HOST = "/api/projects/p2/host";
      const refused = () => json(409, { error: "The coordinator refused the host." });
      async function overridingLogin(on: boolean) {
        const own: ProjectFactory = { ...allFollow.p2, logins: ["bot"], login: "bot", follows: { ...following, login: false } };
        const daemon = fakeDaemon({
          [`POST ${HOST}`]: refused,
          [`POST ${FOUNDRY}`]: () => json(200, { factory: own }),
          [`POST ${FLEET}`]: () => json(200, { settings: seeded({ login: "ops" }) }),
        });
        await show({ factory: allFollow, fleetFactory: seeded(), projectHost: { p2: { kind: "vims", on, paused: false, login: "bot", template: "tpl", gate_template: "gate-tpl" } } });
        fireEvent.change(screen.getByLabelText("Default GitHub login"), { target: { value: "ops" } });
        await go("foundry");
        press("foundry", "GitHub login", "Override");
        fireEvent.click(screen.getByRole("switch", { name: "Overflow to Vims for foundry" }));
        expect(within(bar()!).getAllByRole("listitem")).toHaveLength(3);
        fireEvent.click(within(bar()!).getByRole("button", { name: "Save 3 changes" }));
        await waitFor(() => expect(bar()!.textContent).toContain("The coordinator refused the host."));
        return posts(daemon.reads).map((c) => c.url);
      }

      it("sends neither the override nor the default while turning Vims off is refused", async () => {
        expect(await overridingLogin(true)).toEqual([HOST]);
        expect(within(bar()!).getAllByRole("listitem")).toHaveLength(3);
        expect(bar()!.textContent).toContain("The defaults were not saved, as foundry would have followed them: its override was not saved.");
      });

      it("saves the override and the default when only turning Vims on is refused", async () => {
        expect(await overridingLogin(false)).toEqual([FOUNDRY, HOST, FLEET]);
        const left = within(bar()!).getAllByRole("listitem");
        expect(left).toHaveLength(1);
        expect(left[0].textContent).toContain("foundry overflow to vims off → on");
      });
    });

    it("names only what the project already follows, true, when an unrelated setting of it is saved", async () => {
      const { sent } = await drafting(() => type("Director login for demo", "director-bot"), { factory: { ...allFollow, p1: { ...both.p1, follows: { login: true, on: false, priority: true } } } });
      await waitFor(() => expect(sent()).toHaveLength(2));
      expect(sent().map((c) => c.url)).toEqual([FLEET, DEMO]);
      expect(sent()[1].body).toEqual({ on: true, paused: false, logins: ["bot"], director: "director-bot", follows: { login: true, priority: true } });
    });

    it("keeps following when Override is pressed and then taken back by Use default or Reset all", async () => {
      for (const back of [() => press("demo", "Priority", "Use default"), () => fireEvent.click(within(block("demo")).getByRole("button", { name: "Reset all to defaults" }))]) {
        const { sent } = await drafting(() => {
          press("demo", "Priority", "Override");
          choose("demo", "Priority", "high");
          back();
          expect(within(settingRow("demo", "Priority")).getByText("Inherited")).toBeDefined();
          expect(within(bar()!).getAllByRole("listitem")).toHaveLength(1);
        });
        await waitFor(() => expect(sent()).toHaveLength(1));
        expect(sent()[0].url).toBe(FLEET);
        cleanup();
      }
    });

    it.each([
      ["Override", () => press("demo", "Priority", "Override")],
      ["Use default", () => press("demo", "Factory", "Use default")],
      ["Reset all", () => fireEvent.click(within(block("demo")).getByRole("button", { name: "Reset all to defaults" }))],
    ])("takes the refusal of the last save away when %s is pressed", async (_, next) => {
      const refusal = "the factory of demo cannot be turned on";
      mockFetch(json(422, { error: refusal, field: "on" }));
      await show({ factory: allFollow, fleetFactory: seeded() }, "demo");
      press("demo", "Factory", "Override");
      fireEvent.click(screen.getByRole("button", { name: /^Save/ }));
      await within(settingRow("demo", "Factory")).findByText(refusal);
      next();
      expect(within(block("demo")).queryByText(refusal)).toBeNull();
    });

    it("sends an override before the defaults, so the project never takes the new one", async () => {
      const { sent } = await drafting(() => press("demo", "Priority", "Override"));
      await waitFor(() => expect(sent()).toHaveLength(2));
      expect(sent().map((c) => c.url)).toEqual([DEMO, FLEET]);
      expect(sent()[0].body).toMatchObject({ priority: "normal", follows: { login: true, on: true, priority: false } });
      await waitFor(() => expect(bar()).toBeNull());
    });

    it("sends an override that equals the new default after the defaults, so the project does not start to follow it", async () => {
      const { sent } = await drafting(() => {
        press("demo", "Priority", "Override");
        choose("demo", "Priority", "low");
      });
      await waitFor(() => expect(sent()).toHaveLength(2));
      expect(sent().map((c) => c.url)).toEqual([FLEET, DEMO]);
      expect(sent()[1].body).toMatchObject({ priority: "low", follows: { priority: false } });
    });

    it("sends a project with an override of each kind before and after the defaults", async () => {
      const { sent } = await drafting(
        () => {
          press("demo", "Priority", "Override");
          choose("demo", "Priority", "low");
          press("demo", "GitHub login", "Override");
        },
        {},
        { [`POST ${FLEET}`]: () => json(200, { settings: seeded({ priority: "low", login: "ops" }) }) },
        "ops",
      );
      await waitFor(() => expect(sent()).toHaveLength(3));
      expect(sent().map((c) => c.url)).toEqual([DEMO, FLEET, DEMO]);
      for (const at of [0, 2]) expect(sent()[at].body).toMatchObject({ logins: ["bot"], priority: "low", follows: { login: false, on: true, priority: false } });
    });

    it("keeps an override that equals the new default in the bar when its second save is refused, and saves it on the next try", async () => {
      const answers = [json(200, { factory: { ...both.p1, priority: "low", follows: { login: false, on: true, priority: false } } }), json(503, { error: "no answer in time" })];
      const { daemon, save, sent } = await drafting(
        () => {
          press("demo", "Priority", "Override");
          choose("demo", "Priority", "low");
          press("demo", "GitHub login", "Override");
        },
        {},
        { [`POST ${FLEET}`]: () => json(200, { settings: seeded({ priority: "low", login: "ops" }) }), [`POST ${DEMO}`]: () => answers.shift()! },
        "ops",
      );
      await waitFor(() => expect(within(settingRow("demo", "Priority")).getByText("no answer in time")).toBeDefined());
      expect(within(bar()!).getAllByRole("listitem")).toHaveLength(1);
      expect(bar()!.textContent).toContain("demo priority follows All projects → its own");
      expect(within(settingRow("demo", "GitHub login")).queryByText("Inherited")).toBeNull();
      daemon.answer(`POST ${DEMO}`, () => json(200, { factory: { ...both.p1, priority: "low", follows: { login: false, on: true, priority: false } } }));
      save();
      await waitFor(() => expect(bar()).toBeNull());
      expect(sent().map((c) => c.url)).toEqual([DEMO, FLEET, DEMO, DEMO]);
      expect(sent()[3].body).toMatchObject({ follows: { on: true, priority: false } });
    });

    it("sends a project with an override of each kind once when it is refused", async () => {
      const { sent } = await drafting(
        () => {
          press("demo", "Priority", "Override");
          choose("demo", "Priority", "low");
          press("demo", "GitHub login", "Override");
        },
        {},
        { [`POST ${DEMO}`]: () => json(503, { error: "no answer in time" }) },
        "ops",
      );
      await waitFor(() => expect(within(bar()!).getByText(/The defaults were not saved/)).toBeDefined());
      expect(sent().map((c) => c.url)).toEqual([DEMO]);
    });

    it("sends a project put back on a default the new one, though Use default was pressed first", async () => {
      const own: Record<string, ProjectFactory> = { p1: { ...both.p1, logins: ["mine"], follows: { login: false, on: true, priority: true } } };
      const { sent } = await drafting(
        async () => {
          press("demo", "GitHub login", "Use default");
          expect(bar()!.textContent).toContain("demo GitHub login mine → bot");
          await toList();
          fireEvent.change(screen.getByLabelText("Default GitHub login"), { target: { value: "ops" } });
          expect(bar()!.textContent).toContain("demo GitHub login mine → ops");
        },
        { factory: { ...allFollow, ...own } },
        { [`POST ${FLEET}`]: () => json(200, { settings: seeded({ priority: "low", login: "ops" }) }) },
      );
      await waitFor(() => expect(sent()).toHaveLength(2));
      expect(sent().map((c) => c.url)).toEqual([FLEET, DEMO]);
      expect(sent()[1].body).toMatchObject({ logins: ["ops"], follows: { login: true, on: true, priority: true } });
    });

    it("takes a new default only after it landed when the same save overrides another", async () => {
      const own: Record<string, ProjectFactory> = { p1: { ...both.p1, logins: ["mine"], follows: { login: false, on: true, priority: true } } };
      const { sent } = await drafting(
        () => {
          press("demo", "GitHub login", "Use default");
          press("demo", "Priority", "Override");
        },
        { factory: { ...allFollow, ...own } },
        { [`POST ${FLEET}`]: () => json(200, { settings: seeded({ priority: "low", login: "ops" }) }) },
        "ops",
      );
      await waitFor(() => expect(sent()).toHaveLength(3));
      expect(sent().map((c) => c.url)).toEqual([DEMO, FLEET, DEMO]);
      expect(sent()[0].body).toMatchObject({ logins: ["mine"], priority: "normal", follows: { on: true, priority: false } });
      expect(sent()[0].body).not.toHaveProperty("follows.login");
      expect(sent()[2].body).toMatchObject({ logins: ["ops"], priority: "normal", follows: { login: true, on: true, priority: false } });
    });

    it("does not put a project on the old default when the new one is not saved, and saves both on the next try", async () => {
      const own: Record<string, ProjectFactory> = { p1: { ...both.p1, logins: ["mine"], follows: { login: false, on: true, priority: true } } };
      for (const also of [undefined, "director-bot"]) {
        const { daemon, save, sent } = await drafting(
          () => {
            press("demo", "GitHub login", "Use default");
            if (also) type("Director login for demo", also);
          },
          { factory: { ...allFollow, ...own } },
          { [`POST ${FLEET}`]: () => json(409, { error: "foundry cannot take it", field: "project_defaults" }), [`POST ${DEMO}`]: () => json(200, { factory: { ...own.p1, ...(also ? { director: also } : {}) } }) },
          "ops",
        );
        await waitFor(() => expect(screen.getAllByText(/foundry cannot take it/).length).toBeGreaterThan(0));
        expect(sent().map((c) => c.url)).toEqual(also ? [FLEET, DEMO] : [FLEET]);
        if (also) {
          expect(sent()[1].body).toMatchObject({ logins: ["mine"], director: also, follows: { on: true, priority: true } });
          expect(sent()[1].body).not.toHaveProperty("follows.login");
          expect(bar()!.textContent).not.toContain("demo director");
        }
        expect(bar()!.textContent).toContain("demo GitHub login mine → ops");
        expect(within(settingRow("demo", "GitHub login")).getByText("Inherited")).toBeDefined();
        daemon.answer(`POST ${FLEET}`, () => json(200, { settings: seeded({ priority: "low", login: "ops" }) }));
        daemon.answer(`POST ${DEMO}`, () => json(200, { factory: { ...own.p1, logins: ["ops"], follows: following } }));
        save();
        await waitFor(() => expect(bar()).toBeNull());
        expect(sent().slice(-2).map((c) => c.url)).toEqual([FLEET, DEMO]);
        expect(sent().at(-1)!.body).toMatchObject({ logins: ["ops"], follows: { login: true } });
        cleanup();
      }
    });

    it("keeps Use default in the bar when another project's override holds the defaults back", async () => {
      const own: Record<string, ProjectFactory> = { p1: { ...both.p1, logins: ["mine"], follows: { login: false, on: true, priority: true } } };
      const { sent } = await drafting(
        async () => {
          press("demo", "GitHub login", "Use default");
          press("demo", "Priority", "Override");
          await toList();
          await go("foundry");
          press("foundry", "Priority", "Override");
        },
        { factory: { ...allFollow, ...own } },
        { [`POST ${DEMO}`]: () => json(200, { factory: { ...own.p1, follows: { login: false, on: true, priority: false } } }), "POST /api/projects/p2/factory": () => json(503, { error: "no answer in time" }) },
        "ops",
      );
      await waitFor(() => expect(within(bar()!).getByText(/The defaults were not saved, as foundry/)).toBeDefined());
      expect(sent().map((c) => c.url)).toEqual([DEMO]);
      expect(sent()[0].body).toMatchObject({ logins: ["mine"] });
      expect(bar()!.textContent).toContain("demo GitHub login mine → ops");
      expect(bar()!.textContent).not.toContain("demo priority");
    });

    it("keeps Use default in the bar when the save that takes the new default is refused", async () => {
      const own: Record<string, ProjectFactory> = { p1: { ...both.p1, logins: ["mine"], follows: { login: false, on: true, priority: true } } };
      const answers = [json(200, { factory: { ...own.p1, follows: { login: false, on: true, priority: false } } }), json(503, { error: "no answer in time" })];
      const { sent } = await drafting(
        () => {
          press("demo", "GitHub login", "Use default");
          press("demo", "Priority", "Override");
        },
        { factory: { ...allFollow, ...own } },
        { [`POST ${FLEET}`]: () => json(200, { settings: seeded({ priority: "low", login: "ops" }) }), [`POST ${DEMO}`]: () => answers.shift()! },
        "ops",
      );
      await waitFor(() => expect(within(block("demo")).getByText("no answer in time")).toBeDefined());
      expect(sent()).toHaveLength(3);
      expect(bar()!.textContent).toContain("demo GitHub login mine → ops");
      expect(within(settingRow("demo", "GitHub login")).getByText("Inherited")).toBeDefined();
    });

    it("does not send the defaults when an override of them was not saved, says why, and saves both on the next try", async () => {
      const { daemon, save, sent } = await drafting(() => press("demo", "Priority", "Override"), {}, { [`POST ${DEMO}`]: () => json(503, { error: "no answer in time" }) });
      await waitFor(() => expect(within(bar()!).getAllByText(/no answer in time/).length).toBeGreaterThan(0));
      expect(sent().map((c) => c.url)).toEqual([DEMO]);
      expect(within(bar()!).getByText(/The defaults were not saved, as demo would have followed them: its override was not saved\./)).toBeDefined();
      expect(control("demo", "Priority")!.value).toBe("normal");
      daemon.answer(`POST ${DEMO}`, () => json(200, { factory: { ...both.p1, follows: { ...following, priority: false } } }));
      save();
      await waitFor(() => expect(bar()).toBeNull());
      expect(sent().map((c) => c.url)).toEqual([DEMO, DEMO, FLEET]);
      expect(sent()[1].body).toMatchObject({ priority: "normal", follows: { priority: false } });
    });
  });

  it("saves a changed model or effort default with the fleet's settings, and no project defaults", async () => {
    const daemon = fakeDaemon({ "POST /api/factory/settings": () => json(200, { settings: { ...FACTORY_DEFAULTS, model: "sonnet", effort: "max" } }) });
    await show();
    fireEvent.change(screen.getByLabelText("Effort for all projects"), { target: { value: "max" } });
    pickModel("Model for all projects", "sonnet");
    expect(within(bar()!).getAllByRole("listitem").map((li) => li.textContent)).toEqual([" · All projects model (2 projects follow) opus → sonnet", " · All projects effort (2 projects follow) high → max"]);
    fireEvent.click(within(bar()!).getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(bar()).toBeNull());
    const sent = posts(daemon.reads).find((c) => c.url === "/api/factory/settings")!.body;
    expect(sent).toMatchObject({ model: "sonnet", effort: "max", max_runs: 3, max_gates: 2, poll_seconds: 30, feedback_seconds: 600 });
    expect(sent).not.toHaveProperty("project_defaults");
    expect(posts(daemon.reads).filter((c) => c.url.startsWith("/api/projects"))).toEqual([]);
    expect(screen.getByRole("button", { name: "Model for all projects" }).textContent).toBe("sonnet");
  });

  it.each([
    ["Factory for all projects", "true", { on: false }, { login: "bot", on: true, priority: "normal" as const }],
    ["Factory for all projects", "false", { on: true }, { login: "bot", on: false, priority: "normal" as const }],
    ["Default GitHub login", "ops", { on: true }, { login: "ops", on: true, priority: "normal" as const }],
  ])("sends the %s picked, as %s, with the other defaults as they are", async (label, picked, held, sent) => {
    const calls = mockFetch(json(200, { settings: { ...FACTORY_DEFAULTS, project_defaults: sent } }));
    await show({ factory: both, fleetFactory: seeded(held) });
    fireEvent.change(screen.getByLabelText(label), { target: { value: picked } });
    fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(posts(calls)[0].body).toMatchObject({ project_defaults: sent });
  });

  it("saves a changed Factory, Priority or login default as the project defaults, and shows a refusal of them over the list", async () => {
    const daemon = fakeDaemon({ "POST /api/factory/settings": () => json(422, { error: "foundry cannot follow that default: its repo is not on GitHub", field: "project_defaults" }) });
    await show({ factory: both, fleetFactory: seeded() });
    fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
    fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
    const outside = () => screen.queryAllByRole("alert").filter((a) => !bar()?.contains(a));
    await waitFor(() => expect(outside().map((a) => a.textContent)).toEqual(["foundry cannot follow that default: its repo is not on GitHub"]));
    expect(posts(daemon.reads).at(-1)!.body).toMatchObject({ project_defaults: { login: "bot", on: true, priority: "low" } });
    expect(bar()!.textContent).toContain("All projects priority");

    daemon.answer("POST /api/factory/settings", () => json(200, { settings: seeded({ priority: "low" }) }));
    fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(outside()).toEqual([]);
    expect(screen.getByLabelText<HTMLSelectElement>("Priority for all projects").value).toBe("low");
  });
});

describe("SettingsProjects: a project's own settings", () => {
  it("marks the row Override or Use default was pressed in, and shows there why the save failed", async () => {
    mockFetch(json(503, { error: "the coordinator did not answer" }));
    await show({ fleetFactory: seeded(), factory: { p1: { ...both.p1, follows: following }, p2: { ...both.p2, follows: following } } }, "demo");
    press("demo", "Priority", "Override");
    expect(settingRow("demo", "Priority").getAttribute("data-changed")).toBe("true");
    expect(settingRow("demo", "Factory").getAttribute("data-changed")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    expect(await within(settingRow("demo", "Priority")).findByText("the coordinator did not answer")).toBeDefined();
  });

  it("starts an override from the default's value and saves it with the project no longer following, though the value is the default's", async () => {
    const calls = mockFetch(json(200, { factory: { ...both.p1, follows: { ...following, priority: false } } }));
    await show({ fleetFactory: seeded(), factory: { p1: { ...both.p1, follows: following }, p2: { ...both.p2, follows: following } } }, "demo");
    expect(within(settingRow("demo", "Priority")).getByText("Inherited")).toBeDefined();
    press("demo", "Priority", "Override");
    expect(control("demo", "Priority")!.value).toBe("normal");
    expect(within(bar()!).getAllByRole("listitem").map((li) => li.textContent)).toEqual([" · demo priority follows All projects → its own"]);
    expect(within(block("demo")).getByText("1 override · 4 inherited settings")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], priority: "normal", follows: { login: true, on: true, priority: false } });
  });

  it("sets its own model and effort from the defaults, and sends them, empty when it uses the default again", async () => {
    const calls = mockFetch(json(200, { factory: { ...both.p1, model: "sonnet", effort: "low" } }), json(200, { factory: both.p1 }));
    await show(undefined, "demo");
    expect(shown("demo", "Model")).toBe("opus");
    press("demo", "Model", "Override");
    pickModel("Model for demo", "sonnet");
    choose("demo", "Effort", "low");
    expect(within(bar()!).getAllByRole("listitem").map((li) => li.textContent)).toEqual([" · demo model all projects' default → sonnet", " · demo effort all projects' default → low"]);
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], model: "sonnet", effort: "low" });
    await waitFor(() => expect(bar()).toBeNull());
    expect(shown("demo", "Model")).toBe("sonnet");

    press("demo", "Model", "Use default");
    press("demo", "Effort", "Use default");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"], model: "", effort: "" });
  });

  it("resets every override to the defaults at once, and has nothing to reset once all are inherited", async () => {
    const calls = mockFetch(json(200, { factory: both.p1 }));
    await show({ fleetFactory: seeded(), factory: { ...both, p1: { ...both.p1, priority: "high", model: "sonnet", effort: "low", follows: { ...following, priority: false } } } }, "demo");
    const reset = within(block("demo")).getByRole<HTMLButtonElement>("button", { name: "Reset all to defaults" });
    expect(within(block("demo")).getByText("3 overrides · 2 inherited settings")).toBeDefined();
    fireEvent.click(reset);
    expect(within(bar()!).getAllByRole("listitem").map((li) => li.textContent)).toEqual([" · demo model sonnet → all projects' default", " · demo effort low → all projects' default", " · demo priority High → Normal (All projects)"]);
    expect(within(block("demo")).getByText("0 overrides · 5 inherited settings")).toBeDefined();
    expect(reset.disabled).toBe(true);
    expect(within(block("demo")).getByText("Overrides apply only to demo. Choose Use default to follow future changes to All projects.")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Save 3 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], priority: "normal", model: "", effort: "", follows: following });
  });

  it("marks the open project in the list beside it, and goes back to the list from the breadcrumb", async () => {
    await show(undefined, "foundry");
    expect(within(screen.getByRole("navigation", { name: "Breadcrumb" })).getByText("/ foundry")).toBeDefined();
    expect(screen.getByRole("button", { name: "Edit foundry" }).getAttribute("aria-current")).toBe("true");
    expect(screen.getByRole("button", { name: "Edit demo" }).hasAttribute("aria-current")).toBe(false);
    expect(screen.getByText("Return to shared defaults")).toBeDefined();
    expect(screen.queryByLabelText("Default GitHub login")).toBeNull();
    await toList();
    expect(screen.queryByRole("region", { name: "foundry" })).toBeNull();
    expect(screen.getByLabelText("Default GitHub login")).toBeDefined();
  });
});

describe("SettingsProjects: what each project's factory is doing", () => {
  const status = (pid: string, over: Partial<FactoryStatus> = {}) => ({ ...factoryStatus(pid, {})[pid], ...over });
  const line = statusOf;

  it("reads what it builds and gates, what is ready, idle or nothing ready, and factory off", async () => {
    await show({
      factory: { p1: both.p1, p2: off },
      statuses: { p1: status("p1", { runs: [liveRun({ run: "o__demo__1__1", holds_slot: true }), liveRun({ run: "o__demo__2__1", holds_slot: true, holds_gate: true })], ready: [{ issue: 3, title: "t", reason: "r", run: null }, { issue: 4, title: "t", reason: "r", run: null, blocked_by: [{ number: 9 }] }] }) },
    });
    await waitFor(() => expect(line("demo").textContent).toBe("1 building · 1 in the gate · 1 ready · 1 blocked"));
    expect(line("foundry").textContent).toBe("factory off");
    act(() => setGiven({ statuses: { p1: status("p1", { runs: [liveRun({ run: "o__demo__1__1", holds_slot: true }), liveRun({ run: "o__demo__2__1", holds_slot: true, stop_requested: true })] }) } }));
    expect(line("demo").textContent).toBe("1 building · 1 freeing up");
    act(() => setGiven({ statuses: { p1: status("p1", { runs: [liveRun({ run: "o__demo__2__1", holds_slot: true, stop_requested: true })] }) } }));
    expect(line("demo").textContent).toBe("1 freeing up");
    expect(line("demo").previousElementSibling!.className).toContain("bg-(--set-accent)");
    act(() => setGiven({ statuses: { p1: status("p1", { idle: "the gate is red" }) } }));
    expect(line("demo").textContent).toBe("idle");
    act(() => setGiven({ statuses: { p1: status("p1") } }));
    expect(line("demo").textContent).toBe("done for now · nothing ready");
  });

  it("reads the status as it loads, and never as nothing ready before it does", async () => {
    fakeDaemon({ "GET /api/factory": () => new Promise<Response>(() => {}) });
    await show({ factory: both, statuses: { p1: status("p1") } });
    expect(line("demo").textContent).toBe("reading status…");
    expect(screen.queryByText("nothing ready")).toBeNull();
  });

  it("says in red what stops a project's factory, and in the project what to do about it", async () => {
    const entry = { id: "p2", name: "foundry", factory: both.p2, writer: ME, status: status("p2", { credential: null }) };
    fakeDaemon({ "GET /api/factory": () => json(200, overview({ projects: [entry] })) });
    await show({ factory: both, statuses: { p2: status("p2", { credential: null }) } });
    await waitFor(() => expect(line("foundry").textContent).toBe("GitHub credential: none"));
    expect(line("foundry").className).toContain("text-(--set-err)");
    await go("foundry");
    expect(within(block("foundry")).getByText("GitHub credential: none")).toBeDefined();
    expect(within(block("foundry")).getByText("Install the GitHub App on the repo, or store a token for one of the project's logins.")).toBeDefined();
  });
});

describe("SettingsProjects: the credential the factory acts with", () => {
  const LOGIN: ActingAs = { kind: "login", login: "ops" };
  const SLUG = "acme/foundry";
  const HREF = "https://github.com/apps/acme%2Ffoundry/installations/new";
  const status = (over: Partial<FactoryStatus>): FactoryStatus => ({ ...factoryStatus("p2", {}).p2, ...over });
  const line = () => statusOf("foundry");
  const acts = () => within(settingRow("foundry", "GitHub login")).queryByTestId("acts-as");
  const install = () => within(settingRow("foundry", "GitHub login")).queryByRole("link", { name: /Install GitHub App/ });

  async function open(over: Partial<FactoryStatus>, given: Given = {}) {
    const kept = status(over);
    const entry = { id: "p2", name: "foundry", factory: both.p2, writer: ME, status: kept };
    fakeDaemon({ "GET /api/factory": () => json(200, overview({ projects: [entry] })) });
    await show({ factory: both, statuses: { p2: kept }, ...given });
    await waitFor(() => expect(line().textContent).not.toBe("reading status…"));
  }

  it("says in the GitHub login row which bot or login the factory acts as", async () => {
    await open({ credential: { kind: "app", slug: "foundry-app" } });
    await go("foundry");
    expect(acts()?.textContent).toBe("Factory acts as foundry-app[bot]. Sessions use this login.");
    expect(acts()?.className).toContain("text-(--set-muted)");
    expect(settingRow("foundry", "GitHub login").contains(acts())).toBe(true);
    expect(install()).toBeNull();
    act(() => setGiven({ statuses: { p2: status({ credential: { kind: "app", slug: "foundry-app" }, app_to_install: SLUG }) } }));
    expect(acts()?.textContent).toBe("Factory acts as foundry-app[bot]. Sessions use this login.");
    expect(install()).toBeNull();
    act(() => setGiven({ statuses: { p2: status({ credential: LOGIN }) } }));
    expect(acts()?.textContent).toBe("Factory acts as ops.");
    expect(install()).toBeNull();
  });

  it("links to where the App is installed, and says which repo to add it to", async () => {
    await open({ credential: LOGIN, app_to_install: SLUG });
    await go("foundry");
    expect(acts()?.textContent).toBe("Factory acts as ops. Install GitHub App ↗ Add o/foundry on GitHub. An owner of the organisation may have to approve it.");
    expect([install()?.getAttribute("href"), install()?.getAttribute("target"), install()?.getAttribute("rel")]).toEqual([HREF, "_blank", "noreferrer"]);
  });

  it("keeps the line and its link while the card is dismissed", async () => {
    await open({ credential: LOGIN, app_to_install: SLUG }, { dismissed: [cardKey("credential_login", "p2")] });
    await go("foundry");
    expect(acts()?.textContent).toContain("Factory acts as ops.");
    expect(install()?.getAttribute("href")).toBe(HREF);
  });

  it("says nothing while the factory is off, another machine holds the lease, or it has no credential", async () => {
    await open({ credential: LOGIN, app_to_install: SLUG });
    await go("foundry");
    expect(acts()).not.toBeNull();
    act(() => setGiven({ statuses: { p2: status({ holds: false, not_holding: { kind: "held_by", machine: "m9", generation: 9 }, credential: LOGIN, app_to_install: SLUG }) } }));
    expect(acts()).toBeNull();
    act(() => setGiven({ statuses: { p2: status({ credential: null }) } }));
    expect(acts()).toBeNull();
    act(() => setGiven({ statuses: { p2: status({ credential: LOGIN, app_to_install: SLUG }) } }));
    expect(acts()).not.toBeNull();
    act(() => setGiven({ factory: { ...both, p2: { ...both.p2, on: false } } }));
    expect(acts()).toBeNull();
    act(() => setGiven({ factory: both }));
    expect(acts()).not.toBeNull();
    act(() => setGiven({ factory: { ...both, p2: { ...both.p2, on: true, paused: true } } }));
    expect(acts()).toBeNull();
  });

  it("says it, link included, for a project that builds only on its Vims host", async () => {
    const vimsHost = (on: boolean): Record<string, ProjectHost> => ({ p2: { kind: "vims", on, paused: false, login: "ops", template: "tpl", gate_template: "" } });
    await open({ credential: LOGIN, app_to_install: SLUG }, { factory: { ...both, p2: { ...both.p2, on: false } }, projectHost: vimsHost(true) });
    await go("foundry");
    expect(acts()?.textContent).toContain("Factory acts as ops.");
    expect(install()?.getAttribute("href")).toBe(HREF);
    act(() => setGiven({ projectHost: vimsHost(false) }));
    expect(acts()).toBeNull();
  });

  it("reads what a project that builds only on its Vims host is doing, and factory off once that is off", async () => {
    const vimsHost = (on: boolean): Record<string, ProjectHost> => ({ p2: { kind: "vims", on, paused: false, login: "ops", template: "tpl", gate_template: "" } });
    await open({ credential: LOGIN, app_to_install: SLUG, runs: [liveRun({ run: "o__foundry__1__1", holds_slot: true })] }, { factory: { ...both, p2: { ...both.p2, on: false } }, projectHost: vimsHost(true) });
    expect(line().textContent).toBe("1 building, first attempt");
    act(() => setGiven({ projectHost: vimsHost(false) }));
    expect(line().textContent).toBe("factory off");
  });

  it("counts the Vims host for nothing once a project whose factory was on is switched off", async () => {
    const bothOn: Record<string, ProjectHost> = { p2: { kind: "vims", on: true, paused: false, login: "ops", template: "tpl", gate_template: "" } };
    await open({ credential: LOGIN, app_to_install: SLUG }, { projectHost: bothOn });
    expect(line().textContent).toBe("done for now · nothing ready");
    await go("foundry");
    expect(acts()).not.toBeNull();
    act(() => setGiven({ factory: { ...both, p2: { ...both.p2, on: true, paused: true } }, projectHost: bothOn }));
    expect(acts()).toBeNull();
    expect(line().textContent).toBe("factory off");
  });

  it("does not show acting as a login as a problem, and still shows any other", async () => {
    await open({ credential: LOGIN, app_to_install: SLUG, runs: [liveRun({ run: "o__foundry__1__1", holds_slot: true })] });
    expect(line().textContent).toBe("1 building, first attempt");
    expect(line().className).not.toContain("text-(--set-err)");
    act(() => setGiven({ statuses: { p2: status({ credential: LOGIN }) } }));
    expect(line().textContent).toBe("done for now · nothing ready");
    act(() => setGiven({ statuses: { p2: status({ credential: LOGIN, owner_ignored: true }) } }));
    expect(line().textContent).toBe("This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.");
    expect(line().className).toContain("text-(--set-err)");
    await go("foundry");
    expect(within(block("foundry")).getByText(/^This repo sets factory\.owner/).className).toContain("text-(--set-err)");
    expect(block("foundry").textContent).not.toContain("GitHub credential");
    expect(block("foundry").textContent).not.toContain("To act as a bot");
  });
});

describe("SettingsProjects: Vims defaults", () => {
  it("shows the Vims block for projects under two never-listed GitHub owners and none for a repo not on GitHub, while host:vims is unset", async () => {
    const three = [
      { id: "p3", name: "portal", repo: "https://github.com/Trilogy-Care/portal.git" },
      { id: "p4", name: "widget", repo: "https://github.com/Acme/widget.git" },
      { id: "p5", name: "local", repo: "/tmp/local.git" },
    ];
    const state = { ...emptyState, synced: true, settings: settings({ projects: three }), held: {} };
    await renderApp(
      <FactoryContext.Provider value={{ p3: off, p4: off, p5: off }}>
        <SettingsProjects {...pageProps({ state, machines: [] })} />
      </FactoryContext.Provider>,
    );
    await go("portal");
    expect(screen.getByRole("switch", { name: "Overflow to Vims for portal" })).toBeDefined();
    await go("widget");
    expect(screen.getByRole("switch", { name: "Overflow to Vims for widget" })).toBeDefined();
    await go("local");
    expect(screen.queryByRole("switch", { name: "Overflow to Vims for local" })).toBeNull();
    expect(within(block("local")).queryByTestId("vims-block")).toBeNull();
  });
});

describe("SettingsProjects: Vims", () => {
  const vims: VimsHost = { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 };
  const hostOn = (over: Partial<ProjectHost> = {}): ProjectHost => ({ kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl", ...over });
  const fleetOn = (): ProjectFactory => ({ on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" });
  const none: Record<string, ProjectFactory> = { p1: off, p2: off };
  const showVims = async (over: Given = {}) => {
    await show({ factory: none, vims, ...over }, "foundry");
  };
  const vimsBlock = () => within(block("foundry"));
  const vimsSwitch = () => vimsBlock().getByRole("switch", { name: "Overflow to Vims for foundry" });
  const flipVims = () => fireEvent.click(vimsSwitch());
  const rowOf = (label: string) => (label === "Factory for foundry" ? settingRow("foundry", "Factory") : (vimsBlock().getByLabelText(label).closest("[data-row]") as HTMLElement));

  it("shows the Vims block only for a repo that is on GitHub", async () => {
    await showVims();
    expect(vimsBlock().getByRole("switch", { name: "Overflow to Vims for foundry" })).toBeDefined();
    await go("demo");
    expect(within(block("demo")).queryByRole("switch", { name: "Overflow to Vims for demo" })).toBeNull();
    expect(within(block("demo")).queryByTestId("vims-block")).toBeNull();
  });

  it("has no Host readout and no Vims pause claims row, and says what each row does in the spec's words", async () => {
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    expect(vimsBlock().queryByTestId("host")).toBeNull();
    expect(screen.queryByLabelText("Vims pause claims for foundry")).toBeNull();
    expect(vimsBlock().queryByText(/Both switches are on/)).toBeNull();
    expect(rowOf("Overflow to Vims for foundry").textContent).toContain("Overflow to Vims");
    expect(within(rowOf("Overflow to Vims for foundry")).getByText("When no machine has room, build this project's issues on Vims. It needs a Vims template. A run stays on the host it started on.")).toBeDefined();
    expect(within(rowOf("Vims template for foundry")).getByText("The Vims template a run's workspace is made from. Overflow to Vims needs one.")).toBeDefined();
    expect(within(rowOf("Vims gate template for foundry")).getByText("The Vims template the gate runs in.")).toBeDefined();
    const login = vimsBlock().getByTestId("vims-login").closest("[data-row]") as HTMLElement;
    expect(within(login).getByText("The login Vims runs act as, written when Overflow to Vims is turned on from the Vims integration's login. It is not edited here.")).toBeDefined();
  });

  it("says when the login is written while none is stored", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false, login: "" }) } });
    expect(vimsBlock().getByTestId("vims-login").textContent).toBe("written when Overflow to Vims is turned on");
  });

  it("reads On with the host switch on and not paused, and Off with it off or paused", async () => {
    await showVims({ projectHost: { p2: hostOn() } });
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    act(() => setGiven({ projectHost: { p2: hostOn({ on: false }) } }));
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
    act(() => setGiven({ projectHost: { p2: hostOn({ paused: true }) } }));
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
  });

  it("sends on true and paused false when turned on, from off and from on and paused", async () => {
    const calls = mockFetch(json(200, { host: hostOn() }), json(200, { host: hostOn() }));
    await showVims({ projectHost: { p2: hostOn({ on: false, paused: true }) } });
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/projects/p2/host", method: "POST", body: { kind: "vims", on: true, paused: false, template: "tpl", gate_template: "gate-tpl" } });
    cleanup();
    await showVims({ projectHost: { p2: hostOn({ paused: true }) } });
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(calls[1].body).toEqual({ kind: "vims", on: true, paused: false, template: "tpl", gate_template: "gate-tpl" });
  });

  it("sends on false and paused false when turned off", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ on: false }) }));
    await showVims({ projectHost: { p2: hostOn() } });
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
  });

  it("keeps the stored pause on a template edit that leaves the switch alone", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ on: false, paused: true, template: "new" }) }));
    await showVims({ projectHost: { p2: hostOn({ on: false, paused: true }) } });
    type("Vims template for foundry", "new");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: true, template: "new", gate_template: "gate-tpl" });
  });

  it("reads a stored host with on false as off, and one with fields absent as off and blank", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false }) } });
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
    cleanup();
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: { kind: "vims", on: false, paused: false, login: "", template: "", gate_template: "" } } });
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
    expect(input("Vims template for foundry").value).toBe("");
    expect(input("Vims gate template for foundry").value).toBe("");
  });

  it("shows both hosts' fields in every state, an off switch's templates as last saved, and the login written at turn-on read-only", async () => {
    const states: [string, Given, boolean][] = [
      ["none", { projectHost: { p2: hostOn({ on: false, paused: true }) } }, false],
      ["fleet on", { factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false, paused: true }) } }, true],
      ["Vims on", { projectHost: { p2: hostOn({ paused: true }) } }, false],
      ["both on", { factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } }, true],
    ];
    for (const [name, given, fleet] of states) {
      cleanup();
      await showVims(given);
      expect(input("Vims template for foundry").value, name).toBe("tpl");
      expect(input("Vims gate template for foundry").value, name).toBe("gate-tpl");
      expect(loginOf("foundry"), name).toBe(fleet ? "ops" : "");
      expect(vimsBlock().getByTestId("vims-login").textContent, name).toBe("tomkaczocha");
      expect(screen.queryByLabelText("Vims login for foundry"), name).toBeNull();
    }
  });

  it("collects the Vims edits in the review bar, each as old → new", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false }) } });
    flipVims();
    type("Vims template for foundry", "new-tpl");
    type("Vims gate template for foundry", "new-gate");
    const region = bar()!;
    expect(region.textContent).toContain("3 changes");
    expect(within(region).getByLabelText("foundry overflow to vims").textContent).toContain("off → on");
    expect(within(region).getByLabelText("foundry vims template").textContent).toContain("tpl → new-tpl");
    expect(within(region).getByLabelText("foundry vims gate template").textContent).toContain("gate-tpl → new-gate");
    expect(region.textContent).not.toContain("pause claims");
  });

  it("sends the whole project host, with no login, to /api/projects/{id}/host and no factory request", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ template: "new-tpl" }) }));
    await showVims({ projectHost: { p2: hostOn() } });
    type("Vims template for foundry", " new-tpl ");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: "/api/projects/p2/host", method: "POST", body: { kind: "vims", on: true, paused: false, template: "new-tpl", gate_template: "gate-tpl" } }]);
    expect(input("Vims template for foundry").value).toBe("new-tpl");
  });

  it("turns Vims on after the fleet switch is turned off in the same save, and the other way round", async () => {
    const calls = mockFetch(
      json(200, { factory: { on: false, logins: ["ops"], login: "ops", paused: false } }),
      json(200, { host: hostOn() }),
      json(200, { host: hostOn({ on: false }) }),
      json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false } }),
    );
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false }) } });
    flip("foundry");
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/factory", "/api/projects/p2/host"]);
    cleanup();
    await showVims({ factory: none, projectHost: { p2: hostOn() } });
    flip("foundry");
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(4));
    expect(posts(calls).slice(2).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
  });

  it("sends the Vims edit first when a save turns Overflow to Vims off and changes the logins", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ on: false }) }), json(200, { factory: { on: true, logins: ["bot"], login: "ops", paused: false } }));
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    flipVims();
    choose("foundry", "GitHub login", "bot");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
    expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"] });
  });

  it("sends no logins edit when the Vims edit that turns Overflow to Vims off is refused", async () => {
    const calls = mockFetch(json(409, { error: "the edit breaks a project rule: a reason", field: "on" }));
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    flipVims();
    choose("foundry", "GitHub login", "bot");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(rowOf("Overflow to Vims for foundry")).getByText(/a reason/)).toBeDefined());
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host"]);
    expect(bar()!.textContent).toContain("2 changes");
  });

  describe("a Vims host stored on and paused, which reads Off", () => {
    it("lists turning it off in the bar when the logins change, and drops that when they change back", async () => {
      mockFetch();
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      choose("foundry", "GitHub login", "bot");
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → off");
      expect(bar()!.textContent).toContain("2 changes");
      choose("foundry", "GitHub login", "ops");
      expect(bar()).toBeNull();
    });

    it("is turned off before a save that changes the logins, so the login rule does not refuse it", async () => {
      const calls = mockFetch(json(200, { host: hostOn({ on: false, paused: false }) }), json(200, { factory: { on: true, logins: ["bot"], login: "ops", paused: false } }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
      choose("foundry", "GitHub login", "bot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
      expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"] });
      await waitFor(() => expect(bar()).toBeNull());
    });

    it("is turned off before a save that turns the factory on, and the bar lists both", async () => {
      const calls = mockFetch(json(200, { host: hostOn({ on: false, paused: false }) }), json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false } }));
      await showVims({ factory: { p1: off, p2: { ...fleetOn(), on: false } }, projectHost: { p2: hostOn({ paused: true }) } });
      flip("foundry");
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → off");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
      expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
    });

    it("is left as stored by a save that turns the factory off, which the login rule does not refuse", async () => {
      const calls = mockFetch(json(200, { factory: { ...fleetOn(), paused: true } }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      flip("foundry");
      expect(within(bar()!).queryByLabelText("foundry overflow to vims")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0]).toEqual({ url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } });
    });

    it("keeps its on and paused when only the Vims template changes", async () => {
      const calls = mockFetch(json(200, { host: hostOn({ paused: true, template: "mine" }) }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      type("Vims template for foundry", "mine");
      expect(within(bar()!).queryByLabelText("foundry overflow to vims")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0]).toEqual({ url: "/api/projects/p2/host", method: "POST", body: { kind: "vims", on: true, paused: true, template: "mine", gate_template: "gate-tpl" } });
    });

    it("is left as stored by a save of the priority alone", async () => {
      const calls = mockFetch(json(200, { factory: { ...fleetOn(), priority: "low" } }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      choose("foundry", "Priority", "low");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].url).toBe("/api/projects/p2/factory");
    });

    it("sends no logins edit when turning it off is refused, and shows the reason under the Overflow to Vims switch", async () => {
      const calls = mockFetch(json(409, { error: "the edit breaks a project rule: a reason", field: "on" }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      choose("foundry", "GitHub login", "bot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(within(rowOf("Overflow to Vims for foundry")).getByText(/a reason/)).toBeDefined());
      expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host"]);
      expect(bar()!.textContent).toContain("2 changes");
    });

    it("lists nothing when Overflow to Vims is switched on and back off", async () => {
      mockFetch();
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      flipVims();
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → on");
      flipVims();
      expect(bar()).toBeNull();
    });

    it("is still listed when Overflow to Vims is switched on and back off while the logins change", async () => {
      mockFetch();
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      choose("foundry", "GitHub login", "bot");
      flipVims();
      flipVims();
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → off");
      expect(bar()!.textContent).toContain("2 changes");
    });

    it("is left as stored by a save that turns the factory on with the fleet's Vims login alone, as the daemon allows", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false } }));
      await showVims({ factory: { p1: off, p2: { ...fleetOn(), on: false } }, projectHost: { p2: hostOn({ paused: true }) }, vims: { kind: "vims", login: "ops", vcpu_limit: 8 } });
      flip("foundry");
      expect(within(bar()!).queryByLabelText("foundry overflow to vims")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0]).toEqual({ url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: false, logins: ["ops"] } });
    });
  });

  it("keeps a pending edit when the other switch changes by an incoming change", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false }) } });
    type("Vims template for foundry", "mine");
    flipVims();
    act(() => setGiven({ factory: { p1: off, p2: fleetOn() } }));
    expect(reads("foundry")).toBe("true");
    expect(input("Vims template for foundry").value).toBe("mine");
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    expect(bar()!.textContent).toContain("2 changes");
  });

  it("keeps a pending Vims edit when a save of the fleet switch is accepted and the host's is refused", async () => {
    mockFetch(
      json(200, { factory: { on: false, logins: ["ops"], login: "ops", paused: false } }),
      json(409, { error: "the edit breaks a project rule: cannot have vims on with a blank template", field: "template" }),
    );
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false, template: "" }) } });
    flip("foundry");
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(rowOf("Vims template for foundry")).getByText(/blank template/)).toBeDefined());
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    expect(bar()!.textContent).toContain("1 change");
  });

  it("stops a project's second save when its first is refused: one request, the reason beside the fleet switch, both edits pending", async () => {
    const calls = mockFetch(json(409, { error: "the edit breaks a project rule: cannot turn the fleet switch off while a run has not ended" }));
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false }) } });
    flip("foundry");
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(rowOf("Factory for foundry")).getByText(/cannot turn the fleet switch off/)).toBeDefined());
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/factory"]);
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    expect(reads("foundry")).toBe("false");
    expect(bar()!.textContent).toContain("2 changes");
  });

  it("marks an edited Vims field that changed elsewhere", async () => {
    await showVims({ projectHost: { p2: hostOn() } });
    type("Vims template for foundry", "mine");
    act(() => setGiven({ projectHost: { p2: hostOn({ template: "theirs" }) } }));
    expect(rowOf("Vims template for foundry").getAttribute("data-moved")).toBe("true");
    expect(rowOf("Vims template for foundry").textContent).toContain("This changed elsewhere, to theirs, since you edited it.");
    expect(input("Vims template for foundry").value).toBe("mine");
  });

  describe("a refusal", () => {
    const refuse = async (field: string | undefined, reason: string, edit: () => void, given: Given = { projectHost: { p2: hostOn({ on: false }) } }) => {
      mockFetch(json(409, { error: `the edit breaks a project rule: ${reason}`, ...(field && { field }) }));
      await showVims(given);
      edit();
      fireEvent.click(screen.getByRole("button", { name: /^Save/ }));
    };
    const shownIn = (label: string, text: RegExp) => waitFor(() => expect(within(rowOf(label)).getByText(text)).toBeDefined());
    const notBeside = (...labels: string[]) => labels.forEach((label) => expect(rowOf(label).textContent).not.toContain("project rule"));
    const topAlert = () => vimsBlock().queryAllByRole("alert").find((a) => !a.closest("[data-row]") && !bar()?.contains(a));

    it("shows beside the template for the key template, whatever the words", async () => {
      await refuse("template", "words that name nothing", () => type("Vims template for foundry", ""));
      await shownIn("Vims template for foundry", /words that name nothing/);
      notBeside("Vims gate template for foundry", "Overflow to Vims for foundry");
      expect(topAlert()).toBeUndefined();
    });

    it("shows beside the gate template for the key gate_template", async () => {
      await refuse("gate_template", "the template does not exist on Vims", () => type("Vims gate template for foundry", "x"));
      await shownIn("Vims gate template for foundry", /does not exist/);
      notBeside("Vims template for foundry");
    });

    it("shows beside the fleet switch for the key factory", async () => {
      await refuse("factory", "cannot turn vims on while the fleet switch (factory:p2) is on", flipVims);
      await shownIn("Factory for foundry", /fleet switch/);
      notBeside("Overflow to Vims for foundry");
    });

    it("shows in the Vims login row for the key login", async () => {
      await refuse("login", "cannot turn vims on: this machine holds no github:<login> token for host:vims.login", flipVims);
      await waitFor(() => expect(within(vimsBlock().getByTestId("vims-login").closest("[data-row]") as HTMLElement).getByText(/holds no github:<login> token/)).toBeDefined());
      notBeside("Overflow to Vims for foundry");
      expect(topAlert()).toBeUndefined();
    });

    it("shows the login rule's refusal under the Overflow to Vims switch", async () => {
      await refuse("on", "cannot overflow to vims while factory:p2.logins is not host:vims.login alone", flipVims);
      await shownIn("Overflow to Vims for foundry", /cannot overflow to vims while factory:p2.logins is not host:vims.login alone/);
      notBeside("Vims template for foundry", "Factory for foundry");
      expect(topAlert()).toBeUndefined();
    });

    it("shows beside the Vims switch for the key on, even in words about the templates", async () => {
      await refuse("on", "cannot turn Vims off or change its templates while the project has a run that has not ended", flipVims, { projectHost: { p2: hostOn() } });
      await shownIn("Overflow to Vims for foundry", /cannot turn Vims off or change its templates/);
      notBeside("Vims template for foundry");
    });

    it("shows beside the Overflow to Vims switch for the key paused", async () => {
      await refuse("paused", "no reason about the pause in its words", flipVims, { projectHost: { p2: hostOn() } });
      await shownIn("Overflow to Vims for foundry", /no reason about the pause/);
      notBeside("Vims template for foundry");
    });

    it("shows at the top of the project's block when the refusal names no field, as a coordinator on protocol 9 or older answers", async () => {
      await refuse(undefined, "cannot turn vims on: a template name starts with `-` and the gate template is retired and the login is blank", flipVims);
      await waitFor(() => expect(topAlert()).toBeDefined());
      expect(topAlert()!.textContent).toContain("starts with `-`");
      notBeside("Overflow to Vims for foundry", "Vims template for foundry", "Vims gate template for foundry", "Factory for foundry");
      expect(bar()!.textContent).toContain("starts with `-`");
      await go("demo");
      expect(within(block("demo")).queryByRole("alert")).toBeNull();
    });

    it("shows a key this block has no row for at the top of the project's block", async () => {
      await refuse("kind", "a reason for a key with no row", flipVims);
      await waitFor(() => expect(topAlert()).toBeDefined());
      expect(topAlert()!.textContent).toContain("a reason for a key with no row");
    });

    it("takes the note away when the project is edited again", async () => {
      await refuse(undefined, "no field named", flipVims);
      await waitFor(() => expect(topAlert()).toBeDefined());
      type("Vims template for foundry", "again");
      expect(topAlert()).toBeUndefined();
    });
  });

  it("shows the project's idle reason in amber whenever the status has one, and nothing without one", async () => {
    const idle = { ...factoryStatus("p2", {}).p2, idle: "Vims sign-in failed" };
    await showVims({ factory: { p1: off, p2: fleetOn() }, statuses: { p2: idle } });
    const line = vimsBlock().getByText("Idle: Vims sign-in failed");
    expect(line.className).toContain("text-(--set-warn)");
    cleanup();
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    expect(vimsBlock().queryByText(/^Idle:/)).toBeNull();
    expect(vimsBlock().queryByText(/Both switches are on/)).toBeNull();
  });

  describe("a spent GitHub limit in local time", () => {
    it("shows the instant in the idle reason in the browser's time zone", async () => {
      const instant = "2026-12-17T03:00:00.000Z";
      const idle = { ...factoryStatus("p2", {}).p2, idle: `GitHub's REST limit for softfac-bot is spent until ${instant}` };
      await showVims({ factory: { p1: off, p2: fleetOn() }, statuses: { p2: idle } });
      expect(vimsBlock().getByText(`Idle: GitHub's REST limit for softfac-bot is spent until ${slotText(Date.parse(instant), browserZone())}`)).toBeDefined();
    });
  });
});

describe("SettingsProjects setting access", () => {
  const PEER = "machine-2";
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const hostReason = `A host setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`;
  const factoryReason = `A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`;
  const hostOn: ProjectHost = { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl" };
  const seeded = { ...FACTORY_DEFAULTS, project_defaults: { login: "bot", on: true, priority: "normal" as const } };
  const following: Record<string, ProjectFactory> = {
    p1: { ...both.p1, on: true, paused: false, logins: ["bot"], priority: "normal", follows: { login: true, on: true, priority: true } },
    p2: { ...both.p2, on: true, paused: true, logins: ["other"], priority: "high", follows: { login: false, on: false, priority: false } },
  };
  const lockedState = (coordinator: number, fleet?: typeof seeded) => ({
    ...emptyState,
    synced: true,
    settings: settings({ projects, factory: fleet, host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } }, project_host: { p2: hostOn } }),
    held: { "machine-1": held(LOGINS) },
    protocol: 33,
    protocols: { [PEER]: coordinator },
  });

  async function behind(coordinator: number, open?: string, fleet?: typeof seeded, factory = fleet ? following : both, routes: Routes = {}) {
    const { calls } = fakeDaemon(routes);
    await renderApp(
      <FactoryContext.Provider value={factory}>
        <SettingsProjects {...pageProps({ state: lockedState(coordinator, fleet), machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
      </FactoryContext.Provider>,
    );
    if (open) await go(open);
    return calls;
  }
  const vimsRow = (label: string) => within(block("foundry")).getByLabelText(label).closest("[data-row]") as HTMLElement;

  it("disables Overflow to Vims and both templates, says why on each Vims row, and an edit keeps no draft and sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1, "foundry");
    const template = input("Vims template for foundry");
    expect(template.disabled).toBe(true);
    expect(input("Vims gate template for foundry").disabled).toBe(true);
    expect((within(block("foundry")).getByRole("switch", { name: "Overflow to Vims for foundry" }) as HTMLInputElement).disabled).toBe(true);
    expect(within(vimsRow("Vims template for foundry")).getByText(hostReason)).toBeDefined();
    expect(within(vimsRow("Overflow to Vims for foundry")).getByText(hostReason)).toBeDefined();
    type("Vims template for foundry", "other");
    expect(bar()).toBeNull();
    expect(posts(calls)).toEqual([]);
  });

  it("disables every default, Override, Use default, Reset all and the Director login with the reason in the project, and an edit sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1);
    for (const label of ["Default GitHub login", "Factory for all projects", "Priority for all projects", "Model for all projects", "Effort for all projects"]) expect((screen.getByLabelText(label) as HTMLSelectElement | HTMLButtonElement).disabled, label).toBe(true);
    fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
    expect(bar()).toBeNull();

    await go("foundry");
    const foundry = within(block("foundry"));
    expect(foundry.getAllByText(factoryReason).length).toBeGreaterThan(0);
    expect(foundry.getAllByRole<HTMLButtonElement>("button", { name: /^Override / }).every((b) => b.disabled)).toBe(true);
    expect(foundry.getAllByRole<HTMLButtonElement>("button", { name: /^Use default for / }).every((b) => b.disabled)).toBe(true);
    expect(foundry.getByRole<HTMLButtonElement>("button", { name: "Reset all to defaults" }).disabled).toBe(true);
    expect(control("foundry", "GitHub login")!.disabled).toBe(true);
    expect(input("Director login for foundry").disabled).toBe(true);
    expect(control("foundry", "Priority")!.disabled).toBe(true);
    fireEvent.change(control("foundry", "GitHub login")!, { target: { value: "bot" } });
    press("foundry", "GitHub login", "Use default");
    fireEvent.click(foundry.getByRole("button", { name: "Reset all to defaults" }));
    type("Director login for foundry", "director-bot");
    expect(bar()).toBeNull();
    expect(posts(calls)).toEqual([]);
  });

  it("says under a default's control that it changed elsewhere while it was edited", async () => {
    const fleet = (priority: "normal" | "high") => ({ ...FACTORY_DEFAULTS, project_defaults: { login: "bot", on: true, priority } });
    await show({ factory: both, fleetFactory: fleet("normal") });
    fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
    act(() => setGiven({ fleetFactory: fleet("high") }));
    const row = screen.getByLabelText("Priority for all projects").closest("[data-row]")!;
    expect(row.getAttribute("data-moved")).toBe("true");
    expect(row.parentElement!.textContent).toContain("This changed elsewhere, to High, since you edited it.");
  });

  describe("project defaults and a project's own model", () => {
    const defaultsReason = `A default for every project can be edited once the acting coordinator speaks protocol ${PROJECT_DEFAULTS_SINCE}`;
    const modelReason = `A project's own model or effort can be edited once the acting coordinator speaks protocol ${PROJECT_MODEL_SINCE}`;

    it("disables the login, Factory and Priority defaults with the reason while the coordinator is older, and keeps Model, Effort and a project's own value open", async () => {
      const calls = await behind(PROJECT_DEFAULTS_SINCE - 1);
      for (const label of ["Default GitHub login", "Factory for all projects", "Priority for all projects"]) expect((screen.getByLabelText(label) as HTMLSelectElement).disabled, label).toBe(true);
      for (const label of ["Model for all projects", "Effort for all projects"]) expect((screen.getByLabelText(label) as HTMLSelectElement | HTMLButtonElement).disabled, label).toBe(false);
      expect(screen.getByText(defaultsReason)).toBeDefined();
      fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } });
      expect(bar()).toBeNull();
      await go("foundry");
      expect(control("foundry", "Priority")!.disabled).toBe(false);
      expect(posts(calls)).toEqual([]);
    });

    it("disables a project's build workflow with the reason while the coordinator is older, and keeps its Priority open", async () => {
      await behind(BUILDER_SINCE - 1, "foundry");
      expect(control("foundry", "Build workflow")!.disabled).toBe(true);
      expect(within(settingRow("foundry", "Build workflow")).getByText(`A project's build workflow can be edited once the acting coordinator speaks protocol ${BUILDER_SINCE}`)).toBeDefined();
      expect(control("foundry", "Priority")!.disabled).toBe(false);
    });

    it("disables a project's own model and effort with the reason while the coordinator is older, and keeps its Priority open", async () => {
      await behind(PROJECT_MODEL_SINCE - 1, "foundry");
      expect(within(settingRow("foundry", "Model")).getByRole<HTMLButtonElement>("button", { name: /^Override / }).disabled).toBe(true);
      expect(within(settingRow("foundry", "Effort")).getByRole<HTMLButtonElement>("button", { name: /^Override / }).disabled).toBe(true);
      expect(within(block("foundry")).getByText(modelReason)).toBeDefined();
      expect(control("foundry", "Priority")!.disabled).toBe(false);
    });
  });

  describe("a project's build workflow", () => {
    const hub = (...names: string[]) => names.map((name) => ({ name, description: "" }));
    const builders = () => {
      const pick = control("foundry", "Build workflow")!;
      return Array.from(pick.options).map((o) => [o.value, o.label]);
    };
    const three = [machine("m0", "keeper"), machine("m1", "other"), machine("m2", "third")];
    const skills = { m0: held(LOGINS, { hub: hub("factory-build", "quick-build") }), m1: held(LOGINS, { hub: hub("factory-build", "slow-build") }), m2: held(LOGINS, { skill: false }) };
    const lacking = () => screen.queryByTestId("builder-lacking")?.textContent;

    it("offers factory-build first, then every other skill the machines hold", async () => {
      await show({ factory: both, machines: three, held: skills }, "foundry");
      expect(control("foundry", "Build workflow")!.value).toBe("");
      expect(builders()).toEqual([
        ["", "factory-build"],
        ["quick-build", "quick-build"],
        ["slow-build", "slow-build"],
      ]);
    });

    it("offers only what the project's allowed machines hold, and keeps the saved one that none does", async () => {
      await show({ factory: { ...both, p2: { ...both.p2, machines: ["m0"], builder: "gone-build" } }, machines: three, held: skills }, "foundry");
      expect(builders().map(([value]) => value)).toEqual(["", "gone-build", "quick-build"]);
      expect(control("foundry", "Build workflow")!.value).toBe("gone-build");
      expect(lacking()).toBe("Not on keeper. A build goes only to a machine that has it.");
    });

    it("names the machines that lack the chosen skill, and none that has not said what it holds", async () => {
      await show({ factory: both, machines: [...three, machine("m3", "silent")], held: skills }, "foundry");
      expect(lacking()).toBe("Not on third. A build goes only to a machine that has it.");
      choose("foundry", "Build workflow", "quick-build");
      expect(lacking()).toBe("Not on other, third. A build goes only to a machine that has it.");
      expect(within(screen.getByTestId("builder-lacking")).getByRole("link", { name: "other" }).getAttribute("href")).toBe("/settings/machines/m1");
    });

    it("says nothing about machines when each has it", async () => {
      await show({ factory: both, machines: [three[0]], held: skills }, "foundry");
      choose("foundry", "Build workflow", "quick-build");
      expect(lacking()).toBeUndefined();
    });

    it("names the machines without factory-build, which a gate still needs, once another skill is chosen", async () => {
      const gateless = () => screen.queryByTestId("builder-gate")?.textContent;
      const noFactoryBuild = { ...skills, m1: held(LOGINS, { skill: false, hub: hub("quick-build") }) };
      await show({ factory: { ...both, p2: { ...both.p2, machines: ["m0", "m1"] } }, machines: three, held: noFactoryBuild }, "foundry");
      expect(gateless()).toBeUndefined();
      choose("foundry", "Build workflow", "quick-build");
      expect(lacking()).toBeUndefined();
      expect(gateless()).toBe("No factory-build on other. A gate that runs its checks on a machine still needs it.");
      expect(within(screen.getByTestId("builder-gate")).getByRole("link", { name: "other" }).getAttribute("href")).toBe("/settings/machines/m1");
    });

    it("says nothing about gates when each machine has factory-build", async () => {
      await show({ factory: both, machines: [three[0]], held: skills }, "foundry");
      choose("foundry", "Build workflow", "quick-build");
      expect(screen.queryByTestId("builder-gate")).toBeNull();
    });

    it("is reviewed and sent alone, and an empty one puts factory-build back", async () => {
      const own = { ...both, p2: { ...both.p2, builder: "quick-build" } };
      const { calls } = fakeDaemon({}, json(200, { factory: both.p2 }));
      await show({ factory: own, machines: three, held: skills }, "foundry");
      choose("foundry", "Build workflow", "");
      expect(bar()!.textContent).toContain("Save 1 change");
      fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).toEqual({ on: true, paused: false, logins: ["ops"], builder: "" });
    });

    it("is not sent when another setting is saved", async () => {
      const own = { ...both, p2: { ...both.p2, builder: "quick-build" } };
      const { calls } = fakeDaemon({}, json(200, { factory: own.p2 }));
      await show({ factory: own, machines: three, held: skills }, "foundry");
      choose("foundry", "Priority", "high");
      fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).not.toHaveProperty("builder");
    });

    it("shows the daemon's refusal in its own row", async () => {
      fakeDaemon({}, json(422, { error: "Waits for old-mac to update.", field: "builder" }));
      await show({ factory: both, machines: three, held: skills }, "foundry");
      choose("foundry", "Build workflow", "quick-build");
      fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
      expect(await within(settingRow("foundry", "Build workflow")).findByText(/Waits for old-mac to update\./)).toBeDefined();
    });

    it("is not counted as an override, as it has no value for all projects", async () => {
      await show({ factory: both, machines: three, held: skills }, "foundry");
      const line = () => within(block("foundry")).getByText(/inherited settings?$/).textContent;
      const before = line();
      choose("foundry", "Build workflow", "quick-build");
      expect(line()).toBe(before);
    });
  });

  describe("asking the council before the Director answers", () => {
    const first = (council_first: boolean) => ({ ...both, p2: { ...both.p2, council_first } });
    const panel = () => within(block("foundry")).getByTestId("council-first");
    const power = () => within(panel()).getByRole<HTMLInputElement>("switch", { name: "Ask Council before answering for foundry" });
    const save = () => fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));

    const HELP = "Council checks the issue and this project’s files. If it can’t answer, the run waits for you.";
    const described = () =>
      power()
        .getAttribute("aria-describedby")
        ?.split(" ")
        .map((id) => document.getElementById(id)?.textContent)
        .join(" ");

    it("has its help read out with the switch", async () => {
      await show({ factory: both }, "foundry");
      expect(described()).toBe(HELP);
    });

    it("is off until a project turns it on, and says what it does", async () => {
      await show({ factory: both }, "foundry");
      expect(power().checked).toBe(false);
      expect(within(panel()).getByText("Ask Council before answering")).toBeDefined();
      expect(within(panel()).getByText("Council checks the issue and this project’s files. If it can’t answer, the run waits for you.")).toBeDefined();
    });

    it("is not on the page that lists every project", async () => {
      await show({ factory: first(true) });
      expect(screen.queryByTestId("council-first")).toBeNull();
    });

    it("is sent alone when turned on", async () => {
      const { calls } = fakeDaemon({}, json(200, { factory: first(true).p2 }));
      await show({ factory: both }, "foundry");
      fireEvent.click(power());
      expect(within(bar()!).getByText(/foundry ask Council before answering/)).toBeDefined();
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).toEqual({ on: true, paused: false, logins: ["ops"], council_first: true });
      await waitFor(() => expect(bar()).toBeNull());
      expect(power().checked).toBe(true);
    });

    it("is sent as false when turned off", async () => {
      const { calls } = fakeDaemon({}, json(200, { factory: both.p2 }));
      await show({ factory: first(true) }, "foundry");
      expect(power().checked).toBe(true);
      fireEvent.click(power());
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).toEqual({ on: true, paused: false, logins: ["ops"], council_first: false });
    });

    it("is not sent when another setting is saved", async () => {
      const { calls } = fakeDaemon({}, json(200, { factory: first(true).p2 }));
      await show({ factory: first(true) }, "foundry");
      choose("foundry", "Priority", "high");
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).not.toHaveProperty("council_first");
    });

    it("has no default for all projects, so it is no override", async () => {
      await show({ factory: both }, "foundry");
      const line = () => within(block("foundry")).getByText(/inherited settings?$/).textContent;
      const before = line();
      fireEvent.click(power());
      expect(line()).toBe(before);
    });

    it("shows the daemon's refusal in its own panel", async () => {
      fakeDaemon({}, json(422, { error: "old-mac runs a Foundry too old for this; update it", field: "council_first" }));
      await show({ factory: both }, "foundry");
      fireEvent.click(power());
      save();
      expect(await within(panel()).findByText(/old-mac runs a Foundry too old/)).toBeDefined();
    });

    it("cannot be changed while the acting coordinator is too old for it", async () => {
      await behind(COUNCIL_FIRST_SINCE - 1, "foundry", undefined, first(true));
      await waitFor(() => expect(within(panel()).getByText(`Ask Council before answering can be edited once the acting coordinator speaks protocol ${COUNCIL_FIRST_SINCE}`)).toBeDefined());
      expect([power().checked, power().disabled]).toEqual([true, true]);
      expect(described()).toBe(`${HELP} Ask Council before answering can be edited once the acting coordinator speaks protocol ${COUNCIL_FIRST_SINCE}`);
    });
  });

  describe("a project's council review", () => {
    const row = () => settingRow("foundry", "Council review");
    const ownGate = (council_gate: CouncilGate) => ({ ...both, p2: { ...both.p2, council_gate } });
    const inFile = (review: object) => ({ "GET /api/projects/p2/factory-config": () => json(200, { text: "", head: "", branch: "main", errors: [], ...review }) });
    const save = () => fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
    const showRead = async (given: Given) => {
      if (!vi.isMockFunction(globalThis.fetch)) fakeDaemon(inFile({}));
      await show(given, "foundry");
      await waitFor(() => expect(within(row()).queryByText("Checking .dw/config.yml…")).toBeNull());
    };
    const unread = "Foundry could not read .dw/config.yml, which may set this.";
    const counts = () => within(block("foundry")).getByText(/inherited settings?$/).textContent;
    const checking = "Checking .dw/config.yml…";
    const override = () => within(row()).getByRole<HTMLButtonElement>("button", { name: "Override Council review" });
    const useDefault = () => within(row()).getByRole<HTMLButtonElement>("button", { name: "Use default for Council review" });
    const reset = () => within(block("foundry")).getByRole<HTMLButtonElement>("button", { name: "Reset all to defaults" });
    const settle = () => act(() => new Promise((settled) => setTimeout(settled, 0)));
    const fileRead = () => waitFor(() => expect(within(row()).queryByText(checking)).toBeNull());

    it("sits under Effort and follows the value for all projects", async () => {
      await showRead({ factory: both, council: "advises" });
      expect(row().previousElementSibling).toBe(settingRow("foundry", "Effort"));
      expect(within(row()).getByText("Advises")).toBeDefined();
      expect(within(row()).getByText("Inherited")).toBeDefined();
      expect(control("foundry", "Council review")).toBeNull();
    });

    it("is off for all projects until the council's page says otherwise", async () => {
      await showRead({ factory: both });
      expect(within(row()).getByText("Off")).toBeDefined();
    });

    it("starts an override at the value for all projects, and sends it alone", async () => {
      const { calls } = fakeDaemon(inFile({}), json(200, { factory: ownGate("advises").p2 }));
      await showRead({ factory: both, council: "advises" });
      press("foundry", "Council review", "Override");
      const pick = control("foundry", "Council review")!;
      expect(pick.value).toBe("advises");
      expect(Array.from(pick.options).map((o) => [o.value, o.label])).toEqual([
        ["off", "Off"],
        ["advises", "Advises"],
      ]);
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).toEqual({ on: true, paused: false, logins: ["ops"], council_gate: "advises" });
    });

    it("keeps a value equal to the default as the project's own", async () => {
      await showRead({ factory: ownGate("advises"), council: "advises" });
      expect(control("foundry", "Council review")!.value).toBe("advises");
      expect(within(row()).queryByText("Inherited")).toBeNull();
    });

    it("is sent empty when the project goes back to the default", async () => {
      const { calls } = fakeDaemon(inFile({}), json(200, { factory: both.p2 }));
      await showRead({ factory: ownGate("off"), council: "advises" });
      press("foundry", "Council review", "Use default");
      expect(within(row()).getByText("Inherited")).toBeDefined();
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).toEqual({ on: true, paused: false, logins: ["ops"], council_gate: "" });
    });

    it("shows a project's own Decides, which the select does not offer, and does not send it with another setting", async () => {
      const { calls } = fakeDaemon(inFile({}), json(200, { factory: ownGate("decides").p2 }));
      await showRead({ factory: ownGate("decides") });
      const pick = control("foundry", "Council review")!;
      expect(pick.value).toBe("decides");
      expect(pick.selectedOptions[0].label).toBe("Decides");
      choose("foundry", "Priority", "high");
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).not.toHaveProperty("council_gate");
    });

    it("is not sent when another setting is saved", async () => {
      const { calls } = fakeDaemon(inFile({}), json(200, { factory: ownGate("off").p2 }));
      await showRead({ factory: ownGate("off") });
      choose("foundry", "Priority", "high");
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).not.toHaveProperty("council_gate");
    });

    it("counts as an override, and resets with the others", async () => {
      await showRead({ factory: both });
      const before = Number(counts()!.match(/^\d+/)![0]);
      press("foundry", "Council review", "Override");
      expect(counts()).toMatch(new RegExp(`^${before + 1} override`));
      fireEvent.click(within(block("foundry")).getByRole("button", { name: "Reset all to defaults" }));
      expect(within(row()).getByText("Inherited")).toBeDefined();
    });

    it("shows the daemon's refusal in its own row", async () => {
      fakeDaemon(inFile({}), json(422, { error: "The council cannot answer questions: it needs two members.", field: "council_gate" }));
      await showRead({ factory: both });
      press("foundry", "Council review", "Override");
      choose("foundry", "Council review", "advises");
      save();
      expect(await within(row()).findByText(/it needs two members\./)).toBeDefined();
    });

    it("holds Reset all to defaults while the acting coordinator is too old for the project's own value", async () => {
      await behind(COUNCIL_GATE_SINCE - 1, "foundry", undefined, ownGate("off"));
      await waitFor(() => expect(within(row()).getByText(/council's gate/)).toBeDefined());
      await fileRead();
      expect(within(row()).queryByText(unread)).toBeNull();
      const back = within(row()).getByRole<HTMLButtonElement>("button", { name: /^Use default/ });
      expect([reset().disabled, back.disabled, control("foundry", "Council review")!.disabled]).toEqual([true, true, true]);
      fireEvent.click(reset());
      expect(bar()).toBeNull();
      expect(control("foundry", "Council review")!.value).toBe("off");
    });

    it("says why a saved value the file replaces cannot be cleared while the acting coordinator is too old for it", async () => {
      await behind(COUNCIL_GATE_SINCE - 1, "foundry", undefined, ownGate("off"), inFile({ review: "council", review_set: true }));
      await within(row()).findByText("Set in .dw/config.yml");
      expect(within(row()).getByText("The Off saved here is not used. Use default clears it.")).toBeDefined();
      expect(within(row()).getByText(/council's gate/)).toBeDefined();
      expect(useDefault().disabled).toBe(true);
      expect(reset().disabled).toBe(true);
      fireEvent.click(useDefault());
      fireEvent.click(reset());
      expect(bar()).toBeNull();
    });

    it("gives no reason for a lock when only the file sets the value and the acting coordinator is too old for it", async () => {
      await behind(COUNCIL_GATE_SINCE - 1, "foundry", undefined, both, inFile({ review: "council", review_set: true }));
      await within(row()).findByText("Set in .dw/config.yml");
      expect(within(row()).queryByText(/saved here is not used/)).toBeNull();
      expect(within(row()).queryByText(/council's gate/)).toBeNull();
    });

    it("cannot be changed while the acting coordinator is too old for it", async () => {
      await behind(COUNCIL_GATE_SINCE - 1, "foundry");
      await fileRead();
      expect(within(row()).queryByText(unread)).toBeNull();
      expect(within(row()).getByText("Inherited")).toBeDefined();
      expect(override().disabled).toBe(true);
      expect(within(row()).getByText(/council's gate/)).toBeDefined();
    });

    it.each([
      ["council", "Decides"],
      ["shadow", "Advises"],
      ["review-gate", "Off"],
      ["off", "No review"],
    ])("shows a file's %s as %s, with no button", async (review, label) => {
      fakeDaemon(inFile({ review, review_set: true }));
      await show({ factory: both, council: "advises" }, "foundry");
      const source = await within(row()).findByText("Set in .dw/config.yml");
      expect(source.previousElementSibling!.textContent).toBe(label);
      expect(within(row()).queryByRole("button")).toBeNull();
      expect(within(row()).queryByRole("combobox")).toBeNull();
    });

    it("says when a project has no review for the council to join", async () => {
      fakeDaemon(inFile({ review: "off" }));
      await show({ factory: both, council: "advises" }, "foundry");
      expect(await within(row()).findByText("This project has no review.")).toBeDefined();
    });

    it("says the file could not be read, and not that it sets nothing", async () => {
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => json(502, { error: "GitHub did not answer" }) });
      await show({ factory: both, council: "advises" }, "foundry");
      expect(await within(row()).findByText(unread)).toBeDefined();
      expect(within(row()).queryByText("Inherited")).toBeNull();
      expect(within(row()).getByRole<HTMLButtonElement>("button", { name: "Override Council review" }).disabled).toBe(true);
    });

    it("keeps a project's own value in sight, and locked, when the file could not be read", async () => {
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => json(502, { error: "GitHub did not answer" }) });
      await show({ factory: ownGate("off"), council: "advises" }, "foundry");
      expect(await within(row()).findByText(unread)).toBeDefined();
      expect(control("foundry", "Council review")!.value).toBe("off");
      expect(control("foundry", "Council review")!.disabled).toBe(true);
    });

    it("waits for the file before it offers a change", async () => {
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => new Promise<Response>(() => {}) });
      await show({ factory: both, council: "advises" }, "foundry");
      expect(within(row()).getByText("Checking .dw/config.yml…")).toBeDefined();
      expect(within(row()).queryByText("Inherited")).toBeNull();
      expect(within(row()).getByRole<HTMLButtonElement>("button", { name: "Override Council review" }).disabled).toBe(true);
    });

    it("holds Reset all to defaults over the project's own value while the file is unread", async () => {
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => json(502, { error: "GitHub did not answer" }) });
      await show({ factory: ownGate("off"), council: "advises" }, "foundry");
      expect(reset().disabled).toBe(true);
      await within(row()).findByText(unread);
      expect(reset().disabled).toBe(true);
      fireEvent.click(reset());
      expect(bar()).toBeNull();
      expect(control("foundry", "Council review")!.value).toBe("off");
    });

    it("counts and names a saved value the file replaces, and clears it with Reset all to defaults", async () => {
      const { calls } = fakeDaemon(inFile({ review: "council", review_set: true }), json(200, { factory: both.p2 }));
      await show({ factory: ownGate("off"), council: "advises" }, "foundry");
      await within(row()).findByText("Set in .dw/config.yml");
      const replaced = "The Off saved here is not used. Use default clears it.";
      expect(within(row()).getByText("Decides")).toBeDefined();
      expect(within(row()).getByText(replaced)).toBeDefined();
      const before = Number.parseInt(counts()!);
      expect(before).toBeGreaterThan(0);
      fireEvent.click(reset());
      expect(Number.parseInt(counts()!)).toBe(0);
      expect(within(row()).queryByText(replaced)).toBeNull();
      expect(within(row()).getByText("Decides")).toBeDefined();
      fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
      await waitFor(() => expect(posts(calls).at(-1)?.body).toMatchObject({ council_gate: "" }));
    });

    it("clears only the saved value the file replaces with Use default, and keeps the other overrides", async () => {
      const own = { ...ownGate("off").p2, priority: "high" as const };
      const { calls } = fakeDaemon(inFile({ review: "council", review_set: true }), json(200, { factory: { ...both.p2, priority: "high" } }));
      await show({ factory: { ...both, p2: own }, council: "advises" }, "foundry");
      await within(row()).findByText("Set in .dw/config.yml");
      const before = Number.parseInt(counts()!);
      const priority = control("foundry", "Priority")!.value;
      useDefault().focus();
      fireEvent.click(useDefault());
      expect(Number.parseInt(counts()!)).toBe(before - 1);
      expect(control("foundry", "Priority")!.value).toBe(priority);
      expect(within(row()).queryByText(/saved here is not used/)).toBeNull();
      expect(within(row()).getByText("Decides")).toBeDefined();
      expect(within(row()).queryByRole("button")).toBeNull();
      expect(row().contains(document.activeElement)).toBe(true);
      save();
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).toEqual({ on: true, paused: false, logins: ["ops"], council_gate: "" });
    });

    it("says nothing is saved here when only the file sets the value", async () => {
      fakeDaemon(inFile({ review: "council", review_set: true }));
      await show({ factory: both, council: "advises" }, "foundry");
      await within(row()).findByText("Set in .dw/config.yml");
      expect(within(row()).queryByText(/saved here/)).toBeNull();
    });

    it("says why the file could not be read, and reads it again on Try again", async () => {
      const reason = "foundry has no factory login, so its factory config cannot be read or changed: add one in its factory settings";
      let login = false;
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => (login ? json(200, { text: "", head: "", branch: "main", errors: [] }) : json(409, { error: reason })) });
      await show({ factory: both, council: "advises" }, "foundry");
      expect(await within(row()).findByText(reason)).toBeDefined();
      expect(override().disabled).toBe(true);
      login = true;
      fireEvent.click(within(row()).getByRole("button", { name: "Try again" }));
      expect(await within(row()).findByText("Inherited")).toBeDefined();
      expect(within(row()).queryByText(reason)).toBeNull();
      expect(override().disabled).toBe(false);
    });

    it("does not call the value inherited, or let it change, while the file does not load", async () => {
      fakeDaemon(inFile({ text: "factory: [", errors: [{ message: "did not find expected node content" }] }));
      await show({ factory: both, council: "advises" }, "foundry");
      expect(await within(row()).findByText(".dw/config.yml does not load, so Foundry cannot tell whether it sets this.")).toBeDefined();
      expect(within(row()).queryByText("Inherited")).toBeNull();
      expect(override().disabled).toBe(true);
    });

    const heldReads = () => {
      const answers: ((reply: Response) => void)[] = [];
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => new Promise<Response>((answer) => answers.push(answer)) });
      const reply = async (nth: number, status: number, body: object) => {
        await waitFor(() => expect(answers).toHaveLength(nth));
        await act(async () => answers[nth - 1](json(status, body)));
      };
      return { answers, reply };
    };
    const config = { text: "", head: "", branch: "main", errors: [] };
    const tryAgain = () => within(row()).findByRole("button", { name: "Try again" });
    const statuses = () => within(row()).getAllByRole("status").map((region) => region.textContent).join("");

    it("reads a file that does not load again on Try again, and says so while it does", async () => {
      const { answers, reply } = heldReads();
      await show({ factory: both, council: "advises" }, "foundry");
      await reply(1, 200, { ...config, text: "factory: [", errors: [{ message: "did not find expected node content" }] });
      const again = await tryAgain();
      expect(statuses()).toBe(".dw/config.yml does not load, so Foundry cannot tell whether it sets this.");
      again.focus();
      fireEvent.click(again);
      await within(row()).findByText(checking);
      expect(statuses()).toBe(checking);
      expect(document.activeElement).toBe(again);
      expect(again.getAttribute("aria-disabled")).toBe("true");
      expect(override().disabled).toBe(true);
      await reply(2, 200, config);
      expect(await within(row()).findByText("Inherited")).toBeDefined();
      expect(override().disabled).toBe(false);
      expect(answers).toHaveLength(2);
    });

    it.each([
      ["does not set the value", {}, "Foundry read .dw/config.yml. It does not set this."],
      ["sets the value", { review: "shadow", review_set: true }, "Foundry read .dw/config.yml. It sets this."],
    ])("moves the focus to the row and announces the result when Try again finds the file %s", async (_, review, result) => {
      const { reply } = heldReads();
      await show({ factory: both, council: "advises" }, "foundry");
      const region = within(row()).getAllByRole("status")[0];
      await reply(1, 502, { error: "GitHub did not answer" });
      const again = await tryAgain();
      again.focus();
      fireEvent.click(again);
      await reply(2, 200, { ...config, ...review });
      await waitFor(() => expect(within(row()).queryByRole("button", { name: "Try again" })).toBeNull());
      expect(document.activeElement).toBe(row());
      expect(within(row()).getByRole("status")).toBe(region);
      expect(region.textContent).toBe(result);
    });

    it("keeps one project's Try again out of the next project, which is not on GitHub", async () => {
      const { reply } = heldReads();
      await show({ factory: both, council: "advises" }, "foundry");
      await reply(1, 502, { error: "GitHub did not answer" });
      fireEvent.click(await tryAgain());
      await reply(2, 200, config);
      await waitFor(() => expect(statuses()).toBe("Foundry read .dw/config.yml. It does not set this."));
      await go("demo");
      expect(within(settingRow("demo", "Council review")).getByRole("status").textContent).toBe("");
    });

    it("keeps one project's Try again out of the next project's first read", async () => {
      const answers: ((reply: Response) => void)[] = [];
      fakeDaemon({
        "GET /api/projects/p2/factory-config": () => json(502, { error: "GitHub did not answer" }),
        "GET /api/projects/p1/factory-config": () => new Promise<Response>((answer) => answers.push(answer)),
      });
      const projects: Project[] = [{ id: "p1", name: "demo", repo: "https://github.com/o/demo.git" }, { id: "p2", name: "foundry", repo: "https://github.com/o/foundry.git" }];
      await show({ projects, factory: both, council: "advises" }, "foundry");
      fireEvent.click(await tryAgain());
      await go("demo");
      const next = () => settingRow("demo", "Council review");
      await within(next()).findByText(checking);
      await waitFor(() => expect(answers).toHaveLength(1));
      (document.activeElement as HTMLElement).blur();
      expect(document.activeElement).toBe(document.body);
      await act(async () => answers[0](json(200, config)));
      await within(next()).findByText("Inherited");
      expect(within(next()).getByRole("status").textContent).toBe("");
      expect(document.activeElement).toBe(document.body);
    });

    it("leaves the focus where the person moved it while Try again reads", async () => {
      const { reply } = heldReads();
      await show({ factory: both, council: "advises" }, "foundry");
      await reply(1, 502, { error: "GitHub did not answer" });
      const again = await tryAgain();
      again.focus();
      fireEvent.click(again);
      const priority = control("foundry", "Priority") ?? within(settingRow("foundry", "Priority")).getByRole("button");
      priority.focus();
      await reply(2, 200, config);
      await within(row()).findByText("Inherited");
      expect(document.activeElement).toBe(priority);
    });

    it("announces nothing, and leaves the focus alone, when the first read succeeds", async () => {
      await showRead({ factory: both, council: "advises" });
      expect(statuses()).toBe("");
      expect(row().contains(document.activeElement)).toBe(false);
    });

    it("follows the default in a repository with no file", async () => {
      fakeDaemon(inFile({ text: "", errors: [{ message: ".dw/config.yml does not exist" }] }));
      await showRead({ factory: both, council: "advises" });
      expect(within(row()).getByText("Inherited")).toBeDefined();
      expect(override().disabled).toBe(false);
    });

    it("can be changed at once in a project that is not on GitHub, and asks for no file", async () => {
      const daemon = fakeDaemon({ "GET /api/projects/p1/factory-config": () => json(409, { error: "demo is not on GitHub" }) });
      await show({ factory: both, council: "advises" }, "demo");
      await settle();
      const own = settingRow("demo", "Council review");
      expect(within(own).getByText("Inherited")).toBeDefined();
      expect(within(own).queryByText(checking)).toBeNull();
      press("demo", "Council review", "Override");
      expect(control("demo", "Council review")!.value).toBe("advises");
      expect(daemon.reads.filter((c) => c.url.includes("factory-config"))).toEqual([]);
    });

    it("announces each read and its failure, and keeps the focus on Try again while it reads again", async () => {
      const answers: ((reply: Response) => void)[] = [];
      fakeDaemon({ "GET /api/projects/p2/factory-config": () => new Promise<Response>((answer) => answers.push(answer)) });
      const reply = (status: number, body: object) => act(async () => answers.at(-1)!(json(status, body)));
      await show({ factory: both, council: "advises" }, "foundry");
      expect(within(row()).queryByRole("button", { name: "Try again" })).toBeNull();
      const region = within(row()).getByText(checking).closest<HTMLElement>("[role=status]")!;
      const said = () => region.textContent;
      await waitFor(() => expect(answers).toHaveLength(1));
      await reply(502, { error: "GitHub did not answer" });
      await within(row()).findByText(unread);
      expect(said()).toBe(`${unread}GitHub did not answer`);
      const again = within(row()).getByRole("button", { name: "Try again" });
      again.focus();
      fireEvent.click(again);
      await within(row()).findByText(checking);
      await waitFor(() => expect(answers).toHaveLength(2));
      expect(said()).toBe(checking);
      expect(document.activeElement).toBe(again);
      expect(again.getAttribute("aria-disabled")).toBe("true");
      fireEvent.click(again);
      await reply(502, { error: "GitHub is still away" });
      await within(row()).findByText(unread);
      expect(said()).toBe(`${unread}GitHub is still away`);
      expect(within(row()).getAllByRole("status")).toContain(region);
      expect(answers).toHaveLength(2);
      expect(document.activeElement).toBe(again);
      expect(again.getAttribute("aria-disabled")).toBeNull();
    });

    it("still says the file sets the value when a later read of it fails", async () => {
      let answers = true;
      const daemon = fakeDaemon({
        "GET /api/projects/p2/factory-config": () => (answers ? json(200, { text: "", head: "", branch: "main", errors: [], review: "shadow", review_set: true }) : json(502, { error: "GitHub did not answer" })),
      });
      const { client } = await show({ factory: ownGate("off"), council: "advises" }, "foundry");
      await within(row()).findByText("Set in .dw/config.yml");
      const before = counts();
      answers = false;
      const asked = daemon.reads.length;
      await act(() => client.refetchQueries({ queryKey: ["factory-config", "p2"] }));
      await settle();
      expect(daemon.reads.length).toBeGreaterThan(asked);
      expect(within(row()).getByText("Set in .dw/config.yml")).toBeDefined();
      expect(within(row()).queryByText(unread)).toBeNull();
      expect(counts()).toBe(before);
    });

    it("stays locked while the browser is offline and the file has not been read", async () => {
      fakeDaemon(inFile({}));
      onlineManager.setOnline(false);
      try {
        await show({ factory: both, council: "advises" }, "foundry");
        expect(within(row()).getByText(checking)).toBeDefined();
        expect(within(row()).queryByText("Inherited")).toBeNull();
        expect(override().disabled).toBe(true);
      } finally {
        act(() => onlineManager.setOnline(true));
      }
      expect(await within(row()).findByText("Inherited")).toBeDefined();
      expect(override().disabled).toBe(false);
    });

    it("says nothing about the file when the file leaves the value to the page", async () => {
      fakeDaemon(inFile({ review: "shadow" }));
      await show({ factory: both, council: "advises" }, "foundry");
      await waitFor(() => expect(within(row()).queryByRole("button", { name: "Override Council review" })).not.toBeNull());
      expect(within(row()).queryByText("Set in .dw/config.yml")).toBeNull();
      expect(within(row()).queryByText("This project has no review.")).toBeNull();
    });
  });

  it("disables the allowed machines with the reason beside them, and a tick sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1, "demo");
    const group = within(block("demo")).getByRole("group", { name: "Allowed machines for demo" });
    const boxes = within(group).getAllByRole("checkbox") as HTMLInputElement[];
    expect(boxes.length).toBeGreaterThan(0);
    expect(boxes.every((box) => box.disabled)).toBe(true);
    expect(within(group.closest<HTMLElement>("[data-row]")!).getByText(factoryReason)).toBeDefined();
    fireEvent.click(boxes[0]!);
    expect(bar()).toBeNull();
    expect(posts(calls)).toEqual([]);
  });

  async function shifting(since: number, open: string | undefined, fleet?: typeof seeded) {
    const calls = mockFetch();
    let lower: () => void = () => {};
    function Shifting() {
      const [coordinator, setCoordinator] = useState(since);
      useEffect(() => {
        lower = () => setCoordinator(since - 1);
      }, []);
      return (
        <FactoryContext.Provider value={fleet ? following : both}>
          <SettingsProjects {...pageProps({ state: lockedState(coordinator, fleet), machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
        </FactoryContext.Provider>
      );
    }
    await renderApp(<Shifting />);
    if (open) await go(open);
    return { calls, lower: () => act(() => lower()) };
  }
  const saveAfterLock = async () => {
    fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  };

  it("refuses Save of a factory edit made before the acting coordinator turned too old, and sends nothing", async () => {
    const { calls, lower } = await shifting(MIN_PROTOCOL, "demo");
    type("Director login for demo", "director-bot");
    choose("demo", "Priority", "high");
    expect(bar()).not.toBeNull();
    lower();
    expect(input("Director login for demo").disabled).toBe(true);
    expect(control("demo", "Priority")!.disabled).toBe(true);
    await saveAfterLock();
    expect(posts(calls)).toEqual([]);
    expect(screen.getAllByText(factoryReason).length).toBeGreaterThan(1);
  });

  describe("once the fleet has its project defaults", () => {
    const defaultsReason = `A default for every project can be edited once the acting coordinator speaks protocol ${PROJECT_DEFAULTS_SINCE}`;
    const modelReason = `A project's own model or effort can be edited once the acting coordinator speaks protocol ${PROJECT_MODEL_SINCE}`;

    it("disables Override and Use default on the login, Factory and Priority with the reason while the coordinator is older", async () => {
      const calls = await behind(PROJECT_DEFAULTS_SINCE - 1, "demo", seeded);
      for (const [name, button] of [
        ["demo", /^Override /],
        ["foundry", /^Use default for /],
      ] as const) {
        await toList();
        await go(name);
        for (const setting of ["GitHub login", "Factory", "Priority"]) {
          const pressed = within(settingRow(name, setting)).getByRole<HTMLButtonElement>("button", { name: button });
          expect(pressed.disabled, `${name} ${setting}`).toBe(true);
          fireEvent.click(pressed);
        }
        expect(within(block(name)).getByText(defaultsReason)).toBeDefined();
      }
      expect(bar()).toBeNull();
      expect(posts(calls)).toEqual([]);
    });

    it("saves a setting that is not locked without naming what the project follows, which an older coordinator refuses", async () => {
      const calls = await behind(PROJECT_DEFAULTS_SINCE - 1, "demo", seeded);
      type("Director login for demo", "director-bot");
      fireEvent.click(within(bar()!).getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].body).toEqual({ on: true, paused: false, logins: ["bot"], director: "director-bot" });
    });

    it.each([
      ["a default", PROJECT_DEFAULTS_SINCE, undefined, () => fireEvent.change(screen.getByLabelText("Priority for all projects"), { target: { value: "low" } }), defaultsReason],
      ["an override", PROJECT_DEFAULTS_SINCE, "demo", () => press("demo", "Priority", "Override"), defaultsReason],
      ["a project's own effort", PROJECT_MODEL_SINCE, "demo", () => press("demo", "Effort", "Override"), modelReason],
    ] as const)("refuses Save of %s made before the acting coordinator turned too old, and sends nothing", async (_, since, open, draft, reason) => {
      const { calls, lower } = await shifting(since, open, seeded);
      draft();
      expect(bar()).not.toBeNull();
      lower();
      await saveAfterLock();
      expect(posts(calls)).toEqual([]);
      expect(within(bar()!).getByText(new RegExp(reason))).toBeDefined();
    });
  });

  it("refuses Save of a Vims edit made before the acting coordinator turned too old, and sends nothing", async () => {
    const { calls, lower } = await shifting(MIN_PROTOCOL, "foundry");
    type("Vims template for foundry", "other");
    expect(bar()).not.toBeNull();
    lower();
    expect(input("Vims template for foundry").disabled).toBe(true);
    await saveAfterLock();
    expect(posts(calls)).toEqual([]);
    expect(screen.getAllByText(hostReason).length).toBeGreaterThan(3);
  });

  it("leaves the Director login editable while the factory family is, so its own protocol gate stays a refusal at Save", async () => {
    await behind(MIN_PROTOCOL, "demo");
    expect(input("Director login for demo").disabled).toBe(false);
    type("Director login for demo", "director-bot");
    expect(bar()).not.toBeNull();
  });
});

describe("SettingsProjects: the shared switch", () => {
  const track = (el: HTMLElement) => el.parentElement!.querySelector<HTMLElement>("[data-switch-track]")!;

  it("draws Overflow to Vims with the shared switch under its name as it is on main", async () => {
    const hostOn: ProjectHost = { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl" };
    await show({ factory: { p1: off, p2: off }, vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 }, projectHost: { p2: hostOn } }, "foundry");
    const overflow = within(block("foundry")).getByRole("switch", { name: "Overflow to Vims for foundry" }) as HTMLInputElement;
    expect(overflow.tagName).toBe("INPUT");
    expect(overflow.checked).toBe(true);
    expect(track(overflow).hasAttribute("data-checked")).toBe(true);
    expect(track(overflow).className).toContain("--set-");
    expect(within(block("foundry")).getByLabelText("Overflow to Vims")).toBe(overflow);
  });
});

describe("the shared draft", () => {
  const vims: VimsHost = { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 };
  const hostOn: ProjectHost = { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl" };
  const fleetOn: ProjectFactory = { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" };
  const landed = (login: string) => json(200, { factory: { on: true, logins: [login], login, paused: false } });
  const refused = () => json(409, { error: "the edit breaks a project rule: no such template", field: "template" });
  const templateRow = () => within(block("foundry")).getByLabelText("Vims template for foundry").closest("[data-row]") as HTMLElement;

  it("leaves only the refused template in the bar after the factory edit lands, and keeps a login typed while the save is on its way", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const calls = mockFetch(landed("robot"), refused(), later as unknown as Response, refused());
    await show({ factory: { p1: off, p2: fleetOn }, vims, projectHost: { p2: hostOn } }, "foundry");

    choose("foundry", "GitHub login", "robot");
    type("Vims template for foundry", "tpl2");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(templateRow()).getByText(/no such template/)).toBeDefined());
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/factory", "/api/projects/p2/host"]);
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("foundry vims template");
    expect(bar()?.textContent).not.toContain("foundry GitHub login");
    expect(loginOf("foundry")).toBe("robot");
    expect(input("Vims template for foundry").value).toBe("tpl2");

    choose("foundry", "GitHub login", "robot2");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(3));
    choose("foundry", "GitHub login", "robot3");
    await act(async () => answer(landed("robot2")));

    await waitFor(() => expect(within(templateRow()).getByText(/no such template/)).toBeDefined());
    expect(posts(calls)).toHaveLength(4);
    expect(bar()?.textContent).toContain("2 changes");
    expect(bar()?.textContent).toContain("robot2 → robot3");
    expect(bar()?.textContent).toContain("foundry vims template");
    expect(loginOf("foundry")).toBe("robot3");
    expect(input("Vims template for foundry").value).toBe("tpl2");
  });

  it("keeps a login typed back to the saved value while the save is on its way, once the sent login lands", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const calls = mockFetch(later as unknown as Response);
    await show({ factory: { p1: off, p2: fleetOn } }, "foundry");

    choose("foundry", "GitHub login", "robot");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    choose("foundry", "GitHub login", "ops");
    await act(async () => answer(landed("robot")));

    await waitFor(() => expect(bar()?.textContent).toContain("robot → ops"));
    expect(bar()?.textContent).toContain("1 change");
    expect(loginOf("foundry")).toBe("ops");
    expect(posts(calls)).toHaveLength(1);
  });

  it("drops a login typed back to the saved value while the save is on its way, once the sent login is refused", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const calls = mockFetch(later as unknown as Response);
    await show({ factory: { p1: off, p2: fleetOn } }, "foundry");

    choose("foundry", "GitHub login", "robot");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    choose("foundry", "GitHub login", "ops");
    await act(async () => answer(json(409, { error: "the edit breaks a project rule: no such login", field: "logins" })));

    await waitFor(() => expect(bar()).toBeNull());
    expect(loginOf("foundry")).toBe("ops");
    expect(posts(calls)).toHaveLength(1);

    act(() => setGiven({ factory: { p1: off, p2: { ...fleetOn, logins: ["elsewhere"], login: "elsewhere" } } }));
    expect(loginOf("foundry")).toBe("elsewhere");
    expect(bar()).toBeNull();
  });
});

describe("SettingsProjects: runs that have not ended", () => {
  const vims: VimsHost = { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 };
  const vimsOff: ProjectHost = { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" };
  const machines = [machine("m1", "studio"), machine("m2", "laptop"), machine("m3", "desk")];
  const review = liveRun({ run: "O__foundry__915__1", step: "pr-open", machine: "m1", pr_url: "https://github.com/O/foundry/pull/916" });
  const building = liveRun({ run: "O__foundry__2340__1", step: "building", machine: "m2" });
  const stuck = heldUp({ run: "O__foundry__5__1", kind: "stuck", machine: "m3" });
  const ended = heldUp({ run: "O__foundry__7__2", kind: "stuck", machine: "m3", pr_url: "https://github.com/O/foundry/pull/70" });
  const status = (over: Partial<FactoryStatus> = {}) => ({ p2: { ...factoryStatus("p2", {}).p2, runs: [review, building], held_up: [stuck, ended], ...over } });
  const named = [
    { run: "O__foundry__5__1", step: "stuck" },
    { run: "O__foundry__8__1", step: "claimed" },
    { run: "O__foundry__915__1", step: "pr-open" },
    { run: "O__foundry__2340__1", step: "building" },
  ];
  const reason = "cannot turn vims on while the project has fleet runs that have not ended: #5 (stuck), #8 (claimed), #915 (pr-open), #2340 (building)";
  const guidance = "A machine in the fleet runs an older Foundry, which cannot build one project on machines and Vims at once. Update every machine, then save again.";
  const p2cSteps = /In one save, set this project's Pause claims to Paused/;
  const showRuns = async (over: Given = {}) => {
    await show({ factory: { p1: off, p2: off }, vims, projectHost: { p2: vimsOff }, machines, statuses: status(), ...over }, "foundry");
  };
  const vimsRow = () => within(block("foundry")).getByLabelText("Overflow to Vims for foundry").closest("[data-row]") as HTMLElement;
  const runs = () => within(vimsRow()).queryByRole("list", { name: "Runs that have not ended" });
  const flipVims = () => fireEvent.click(within(block("foundry")).getByRole("switch", { name: "Overflow to Vims for foundry" }));
  const save = () => fireEvent.click(screen.getByRole("button", { name: /^Save/ }));
  const refused = (runs: unknown = named, why = reason) => json(409, { error: `the edit breaks a project rule: 3f2b7c1e-9a4d-4e2f-8b1a-0c5d6e7f8a9b ${why}`, field: "on", runs });

  it("lists the runs a refused turn-on names, in its order, each with its issue, step, machine and pull request, and says how to end them, with no Stop", async () => {
    mockFetch(refused());
    await showRuns();
    flipVims();
    save();
    await waitFor(() => expect(within(vimsRow()).getByText(`the edit breaks a project rule: ${reason}`)).toBeDefined());
    expect(vimsRow().textContent).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/);
    const items = within(runs()!).getAllByRole("listitem");
    expect(items).toHaveLength(4);
    const [held, claimed, open, built] = items.map((item) => within(item));
    expect(held.getByRole("link", { name: "#5" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/5");
    expect(items[0].textContent).toContain("stuck");
    expect(items[0].textContent).toContain("desk");
    expect(held.queryByRole("link", { name: /^PR #/ })).toBeNull();
    expect(claimed.getByRole("link", { name: "#8" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/8");
    expect(items[1].textContent).toBe("#8claimed");
    expect(open.getByRole("link", { name: "#915" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/915");
    expect(items[2].textContent).toContain("pr-open");
    expect(items[2].textContent).toContain("studio");
    expect(items[2].textContent).not.toContain("m1");
    expect(open.getByRole("link", { name: "PR #916" }).getAttribute("href")).toBe("https://github.com/O/foundry/pull/916");
    expect(built.getByRole("link", { name: "#2340" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/2340");
    expect(items[3].textContent).toContain("building");
    expect(items[3].textContent).toContain("laptop");
    expect(built.queryByRole("link", { name: /^PR #/ })).toBeNull();
    expect(within(runs()!).queryByRole("link", { name: "#7" })).toBeNull();
    expect(vimsRow().textContent).not.toContain("ends when");
    expect(within(vimsRow()).queryByRole("button", { name: /^Stop/ })).toBeNull();
    expect(within(vimsRow()).getByText(guidance)).toBeDefined();
    expect(vimsRow().textContent).not.toMatch(p2cSteps);
  });

  it("gives a held-up run the refusal names its pull request from the status", async () => {
    mockFetch(refused([{ run: "O__foundry__7__2", step: "stuck" }], "cannot turn vims on while the project has fleet runs that have not ended: #7 (stuck)"));
    await showRuns();
    flipVims();
    save();
    await waitFor(() => expect(runs()).not.toBeNull());
    const [item] = within(runs()!).getAllByRole("listitem");
    expect(within(item).getByRole("link", { name: "PR #70" }).getAttribute("href")).toBe("https://github.com/O/foundry/pull/70");
  });

  it("lists nothing and gives no guidance without a refusal, though the fleet switch is off and the status has runs", async () => {
    mockFetch();
    await showRuns();
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
  });

  it("lists nothing and gives no guidance below a refused turn-on whose answer names no runs", async () => {
    mockFetch(json(409, { error: "the edit breaks a project rule: 3f2b7c1e-9a4d-4e2f-8b1a-0c5d6e7f8a9b cannot turn vims on while the protocol of machine m1 is not known", field: "on" }));
    await showRuns();
    flipVims();
    save();
    await waitFor(() => expect(within(vimsRow()).getByText(/protocol of machine/)).toBeDefined());
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
  });

  it("lists a run whose id names no issue by its id, with its machine's name from the settings", async () => {
    mockFetch(refused([{ run: "legacy-a", step: "building" }], "cannot turn vims on while the project has fleet runs that have not ended"));
    await showRuns({ statuses: status({ runs: [liveRun({ run: "legacy-a", step: "building", machine: ME })], held_up: [] }) });
    flipVims();
    save();
    await waitFor(() => expect(runs()).not.toBeNull());
    const [item] = within(runs()!).getAllByRole("listitem");
    expect(within(item).getByText("legacy-a")).toBeDefined();
    expect(item.textContent).toContain("studio");
    expect(item.textContent).not.toContain(ME);
  });

  it("lists no runs and gives no guidance on a project already on Vims, nor below its refused turn-off", async () => {
    const vimsOn: ProjectHost = { ...vimsOff, on: true, login: "tomkaczocha" };
    const onVims = liveRun({ run: "O__foundry__50__1", step: "building", machine: "m1", host: { kind: "vims", workspace: "foundry-50", unreachable: false } });
    mockFetch(json(409, { error: "the edit breaks a project rule: 3f2b7c1e-9a4d-4e2f-8b1a-0c5d6e7f8a9b cannot turn vims off or change its templates while the project has a run that has not ended", field: "on" }));
    await showRuns({ projectHost: { p2: vimsOn }, statuses: status({ runs: [onVims], held_up: [] }) });
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
    flipVims();
    save();
    await waitFor(() => expect(within(vimsRow()).getByText(/cannot turn vims off/)).toBeDefined());
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
  });

  describe("the count of runs still finishing on Vims", () => {
    const onVims = (n: number) => liveRun({ run: `O__foundry__${n}__1`, step: "building", machine: "m1", host: { kind: "vims", workspace: `foundry-${n}`, unreachable: false } });

    it("says one run is still finishing on Vims while the switch reads Off", async () => {
      mockFetch();
      await showRuns({ statuses: status({ runs: [onVims(50), building], held_up: [] }) });
      expect(within(vimsRow()).getByText("1 run still finishing on Vims")).toBeDefined();
    });

    it("counts several runs on Vims", async () => {
      mockFetch();
      await showRuns({ projectHost: { p2: { ...vimsOff, on: true, paused: true } }, statuses: status({ runs: [onVims(50), onVims(51)], held_up: [] }) });
      expect(within(vimsRow()).getByText("2 runs still finishing on Vims")).toBeDefined();
    });

    it("counts no run on a host that is not Vims", async () => {
      mockFetch();
      const elsewhere = liveRun({ run: "O__foundry__60__1", step: "building", machine: "m1", host: { kind: "other" as HostKind, workspace: "foundry-60", unreachable: false } });
      await showRuns({ statuses: status({ runs: [onVims(50), elsewhere], held_up: [] }) });
      expect(within(vimsRow()).getByText("1 run still finishing on Vims")).toBeDefined();
    });

    it("says nothing while the switch reads On, nor for runs on the fleet", async () => {
      mockFetch();
      await showRuns({ projectHost: { p2: { ...vimsOff, on: true } }, statuses: status({ runs: [onVims(50)], held_up: [] }) });
      expect(vimsRow().textContent).not.toMatch(/still finishing on Vims/);
      cleanup();
      await showRuns();
      expect(vimsRow().textContent).not.toMatch(/still finishing on Vims/);
    });
  });
});

describe("SettingsProjects: a project's runs", () => {
  const status = (pid: string, over: Partial<FactoryStatus> = {}): FactoryStatus => ({ ...factoryStatus(pid, {})[pid], ...over });
  const live = liveRun({ run: "o__demo__42__1", title: "Rework the form", step: "building", machine: ME, minutes_used: 17, workspaces: ["w1"], sessions: ["s1"], pr_url: "https://github.com/o/demo/pull/43" });
  const second = liveRun({ run: "o__demo__44__1", title: "Second run", step: "claimed", machine: ME, minutes_used: 2 });
  const stuck = heldUp({ run: "o__demo__7__1", kind: "stuck", reason: "the gate failed 3 times in a row on the same check", machine: ME });
  const asking = heldUp({ run: "o__demo__8__1", kind: "needs_info", reason: "which login?", machine: null });
  const fleetMachines = fleet([sample(ME, 1), workspace(ME, "w1", "fac/42-1"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working")], settings({ projects }));
  const showRuns = (over: Given = {}, open = "demo") => show({ factory: both, machines: fleetMachines, statuses: { p1: status("p1", { runs: [live, second], held_up: [stuck, asking] }) }, ...over }, open);
  const children = (name: string) => Array.from(block(name).querySelectorAll("[data-child]")) as HTMLElement[];
  const span = (row: HTMLElement) => Array.from(row.querySelectorAll(":scope > td")).reduce((n, cell) => n + ((cell as HTMLTableCellElement).colSpan || 1), 0);

  it("has no Pause claims switch, reads a project on and paused as Disabled, and puts enabling it in the bar", async () => {
    await show({ factory: { ...both, p1: { ...both.p1, paused: true } } }, "demo");
    expect(screen.queryByRole("switch", { name: "Pause claims for demo" })).toBeNull();
    expect(reads("demo")).toBe("false");
    flip("demo");
    expect(within(bar()!).getByLabelText("demo factory").textContent).toContain("Disabled → Enabled");
    expect(settingRow("demo", "Factory").hasAttribute("data-changed")).toBe(true);
  });

  it("sends on true and paused false when a project on and paused is enabled, and paused true with on kept when disabled", async () => {
    const calls = mockFetch(json(200, { factory: both.p1 }), json(200, { factory: { ...both.p2, paused: true } }));
    await show({ factory: { ...both, p1: { ...both.p1, paused: true } } }, "demo");
    flip("demo");
    await go("foundry");
    flip("foundry");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(posts(calls)).toEqual(
      expect.arrayContaining([
        { url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: false, logins: ["bot"] } },
        { url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } },
      ]),
    );
  });

  it("lists its live runs then its held-up runs, with no control among them, and spans every column of their table", async () => {
    await showRuns();
    const rows = children("demo");
    expect(rows.map((r) => r.textContent)).toEqual([expect.stringContaining("Rework the form"), expect.stringContaining("Second run"), expect.stringContaining("#7"), expect.stringContaining("#8")]);
    const columns = rows[0].closest("table")!.querySelectorAll("colgroup > col").length;
    for (const row of rows) {
      expect(span(row)).toBe(columns);
      expect(within(row).queryByRole("checkbox")).toBeNull();
      expect(within(row).queryByRole("switch")).toBeNull();
      expect(within(row).queryByRole("combobox")).toBeNull();
    }
    await go("foundry");
    expect(children("foundry").map(span)).toEqual([columns]);
  });

  it("shows a live run's title, issue, place, step, minutes, pull request and workspace", async () => {
    await showRuns();
    const [row] = children("demo");
    const r = within(row);
    expect(r.getByText("Rework the form")).toBeDefined();
    expect(r.getByRole("link", { name: "#42" }).getAttribute("href")).toBe("https://github.com/o/demo/issues/42");
    expect(row.textContent).toContain("studio");
    expect(r.getByText("building").className).toContain("text-(--set-accent-text)");
    expect(r.getByText("17 min")).toBeDefined();
    expect(r.getByRole("link", { name: "PR #43" }).getAttribute("href")).toBe("https://github.com/o/demo/pull/43");
    const open = r.getByRole("link", { name: "fac/42-1" });
    expect(open.textContent).toBe("↗");
    expect(open.getAttribute("href")).toBe("/terminals/t1");
    const [, other] = children("demo");
    expect(within(other).queryByRole("link", { name: /^PR #/ })).toBeNull();
    expect(within(other).getByText("workspace not here yet")).toBeDefined();
  });

  it("shows a held run's issue, machine or a dash, its kind coloured, no minutes and its reason, kept readable and whole in its title", async () => {
    await showRuns();
    const [, , held, asked] = children("demo");
    expect(within(held).getByRole("link", { name: "#7" }).getAttribute("href")).toBe("https://github.com/o/demo/issues/7");
    expect(held.textContent).toContain("studio");
    expect(within(held).getByText("stuck").className).toContain("text-(--set-err)");
    expect(within(held).queryByText(/ min$/)).toBeNull();
    const reason = within(held).getByText("the gate failed 3 times in a row on the same check");
    expect(reason.getAttribute("title")).toBe("the gate failed 3 times in a row on the same check");
    expect(reason.className.split(" ")).toEqual(expect.arrayContaining(["line-clamp-3", "break-words"]));
    expect(within(held).getByText("workspace not here")).toBeDefined();
    expect(within(asked).getByText("needs info").className).toContain("text-(--set-warn)");
    expect(within(asked).getByText("—")).toBeDefined();
  });

  it("wraps where a live or held run runs instead of cutting the machine's name", async () => {
    await showRuns();
    const [live, , held] = children("demo");
    for (const row of [live, held]) {
      const cell = row.querySelectorAll(":scope > td")[2];
      expect(cell.textContent).toContain("studio");
      expect(cell.className.split(" ")).toContain("break-words");
      expect(cell.className.split(" ")).not.toContain("truncate");
    }
  });

  it("shows a held run's title over its issue when the status has one", async () => {
    await showRuns({ statuses: { p1: status("p1", { held_up: [{ ...stuck, title: "Fix the flaky gate" }] }) } });
    const [row] = children("demo");
    const cell = row.querySelectorAll(":scope > td")[1];
    expect(cell.textContent).toBe("Fix the flaky gate#7");
    expect(within(row).getByRole("link", { name: "#7" })).toBeDefined();
  });

  it("shows a project's held-up runs when it has no live run", async () => {
    await showRuns({ statuses: { p1: status("p1", { held_up: [stuck] }) } });
    const rows = children("demo");
    expect(rows).toHaveLength(1);
    expect(within(rows[0]).getByRole("link", { name: "#7" })).toBeDefined();
    expect(rows[0].textContent).not.toContain("No runs right now.");
  });

  it("names a held run on Vims by its integration's label, not its machine id", async () => {
    const onVims = heldUp({ run: "o__demo__9__1", kind: "stuck", reason: "the Vims workspace stopped", machine: "vims" });
    await showRuns({ statuses: { p1: status("p1", { held_up: [onVims] }) } });
    const [row] = children("demo");
    expect(row.querySelectorAll("td")[2].textContent).toBe("Vims");
  });

  it("says No runs right now. for a status with none, and No status yet. for a project with no status", async () => {
    await show({ factory: both, statuses: { p1: status("p1") } }, "demo");
    expect(children("demo").map((r) => r.textContent)).toEqual(["No runs right now."]);
    await go("foundry");
    expect(children("foundry").map((r) => r.textContent)).toEqual(["No status yet."]);
  });

  it("gives a Vims run's child row its Vims workspace, as the Factory view's Live row does", async () => {
    const hosted = liveRun({ run: "o__demo__50__1", title: "On Vims", step: "building", machine: "vims", workspaces: [], sessions: [], host: { kind: "vims", workspace: "demo-50", unreachable: false } });
    await show({ factory: both, statuses: { p1: status("p1", { runs: [hosted] }) } }, "demo");
    const [row] = children("demo");
    expect(row.textContent).toContain("demo-50");
    expect(row.textContent).not.toContain("workspace not here yet");
  });

  it("shows the Vims fields below its runs", async () => {
    await show({ factory: { p1: off, p2: off }, vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } }, "foundry");
    const vims = within(block("foundry")).getByTestId("vims-block");
    const [empty] = children("foundry");
    expect(empty.compareDocumentPosition(vims) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(vims).getByRole("switch", { name: "Overflow to Vims for foundry" })).toBeDefined();
  });

  it("keeps a changed or refused Vims field with its project while another project is open", async () => {
    mockFetch(json(409, { error: "no such template", field: "template" }));
    await show({ factory: { p1: off, p2: off }, vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 }, projectHost: { p2: { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" } } }, "foundry");
    type("Vims template for foundry", "other");
    await go("demo");
    await go("foundry");
    expect(input("Vims template for foundry").value).toBe("other");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await within(block("foundry")).findByText("no such template");
    await go("demo");
    await go("foundry");
    expect(input("Vims template for foundry").closest("[data-row]")!.textContent).toContain("no such template");
  });

  describe("coverage", () => {
    const machines = [machine("m1", "personal-mac"), machine("m2", "studio-mini")];
    const factory = { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" as const } };
    const line = () => within(settingRow("demo", "GitHub login")).getByTestId("coverage");

    it("reads held on N/N machines when every machine it knows holds the login", async () => {
      await show({ factory, machines, held: { m1: held(["os-factory"]), m2: held(["os-factory"]) } }, "demo");
      expect(line().textContent).toBe("held on 2/2 machines");
      expect(line().getAttribute("title")).toBe("os-factory");
      expect(line().className).not.toContain("text-(--set-warn)");
    });

    it("gives each fully held login its own compact line, titled with that login", async () => {
      const two = { p1: { ...factory.p1, logins: ["os-factory", "os-backup"] } };
      await show({ factory: two, machines, held: { m1: held(["os-factory", "os-backup"]), m2: held(["os-factory", "os-backup"]) } }, "demo");
      const lines = within(settingRow("demo", "GitHub login")).getAllByTestId("coverage");
      expect(lines.map((l) => l.textContent)).toEqual(["held on 2/2 machines", "held on 2/2 machines"]);
      expect(lines.map((l) => l.getAttribute("title"))).toEqual(["os-factory", "os-backup"]);
    });

    it("reads held on N/N machines in amber when every machine it knows holds the login but none is online", async () => {
      const away = [machine("m1", "personal-mac", "offline"), machine("m2", "studio-mini", "offline")];
      await show({ factory, machines: away, held: { m1: held(["os-factory"]), m2: held(["os-factory"]) } }, "demo");
      expect(line().textContent).toBe("held on 2/2 machines");
      expect(line().className).toContain("text-(--set-warn)");
    });

    it("keeps the amber line when no online machine reports the login and a machine is missing it", async () => {
      const away = [machine("m1", "personal-mac", "offline"), machine("m2", "studio-mini", "offline")];
      await show({ factory, machines: away, held: { m1: held(["os-factory"]), m2: held([]) } }, "demo");
      expect(line().textContent).toBe("No online machine reports holding this login.");
    });

    it("keeps the amber line, not held on 0/0 machines, when it knows no machine", async () => {
      await show({ factory, machines: [], held: {} }, "demo");
      expect(line().textContent).toBe("No online machine reports holding this login.");
    });

    it("keeps the full line when a machine does not hold it", async () => {
      await show({ factory, machines, held: { m1: held(["os-factory"]), m2: held([]) } }, "demo");
      expect(line().textContent).toBe("os-factory · held on personal-mac · not on studio-mini");
    });

    it("says the machine holds the login when it holds it only in another letter case", async () => {
      const bot = { p1: { ...factory.p1, logins: ["fm_bot"], login: "fm_bot" } };
      await show({ factory: bot, machines: [machine("m1", "personal-mac")], held: { m1: held(["FM_BOT"]) } }, "demo");
      expect(line().textContent).toBe("held on 1/1 machines");
      expect(line().getAttribute("title")).toBe("fm_bot");
      expect(line().className).not.toContain("text-(--set-warn)");
    });
  });

  describe("the Director login's coverage line", () => {
    const DIR = "fm-director";
    const at = (m: MachineView): MachineView => ({ ...m, acting: true });
    const on = (director: string) => ({ p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" as const, director } });
    const three = (acting?: string) => [machine("m1", "personal-mac"), machine("m2", "studio-mini"), machine("m3", "build-box")].map((m) => (m.id === acting ? at(m) : m));
    const directorLine = (name: string) => input(`Director login for ${name}`).closest("[data-row]")!.querySelector<HTMLElement>('[data-testid="coverage"]');

    it("reads held on N/N machines when every machine holds the Director login, titled with the login", async () => {
      await show({ factory: on(DIR), machines: three("m1"), held: { m1: held([DIR]), m2: held([DIR]), m3: held([DIR]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe("held on 3/3 machines");
      expect(line.getAttribute("title")).toBe(DIR);
      expect(line.className).not.toContain("text-(--set-warn)");
    });

    it("is the factory logins' line when some machines hold it and the acting coordinator is among them", async () => {
      await show({ factory: on(DIR), machines: three("m1"), held: { m1: held([DIR]), m2: held([DIR]), m3: held([]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac, studio-mini · not on build-box`);
      expect(line.className).not.toContain("text-(--set-warn)");
    });

    it("is not amber when the acting coordinator holds the login only in another letter case", async () => {
      await show({ factory: on(DIR), machines: three("m1"), held: { m1: held(["FM-Director"]), m2: held([]), m3: held([]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac · not on studio-mini, build-box`);
      expect(line.className).not.toContain("text-(--set-warn)");
    });

    it("is amber and ends naming the acting coordinator, once, when it does not hold the login", async () => {
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held([DIR]), m2: held([]), m3: held([]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac · not on studio-mini · not on build-box, the acting coordinator`);
      expect(line.className).toContain("text-(--set-warn)");
      expect(within(line).getAllByRole("link", { name: "build-box" })).toHaveLength(1);
      expect(within(line).getByRole("link", { name: "build-box" }).getAttribute("href")).toBe("/settings/machines/m3");
    });

    it("is amber and names the acting coordinator as not holding it when its holding is unknown, leaving it out of unknown on", async () => {
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held([DIR]), m2: held([DIR]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac, studio-mini · not on build-box, the acting coordinator`);
      expect(line.className).toContain("text-(--set-warn)");
    });

    it("is amber and names each machine when no machine holds it", async () => {
      await show({ factory: on(DIR), machines: three("m1"), held: { m1: held([]), m2: held([]), m3: held([]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · not on studio-mini, build-box · not on personal-mac, the acting coordinator`);
      expect(line.className).toContain("text-(--set-warn)");
    });

    it("is the factory logins' line, with its colours and wording, when no machine is marked acting", async () => {
      await show({ factory: on(DIR), machines: three(), held: { m1: held([DIR]), m2: held([]), m3: held([]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac · not on studio-mini, build-box`);
      expect(line.className).not.toContain("text-(--set-warn)");
    });

    it("keeps the factory logins' amber wording when no machine is marked acting and none holds it", async () => {
      await show({ factory: on(DIR), machines: three(), held: { m1: held([]), m2: held([]), m3: held([]) } }, "demo");
      const line = directorLine("demo")!;
      expect(line.textContent).toBe("No online machine reports holding this login.");
      expect(line.className).toContain("text-(--set-warn)");
    });

    it("leaves the factory logins' line alone when the acting coordinator does not hold a factory login", async () => {
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held(["os-factory", DIR]), m2: held(["os-factory", DIR]), m3: held([DIR]) } }, "demo");
      const logins = within(settingRow("demo", "GitHub login")).getByTestId("coverage");
      expect(logins.textContent).toBe("os-factory · held on personal-mac, studio-mini · not on build-box");
      expect(logins.className).not.toContain("text-(--set-warn)");
      expect(directorLine("demo")!.textContent).toBe("held on 3/3 machines");
    });

    it("shows no line for a project with no saved Director login, or whose factory is off", async () => {
      await show({ factory: { ...on(""), p2: { ...off, director: DIR } }, machines: three("m1"), held: { m1: held([DIR]) } }, "demo");
      expect(directorLine("demo")).toBeNull();
      await go("foundry");
      expect(directorLine("foundry")).toBeNull();
    });

    it("follows the saved Director login, not the one being typed", async () => {
      await show({ factory: on(""), machines: three("m1"), held: { m1: held([DIR]), m2: held([DIR]), m3: held([DIR]) } }, "demo");
      type("Director login for demo", DIR);
      expect(directorLine("demo")).toBeNull();
    });

    it("fetches no secret to draw the line", async () => {
      const calls = mockFetch();
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held([DIR]), m2: held([]), m3: held([]) } }, "demo");
      expect(directorLine("demo")).not.toBeNull();
      expect(calls.filter((c) => /secret|token/i.test(c.url))).toEqual([]);
    });
  });

  describe("Add project", () => {
    it("opens the Add form in a dialog from the header, and closes it and picks the project once added", async () => {
      mockFetch(json(201, { id: "p9" }));
      function Draft() {
        return <output aria-label="Picked">{useComposerDraft("task")[0].projectId}</output>;
      }
      await renderApp(
        <>
          <Draft />
          <FactoryContext.Provider value={both}>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </FactoryContext.Provider>
        </>,
      );
      expect(screen.queryByLabelText("Name")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Add project" }));
      const dialog = screen.getByRole("dialog", { name: "Add project" });
      fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "api" } });
      fireEvent.change(within(dialog).getByLabelText("Repo URL"), { target: { value: "git@github.com:o/api.git" } });
      fireEvent.click(within(dialog).getByRole("button", { name: "Add" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(screen.getByRole("status", { name: "Picked" }).textContent).toBe("p9");
    });
  });
});

describe("SettingsProjects: the repo field's example", () => {
  it("shows an HTTPS repo address in the Add form, the shape the factory can use", async () => {
    await show();
    openAdd();
    expect(within(screen.getByRole("dialog", { name: "Add project" })).getByLabelText<HTMLInputElement>("Repo URL").placeholder).toBe("https://github.com/org/repo");
  });
});

describe("SettingsProjects: the merge queue", () => {
  const route = "GET /api/projects/:id/merge-queue";
  const waits = "Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.";
  const queue = () => within(block("foundry")).queryByTestId("merge-queue-block");
  const mode = () => within(queue()!).getByLabelText("Merge queue for foundry") as HTMLSelectElement;
  const orders = () => within(queue()!).getByRole("switch", { name: "Release Manager orders the queue for foundry" }) as HTMLInputElement;
  const choices = () => Array.from(mode().options).map((o) => [o.textContent, o.disabled]);
  const choose = (value: string) => fireEvent.change(mode(), { target: { value } });
  const save = () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
  const stored = (over: Partial<ProjectFactory>) => ({ ...both, p2: { ...both.p2, ...over } });

  async function open(answer: unknown, { factory = both, routes = {} }: { factory?: Record<string, ProjectFactory>; routes?: Routes } = {}) {
    const daemon = fakeDaemon({ [route]: () => json(200, answer), ...routes });
    await show({ factory }, "foundry");
    await waitFor(() => expect(queue()).not.toBeNull());
    return daemon;
  }

  it("shows the three modes and the Release Manager switch once the route answers open, as the setting holds them", async () => {
    await open({ open: true });
    expect(within(queue()!).getByRole("heading", { name: "Merge queue" })).toBeDefined();
    expect(within(queue()!).getByText("Release Manager orders the queue")).toBeDefined();
    expect(choices()).toEqual([
      ["Off", false],
      ["When I press", false],
      ["Automatic", false],
    ]);
    expect(mode().value).toBe("off");
    expect(orders().checked).toBe(true);
    expect(queue()!.textContent).not.toContain("Waits for");
    expect(queue()!.textContent).not.toContain("Still waits for a person");
  });

  it("shows a stored mode and a Release Manager turned off", async () => {
    await open({ open: true }, { factory: stored({ merge_queue: "press", release_manager: false }) });
    expect(mode().value).toBe("press");
    expect(orders().checked).toBe(false);
    expect(bar()).toBeNull();
  });

  it.each([
    ["says it is shut", () => json(200, { open: false })],
    ["says it is shut and names machines", () => json(200, { open: false, waits_for: ["machine-1"] })],
    ["is one this build does not have", () => json(404, { error: "not found" })],
    ["is not a boolean", () => json(200, { open: "true" })],
  ])("does not show the queue's block when the route's answer %s", async (_, reply) => {
    const daemon = fakeDaemon({ [route]: reply });
    await show({ factory: stored({ merge_queue: "auto" }) }, "foundry");
    await waitFor(() => expect(daemon.reads.map((c) => c.url)).toContain("/api/projects/p2/merge-queue"));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(queue()).toBeNull();
    expect(screen.queryByText("Merge queue")).toBeNull();
    expect(screen.queryByText("Release Manager orders the queue")).toBeNull();
  });

  describe("with the route shut", () => {
    const label = "Merges through its queue";
    const through = () => within(block("foundry")).queryByRole("switch", { name: `${label} for foundry` }) as HTMLInputElement | null;

    async function shut(factory: Record<string, ProjectFactory>, routes: Routes = {}) {
      const daemon = fakeDaemon({ [route]: () => json(200, { open: false }), ...routes });
      await show({ factory }, "foundry");
      await waitFor(() => expect(daemon.reads.map((c) => c.url)).toContain("/api/projects/p2/merge-queue"));
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
      return daemon;
    }

    it.each([
      ["press", "When I press"],
      ["auto", "Automatic"],
    ] as const)("lets a person turn off a stored %s, and nothing else", async (merge_queue, words) => {
      const daemon = await shut(stored({ merge_queue }), { "POST /api/projects/p2/factory": () => json(200, { factory: { ...both.p2, merge_queue: "off" } }) });
      expect(queue()).toBeNull();
      expect(through()!.checked).toBe(true);
      expect(within(block("foundry")).getByText(/^This build has no merge queue yet\./)).toBeDefined();
      fireEvent.click(through()!);
      expect(within(bar()!).getByLabelText("foundry merge queue").textContent).toContain(`${words} → Off`);
      expect(through()!.checked).toBe(false);
      fireEvent.click(through()!);
      expect(bar()).toBeNull();
      fireEvent.click(through()!);
      save();
      await waitFor(() => expect(bar()).toBeNull());
      expect(posts(daemon.reads).at(-1)!.body).toEqual({ on: true, paused: false, logins: ["ops"], merge_queue: "off" });
      expect(through()).toBeNull();
    });

    it("shows nothing of the queue for a project whose queue is off", async () => {
      await shut(stored({ release_manager: false }));
      expect(queue()).toBeNull();
      expect(through()).toBeNull();
    });

    it("shows why a turn off was refused", async () => {
      await shut(stored({ merge_queue: "auto" }), { "POST /api/projects/p2/factory": () => json(422, { error: "Not now.", field: "merge_queue" }) });
      fireEvent.click(through()!);
      save();
      expect(await within(block("foundry")).findByText("Not now.")).toBeDefined();
    });

    it("is locked with the reason while the acting coordinator is too old for a factory setting", async () => {
      const PEER = "machine-2";
      const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: null, workspaces: [] });
      fakeDaemon({ [route]: () => json(200, { open: false }) });
      const state = { ...emptyState, synced: true, settings: settings({ projects }), protocol: 33, protocols: { [PEER]: MIN_PROTOCOL - 1 } };
      await renderApp(
        <FactoryContext.Provider value={stored({ merge_queue: "auto" })}>
          <SettingsProjects {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
        </FactoryContext.Provider>,
      );
      await go("foundry");
      await waitFor(() => expect(through()).not.toBeNull());
      expect(through()!.disabled).toBe(true);
      expect(through()!.closest("[data-row]")!.textContent).toContain(`A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`);
    });
  });

  it("leaves turning off to the block once the route answers open", async () => {
    await open({ open: true }, { factory: stored({ merge_queue: "auto" }) });
    expect(within(block("foundry")).queryByRole("switch", { name: "Merges through its queue for foundry" })).toBeNull();
  });

  it("names the machines the queue waits for, and leaves only Off to choose", async () => {
    await open({ open: true, waits_for: ["machine-1", "machine-2"] }, { factory: stored({ merge_queue: "press" }) });
    expect(within(queue()!).getByText("Waits for machine-1, machine-2 to update.")).toBeDefined();
    expect(choices()).toEqual([
      ["Off", false],
      ["When I press", true],
      ["Automatic", true],
    ]);
    expect(mode().value).toBe("press");
    choose("off");
    expect(within(bar()!).getByLabelText("foundry merge queue").textContent).toContain("When I press → Off");
  });

  it("shows why the queue is refused, and leaves only Off to choose", async () => {
    await open({ open: true, refused: "The base branch is protected against the App." });
    expect(within(queue()!).getByText("The base branch is protected against the App.")).toBeDefined();
    expect(choices()).toEqual([
      ["Off", false],
      ["When I press", true],
      ["Automatic", true],
    ]);
    expect(queue()!.textContent).not.toContain("Waits for");
  });

  it("says what still waits for a person when Automatic is chosen, and only then", async () => {
    await open({ open: true });
    choose("press");
    expect(within(queue()!).queryByText(waits)).toBeNull();
    choose("auto");
    expect(within(queue()!).getByText(waits)).toBeDefined();
    choose("off");
    expect(within(queue()!).queryByText(waits)).toBeNull();
    expect(bar()).toBeNull();
  });

  it("sends each of the two only when it was edited, and shows what was saved", async () => {
    const saved = (over: Partial<ProjectFactory>) => () => json(200, { factory: { ...both.p2, ...over } });
    const daemon = await open({ open: true }, { routes: { "POST /api/projects/p2/factory": saved({ merge_queue: "auto" }) } });
    choose("auto");
    expect(within(bar()!).getByLabelText("foundry merge queue").textContent).toContain("Off → Automatic");
    save();
    await waitFor(() => expect(bar()).toBeNull());
    expect(posts(daemon.reads).at(-1)!.body).toEqual({ on: true, paused: false, logins: ["ops"], merge_queue: "auto" });
    expect(mode().value).toBe("auto");

    daemon.answer("POST /api/projects/p2/factory", saved({ merge_queue: "auto", release_manager: false }));
    fireEvent.click(orders());
    expect(within(bar()!).getByLabelText("foundry Release Manager orders the queue").textContent).toContain("on → off");
    save();
    await waitFor(() => expect(bar()).toBeNull());
    expect(posts(daemon.reads).at(-1)!.body).toEqual({ on: true, paused: false, logins: ["ops"], release_manager: false });
    expect(mode().value).toBe("auto");
    expect(orders().checked).toBe(false);
  });

  it("puts a refused mode's words in the block", async () => {
    await open({ open: true }, { routes: { "POST /api/projects/p2/factory": () => json(422, { error: "This build has no merge queue yet.", field: "merge_queue" }) } });
    choose("press");
    save();
    expect(await within(queue()!).findByText("This build has no merge queue yet.")).toBeDefined();
    expect(mode().value).toBe("press");
  });

  it("is locked with the reason while the acting coordinator is too old for a factory setting", async () => {
    const PEER = "machine-2";
    const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: null, workspaces: [] });
    fakeDaemon({ [route]: () => json(200, { open: true }) });
    const state = { ...emptyState, synced: true, settings: settings({ projects }), protocol: 33, protocols: { [PEER]: MIN_PROTOCOL - 1 } };
    await renderApp(
      <FactoryContext.Provider value={both}>
        <SettingsProjects {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
      </FactoryContext.Provider>,
    );
    await go("foundry");
    await waitFor(() => expect(queue()).not.toBeNull());
    expect(mode().disabled).toBe(true);
    expect(orders().disabled).toBe(true);
    expect(within(queue()!).getAllByText(`A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`).length).toBeGreaterThan(0);
  });
});

describe("SettingsProjects: factory config", () => {
  const loaded: FactoryConfig = { text: "factory:\n  base: main\n", head: "abc123", branch: "main", errors: [] };
  const path = "/api/projects/p2/factory-config";
  const edited = "factory:\n  base: develop\n";
  const area = () => screen.getByRole("textbox", { name: "Factory config for foundry" }) as HTMLTextAreaElement;
  const propose = () => within(block("foundry")).getByRole("button", { name: "Propose change" }) as HTMLButtonElement;
  const configReads = <T extends { url: string }>(calls: T[]) => calls.filter((c) => c.url.includes("factory-config"));
  const before = (a: Node, b: Node) => expect(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  const showConfig = async (routes: Routes = {}) => {
    const daemon = fakeDaemon({ [`GET ${path}`]: () => json(200, loaded), ...routes });
    await show(undefined, "foundry");
    await waitFor(() => expect(area()).toBeDefined());
    return daemon;
  };
  const edit = (text = edited) => fireEvent.change(area(), { target: { value: text } });

  describe("the ignored factory.arbiter key", () => {
    const NOTE = "factory.arbiter is ignored. Turn rulings on in Settings → Director.";
    const notes = () => within(block("foundry")).queryAllByText((_, el) => el?.tagName === "P" && el.textContent === NOTE);

    it("shows the note once, in neutral text inside the In effect block, when the config sets the key", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, arbiter_set: true } satisfies FactoryConfig) });
      await waitFor(() => expect(notes()).toHaveLength(1));
      const note = notes()[0];
      expect(note.querySelector("code")?.textContent).toBe("factory.arbiter");
      expect(note.closest('[role="alert"]')).toBeNull();
      expect(note.getAttribute("role")).toBeNull();
      expect(within(block("foundry")).queryByRole("alert")).toBeNull();
      expect(within(screen.getByRole("region", { name: "In effect" })).getByText((_, el) => el === note)).toBe(note);
      before(note, within(block("foundry")).getByRole("heading", { name: "Factory config" }));
      before(note, area());
    });

    it.each([
      ["the key absent", loaded],
      ["arbiter_set false", { ...loaded, arbiter_set: false }],
      ["arbiter_set not a boolean", { ...loaded, arbiter_set: "true" }],
    ])("shows no note with %s", async (_, answer) => {
      await showConfig({ [`GET ${path}`]: () => json(200, answer) });
      expect(area().value).toBe(loaded.text);
      expect(notes()).toHaveLength(0);
      expect(within(block("foundry")).queryByText(/is ignored/)).toBeNull();
    });
  });

  describe("the merge notes", () => {
    const NOTE = "factory.autonomy: merge needs factory.review: council; the factory will not merge.";
    const OTHER = "factory.merge.max_lines: must be an integer of at least 1; the factory will not merge.";
    const lines = () => within(block("foundry")).queryAllByText((_, el) => el?.tagName === "P" && /the factory will not merge\.$/.test(el.textContent ?? ""));

    it("shows each note as its own neutral line directly after the arbiter note", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, arbiter_set: true, merge_notes: [NOTE, OTHER] } satisfies FactoryConfig) });
      await waitFor(() => expect(lines()).toHaveLength(2));
      const [first, second] = lines();
      expect(first.textContent).toBe(NOTE);
      expect(second.textContent).toBe(OTHER);
      expect(first.className).toBe("mt-2 text-xs text-(--set-muted)");
      expect(first.closest('[role="alert"]')).toBeNull();
      const arbiter = within(block("foundry")).getByText((_, el) => el?.tagName === "P" && /factory\.arbiter/.test(el.textContent ?? ""));
      expect(arbiter.nextElementSibling).toBe(first);
      expect(first.nextElementSibling).toBe(second);
      expect(within(screen.getByRole("region", { name: "In effect" })).getByText((_, el) => el === first)).toBe(first);
    });

    it("shows a note with no arbiter note", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, merge_notes: [NOTE] } satisfies FactoryConfig) });
      await waitFor(() => expect(lines()).toHaveLength(1));
    });

    it.each([
      ["the key absent", loaded],
      ["an empty list", { ...loaded, merge_notes: [] }],
      ["not an array", { ...loaded, merge_notes: NOTE }],
    ])("shows no note with %s", async (_, answer) => {
      await showConfig({ [`GET ${path}`]: () => json(200, answer) });
      expect(area().value).toBe(loaded.text);
      expect(lines()).toHaveLength(0);
    });

    it("keeps only the strings of the list", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, merge_notes: [5, NOTE, null, { a: 1 }, OTHER] }) });
      await waitFor(() => expect(lines()).toHaveLength(2));
      expect(lines().map((el) => el.textContent)).toEqual([NOTE, OTHER]);
    });
  });

  describe("In effect", () => {
    const limits = [
      { key: "minutes", value: 60, default: false },
      { key: "gate_retries", value: 1, default: false },
      { key: "checks_minutes", value: 30, default: true },
      { key: "interruption_resumes", value: 2, default: true },
      { key: "review_rounds", value: 10, default: true },
      { key: "stuck_rounds", value: 0, default: true },
      { key: "stuck_window_hours", value: 24, default: true },
    ];
    const withLimits: FactoryConfig = { ...loaded, limits };
    const effect = () => screen.getByRole("region", { name: "In effect" });
    const entries = () =>
      Array.from(effect().querySelectorAll("dl > div")).map((entry) => [
        entry.querySelector("dt")?.textContent ?? "",
        ...Array.from(entry.querySelector("dd")?.children ?? []).map((part) => part.textContent ?? ""),
      ]);
    const showEffect = async (answer: unknown, given: Given = { factory: both }) => {
      fakeDaemon({ [`GET ${path}`]: () => json(200, answer) });
      await show(given, "foundry");
      await waitFor(() => expect(area()).toBeDefined());
    };

    it("sits after the Vims block and above the Factory config heading and its editor", async () => {
      await showEffect(withLimits);
      const heading = within(effect()).getByRole("heading", { name: "In effect" });
      before(within(block("foundry")).getByTestId("vims-block"), heading);
      before(heading, within(block("foundry")).getByRole("heading", { name: "Factory config" }));
      before(effect(), area());
    });

    it("shows the fleet model and effort for Factory, marked fleet, and fable at that effort for Director, every limit in the order answered with default where the file leaves it out, and Loads", async () => {
      await showEffect(withLimits, { factory: both, fleetFactory: { paused: false, poll_seconds: 30, feedback_seconds: 600, max_runs: 3, max_gates: 2, model: "sonnet", effort: "max" } });
      expect(entries()).toEqual([
        ["Factory", "sonnet", " · max", "fleet"],
        ["Director", "fable · max"],
        ["minutes", "60"],
        ["gate_retries", "1"],
        ["checks_minutes", "30", "default"],
        ["interruption_resumes", "2", "default"],
        ["review_rounds", "10", "default"],
        ["stuck_rounds", "0", "default"],
        ["stuck_window_hours", "24", "default"],
        ["Config", "Loads"],
      ]);
    });

    it("shows the fleet's Codex model and effort, marked fleet, for a project with its own model and effort", async () => {
      await showEffect(withLimits, { factory: { ...both, p2: { ...both.p2, model: "haiku", effort: "low" } }, fleetFactory: { paused: false, poll_seconds: 30, feedback_seconds: 600, max_runs: 3, max_gates: 2, model: "sonnet", effort: "max", codex: { model: "gpt-5.6-sol", effort: "medium" } } });
      expect(entries()[0]).toEqual(["Factory", "gpt-5.6-sol", " · medium", "fleet"]);
    });

    it("shows the Codex model and effort for Factory while builds are on Codex, and leaves the Director on Claude's effort", async () => {
      await showEffect(withLimits, { factory: both, fleetFactory: { paused: false, poll_seconds: 30, feedback_seconds: 600, max_runs: 3, max_gates: 2, model: "sonnet", effort: "max", codex: { model: "gpt-5.6-sol", effort: "medium" } } });
      expect(entries().slice(0, 2)).toEqual([
        ["Factory", "gpt-5.6-sol", " · medium", "fleet"],
        ["Director", "fable · max"],
      ]);
    });

    it("shows the fleet defaults when the shared settings hold no factory settings", async () => {
      await showEffect(withLimits);
      expect(entries().slice(0, 2)).toEqual([
        ["Factory", "opus", " · high", "fleet"],
        ["Director", "fable · high"],
      ]);
    });

    it("links Factory and Director to Settings → Factory", async () => {
      await showEffect(withLimits);
      for (const name of ["Factory", "Director"]) expect(within(effect()).getByRole("link", { name }).getAttribute("href")).toBe("/settings/factory");
    });

    it("shows each error of a config that does not load in place of Loads, once in the whole block", async () => {
      await showEffect({ ...loaded, errors: [{ field: "factory.gate", message: "must not be empty" }, { message: "the .dw/config.yml on main is missing" }] } satisfies FactoryConfig);
      expect(within(effect()).queryByText("Loads")).toBeNull();
      const title = within(effect()).getByText("This config does not load:");
      const first = within(effect()).getByText("factory.gate: must not be empty");
      before(title, first);
      before(first, within(effect()).getByText("the .dw/config.yml on main is missing"));
      expect(within(block("foundry")).getAllByText("This config does not load:")).toHaveLength(1);
      expect(within(block("foundry")).getAllByText("factory.gate: must not be empty")).toHaveLength(1);
      expect(entries().map((entry) => entry[0])).toEqual(["Factory", "Director", "Config"]);
    });

    it("shows only the model lines and the state for an answer with no limits, as an older daemon gives", async () => {
      await showEffect(loaded);
      expect(entries()).toEqual([
        ["Factory", "opus", " · high", "fleet"],
        ["Director", "fable · high"],
        ["Config", "Loads"],
      ]);
    });

    it("leaves out a limit entry that is not a key, a number and a flag", async () => {
      await showEffect({ ...loaded, limits: [{ key: "minutes", value: 60, default: false }, { key: "gate_retries", value: "1", default: false }, { key: 5, value: 1, default: true }, { key: "review_rounds", value: 10 }, null, "stuck_rounds"] });
      expect(entries()).toEqual([
        ["Factory", "opus", " · high", "fleet"],
        ["Director", "fable · high"],
        ["minutes", "60"],
        ["Config", "Loads"],
      ]);
    });

    it("shows the model lines but no state while the config is read, and Loading… once", async () => {
      fakeDaemon({ [`GET ${path}`]: () => new Promise<Response>(() => {}) });
      await show(undefined, "foundry");
      await waitFor(() => expect(entries()).toEqual([
        ["Factory", "opus", " · high", "fleet"],
        ["Director", "fable · high"],
      ]));
      expect(within(block("foundry")).getAllByText("Loading…")).toHaveLength(1);
    });

    it("does not read the factory's idle reason", async () => {
      fakeDaemon({ [`GET ${path}`]: () => json(200, withLimits) });
      await show({ factory: both, statuses: { p2: { ...factoryStatus("p2", {}).p2, idle: "the gate is red on main" } } }, "foundry");
      await waitFor(() => expect(area()).toBeDefined());
      expect(within(effect()).queryByText(/the gate is red on main/)).toBeNull();
      expect(entries().at(-1)).toEqual(["Config", "Loads"]);
    });
  });

  it("shows no block for a project whose repo is a local path, and reads nothing for it", async () => {
    const daemon = fakeDaemon({});
    await show(undefined, "demo");
    expect(within(block("demo")).queryByRole("heading", { name: "Factory config" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "Factory config for demo" })).toBeNull();
    expect(configReads(daemon.reads)).toHaveLength(0);
  });

  it("reads the config only once the row opens, shows Loading… until it answers, then its text in a textarea after the Vims block", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = fakeDaemon({ [`GET ${path}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    await show();
    expect(configReads(daemon.reads)).toHaveLength(0);
    await go("foundry");
    const heading = within(block("foundry")).getByRole("heading", { name: "Factory config" });
    before(within(block("foundry")).getByTestId("vims-block"), heading);
    await waitFor(() => expect(configReads(daemon.reads)).toEqual([expect.objectContaining({ url: path, method: "GET" })]));
    expect(within(block("foundry")).getByText("Loading…")).toBeDefined();
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
    await act(async () => answer(json(200, loaded)));
    await waitFor(() => expect(area().value).toBe(loaded.text));
    expect(within(block("foundry")).queryByText("Loading…")).toBeNull();
    expect(within(block("foundry")).queryByText("This config does not load:")).toBeNull();
  });

  it("lists each error of a config that does not load above the textarea, one line each as field: message", async () => {
    await showConfig({
      [`GET ${path}`]: () =>
        json(200, { ...loaded, errors: [{ field: "factory.gate", message: "must not be empty" }, { field: "factory.base", message: "is not a branch" }] } satisfies FactoryConfig),
    });
    const title = within(block("foundry")).getByText("This config does not load:");
    const first = within(block("foundry")).getByText("factory.gate: must not be empty");
    const second = within(block("foundry")).getByText("factory.base: is not a branch");
    before(title, first);
    before(first, second);
    before(second, area());
  });

  it("shows a load error with no field as its message alone", async () => {
    await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, text: "", errors: [{ message: "the .dw/config.yml on main is missing" }] } satisfies FactoryConfig) });
    expect(area().value).toBe("");
    expect(within(block("foundry")).getByText("the .dw/config.yml on main is missing")).toBeDefined();
  });

  it.each([
    ["no errors list", { text: loaded.text, head: "abc123", branch: "main" }, loaded.text],
    ["errors that are not problems", { ...loaded, errors: [{ field: "factory.gate" }, "is not a branch", null] }, loaded.text],
  ])("reads a config answer with %s as a config with no errors", async (_, answer, text) => {
    await showConfig({ [`GET ${path}`]: () => json(200, answer) });
    expect(area().value).toBe(text);
    expect(within(block("foundry")).queryByText("This config does not load:")).toBeNull();
  });

  it.each([
    ["no text", { head: "abc123", branch: "main", errors: [] }],
    ["no head", { text: loaded.text, branch: "main", errors: [] }],
    ["no branch", { text: loaded.text, head: "abc123", errors: [] }],
  ])("says the daemon gives no factory config for an answer with %s, and shows no textarea", async (_, answer) => {
    fakeDaemon({ [`GET ${path}`]: () => json(200, answer) });
    await show(undefined, "foundry");
    await waitFor(() => expect(within(block("foundry")).getByRole("alert").textContent).toBe("This daemon gives no factory config."));
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
  });

  it("shows why the config could not be read when the read is refused", async () => {
    fakeDaemon({ [`GET ${path}`]: () => json(409, { error: "foundry has no factory login, so its factory config cannot be read or changed: add one in its factory settings" }) });
    await show(undefined, "foundry");
    await waitFor(() => expect(within(block("foundry")).getByRole("alert").textContent).toBe("foundry has no factory login, so its factory config cannot be read or changed: add one in its factory settings"));
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
    expect(within(block("foundry")).queryByText("Loading…")).toBeNull();
  });

  it("keeps Propose change disabled while the text is what loaded, and never puts the edit in the Unsaved changes bar", async () => {
    await showConfig();
    expect(propose().disabled).toBe(true);
    edit();
    expect(propose().disabled).toBe(false);
    expect(bar()).toBeNull();
    edit(loaded.text);
    expect(propose().disabled).toBe(true);
    expect(bar()).toBeNull();
  });

  it("posts the text with the head it read, links the pull request opened, and keeps the text", async () => {
    const url = "https://github.com/o/foundry/pull/42";
    const daemon = await showConfig({ [`POST ${path}`]: () => json(200, { url, number: 42 }) });
    edit();
    fireEvent.click(propose());
    const opened = await within(block("foundry")).findByText("Pull request opened:");
    expect(posts(configReads(daemon.reads))).toEqual([{ url: path, method: "POST", body: { text: edited, head: "abc123" } }]);
    const link = within(opened.parentElement!).getByRole("link", { name: "PR #42" });
    expect(link.getAttribute("href")).toBe(url);
    expect(area().value).toBe(edited);
    expect(bar()).toBeNull();
  });

  it("does not offer to propose the text it just opened a pull request for again, until it is edited", async () => {
    await showConfig({ [`POST ${path}`]: () => json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 }) });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    expect(propose().disabled).toBe(true);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("shows each error of a 422 under the textarea and keeps the text", async () => {
    await showConfig({
      [`POST ${path}`]: () =>
        json(422, { error: "the .dw/config.yml does not load: must not be empty; is not a branch", errors: [{ field: "factory.gate", message: "must not be empty" }, { field: "factory.base", message: "is not a branch" }] }),
    });
    edit();
    fireEvent.click(propose());
    const first = await within(block("foundry")).findByText("factory.gate: must not be empty");
    const second = within(block("foundry")).getByText("factory.base: is not a branch");
    before(area(), first);
    before(first, second);
    expect(within(block("foundry")).queryByText("Pull request opened:")).toBeNull();
    expect(area().value).toBe(edited);
  });

  it("shows a 422 that carries only an error as its message", async () => {
    await showConfig({ [`POST ${path}`]: () => json(422, { error: "nothing changed" }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText("nothing changed"));
    expect(area().value).toBe(edited);
  });

  it("shows a 409's message under the textarea and keeps the text", async () => {
    await showConfig({ [`POST ${path}`]: () => json(409, { error: "the default branch moved since you read the config: look again" }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText("the default branch moved since you read the config: look again"));
    expect(within(block("foundry")).queryByText("Pull request opened:")).toBeNull();
    expect(area().value).toBe(edited);
  });

  it("holds Propose change while a proposal is in flight, so a second click sends nothing", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = await showConfig({ [`POST ${path}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    edit();
    fireEvent.click(propose());
    await waitFor(() => expect(propose().disabled).toBe(true));
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(1);
    await act(async () => answer(json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 })));
    expect(await within(block("foundry")).findByText("Pull request opened:")).toBeDefined();
  });

  it.each([
    [500, "github said: Internal Server Error"],
    [502, "github said: HTTP 403: Resource not accessible: branch foundry/config-1 may hold the change, and a pull request from it may be open: look for both on GitHub before proposing again"],
    [504, "the link to w2 went down before it answered, so the proposal may have run there: a foundry/config-* branch and a pull request from it may be open; look for both on GitHub before proposing again"],
  ])("holds Propose change for the same text after a %i, which says the proposal may have run, until it is edited", async (status, lost) => {
    await showConfig({ [`POST ${path}`]: () => json(status, { error: lost }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText(lost));
    expect(propose().disabled).toBe(true);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("holds Propose change for the same text after a 409 that says the proposal may have run, and does not read the config again", async () => {
    const said = "gh: Bad credentials (HTTP 401): branch foundry/config-1 may hold the change, and a pull request from it may be open: look for both on GitHub before proposing again";
    const daemon = await showConfig({ [`POST ${path}`]: () => json(409, { error: said, reason: "may_have_run" }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText(said));
    expect(propose().disabled).toBe(true);
    expect(daemon.reads.filter((c) => c.url === path && c.method === "GET")).toHaveLength(1);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("still shows a proposal sent before the row closed, and holds its text, when the row opens again", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = await showConfig({ [`POST ${path}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    edit();
    fireEvent.click(propose());
    await waitFor(() => expect(posts(configReads(daemon.reads))).toHaveLength(1));
    await reopen();
    await waitFor(() => expect(area().value).toBe(loaded.text));
    edit();
    expect(propose().disabled).toBe(true);
    await toList();
    await act(async () => answer(json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 })));
    await go("foundry");
    await waitFor(() => expect(area().value).toBe(loaded.text));
    const opened = within(block("foundry")).getByText("Pull request opened:");
    expect(within(opened.parentElement!).getByRole("link", { name: "PR #42" })).toBeDefined();
    edit();
    expect(propose().disabled).toBe(true);
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(1);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("still says a proposal may have run, and holds its text, after the row closes and opens again", async () => {
    const lost = "github said: Internal Server Error";
    await showConfig({ [`POST ${path}`]: () => json(500, { error: lost }) });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText(lost);
    await reopen();
    await waitFor(() => expect(area().value).toBe(loaded.text));
    expect(within(block("foundry")).getByText(lost)).toBeDefined();
    edit();
    expect(propose().disabled).toBe(true);
  });

  it.each([
    [422, { error: "nothing changed" }],
    [503, { error: "this machine no longer acts as coordinator, so nothing was read or changed; send it again" }],
  ])("keeps holding a text that opened a pull request after a later proposal of another text gets a %i, here and after the row reopens", async (status, refusal) => {
    const other = "factory:\n  base: trunk\n";
    const daemon = await showConfig({
      [`POST ${path}`]: (init) =>
        (JSON.parse(init.body as string) as { text: string }).text === edited ? json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 }) : json(status, refusal),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    edit(other);
    fireEvent.click(propose());
    await within(block("foundry")).findByText(refusal.error);
    edit();
    expect(propose().disabled).toBe(true);
    await reopen();
    await waitFor(() => expect(area().value).toBe(loaded.text));
    edit();
    expect(propose().disabled).toBe(true);
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(2);
  });

  it("keeps holding a text that may have opened a pull request after a later proposal of another text is refused", async () => {
    const other = "factory:\n  base: trunk\n";
    await showConfig({
      [`POST ${path}`]: (init) => ((JSON.parse(init.body as string) as { text: string }).text === edited ? json(500, { error: "github said: Internal Server Error" }) : json(422, { error: "nothing changed" })),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("github said: Internal Server Error");
    edit(other);
    fireEvent.click(propose());
    await within(block("foundry")).findByText("nothing changed");
    edit();
    expect(propose().disabled).toBe(true);
  });

  it("drops a refusal that says nothing ran once the row closes and opens again", async () => {
    await showConfig({ [`POST ${path}`]: () => json(422, { error: "nothing changed" }) });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("nothing changed");
    await reopen();
    await waitFor(() => expect(area().value).toBe(loaded.text));
    expect(within(block("foundry")).queryByText("nothing changed")).toBeNull();
    edit();
    expect(propose().disabled).toBe(false);
  });

  it.each([
    ["no url", { number: 42 }],
    ["no number", { url: "https://github.com/o/foundry/pull/42" }],
  ])("says a 200 with %s may have opened a pull request, links nothing, and holds Propose change for that text", async (_, answer) => {
    await showConfig({ [`POST ${path}`]: () => json(200, answer) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText("the answer did not name the pull request it opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again"));
    expect(within(block("foundry")).queryByText("Pull request opened:")).toBeNull();
    expect(propose().disabled).toBe(true);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("says a proposal whose answer never arrived may have opened a pull request, and holds Propose change for that text", async () => {
    await showConfig({
      [`POST ${path}`]: () => {
        throw new TypeError("Failed to fetch");
      },
    });
    edit();
    fireEvent.click(propose());
    expect(await within(block("foundry")).findByText("the answer did not arrive, so a pull request may have been opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again")).toBeDefined();
    expect(within(block("foundry")).queryByText("Failed to fetch")).toBeNull();
    expect(propose().disabled).toBe(true);
  });

  it("offers Propose change again for the same text after an answer that says nothing ran", async () => {
    const daemon = await showConfig({
      [`POST ${path}`]: () => json(503, { error: "this machine no longer acts as coordinator, so nothing was read or changed; send it again" }),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("this machine no longer acts as coordinator, so nothing was read or changed; send it again");
    expect(propose().disabled).toBe(false);
    fireEvent.click(propose());
    await waitFor(() => expect(posts(configReads(daemon.reads))).toHaveLength(2));
  });

  it("reads the config again after the default branch moved with the config unchanged, keeps the edit, and proposes it on the new head", async () => {
    let current: FactoryConfig = loaded;
    let refuse = true;
    const daemon = await showConfig({
      [`GET ${path}`]: () => json(200, current),
      [`POST ${path}`]: () => (refuse ? json(409, { error: "the default branch moved since you read the config: look again" }) : json(200, { url: "https://github.com/o/foundry/pull/43", number: 43 })),
    });
    edit();
    current = { ...loaded, head: "def456" };
    fireEvent.click(propose());
    await within(block("foundry")).findByText("the default branch moved since you read the config: look again");
    await waitFor(() => expect(daemon.reads.filter((c) => c.url === path && c.method === "GET")).toHaveLength(2));
    expect(area().value).toBe(edited);
    await waitFor(() => expect(propose().disabled).toBe(false));
    refuse = false;
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    expect(posts(configReads(daemon.reads)).at(-1)).toEqual({ url: path, method: "POST", body: { text: edited, head: "def456" } });
    expect(within(block("foundry")).queryByText(/changed since you read it/)).toBeNull();
  });

  it("holds an edit made on the old config when the default branch moved and the config changed, and shows the config as it now reads", async () => {
    const changed = "factory:\n  base: main\n  gate: [x]\n";
    let current: FactoryConfig = loaded;
    const daemon = await showConfig({
      [`GET ${path}`]: () => json(200, current),
      [`POST ${path}`]: (init) =>
        (JSON.parse(init.body as string) as { head: string }).head === "abc123"
          ? json(409, { error: "the default branch moved since you read the config: look again" })
          : json(200, { url: "https://github.com/o/foundry/pull/44", number: 44 }),
    });
    edit();
    current = { ...loaded, text: changed, head: "def456" };
    fireEvent.click(propose());
    const notice = await within(block("foundry")).findByText("The config on main changed since you read it, and your edit does not have those changes. Propose change waits until you edit it again. It now reads:");
    before(area(), notice);
    expect(within(block("foundry")).getByLabelText("Factory config on main").textContent).toBe(changed);
    expect(area().value).toBe(edited);
    expect(propose().disabled).toBe(true);
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(1);
    const merged = "factory:\n  base: develop\n  gate: [x]\n";
    edit(merged);
    expect(propose().disabled).toBe(false);
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    expect(posts(configReads(daemon.reads)).at(-1)).toEqual({ url: path, method: "POST", body: { text: merged, head: "def456" } });
    expect(within(block("foundry")).queryByText(/changed since you read it/)).toBeNull();
  });

  it("shows the new config in place of a text put back as it loaded while the config was read again", async () => {
    const changed = "factory:\n  base: main\n  gate: [x]\n";
    let answer: (response: Response) => void = () => {};
    let reads = 0;
    await showConfig({
      [`GET ${path}`]: () => (++reads === 1 ? json(200, loaded) : new Promise<Response>((resolve) => (answer = resolve))),
      [`POST ${path}`]: () => json(409, { error: "the default branch moved since you read the config: look again" }),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("the default branch moved since you read the config: look again");
    await waitFor(() => expect(reads).toBe(2));
    edit(loaded.text);
    await act(async () => answer(json(200, { ...loaded, text: changed, head: "def456" })));
    await waitFor(() => expect(area().value).toBe(changed));
    expect(propose().disabled).toBe(true);
    expect(within(block("foundry")).queryByText(/changed since you read it/)).toBeNull();
  });

  it("reads the config afresh when the row is closed and opened again", async () => {
    let current: FactoryConfig = loaded;
    const daemon = await showConfig({ [`GET ${path}`]: () => json(200, current) });
    current = { ...loaded, text: "factory:\n  base: trunk\n", head: "def456" };
    await toList();
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
    await go("foundry");
    await waitFor(() => expect(area().value).toBe("factory:\n  base: trunk\n"));
    expect(configReads(daemon.reads)).toHaveLength(2);
  });
});

describe("SettingsProjects: the table of a project's runs", () => {
  const demo: Project = { id: "p1", name: "demo", repo: "https://github.com/o/demo.git" };
  const status = (over: Partial<FactoryStatus> = {}): Record<string, FactoryStatus> => ({ p1: { ...factoryStatus("p1", {}).p1, ...over } });
  const live = liveRun({ run: "o__demo__42__1", title: "Rework the form", step: "building", machine: ME, minutes_used: 17, pr_url: "https://github.com/o/demo/pull/43" });
  const stuck = heldUp({ run: "o__demo__7__1", kind: "stuck", reason: "the gate failed", machine: ME });
  const HEADERS = ["Run", "Where", "Step", "Time", "Pull request", "Workspace"];
  const table = () => within(block("demo")).getByRole("table", { name: "Runs for demo" });
  const headers = () => within(table()).queryAllByRole("columnheader").map((h) => h.textContent);
  const every = async (statuses: Record<string, FactoryStatus> | undefined) => {
    fakeDaemon({
      "GET /api/projects/p1/merge-queue": () => json(200, { open: true }),
      "GET /api/projects/p1/factory-config": () => json(200, { path: ".dw/config.yml", branch: "main", text: "factory:\n  gate: [x]\n", head: "abc123", limits: [] }),
    });
    await show({ projects: [demo], factory: { p1: both.p1 }, machines: [machine(ME, "studio")], projectHost: { p1: { kind: "vims", on: true, paused: false, login: "bot", template: "tpl", gate_template: "" } }, statuses }, "demo");
    await within(block("demo")).findByTestId("merge-queue-block");
    await within(block("demo")).findByRole("textbox", { name: "Factory config for demo" });
  };
  const sections = () => [
    input("Director login for demo"),
    within(block("demo")).getByRole("group", { name: "Allowed machines for demo" }),
    within(block("demo")).getByTestId("vims-block"),
    within(block("demo")).getByTestId("merge-queue-block"),
    within(block("demo")).getByTestId("factory-config-block"),
  ];

  it("is named for the project, heads each column, and holds none of the settings, which follow it in order", async () => {
    await every(status({ runs: [live], held_up: [stuck] }));
    expect(headers()).toEqual(HEADERS);
    expect(within(table()).getAllByRole("columnheader").every((h) => h.getAttribute("scope") === "col")).toBe(true);
    for (const role of ["switch", "textbox", "checkbox", "combobox", "button"]) expect(within(table()).queryAllByRole(role)).toEqual([]);
    expect(input("Director login for demo").closest("table")).toBeNull();
    let before: Element = table();
    for (const section of sections()) {
      expect(section.closest("table")).toBeNull();
      expect(before.compareDocumentPosition(section) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      before = section;
    }
  });

  it("puts each header over the cells it names", async () => {
    await every(status({ runs: [live] }));
    const at = (name: string) => Array.from(table().querySelectorAll("thead > tr > *")).findIndex((cell) => cell.textContent === name);
    const cells = Array.from(table().querySelectorAll("[data-child] > td"));
    expect(cells).toHaveLength(table().querySelectorAll("thead > tr > *").length);
    expect(HEADERS.slice(0, 5).map((name) => cells[at(name)].textContent)).toEqual(["Rework the form#42", "studio", "building", "17 min", "PR #43"]);
    expect(cells[at("Workspace")].textContent).toContain("workspace not here yet");
  });

  it("keeps its headers when every run is held up", async () => {
    await every(status({ held_up: [stuck] }));
    expect(headers()).toEqual(HEADERS);
  });

  it.each([
    ["No status yet.", undefined],
    ["No runs right now.", status()],
  ])("holds only the row %s, with no header, when there is no run", async (text, statuses) => {
    await every(statuses);
    expect(headers()).toEqual([]);
    expect(within(table()).getAllByRole("row").map((row) => row.textContent)).toEqual([text]);
    for (const section of sections()) expect(section.closest("table")).toBeNull();
  });
});
