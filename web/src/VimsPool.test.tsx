import { render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { FactoryStatus, LiveRun, ManualWorkspace, RunHost, SharedSettings, ToRemove } from "./api";
import { factoryStatus, liveRun, settings } from "./test-fixtures";
import { VimsPool } from "./VimsPool";

type OnHost = NonNullable<RunHost["workspaces"]>[number];
type Power = OnHost["power"];

const NOW = Date.parse("2026-12-04T12:00:00Z");

const projectHost = { kind: "vims" as const, on: true, paused: false, login: "tomkaczocha", template: "t", gate_template: "g" };

const vimsOn = (limit = 8, extra: Partial<SharedSettings> = {}): SharedSettings =>
  settings({
    projects: [
      { id: "p1", name: "demo", repo: "https://github.com/o/demo" },
      { id: "p2", name: "shop", repo: "https://github.com/o/shop" },
    ],
    host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: limit } },
    project_host: { p1: projectHost },
    ...extra,
  });

const onHost = (name: string, power: Power, extra: Partial<OnHost> = {}): OnHost => ({ name, role: "build", vcpu: 4, power, created: "2026-12-04T09:00:00Z", ...extra });

const vimsRun = (run: string, workspaces: OnHost[], extra: Partial<LiveRun> = {}): LiveRun =>
  liveRun({ run, title: `run ${run}`, host: { kind: "vims", workspace: workspaces[0]?.name ?? "", unreachable: false, workspaces }, ...extra });

function status(project: string, runs: LiveRun[], toRemove: ToRemove[] = []): Record<string, FactoryStatus> {
  const base = factoryStatus(project, {})[project];
  return { [project]: { ...base, runs, to_remove: toRemove } };
}

const pool = () => screen.getByRole("article", { name: "Vims" });

const meter = () => within(pool()).getByRole("meter", { name: "vCPU in use" });

const rows = () => within(within(pool()).getByRole("list", { name: "Vims workspaces" })).getAllByRole("listitem");

