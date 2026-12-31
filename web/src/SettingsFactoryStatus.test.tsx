import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, FactoryOverview, FactorySettings, FactoryStatus, PoolLine, ProjectFactory, SharedSettings, UiMessage } from "./api";
import { emptyState, fleet } from "./fleet";
import type { ArchiveRefused } from "./generated/wire";
import { FleetViewProvider, useFleetView } from "./FleetView";
import { button } from "./Modal";
import { claimsPaused, effectiveFactory, readFactory, todoCount } from "./factoryReadout";
import { SettingsFactoryStatus } from "./SettingsFactoryStatus";
import { GENERATION } from "./Term";
import { ME, OTHER, sample, settings, workspace } from "./test-fixtures";
import { FakeSocket, fakeDaemon, json, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const fleetSettings: FactorySettings = { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high", pool: "ignore" };
const ON: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
const OFF: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };

const shared = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
  projects: [
    { id: "p1", name: "foundry", repo: "https://github.com/acme/foundry.git" },
    { id: "p2", name: "demo", repo: "" },
  ],
});

function status(extra: Partial<FactoryStatus> = {}): FactoryStatus {
  return {
    project: "p1",
    pass: 3,
    holds: true,
    generation: 7,
    not_holding: null,
    idle: null,
    owner_ignored: false,
    ready: [],
    feedback_waiting: [],
    runs: [],
    held_up: [],
    gate_infra: [],
    finished: [],
    foreign: [],
    credential: null,
    ...extra,
  };
}

const APP = { kind: "app" as const, slug: "foundry-app" };

type Entry = { id?: string; name?: string; factory?: ProjectFactory; status?: FactoryStatus | null; writer?: string | null };

function overview(...entries: Entry[]): FactoryOverview {
  return {
    settings: fleetSettings,
    projects: entries.map((e, i) => ({
      id: e.id ?? `p${i + 1}`,
      name: e.name ?? `project ${i + 1}`,
      factory: e.factory ?? ON,
      writer: e.writer === undefined ? ME : e.writer,
      status: e.status === undefined ? status() : e.status,
    })),
  };
}

function refusing(owner: string, version: number, refused: ArchiveRefused[]): AnyRecord {
  const record = sample(owner, version);
  if (record.kind !== "machine_sample") throw new Error("not a sample");
  return { ...record, body: { ...record.body, archive_refused: refused } };
}

async function show(answer: FactoryOverview, records: AnyRecord[] = [], given: SharedSettings = shared, factory?: Record<string, FactoryStatus>, path = "/") {
  await renderApp(<SettingsFactoryStatus state={{ ...emptyState, synced: true, records, settings: given, factory }} machines={fleet(records, given)} overview={answer} />, path);
  const region = await screen.findByRole("region", { name: "Status" });
  return region;
}

const project = async (region: HTMLElement, name: string) => within(region).findByRole("region", { name });

