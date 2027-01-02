import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryOverview } from "./api";
import { emptyState, type FleetState, type MachineView } from "./fleet";
import { COUNCIL_GATE_SINCE, EFFORTS } from "./generated/limits";
import type { AccountRecord, CouncilSeat, CouncilSettings, LensSeat, ProjectFactory } from "./generated/wire";
import { SettingsCouncilGate } from "./SettingsCouncilGate";
import { settingsToFind } from "./settingSpots";
import { ME, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Reply } from "./test-utils";

const seatsOn = vi.hoisted(() => ({ antigravity: false }));

vi.mock("./generated/limits", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./generated/limits")>()),
  get ANTIGRAVITY_SEATS_OPEN() {
    return seatsOn.antigravity;
  },
}));

const { scrollIntoView, animate } = Element.prototype;

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  seatsOn.antigravity = false;
  Element.prototype.scrollIntoView = scrollIntoView;
  Element.prototype.animate = animate;
});

const overview: FactoryOverview = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };
const account = (provider: string, identity: string, email: string, owner = ME) => ({ id: `${owner}-${identity}`, owner, provider, identity, email, directory: "/d", status: "ok", kind: "api_key" }) as unknown as AccountRecord;
const accounts = [account("claude", "c-work", "Work"), account("codex", "x-work", "Work"), account("codex", "x-home", "Home", "other")];
const held = {
  [ME]: { agents: [{ provider: "codex", models: [{ model: "gpt-5.4", efforts: ["medium", "high"] }] }] },
  other: { agents: [{ provider: "codex", models: [{ model: "gpt-6-mini", efforts: ["low"] }] }] },
} as unknown as FleetState["held"];

const members: CouncilSeat[] = [{ account: "c-work" }, { account: "x-work", codex: { model: "gpt-5.4", effort: "high" } }];
const codex = { model: "gpt-5.4", effort: "high" };
const keyboard = { id: "l-1", name: "Accessibility", question: "Can it be used with a keyboard?" };
const ON: CouncilSettings = { members, gate: "advises" };

interface Given {
  council?: CouncilSettings;
  routes?: Record<string, Reply>;
  more?: Partial<FleetState>;
  machines?: MachineView[];
  href?: string;
  narrow?: boolean;
}

async function show({ council = ON, routes = {}, more = {}, machines = [], href, narrow }: Given = {}) {
  if (narrow) vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 358 } as DOMRect);
  let stored = council;
  const daemon = fakeDaemon({
    "GET /api/factory": () => json(200, overview),
    "GET /api/council/members": () => json(200, {}),
    "GET /api/council/seats": () => json(200, {}),
    "POST /api/council/settings": (init) => {
      const sent = JSON.parse(String(init.body)) as CouncilSettings;
      stored = { ...stored, ...sent, ...(sent.lenses && { lenses: sent.lenses.map((l, at) => ({ ...l, id: l.id ?? `new-${at}` })) }) };
      return json(200, { settings: stored });
    },
    ...routes,
  });
  const first = { ...emptyState, synced: true, accounts, held, settings: settings({ council }), ...more };
  let hear: (state: FleetState) => void = () => undefined;
  const Page = () => {
    const [state, setState] = useState<FleetState>(first);
    hear = setState;
    return <SettingsCouncilGate {...pageProps({ state, machines })} />;
  };
  const view = await renderApp(<Page />, href);
  await screen.findByRole("heading", { name: "Council Review Gate" });
  await act(() => new Promise((resolve) => setTimeout(resolve, 10)));
  return {
    ...daemon,
    view,
    hearState: (now: Partial<FleetState>) => act(async () => hear({ ...first, ...now })),
    savedElsewhere: (next: CouncilSettings) => act(async () => hear({ ...first, settings: settings({ seq: 2, council: next }) })),
    posts: () => daemon.reads.filter((c) => c.method === "POST").map((c) => c.body),
  };
}

const gate = () => screen.getByRole("radiogroup", { name: "Council Review Gate" });
const option = (name: string) => within(gate()).getByRole<HTMLButtonElement>("radio", { name });
const picked = () => within(gate()).getByRole("radio", { checked: true }).textContent;
const closed = () => within(gate()).getAllByRole<HTMLButtonElement>("radio").filter((o) => o.disabled).map((o) => o.textContent);
const rows = () => within(screen.getByRole("list", { name: "Review seats" })).getAllByRole("listitem");
const control = (name: string) => screen.getByLabelText(name) as HTMLSelectElement;
const shownIn = (name: string) => control(name).options[control(name).selectedIndex]?.textContent;
const lensesShown = () => rows().map((r) => within(r).getByLabelText(/ lens$/) as HTMLSelectElement).map((s) => s.options[s.selectedIndex]?.textContent);
const click = (el: HTMLElement) => act(async () => fireEvent.click(el));
const press = (name: string | RegExp, within_: Pick<typeof screen, "getByRole"> = screen) => click(within_.getByRole("button", { name }));
const choose = (select: HTMLElement, value: string) => act(async () => fireEvent.change(select, { target: { value } }));
const write = choose;
const bar = () => screen.queryByRole("region", { name: "Pending changes" });
const save = () => press(/^Save/, within(bar()!));
const missing = (kind: string, said: string) => ({ [`GET /api/council/${kind}`]: () => json(200, { missing: said }) });
const factoryConfig = (review: string) => ({ "GET /api/projects/p-1/factory-config": () => json(200, { text: "", head: "h", branch: "main", errors: [], review }) });
const speaks = (protocol: number) => ({ protocols: { other: protocol } });
const acting = [{ id: "other", name: "other", listed: true, status: "online", acting: true, workspaces: [] }] as unknown as MachineView[];

