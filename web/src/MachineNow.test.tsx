import { screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState, fleet, type FleetState } from "./fleet";
import { MachineNow, workOn } from "./MachineNow";
import { ProjectChip } from "./ProjectChip";
import { factoryStatus, ME, OTHER, session, settings, terminal, workspace } from "./test-fixtures";
import { renderApp } from "./test-utils";

const RUN = "acme__shop__162__1";
const HELD = "acme__shop__170__1";
const records = [
  workspace(ME, "w1", "run 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1"),
  workspace(ME, "w3", "by hand"), terminal(ME, "t3", "w3"), session(ME, "s3", "w3", "t3"),
];
const status = factoryStatus("p1", { [RUN]: ["w1"] }, { [HELD]: { kind: "stuck", machine: ME, title: "Fix the cart" } });
status.p1.runs[0] = { ...status.p1.runs[0], title: "Add a till", sessions: ["s1"], minutes_used: 30, limits_minutes: 120 };
const state: FleetState = { ...emptyState, synced: true, settings: settings(), records, factory: status };
const studio = fleet(records, state.settings, {}, [ME]).find((m) => m.id === ME)!;

afterEach(() => vi.unstubAllGlobals());

describe("what runs on a machine", () => {
  it("lists factory runs, then held runs, then sessions no run claims, each once", () => {
    expect(workOn(state, studio).map(({ what, title, terminal: open, aside, used, held }) => ({ what, title, open, aside, used, held }))).toEqual([
      { what: "#162", title: "Add a till", open: "t1", aside: "30m", used: 0.25, held: undefined },
      { what: "#170", title: "Fix the cart", open: undefined, aside: "failed", used: 1, held: true },
      { what: "by hand", title: expect.any(String), open: "t3", aside: undefined, used: undefined, held: undefined },
    ]);
  });

  it("leaves out a run that builds on Vims, and says a run waiting for an answer needs info", () => {
    const elsewhere = factoryStatus("p1", { [RUN]: ["w1"] }, { [HELD]: { kind: "needs_info", machine: ME, title: "Fix the cart" } });
    elsewhere.p1.runs[0] = { ...elsewhere.p1.runs[0], host: { kind: "vims", workspace: "v1", unreachable: false } };
    expect(workOn({ ...state, factory: elsewhere }, { ...studio, workspaces: [] }).map(({ title, aside }) => [title, aside])).toEqual([["Fix the cart", "needs info"]]);
  });

  it("leaves out what another machine runs", () => {
    expect(workOn(state, { ...studio, id: OTHER, workspaces: [] })).toEqual([]);
  });

  it("links a run to its terminal and counts sessions against the limit", async () => {
    await renderApp(<MachineNow state={state} machine={studio} limits={{ max_sessions: 3, max_load_per_core: 2, min_free_disk: 0 }} running={2} />);
    const card = screen.getByRole("region", { name: "On this machine" });
    expect(card.textContent).toContain("2 / 3");
    expect(within(card).getByRole("link", { name: "Add a till" }).getAttribute("href")).toBe("/terminals/t1");
  });

  it("says when nothing runs, and shows no limit where there is none", async () => {
    await renderApp(<MachineNow state={{ ...state, factory: {} }} machine={{ ...studio, workspaces: [] }} limits={undefined} running={0} />);
    const card = screen.getByRole("region", { name: "On this machine" });
    expect(card.textContent).toContain("Nothing is running here.");
    expect(card.textContent).not.toContain("/");
  });
});

describe("the chip of the project a run belongs to", () => {
  it.each([["wide", true], ["narrow", false]])("is the chip Settings → Projects shows, on a %s page", async (_, wide) => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: wide, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
    const project = workOn(state, studio)[0].project;
    await renderApp(
      <>
        <div data-testid="projects-page">
          <ProjectChip project={project} />
        </div>
        <MachineNow state={state} machine={studio} limits={undefined} running={1} />
      </>,
    );
    const drawn = screen.getByTestId("projects-page").innerHTML;
    const chips = screen.getAllByTitle(project).slice(1);
    expect(chips.length).toBeGreaterThan(0);
    expect(chips.map((c) => c.outerHTML)).toEqual(chips.map(() => drawn));
  });
});

describe("the way to the Machines view", () => {
  it("opens it from the card, whether or not anything runs", async () => {
    await renderApp(<MachineNow state={state} machine={studio} limits={undefined} running={1} />);
    expect(screen.getByRole("link", { name: "Open in Machines view →" }).getAttribute("href")).toBe("/machines");
  });
});

describe("what runs on a machine, on a phone", () => {
  it("gives each run its minutes or its state, and leads to the Machines view", async () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query, addEventListener: () => {}, removeEventListener: () => {} }));
    await renderApp(<MachineNow state={state} machine={studio} limits={undefined} running={1} />);
    expect(screen.getByText(/^\d+ min$/)).toBeDefined();
    expect(screen.getByText("Failed").className).toContain("--set-err");
    expect(screen.getByText("Fix the cart")).toBeDefined();
    expect(screen.getByRole("link", { name: "Open Machines view" }).getAttribute("href")).toBe("/machines");
  });
});