const describedBy = (el: HTMLElement) =>
  (el.getAttribute("aria-describedby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent ?? "")
    .join(" ");

const lineOf = (scope: HTMLElement, text: string) => [...scope.querySelectorAll("p, span")].find((el) => el.textContent === text);

describe("SettingsFactoryStatus", () => {
  it("lands on the project a link names, scrolling its status into view and giving it focus", async () => {
    const scrollIntoView = Element.prototype.scrollIntoView;
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    try {
      const region = await show(overview({ name: "foundry" }, { name: "demo" }), [], shared, undefined, "/settings/factory#project:p2");
      const demo = await project(region, "demo");
      await waitFor(() => expect(document.activeElement).toBe(demo));
      expect(scrolled.mock.contexts).toEqual([demo]);
    } finally {
      Element.prototype.scrollIntoView = scrollIntoView;
    }
  });

  it("lands on the Status section itself when a link names #status", async () => {
    const scrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = vi.fn();
    try {
      const region = await show(overview({ name: "foundry" }), [], shared, undefined, "/settings/factory#status");
      await waitFor(() => expect(document.activeElement).toBe(region));
    } finally {
      Element.prototype.scrollIntoView = scrollIntoView;
    }
  });

  it("is a read-only region named Status, with a Status heading, whose only buttons define a term or dismiss a card", async () => {
    const region = await show(overview({ name: "foundry" }));
    expect(within(region).getByRole("heading", { name: "Status" })).toBeDefined();
    await project(region, "foundry");
    expect(within(region).queryByRole("textbox")).toBeNull();
    expect(within(region).queryByRole("checkbox")).toBeNull();
    expect(within(region).getAllByRole("button").map((b) => b.textContent)).toEqual(["Dismiss", "generation"]);
    expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
  });

  it("nests its headings under the page's: Status h3, each group h4, each project h5, a project's lists h6, the refusal list h4", async () => {
    const records = [workspace(ME, "w1", "fix login"), refusing(ME, 3, [{ workspace: "w1", reason: "it has 2 unpushed commits" }])];
    const kept = status({ foreign: [{ issue: 33, title: "Taken elsewhere", state: "claimed" }], to_remove: [{ kind: "vims", run: "acme__foundry__1__1", name: "fac-1-1" }] });
    const region = await show(overview({ name: "foundry", status: kept }, { name: "quiet", status: status({ credential: APP }) }), records);
    const level = (name: string) => within(region).getByRole("heading", { name }).tagName;
    expect(level("Status")).toBe("H3");
    expect(level("Needs a look · 1")).toBe("H4");
    expect(level("Running · 1")).toBe("H4");
    expect(level("foundry")).toBe("H5");
    expect(level("quiet")).toBe("H5");
    expect(level("Foreign claims")).toBe("H6");
    expect(level("Workspaces still to be removed")).toBe("H6");
    expect(level("Workspaces the tidy will not archive")).toBe("H4");
  });

  it("shows No factory status yet. with no project and no refusal", async () => {
    const region = await show(overview());
    expect(await within(region).findByText("No factory status yet.")).toBeDefined();
    expect(within(region).queryByRole("list", { name: "Workspaces the tidy will not archive" })).toBeNull();
  });

  it("gives each project its own region: those needing a look first, then those running, then those off, each in the overview's order", async () => {
    const region = await show(
      overview(
        { id: "p2", name: "demo", factory: OFF, status: null },
        { id: "p1", name: "foundry", status: status({ credential: APP }) },
        { id: "p3", name: "docs", status: status({ idle: "no config" }) },
        { id: "p4", name: "shop", status: status({ credential: APP }) },
        { id: "p5", name: "blog", status: null },
      ),
    );
    await project(region, "demo");
    const names = within(region)
      .getAllByRole("region")
      .map((r) => r.getAttribute("aria-label"));
    expect(names).toEqual(["docs", "blog", "foundry", "shop", "demo"]);
    const groups = within(region)
      .getAllByRole("heading", { level: 4 })
      .map((h) => h.textContent);
    expect(groups).toEqual(["Needs a look · 2", "Running · 2", "Factory off · 1"]);
    expect(within(region).queryByText("No factory status yet.")).toBeNull();
  });

  it("shows Factory off for a project whose factory is off, and no credential line", async () => {
    const region = await show(overview({ name: "demo", factory: OFF, status: null }));
    const demo = await project(region, "demo");
    expect(within(demo).getByText("Factory off")).toBeDefined();
    expect(demo.textContent).not.toContain("GitHub credential");
    expect(demo.textContent).not.toContain("Model pool");
  });

  it("shows No status yet for a project that is on with no status", async () => {
    const region = await show(overview({ name: "foundry", status: null }));
    const foundry = await project(region, "foundry");
    expect(within(foundry).getByText("No status yet")).toBeDefined();
    expect(within(foundry).getByText("GitHub credential: none")).toBeDefined();
  });

  it("shows the lease and idle lines", async () => {
    const region = await show(overview({ name: "foundry", status: status({ idle: "no issue is ready" }) }));
    const foundry = await project(region, "foundry");
    expect(lineOf(foundry, "Holds the lease at generation 7, on studio")).toBeDefined();
    expect(within(foundry).getByText("Idle: no issue is ready")).toBeDefined();
  });

  it("shows the idle line of a machine that does not hold the lease, naming the holder", async () => {
    const region = await show(overview({ name: "foundry", status: status({ holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 } }) }));
    const foundry = await project(region, "foundry");
    expect(lineOf(foundry, "Idle here: laptop holds the lease at generation 9")).toBeDefined();
  });

  it("shows the factory.owner note only when the repo sets it", async () => {
    const note = "This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.";
    const region = await show(overview({ name: "foundry", status: status({ owner_ignored: true }) }, { name: "quiet" }));
    expect(within(await project(region, "foundry")).getByText(note)).toBeDefined();
    expect(within(await project(region, "quiet")).queryByText(note)).toBeNull();
  });

  it("shows the GitHub credential for a login and an app", async () => {
    const region = await show(
      overview({ name: "foundry", status: status({ credential: { kind: "login", login: "bot" } }) }, { name: "other", status: status({ credential: { kind: "app", slug: "foundry-app", text: "app foundry-app (installation 4)" } }) }),
    );
    expect(within(await project(region, "foundry")).getByText("GitHub credential: login bot")).toBeDefined();
    expect(within(region).getByText("GitHub credential: app foundry-app (installation 4)")).toBeDefined();
  });

  it("shows the model pool line only when the status has one", async () => {
    const region = await show(overview({ name: "foundry", status: status({ pool: { state: "no_accounts" } }) }, { name: "quiet" }));
    expect(within(await project(region, "foundry")).getByText("Model pool: no enabled accounts · not held back (Settings → Factory)")).toBeDefined();
    expect((await project(region, "quiet")).textContent).not.toContain("Model pool");
  });

  it("lists the workspaces still to be removed, one name per line, and leaves the list out when there are none", async () => {
    const region = await show(
      overview(
        {
          name: "foundry",
          status: status({
            to_remove: [
              { kind: "vims", run: "acme__foundry__1__1", name: "fac-1-1" },
              { kind: "vims", run: "acme__foundry__2__1", name: "fac-2-1" },
            ],
          }),
        },
        { name: "quiet" },
      ),
    );
    const list = within(await project(region, "foundry")).getByRole("list", { name: "Workspaces still to be removed" });
    expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["fac-1-1", "fac-2-1"]);
    expect(within(await project(region, "quiet")).queryByRole("list", { name: "Workspaces still to be removed" })).toBeNull();
  });

  it("lists the foreign claims, one line per claim, and leaves the list out when there are none", async () => {
    const region = await show(
      overview(
        {
          name: "foundry",
          status: status({
            foreign: [
              { issue: 33, title: "Taken elsewhere", state: "claimed" },
              { issue: 34, title: "Also taken", state: "building" },
            ],
          }),
        },
        { name: "quiet" },
      ),
    );
    const list = within(await project(region, "foundry")).getByRole("list", { name: "Foreign claims" });
    expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["#33 Taken elsewhere · claimed", "#34 Also taken · building"]);
    expect(within(await project(region, "quiet")).queryByRole("list", { name: "Foreign claims" })).toBeNull();
  });

  it("lists the workspaces two machines' tidies will not archive, by workspace and machine name", async () => {
    const records = [
      workspace(ME, "w1", "fix login"),
      workspace(OTHER, "w9", "try search"),
      refusing(ME, 3, [{ workspace: "w1", reason: "it has 2 unpushed commits" }]),
      refusing(OTHER, 5, [{ workspace: "w9", reason: "GitHub could not say whether its branch has an open pull request" }]),
    ];
    const region = await show(overview(), records);
    const list = await within(region).findByRole("list", { name: "Workspaces the tidy will not archive" });
    expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "fix login on studio: it has 2 unpushed commits",
      "try search on laptop: GitHub could not say whether its branch has an open pull request",
    ]);
    expect(within(region).queryByText("No factory status yet.")).toBeNull();
  });

  it("names the Release Manager's refused workspace by its name on the board, and a person's of that name by its own", async () => {
    const records = [
      workspace(ME, "w1", "fac/release-manager", { branch: "" }),
      workspace(ME, "w2", "fac/release-manager", { branch: "theirs" }),
      refusing(ME, 3, ["w1", "w2"].map((id) => ({ workspace: id, reason: "it has uncommitted changes" }))),
    ];
    const region = await show(overview(), records);
    const list = await within(region).findByRole("list", { name: "Workspaces the tidy will not archive" });
    expect(within(list).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "Release Manager on studio: it has uncommitted changes",
      "fac/release-manager on studio: it has uncommitted changes",
    ]);
  });

  it("names a refused workspace by its id when only another machine has a workspace with that id", async () => {
    const region = await show(overview(), [workspace(ME, "w1", "fix login"), refusing(OTHER, 5, [{ workspace: "w1", reason: "it has uncommitted changes" }])]);
    const list = await within(region).findByRole("list", { name: "Workspaces the tidy will not archive" });
    expect(within(list).getByRole("listitem").textContent).toBe("w1 on laptop: it has uncommitted changes");
  });

  it("names a refused workspace by its id when its record is gone", async () => {
    const region = await show(overview(), [workspace(ME, "w-gone", "old name", { deleted: true }), refusing(ME, 3, [{ workspace: "w-gone", reason: "it has uncommitted changes" }])]);
    const list = await within(region).findByRole("list", { name: "Workspaces the tidy will not archive" });
    expect(within(list).getByRole("listitem").textContent).toBe("w-gone on studio: it has uncommitted changes");
  });

  it("shows a status's owner note, pool line, to-remove and foreign lists under Factory off, but no credential line", async () => {
    const kept = status({
      owner_ignored: true,
      pool: { state: "spent" },
      foreign: [{ issue: 33, title: "Taken elsewhere", state: "claimed" }],
      to_remove: [{ kind: "vims", run: "acme__foundry__1__1", name: "fac-1-1" }],
    });
    const region = await show(overview({ name: "foundry", factory: OFF, status: kept }));
    const foundry = await project(region, "foundry");
    expect(within(foundry).getByText("Factory off")).toBeDefined();
    expect(within(foundry).getByText("This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.")).toBeDefined();
    expect(within(foundry).getByText("Model pool: spent · capacity time unknown · not held back (Settings → Factory)")).toBeDefined();
    expect(within(foundry).getByRole("list", { name: "Foreign claims" })).toBeDefined();
    expect(within(foundry).getByRole("list", { name: "Workspaces still to be removed" })).toBeDefined();
    expect(foundry.textContent).not.toContain("GitHub credential");
  });

  it("counts a project whose factory runs on Vims as on", async () => {
    const hosted = settings({ ...shared, project_host: { p1: { kind: "vims", on: true, paused: false, login: "bot", template: "t", gate_template: "" } } });
    const region = await show(overview({ id: "p1", name: "foundry", factory: OFF, status: null }), [], hosted);
    const foundry = await project(region, "foundry");
    expect(within(foundry).getByText("No status yet")).toBeDefined();
    expect(within(foundry).getByText("GitHub credential: none")).toBeDefined();
  });

  it("words the model pool line by the fleet's pool setting", async () => {
    const answer = { ...overview({ name: "foundry", status: status({ pool: { state: "no_accounts" } }) }), settings: { ...fleetSettings, pool: "defer_bulk" as const } };
    const region = await show(answer);
    expect(within(await project(region, "foundry")).getByText("Model pool: no enabled accounts · issues without priority:high wait")).toBeDefined();
  });

  it("prefers the live status on the event stream to the overview's", async () => {
    const region = await show(overview({ id: "p1", name: "foundry", status: status({ idle: "stale reason" }) }), [], shared, { p1: status({ idle: "live reason" }) });
    const foundry = await project(region, "foundry");
    expect(within(foundry).getByText("Idle: live reason")).toBeDefined();
    expect(foundry.textContent).not.toContain("stale reason");
  });

  it("does not claim there is no status while the overview is still loading", async () => {
    await renderApp(<SettingsFactoryStatus state={{ ...emptyState, synced: true, settings: shared }} machines={[]} overview={undefined} />);
    const region = await screen.findByRole("region", { name: "Status" });
    expect(within(region).getByRole("heading", { name: "Status" })).toBeDefined();
    expect(within(region).queryByText("No factory status yet.")).toBeNull();
  });

  it("reads only each machine's newest sample", async () => {
    const records = [workspace(ME, "w1", "fix login"), refusing(ME, 3, [{ workspace: "w1", reason: "old reason" }]), refusing(ME, 4, [])];
    const region = await show(overview(), records);
    expect(await within(region).findByText("No factory status yet.")).toBeDefined();
    expect(region.textContent).not.toContain("old reason");
  });

  it("follows a newer sample that arrives on the event stream", async () => {
    FakeSocket.install();
    vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url === "/api/machine") return json(200, { id: ME });
        return json(200, {});
      }),
    );
    function Live() {
      const { state, machines } = useFleetView();
      return <SettingsFactoryStatus state={state} machines={machines} overview={overview()} />;
    }
    await renderApp(
      <FleetViewProvider>
        <Live />
      </FleetViewProvider>,
    );
    const events = FakeSocket.all.filter((s) => s.url.endsWith("/api/events")).at(-1)!;
    const first: UiMessage = { type: "state", protocol: 1, records: [workspace(ME, "w1", "fix login"), refusing(ME, 1, [{ workspace: "w1", reason: "first reason" }])], settings: shared };
    act(() => events.open());
    act(() => events.deliver(JSON.stringify(first)));
    expect(await screen.findByText("fix login on studio: first reason")).toBeDefined();
    const next: UiMessage = { type: "record", protocol: 1, record: refusing(ME, 2, [{ workspace: "w1", reason: "second reason" }]) };
    act(() => events.deliver(JSON.stringify(next)));
    expect(await screen.findByText("fix login on studio: second reason")).toBeDefined();
    expect(screen.queryByText("fix login on studio: first reason")).toBeNull();
  });
});

