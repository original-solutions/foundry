import { act, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, FactoryOverview, FactorySettings, FactoryStatus, ProjectFactory, SharedSettings, UiMessage } from "./api";
import { emptyState, fleet } from "./fleet";
import type { ArchiveRefused } from "./generated/wire";
import { FleetViewProvider, useFleetView } from "./FleetView";
import { claimsPaused, effectiveFactory, SettingsFactoryStatus } from "./SettingsFactoryStatus";
import { ME, OTHER, sample, settings, workspace } from "./test-fixtures";
import { FakeSocket, json, renderApp } from "./test-utils";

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

  it("is a read-only region named Status, with a Status heading", async () => {
    const region = await show(overview({ name: "foundry" }));
    expect(within(region).getByRole("heading", { name: "Status" })).toBeDefined();
    await project(region, "foundry");
    expect(within(region).queryByRole("textbox")).toBeNull();
    expect(within(region).queryByRole("checkbox")).toBeNull();
    expect(within(region).queryByRole("button")).toBeNull();
    expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
  });

  it("nests its headings under the page's: Status h3, each project h4, a project's lists h5, the refusal list h4", async () => {
    const records = [workspace(ME, "w1", "fix login"), refusing(ME, 3, [{ workspace: "w1", reason: "it has 2 unpushed commits" }])];
    const kept = status({ foreign: [{ issue: 33, title: "Taken elsewhere", state: "claimed" }], to_remove: [{ kind: "vims", run: "acme__foundry__1__1", name: "fac-1-1" }] });
    const region = await show(overview({ name: "foundry", status: kept }), records);
    const level = (name: string) => within(region).getByRole("heading", { name }).tagName;
    expect(level("Status")).toBe("H3");
    expect(level("foundry")).toBe("H4");
    expect(level("Foreign claims")).toBe("H5");
    expect(level("Workspaces still to be removed")).toBe("H5");
    expect(level("Workspaces the tidy will not archive")).toBe("H4");
  });

  it("shows No factory status yet. with no project and no refusal", async () => {
    const region = await show(overview());
    expect(await within(region).findByText("No factory status yet.")).toBeDefined();
    expect(within(region).queryByRole("list", { name: "Workspaces the tidy will not archive" })).toBeNull();
  });

  it("gives each project its own region, in the overview's order", async () => {
    const region = await show(overview({ id: "p2", name: "demo", factory: OFF, status: null }, { id: "p1", name: "foundry" }));
    await project(region, "demo");
    const names = within(region)
      .getAllByRole("region")
      .map((r) => r.getAttribute("aria-label"));
    expect(names).toEqual(["demo", "foundry"]);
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
    expect(within(foundry).getByText("Holds the lease at generation 7, on studio")).toBeDefined();
    expect(within(foundry).getByText("Idle: no issue is ready")).toBeDefined();
  });

  it("shows the idle line of a machine that does not hold the lease, naming the holder", async () => {
    const region = await show(overview({ name: "foundry", status: status({ holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 } }) }));
    const foundry = await project(region, "foundry");
    expect(within(foundry).getByText("Idle here: laptop holds the lease at generation 9")).toBeDefined();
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
    expect(within(await project(region, "other")).getByText("GitHub credential: app foundry-app (installation 4)")).toBeDefined();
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
