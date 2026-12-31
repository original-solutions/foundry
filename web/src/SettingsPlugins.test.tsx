import { cleanup, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { FactoryStatus, RunHost, SharedSettings } from "./api";
import { emptyState, type FleetState } from "./fleet";
import type { CouncilRole } from "./generated/wire";
import { SettingsPlugins } from "./SettingsPlugins";
import { factoryStatus, heldUp, settings } from "./test-fixtures";
import { pageProps, renderApp } from "./test-utils";

const projects = ["demo", "other", "third"].map((name, i) => ({ id: `p${i + 1}`, name, repo: `/tmp/${name}.git` }));
const on = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" as const };
const host = (is: boolean) => ({ kind: "vims" as const, on: is, paused: false, login: "", template: "tpl", gate_template: "" });
const status = (project: string, over: Partial<FactoryStatus> = {}): Record<string, FactoryStatus> => ({ [project]: { ...factoryStatus(project, {})[project]!, ...over } });
const role = (project: string, council?: CouncilRole) => status(project, council && { council });
const quiet = () => ({ ...status("p1"), ...status("p2"), ...status("p3") });
const unheld = (project: string) => status(project, { holds: false });

async function show(shared: Partial<SharedSettings> = {}, over: Partial<FleetState> = {}) {
  const state = { ...emptyState, synced: true, settings: settings({ projects, project_factory: { p1: on, p2: on, p3: on }, ...shared }), ...over };
  cleanup();
  return renderApp(<SettingsPlugins {...pageProps({ state })} />, "/settings/plugins");
}
const row = (name: string) => within(screen.getByRole("table", { name: "Built in" })).getByRole("row", { name: new RegExp(`^${name}`) });
const cells = (name: string) =>
  within(row(name))
    .getAllByRole("cell")
    .slice(1)
    .map((cell) => [...cell.querySelectorAll("p")].map((p) => p.textContent));
const line = (name: string) => row(name).querySelector("[data-line]")!.textContent;

const tone = (name: string) => within(row(name)).getAllByRole("cell")[3]!.querySelector("p")!.className;
const onVims = (host: Partial<RunHost>) => ({ ...factoryStatus("p1", { r1: [] }).p1!.runs[0]!, host: { kind: "vims" as const, workspace: "fac-1", unreachable: false, ...host } });

describe("SettingsPlugins", () => {
  it("opens with the spec's line, and has only the Built in section", async () => {
    await show();
    const page = screen.getByRole("region", { name: "Plugins" });
    expect(document.getElementById(page.getAttribute("aria-describedby")!)!.textContent).toBe("What the factory can use: built into Foundry, or added by you.");
    expect(within(page).getAllByRole("heading").map((h) => h.textContent)).toEqual(["Plugins", "Built in"]);
    expect(within(page).getByText("Part of Foundry. Open one to change its settings.")).toBeDefined();
  });

  it("lists Director, Council and Vims, each with what it does, where it is turned on and a link to its page", async () => {
    await show();
    expect(screen.getAllByRole("columnheader").map((h) => h.textContent)).toEqual(["Plugin", "Turned on", "Used by", "Status"]);
    expect(within(screen.getByRole("table")).getAllByRole("link").map((l) => [l.textContent, l.getAttribute("href")])).toEqual([
      ["Director", "/settings/director"],
      ["Council", "/settings/council"],
      ["Vims", "/settings/integrations/vims"],
    ]);
    expect(row("Director").textContent).toContain("Helps a run that has stopped");
    expect(row("Council").textContent).toContain("Answers questions and reviews");
    expect(row("Vims").textContent).toContain("Extra machines for builds");
    expect(["Director", "Council", "Vims"].map((name) => cells(name)[0])).toEqual([["For the fleet"], ["For each project"], ["For each project"]]);
  });

  it("reads the Director as running or paused, for all projects, with the drafts a person can decide on", async () => {
    await show();
    expect(cells("Director").slice(1)).toEqual([["All projects"], ["Running"]]);
    expect(line("Director")).toBe("All projects · running");

    const drafted = heldUp({ draft: { kind: "needs_info", state: "drafted" } });
    const sent = heldUp({ draft: { kind: "needs_info", state: "drafting" } });
    await show({}, { factory: { ...status("p1", { held_up: [drafted, sent, heldUp()] }) } });
    expect(cells("Director")[2]).toEqual(["Running", "1 draft to review"]);
    expect(line("Director")).toBe("All projects · running · 1 draft");

    await show({ director: { needs_info: "draft", stuck_retry: "draft", answers_per_issue: 2, paused: true } }, { factory: { ...status("p1", { held_up: [drafted] }), ...status("p2", { held_up: [drafted] }) } });
    expect(cells("Director")[2]).toEqual(["Paused", "2 drafts to review"]);
    expect(line("Director")).toBe("All projects · paused · 2 drafts");
  });

  it("names the projects where the council advises or decides now, and how many voting members it has", async () => {
    await show({}, { factory: { ...role("p1", "advises"), ...role("p2", "decides"), ...role("p3") } });
    expect(cells("Council").slice(1)).toEqual([["demo, other"], ["Ready", "3 voting members"]]);
    expect(line("Council")).toBe("demo, other · 3 voting members");

    await show({ council: { seats: [{ lens: "intent" }] } }, { factory: { ...role("p1", "unknown"), ...role("p2"), ...role("p3", "decides") } });
    expect(cells("Council").slice(1)).toEqual([["third"], ["Ready", "1 voting member"]]);
  });

  it("leaves out the drafts of a project whose factory is off, which nobody can decide on", async () => {
    const drafted = { held_up: [heldUp({ draft: { kind: "needs_info", state: "drafted" } })] };
    await show({ project_factory: { p1: { ...on, on: false }, p2: on } }, { factory: { ...status("p1", drafted), ...status("p2", drafted) } });
    expect(cells("Director")[2]).toEqual(["Running", "1 draft to review"]);
  });

  it("still counts the drafts of a project whose factory was switched off after it was on", async () => {
    const drafted = { held_up: [heldUp({ draft: { kind: "needs_info", state: "drafted" } })] };
    await show({ project_factory: { p1: { ...on, paused: true }, p2: on } }, { factory: { ...status("p1", drafted), ...status("p2", drafted) } });
    expect(cells("Director")[2]).toEqual(["Running", "2 drafts to review"]);
  });

  it("leaves out a project whose Factory switch is turned off, and keeps one that runs only through Vims", async () => {
    const decided = { ...role("p1", "decides"), ...role("p2", "decides"), ...role("p3", "decides") };
    await show({ project_factory: { p1: { ...on, paused: true }, p2: on }, project_host: { p3: host(true) } }, { factory: decided });
    expect(cells("Council")[1]).toEqual(["other, third"]);
  });

  it("says where the council's use is not known, for a project with no status or no lease holder", async () => {
    await show({}, { factory: { ...role("p1", "decides"), ...unheld("p2") } });
    expect(cells("Council")[1]).toEqual(["demo, not known yet for other, third"]);
    expect(line("Council")).toBe("demo, not known yet for other, third · 3 voting members");

    await show({}, { factory: { ...role("p1"), ...unheld("p2") } });
    expect(cells("Council")[1]).toEqual(["Not known yet"]);

    await show({ project_factory: { p1: on, p2: { ...on, paused: true } } }, { factory: { ...role("p1"), ...unheld("p2") } });
    expect(cells("Council")[1]).toEqual(["No projects"]);
  });

  it("says where the council's use is not known, for a project whose config could not be read", async () => {
    const unread = status("p2", { holds: true, config_unread: true });
    await show({}, { factory: { ...quiet(), ...role("p1", "decides"), ...unread } });
    expect(cells("Council")[1]).toEqual(["demo, not known yet for other"]);

    await show({}, { factory: { ...quiet(), ...unread } });
    expect(cells("Council")[1]).toEqual(["Not known yet"]);

    await show({}, { factory: { ...quiet(), ...status("p2", { holds: true, idle: ".dw/config.yml: factory.gate is missing", config_unread: true }) } });
    expect(cells("Council")[1]).toEqual(["Not known yet"]);
  });

  it("does not take an idle factory for one whose config could not be read", async () => {
    const idle = "its Factory switch is off, so it claims only for Vims";
    const vimsOnly = { project_factory: { p1: { ...on, on: false } }, project_host: { p1: host(true) } };
    await show(vimsOnly, { factory: status("p1", { holds: true, idle }) });
    expect(cells("Council")[1]).toEqual(["No projects"]);

    await show(vimsOnly, { factory: status("p1", { holds: true, idle, council: "advises" }) });
    expect(cells("Council")[1]).toEqual(["demo"]);
  });

  it("leaves out a project whose factory is off, and one that is no longer in the fleet", async () => {
    await show({ project_factory: { p1: { ...on, on: false }, p2: on } }, { factory: { ...role("p1", "decides"), ...role("p2", "decides"), ...role("gone", "decides") } });
    expect(cells("Council")[1]).toEqual(["other"]);
  });

  it("names the projects with Overflow to Vims on, and the vCPU in use of the limit saved", async () => {
    const workspace = { name: "fac-1", role: "build" as const, vcpu: 4, power: "running" as const, created: "2026-12-31T00:00:00Z" };
    const run = { ...factoryStatus("p1", { r1: [] }).p1!.runs[0]!, host: { kind: "vims" as const, workspace: "fac-1", unreachable: false, workspaces: [workspace] } };
    await show({ project_host: { p1: host(true), p2: host(false), p3: host(true) }, host: { vims: { kind: "vims", login: "bot", vcpu_limit: 12 } } }, { factory: { ...quiet(), ...status("p1", { runs: [run] }) } });
    expect(cells("Vims").slice(1)).toEqual([["demo, third"], ["On", "4 of 12 vCPU in use"]]);
    expect(tone("Vims")).toContain("--set-ok-text");
    expect(line("Vims")).toBe("demo, third · 4 of 12 vCPU in use");
  });

  it("reads a project with Overflow to Vims paused as not using it", async () => {
    await show({ project_host: { p1: { ...host(true), paused: true } } }, { factory: quiet() });
    expect(cells("Vims").slice(1)).toEqual([["No projects"], ["Off", "0 of 8 vCPU in use"]]);
  });

  it.each([
    ["no status", {}, "some not counted"],
    ["no lease holder", unheld("p1"), "some not counted"],
    ["no runs listed yet", status("p1", { holds: true, runs_unlisted: true }), "some not counted"],
    ["a workspace of no known size", status("p1", { runs: [onVims({ workspaces: [{ name: "fac-1", role: "build", power: "running", created: "2026-12-31T00:00:00Z" }] })] }), "some not counted"],
    ["Vims out of reach", status("p1", { runs: [onVims({ unreachable: true })] }), "may be out of date"],
  ])("warns that the vCPU count is not sure with %s", async (_, factory, says) => {
    await show({ project_host: { p1: host(true) } }, { factory });
    expect(cells("Vims")[2]).toEqual(["On", `0 of 8 vCPU in use, ${says}`]);
    expect(tone("Vims")).toContain("--set-warn");
    expect(line("Vims")).toBe(`demo · 0 of 8 vCPU in use, ${says}`);
  });

  it("counts the vCPU of a workspace a person started on Vims", async () => {
    const started = { workspace: "w9", owner: "m1", name: "by-hand", project: "p1", branch: "b", source: "main", power: "running" as const, vcpu: 4 };
    await show({ host: { vims: { kind: "vims", login: "bot", vcpu_limit: 12 } } }, { hostWorkspaces: [started] });
    expect(line("Vims")).toBe("No projects · 4 of 12 vCPU in use");
  });

  it("says when no project uses one", async () => {
    await show({}, { factory: quiet() });
    expect(cells("Council")[1]).toEqual(["No projects"]);
    expect(cells("Vims").slice(1)).toEqual([["No projects"], ["Off", "0 of 8 vCPU in use"]]);
    expect(line("Vims")).toBe("No projects · 0 of 8 vCPU in use");
  });
});
