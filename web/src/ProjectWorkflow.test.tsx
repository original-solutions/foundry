import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { directorDefaults } from "./directorApi";
import { FactoryContext } from "./factory";
import { emptyState } from "./fleet";
import { FACTORY_DEFAULTS } from "./generated/limits";
import type { MachineView } from "./fleet";
import type { FactoryConfig } from "./generated/rest";
import type { ProjectFactory, SharedSettings } from "./generated/wire";
import { SettingsPage } from "./SettingsPage";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Routes } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

const projects = [
  { id: "p1", name: "demo", repo: "/tmp/demo.git" },
  { id: "p2", name: "foundry", repo: "https://github.com/o/foundry.git" },
];
const own: ProjectFactory = { on: true, logins: [], paused: false, priority: "normal" };
const config: FactoryConfig = { text: "factory:\n", head: "abc", branch: "main", errors: [], gate: { commands: 5, in_ci: false }, review: "review-gate" };
const on = { ...directorDefaults, needs_info: "draft" as const, stuck_retry: "draft" as const };
const CONFIG = "GET /api/projects/p2/factory-config";

async function open(given: { read?: Partial<FactoryConfig>; settings?: Partial<SharedSettings>; routes?: Routes; path?: string; synced?: boolean } = {}) {
  const daemon = fakeDaemon({
    "GET /api/factory": () => json(200, { settings: FACTORY_DEFAULTS, projects: [] }),
    [CONFIG]: () => json(200, { ...config, ...given.read }),
    ...given.routes,
  });
  const state = { ...emptyState, synced: given.synced ?? true, settings: settings({ projects, project_factory: { p2: own }, director: on, ...given.settings }), held: { m0: { logins: ["bot"], skill: true, default: "bot", gateway: { key: true, management: false }, vims: null } } };
  const keeper: MachineView = { id: "m0", name: "keeper", listed: true, status: "online", sample: null, workspaces: [] };
  const view = await renderApp(
    <FactoryContext.Provider value={state.settings.project_factory}>
      <SettingsPage {...pageProps({ state, machines: [keeper] })} />
    </FactoryContext.Provider>,
    given.path ?? "/settings/projects/p2/workflow",
  );
  return { ...view, daemon };
}

const page = () => screen.getByRole("region", { name: "foundry · Workflow" });
const stage = (name: string) => within(page()).getByRole("region", { name });
const stages = () =>
  within(page())
    .getAllByRole("region")
    .map((region) => within(region).getByRole("heading", { level: 3 }).textContent);
const settled = () => waitFor(() => expect(within(page()).queryByText("Reading the factory config…")).toBeNull());
const words = (name: string) => [...stage(name).querySelectorAll("p")].map((p) => p.textContent);
const link = (part: HTMLElement, name: string) => within(part).getByRole("link", { name }).getAttribute("href");
const reviewers = () => within(stage("Review")).getAllByRole("listitem").map((row) => [...row.querySelectorAll("p, [data-role]")].map((el) => el.textContent));