describe("the word generation in the Status list", () => {
  it("is a term that carries its definition on a held lease, a lease held elsewhere and a running row", async () => {
    const region = await show(
      overview(
        { name: "held", status: status({ idle: "no issue is ready" }) },
        { name: "elsewhere", status: status({ holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 } }) },
        { name: "running", status: status({ credential: APP, pool: { state: "free" } }) },
      ),
    );
    for (const name of ["held", "elsewhere", "running"]) {
      const term = within(await project(region, name)).getByRole("button", { name: "generation" });
      expect(describedBy(term)).toBe(GENERATION);
    }
  });

  it("is one tab stop for all the running rows, however many there are", async () => {
    const fine = () => status({ credential: APP, pool: { state: "free" } });
    const region = await show(overview({ name: "one", status: fine() }, { name: "two", writer: OTHER, status: fine() }, { name: "three", status: fine() }));
    const stops = within(region).getAllByRole("button", { name: "generation" }).map((b) => b.tabIndex);
    expect(stops).toEqual([0, -1, -1]);
  });
});

describe("the Status list's groups", () => {
  const running = (extra: Partial<FactoryStatus> = {}) => status({ credential: APP, pool: { state: "free" }, ...extra });

  it("groups running projects under the machine that holds each lease, one line each with its lease generation and nothing folded", async () => {
    const region = await show(
      overview({ id: "p1", name: "foundry", status: running() }, { id: "p2", name: "shop", writer: OTHER, status: running({ generation: 4 }) }, { id: "p3", name: "blog", status: running({ generation: 2 }) }),
    );
    const names = within(region)
      .getAllByRole("region")
      .map((r) => r.getAttribute("aria-label"));
    expect(names).toEqual(["foundry", "blog", "shop"]);
    const foundry = await project(region, "foundry");
    expect(foundry.querySelector("details")).toBeNull();
    expect(lineOf(foundry, "generation 7")).toBeDefined();
    expect(foundry.textContent).not.toContain("on studio");
    expect(within(region).getByRole("link", { name: "studio" }).getAttribute("href")).toBe(`/settings/machines/${ME}`);
    expect(within(region).getByRole("link", { name: "laptop" }).getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
    expect(within(region).getByText("· 2")).toBeDefined();
    expect(within(region).getByText("· 1")).toBeDefined();
  });

  it("says a line every running project shares once, beside the Running heading, even for one project, and keeps differing ones on each line", async () => {
    const same = await show(overview({ name: "foundry", status: running() }, { name: "shop", status: running() }));
    expect(within(same).getAllByText("GitHub credential: app foundry-app")).toHaveLength(1);
    expect((await project(same, "foundry")).textContent).not.toContain("GitHub credential");
    cleanup();
    const other = { kind: "app" as const, slug: "foundry-app", text: "app foundry-app (installation 4)" };
    const differ = await show(overview({ name: "foundry", status: running() }, { name: "shop", status: running({ credential: other }) }));
    expect((await project(differ, "foundry")).textContent).toContain("GitHub credential: app foundry-app");
    expect((await project(differ, "shop")).textContent).toContain("GitHub credential: app foundry-app (installation 4)");
    cleanup();
    const alone = await show(overview({ name: "foundry", status: running() }));
    expect(within(alone).getAllByText("GitHub credential: app foundry-app")).toHaveLength(1);
    expect((await project(alone, "foundry")).textContent).not.toContain("GitHub credential");
  });

  it("names a machine the page does not know as machine and the start of its id, unlinked, with the whole id on hover", async () => {
    const stranger = "5a0c9e2e-0000-4000-8000-00000000beef";
    const region = await show(overview({ name: "shop", writer: stranger, status: running() }, { name: "docs", status: running({ holds: false, not_holding: { kind: "held_by", machine: stranger, generation: 9 }, credential: null }) }));
    expect(lineOf(await project(region, "docs"), "Idle here: machine 5a0c9e2e holds the lease at generation 9")).toBeDefined();
    const label = within(region).getByText("machine 5a0c9e2e", { selector: "span" });
    expect(label.getAttribute("title")).toBe(stranger);
    expect(within(region).queryByRole("link", { name: "machine 5a0c9e2e" })).toBeNull();
  });

  it("groups a running project under Lease holder not known when its live generation is not the overview's", async () => {
    const region = await show(overview({ id: "p1", name: "foundry", status: running() }), [], shared, { p1: running({ generation: 8 }) });
    expect(within(region).getByText("Lease holder not known")).toBeDefined();
    expect(lineOf(await project(region, "foundry"), "generation 8")).toBeDefined();
    expect(within(region).queryByRole("link", { name: "studio" })).toBeNull();
  });

  it("lays the projects that are off out as one list of names, each still a region reading Factory off", async () => {
    const region = await show(overview({ name: "demo", factory: OFF, status: null }, { name: "old", factory: OFF, status: null }));
    expect(within(region).getByRole("heading", { name: "Factory off · 2" })).toBeDefined();
    const list = within(region).getByRole("list", { name: "Factory off" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(2);
    expect(within(await project(region, "demo")).getByText("Factory off")).toBeDefined();
    expect(within(await project(region, "old")).getByText("Factory off")).toBeDefined();
  });

  it("counts a project as needing a look for each exception, and leaves it unfolded", async () => {
    const cases: [string, Partial<FactoryStatus>][] = [
      ["a login", { credential: { kind: "login", login: "bot" } }],
      ["no credential", { credential: null }],
      ["an idle reason", { idle: "no config" }],
      ["a spent pool", { pool: { state: "spent" } }],
      ["the owner note", { owner_ignored: true }],
      ["a workspace to remove", { to_remove: [{ kind: "vims", run: "r", name: "fac-1-1" }] }],
      ["a foreign claim", { foreign: [{ issue: 3, title: "t", state: "claimed" }] }],
      ["another holder", { holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 } }],
      ["no token", { holds: false, not_holding: { kind: "no_token", login: "bot" } }],
    ];
    const region = await show(overview(...cases.map(([name, extra]) => ({ name, status: running(extra) })), { name: "fine", status: running() }));
    expect(within(region).getByRole("heading", { name: `Needs a look · ${cases.length}` })).toBeDefined();
    expect(within(region).getByRole("heading", { name: "Running · 1" })).toBeDefined();
    for (const [name] of cases) expect((await project(region, name)).querySelector("details")).toBeNull();
  });

  it("puts a project that is off but still has workspaces to remove under needing a look", async () => {
    const region = await show(overview({ name: "demo", factory: OFF, status: status({ to_remove: [{ kind: "vims", run: "r", name: "fac-1-1" }] }) }));
    expect(within(region).getByRole("heading", { name: "Needs a look · 1" })).toBeDefined();
    expect(within(await project(region, "demo")).getByText("Factory off")).toBeDefined();
  });

  it("says a model pool line every project shares once, above the groups, and not in each project", async () => {
    const spent = { state: "spent" as const };
    const region = await show(overview({ name: "foundry", status: running({ pool: spent }) }, { name: "shop", status: running({ pool: spent }) }));
    const line = "Model pool: spent · capacity time unknown · not held back (Settings → Factory)";
    expect(within(region).getAllByText(line)).toHaveLength(1);
    expect((await project(region, "foundry")).textContent).not.toContain("Model pool");
    expect(within(region).getByText("Fleet")).toBeDefined();
    expect(within(region).getByRole("heading", { name: "Running · 2" })).toBeDefined();
  });

  it("keeps each project's own pool line when the pools differ, and counts one that is not free as needing a look", async () => {
    const region = await show(overview({ name: "foundry", status: running({ pool: { state: "spent" } }) }, { name: "shop", status: running() }));
    expect(within(await project(region, "foundry")).getByText("Model pool: spent · capacity time unknown · not held back (Settings → Factory)")).toBeDefined();
    expect(within(region).getByText("Model pool: free · not held back (Settings → Factory)")).toBeDefined();
    expect(within(region).queryByText("Fleet")).toBeNull();
    expect(within(region).getByRole("heading", { name: "Needs a look · 1" })).toBeDefined();
  });
});

describe("a project's claims pause", () => {
  const host = (on: boolean, paused: boolean) => settings({ ...shared, project_host: { p1: { kind: "vims", on, paused, login: "bot", template: "t", gate_template: "" } } });
  const entry = (factory: ProjectFactory) => overview({ id: "p1", factory }).projects[0];

  it("reads the host's pause for a project on its host alone", () => {
    expect(claimsPaused(host(true, true), "p1", OFF)).toBe(true);
    expect(claimsPaused(host(true, false), "p1", { ...OFF, paused: true })).toBe(false);
    expect(effectiveFactory(entry(OFF), host(true, true)).paused).toBe(true);
  });

  it("reads the project's own pause while its fleet switch is on, whatever its host says", () => {
    expect(claimsPaused(host(true, true), "p1", ON)).toBe(false);
    expect(claimsPaused(host(true, false), "p1", { ...ON, paused: true })).toBe(true);
    expect(claimsPaused(host(false, true), "p1", { ...ON, paused: true })).toBe(true);
    expect(effectiveFactory(entry(ON), host(true, true)).paused).toBe(false);
  });

  it("reads no pause for a project with neither switch on", () => {
    expect(claimsPaused(host(false, true), "p1", { ...OFF, paused: true })).toBe(false);
    expect(claimsPaused(shared, "p1", undefined)).toBe(false);
  });
});

describe("what each problem asks of the reader", () => {
  const running = (extra: Partial<FactoryStatus> = {}) => status({ credential: APP, pool: { state: "free" }, ...extra });
  const card = async (extra: Partial<FactoryStatus>) => {
    cleanup();
    return project(await show(overview({ name: "foundry", status: running(extra) })), "foundry");
  };

  it("tells the reader to fix an idle reason, and counts it as one thing to do", async () => {
    const foundry = await card({ idle: "the repo has no .dw/config.yml" });
    expect(within(foundry).getByText("Fix what it names; the factory starts again on its next pass.")).toBeDefined();
    expect(within(foundry).getByText("1 to do")).toBeDefined();
  });

  it("tells the reader to wait out GitHub's spent limit", async () => {
    const foundry = await card({ idle: "GitHub's GraphQL limit for bot is spent until 2026-11-28T21:33:00.000Z" });
    expect(within(foundry).getByText("Nothing to do: the factory starts again on its first pass after GitHub's limit resets.")).toBeDefined();
    expect(within(foundry).getByText("Nothing to do")).toBeDefined();
  });

  it("gives the command that stores a missing token, on the machine that reported it, with a link to that machine's page", async () => {
    const foundry = await card({ holds: false, not_holding: { kind: "no_token", login: "site-bot" }, credential: null });
    expect(within(foundry).getByText("foundryd secret set github:site-bot").tagName).toBe("CODE");
    expect(within(foundry).getByRole("link", { name: "studio" }).getAttribute("href")).toBe(`/settings/machines/${ME}`);
    expect(within(foundry).getByText("1 to do")).toBeDefined();
  });

  it("names no machine for a missing token while the overview has yet to catch up with the live status", async () => {
    const noToken = running({ holds: false, not_holding: { kind: "no_token", login: "site-bot" }, credential: null });
    const region = await show(overview({ id: "p1", name: "foundry", status: running() }), [], shared, { p1: noToken });
    const foundry = await project(region, "foundry");
    expect(foundry.textContent).toContain("Run foundryd secret set github:site-bot on the machine that coordinates.");
    expect(within(foundry).queryByRole("link")).toBeNull();
  });

  it("asks for a machine that coordinates when the status gives no reason", async () => {
    const foundry = await card({ holds: false, not_holding: null, idle: null });
    expect(within(foundry).getByText("Idle")).toBeDefined();
    expect(within(foundry).getByText("Check that a machine that coordinates is on and can reach GitHub.")).toBeDefined();
  });

  it("asks nothing of the reader while another machine holds the lease, and does not count that machine's credential against it", async () => {
    const foundry = await card({ holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 }, credential: null });
    expect(foundry.textContent).toContain("Nothing to do here while laptop runs it. If its runs stall, check that it is on and can reach GitHub.");
    expect(within(foundry).getByRole("link", { name: "laptop" }).getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
    expect(within(foundry).getByText("GitHub credential: none")).toBeDefined();
    expect(within(foundry).getByText("Nothing to do")).toBeDefined();
  });

  it("names a machine it does not know without linking it", async () => {
    const foundry = await card({ holds: false, not_holding: { kind: "held_by", machine: "m-gone", generation: 9 } });
    expect(foundry.textContent).toContain("Nothing to do here while machine m-gone runs it.");
    expect(within(foundry).queryByRole("link")).toBeNull();
  });

  it("asks for the GitHub App when the factory acts as a login, and for a credential when it has none", async () => {
    const held = await card({ credential: { kind: "login", login: "bot" }, app_to_install: "acme/foundry" });
    expect(held.textContent).toContain("Install the GitHub App on the repo so the factory acts as its bot, not as bot.");
    const install = within(held).getByRole("link", { name: "Install the GitHub App" });
    expect([install.getAttribute("href"), install.getAttribute("target"), install.getAttribute("rel")]).toEqual(["https://github.com/apps/acme%2Ffoundry/installations/new", "_blank", "noreferrer"]);
    const login = await card({ credential: { kind: "login", login: "bot" } });
    const command = within(login).getByText("foundryd secret set github-app:<owner>");
    expect(command.tagName).toBe("CODE");
    expect(command.parentElement?.textContent).toBe("To act as a bot, not as bot, store the GitHub App of the repo's owner on the machine that coordinates with foundryd secret set github-app:<owner>. If it is already stored, Foundry could not check it: see that GitHub answers and accepts its key.");
    expect(login.textContent).not.toContain("Install the GitHub App");
    expect(within(login).queryByRole("link")).toBeNull();
    const none = await card({ credential: null });
    expect(within(none).getByText("Install the GitHub App on the repo, or store a token for one of the project's logins.")).toBeDefined();
  });

  it("asks for factory.owner to go from the repo", async () => {
    const foundry = await card({ owner_ignored: true });
    expect(within(foundry).getByText("Delete factory.owner from the repo's .dw/config.yml.")).toBeDefined();
  });

  it("says workspaces still to be removed need nothing, and foreign claims need a decision", async () => {
    const leftovers = await card({ to_remove: [{ kind: "vims", run: "r", name: "fac-1-1" }] });
    expect(within(leftovers).getByText("Nothing to do: the factory tries to remove them again on each pass.")).toBeDefined();
    expect(within(leftovers).getByText("Nothing to do")).toBeDefined();
    const foreign = await card({ foreign: [{ issue: 3, title: "t", state: "claimed" }] });
    expect(within(foreign).getByText("Foundry leaves these alone: let whatever claimed each one finish, or move it out of its factory label.")).toBeDefined();
    expect(within(foreign).getByText("1 to do")).toBeDefined();
  });

  it("waits for a first status", async () => {
    const region = await show(overview({ name: "foundry", status: null }));
    const foundry = await project(region, "foundry");
    expect(within(foundry).getByText("Wait for the factory's first pass. If this stays, check that a machine that coordinates is on.")).toBeDefined();
    expect(within(foundry).getByText("Nothing to do")).toBeDefined();
  });

  it("says what a model pool that is not free asks, by its state and the fleet's setting", async () => {
    const cases: [PoolLine, string][] = [
      [{ state: "spent" }, "Nothing to do; it frees up on its own. To hold back issues without priority:high meanwhile, set When the model pool is spent above."],
      [{ state: "no_accounts" }, "Enable an account on the gateway of the machine holding the lease."],
      [{ state: "unknown" }, "Nothing to do here: a gateway that cannot be read raises Gateway unhealthy."],
    ];
    for (const [pool, todo] of cases) {
      cleanup();
      const region = await show(overview({ name: "foundry", status: running({ pool }) }, { name: "shop", status: running() }));
      expect(within(await project(region, "foundry")).getByText(todo)).toBeDefined();
    }
    cleanup();
    const deferred = { ...overview({ name: "foundry", status: running({ pool: { state: "spent" } }) }, { name: "shop", status: running({ pool: { state: "spent" } }) }), settings: { ...fleetSettings, pool: "defer_bulk" as const } };
    const region = await show(deferred);
    expect(within(region).getByText("Nothing to do: issues without priority:high are claimed again once capacity returns.")).toBeDefined();
  });

  it("puts a project with something to do before one that only waits, and counts every thing to do", async () => {
    const region = await show(
      overview(
        { name: "waiting", status: running({ to_remove: [{ kind: "vims", run: "r", name: "fac-1-1" }] }) },
        { name: "busy", status: running({ owner_ignored: true, credential: { kind: "login", login: "bot" } }) },
      ),
    );
    const names = within(region)
      .getAllByRole("region")
      .map((r) => r.getAttribute("aria-label"));
    expect(names).toEqual(["busy", "waiting"]);
    expect(within(await project(region, "busy")).getByText("2 to do")).toBeDefined();
  });

  it("shows to-do counts that add up to the settings menu's, the Fleet pool line's included", async () => {
    const empty = { state: "no_accounts" as const };
    const answer = overview({ name: "foundry", status: running({ pool: empty }) }, { name: "shop", status: running({ pool: empty, owner_ignored: true }) });
    const region = await show(answer);
    expect(within(region).getByText("Enable an account on the gateway of each machine holding a lease.")).toBeDefined();
    const counts = within(region)
      .getAllByText(/^\d+ to do$/)
      .map((el) => parseInt(el.textContent ?? "", 10));
    expect(counts).toEqual([1, 1]);
    expect(todoCount(readFactory(answer, undefined, shared, (id) => id))).toBe(2);
  });
});

describe("dismissing a card that needs a look", () => {
  const LOGIN = { kind: "login" as const, login: "tomkaczocha" };
  const two = overview({ name: "foundry", status: status({ credential: APP, idle: "Vims has not answered for 547 passes" }) }, { name: "supplier-portal", status: status({ credential: LOGIN }) });
  const holding = (...dismissed: string[]): SharedSettings => ({ ...shared, dismissed });
  const answers = () => fakeDaemon({ "POST /api/attention/:id/dismiss": () => new Response(null, { status: 204 }), "POST /api/attention/:id/restore": () => new Response(null, { status: 204 }) });
  const posted = (daemon: ReturnType<typeof answers>) => daemon.reads.filter((c) => c.method === "POST").map((c) => decodeURIComponent(c.url));
  const press = (scope: HTMLElement, name: string | RegExp) => fireEvent.click(within(scope).getByRole("button", { name }));

  it("asks first, with nothing sent and the card still there until the dismissal is confirmed", async () => {
    const daemon = answers();
    const region = await show(two);
    press(await project(region, "supplier-portal"), "Dismiss");
    const dialog = await screen.findByRole("dialog", { name: "Dismiss this permanently?" });
    expect(dialog.textContent).toContain("It won't come back for this project.");
    expect(within(dialog).getAllByRole("button").map((b) => b.textContent)).toEqual(["Cancel", "Dismiss"]);
    expect(posted(daemon)).toEqual([]);
    press(dialog, "Dismiss");
    await waitFor(() => expect(posted(daemon)).toEqual(["/api/attention/credential_login:p2/dismiss"]));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("leaves the card and sends nothing on Cancel", async () => {
    const daemon = answers();
    const region = await show(two);
    press(await project(region, "supplier-portal"), "Dismiss");
    press(await screen.findByRole("dialog"), "Cancel");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(posted(daemon)).toEqual([]);
    expect(within(region).getByText("Needs a look · 2")).toBeDefined();
    expect(await project(region, "supplier-portal")).toBeDefined();
  });

  it("dismisses every problem the card shows", async () => {
    const daemon = answers();
    const region = await show(overview({ name: "foundry", status: status({ owner_ignored: true, credential: LOGIN }) }));
    press(await project(region, "foundry"), "Dismiss");
    press(await screen.findByRole("dialog"), "Dismiss");
    await waitFor(() => expect(posted(daemon)).toEqual(["/api/attention/owner_ignored:p1/dismiss", "/api/attention/credential_login:p1/dismiss"]));
  });

  it("keeps the question open with the daemon's reason when the dismissal is refused", async () => {
    fakeDaemon({ "POST /api/attention/:id/dismiss": () => json(503, { error: "the coordinator is older" }) });
    const region = await show(two);
    press(await project(region, "foundry"), "Dismiss");
    const dialog = await screen.findByRole("dialog");
    press(dialog, "Dismiss");
    expect((await within(dialog).findByRole("alert")).textContent).toContain("the coordinator is older");
  });

  it("leaves a dismissed card out of the section and its count, and keeps the others", async () => {
    const region = await show(two, [], holding("credential_login:p2"));
    expect(within(region).getByText("Needs a look · 1")).toBeDefined();
    expect(within(region).getByText(/547 passes/)).toBeDefined();
    expect(within(region).queryByText(/tomkaczocha/)).toBeNull();
    expect(within(region).getByText("Running · 1")).toBeDefined();
  });

  it("shows a card again for a problem other than the one dismissed", async () => {
    const both = overview({ name: "foundry", status: status({ owner_ignored: true, credential: LOGIN }) });
    const card = await project(await show(both, [], holding("credential_login:p1")), "foundry");
    expect(within(card).getByText("1 to do")).toBeDefined();
    expect(within(card).queryByText(/tomkaczocha/)).toBeNull();
  });

  it("draws the dismissed list in the Settings colours", async () => {
    answers();
    const region = await show(two, [], holding("credential_login:p2"));
    press(region, "Dismissed (1)");
    expect(within(region).getByRole("button", { name: "Dismissed (1)" }).className).toContain("--set-");
    const list = within(region).getByRole("list", { name: "Dismissed" });
    expect(list.outerHTML).not.toContain("--flow-");
    expect(within(list).getByRole("button", { name: /^Restore/ }).className).toContain(button);
    list.querySelectorAll("button").forEach((restore) => restore.remove());
    expect(list.outerHTML).toContain("border-(--set-border)");
    expect(list.outerHTML).not.toContain("neutral-");
  });

  it("lists what is dismissed behind a toggle, and restores it", async () => {
    const daemon = answers();
    const region = await show(two, [], holding("factory_idle:p1", "credential_login:p2"));
    expect(within(region).queryByText(/Needs a look/)).toBeNull();
    const toggle = within(region).getByRole("button", { name: "Dismissed (2)" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(within(region).queryByRole("list", { name: "Dismissed" })).toBeNull();
    fireEvent.click(toggle);
    const rows = within(within(region).getByRole("list", { name: "Dismissed" })).getAllByRole("listitem");
    expect(rows.map((r) => r.textContent)).toEqual([expect.stringContaining("foundry"), expect.stringContaining("supplier-portal")]);
    expect(rows[0].textContent).toContain("547 passes");
    press(rows[0], "Restore foundry");
    await waitFor(() => expect(posted(daemon)).toEqual(["/api/attention/factory_idle:p1/restore"]));
  });

  it("has no toggle while nothing is dismissed", async () => {
    const region = await show(two);
    expect(within(region).queryByRole("button", { name: /^Dismissed/ })).toBeNull();
  });
});