describe("the Council Review Gate page", () => {
  describe("the picker", () => {
    it("turns the gate on and off, a save each", async () => {
      const { posts } = await show({ council: { members } });
      expect(screen.getByText("Council is ready")).toBeDefined();
      expect(screen.getByText("Enable this gate to use the three starting lenses below, with one seat each. You can add or remove lenses and seats.")).toBeDefined();
      expect(within(gate()).getAllByRole("radio").map((o) => o.textContent)).toEqual(["Off", "Advises", "Decides"]);
      expect(picked()).toBe("Off");
      await click(option("Advises"));
      expect(picked()).toBe("Advises");
      expect(screen.getByText("Council reviews alongside Review Gate. Its findings never block a pull request.")).toBeDefined();
      await click(option("Off"));
      expect(picked()).toBe("Off");
      expect(posts()).toEqual([{ gate: "advises" }, { gate: "off" }]);
    });

    it("sends a person without voting members to Council, with no value to pick", async () => {
      await show({ council: {} });
      expect(screen.getByText("Set up Council first")).toBeDefined();
      expect(screen.getByText("Council needs voting members before you can enable this gate. Setting up Council leaves the gate off.")).toBeDefined();
      expect(screen.getByRole("link", { name: "Set up Council" }).getAttribute("href")).toBe("/settings/council");
      expect(screen.queryByRole("radiogroup")).toBeNull();
      expect(rows()).toHaveLength(3);
      expect(screen.getByRole("button", { name: "Add seat" })).toBeDefined();
    });

    it("says what the members lack while Council cannot answer, and offers no picker", async () => {
      await show({ council: { members }, routes: missing("members", "The council cannot answer questions: no machine is signed in to Work.") });
      expect(screen.getByText("Set up Council first")).toBeDefined();
      expect(screen.getByText("No machine is signed in to Work.")).toBeDefined();
      expect(screen.queryByRole("radiogroup")).toBeNull();
    });

    it("stays off and says what is missing while no machine can run the seats", async () => {
      await show({ council: { members }, routes: missing("seats", "No machine can run the council's seats: no machine runs Grok.") });
      expect(screen.getByText("No machine can run the council's seats.")).toBeDefined();
      expect(screen.getByText("No machine runs Grok.")).toBeDefined();
      expect(closed()).toEqual(["Advises", "Decides"]);
      expect(document.getElementById(gate().getAttribute("aria-describedby")!)!.textContent).toContain("No machine runs Grok.");
      expect(rows()).toHaveLength(3);
    });

    it.each(["members", "seats"])("stays off when Foundry could not check the %s", async (kind) => {
      await show({ council: { members }, routes: { [`GET /api/council/${kind}`]: () => json(500, { error: "no" }) } });
      await waitFor(() => expect(screen.getByText(`Foundry could not check the ${kind}.`)).toBeDefined());
      expect(closed()).toEqual(["Advises", "Decides"]);
    });

    it("stays on with a notice when Council can no longer answer, and can still be turned off", async () => {
      const { posts } = await show({ routes: missing("members", "The council cannot answer questions: no machine is signed in to Work.") });
      expect(screen.getByText("Council cannot answer questions. This gate stays on until you turn it off.")).toBeDefined();
      expect(screen.getByText("No machine is signed in to Work.")).toBeDefined();
      expect(closed()).toEqual(["Decides"]);
      await click(option("Off"));
      expect(posts()).toEqual([{ gate: "off" }]);
    });

    it("stays on with a notice when its last member is gone", async () => {
      await show({ council: { gate: "advises" } });
      expect(screen.getByText("Council cannot answer questions. This gate stays on until you turn it off.")).toBeDefined();
      expect(screen.getByText("Council has no voting members.")).toBeDefined();
      expect(closed()).toEqual(["Decides"]);
    });

    it("stays on with a notice when no machine can run the seats", async () => {
      await show({ routes: missing("seats", "No machine can run the council's seats: no machine runs Grok.") });
      expect(screen.getByText("No machine can run these seats, so no review can start.")).toBeDefined();
      expect(screen.getByText("No machine runs Grok.")).toBeDefined();
      expect(closed()).toEqual(["Decides"]);
    });

    it("shows the daemon's refusal and stays as it was", async () => {
      await show({ council: { members }, routes: { "POST /api/council/settings": () => json(422, { error: "No machine can run the council's seats: no machine runs Grok.", field: "gate" }) } });
      await click(option("Advises"));
      expect(screen.getByRole("alert").textContent).toContain("no machine runs Grok");
      expect(picked()).toBe("Off");
    });

    it("asks again what is missing once the seats are saved", async () => {
      const { reads } = await show();
      const count = () => reads.filter((c) => c.url === "/api/council/seats").length;
      const before = count();
      await choose(control("Intent effort"), "low");
      await save();
      await waitFor(() => expect(count()).toBeGreaterThan(before));
    });
  });

  describe("the projects", () => {
    const project = (id: string, name: string, factory: Partial<ProjectFactory>) => ({ id, name, factory });
    const withProjects = (council: CouncilSettings, ...projects: ReturnType<typeof project>[]) => ({
      council,
      more: {
        settings: settings({
          council,
          projects: projects.map(({ id, name }) => ({ id, name })) as FleetState["settings"]["projects"],
          project_factory: Object.fromEntries(projects.map(({ id, factory }) => [id, { on: true, logins: [], paused: false, priority: 2, ...factory } as unknown as ProjectFactory])),
        }),
      },
    });

    it("names each project whose own value differs from the default, and no other", async () => {
      await show(withProjects(ON, project("p-1", "foundry", { council_gate: "off" }), project("p-2", "vims", { council_gate: "advises" }), project("p-3", "site", {})));
      expect(screen.getByText(/On foundry it is off\./)).toBeDefined();
      expect(screen.queryByText(/On vims|On site/)).toBeNull();
      expect(screen.getByRole("link", { name: "Projects" }).getAttribute("href")).toBe("/settings/projects");
    });

    it("names a project that advises while the default is off", async () => {
      await show(withProjects({ members }, project("p-1", "foundry", { council_gate: "off" }), project("p-2", "vims", { council_gate: "advises" })));
      expect(screen.getByText(/On vims it advises\./)).toBeDefined();
      expect(screen.queryByText(/On foundry/)).toBeNull();
    });

    it("says which lens no seat checks where the council decides and the queue merges on its own", async () => {
      const council = { ...ON, seats: [{ lens: "correctness" }, { lens: "intent" }] } as CouncilSettings;
      await show({ ...withProjects(council, project("p-1", "foundry", { merge_queue: "auto" })), routes: factoryConfig("council") });
      expect(await screen.findByText("No seat checks shipping risk. foundry can merge without it.")).toBeDefined();
    });

    it.each([
      ["the council does not decide", "shadow", "auto"],
      ["a person merges", "council", "press"],
    ])("does not say it where %s", async (_, review, queue) => {
      const council = { ...ON, seats: [{ lens: "correctness" }] } as CouncilSettings;
      await show({ ...withProjects(council, project("p-1", "foundry", { merge_queue: queue as ProjectFactory["merge_queue"] })), routes: factoryConfig(review) });
      await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
      expect(screen.queryByText(/No seat checks/)).toBeNull();
    });
  });

  describe("where the council decides", () => {
    const foundry = { id: "p-1", name: "foundry", passed: [41], open_finding: [42, 43], in_review: [44] };
    const site = { id: "p-3", name: "site" };
    const decides = (answer: object, post: Reply = () => json(200, { saved: true })): Record<string, Reply> => ({ "GET /api/council/decides": () => json(200, answer), "POST /api/council/decides": post });
    const projects = (own: Partial<Record<"p-1" | "p-3", Partial<ProjectFactory>>>, council: CouncilSettings = ON) => ({
      council,
      more: {
        settings: settings({
          council,
          projects: [
            { id: "p-1", name: "foundry", repo: "https://github.com/acme/foundry" },
            { id: "p-3", name: "site", repo: "https://github.com/acme/site" },
          ] as FleetState["settings"]["projects"],
          project_factory: own as Record<string, ProjectFactory>,
        }),
      },
    });
    const dialog = () => screen.getByRole("dialog", { name: "Make Council the only gate?" });
    const agree = () => within(dialog()).getByRole<HTMLButtonElement>("button", { name: "Let Council decide" });
    const ask = async (answer: object, post?: Reply) => {
      const shown = await show({ ...projects({}), routes: decides(answer, post) });
      await click(option("Decides"));
      await waitFor(() => expect(within(dialog()).queryByText("Reading the pull requests…")).toBeNull());
      return shown;
    };
    const pulls = (name: string) => within(within(dialog()).getByRole("list", { name })).getAllByRole("link").map((a) => [a.textContent, a.getAttribute("href")]);

    it("names each project and the pull requests that stay with Review Gate, and saves nothing", async () => {
      const { posts } = await ask({ projects: [foundry, site] });
      expect(within(dialog()).getByText("Review Gate stops running on foundry and site, except on the pull requests that stay with it.")).toBeDefined();
      expect(pulls("Passed by Review Gate on foundry")).toEqual([["#41", "https://github.com/acme/foundry/pull/41"]]);
      expect(pulls("With an open finding on foundry").map(([pr]) => pr)).toEqual(["#42", "#43"]);
      expect(pulls("In Review Gate now on foundry").map(([pr]) => pr)).toEqual(["#44"]);
      expect(within(dialog()).getByText("These can still merge on that pass.", { exact: false })).toBeDefined();
      expect(within(dialog()).getByText("These go back to Review Gate.", { exact: false })).toBeDefined();
      expect(within(dialog()).getByText("These finish with Review Gate.", { exact: false })).toBeDefined();
      expect(within(dialog()).getAllByText("No pull request stays with Review Gate.")).toHaveLength(1);
      await press("Cancel", within(dialog()));
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(posts()).toEqual([]);
      expect(picked()).toBe("Advises");
    });

    it("sends the projects the person agreed to, once", async () => {
      const { reads } = await ask({ projects: [foundry, site] });
      await click(agree());
      expect(reads.filter((c) => c.method === "POST").map((c) => [c.url, c.body])).toEqual([["/api/council/decides", { projects: ["p-1", "p-3"] }]]);
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    it("stays open with the daemon's refusal", async () => {
      await ask({ projects: [foundry] }, () => json(422, { error: "foundry has changed.", field: "council_gate" }));
      await click(agree());
      expect(within(dialog()).getByRole("alert").textContent).toBe("foundry has changed.");
      expect(agree().disabled).toBe(false);
    });

    it("cannot be confirmed while the council is refused, and says why", async () => {
      await ask({ projects: [], refused: "No machine can run the council's seats: no machine runs Grok." });
      expect(within(dialog()).getByRole("alert").textContent).toContain("no machine runs Grok");
      expect(agree().disabled).toBe(true);
    });

    it("names a project it cannot be chosen for, and changes the others", async () => {
      const { posts } = await ask({ projects: [site], left: [{ id: "p-1", name: "foundry", why: "foundry sets review in .dw/config.yml." }] });
      expect(within(within(dialog()).getByRole("region", { name: "Not changed" })).getByText("foundry sets review in .dw/config.yml.")).toBeDefined();
      await click(agree());
      expect(posts()).toEqual([{ projects: ["p-3"] }]);
    });

    it("says so when it can be chosen for no project", async () => {
      await ask({ projects: [] });
      expect(within(dialog()).getByText("Council advises on no project it can decide for. Choose Advises first.")).toBeDefined();
      expect(agree().disabled).toBe(true);
    });

    it("offers to read again when the pull requests could not be read", async () => {
      let answers = 0;
      await show({ ...projects({}), routes: { ...decides({}), "GET /api/council/decides": () => (answers++ === 0 ? json(500, { error: "no" }) : json(200, { projects: [site] })) } });
      await click(option("Decides"));
      await waitFor(() => expect(within(dialog()).getByRole("alert")).toBeDefined());
      expect(agree().disabled).toBe(true);
      await press("Try again", within(dialog()));
      await waitFor(() => expect(agree().disabled).toBe(false));
    });

    it("says the council is the only gate, and on which projects", async () => {
      await show(projects({ "p-1": { council_gate: "decides" }, "p-3": { council_gate: "off" } }));
      const panel = screen.getByRole("region", { name: "Council is the only gate" });
      expect(within(panel).getByText("Review Gate does not run. A Council finding sends the pull request back.")).toBeDefined();
      expect(panel.textContent).toContain("On foundry.");
      expect(panel.textContent).not.toContain("site");
      expect(within(panel).getByRole("link", { name: "Change in Projects" }).getAttribute("href")).toBe("/settings/projects");
      expect(screen.getByText(/Council makes the final decision on foundry\. Review Gate makes it elsewhere\./)).toBeDefined();
    });

    const inFile = (answer: object, id = "p-1"): Record<string, Reply> => ({ [`GET /api/projects/${id}/factory-config`]: () => json(200, { text: "", head: "h", branch: "main", errors: [], ...answer }) });

    it.each([
      ["sets Review Gate", { review: "review-gate", review_set: true }],
      ["sets a shadow review", { review: "shadow", review_set: true }],
      ["sets no review", { review: "off" }],
    ])("does not say so of a project whose file %s", async (_, answer) => {
      const own = { council_gate: "decides" } as const;
      await show({ ...projects({ "p-1": own, "p-3": own }), routes: { ...inFile(answer), ...inFile({ review: "council" }, "p-3") } });
      await waitFor(() => expect(screen.getByRole("region", { name: "Council is the only gate" }).textContent).toContain("On site."));
      expect(screen.getByText(/Council makes the final decision on site\. Review Gate makes it elsewhere\./)).toBeDefined();
    });

    it("has no such panel where the file of the only project overrides its value", async () => {
      await show({ ...projects({ "p-1": { council_gate: "decides" } }), routes: inFile({ review: "review-gate", review_set: true }) });
      await waitFor(() => expect(screen.queryByText("Council is the only gate")).toBeNull());
      expect(screen.getByText(/Review Gate makes the final decision\./)).toBeDefined();
    });

    it.each([
      ["sets Council too", { review: "council", review_set: true }],
      ["was read before the value changed", { review: "shadow" }],
    ])("still says so where the file %s", async (_, answer) => {
      await show({ ...projects({ "p-1": { council_gate: "decides" } }), routes: inFile(answer) });
      await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
      expect(screen.getByRole("region", { name: "Council is the only gate" }).textContent).toContain("On foundry.");
    });

    it("says it while the default is off too", async () => {
      await show(projects({ "p-1": { council_gate: "decides" } }, { members }));
      expect(screen.getByRole("region", { name: "Council is the only gate" })).toBeDefined();
      expect(picked()).toBe("Off");
    });

    it("has no such panel where the council only advises", async () => {
      await show(projects({ "p-1": { council_gate: "advises" } }));
      expect(screen.queryByText("Council is the only gate")).toBeNull();
    });

    it("says which lens no seat checks as soon as the project's own value is Decides", async () => {
      const council = { ...ON, seats: [{ lens: "correctness" }, { lens: "intent" }] } as CouncilSettings;
      await show({ ...projects({ "p-1": { council_gate: "decides", merge_queue: "auto" } }, council), routes: factoryConfig("shadow") });
      expect(await screen.findByText("No seat checks shipping risk. foundry can merge without it.")).toBeDefined();
    });
  });

  describe("the seats", () => {
    const four: CouncilSettings = { ...ON, seats: [{ lens: "correctness" }, { lens: "shipping_risk" }, { lens: "correctness", codex }, { lens: "intent" }] };

    it("lists each seat with its lens, agent and account, model and effort", async () => {
      await show({ council: { ...ON, seats: [{ lens: "correctness", account: "c-work" }, { lens: "intent", account: "x-work", codex }] } });
      expect(lensesShown()).toEqual(["Correctness", "Intent"]);
      expect(shownIn("Correctness agent and account")).toBe("Claude · Work");
      await waitFor(() => expect(control("Correctness model").textContent).toBe("Factory (opus)"));
      expect(shownIn("Correctness effort")).toBe("Factory (high)");
      expect(shownIn("Intent agent and account")).toBe("Codex · Work");
      expect(control("Intent model").value).toBe("gpt-5.4");
      expect(control("Intent effort").value).toBe("high");
      expect(bar()).toBeNull();
    });

    it("lists the three built-in lenses when nothing is stored, and numbers seats that share one", async () => {
      const { view } = await show({ href: "/settings/council-gate" });
      expect(lensesShown()).toEqual(["Correctness", "Shipping risk", "Intent"]);
      view.unmount();
      await show({ council: four });
      expect(screen.getAllByRole("button", { name: /^Remove / }).map((b) => b.getAttribute("aria-label"))).toEqual(["Remove Correctness 1", "Remove Shipping risk", "Remove Correctness 2", "Remove Intent"]);
    });

    it("saves one changed seat in a list that keeps every other seat as it is stored", async () => {
      const later = { provider: "antigravity", model: "gemini-3-pro" } as CouncilSeat["agent"];
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "correctness", account: "c-work" }, { lens: "intent", agent: later, account: "g-work" }, { lens: "shipping_risk", codex }] } });
      await choose(control("Correctness effort"), "low");
      expect(within(bar()!).getByText("1 pending change")).toBeDefined();
      expect(within(bar()!).getByText("Changed seat 01 (Correctness).")).toBeDefined();
      await save();
      expect(posts()).toEqual([{ seats: [{ lens: "correctness", effort: "low", account: "c-work" }, { lens: "intent", agent: later, account: "g-work" }, { lens: "shipping_risk", codex, account: "" }] }]);
      expect(bar()).toBeNull();
      expect(screen.getByText("Shadow review settings saved. All three seats will review the next pull request.")).toBeDefined();
    });

    it("says the seats wait for the gate when they are saved while it is off", async () => {
      await show({ council: { members } });
      await choose(control("Correctness effort"), "low");
      await save();
      expect(screen.getByText("Shadow review settings saved. The seats review once the gate is on.")).toBeDefined();
    });

    it("clears the account of a seat that changes its agent, asks for a model and an effort, and keeps the Claude model beside them", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "correctness", account: "c-work", model: "opus" }] } });
      await choose(control("Correctness agent and account"), "codex|");
      await save();
      expect(within(rows()[0]!).getByText("Choose a Codex model and an effort for this seat.")).toBeDefined();
      await choose(control("Correctness model"), "gpt-5.4");
      await choose(control("Correctness effort"), "medium");
      await save();
      expect(posts()).toEqual([{ seats: [{ lens: "correctness", model: "opus", codex: { model: "gpt-5.4", effort: "medium" }, account: "" }] }]);
    });

    it("keeps the Claude model and effort stored beside a Codex seat's own when that seat changes", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent", model: "opus", effort: "max", codex }] } });
      await choose(control("Intent effort"), "medium");
      await save();
      expect(posts()).toEqual([{ seats: [{ lens: "intent", model: "opus", effort: "max", codex: { model: "gpt-5.4", effort: "medium" }, account: "" }] }]);
    });

    it("brings the stored Claude model and effort back when a seat returns to Claude", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent", model: "opus", effort: "max", codex }] } });
      await choose(control("Intent agent and account"), "claude|");
      expect([control("Intent model").textContent, control("Intent effort").value]).toEqual(["opus", "max"]);
      await save();
      expect((posts()[0] as CouncilSettings).seats).toEqual([expect.objectContaining({ lens: "intent", model: "opus", effort: "max" })]);
      expect((posts()[0] as CouncilSettings).seats?.[0]).not.toHaveProperty("codex");
    });

    it("clears a Claude seat's stored model and effort when the factory's are chosen", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent", model: "opus", effort: "max" }] } });
      await choose(control("Intent effort"), "");
      expect(control("Intent effort").value).toBe("");
      await click(control("Intent model"));
      await click(within(screen.getByTestId("model-picker-popover")).getByRole("button", { name: /^Factory/ }));
      expect(control("Intent model").textContent).toBe("Factory (opus)");
      await save();
      expect(posts()).toEqual([{ seats: [{ lens: "intent", account: "" }] }]);
    });

    it("sends nothing while a seat is half chosen", async () => {
      const { posts } = await show();
      await choose(control("Intent agent and account"), "codex|x-work");
      await save();
      expect(posts()).toEqual([]);
      expect(screen.getAllByText("Choose a Codex model and an effort for this seat.")).toHaveLength(1);
      await choose(control("Intent agent and account"), "claude|");
      expect(bar()).toBeNull();
    });

    it("offers the models of the machines signed in to the chosen account, and every one for none", async () => {
      await show();
      const offered = () => [...control("Intent model").options].map((o) => o.value).filter(Boolean);
      await choose(control("Intent agent and account"), "codex|x-home");
      expect(offered()).toEqual(["gpt-6-mini"]);
      await choose(control("Intent agent and account"), "codex|");
      expect(offered().sort()).toEqual(["gpt-5.4", "gpt-6-mini"]);
    });

    it("takes a typed Grok model with an effort, and posts both", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent" }] } });
      await choose(control("Intent agent and account"), "grok|");
      const typed = control("Intent model") as unknown as HTMLInputElement;
      await write(typed, "grok-5");
      await act(async () => fireEvent.blur(typed));
      await choose(control("Intent effort"), "high");
      await save();
      expect(posts()).toEqual([{ seats: [{ lens: "intent", agent: { provider: "grok", model: "grok-5", effort: "high" }, account: "" }] }]);
    });

    describe("on Grok while machines report its models", () => {
      const reporting = (...models: string[]) => ({ agents: [{ provider: "grok", models: models.map((model) => ({ model })) }] });
      const more = { held: { [ME]: reporting("grok-4.7"), other: reporting("grok-4.7", "grok-4.6") } as unknown as FleetState["held"] };
      const listed = (name: string) => [...control(name).options].map((o) => o.textContent);

      it("offers every reported model with every effort, and posts the one picked", async () => {
        const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent" }] }, more });
        await choose(control("Intent agent and account"), "grok|");
        expect(listed("Intent model")).toEqual(["Choose a model", "grok-4.7", "grok-4.6"]);
        expect([...control("Intent effort").options].map((o) => o.value).filter(Boolean)).toEqual([...EFFORTS]);
        await choose(control("Intent model"), "grok-4.6");
        await choose(control("Intent effort"), "max");
        await save();
        expect(posts()).toEqual([{ seats: [{ lens: "intent", agent: { provider: "grok", model: "grok-4.6", effort: "max" }, account: "" }] }]);
      });

      it("keeps a stored model no machine reports, also on save", async () => {
        const agent = { provider: "grok", model: "grok-4.5", effort: "high" } as const;
        const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent", agent }] }, more });
        expect(control("Intent model").value).toBe("grok-4.5");
        expect(listed("Intent model")).toEqual(["Choose a model", "grok-4.7", "grok-4.6", "grok-4.5"]);
        await choose(control("Intent effort"), "low");
        await save();
        expect((posts()[0] as CouncilSettings).seats).toEqual([expect.objectContaining({ lens: "intent", agent: { ...agent, effort: "low" } })]);
      });
    });

    it("asks an Antigravity seat for a model alone once those seats are open", async () => {
      seatsOn.antigravity = true;
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent" }] } });
      await choose(control("Intent agent and account"), "antigravity|");
      await save();
      expect(screen.getByText("Choose an Antigravity model for this seat.")).toBeDefined();
      expect(control("Intent effort").matches(":disabled")).toBe(true);
      const typed = control("Intent model") as unknown as HTMLInputElement;
      await write(typed, "gemini-3-pro");
      await act(async () => fireEvent.blur(typed));
      await save();
      expect(posts()).toEqual([{ seats: [{ lens: "intent", agent: { provider: "antigravity", model: "gemini-3-pro" }, account: "" }] }]);
    });

    it("still shows a stored model no machine reports", async () => {
      await show({ council: { ...ON, seats: [{ lens: "intent", codex: { model: "gpt-old", effort: "high" } }] } });
      expect(control("Intent model").value).toBe("gpt-old");
    });

    it("keeps a seat on a lens this build does not know, and lets a person choose another", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "gone-lens" }, { lens: "intent" }] as CouncilSettings["seats"] } });
      const lens = control("Unknown lens lens");
      expect(lens.value).toBe("gone-lens");
      await choose(lens, "shipping_risk");
      await save();
      expect((posts()[0] as CouncilSettings).seats?.map((s) => s.lens)).toEqual(["shipping_risk", "intent"]);
    });

    it("removes a seat from the middle, brings it back with Discard, and saves the rest in order", async () => {
      const { posts } = await show({ council: four });
      await press("Remove Shipping risk");
      expect(within(bar()!).getByText("Removed seat 02 (Shipping risk).")).toBeDefined();
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add seat" })));
      await press("Discard", within(bar()!));
      expect(rows()).toHaveLength(4);
      expect(bar()).toBeNull();
      await press("Remove Shipping risk");
      await save();
      expect((posts()[0] as CouncilSettings).seats?.map((s) => s.lens)).toEqual(["correctness", "correctness", "intent"]);
    });

    it("removes down to one seat and no further", async () => {
      await show({ council: { ...ON, seats: [{ lens: "correctness" }, { lens: "intent" }] } });
      await press("Remove Correctness");
      expect((screen.getByRole("button", { name: "Remove Intent" }) as HTMLButtonElement).disabled).toBe(true);
    });

    it("puts the daemon's refusal on the seat it names, and keeps the edit", async () => {
      await show({ council: four, routes: { "POST /api/council/settings": () => json(422, { error: "That effort is not known.", field: "seats_2_effort" }) } });
      await press("Remove Shipping risk");
      await save();
      expect(within(rows()[2]!).getByRole("alert").textContent).toBe("That effort is not known.");
      expect(within(rows()[0]!).queryByRole("alert")).toBeNull();
      expect(bar()).not.toBeNull();
    });

    it("asks for a second look before Save replaces a list changed elsewhere, and again when it changes once more", async () => {
      const { posts, savedElsewhere } = await show({ council: four });
      await choose(control("Intent effort"), "low");
      await savedElsewhere({ ...ON, seats: [{ lens: "intent" }] });
      expect(within(bar()!).queryByRole("button", { name: /^Save/ })).toBeNull();
      await press("Look again", within(bar()!));
      expect(posts()).toEqual([]);
      expect(screen.getByText("The list of seats changed elsewhere since you edited it. It is now Intent. Save replaces it with this one; Discard shows it.")).toBeDefined();
      await savedElsewhere({ ...ON, seats: [{ lens: "intent" }, { lens: "correctness" }] });
      expect(within(bar()!).queryByRole("button", { name: /^Save/ })).toBeNull();
      await press("Look again", within(bar()!));
      await save();
      expect((posts() as CouncilSettings[])[0]?.seats).toHaveLength(4);
    });

    it("says what a seat changed elsewhere now runs on, when the lenses stayed the same", async () => {
      const seats: LensSeat[] = [{ lens: "correctness", account: "c-work" }, { lens: "shipping_risk" }, { lens: "intent" }];
      const { savedElsewhere } = await show({ council: { ...ON, seats } });
      await choose(control("Intent effort"), "low");
      await savedElsewhere({ ...ON, seats: [{ lens: "correctness", account: "x-work", codex }, ...seats.slice(1)] });
      expect(screen.getByText("Seat 01 is now Correctness on Codex · Work, gpt-5.4, high.")).toBeDefined();
      await savedElsewhere({ ...ON, seats: [seats[0]!, { lens: "shipping_risk", effort: "max" }, seats[2]!] });
      expect(screen.getByText("Seat 02 is now Shipping risk on Claude, the factory’s model, max.")).toBeDefined();
      expect(screen.queryByText(/^Seat 01 is now/)).toBeNull();
    });

    it("describes only the seats that are new to a list whose lenses changed elsewhere", async () => {
      const seats: LensSeat[] = [{ lens: "correctness" }, { lens: "shipping_risk" }, { lens: "intent" }];
      const { savedElsewhere } = await show({ council: { ...ON, seats } });
      await choose(control("Intent effort"), "low");
      await savedElsewhere({ ...ON, seats: [seats[1]!, { lens: "intent", account: "x-work", codex }] });
      expect(screen.getByText("Seat 02 is now Intent on Codex · Work, gpt-5.4, high.")).toBeDefined();
      expect(screen.queryByText(/^Seat 01 is now/)).toBeNull();
    });

    it("describes a second seat added elsewhere that is the same as one already there", async () => {
      const { savedElsewhere } = await show({ council: { ...ON, seats: [{ lens: "correctness" }, { lens: "intent" }] } });
      await choose(control("Intent effort"), "low");
      await savedElsewhere({ ...ON, seats: [{ lens: "correctness" }, { lens: "intent" }, { lens: "correctness" }] });
      expect(screen.getAllByText(/^Seat \d+ is now/).map((p) => p.textContent)).toEqual(["Seat 03 is now Correctness on Claude, the factory’s model, the factory’s effort."]);
    });

    it("asks before the page is left with seats unsaved, and not with nothing pending", async () => {
      const ask = vi.spyOn(window, "confirm").mockReturnValue(false);
      const { view } = await show({ href: "/settings/council-gate" });
      const leave = () => void view.router.navigate({ to: "/" });
      await choose(control("Intent effort"), "low");
      leave();
      await waitFor(() => expect(ask).toHaveBeenCalledTimes(1));
      expect(view.router.state.location.pathname).toBe("/settings/council-gate");
      expect(control("Intent effort").value).toBe("low");
      await press("Discard", within(bar()!));
      leave();
      await waitFor(() => expect(view.router.state.location.pathname).toBe("/"));
      expect(ask).toHaveBeenCalledTimes(1);
    });

    it("says the list changed elsewhere under an edit, keeps the edit, and shows the new list after Discard", async () => {
      const { savedElsewhere } = await show({ council: four });
      await choose(control("Intent effort"), "low");
      await savedElsewhere({ ...ON, seats: [{ lens: "intent" }] });
      expect(screen.getByText("The list of seats changed elsewhere since you edited it. It is now Intent. Look again before you save over it; Discard shows it.")).toBeDefined();
      expect(rows()).toHaveLength(4);
      expect(control("Intent effort").value).toBe("low");
      await press("Discard", within(bar()!));
      expect(rows()).toHaveLength(1);
    });

    it("follows a list saved elsewhere when nothing is edited", async () => {
      const { savedElsewhere } = await show({ council: four });
      await savedElsewhere({ ...ON, seats: [{ lens: "intent" }] });
      expect(rows()).toHaveLength(1);
      expect(bar()).toBeNull();
    });
  });

  describe("adding a seat", () => {
    const dialog = () => within(screen.getByTestId("seat-dialog"));

    it("adds a seat with the account, model and effort chosen in the dialog, and saves the list", async () => {
      const fleet = [ME, "other"].map((id) => ({ id, name: id, listed: true, status: "online", workspaces: [] })) as unknown as MachineView[];
      const { posts } = await show({ machines: fleet });
      await press("Add seat");
      expect(dialog().getByText("A fourth seat adds another independent review without blocking the PR.")).toBeDefined();
      await click(dialog().getByRole("button", { name: /^Agent & connected account/ }));
      await click(within(screen.getByTestId("accounts-menu")).getByRole("button", { name: /^Codex · Work, signed in on 1 of 2 machines$/ }));
      const add = () => dialog().getByRole("button", { name: "Add seat" }) as HTMLButtonElement;
      expect(add().disabled).toBe(true);
      await act(async () => fireEvent.keyDown(dialog().getByLabelText("Model on Codex · Work"), { key: "Enter" }));
      const model = within(screen.getByTestId("models-menu")).getByRole("menuitemradio", { name: "gpt-5.4" });
      expect(document.activeElement).toBe(model);
      await act(async () => fireEvent.keyDown(model, { key: "Enter" }));
      await choose(dialog().getByLabelText("Effort"), "high");
      await click(add());
      expect(screen.queryByTestId("seat-dialog")).toBeNull();
      expect(rows()).toHaveLength(4);
      expect(within(rows()[3]!).getByText("Added")).toBeDefined();
      expect(within(bar()!).getByText("Added a Correctness seat using Codex · Work and gpt-5.4.")).toBeDefined();
      expect(posts()).toEqual([]);
      await save();
      expect((posts()[0] as CouncilSettings).seats?.[3]).toEqual({ lens: "correctness", codex, account: "x-work" });
      expect(screen.getByText("Shadow review settings saved. All four seats will review the next pull request.")).toBeDefined();
    });

    it("points out a seat that repeats an account and a lens", async () => {
      await show({ council: { ...ON, seats: [{ lens: "correctness", account: "c-work" }] } });
      await press("Add seat");
      await click(dialog().getByRole("button", { name: /^Agent & connected account/ }));
      await click(within(screen.getByTestId("accounts-menu")).getByRole("button", { name: /^Claude · Work/ }));
      expect(dialog().getByTestId("seat-advice").textContent).toBe("Seat 01 uses this account and lens. Choose another provider for an independent perspective.");
      await click(within(dialog().getByRole("radiogroup", { name: "Review lens" })).getByRole("radio", { name: /^Intent/ }));
      expect(dialog().getByTestId("seat-advice").textContent).not.toContain("uses this account and lens");
    });

    it("adds nothing on Cancel", async () => {
      await show();
      await press("Add seat");
      await click(dialog().getByRole("button", { name: "Cancel" }));
      expect(rows()).toHaveLength(3);
      expect(bar()).toBeNull();
    });

    it("saves a lens made on the way and chooses it for the seat", async () => {
      const { posts } = await show();
      await press("Add seat");
      await click(dialog().getByRole("button", { name: /Add lens/ }));
      const lens = within(screen.getByTestId("lens-dialog"));
      await write(lens.getByLabelText("Lens name"), "Accessibility");
      await write(lens.getByLabelText("Review question"), "Can it be used with a keyboard?");
      await click(lens.getByRole("button", { name: "Add lens" }));
      expect(posts()).toEqual([{ lenses: [{ name: "Accessibility", question: "Can it be used with a keyboard?" }] }]);
      expect((dialog().getByRole("radio", { name: /^Accessibility/ }) as HTMLInputElement).checked).toBe(true);
      await click(dialog().getByRole("button", { name: "Add seat" }));
      expect(lensesShown()[3]).toBe("Accessibility");
    });
  });

  describe("the lenses", () => {
    const dialog = () => within(screen.getByTestId("lens-dialog"));

    it("adds a lens at once, and says it waits for a seat", async () => {
      const { posts } = await show();
      await press("Add lens");
      await write(dialog().getByLabelText("Lens name"), " Accessibility ");
      await write(dialog().getByLabelText("Review question"), "Can it be used with a keyboard?");
      await press("Add lens", dialog());
      expect(posts()).toEqual([{ lenses: [{ name: "Accessibility", question: "Can it be used with a keyboard?" }] }]);
      expect(screen.queryByTestId("lens-dialog")).toBeNull();
      expect(screen.getByText("Accessibility is ready. Assign a seat to include it in pull request reviews.")).toBeDefined();
      expect(screen.getByRole("button", { name: /^Accessibility.*0 seats/ })).toBeDefined();
    });

    it("asks for a name and a question before it saves", async () => {
      const { posts } = await show();
      await press("Add lens");
      await press("Add lens", dialog());
      expect(dialog().getByText("Enter a name for this lens.")).toBeDefined();
      await write(dialog().getByLabelText("Lens name"), "Accessibility");
      expect(dialog().getByText("Enter the question this lens asks.")).toBeDefined();
      expect(posts()).toEqual([]);
    });

    it("shows the daemon's refusal of a name that is taken, and keeps the dialog", async () => {
      await show({ routes: { "POST /api/council/settings": () => json(422, { error: "A lens with this name exists.", field: "lenses_0_name" }) } });
      await press("Add lens");
      await write(dialog().getByLabelText("Lens name"), "Intent");
      await write(dialog().getByLabelText("Review question"), "Why?");
      await press("Add lens", dialog());
      expect(dialog().getByRole("alert").textContent).toBe("A lens with this name exists.");
    });

    it("edits an added lens's question and keeps its id and the other lenses", async () => {
      const other = { id: "l-2", name: "Speed", question: "Is it fast?" };
      const { posts } = await show({ council: { ...ON, lenses: [keyboard, other] } });
      await press(/^Accessibility.*0 seats/);
      await write(dialog().getByLabelText("Review question"), "Does focus stay visible?");
      await press("Save lens", dialog());
      expect(posts()).toEqual([{ lenses: [{ ...keyboard, question: "Does focus stay visible?" }, other] }]);
    });

    it("removes an added lens no seat uses", async () => {
      const { posts } = await show({ council: { ...ON, lenses: [keyboard] } });
      await press(/^Accessibility.*0 seats/);
      await press("Remove lens", dialog());
      expect(posts()).toEqual([{ lenses: [] }]);
      expect(screen.queryByRole("button", { name: /^Accessibility/ })).toBeNull();
    });

    it.each(["Save lens", "Remove lens"])("refuses %s for a lens removed elsewhere, and says so", async (button) => {
      const { posts, savedElsewhere } = await show({ council: { ...ON, lenses: [keyboard] } });
      await press(/^Accessibility.*0 seats/);
      await write(dialog().getByLabelText("Review question"), "Does focus stay visible?");
      await savedElsewhere(ON);
      await press(button, dialog());
      expect(dialog().getByRole("alert").textContent).toBe("This lens changed elsewhere. Close this and open it again.");
      expect(posts()).toEqual([]);
    });

    it("opens each seat a lens holds from that lens, and edits that seat alone", async () => {
      const held: LensSeat[] = [{ lens: "correctness" }, { lens: "intent" }, { lens: "correctness", account: "x-work", codex }];
      const { posts } = await show({ council: { ...ON, seats: held } });
      await press("Correctness");
      await press(/^Seat 03/, dialog());
      const seat = within(screen.getByRole("dialog", { name: "Edit seat 03" }));
      await choose(seat.getByLabelText("Effort"), "medium");
      await press("Done", seat);
      await save();
      expect((posts()[0] as CouncilSettings).seats).toEqual([
        { lens: "correctness", account: "" },
        { lens: "intent", account: "" },
        { lens: "correctness", account: "x-work", codex: { model: "gpt-5.4", effort: "medium" } },
      ]);
    });

    it("adds a seat from a lens with that lens chosen", async () => {
      await show({ council: { ...ON, lenses: [keyboard] } });
      await press(/^Accessibility.*0 seats/);
      await press(/Add seat/, dialog());
      const seat = within(screen.getByTestId("seat-dialog"));
      expect((seat.getByRole("radio", { name: /^Accessibility/ }) as HTMLInputElement).checked).toBe(true);
      await press("Add seat", seat);
      expect(lensesShown()[3]).toBe("Accessibility");
    });

    it("refuses to write over a lens whose question changed elsewhere", async () => {
      const { posts, savedElsewhere } = await show({ council: { ...ON, lenses: [keyboard] } });
      await press(/^Accessibility.*0 seats/);
      await write(dialog().getByLabelText("Review question"), "Does focus stay visible?");
      await savedElsewhere({ ...ON, lenses: [{ ...keyboard, question: "Is every control named?" }] });
      await press("Save lens", dialog());
      expect(dialog().getByRole("alert").textContent).toBe("This lens changed elsewhere. Close this and open it again.");
      expect(posts()).toEqual([]);
    });

    it("keeps a lens a seat uses, and says to change the seat first", async () => {
      await show({ council: { ...ON, lenses: [keyboard], seats: [{ lens: "l-1" }, { lens: "intent" }] as CouncilSettings["seats"] } });
      await press("Accessibility");
      expect((dialog().getByRole("button", { name: "Remove lens" }) as HTMLButtonElement).disabled).toBe(true);
      expect(dialog().getByText("Change its seats first.")).toBeDefined();
    });

    it("opens a built-in lens with its question to read only", async () => {
      await show();
      await press("Correctness");
      const question = dialog().getByLabelText("Review question") as HTMLTextAreaElement;
      expect(question.value).toBe("Does the change work, and is it tested?");
      expect(question.readOnly).toBe(true);
      expect(dialog().getByText("This lens comes with Council. Its name and question cannot be changed.")).toBeDefined();
      expect(dialog().queryByRole("button", { name: /Remove lens|Save lens/ })).toBeNull();
    });
  });

  describe("while the acting coordinator cannot hold the gate", () => {
    it("locks every control and says why", async () => {
      const { posts } = await show({ more: speaks(COUNCIL_GATE_SINCE - 1), machines: acting });
      expect(screen.getByText(new RegExp(`speaks protocol ${COUNCIL_GATE_SINCE}`))).toBeDefined();
      expect(closed()).toEqual(["Off", "Advises", "Decides"]);
      for (const name of ["Correctness lens", "Correctness agent and account", "Correctness model", "Correctness effort", "Remove Correctness"]) expect(control(name).matches(":disabled")).toBe(true);
      for (const button of screen.getAllByRole("button", { name: /Add (seat|lens)/ })) expect((button as HTMLButtonElement).disabled).toBe(true);
      expect(posts()).toEqual([]);
    });

    it("keeps an edit it cannot save, and saves it once support is back", async () => {
      const { posts, hearState } = await show({ more: speaks(COUNCIL_GATE_SINCE), machines: acting });
      await choose(control("Intent effort"), "low");
      await hearState(speaks(COUNCIL_GATE_SINCE - 1));
      expect(control("Intent effort").value).toBe("low");
      expect((within(bar()!).getByRole("button", { name: /^Save/ }) as HTMLButtonElement).disabled).toBe(true);
      await hearState(speaks(COUNCIL_GATE_SINCE));
      await save();
      expect(posts()).toHaveLength(1);
    });

    it("holds the seats still while a save is under way, and opens them when it is refused", async () => {
      let answer: (response: Response) => void = () => undefined;
      await show({ routes: { "POST /api/council/settings": () => new Promise<Response>((resolve) => (answer = resolve)) } });
      await choose(control("Intent effort"), "low");
      await save();
      expect(control("Intent effort").matches(":disabled")).toBe(true);
      await act(async () => answer(json(500, { error: "the disk is full" })));
      expect(control("Intent effort").matches(":disabled")).toBe(false);
      expect(screen.getByRole("alert").textContent).toContain("the disk is full");
    });
  });

  describe("on a phone", () => {
    it("says what the switch needs, opens a seat in a dialog, and saves what changed there", async () => {
      const { posts } = await show({ narrow: true });
      expect(screen.getByText("Findings never block a PR.")).toBeDefined();
      expect(screen.queryByRole("list", { name: "Review seats" })?.querySelector("select") ?? null).toBeNull();
      await press("Edit Intent");
      const dialog = within(screen.getByRole("dialog", { name: "Edit seat 03" }));
      await choose(dialog.getByLabelText("Effort"), "low");
      await press("Done", dialog);
      await save();
      expect((posts()[0] as CouncilSettings).seats?.[2]).toEqual({ lens: "intent", effort: "low", account: "" });
    });

    it("brings the stored Claude model and effort back in a dialog too", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent", model: "opus", effort: "max", codex }] }, narrow: true });
      await press("Edit Intent");
      const dialog = within(screen.getByRole("dialog"));
      await click(dialog.getByRole("button", { name: /^Agent & connected account/ }));
      await click(within(screen.getByTestId("accounts-menu")).getByRole("button", { name: /^Claude/ }));
      expect((dialog.getByLabelText("Effort") as HTMLSelectElement).value).toBe("max");
      await press("Done", dialog);
      await save();
      expect((posts()[0] as CouncilSettings).seats).toEqual([expect.objectContaining({ lens: "intent", model: "opus", effort: "max" })]);
      expect((posts()[0] as CouncilSettings).seats?.[0]).not.toHaveProperty("codex");
    });

    it("clears a Claude seat's stored effort in a dialog too, and keeps its model", async () => {
      const { posts } = await show({ council: { ...ON, seats: [{ lens: "intent", model: "opus", effort: "max" }] }, narrow: true });
      await press("Edit Intent");
      const dialog = within(screen.getByRole("dialog"));
      await choose(dialog.getByLabelText("Effort"), "");
      await press("Done", dialog);
      await save();
      expect(posts()).toEqual([{ seats: [{ lens: "intent", model: "opus", account: "" }] }]);
    });

    it("still refuses a seat's edit after a visit to Add lens when the list changed elsewhere on the way", async () => {
      const { savedElsewhere } = await show({ narrow: true });
      await press("Edit Correctness");
      await press(/Add lens/, within(screen.getByTestId("seat-dialog")));
      await savedElsewhere({ ...ON, seats: [{ lens: "shipping_risk" }, { lens: "intent" }] });
      await press("Cancel", within(screen.getByTestId("lens-dialog")));
      const back = within(screen.getByTestId("seat-dialog"));
      await press("Done", back);
      expect(back.getByRole("alert").textContent).toBe("The seats changed since you opened this. Close it and check the list.");
      expect(bar()).toBeNull();
    });

    it("removes a seat from its dialog, and offers no removal of the last one", async () => {
      const { posts, savedElsewhere } = await show({ narrow: true });
      await press("Edit Shipping risk");
      await press("Remove seat", within(screen.getByRole("dialog", { name: "Edit seat 02" })));
      expect(screen.queryByRole("dialog")).toBeNull();
      await save();
      expect((posts()[0] as CouncilSettings).seats?.map((s) => s.lens)).toEqual(["correctness", "intent"]);
      await savedElsewhere({ ...ON, seats: [{ lens: "intent" }] });
      await press("Edit Intent");
      expect(within(screen.getByRole("dialog")).queryByRole("button", { name: "Remove seat" })).toBeNull();
    });

    it.each([
      ["Done", "Edit Correctness"],
      ["Remove seat", "Edit Correctness"],
      ["Done", "Edit Intent"],
    ])("refuses %s after %s once the list changed elsewhere, and says so", async (button, opened) => {
      const { savedElsewhere } = await show({ narrow: true });
      await press(opened);
      const dialog = within(screen.getByRole("dialog"));
      await choose(dialog.getByLabelText("Effort"), "low");
      await savedElsewhere({ ...ON, seats: [{ lens: "shipping_risk" }, { lens: "intent" }] });
      await press(button, dialog);
      expect(dialog.getByRole("alert").textContent).toBe("The seats changed since you opened this. Close it and check the list.");
      expect(bar()).toBeNull();
      await press("Cancel", dialog);
      expect(screen.queryByRole("alert")).toBeNull();
      expect(screen.getAllByRole("button", { name: /^Edit / })).toHaveLength(2);
    });

    it("keeps the gate off and leads to Council without members", async () => {
      await show({ council: {}, narrow: true });
      expect(screen.getByText("Set up Council to enable review.")).toBeDefined();
      expect(closed()).toEqual(["Advises", "Decides"]);
      expect(screen.getByRole("link", { name: "Set up Council" }).getAttribute("href")).toBe("/settings/council");
    });
  });

  describe("landing from the jump palette", () => {
    const found = () => settingsToFind({ machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" }).filter((s) => s.href.startsWith("/settings/council-gate#"));

    it("lands on each seat setting the palette finds, with its control focused", async () => {
      expect(found().map((s) => s.href.split("#")[1])).toEqual(["correctness", "shipping_risk", "intent"].flatMap((lens) => ["agent", "model", "effort"].map((part) => `${lens}_${part}`)));
      for (const setting of found()) {
        const { view } = await show({ href: setting.href });
        const spot = setting.href.split("#")[1]!;
        const [, lens, part] = /^(.*)_(agent|model|effort)$/.exec(spot)!;
        const label = { correctness: "Correctness", shipping_risk: "Shipping risk", intent: "Intent" }[lens!]!;
        await waitFor(() => expect(document.activeElement).toBe(control(`${label} ${part === "agent" ? "agent and account" : part}`)));
        view.unmount();
      }
    });

    it("scrolls the seat into view and lights it once", async () => {
      const scrolled = vi.fn();
      const lit = vi.fn();
      Element.prototype.scrollIntoView = scrolled;
      Element.prototype.animate = lit;
      await show({ href: "/settings/council-gate#intent_model" });
      await waitFor(() => expect(scrolled.mock.contexts).toEqual([rows()[2]!.closest("[data-row]") ?? rows()[2]!.querySelector("[data-row]")]));
      expect(lit).toHaveBeenCalledTimes(1);
    });
  });
});