describe("ProjectWorkflow", () => {
  it("shows the seven rows in order, in the spec's words, from the project's settings and its config", async () => {
    await open({ settings: { project_factory: { p2: { ...own, merge_queue: "auto" } } }, read: { review: "shadow" } });
    await settled();
    expect(stages()).toEqual(["Intake", "Build", "Gate", "Review", "Land", "Recover", "Issues"]);
    expect(words("Intake")).toEqual(["Approval, triage", "A person asked for the work, and it can be built."]);
    expect(words("Build")).toEqual(["factory-build", "The skill that opens the pull request."]);
    expect(words("Gate")).toEqual(["5 commands from .dw/config.yml", "A change goes back to Build when one fails."]);
    expect(reviewers()).toEqual([
      ["Review Gate", "Built in", "Decides"],
      ["Council", "Built in · runs beside Review Gate", "Advises"],
    ]);
    expect(words("Land")).toEqual(["Merge queue: automatic", "The Release Manager sets the order."]);
    expect(words("Recover")).toEqual(["Director", "Drafts an answer when a run stops. A person can always step in."]);
    expect(words("Issues")).toEqual(["GitHub Issues", "The issues of o/foundry on GitHub."]);
    expect(within(page()).queryByRole("alert")).toBeNull();
  });

  it("marks Projects open in the settings menu", async () => {
    await open();
    const nav = screen.getByRole("navigation", { name: "Settings" });
    expect(within(nav).getByRole("link", { name: /^Projects/ }).getAttribute("aria-current")).toBe("page");
  });

  it("goes back to the project", async () => {
    await open();
    expect(link(page(), "Back to foundry")).toBe("/settings/projects#project:p2");
    expect(link(page(), "Projects")).toBe("/settings/projects");
  });

  it.each([
    [{ commands: 1, in_ci: false }, ["1 command from .dw/config.yml", "A change goes back to Build when it fails."]],
    [{ commands: 2, in_ci: false }, ["2 commands from .dw/config.yml", "A change goes back to Build when one fails."]],
    [{ commands: 0, in_ci: true }, ["CI is the gate", "A change goes back to Build when a check fails."]],
    [{ commands: 3, in_ci: true }, ["CI is the gate", "A change goes back to Build when a check fails."]],
  ])("reads the gate %j", async (gate, lines) => {
    await open({ read: { gate } });
    await settled();
    expect(words("Gate")).toEqual(lines);
  });

  it.each([
    ["review-gate", [["Review Gate", "Built in", "Decides"]]],
    ["council", [["Council", "Built in", "Decides"]]],
  ] as const)("reads the reviewers of review: %s", async (review, rows) => {
    await open({ read: { review } });
    await settled();
    expect(reviewers()).toEqual(rows);
  });

  it.each([
    ["off", true, "Merge queue: off", "A pull request merges without waiting in a queue."],
    [undefined, true, "Merge queue: off", "A pull request merges without waiting in a queue."],
    ["press", true, "Merge queue: when I press", "The Release Manager sets the order."],
    ["press", undefined, "Merge queue: when I press", "The Release Manager sets the order."],
    ["auto", false, "Merge queue: automatic", "The queue's own rules set the order."],
  ] as const)("reads the merge queue %s with the Release Manager %s", async (merge_queue, release_manager, value, help) => {
    await open({ settings: { project_factory: { p2: { ...own, ...(merge_queue && { merge_queue }), ...(release_manager !== undefined && { release_manager }) } } } });
    expect(words("Land")).toEqual([value, help]);
  });

  it.each([
    ["paused", { ...on, paused: true }, "paused", ["The Director is paused", "A run that stops waits for a person."]],
    ["paused with nothing to do", { ...on, needs_info: "off", stuck_retry: "off", disputed_finding: "off", paused: true }, "paused", ["The Director is paused", "A run that stops waits for a person."]],
    ["running with nothing to do", { ...on, needs_info: "off", stuck_retry: "off", disputed_finding: "off" }, "needs_info", ["The Director is set to do nothing", "A run that stops waits for a person."]],
    ["never set", undefined, "needs_info", ["The Director is set to do nothing", "A run that stops waits for a person."]],
    ["ruling only", { ...on, needs_info: "off", stuck_retry: "off", disputed_finding: "rule" }, "paused", ["Director", "Rules on a finding a run disputes. A person can always step in."]],
    ["drafting both", on, "paused", ["Director", "Drafts an answer when a run stops. A person can always step in."]],
    ["drafting answers only", { ...on, stuck_retry: "off" }, "paused", ["Director", "Drafts an answer when a run needs info. A person can always step in."]],
    ["drafting retries only", { ...on, needs_info: "off" }, "paused", ["Director", "Drafts a retry when a run is stuck on a fault that is not its own. A person can always step in."]],
    ["sending retries only", { ...on, needs_info: "off", stuck_retry: "send" }, "paused", ["Director", "Sends a retry when a run is stuck on a fault that is not its own. A person can always step in."]],
    [
      "drafting answers and sending retries",
      { ...on, stuck_retry: "send" },
      "paused",
      ["Director", "Drafts an answer when a run needs info. Sends a retry when a run is stuck on a fault that is not its own. A person can always step in."],
    ],
    [
      "drafting both and ruling",
      { ...on, disputed_finding: "rule" },
      "paused",
      ["Director", "Drafts an answer when a run stops. Rules on a finding a run disputes. A person can always step in."],
    ],
    [
      "drafting answers and ruling",
      { ...on, stuck_retry: "off", disputed_finding: "rule" },
      "paused",
      ["Director", "Drafts an answer when a run needs info. Rules on a finding a run disputes. A person can always step in."],
    ],
    [
      "sending retries and ruling",
      { ...on, needs_info: "off", stuck_retry: "send", disputed_finding: "rule" },
      "paused",
      ["Director", "Sends a retry when a run is stuck on a fault that is not its own. Rules on a finding a run disputes. A person can always step in."],
    ],
  ] as const)("reads the Director %s, and links to what makes it so", async (_, director, spot, lines) => {
    await open({ settings: { director } });
    expect(words("Recover")).toEqual(lines);
    expect(link(stage("Recover"), "Director")).toBe(`/settings/director#${spot}`);
  });

  it.each([
    ["off where the fleet drafts", on, { needs_info: "off", stuck_retry: "off" }, ["The Director is set to do nothing", "A run that stops waits for a person."]],
    ["drafting where the fleet is off", directorDefaults, { needs_info: "draft", stuck_retry: "draft" }, ["Director", "Drafts an answer when a run stops. A person can always step in."]],
    ["ruling, with the fleet's for the rest", { ...directorDefaults, needs_info: "draft" }, { disputed_finding: "rule" }, ["Director", "Drafts an answer when a run needs info. Rules on a finding a run disputes. A person can always step in."]],
    ["paused by the fleet whatever its own say", { ...on, paused: true }, { needs_info: "draft" }, ["The Director is paused", "A run that stops waits for a person."]],
  ] as const)("reads a project's own Director responses: %s", async (_, director, director_responses, lines) => {
    await open({ settings: { director, project_factory: { p2: { ...own, director_responses } } } });
    expect(words("Recover")).toEqual(lines);
  });

  it("says in words that a project has no review, no queue and a paused Director, with no empty row", async () => {
    await open({ read: { review: "off" }, settings: { director: { ...on, paused: true } } });
    await settled();
    expect(within(stage("Review")).queryAllByRole("listitem")).toHaveLength(0);
    expect(words("Review")).toEqual(["No reviewer", "Nobody reviews a change before it lands."]);
    expect(words("Land")[0]).toBe("Merge queue: off");
    expect(words("Recover")[0]).toBe("The Director is paused");
    expect(stages()).toHaveLength(7);
    for (const name of stages()) for (const line of words(name!)) expect(line!.trim()).not.toBe("");
  });

  it("links each row that is set elsewhere to its setting", async () => {
    await open({ read: { review: "shadow" } });
    await settled();
    expect(link(stage("Gate"), "Factory config")).toBe("/settings/projects#project:p2/factory-config");
    expect(link(stage("Review"), "Open Review Gate")).toBe("/settings/projects#project:p2/factory-config");
    expect(link(stage("Review"), "Open Council")).toBe("/settings/council-gate#correctness_agent");
    expect(link(stage("Land"), "Run settings")).toBe("/settings/projects#project:p2/merge-queue");
    expect(link(stage("Recover"), "Director")).toBe("/settings/director#paused");
    expect(link(stage("Build"), "Change build workflow")).toBe("/settings/projects#project:p2/build-workflow");
    for (const name of ["Intake", "Issues"]) expect(within(stage(name)).queryByRole("link")).toBeNull();
  });

  describe("the build workflow", () => {
    it("names the project's own skill in the Build row", async () => {
      await open({ settings: { project_factory: { p2: { ...own, builder: "acme-build" } } } });
      expect(words("Build")).toEqual(["acme-build", "The skill that opens the pull request."]);
    });

    it("names factory-build for a project with no factory settings", async () => {
      await open({ settings: { project_factory: {} } });
      expect(words("Build")[0]).toBe("factory-build");
    });

    it("lands on the project's Build workflow from the Build row", async () => {
      await open();
      fireEvent.click(within(stage("Build")).getByRole("link", { name: "Change build workflow" }));
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("combobox", { name: "Build workflow for foundry" })));
    });
  });

  it("links an empty review to the config that turns it off", async () => {
    await open({ read: { review: "off" } });
    await settled();
    expect(link(stage("Review"), "Factory config")).toBe("/settings/projects#project:p2/factory-config");
  });

  describe("when the config cannot be read", () => {
    const rest = ["Intake", "Build", "Land", "Recover", "Issues"];
    const { gate: _gate, review: _review, ...older } = config;
    void _gate;
    void _review;

    it("says why, links to the config, and shows the rows that do not need it", async () => {
      await open({ routes: { [CONFIG]: () => json(502, { error: "GitHub answered 500 for o/foundry" }) } });
      await settled();
      const alert = within(page()).getByRole("alert");
      expect(alert.textContent).toContain("The factory config cannot be read, so the gate and the reviewers are not shown.");
      expect(alert.textContent).toContain("GitHub answered 500 for o/foundry");
      expect(link(alert, "Factory config")).toBe("/settings/projects#project:p2/factory-config");
      expect(stages()).toEqual(rest);
    });

    it("lists each reason a config does not load", async () => {
      await open({ routes: { [CONFIG]: () => json(200, { ...older, errors: [{ field: "factory.gate", message: "must be a list" }, { message: "no factory block" }] }) } });
      await settled();
      const alert = within(page()).getByRole("alert");
      expect(within(alert).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["factory.gate: must be a list", "no factory block"]);
      expect(stages()).toEqual(rest);
    });

    it.each([
      ["neither", older],
      ["only the gate", { ...older, gate: config.gate }],
      ["only the review", { ...older, review: "off" }],
      ["a gate with no count", { ...config, gate: { in_ci: false } }],
      ["a review this page does not know", { ...config, review: "later" }],
    ])("says the daemon does not state them when it answers %s", async (_, answer) => {
      await open({ routes: { [CONFIG]: () => json(200, answer) } });
      await settled();
      expect(within(page()).getByRole("alert").textContent).toContain("This daemon does not say what the gate and the review run.");
      expect(stages()).toEqual(rest);
    });

    it("says it is reading while the config is on its way", async () => {
      await open({ routes: { [CONFIG]: () => new Promise<Response>(() => {}) } });
      expect(within(page()).getByRole("status").textContent).toBe("Reading the factory config…");
      expect(within(page()).queryByRole("alert")).toBeNull();
      expect(stages()).toEqual(rest);
    });
  });

  it("asks for no config for a project off GitHub, says so, and links to nothing that is not there", async () => {
    const { daemon } = await open({ path: "/settings/projects/p1/workflow" });
    const demo = screen.getByRole("region", { name: "demo · Workflow" });
    expect(within(demo).getByRole("alert").textContent).toContain("The repository is not on GitHub.");
    expect(within(demo).queryByRole("link", { name: "Factory config" })).toBeNull();
    expect(within(demo).getByRole("region", { name: "Issues" }).textContent).toContain("No issues");
    expect(daemon.reads.some((c) => c.url.includes("factory-config"))).toBe(false);
  });

  it("names a project this fleet does not have, with a way back", async () => {
    await open({ path: "/settings/projects/gone/workflow" });
    expect(screen.getByText("No project gone in this fleet")).toBeDefined();
    expect(link(screen.getByRole("region", { name: "Workflow" }), "Back to Projects")).toBe("/settings/projects");
  });

  it("does not call a project missing before the settings arrive", async () => {
    await open({ path: "/settings/projects/gone/workflow", synced: false });
    expect(screen.queryByText("No project gone in this fleet")).toBeNull();
    expect(screen.getByText("Loading…")).toBeDefined();
  });
});