describe("VimsPool", () => {
  it("says Vims has room while the vCPU in use is under the limit", () => {
    render(<VimsPool statuses={status("p1", [vimsRun("r1", [onHost("r1-build", "running")])])} settings={vimsOn(8)} now={NOW} />);
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
    expect(meter().getAttribute("aria-valuemax")).toBe("8");
    expect(within(pool()).getByText("4 of 8 vCPU in use")).toBeDefined();
    expect(within(pool()).getByText("Vims has room")).toBeDefined();
    expect(within(pool()).queryByText("Vims full")).toBeNull();
  });

  it("says Vims full once the vCPU in use reaches the limit, and what waits", () => {
    const runs = [
      vimsRun("r1", [onHost("r1-build", "running")]),
      vimsRun("r2", [onHost("r2-gate", "running", { role: "gate" })]),
      vimsRun("r3", [], { title: "add search", host: { kind: "vims", workspace: "", unreachable: false, waits_on: "room on Vims" } }),
    ];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(within(pool()).getByText("8 of 8 vCPU in use")).toBeDefined();
    expect(within(pool()).getByText("Vims full")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
    const waits = within(pool()).getByRole("list", { name: "Waiting on Vims" });
    expect(within(waits).getByText(/add search/).textContent).toContain("room on Vims");
  });

  it("does not count a workspace asleep or paused as in use, and still lists it", () => {
    const runs = [vimsRun("r1", [onHost("r1-build", "running")]), vimsRun("r2", [onHost("r2-build", "asleep")]), vimsRun("r3", [onHost("r3-build", "paused")])];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
    expect(within(pool()).getByText("Vims has room")).toBeDefined();
    expect(rows().map((row) => row.textContent)).toEqual([expect.stringContaining("running"), expect.stringContaining("asleep"), expect.stringContaining("paused")]);
  });

  it("puts two projects' workspaces on one card, each with its project, role, age and power", () => {
    const statuses = {
      ...status("p1", [vimsRun("r1", [onHost("demo-build", "running")])]),
      ...status("p2", [vimsRun("r2", [onHost("shop-gate", "asleep", { role: "gate", created: "2026-12-04T11:30:00Z" })])]),
    };
    render(<VimsPool statuses={statuses} settings={vimsOn(16, { project_host: { p1: projectHost, p2: projectHost } })} now={NOW} />);
    expect(screen.getAllByRole("article", { name: "Vims" })).toHaveLength(1);
    const [demo, shop] = rows();
    expect(within(demo).getByText("demo-build")).toBeDefined();
    expect(within(demo).getByText("demo")).toBeDefined();
    expect(within(demo).getByText("build")).toBeDefined();
    expect(within(demo).getByText("made 3 h ago")).toBeDefined();
    expect(within(demo).getByText("running")).toBeDefined();
    expect(within(shop).getByText("shop-gate")).toBeDefined();
    expect(within(shop).getByText("shop")).toBeDefined();
    expect(within(shop).getByText("gate")).toBeDefined();
    expect(within(shop).getByText("made 30 min ago")).toBeDefined();
    expect(within(shop).getByText("asleep")).toBeDefined();
  });

  it("shows a stuck run's stopped workspace as stopped, and does not count it", () => {
    const toRemove: ToRemove[] = [{ kind: "vims", run: "r9", name: "r9-build", waits_on: "Vims refused the remove", on_host: onHost("r9-build", "stopped") }];
    render(<VimsPool statuses={status("p1", [], toRemove)} settings={vimsOn(8)} now={NOW} />);
    const [row] = rows();
    expect(within(row).getByText("r9-build")).toBeDefined();
    expect(within(row).getByText("stopped")).toBeDefined();
    expect(meter().getAttribute("aria-valuenow")).toBe("0");
    expect(within(within(pool()).getByRole("list", { name: "Waiting on Vims" })).getByText("r9-build: Vims refused the remove")).toBeDefined();
  });

  it("counts the sessions of the runs on Vims", () => {
    const runs = [vimsRun("r1", [onHost("r1-build", "running")], { sessions: ["s1", "s3"] }), vimsRun("r2", [onHost("r2-build", "running")], { sessions: ["s2"] })];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(16)} now={NOW} />);
    expect(within(pool()).getByText("2 workspaces · 3 sessions")).toBeDefined();
  });

  it("counts a workspace of unknown power as in use", () => {
    const runs = [vimsRun("r1", [onHost("r1-build", "running")]), vimsRun("r2", [onHost("r2-build", "unknown")])];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(meter().getAttribute("aria-valuenow")).toBe("8");
    expect(within(pool()).getByText("Vims full")).toBeDefined();
    expect(within(rows()[1]).getByText("unknown")).toBeDefined();
  });

  it("lists and counts two projects' workspaces that share a name", () => {
    const statuses = {
      ...status("p1", [vimsRun("p1__12__1", [onHost("fac/12-1", "running")])]),
      ...status("p2", [vimsRun("p2__12__1", [onHost("fac/12-1", "running")])]),
    };
    render(<VimsPool statuses={statuses} settings={vimsOn(8, { project_host: { p1: projectHost, p2: projectHost } })} now={NOW} />);
    expect(rows().map((row) => within(row).getByText("fac/12-1") && row.textContent)).toEqual([expect.stringContaining("demo"), expect.stringContaining("shop")]);
    expect(meter().getAttribute("aria-valuenow")).toBe("8");
    expect(within(pool()).getByText("Vims full")).toBeDefined();
  });

  it("says neither room nor full while a project with Vims on has sent no status", () => {
    const both = vimsOn(8, { project_host: { p1: projectHost, p2: projectHost } });
    render(<VimsPool statuses={status("p1", [vimsRun("r1", [onHost("r1-build", "running")])])} settings={both} now={NOW} />);
    expect(within(pool()).getByText("No status yet from shop, so its workspaces are not counted")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
    expect(within(pool()).queryByText("Vims full")).toBeNull();
  });

  it("says Vims full while a project has sent no status once the vCPU counted reaches the limit", () => {
    const both = vimsOn(8, { project_host: { p1: projectHost, p2: projectHost } });
    const runs = [vimsRun("r1", [onHost("r1-build", "running")]), vimsRun("r2", [onHost("r2-build", "running")])];
    render(<VimsPool statuses={status("p1", runs)} settings={both} now={NOW} />);
    expect(within(pool()).getByText("Vims full")).toBeDefined();
    expect(within(pool()).getByText("No status yet from shop, so its workspaces are not counted")).toBeDefined();
  });

  it("names every project with Vims on that has sent no status", () => {
    render(<VimsPool statuses={{}} settings={vimsOn(8, { project_host: { p1: projectHost, p2: projectHost } })} now={NOW} />);
    expect(within(pool()).getByText("No status yet from demo, shop, so their workspaces are not counted")).toBeDefined();
  });

  it("lists and counts once a workspace one project's status names both as live and as to remove", () => {
    const toRemove: ToRemove[] = [{ kind: "vims", run: "r1", name: "r1-build", on_host: onHost("r1-build", "running") }];
    render(<VimsPool statuses={status("p1", [vimsRun("r1", [onHost("r1-build", "running")])], toRemove)} settings={vimsOn(8)} now={NOW} />);
    expect(rows()).toHaveLength(1);
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
    expect(within(pool()).getByText("Vims has room")).toBeDefined();
  });

  it("says neither room nor full before any project's status has arrived", () => {
    render(<VimsPool statuses={{}} settings={vimsOn(8)} now={NOW} />);
    expect(within(pool()).getByText("No status yet from demo, so its workspaces are not counted")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
  });

  it("counts neither the sessions nor the workspaces of a run that is not on Vims", () => {
    const runs = [vimsRun("r1", [onHost("r1-build", "running")], { sessions: ["s1"] }), liveRun({ run: "r2", sessions: ["s2", "s3"] })];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(within(pool()).getByText("1 workspace · 1 session")).toBeDefined();
    expect(rows()).toHaveLength(1);
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
  });

  it("says nothing of room while a workspace in use has no vCPU known, and names it", () => {
    const runs = [vimsRun("r1", [onHost("r1-build", "running")]), vimsRun("r2", [onHost("r2-build", "running", { vcpu: undefined })])];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
    expect(within(pool()).getByText("No vCPU known for r2-build, so it is not counted")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
    expect(within(pool()).queryByText("Vims full")).toBeNull();
  });

  it("says Vims full while a workspace in use has no vCPU known once the vCPU counted reaches the limit", () => {
    const runs = [
      vimsRun("r1", [onHost("r1-build", "running")]),
      vimsRun("r2", [onHost("r2-build", "running")]),
      vimsRun("r3", [onHost("r3-build", "unknown", { vcpu: undefined })]),
      vimsRun("r4", [onHost("r4-build", "running", { vcpu: undefined })]),
    ];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(within(pool()).getByText("Vims full")).toBeDefined();
    expect(within(pool()).getByText("No vCPU known for r3-build, r4-build, so they are not counted")).toBeDefined();
  });

  it("says Vims has room while only a workspace not in use has no vCPU known", () => {
    const runs = [vimsRun("r1", [onHost("r1-build", "running")]), vimsRun("r2", [onHost("r2-build", "asleep", { vcpu: undefined })])];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(within(pool()).getByText("Vims has room")).toBeDefined();
    expect(within(pool()).queryByText(/No vCPU known/)).toBeNull();
  });

  it("says nothing of room while a project's status does not hold the lease, and names it", () => {
    const both = vimsOn(8, { project_host: { p1: projectHost, p2: projectHost } });
    const idle = { ...factoryStatus("p2", {}).p2, holds: false, not_holding: { kind: "held_by" as const, machine: "machine-9", generation: 4 } };
    render(<VimsPool statuses={{ ...status("p1", [vimsRun("r1", [onHost("r1-build", "running")])]), p2: idle }} settings={both} now={NOW} />);
    expect(within(pool()).getByText("No lease holder heard from for shop, so its workspaces are not counted")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
  });

  it("says nothing of room while no pass has listed a project's runs, and names it", () => {
    const both = vimsOn(8, { project_host: { p1: projectHost, p2: projectHost } });
    const unread = { ...factoryStatus("p2", {}).p2, runs_unlisted: true };
    render(<VimsPool statuses={{ ...status("p1", [vimsRun("r1", [onHost("r1-build", "running")])]), p2: unread }} settings={both} now={NOW} />);
    expect(within(pool()).getByText("Runs not listed yet for shop, so some of its workspaces may not be counted")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
  });

  it("says nothing of room while Vims cannot be reached, as its counts may be out of date", () => {
    const runs = [vimsRun("r1", [onHost("r1-build", "running")]), vimsRun("r2", [onHost("r2-build", "asleep")], { host: { kind: "vims", workspace: "r2-build", unreachable: true, workspaces: [onHost("r2-build", "asleep")] } })];
    render(<VimsPool statuses={status("p1", runs)} settings={vimsOn(8)} now={NOW} />);
    expect(within(pool()).getByText("Vims cannot be reached, so these counts may be out of date")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
  });

  it("leaves out a workspace to remove whose host is not Vims, as a newer build may send", () => {
    const other = { kind: "relay" as unknown as "vims", run: "r5", name: "r5-build", waits_on: "x", on_host: onHost("r5-build", "running") };
    render(<VimsPool statuses={status("p1", [vimsRun("r1", [onHost("r1-build", "running")])], [other])} settings={vimsOn(8)} now={NOW} />);
    expect(rows()).toHaveLength(1);
    expect(meter().getAttribute("aria-valuenow")).toBe("4");
    expect(within(pool()).queryByRole("list", { name: "Waiting on Vims" })).toBeNull();
  });

  it("shows no card while Vims is off", () => {
    const off = vimsOn(8, { project_host: { p1: { ...projectHost, on: false } } });
    render(<VimsPool statuses={status("p1", [vimsRun("r1", [onHost("r1-build", "running")])])} settings={off} now={NOW} />);
    expect(screen.queryByRole("article", { name: "Vims" })).toBeNull();
  });

  it("shows no card before the factory statuses are known", () => {
    render(<VimsPool statuses={undefined} settings={vimsOn(8)} now={NOW} />);
    expect(screen.queryByRole("article", { name: "Vims" })).toBeNull();
  });
});

describe("VimsPool manual workspaces", () => {
  const manual = (name: string, extra: Partial<ManualWorkspace> = {}): ManualWorkspace => ({
    workspace: `w-${name}`,
    owner: "m1",
    name,
    project: "p1",
    branch: "tom/x",
    source: "tpl",
    power: "running",
    vcpu: 2,
    created: "2026-12-04T09:00:00Z",
    ...extra,
  });

  it("says a running manual workspace with no vCPU known is not counted, and leaves it out of the vCPU in use", () => {
    render(<VimsPool statuses={status("p1", [])} settings={vimsOn(8)} now={NOW} manual={[manual("foundry-manual-ab12"), manual("foundry-manual-ef56", { vcpu: undefined })]} />);
    expect(within(pool()).getByText("No vCPU known for foundry-manual-ef56, so it is not counted")).toBeDefined();
    expect(within(pool()).getByText("2 of 8 vCPU in use")).toBeDefined();
    expect(within(pool()).queryByText("Vims has room")).toBeNull();
  });

  it("lists each manual workspace with its power, project, role, vCPU and age, and counts the running ones in use", () => {
    render(<VimsPool statuses={status("p1", [])} settings={vimsOn(8)} now={NOW} manual={[manual("foundry-manual-ab12"), manual("foundry-manual-cd34", { power: "asleep", vcpu: 4 })]} />);
    const [first, second] = rows();
    expect(within(first).getByText("foundry-manual-ab12")).toBeDefined();
    expect(within(first).getByText("running")).toBeDefined();
    expect(within(first).getByText("manual")).toBeDefined();
    expect(within(first).getByText("2 vCPU")).toBeDefined();
    expect(within(first).getByText("made 3 h ago")).toBeDefined();
    expect(within(first).getByText("demo")).toBeDefined();
    expect(within(second).getByText("asleep")).toBeDefined();
    expect(within(pool()).getByText("2 of 8 vCPU in use")).toBeDefined();
  });

  it("leaves out a removed manual workspace", () => {
    render(<VimsPool statuses={status("p1", [])} settings={vimsOn(8)} now={NOW} manual={[manual("foundry-manual-ab12", { removed: true })]} />);
    expect(within(pool()).getByText("No workspaces on Vims")).toBeDefined();
  });

  it("shows the card for manual workspaces even with no project switched on", () => {
    render(<VimsPool statuses={undefined} settings={settings({ host: { vims: { kind: "vims", login: "", vcpu_limit: 8 } } })} now={NOW} manual={[manual("foundry-manual-ab12")]} />);
    expect(within(rows()[0]).getByText("foundry-manual-ab12")).toBeDefined();
  });

  it("renders no card when every manual workspace is removed and no project is switched on", () => {
    render(<VimsPool statuses={undefined} settings={settings({ host: { vims: { kind: "vims", login: "", vcpu_limit: 8 } } })} now={NOW} manual={[manual("foundry-manual-gone", { removed: true })]} />);
    expect(screen.queryByRole("article", { name: "Vims" })).toBeNull();
  });

  it("counts the newest generation of each manual session of a kept manual workspace as a session", () => {
    const session = (name: string, generation: number, workspace: string, kind: "manual" | "factory" = "manual") => ({
      session: name,
      generation,
      owner: "m1",
      workspace,
      project: "p1",
      task: kind === "manual" ? { kind: "manual" as const } : { kind: "factory" as const, run: "o__r__1__1" },
      state: "working" as const,
      offset: 0,
      prompts: 1,
      steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "person" as const },
      power: "running" as const,
    });
    render(
      <VimsPool
        statuses={status("p1", [])}
        settings={vimsOn(8)}
        now={NOW}
        manual={[manual("foundry-manual-ab12"), manual("foundry-manual-gone", { removed: true })]}
        sessions={[session("sv1", 1, "w-foundry-manual-ab12"), session("sv1", 2, "w-foundry-manual-ab12"), session("sv2", 1, "w-foundry-manual-gone"), session("sf1", 1, "w-foundry-manual-ab12", "factory")]}
      />,
    );
    expect(within(pool()).getByText("1 workspace · 1 session")).toBeDefined();
  });
});
