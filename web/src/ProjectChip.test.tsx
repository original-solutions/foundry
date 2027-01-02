import { render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState, fleet, type FleetState } from "./fleet";
import { MachineNow } from "./MachineNow";
import { ProjectChip } from "./ProjectChip";
import { SettingsProjects } from "./SettingsProjects";
import { SettingsSchedules } from "./SettingsSchedules";
import { factoryStatus, ME, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp } from "./test-utils";

const projects = ["first-one", "second-one", "demo"].map((name, at) => ({ id: `p${at + 1}`, name, repo: `/tmp/${name}.git` }));
const records = [
  workspace(ME, "w1", "run 162", { project: "p3" }), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1"),
  workspace(ME, "w2", "by hand", { project: "p3" }), terminal(ME, "t2", "w2"), session(ME, "s2", "w2", "t2"),
  workspace(ME, "w3", "left over", { project: "gone" }), terminal(ME, "t3", "w3"), session(ME, "s3", "w3", "t3"),
];
const state: FleetState = { ...emptyState, synced: true, settings: settings({ projects }), records, factory: factoryStatus("p3", { acme__shop__162__1: ["w1"] }, { acme__shop__170__1: { kind: "stuck", machine: ME } }) };
const machines = fleet(records, state.settings, {}, [ME]);
const schedule = { id: "s1", project: "p3", base: "", name: "nightly", model: "opus", prompt: "Bump the deps", when: { every: "day", hour: 9, minute: 0 }, zone: "UTC", paused: false, armed: 0, fired: null, next: null };

const look = (chip: HTMLElement) => chip.outerHTML;
const demo = async (ui: ReactNode, path: string) => {
  const view = await renderApp(ui, path);
  const chips = (await screen.findAllByTitle("demo")).filter((c) => c.dataset.testid === "project-chip").map(look);
  view.unmount();
  return chips;
};

afterEach(() => vi.unstubAllGlobals());

describe("the chip of a project", () => {
  it.each([["wide", true], ["narrow", false]])("is the same on the Projects, Schedules and machine pages, with the machine page %s", async (_, wide) => {
    fakeDaemon({ "GET /api/schedules": () => json(200, { schedules: [schedule] }), "GET /api/factory": () => json(200, { settings: {}, projects: [] }) });
    const drawn = render(<ProjectChip id="p3" projects={projects} />);
    const chip = look(drawn.getByText("DE"));
    drawn.unmount();
    expect(chip).toContain("var(--set-project-3)");

    expect(await demo(<SettingsProjects {...pageProps({ state, machines })} />, "/settings/projects")).toEqual([chip]);
    expect(await demo(<SettingsProjects {...pageProps({ state, machines })} />, "/settings/projects#project:p3")).toEqual([chip, chip]);
    expect(await demo(<SettingsSchedules {...pageProps({ state, machines })} />, "/settings/schedules")).toEqual([chip]);
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: wide, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
    expect(await demo(<MachineNow state={state} machine={machines[0]} limits={undefined} running={1} />, "/")).toEqual([chip, chip, chip]);
  });

  it("is a dim question mark for a project that is not listed", () => {
    render(<ProjectChip id="gone" projects={projects} />);
    const chip = screen.getByText("?");
    expect(chip.style.color).toBe("var(--set-dim)");
    expect(chip.hasAttribute("title")).toBe(false);
  });
});
