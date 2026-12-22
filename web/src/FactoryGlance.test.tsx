import { screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { FactoryOverview, FactoryStatus, ProjectFactory } from "./api";
import { emptyState } from "./fleet";
import { FactoryGlance } from "./FactoryGlance";
import { ME, OTHER, settings } from "./test-fixtures";
import { renderApp } from "./test-utils";

const ON: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
const OFF: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };
const APP = { kind: "app" as const, slug: "foundry-app" };

function status(extra: Partial<FactoryStatus> = {}): FactoryStatus {
  return { project: "p1", pass: 3, holds: true, generation: 7, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: APP, ...extra };
}

type Entry = { name: string; factory?: ProjectFactory; status?: FactoryStatus };

const overview = (...entries: Entry[]): FactoryOverview => ({
  settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high", pool: "ignore" },
  projects: entries.map((e, i) => ({ id: `p${i + 1}`, name: e.name, factory: e.factory ?? ON, writer: ME, status: e.status ?? status() })),
});

const LOGIN = status({ credential: { kind: "login", login: "tom" } });
const HELD = status({ holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 } });

async function glance(answer: FactoryOverview | undefined) {
  await renderApp(<FactoryGlance state={{ ...emptyState, settings: settings({}) }} overview={answer} />, "/settings/factory");
  return screen.queryByRole("region", { name: "At a glance" });
}

describe("FactoryGlance", () => {
  it("counts what is left to do at the top of the page and links each project with something to do to its card", async () => {
    const region = (await glance(overview({ name: "replymate", status: LOGIN }, { name: "bridge" }, { name: "site", status: HELD }, { name: "demo", factory: OFF })))!;
    expect(region.textContent).toContain("1 to do");
    const link = within(region).getByRole("link", { name: "replymate" });
    expect(link.getAttribute("href")).toBe("/settings/factory#project:p1");
    expect(within(region).queryByRole("link", { name: "site" })).toBeNull();
    expect(region.textContent).toContain("1 waiting · 1 running · 1 off");
    expect(within(region).getByRole("link", { name: "Status" }).getAttribute("href")).toBe("/settings/factory#status");
  });

  it("adds up every project's to-dos and names at most three, with the rest counted", async () => {
    const owner = status({ owner_ignored: true, credential: { kind: "login", login: "tom" } });
    const region = (await glance(overview({ name: "a", status: owner }, { name: "b", status: LOGIN }, { name: "c", status: LOGIN }, { name: "d", status: LOGIN })))!;
    expect(region.textContent).toContain("5 to do");
    expect(within(region).getAllByRole("link").map((l) => l.textContent)).toEqual(["a", "b", "c", "1 more", "Status ↓"]);
    expect(within(region).getByRole("link", { name: "1 more" }).getAttribute("href")).toBe("/settings/factory#status");
  });

  it("counts a fleet pool with no enabled accounts as one to do, named the model pool", async () => {
    const empty = status({ pool: { state: "no_accounts" } });
    const region = (await glance(overview({ name: "a", status: empty }, { name: "b", status: empty })))!;
    expect(region.textContent).toContain("1 to do");
    expect(within(region).getByRole("link", { name: "model pool" }).getAttribute("href")).toBe("/settings/factory#status");
  });

  it("reads Nothing to do when nothing needs the reader", async () => {
    const region = (await glance(overview({ name: "a" }, { name: "b" }, { name: "site", status: HELD })))!;
    expect(region.textContent).toContain("Nothing to do");
    expect(region.textContent).toContain("1 waiting · 2 running");
    expect(region.textContent).not.toContain("to do in");
  });

  it("shows nothing before the overview arrives or when there are no projects", async () => {
    expect(await glance(undefined)).toBeNull();
    expect(await glance(overview())).toBeNull();
  });
});