describe("ProjectWorkflow's links land on the setting", () => {
  const routes: Routes = {
    "GET /api/projects/p2/merge-queue": () => json(200, { open: true }),
    "GET /api/projects/p2/vims-login": () => json(200, {}),
  };
  const follow = async (at: string, name: string, shared: Partial<SharedSettings> = {}) => {
    const view = await open({ routes, read: { review: "shadow" }, settings: shared });
    await settled();
    fireEvent.click(within(stage(at)).getByRole("link", { name }));
    return view;
  };

  it("opens the project from its Workflow page and back again", async () => {
    const { router } = await open({ routes });
    fireEvent.click(within(page()).getByRole("link", { name: "Back to foundry" }));
    const project = await screen.findByRole("region", { name: "foundry" });
    const workflow = within(project).getByRole("link", { name: "Workflow" });
    expect(workflow.getAttribute("href")).toBe("/settings/projects/p2/workflow");
    fireEvent.click(workflow);
    await waitFor(() => expect(page()).toBeDefined());
    expect(router.state.location.pathname).toBe("/settings/projects/p2/workflow");
  });

  it("does not show a gate read earlier when the config cannot be read any more", async () => {
    let reads = 0;
    await open({ path: "/settings/projects#project:p2", routes: { ...routes, [CONFIG]: () => (reads++ === 0 ? json(200, config) : json(502, { error: "GitHub answered 500 for o/foundry" })) } });
    const project = await screen.findByRole("region", { name: "foundry" });
    await within(project).findByRole("textbox", { name: "Factory config for foundry" });
    fireEvent.click(within(project).getByRole("link", { name: "Workflow" }));
    expect((await screen.findByRole("alert")).textContent).toContain("GitHub answered 500 for o/foundry");
    expect(stages()).toEqual(["Intake", "Build", "Land", "Recover", "Issues"]);
  });

  it("focuses the merge queue's mode from Land", async () => {
    await follow("Land", "Run settings");
    await waitFor(() => expect(document.activeElement?.getAttribute("aria-label")).toBe("Merge queue for foundry"));
  });

  it("focuses the factory config from Gate, once it has loaded", async () => {
    await follow("Gate", "Factory config");
    await waitFor(() => expect((document.activeElement as HTMLElement | null)?.dataset.land).toBe("project:p2/factory-config"));
    expect(within(document.activeElement as HTMLElement).getByRole("heading", { name: "Factory config" })).toBeDefined();
  });

  it("focuses the factory config, with the reason it cannot be read, from the alert", async () => {
    await open({ routes: { ...routes, [CONFIG]: () => json(502, { error: "GitHub answered 500 for o/foundry" }) } });
    fireEvent.click(within(await screen.findByRole("alert")).getByRole("link", { name: "Factory config" }));
    await waitFor(() => expect((document.activeElement as HTMLElement | null)?.dataset.land).toBe("project:p2/factory-config"));
    expect(document.activeElement?.textContent).toContain("GitHub answered 500 for o/foundry");
  });

  it("focuses the first mode from Recover when the Director is set to do nothing", async () => {
    await follow("Recover", "Director", { director: { ...on, needs_info: "off", stuck_retry: "off" } });
    await waitFor(() => expect(document.activeElement?.closest("[data-land]")?.getAttribute("data-land")).toBe("needs_info"));
  });

  it("focuses the pause switch from Recover", async () => {
    await follow("Recover", "Director");
    await waitFor(() => expect(document.activeElement?.closest("[data-land]")?.getAttribute("data-land")).toBe("paused"));
  });

  it("focuses the first seat's agent from the council", async () => {
    await follow("Review", "Open Council");
    await waitFor(() => expect(document.activeElement?.closest("[data-land]")?.getAttribute("data-land")).toBe("correctness_agent"));
  });
});
