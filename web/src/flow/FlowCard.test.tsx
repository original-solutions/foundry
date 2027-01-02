/// <reference types="node" />
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { FactoryWaiting, HeldUp, LiveRun, Project, SessionState, TerminalState } from "../api";
import type { RunActivity, RunRuling } from "../generated/wire";
import type { MachineView, SessionView, WorkspaceView } from "../fleet";
import { menu, TerminalActions } from "../TerminalMenu";
import { heldUp, liveRun, ME } from "../test-fixtures";
import { Shell, type ShellValue } from "../pages";
import { fakeDaemon, json, renderApp, withFleet } from "../test-utils";
import { button, primaryButton } from "../Modal";
import { forgetExperiments, setExperiment } from "../experiments";
import { FlowCard, Head } from "./FlowCard";
import { clearFlowFilter, setFlowFilter } from "./filter";
import { look } from "./look";
import { COLUMNS, type Column, type FlowBoard, type FlowCard as Placed, type FlowSession, type FlowShadow, type FlowTerminal } from "./place";
import { FlowBoardContext } from "./useFlowBoard";
import { leadOf } from "./cardText";

const NOW = 1_800_000_000_000;
const MIN = 60_000;

const projects: Project[] = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"].map((name, i) => ({ id: `p${i}`, name, repo: "https://github.com/o/r" }));

const studio: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };

function view(extra: Partial<WorkspaceView> = {}): WorkspaceView {
  return { id: "w1", name: "login-fix", branch: "login-fix", base: "main", project: "alpha", projectId: "p0", sessions: [], shells: [], ...extra };
}

function placed(extra: Partial<Placed> = {}): Placed {
  return { key: "k", kind: "manual", column: "building", project: "p0", title: "login-fix", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra };
}

function runCard(item: LiveRun, column: Column, extra: Partial<Placed> = {}): Placed {
  return placed({ key: item.run, kind: "run", column, issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: item.title, run: { item }, ...extra });
}

const held = (item: HeldUp, extra: Partial<Placed> = {}): Placed =>
  placed({ key: item.run, kind: "run", column: "need", issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: item.title ?? "", run: { item, held: item.kind }, ...extra });

const readyCard = (entry: FactoryWaiting, blocked = false): Placed =>
  placed({ key: `p0#${entry.issue}`, kind: "ready", column: "next", issue: entry.issue, issueUrl: `https://github.com/o/r/issues/${entry.issue}`, title: entry.title, ready: entry, blocked });

const sessionRow = (state: SessionState, extra: Partial<Extract<FlowTerminal, { kind: "session" }>> = {}): FlowTerminal => ({
  kind: "session",
  terminal: "t1",
  session: "s1",
  state,
  since: NOW - 14 * MIN,
  model: "opus",
  machine: studio,
  workspace: "w1",
  ...extra,
});

const shellRow = (state: TerminalState, exitCode: number | null = null): FlowTerminal => ({ kind: "shell", terminal: "t2", state, exitCode, machine: studio, workspace: "w1" });

function client() {
  return new QueryClient({ defaultOptions: { mutations: { retry: false }, queries: { retry: false } } });
}

function show(card: Placed, opts: { typical?: number; machines?: MachineView[]; projects?: Project[]; wrap?: (ui: ReactNode) => ReactNode } = {}) {
  const ui = <FlowCard card={card} now={NOW} projects={opts.projects ?? projects} machines={opts.machines ?? [studio]} typical={opts.typical} />;
  render(<QueryClientProvider client={client()}>{opts.wrap ? opts.wrap(ui) : ui}</QueryClientProvider>);
  return screen.getByRole("article");
}

const noShell: ShellValue = {
  openJump: () => {},
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

async function showNeed(card: Placed, opts: { machines?: MachineView[]; wrap?: (ui: ReactNode) => ReactNode } = {}) {
  const ui = <FlowCard card={card} now={NOW} projects={projects} machines={opts.machines ?? [studio]} typical={undefined} />;
  await renderApp(<Shell.Provider value={noShell}>{opts.wrap ? opts.wrap(ui) : ui}</Shell.Provider>, "/");
  return screen.getByRole("article");
}

const rows = (card: HTMLElement) => within(card).getAllByRole("listitem");
const dot = (row: HTMLElement) => row.querySelector("[data-dot]") as HTMLElement;

beforeEach(() => {
  fakeDaemon({});
});

afterEach(() => vi.unstubAllGlobals());

describe("flow card box", () => {
  it("is an article named by its title with the card padding, radius, fill and stroke", () => {
    const card = show(placed());
    expect(screen.getByRole("article", { name: "login-fix" })).toBe(card);
    for (const c of ["p-3", "rounded-lg", "bg-(--flow-card)", "outline-(--flow-border)"]) expect(card.className).toContain(c);
  });
});

describe("flow card session rows", () => {
  const cases: [SessionState, string, string, string][] = [
    ["working", "Working", "bg-(--flow-accent)", "text-(--flow-accent-text)"],
    ["starting", "Starting", "bg-(--flow-accent)", "text-(--flow-accent-text)"],
    ["waiting_for_you", "Waiting for you", "bg-(--flow-warn)", "text-(--flow-warn)"],
    ["failed", "Failed", "bg-(--flow-err)", "text-(--flow-err)"],
    ["stuck", "Stuck", "bg-(--flow-err)", "text-(--flow-err)"],
    ["idle", "Idle", "bg-(--flow-dim)", "text-(--flow-muted)"],
    ["finished", "Ended", "bg-(--flow-dim)", "text-(--flow-muted)"],
  ];

  it.each(cases)("shows %s as %s with its colours and its age", (state, label, dotColour, labelColour) => {
    const card = show(placed({ terminals: [sessionRow(state)] }));
    const row = rows(card)[0];
    expect(within(row).getByText("claude")).toBeDefined();
    expect(within(row).getByText(label).className).toContain(labelColour);
    expect(dot(row).className).toContain(dotColour);
    expect(within(row).getByText("14m")).toBeDefined();
  });

  it("shows an unreachable session with a dim dot, a muted label and its age", () => {
    const row = rows(show(placed({ terminals: [sessionRow("unreachable")] })))[0];
    expect(within(row).getByText("Unreachable").className).toContain("text-(--flow-muted)");
    expect(dot(row).className).toContain("bg-(--flow-dim)");
    expect(within(row).getByText("14m")).toBeDefined();
  });

  it("shows Idle, not Done, for an idle session of a manual card in Ready for merge", () => {
    const row = rows(show(placed({ column: "merge", terminals: [sessionRow("idle")] })))[0];
    expect(within(row).getByText("Idle")).toBeDefined();
    expect(within(row).queryByText("Done")).toBeNull();
  });

  describe("a run's gate workspace sessions", () => {
    const build = { workspace: view({ id: "w1", name: "fac/42-1" }), machine: studio };
    const gate = { workspace: view({ id: "w9", name: "fac/42-1-g1" }), machine: studio };
    const gateRow = (state: SessionState) => sessionRow(state, { terminal: "t9", session: "s9", workspace: "w9" });

    it("names a gate workspace's session gate and its build session claude, each with its own state and age", () => {
      const item = liveRun({ step: "building", gating: true, holds_gate: true, gate_retries_used: 1 });
      const card = show(runCard(item, "gate", { workspaces: [build, gate], terminals: [sessionRow("idle"), gateRow("working")] }));
      const [first, second] = rows(card);
      expect(within(first).getByText("claude")).toBeDefined();
      expect(within(first).getByText("Idle").className).toContain("text-(--flow-muted)");
      expect(within(first).getByText("14m")).toBeDefined();
      expect(within(second).getByText("gate")).toBeDefined();
      expect(within(second).getByText("Working").className).toContain("text-(--flow-accent-text)");
      expect(dot(second).className).toContain("bg-(--flow-accent)");
      expect(within(second).getByText("14m")).toBeDefined();
      expect(card.textContent).not.toMatch(/Gate · attempt/);
    });

    it.each([
      ["failed", "Failed", "bg-(--flow-err)"],
      ["stuck", "Stuck", "bg-(--flow-err)"],
      ["waiting_for_you", "Waiting for you", "bg-(--flow-warn)"],
    ] as [SessionState, string, string][])("keeps a %s session of a run that holds a gate slot as %s", (state, label, dotColour) => {
      const item = liveRun({ step: "building", gating: true, holds_gate: true });
      const row = rows(show(runCard(item, "gate", { workspaces: [build, gate], terminals: [sessionRow(state)] })))[0];
      expect(within(row).getByText("claude")).toBeDefined();
      expect(within(row).getByText(label)).toBeDefined();
      expect(dot(row).className).toContain(dotColour);
    });

    it("names a gate workspace's session gate in Building too, while the run is not gating", () => {
      const item = liveRun({ step: "building", pr_url: "https://github.com/o/r/pull/5" });
      const row = rows(show(runCard(item, "building", { workspaces: [build, gate], terminals: [gateRow("idle")] })))[0];
      expect(within(row).getByText("gate")).toBeDefined();
      expect(within(row).getByText("Idle")).toBeDefined();
    });

    it("names each seat of a council review by its own label", () => {
      const labels = ["correctness 1", "correctness 2", "shipping risk", "intent 1", "intent 2"];
      const seats = labels.map((council, i) => sessionRow("working", { terminal: `t-c${i}`, session: `c${i}`, workspace: "w9", council }));
      const card = show(runCard(liveRun({ step: "building", gating: true }), "gate", { workspaces: [build, gate], terminals: seats }));
      for (const [i, label] of labels.entries()) expect(within(rows(card)[i]).getByText(label)).toBeDefined();
      expect(rows(card)).toHaveLength(5);
    });

    it("names the gate workspace in the head while it is on the fleet, even with no sessions left", () => {
      const item = liveRun({ step: "building", pr_url: "https://github.com/o/r/pull/5" });
      const card = show(runCard(item, "building", { workspaces: [build, gate], terminals: [] }));
      const badge = card.querySelector("[data-gate-workspace]");
      expect(badge?.textContent).toBe("gate · fac/42-1-g1");
      expect(badge?.getAttribute("title")).toBe("Gate workspace fac/42-1-g1");
    });

    it("names the run's newest gate workspace in the head when an older one was left on the fleet", () => {
      const newest = { workspace: view({ id: "w9", name: "fac/42-1-g10" }), machine: studio };
      const left = { workspace: view({ id: "w8", name: "fac/42-1-g2" }), machine: studio };
      const card = show(runCard(liveRun({ step: "building", gating: true }), "gate", { workspaces: [build, newest, left], terminals: [] }));
      expect(card.querySelector("[data-gate-workspace]")?.textContent).toBe("gate · fac/42-1-g10");
    });

    it("shows no gate badge on a run with only its build workspace", () => {
      const card = show(runCard(liveRun({ step: "building" }), "building", { workspaces: [build], terminals: [] }));
      expect(card.querySelector("[data-gate-workspace]")).toBeNull();
    });
  });

  it("shows the session's own label while its run waits for a gate slot", () => {
    const item = liveRun({ step: "building", gating: true, holds_gate: false, activity: "gate_slot" });
    const row = rows(show(runCard(item, "gate", { terminals: [sessionRow("idle")], waitsForGateSlot: true })))[0];
    expect(within(row).getByText("Idle")).toBeDefined();
    expect(within(row).queryByText(/Gate · attempt/)).toBeNull();
  });

  it("shows Done for an idle session of a run in Ready for merge", () => {
    const row = rows(show(runCard(liveRun({ step: "pr-open" }), "merge", { terminals: [sessionRow("idle")] })))[0];
    expect(within(row).getByText("Done").className).toContain("text-(--flow-ok)");
    expect(dot(row).className).toContain("bg-(--flow-ok)");
  });

  it("shows the model in mono dim, hidden by a container query under 200px", () => {
    const card = show(placed({ terminals: [sessionRow("working", { model: "sonnet" })] }));
    const box = card.parentElement as HTMLElement;
    expect(box.className.split(" ")).toEqual(["@container"]);
    expect(card.className).not.toContain("@container");
    const model = within(card).getByText("sonnet");
    for (const c of ["font-flow-mono", "text-[10px]", "text-(--flow-dim)", "@max-[200px]:hidden"]) expect(model.className).toContain(c);
  });

  it("lets the state and age wrap under the name in a card too narrow for one line, instead of running past the card", () => {
    const card = show(placed({ terminals: [sessionRow("idle", { model: "opus" })] }));
    const [row] = rows(card);
    expect(row.className.split(" ")).toContain("flex-wrap");
    expect(within(row).getByText("Idle").parentElement?.className.split(" ")).toContain("ml-auto");
  });
});

describe("shadow council rows", () => {
  const seat = (name: string, state: SessionState, k: number, minutes = 3) => sessionRow(state, { session: `${name}${k}`, terminal: `t-${name}${k}`, workspace: `x${k}`, seat: name, since: NOW - minutes * MIN }) as FlowSession;
  const council = (k: number, state: SessionState = "working"): FlowShadow => {
    const seats = [seat("correctness", "working", k), seat("shipping risk", state, k, 8), seat("intent", "idle", k)];
    return { number: k, workspace: `x${k}`, seats, top: seats[1] };
  };

  it("shows one row per council after the sessions and before the shells, with no model", () => {
    const own = sessionRow("working");
    const box = show(runCard(liveRun({}), "building", { workspaces: [{ workspace: view(), machine: studio }], terminals: [own, shellRow("running")], lead: own, shadows: [council(1), council(2, "waiting_for_you")] }));
    expect(rows(box).map((row) => row.textContent)).toEqual(["claudeopusWorking14m", "shadow council 1Working8m", "shadow council 2Waiting for you8m", "shellOpen"]);
    expect(dot(rows(box)[2]).className).toBe(dot(rows(box)[1]).className.replace("--flow-accent", "--flow-warn"));
  });

  it("shows the rows on a run with no other terminal", () => {
    expect(rows(show(runCard(liveRun({}), "building", { shadows: [council(1)] })))).toHaveLength(1);
  });

  it("titles a shadow's own card by its council and issue, with the one row", () => {
    const { seats, ...rest } = council(1);
    const box = show(placed({ title: "Shadow council 1 · #12", workspaces: [{ workspace: view({ id: "x1", name: "fac/12-1-s1" }), machine: studio }], terminals: seats, lead: seats[0], shadows: [{ seats, ...rest }] }));
    expect(box.getAttribute("aria-label")).toBe("Shadow council 1 · #12");
    expect(rows(box).map((row) => row.textContent)).toEqual(["shadow council 1Working8m"]);
  });
});

describe("ended gate session row", () => {
  const build = { workspace: view({ id: "w1", name: "fac/42-1" }), machine: studio };
  const gate = { workspace: view({ id: "w9", name: "fac/42-1-g1" }), machine: studio };
  const gating = liveRun({ step: "building", gating: true, holds_gate: true });
  const ended = (state: SessionState, extra: Partial<NonNullable<Placed["ended"]>> = {}): Placed["ended"] => ({ workspace: "w9", state, model: "opus", since: NOW - 14 * MIN, ...extra });

  it("shows the ended gate session as gate with its model, Ended in the idle colours and its age, after the sessions and before the shells", () => {
    const card = show(runCard(gating, "gate", { workspaces: [build, gate], terminals: [sessionRow("idle"), shellRow("exited", 0)], ended: ended("finished") }));
    const [first, second, third] = rows(card);
    expect(rows(card)).toHaveLength(3);
    expect(within(first).getByText("claude")).toBeDefined();
    expect(within(second).getByText("gate").className).toContain("text-(--flow-text)");
    expect(within(second).getByText("opus").className).toContain("@max-[200px]:hidden");
    expect(within(second).getByText("Ended").className).toContain("text-(--flow-muted)");
    expect(dot(second).className).toContain("bg-(--flow-dim)");
    expect(within(second).getByText("14m")).toBeDefined();
    expect(within(third).getByText("shell")).toBeDefined();
  });

  it("shows a council's ended seat by its own label", () => {
    const row = rows(show(runCard(gating, "gate", { workspaces: [build, gate], terminals: [sessionRow("idle")], ended: ended("finished", { council: "intent 2" }) })))[1];
    expect(within(row).getByText("intent 2")).toBeDefined();
    expect(within(row).queryByText("gate")).toBeNull();
  });

  it("shows a failed one as Failed in the error colours", () => {
    const row = rows(show(runCard(gating, "gate", { workspaces: [build, gate], terminals: [sessionRow("idle")], ended: ended("failed") })))[1];
    expect(within(row).getByText("gate")).toBeDefined();
    expect(within(row).getByText("Failed").className).toContain("text-(--flow-err)");
    expect(dot(row).className).toContain("bg-(--flow-err)");
  });

  it("shows no age when the ended session has no since", () => {
    const row = rows(show(runCard(gating, "gate", { workspaces: [build, gate], terminals: [sessionRow("idle")], ended: ended("finished", { since: undefined }) })))[1];
    expect(within(row).getByText("Ended")).toBeDefined();
    expect(row.textContent).not.toMatch(/\d+m/);
  });

  it("shows the row on a card with no terminal rows", () => {
    const card = show(runCard(gating, "gate", { workspaces: [build, gate], terminals: [], ended: ended("finished") }));
    expect(rows(card)).toHaveLength(1);
    expect(within(rows(card)[0]).getByText("gate")).toBeDefined();
  });

  it("is never the card's lead terminal", () => {
    expect(leadOf(runCard(gating, "gate", { workspaces: [build, gate], terminals: [], ended: ended("finished") }))).toBeUndefined();
    expect(leadOf(runCard(gating, "gate", { workspaces: [build, gate], terminals: [shellRow("exited")], ended: ended("finished") }))).toBe("t2");
  });
});

describe("flow card shell rows", () => {
  it.each([
    ["running", "Open"],
    ["exited", "Ended"],
    ["unreachable", "Unreachable"],
  ] as [TerminalState, string][])("shows a %s shell as %s with no age", (state, label) => {
    const row = rows(show(placed({ terminals: [shellRow(state, state === "exited" ? 1 : null)] })))[0];
    expect(within(row).getByText("shell").className).toContain("text-(--flow-muted)");
    expect(within(row).getByText(label).className).toContain("text-(--flow-muted)");
    expect(dot(row).className).toContain("bg-(--flow-dim)");
    expect(row.textContent).not.toMatch(/\d+m/);
  });

  it("gives a ready card no terminal rows", () => {
    expect(within(show(readyCard({ issue: 7, title: "Ship it", reason: "ready", run: null }))).queryAllByRole("listitem")).toEqual([]);
  });
});

describe("flow card head", () => {
  it.each([
    [0, "text-(--flow-chip-1)", "bg-(--flow-chip-1-fill)", "AL"],
    [4, "text-(--flow-chip-5)", "bg-(--flow-chip-5-fill)", "EP"],
    [5, "text-(--flow-chip-1)", "bg-(--flow-chip-1-fill)", "ZE"],
  ])("colours the chip of the project at position %i", (at, text, fill, initials) => {
    const chip = within(show(placed({ project: `p${at}` }))).getByText(initials);
    expect(chip.className).toContain(text);
    expect(chip.className).toContain(fill);
  });

  it("links the issue in muted and the PR in ok, in a new tab, underlined on hover only", () => {
    const card = show(runCard(liveRun({ title: "Fix login", pr_url: "https://github.com/o/r/pull/77" }), "merge", { prUrl: "https://github.com/o/r/pull/77" }));
    const issue = within(card).getByRole("link", { name: "#42" });
    expect(issue.getAttribute("href")).toBe("https://github.com/o/r/issues/42");
    expect(issue.getAttribute("target")).toBe("_blank");
    expect(issue.className).toContain("text-(--flow-muted)");
    expect(issue.className).toContain("hover:underline");
    const pr = within(card).getByRole("link", { name: "PR #77" });
    expect(pr.getAttribute("href")).toBe("https://github.com/o/r/pull/77");
    expect(pr.getAttribute("target")).toBe("_blank");
    expect(pr.className).toContain("text-(--flow-ok)");
    expect(pr.className).toContain("hover:underline");
  });

  it("shows only the chip on a manual card whose branch names no issue", () => {
    const card = show(placed({ workspaces: [{ workspace: view(), machine: studio }] }));
    expect(within(card).queryByRole("link")).toBeNull();
    expect(within(card).getByText("AL")).toBeDefined();
  });

  it.each([
    ["t3/1262", "1262"],
    ["fac/1262-1", "1262"],
  ])("links the issue a manual card's branch %s names", (branch, issue) => {
    const card = show(placed({ workspaces: [{ workspace: view({ branch }), machine: studio }] }));
    expect(within(card).getByRole("link", { name: `#${issue}` }).getAttribute("href")).toBe(`https://github.com/o/r/issues/${issue}`);
  });

  it("shows a manual card's issue as plain text when the project's repo is not on GitHub", () => {
    const local = projects.map((p) => ({ ...p, repo: "https://gitlab.com/o/r" }));
    const card = show(placed({ workspaces: [{ workspace: view({ branch: "t3/1262" }), machine: studio }] }), { projects: local });
    expect(within(card).queryByRole("link")).toBeNull();
    expect(within(card).getByText("#1262").tagName).toBe("SPAN");
  });
});

describe("flow card manual pull request", () => {
  const manual = (extra: Partial<Placed> = {}) => placed({ column: "merge", workspaces: [{ workspace: view({ branch: "fac/1270-1" }), machine: studio }], ...extra });

  it("links a manual card's pull request in ok, in a new tab, underlined on hover only, after its issue as on a run card", () => {
    const card = show(manual({ prUrl: "https://github.com/o/r/pull/1441" }));
    const pr = within(card).getByRole("link", { name: "PR #1441" });
    expect(pr.getAttribute("href")).toBe("https://github.com/o/r/pull/1441");
    expect(pr.getAttribute("target")).toBe("_blank");
    expect(pr.getAttribute("rel")).toBe("noreferrer");
    for (const c of ["font-flow-mono", "text-[11px]", "text-(--flow-ok)", "hover:underline"]) expect(pr.className).toContain(c);
    expect(within(card).getAllByRole("link").map((l) => l.textContent)).toEqual(["#1270", "PR #1441"]);
  });

  it("draws a manual card's pull request link with the same markup as a run card's", () => {
    const url = "https://github.com/o/r/pull/77";
    const run = within(show(runCard(liveRun({ title: "Fix login", pr_url: url }), "merge", { prUrl: url }))).getByRole("link", { name: "PR #77" }).outerHTML;
    cleanup();
    const own = within(show(manual({ prUrl: url }))).getByRole("link", { name: "PR #77" }).outerHTML;
    expect(own).toBe(run);
  });

  it("shows no pull request link on a manual card with no pull request", () => {
    const card = show(manual());
    expect(within(card).queryByText(/^PR #/)).toBeNull();
    expect(within(card).getAllByRole("link").map((l) => l.textContent)).toEqual(["#1270"]);
  });

  it("still says the PR read failed on a manual card whose pull request read failed", () => {
    const card = show(manual({ prReadFailed: true }));
    expect(within(card).getByText("PR read failed").className).toContain("text-(--flow-warn)");
    expect(within(card).queryByText(/^PR #/)).toBeNull();
  });
});

describe("copy link buttons", () => {
  const prUrl = "https://github.com/o/r/pull/77";
  const withPr = () => runCard(liveRun({ title: "Fix login", pr_url: prUrl }), "merge", { prUrl });

  it("follows the issue link and the pull request link of a run card, each the link's next sibling", () => {
    const card = show(withPr());
    const issue = within(card).getByRole("link", { name: "#42" });
    const pr = within(card).getByRole("link", { name: "PR #77" });
    expect(issue.nextElementSibling).toBe(within(card).getByRole("button", { name: "Copy link to #42" }));
    expect(pr.nextElementSibling).toBe(within(card).getByRole("button", { name: "Copy link to PR #77" }));
    expect(within(card).getAllByRole("link").map((l) => l.textContent)).toEqual(["#42", "PR #77"]);
  });

  it("puts no button after an issue number shown as plain text", () => {
    const local = projects.map((p) => ({ ...p, repo: "https://gitlab.com/o/r" }));
    const card = show(placed({ workspaces: [{ workspace: view({ branch: "t3/1262" }), machine: studio }] }), { projects: local });
    expect(within(card).getByText("#1262").tagName).toBe("SPAN");
    expect(within(card).queryByRole("button", { name: /link to/ })).toBeNull();
  });

  it("leaves an alert card's head without one", async () => {
    const one = { id: "i1", kind: "factory_stuck", machine: ME, machine_name: "foundry-studio", project: "p0", what: "Stuck: why", todo: "look", terminal: null, issue_url: "https://github.com/o/r/issues/42", pr_url: prUrl, retryable: false };
    const card = await showNeed(placed({ key: "a1", kind: "alert", column: "need", issue: 42, issueUrl: "https://github.com/o/r/issues/42", prUrl, items: [one] }));
    expect(within(card).queryByRole("button", { name: /link to/ })).toBeNull();
  });

  it("keeps the peek's head links and draws no copy buttons there, as the peek's link rows carry them", () => {
    render(<Head card={withPr()} projects={projects} machines={[]} peek />);
    expect(screen.getByRole("link", { name: "#42" }).getAttribute("href")).toBe("https://github.com/o/r/issues/42");
    expect(screen.getByRole("link", { name: "PR #77" }).getAttribute("href")).toBe(prUrl);
    expect(screen.queryByRole("button", { name: /link to/ })).toBeNull();
  });

  it("names the head row as the group the buttons show on", () => {
    const card = show(withPr());
    expect(within(card).getByRole("link", { name: "#42" }).closest("[class~='group/head']")).not.toBeNull();
  });

  it("lets the head row wrap under a coarse pointer, with a row gap that keeps 40 px boxes on two lines apart, and stays on one line with a fine pointer", () => {
    const card = show(withPr());
    const head = within(card).getByRole("link", { name: "#42" }).closest("[class~='group/head']")!;
    const classes = head.className.split(" ");
    expect(classes).toContain("pointer-coarse:flex-wrap");
    expect(classes).toContain("pointer-coarse:gap-y-7");
    expect(classes).not.toContain("flex-wrap");
  });

  it("keeps each link and its copy button together when the head row wraps, putting the button under its link only when the pair alone is wider than the head", () => {
    const { container } = render(<Head card={withPr()} projects={projects} machines={[]} />);
    const head = container.querySelector("[class~='group/head']")!;
    for (const [name, button] of [["#42", "Copy link to #42"], ["PR #77", "Copy link to PR #77"]]) {
      const link = within(head as HTMLElement).getByRole("link", { name });
      const pair = link.parentElement!;
      expect(pair).not.toBe(head);
      expect(pair.parentElement).toBe(head);
      expect(pair.children).toHaveLength(2);
      expect(link.nextElementSibling).toBe(within(head as HTMLElement).getByRole("button", { name: button }));
      expect(pair.className.split(" ")).toEqual(expect.arrayContaining(["inline-flex", "items-center", "gap-1.5", "pointer-coarse:flex-wrap", "pointer-coarse:gap-y-7"]));
    }
  });

  it("lets the gate badge shrink rather than wrap under a coarse pointer", () => {
    const build = { workspace: view({ id: "w1", name: "fac/42-1" }), machine: studio };
    const gate = { workspace: view({ id: "w9", name: "fac/42-1-g1" }), machine: studio };
    const card = show(runCard(liveRun({ step: "building", pr_url: prUrl }), "building", { workspaces: [build, gate], terminals: [], prUrl }));
    const classes = card.querySelector("[data-gate-workspace]")!.className.split(" ");
    for (const c of ["ml-auto", "min-w-0", "truncate", "pointer-coarse:basis-0", "pointer-coarse:grow", "pointer-coarse:max-w-fit"]) expect(classes).toContain(c);
  });

  it("copies the link's href without picking the card or opening the link", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    const onPick = vi.fn();
    const opened = vi.fn((event: Event) => event.preventDefault());
    render(
      <QueryClientProvider client={client()}>
        <FlowCard card={withPr()} now={NOW} projects={projects} machines={[studio]} typical={undefined} onPick={onPick} />
      </QueryClientProvider>,
    );
    for (const link of screen.getAllByRole("link")) link.addEventListener("click", opened);
    try {
      await act(async () => {
        fireEvent.click(screen.getByRole("button", { name: "Copy link to PR #77" }));
      });
      expect(writeText).toHaveBeenCalledWith(prUrl);
      expect(screen.getByRole("button", { name: "Copied link to PR #77" })).toBeDefined();
      expect(onPick).not.toHaveBeenCalled();
      expect(opened).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("alert card issue link", () => {
  const issuePage = "https://github.com/o/r/issues/42";
  const claimed = { id: "i1", kind: "foreign_claim", machine: ME, machine_name: "foundry-studio", project: "p0", what: "Claimed elsewhere: another factory holds #42", todo: "look", terminal: null, issue_url: issuePage, pr_url: null, retryable: false };
  const alert = () => placed({ key: "a1", kind: "alert", column: "need", items: [claimed] });

  async function showAlert() {
    const { router } = await renderApp(
      <Shell.Provider value={noShell}>
        <FlowCard card={alert()} now={NOW} projects={projects} machines={[studio]} typical={undefined} />
      </Shell.Provider>,
      "/",
    );
    return { card: screen.getByRole("article"), router };
  }

  it("opens the issue from the head link and does not follow Open Settings", async () => {
    const { card, router } = await showAlert();
    expect(within(card).getByRole("link", { name: "Open Settings" })).toBeDefined();
    fireEvent.click(within(card).getByRole("link", { name: "#42" }));
    await act(async () => {});
    expect(router.state.location.pathname).toBe("/");
  });

  it("still follows Open Settings from a click elsewhere on the card", async () => {
    const { card, router } = await showAlert();
    fireEvent.click(within(card).getByRole("heading"));
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings/factory"));
  });
});

describe("flow card title", () => {
  it("shows a run's title, in Inter 13 on an 18px line", () => {
    const title = within(show(runCard(liveRun({ title: "Fix login" }), "building"))).getByRole("heading", { name: "Fix login" });
    expect(title.className).toContain("text-[13px]");
    expect(title.className).toContain("leading-[18px]");
  });

  it("shows a held run's title, else its issue", async () => {
    expect(within(await showNeed(held(heldUp({ title: "Held work" })))).getByRole("heading", { name: "Held work" })).toBeDefined();
  });

  it("falls back to the issue number when a held run has no title", async () => {
    expect(within(await showNeed(held(heldUp()))).getByRole("heading", { name: "#42" })).toBeDefined();
  });

  it("shows a manual card's lead session title, else its workspace name", () => {
    const sessions: SessionView[] = [{ id: "s1", model: "opus", name: "claude", state: "working", terminal: "t1", title: "Tidy the login page" }];
    const lead = sessionRow("working");
    expect(within(show(placed({ workspaces: [{ workspace: view({ sessions }), machine: studio }], terminals: [lead], lead }))).getByRole("heading", { name: "Tidy the login page" })).toBeDefined();
  });

  it("clamps a long title at five lines, breaking long words, with the whole title as its tooltip", () => {
    const long = `fm-fix ${"a long workspace name ".repeat(15)}`.trim();
    const sessions: SessionView[] = [{ id: "s1", model: "opus", name: "claude", state: "working", terminal: "t1" }];
    const lead = sessionRow("working");
    const title = within(show(placed({ workspaces: [{ workspace: view({ sessions, name: long }), machine: studio }], terminals: [lead], lead }))).getByRole("heading", { name: long });
    expect(title.className.split(" ")).toEqual(expect.arrayContaining(["line-clamp-5", "break-words"]));
    expect(title.getAttribute("title")).toBe(long);
  });

  describe("a reason with a long unbroken word", () => {
    const token = "api::machine_add::tests::a_listing_the_coordinator_cannot_read_is_reported_to_the_person";

    describe("a long Need you reason", () => {
      const sized = (length: number) => `${token} `.repeat(Math.ceil(length / (token.length + 1))).slice(0, length);
      const whole = (card: HTMLElement) => within(card).queryByRole("button", { name: "Whole reason" });
      const reasonOf = (card: HTMLElement) => card.querySelector("[data-reason]") as HTMLElement;

      const runOf = (card: HTMLElement) => card.querySelector("[data-run-message]") as HTMLElement;
      const runText = (card: HTMLElement) => runOf(card).querySelector("[data-run-text]") as HTMLElement;
      const capitalised = (said: string) => said.charAt(0).toUpperCase() + said.slice(1);

      it("draws a held run card's 3,500-character reason as its RUN block, cut at 6 lines and breaking long words, with the whole reason as its text and a Whole reason button after it", async () => {
        const said = sized(3500);
        expect(token.length).toBeGreaterThanOrEqual(80);
        expect(said).toHaveLength(3500);
        const card = await showNeed(held(heldUp({ reason: said })));
        expect(reasonOf(card)).toBeNull();
        const box = runOf(card);
        expect(box.getAttribute("data-run-message")).toBe("stuck");
        expect(box.firstElementChild?.textContent).toBe("RUN · STUCK");
        const text = runText(card);
        expect(text.className.split(" ")).toEqual(expect.arrayContaining(["text-xs", "leading-[17px]", "text-(--flow-text)", "break-words", "line-clamp-6"]));
        expect(text.className).not.toContain("line-clamp-8");
        expect(text.getAttribute("title")).toBeNull();
        expect(text.textContent).toBe(capitalised(said));
        const button = whole(card) as HTMLButtonElement;
        expect(button.type).toBe("button");
        expect(button.className.split(" ")).toEqual(expect.arrayContaining(["text-xs", "text-(--flow-muted)", "underline", "underline-offset-2"]));
        expect(box.nextElementSibling).toBe(button);
      });

      it("heads a held needs-info run card's block RUN · NEEDS INFO", async () => {
        const card = await showNeed(held(heldUp({ kind: "needs_info", reason: "which login page?" })));
        expect(reasonOf(card)).toBeNull();
        expect(runOf(card).getAttribute("data-run-message")).toBe("needs_info");
        expect(runOf(card).firstElementChild?.textContent).toBe("RUN · NEEDS INFO");
        expect(runText(card).textContent).toBe("Which login page?");
      });

      it("cuts a reason of exactly 160 characters at 6 lines with no Whole reason button", async () => {
        const card = await showNeed(held(heldUp({ reason: sized(160) })));
        expect(runText(card).textContent).toHaveLength(160);
        expect(runText(card).className.split(" ")).toContain("line-clamp-6");
        expect(whole(card)).toBeNull();
      });

      it("shows the Whole reason button for a reason of 161 characters", async () => {
        const card = await showNeed(held(heldUp({ reason: sized(161) })));
        expect(runText(card).textContent).toHaveLength(161);
        expect(whole(card)).not.toBeNull();
      });

      it("clamps a manual card's reason too", async () => {
        const said = sized(500);
        const sessions: SessionView[] = [{ id: "s1", model: "opus", name: "claude", state: "waiting_for_you", terminal: "t1", said }];
        const lead = sessionRow("waiting_for_you");
        const card = await showNeed(placed({ column: "need", workspaces: [{ workspace: view({ sessions }), machine: studio }], terminals: [lead], lead }));
        expect(reasonOf(card).textContent).toBe(said);
        expect(reasonOf(card).className.split(" ")).toContain("line-clamp-8");
        expect(card.querySelector("[data-run-message]")).toBeNull();
        expect(whole(card)).not.toBeNull();
      });

      it("leaves an alert card's reason without the clamp or the button", async () => {
        const said = sized(3500);
        const one = { id: "i1", kind: "factory_stuck", machine: ME, machine_name: "foundry-studio", project: "p0", what: `Stuck: ${said}`, todo: "look", terminal: null, issue_url: null, pr_url: null, retryable: false };
        const card = await showNeed(placed({ key: "a1", kind: "alert", column: "need", items: [one] }));
        expect(reasonOf(card).textContent).toBe(said);
        expect(reasonOf(card).className).not.toMatch(/line-clamp|truncate/);
        expect(card.querySelector("[data-run-message]")).toBeNull();
        expect(whole(card)).toBeNull();
      });

      describe("review round 1: a short held reason that takes more than 6 lines", () => {
        const PARTS = "the session stopped and said it was stuck\n\nI didn't change anything.\n\n**What failed:** two rows:\n- `a`\n- `b`\n- `c`\n- `d`";

        it("runs a reason of 160 characters or fewer on as one text, so the 6 lines hold all of it with no Whole reason", async () => {
          expect(PARTS.length).toBeLessThanOrEqual(160);
          const card = await showNeed(held(heldUp({ reason: PARTS })));
          const text = runText(card);
          expect(text.className.split(" ")).toContain("line-clamp-6");
          expect(text.textContent).toBe("The session stopped and said it was stuck I didn't change anything. What failed: two rows: - a - b - c - d");
          expect([...text.querySelectorAll("p, ul, li")].every((e) => e.className.split(" ").includes("inline"))).toBe(true);
          expect(text.querySelectorAll("li")).toHaveLength(4);
          expect(whole(card)).toBeNull();
        });

        it("runs seven one-word lines on and keeps six on their own lines", async () => {
          const seven = await showNeed(held(heldUp({ reason: "one\ntwo\nthree\nfour\nfive\nsix\nseven" })));
          expect(runText(seven).querySelector("p")?.className.split(" ")).toContain("inline");
          expect(whole(seven)).toBeNull();
          cleanup();
          const six = await showNeed(held(heldUp({ reason: "one\ntwo\nthree\n\nfour\nfive\nsix" })));
          expect(runText(six).querySelector("p")?.className.split(" ")).not.toContain("inline");
          expect(whole(six)).toBeNull();
        });

        it("keeps the paragraphs and list of a reason over 160 characters, and shows Whole reason", async () => {
          const card = await showNeed(held(heldUp({ reason: `${PARTS}\n\n${sized(60)}` })));
          expect(runText(card).querySelector("ul")?.className.split(" ")).toContain("list-disc");
          expect(runText(card).querySelector(".inline")).toBeNull();
          expect(whole(card)).not.toBeNull();
        });

        it("shows no Whole reason on a waiting session's card whose short reason has seven lines", async () => {
          const said = "one\ntwo\nthree\nfour\nfive\nsix\nseven";
          const sessions: SessionView[] = [{ id: "s1", model: "opus", name: "claude", state: "waiting_for_you", terminal: "t1", said }];
          const lead = sessionRow("waiting_for_you");
          const card = await showNeed(placed({ column: "need", workspaces: [{ workspace: view({ sessions }), machine: studio }], terminals: [lead], lead }));
          expect(reasonOf(card).textContent).toBe(said);
          expect(whole(card)).toBeNull();
        });

        it("counts a line too long for one row of the card as the rows it wraps to", async () => {
          const said = `one\ntwo\nthree\nfour\n${"word ".repeat(20).trim()}`;
          expect(said.length).toBeLessThanOrEqual(160);
          const card = await showNeed(held(heldUp({ reason: said })));
          expect(runText(card).querySelector("p")?.className.split(" ")).toContain("inline");
          expect(whole(card)).toBeNull();
        });
      });

      it("hands a press of Whole reason to the card's onPick and asks it to keep the peek open", async () => {
        const onPick = vi.fn();
        await renderApp(
          <Shell.Provider value={noShell}>
            <FlowCard card={held(heldUp({ reason: sized(400) }))} now={NOW} projects={projects} machines={[studio]} typical={undefined} onPick={onPick} />
          </Shell.Provider>,
          "/",
        );
        fireEvent.click(screen.getByRole("button", { name: "Whole reason" }));
        expect(onPick).toHaveBeenCalledTimes(1);
        expect(onPick.mock.calls[0][0].type).toBe("click");
        expect(onPick.mock.calls[0][1]).toBe(true);
      });
    });

    it("breaks long words in an Up next card's reason and shows the whole reason", () => {
      const said = `waits on ${token}`;
      const reason = show(readyCard({ issue: 7, title: "a", reason: said, run: null })).querySelector("[data-ready-reason]") as HTMLElement;
      expect(reason.className.split(" ")).toEqual(expect.arrayContaining(["text-xs", "leading-[17px]", "text-(--flow-muted)", "break-words"]));
      expect(reason.className).not.toMatch(/line-clamp|truncate/);
      expect(reason.getAttribute("title")).toBeNull();
      expect(reason.textContent).toBe(said);
    });
  });

  it("shows the workspace name when the lead session has no title", () => {
    const sessions: SessionView[] = [{ id: "s1", model: "opus", name: "claude", state: "working", terminal: "t1" }];
    const lead = sessionRow("working");
    expect(within(show(placed({ workspaces: [{ workspace: view({ sessions }), machine: studio }], terminals: [lead], lead }))).getByRole("heading", { name: "login-fix" })).toBeDefined();
  });
});

describe("flow card meta", () => {
  const meta = (card: HTMLElement) => card.querySelector("[data-meta]") as HTMLElement;

  it("shows the machine's full name in dim and the minutes used in muted", () => {
    const m = meta(show(runCard(liveRun({ minutes_used: 75 }), "building")));
    expect(within(m).getByText("foundry-studio").className).toContain("text-(--flow-dim)");
    expect(within(m).getByText("1h 15m").className).toContain("text-(--flow-muted)");
  });

  it("shows a Vims run's host workspace and what it waits on", () => {
    const m = meta(show(runCard(liveRun({ host: { kind: "vims", workspace: "vw-3", unreachable: false, waits_on: "a template" } }), "building")));
    expect(within(m).getByText("vw-3 waits on a template")).toBeDefined();
  });

  it("shows only a Vims run's host workspace when it waits on nothing", () => {
    const m = meta(show(runCard(liveRun({ host: { kind: "vims", workspace: "vw-3", unreachable: false } }), "building")));
    expect(within(m).getByText("vw-3")).toBeDefined();
  });

  it("shows a manual card's machine on the left and nothing on the right", () => {
    const m = meta(show(placed({ workspaces: [{ workspace: view(), machine: studio }] })));
    expect(within(m).getByText("foundry-studio")).toBeDefined();
    expect(m.children).toHaveLength(1);
  });

  it("starts with the gate attempt, not a separator, when the run's machine is unknown", () => {
    const m = meta(show(runCard(liveRun({ machine: "gone", step: "pr-open", gating: true, holds_gate: true, gate_retries_used: 0 }), "gate")));
    expect(within(m).getByText("attempt 1")).toBeDefined();
  });

  it("adds the attempt while gating", () => {
    expect(meta(show(runCard(liveRun({ step: "pr-open", gating: true, holds_gate: true, gate_retries_used: 0, gate_attempt: 2 }), "gate"))).textContent).toContain("attempt 2");
    cleanup();
    const m = meta(show(runCard(liveRun({ step: "pr-open", gating: true, holds_gate: true, gate_retries_used: 2, minutes_used: 9 }), "gate")));
    expect(within(m).getByText("foundry-studio · attempt 3")).toBeDefined();
  });

  it.each([
    ["the gate runs on another machine than the build", "rack", "rack-2 · attempt 1 · built on foundry-studio"],
    ["the gate runs where the build did", ME, "foundry-studio · attempt 1"],
    ["the gate's machine is unknown", "gone", "foundry-studio · attempt 1"],
  ])("names where the gate runs, first, when %s", (_when, gate_machine, said) => {
    const m = meta(show(runCard(liveRun({ gating: true, holds_gate: true, gate_machine }), "gate"), { machines: [studio, { ...studio, id: "rack", name: "rack-2" }] }));
    expect(within(m).getByText(said)).toBeDefined();
  });

  it("adds gate passed in Ready for merge", () => {
    expect(within(meta(show(runCard(liveRun({ step: "pr-open" }), "merge")))).getByText("foundry-studio · gate passed")).toBeDefined();
  });

  it("says it waits for a gate slot after its machine, and keeps its time", () => {
    const m = meta(show(runCard(liveRun({ step: "building", gating: true, minutes_used: 9, activity: "gate_slot" }), "gate", { waitsForGateSlot: true })));
    expect(within(m).getByText("foundry-studio · waiting for a gate slot")).toBeDefined();
    expect(within(m).getByText("9m")).toBeDefined();
    expect(within(m).queryByText("—")).toBeNull();
  });

  it("keeps what a Vims run waits on and its time while it waits for a gate slot", () => {
    const host = { kind: "vims" as const, workspace: "vw-3", unreachable: false, waits_on: "a template" };
    const m = meta(show(runCard(liveRun({ step: "building", gating: true, minutes_used: 9, activity: "gate_slot", host }), "gate", { waitsForGateSlot: true })));
    expect(within(m).getByText("vw-3 waits on a template · waiting for a gate slot")).toBeDefined();
    expect(within(m).getByText("9m")).toBeDefined();
  });

  it("shows the attempt and the time in the footer of a gating card that does not wait for a gate slot", () => {
    const m = meta(show(runCard(liveRun({ step: "building", gating: true, holds_gate: false, minutes_used: 9, activity: "checks" }), "gate")));
    expect(within(m).getByText("foundry-studio · attempt 1")).toBeDefined();
    expect(within(m).getByText("9m")).toBeDefined();
    expect(m.textContent).not.toContain("waiting for a gate slot");
  });

  it("says it waits for a feedback slot after its machine", () => {
    expect(within(meta(show(runCard(liveRun({ step: "pr-open" }), "merge", { feedbackWaiting: true })))).getByText("foundry-studio · waiting for a feedback slot")).toBeDefined();
  });

  it("keeps what a Vims run waits on while it waits for a feedback slot", () => {
    const host = { kind: "vims" as const, workspace: "vw-3", unreachable: false, waits_on: "a template" };
    const m = meta(show(runCard(liveRun({ step: "pr-open", host }), "merge", { feedbackWaiting: true })));
    expect(within(m).getByText("vw-3 waits on a template · waiting for a feedback slot")).toBeDefined();
  });

  it("marks a dead run in err before the time", () => {
    const m = meta(show(runCard(liveRun({ minutes_used: 5 }), "building", { dead: true })));
    expect(within(m).getByText("dead").className).toContain("text-(--flow-err)");
    expect(m.textContent).toMatch(/dead.*5m/);
  });

  it("shows a ready entry's priority", () => {
    expect(within(meta(show(readyCard({ issue: 7, title: "a", reason: "r", run: null, high_priority: true })))).getByText("high priority")).toBeDefined();
  });

  it("shows normal for a ready entry without high priority", () => {
    expect(within(meta(show(readyCard({ issue: 7, title: "a", reason: "r", run: null })))).getByText("normal")).toBeDefined();
  });

  describe("an Up next card's reason", () => {
    const reason = (card: HTMLElement) => card.querySelector("[data-ready-reason]");

    it("shows why the issue waits when the daemon says something other than a free slot", () => {
      const card = show(readyCard({ issue: 7, title: "a", reason: "labelled postponed, so it is not claimed", run: null }));
      expect(reason(card)?.textContent).toBe("labelled postponed, so it is not claimed");
      expect(within(card).getByText("labelled postponed, so it is not claimed").className).toContain("text-(--flow-muted)");
    });

    it("shows no reason when the issue waits only for a run slot", () => {
      expect(reason(show(readyCard({ issue: 7, title: "a", reason: "no run slot is free", run: null })))).toBeNull();
    });

    it("shows no reason when the daemon sent an empty one", () => {
      expect(reason(show(readyCard({ issue: 7, title: "a", reason: "", run: null })))).toBeNull();
    });

    it("shows the reason beside the blockers it names", () => {
      const card = show(readyCard({ issue: 7, title: "a", reason: "waits on #3", run: null, blocked_by: [{ number: 3 }] }, true));
      expect(reason(card)?.textContent).toBe("waits on #3");
      expect(within(meta(card)).getByText("after #3 lands")).toBeDefined();
    });
  });

  it("names one blocker", () => {
    expect(within(meta(show(readyCard({ issue: 7, title: "a", reason: "r", run: null, blocked_by: [{ number: 3 }] }, true)))).getByText("after #3 lands")).toBeDefined();
  });

  it("names several blockers, one in another repo", () => {
    const entry = { issue: 7, title: "a", reason: "r", run: null, blocked_by: [{ number: 3 }, { repo: "acme/tools", number: 9 }] };
    expect(within(meta(show(readyCard(entry, true)))).getByText("after #3, acme/tools#9 land")).toBeDefined();
  });

  it("leaves the meta out of a Need you card", async () => {
    expect(meta(await showNeed(runCard(liveRun({ minutes_used: 5 }), "need")))).toBeNull();
  });
});

describe("flow card PR read failed", () => {
  const meta = (card: HTMLElement) => card.querySelector("[data-meta]") as HTMLElement | null;

  const open = (card: Placed) => (card.column === "need" ? showNeed(card) : Promise.resolve(show(card)));

  it.each(["building", "need"] as Column[])("says the PR read failed in the meta line, in warn, in %s", async (column) => {
    const m = meta(await open(placed({ column, prReadFailed: true, workspaces: [{ workspace: view(), machine: studio }] })));
    expect(m).not.toBeNull();
    expect(within(m as HTMLElement).getByText("PR read failed").className).toContain("text-(--flow-warn)");
  });

  it("keeps the machine name beside it", () => {
    const m = meta(show(placed({ prReadFailed: true, workspaces: [{ workspace: view(), machine: studio }] }))) as HTMLElement;
    expect(within(m).getByText("foundry-studio")).toBeDefined();
  });

  it.each(["building", "need"] as Column[])("says nothing of a PR read on a card whose read did not fail, in %s", async (column) => {
    const card = await open(placed({ column, workspaces: [{ workspace: view(), machine: studio }] }));
    expect(within(card).queryByText("PR read failed")).toBeNull();
  });
});

describe("flow card progress", () => {
  const bar = (card: HTMLElement) => within(card).queryByRole("progressbar");

  it("sits below the meta line, at the bottom of the card", () => {
    const card = show(runCard(liveRun({ minutes_used: 15 }), "building"), { typical: 60 });
    const meta = card.querySelector("[data-meta]") as HTMLElement;
    expect(meta.compareDocumentPosition(bar(card) as HTMLElement) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("fills to the share of the typical time in accent", () => {
    const fill = bar(show(runCard(liveRun({ minutes_used: 15 }), "building"), { typical: 60 }))?.firstElementChild as HTMLElement;
    expect(fill.style.width).toBe("25%");
    expect(fill.className).toContain("bg-(--flow-accent)");
  });

  it("stays accent at exactly the typical time", () => {
    const fill = bar(show(runCard(liveRun({ minutes_used: 60 }), "building"), { typical: 60 }))?.firstElementChild as HTMLElement;
    expect(fill.style.width).toBe("100%");
    expect(fill.className).toContain("bg-(--flow-accent)");
  });

  it("caps at full in warn past the typical time", () => {
    const fill = bar(show(runCard(liveRun({ minutes_used: 90 }), "building"), { typical: 60 }))?.firstElementChild as HTMLElement;
    expect(fill.style.width).toBe("100%");
    expect(fill.className).toContain("bg-(--flow-warn)");
  });

  it("is always warn in Gate", () => {
    const fill = bar(show(runCard(liveRun({ step: "pr-open", gating: true, holds_gate: true, minutes_used: 6 }), "gate"), { typical: 60 }))?.firstElementChild as HTMLElement;
    expect(fill.style.width).toBe("10%");
    expect(fill.className).toContain("bg-(--flow-warn)");
  });

  it("has no bar in Ready for merge", () => {
    expect(bar(show(runCard(liveRun({ step: "pr-open", minutes_used: 15 }), "merge"), { typical: 60 }))).toBeNull();
  });

  it("has no bar when the project has no typical time", () => {
    expect(bar(show(runCard(liveRun({ minutes_used: 15 }), "building")))).toBeNull();
  });

  it("has no bar while the run waits for a gate slot", () => {
    const item = liveRun({ step: "building", gating: true, minutes_used: 9, activity: "gate_slot" });
    expect(bar(show(runCard(item, "gate", { waitsForGateSlot: true }), { typical: 60 }))).toBeNull();
  });
});

describe("flow card menu", () => {
  const actions = (ui: ReactNode) =>
    withFleet(
      <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}}>
        {ui}
      </TerminalActions>,
      { machines: [studio] },
    );
  const fleetWorkspace = view({ id: "w1", name: "login-fix" });
  const onFleet: MachineView = { ...studio, workspaces: [fleetWorkspace] };
  const entries = () => screen.getAllByRole("menuitem").map((m) => m.textContent);

  it("offers today's workspace entries on a manual card", () => {
    const card = show(placed({ workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["Changes in login-fix", "New session in login-fix", "New shell in login-fix", "Archive login-fix"]);
  });

  it("adds Stop for a live run, which asks before it stops", () => {
    const card = show(runCard(liveRun({ run: "o__r__42__1" }), "building", { workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["Changes in login-fix", "New session in login-fix", "New shell in login-fix", "Open #42 on GitHub", "Copy link to #42", "Archive login-fix", "Stop"]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Stop" }));
    const dialog = screen.getByRole("dialog", { name: "Stop this run" });
    expect(within(dialog).getByText("Stop run #42? It goes stuck on the holder's next pass.")).toBeDefined();
    expect(within(dialog).getAllByRole("button").map((b) => b.textContent)).toEqual(["Cancel", "Stop the run"]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog", { name: "Stop this run" })).toBeNull();
  });

  it("adds Stop for a gating run, which is still at its building step", () => {
    const card = show(runCard(liveRun({ run: "o__r__42__1", gating: true }), "gate", { workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toContain("Stop");
  });

  it("offers only its issue entries and Stop for a run with no fleet workspace", () => {
    const card = show(runCard(liveRun({ run: "o__r__42__1" }), "building"), { wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["Open #42 on GitHub", "Copy link to #42", "Stop"]);
  });

  it.each([["an alert card", placed({ key: "a1", kind: "alert", column: "need", issue: 7, issueUrl: "https://github.com/o/r/issues/7", prUrl: "https://github.com/o/r/pull/77" })]])(
    "opens no menu on %s, even with a fleet workspace, an issue link and a pull request link",
    async (_, base) => {
    const card = await showNeed({ ...base, workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }, { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(screen.queryByRole("menu")).toBeNull();
    },
  );

  it("offers no Stop on a held run", async () => {
    const card = await showNeed(held(heldUp({ run: "o__r__42__1" }), { workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).not.toContain("Stop");
  });

  it.each(["pr-open", "claimed"] as const)("offers no Stop for a live run at step %s, as the peek has none", (step) => {
    const card = show(runCard(liveRun({ run: "o__r__42__1", step }), step === "pr-open" ? "merge" : "building", { workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).not.toContain("Stop");
  });

  it("opens no menu on a manual card whose machine does not list its workspace", () => {
    const card = show(placed({ workspaces: [{ workspace: fleetWorkspace, machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("keeps the release of the right-click from picking an end entry", () => {
    const card = show(runCard(liveRun({ run: "o__r__42__1" }), "building", { workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(fireEvent.pointerUp(screen.getByRole("menuitem", { name: "Archive login-fix" }))).toBe(false);
    expect(fireEvent.pointerUp(screen.getByRole("menuitem", { name: "Stop" }))).toBe(false);
    expect(fireEvent.pointerUp(screen.getByRole("menuitem", { name: "Changes in login-fix" }))).toBe(true);
  });

  it("returns focus to the card when Escape closes the menu", async () => {
    const card = show(placed({ workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(document.activeElement).toBe(card);
  });
});

describe("flow card menu issue and pull request links", () => {
  const actions = (ui: ReactNode) =>
    withFleet(
      <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}}>
        {ui}
      </TerminalActions>,
      { machines: [studio] },
    );
  const issueUrl = "https://github.com/o/r/issues/42";
  const prUrl = "https://github.com/o/r/pull/77";
  const exited = view({ id: "w1", name: "login-fix", shells: [{ id: "t2", name: "shell", state: "exited", exitCode: 0 }] });
  const onFleet: MachineView = { ...studio, workspaces: [exited] };
  const entries = () => screen.getAllByRole("menuitem").map((m) => m.textContent);
  const layout = () => [...screen.getByRole("menu").children].map((child) => (child.getAttribute("role") === "separator" ? "---" : child.textContent));
  const full = () => runCard(liveRun({ run: "o__r__42__1", pr_url: prUrl }), "building", { prUrl, workspaces: [{ workspace: exited, machine: onFleet }] });
  const bare = (extra: Partial<Placed> = {}) => held(heldUp({ run: "o__r__42__1", kind: "needs_info" }), { workspaces: [], ...extra });
  const pick = async (name: string) => {
    await act(async () => {
      fireEvent.click(screen.getByRole("menuitem", { name }));
    });
  };
  const stubExec = (impl: (command: string) => boolean) => {
    const exec = vi.fn(impl);
    Object.defineProperty(document, "execCommand", { configurable: true, writable: true, value: exec });
    return exec;
  };

  afterEach(() => {
    Reflect.deleteProperty(document, "execCommand");
  });

  it("puts the issue and pull request entries in a group of their own between the workspace's go and new entries and its end entries", () => {
    const card = show(full(), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(layout()).toEqual([
      "Changes in login-fix",
      "---",
      "New session in login-fix",
      "New shell in login-fix",
      "---",
      "Open #42 on GitHub",
      "Copy link to #42",
      "Open PR #77 on GitHub",
      "Copy link to PR #77",
      "---",
      "Clear 1 ended in login-fix",
      "Archive login-fix",
      "Stop",
    ]);
  });

  it("gives the Card actions button the same entries", () => {
    const card = show(full(), { machines: [onFleet], wrap: actions });
    fireEvent.keyDown(within(card).getByRole("button", { name: "Card actions" }), { key: "Enter" });
    expect(entries()).toEqual([
      "Changes in login-fix",
      "New session in login-fix",
      "New shell in login-fix",
      "Open #42 on GitHub",
      "Copy link to #42",
      "Open PR #77 on GitHub",
      "Copy link to PR #77",
      "Clear 1 ended in login-fix",
      "Archive login-fix",
      "Stop",
    ]);
  });

  it("gives a held run with an issue link and no workspace a menu on right-click and a Card actions button, holding only its issue entries", async () => {
    const card = await showNeed(bare(), { wrap: actions });
    expect(within(card).getByRole("button", { name: "Card actions" })).toBeDefined();
    fireEvent.contextMenu(card);
    expect(layout()).toEqual(["Open #42 on GitHub", "Copy link to #42"]);
  });

  it("adds the pull request entries to a held run with no workspace that has a pull request", async () => {
    const card = await showNeed(bare({ prUrl }), { wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["Open #42 on GitHub", "Copy link to #42", "Open PR #77 on GitHub", "Copy link to PR #77"]);
  });

  it("gives a manual card whose branch names an issue that issue's entries, from the project's GitHub repo", () => {
    const fac = view({ id: "w1", name: "fac-1270", branch: "fac/1270-1" });
    const card = show(placed({ workspaces: [{ workspace: fac, machine: studio }] }), { wrap: actions });
    expect(within(card).getByRole("button", { name: "Card actions" })).toBeDefined();
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["Open #1270 on GitHub", "Copy link to #1270"]);
  });

  it("gives a manual card with a pull request and no fleet workspace its pull request entries", () => {
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["Open PR #77 on GitHub", "Copy link to PR #77"]);
  });

  it("offers no issue entries when the issue number has no URL, so a held run with nothing else has no menu", async () => {
    const card = await showNeed(bare({ issueUrl: undefined }), { wrap: actions });
    expect(within(card).queryByRole("button", { name: "Card actions" })).toBeNull();
    fireEvent.contextMenu(card);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("offers no issue entries on a manual card whose project is not on GitHub", () => {
    const fac = view({ id: "w1", name: "fac-1270", branch: "fac/1270-1" });
    const card = show(placed({ workspaces: [{ workspace: fac, machine: studio }] }), { projects: [{ id: "p0", name: "alpha", repo: "/srv/git/alpha" }], wrap: actions });
    expect(within(card).queryByRole("button", { name: "Card actions" })).toBeNull();
    fireEvent.contextMenu(card);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("opens no menu on a manual card with no fleet workspace, no issue and no pull request", () => {
    const card = show(placed({ workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    expect(within(card).queryByRole("button", { name: "Card actions" })).toBeNull();
    fireEvent.contextMenu(card);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it.each([
    ["Open #42 on GitHub", issueUrl],
    ["Open PR #77 on GitHub", prUrl],
  ])("%s opens its URL in a new tab with noopener and closes the menu", async (name, url) => {
    const open = vi.fn(() => null);
    vi.stubGlobal("open", open);
    const card = show(full(), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    await pick(name);
    expect(open).toHaveBeenCalledWith(url, "_blank", "noopener");
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  });

  it.each([
    ["Copy link to #42", issueUrl],
    ["Copy link to PR #77", prUrl],
  ])("%s writes its URL through the clipboard API, closes the menu and says nothing", async (name, url) => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    const exec = stubExec(() => true);
    const card = show(full(), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    await pick(name);
    expect(writeText).toHaveBeenCalledWith(url);
    expect(exec).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(screen.queryByText(/Copied|Could not copy/)).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(within(card).getByRole("button", { name: "Copy link to #42" })).toBeDefined();
    expect(within(card).getByRole("button", { name: "Copy link to PR #77" })).toBeDefined();
  });

  it.each([
    ["Copy link to #42", issueUrl, "missing"],
    ["Copy link to PR #77", prUrl, "missing"],
    ["Copy link to #42", issueUrl, "refused"],
    ["Copy link to PR #77", prUrl, "refused"],
  ])("%s copies %s through a selected off-screen textarea when the clipboard API is %s, then removes it", async (name, url, clipboard) => {
    const writeText = vi.fn(async () => Promise.reject(new Error("not allowed")));
    vi.stubGlobal("navigator", { ...navigator, clipboard: clipboard === "refused" ? { writeText } : undefined });
    const seen: { value: string; selected: string }[] = [];
    const exec = stubExec(() => {
      const area = document.querySelector("textarea");
      if (area) seen.push({ value: area.value, selected: area.value.slice(area.selectionStart, area.selectionEnd) });
      return true;
    });
    const card = show(full(), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    await pick(name);
    expect(exec).toHaveBeenCalledWith("copy");
    expect(seen).toEqual([{ value: url, selected: url }]);
    expect(document.querySelector("textarea")).toBeNull();
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(screen.queryByText(/Copied|Could not copy/)).toBeNull();
  });

  it("says nothing when the fallback copy fails too", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    stubExec(() => {
      throw new Error("no");
    });
    const card = show(full(), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    await pick("Copy link to #42");
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(document.querySelector("textarea")).toBeNull();
    expect(screen.queryByText(/Copied|Could not copy/)).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("copies through the helper CopyLink uses, not a second copy of its code", () => {
    const source = readFileSync(join(import.meta.dirname, "CardMenu.tsx"), "utf8");
    expect(source).not.toContain("execCommand");
    expect(source).not.toContain("clipboard");
    expect(source).toMatch(/import \{[^}]*\bcopyText\b[^}]*\} from "\.\/CopyLink"/);
  });
});

describe("flow card new work from its issue and pull request", () => {
  const issueUrl = "https://github.com/o/r/issues/42";
  const prUrl = "https://github.com/o/r/pull/77";
  const fleetWorkspace = view({ id: "w1", name: "login-fix" });
  const onFleet: MachineView = { ...studio, workspaces: [fleetWorkspace] };
  const entries = () => screen.getAllByRole("menuitem").map((m) => m.textContent);
  const layout = () => [...screen.getByRole("menu").children].map((child) => (child.getAttribute("role") === "separator" ? "---" : child.textContent));
  const hooks = { onNewTask: vi.fn(), onOpen: vi.fn() };
  const here = { "/api/machine": () => json(200, { id: ME }) };
  const onPr = (number: number | null) => ({
    ...here,
    "POST /api/workspaces/:id/pr": () =>
      json(200, { branch: "pr-77", pushed: true, unpushed: 0, pr: number === null ? null : { number, title: "t", url: `https://github.com/o/r/pull/${number}`, state: "open", draft: false, checks: "none", review: "none" }, unreachable: false }),
  });
  const actions = (ui: ReactNode) =>
    withFleet(
      <TerminalActions onOpen={hooks.onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={hooks.onNewTask}>
        {ui}
      </TerminalActions>,
      { machines: [studio] },
    );
  const pick = async (name: string) => {
    await act(async () => {
      fireEvent.click(screen.getByRole("menuitem", { name }));
    });
  };

  beforeEach(() => {
    hooks.onNewTask = vi.fn();
    hooks.onOpen = vi.fn();
  });

  it("offers a Claude session and a shell for the issue on a run with an issue and a pull request and no workspace on the fleet", () => {
    const card = show(runCard(liveRun({ run: "o__r__42__1", pr_url: prUrl }), "building", { prUrl }), { wrap: actions });
    fireEvent.contextMenu(card);
    expect(layout()).toEqual([
      "New Claude session for #42",
      "New shell for #42",
      "---",
      "Open #42 on GitHub",
      "Copy link to #42",
      "Open PR #77 on GitHub",
      "Copy link to PR #77",
      "---",
      "Stop",
    ]);
  });

  it("offers them for the issue on a run with an issue only", () => {
    const card = show(runCard(liveRun({ run: "o__r__42__1" }), "building"), { wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["New Claude session for #42", "New shell for #42", "Open #42 on GitHub", "Copy link to #42", "Stop"]);
  });

  it("offers them for the pull request on a manual workspace with a pull request and no issue", () => {
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["New Claude session for PR #77", "New shell for PR #77", "Open PR #77 on GitHub", "Copy link to PR #77"]);
  });

  it("gives a ready card a menu holding only these two, on right-click and long-press, and no Card actions button", async () => {
    const card = show(readyCard({ issue: 7, title: "Add search", reason: "ready", run: null }), { wrap: actions });
    expect(within(card).queryByRole("button", { name: "Card actions" })).toBeNull();
    fireEvent.contextMenu(card);
    expect(layout()).toEqual(["New Claude session for #7", "New shell for #7"]);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    fireEvent.pointerDown(card, { pointerType: "touch", clientX: 10, clientY: 10 });
    await waitFor(() => expect(entries()).toEqual(["New Claude session for #7", "New shell for #7"]), { timeout: 2000 });
  });

  it("offers neither on a card with no issue link and no pull request", () => {
    const card = show(placed({ workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(entries()).toEqual(["Changes in login-fix", "New session in login-fix", "New shell in login-fix", "Archive login-fix"]);
  });

  it("opens no menu on a ready card whose issue has no link", () => {
    const card = show(placed({ key: "p0#7", kind: "ready", column: "next", issue: 7 }), { wrap: actions });
    expect(within(card).queryByRole("button", { name: "Card actions" })).toBeNull();
    fireEvent.contextMenu(card);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("puts them in a group of their own between the workspace's new entries and the link entries", () => {
    const card = show(runCard(liveRun({ run: "o__r__42__1", pr_url: prUrl }), "building", { prUrl, workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] }), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(layout()).toEqual([
      "Changes in login-fix",
      "---",
      "New session in login-fix",
      "New shell in login-fix",
      "---",
      "New Claude session for #42",
      "New shell for #42",
      "---",
      "Open #42 on GitHub",
      "Copy link to #42",
      "Open PR #77 on GitHub",
      "Copy link to PR #77",
      "---",
      "Archive login-fix",
      "Stop",
    ]);
  });

  it("opens New task with the project, the issue and pull request lines, the pull request's name and the pull request, and starts nothing", async () => {
    const daemon = fakeDaemon(here);
    const card = show(runCard(liveRun({ run: "o__r__42__1", pr_url: prUrl }), "building", { project: "p2", prUrl }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New Claude session for #42");
    expect(hooks.onNewTask).toHaveBeenCalledWith({ project: "p2", task: `Issue #42: ${issueUrl}\nPR #77: ${prUrl}\n\n`, name: "pr-77", pr: 77 });
    expect(daemon.calls).toEqual([]);
  });

  it("opens New task with only the issue line and the issue's name for a card with no pull request", async () => {
    const card = show(readyCard({ issue: 7, title: "Add search", reason: "ready", run: null }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New Claude session for #7");
    expect(hooks.onNewTask).toHaveBeenCalledWith({ project: "p0", task: "Issue #7: https://github.com/o/r/issues/7\n\n", name: "issue-7" });
  });

  it("opens New task with only the pull request line for a card with no issue", async () => {
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New Claude session for PR #77");
    expect(hooks.onNewTask).toHaveBeenCalledWith({ project: "p0", task: `PR #77: ${prUrl}\n\n`, name: "pr-77", pr: 77 });
  });

  it("makes a workspace on this machine from the pull request, starts a shell in it and opens it", async () => {
    const daemon = fakeDaemon(here, json(201, { id: "w9" }), json(201, { id: "t9" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls).toEqual([
      { url: "/api/workspaces", method: "POST", body: { project: "p0", name: "pr-77", pr: 77 } },
      { url: "/api/workspaces/w9/shells", method: "POST", body: undefined },
    ]);
  });

  it("makes the workspace from the default branch for a card with no pull request, trying issue-<n>-2 up to issue-<n>-5 when the name is taken", async () => {
    const taken = () => json(409, { error: "a workspace is already on issue-7" });
    const daemon = fakeDaemon(here, taken(), taken(), json(201, { id: "w9" }), json(201, { id: "t9" }));
    const card = show(readyCard({ issue: 7, title: "Add search", reason: "ready", run: null }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New shell for #7");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls.map((c) => c.body)).toEqual([
      { project: "p0", base: "", name: "issue-7" },
      { project: "p0", base: "", name: "issue-7-2" },
      { project: "p0", base: "", name: "issue-7-3" },
      undefined,
    ]);
  });

  it("opens the shell and shows what the daemon said about the workspace it made", async () => {
    fakeDaemon(here, json(201, { id: "w9", error: "its setup did not start" }), json(201, { id: "t9" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect((await screen.findByRole("alert")).textContent).toContain("its setup did not start");
  });

  it("names the workspace it made when the shell in it does not start", async () => {
    fakeDaemon(here, json(201, { id: "w9" }), json(503, { error: "the machine is busy" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    expect((await screen.findByRole("alert")).textContent).toContain("The workspace pr-77 was made, but its shell did not start: the machine is busy.");
    expect(hooks.onOpen).not.toHaveBeenCalled();
  });

  it("makes one workspace when New shell for is picked again while its create is running", async () => {
    let answer: (reply: Response) => void = () => {};
    const slow = new Promise<Response>((done) => (answer = done));
    const daemon = fakeDaemon(here, slow, json(201, { id: "t9" }), json(201, { id: "w8" }), json(201, { id: "t8" }));
    const card = show(readyCard({ issue: 7, title: "Add search", reason: "ready", run: null }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New shell for #7");
    await waitFor(() => expect(daemon.calls).toHaveLength(1));
    fireEvent.contextMenu(card);
    await pick("New shell for #7");
    answer(json(201, { id: "w9" }));
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/shells"]);
    fireEvent.contextMenu(card);
    await pick("New shell for #7");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t8"));
  });

  it("shows a refused create where a failed New shell shows, and opens nothing", async () => {
    const daemon = fakeDaemon(here, json(422, { error: "pull request #77 is merged" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    expect((await screen.findByRole("alert")).textContent).toContain("Could not start a shell: pull request #77 is merged.");
    expect(daemon.calls).toHaveLength(1);
    expect(hooks.onOpen).not.toHaveBeenCalled();
  });

  it("makes the workspace again when New shell for is picked again after its create was refused", async () => {
    const daemon = fakeDaemon(here, json(422, { error: "pull request #77 is merged" }), json(201, { id: "w9" }), json(201, { id: "t9" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), { wrap: actions });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    await screen.findByRole("alert");
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces", "/api/workspaces/w9/shells"]);
  });

  it("starts the shell in the workspace it made when New shell for is picked again after that shell did not start, and makes no other", async () => {
    let setFleet: (machines: MachineView[]) => void = () => {};
    function Fleet({ children }: { children: ReactNode }) {
      const [machines, set] = useState([studio]);
      setFleet = set;
      return withFleet(
        <TerminalActions onOpen={hooks.onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={hooks.onNewTask}>
          {children}
        </TerminalActions>,
        { machines },
      );
    }
    const daemon = fakeDaemon(here, json(201, { id: "w9" }), json(503, { error: "the machine is busy" }), json(201, { id: "t9" }));
    const card = show(readyCard({ issue: 7, title: "Add search", reason: "ready", run: null }), { wrap: (ui: ReactNode) => <Fleet>{ui}</Fleet> });
    fireEvent.contextMenu(card);
    await pick("New shell for #7");
    expect((await screen.findByRole("alert")).textContent).toContain("The workspace issue-7 was made");
    act(() => setFleet([{ ...studio, workspaces: [view({ id: "w9", name: "issue-7", branch: "issue-7" })] }]));
    fireEvent.contextMenu(card);
    await pick("New shell for #7");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls.map((c) => (c.body as { name?: string } | undefined)?.name ?? c.url)).toEqual(["issue-7", "/api/workspaces/w9/shells", "/api/workspaces/w9/shells"]);
  });

  it("says a shell that does not start in this machine's workspace for the pull request could not start, and tries it again on the next pick", async () => {
    const made: MachineView = { ...studio, workspaces: [view({ id: "w9", name: "pr-77", branch: "pr-77" })] };
    const daemon = fakeDaemon(onPr(77), json(503, { error: "the machine is busy" }), json(201, { id: "t9" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), {
      wrap: (ui: ReactNode) =>
        withFleet(
          <TerminalActions onOpen={hooks.onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={hooks.onNewTask}>
            {ui}
          </TerminalActions>,
          { machines: [made] },
        ),
    });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    expect((await screen.findByRole("alert")).textContent).toMatch(/^Could not start a shell: the machine is busy\./);
    expect(daemon.calls.map((c) => c.url)).toEqual(["/api/workspaces/w9/shells"]);
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls.map((c) => c.url)).toEqual(["/api/workspaces/w9/shells", "/api/workspaces/w9/shells"]);
  });

  it("starts the shell in this machine's workspace for the issue when one is already there, and makes none", async () => {
    const made: MachineView = { ...studio, workspaces: [view({ id: "w9", name: "issue-7", branch: "issue-7" })] };
    const daemon = fakeDaemon(here, json(201, { id: "t9" }));
    const card = show(readyCard({ issue: 7, title: "Add search", reason: "ready", run: null }), {
      wrap: (ui: ReactNode) =>
        withFleet(
          <TerminalActions onOpen={hooks.onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={hooks.onNewTask}>
            {ui}
          </TerminalActions>,
          { machines: [made] },
        ),
    });
    fireEvent.contextMenu(card);
    await pick("New shell for #7");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls).toEqual([{ url: "/api/workspaces/w9/shells", method: "POST", body: undefined }]);
  });

  it("starts the shell in this machine's workspace for the pull request when one is already there, and makes none", async () => {
    const made: MachineView = { ...studio, workspaces: [view({ id: "w9", name: "pr-77", branch: "pr-77" })] };
    const daemon = fakeDaemon(onPr(77), json(201, { id: "t9" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), {
      wrap: (ui: ReactNode) =>
        withFleet(
          <TerminalActions onOpen={hooks.onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={hooks.onNewTask}>
            {ui}
          </TerminalActions>,
          { machines: [made] },
        ),
    });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls).toEqual([{ url: "/api/workspaces/w9/shells", method: "POST", body: undefined }]);
  });

  it.each([
    ["is on no pull request", null],
    ["is on another pull request", 12],
  ])("does not start the shell in this machine's pr-77 workspace when it %s, and says why the pull request's workspace was not made", async (_, number) => {
    const made: MachineView = { ...studio, workspaces: [view({ id: "w9", name: "pr-77", branch: "main" })] };
    const daemon = fakeDaemon(onPr(number), json(409, { error: "a workspace is already named pr-77" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), {
      wrap: (ui: ReactNode) =>
        withFleet(
          <TerminalActions onOpen={hooks.onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={hooks.onNewTask}>
            {ui}
          </TerminalActions>,
          { machines: [made] },
        ),
    });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    expect((await screen.findByRole("alert")).textContent).toContain("a workspace is already named pr-77");
    expect(daemon.calls).toEqual([{ url: "/api/workspaces", method: "POST", body: { project: "p0", name: "pr-77", pr: 77 } }]);
    expect(hooks.onOpen).not.toHaveBeenCalled();
  });

  it("makes the pull request's workspace when the one of that name on this machine belongs to another project or another machine has it", async () => {
    const elsewhere: MachineView = { ...studio, id: "m-other", name: "other", workspaces: [view({ id: "w5", name: "pr-77" })] };
    const mine: MachineView = { ...studio, workspaces: [view({ id: "w6", name: "pr-77", projectId: "p1" })] };
    const daemon = fakeDaemon(here, json(201, { id: "w9" }), json(201, { id: "t9" }));
    const card = show(placed({ prUrl, workspaces: [{ workspace: view(), machine: studio }] }), {
      wrap: (ui: ReactNode) =>
        withFleet(
          <TerminalActions onOpen={hooks.onOpen} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}} onNewTask={hooks.onNewTask}>
            {ui}
          </TerminalActions>,
          { machines: [mine, elsewhere] },
        ),
    });
    fireEvent.contextMenu(card);
    await pick("New shell for PR #77");
    await waitFor(() => expect(hooks.onOpen).toHaveBeenCalledWith("t9"));
    expect(daemon.calls.map((c) => c.url)).toEqual(["/api/workspaces", "/api/workspaces/w9/shells"]);
  });
});

describe("flow card shared menu, long-press and keyboard", () => {
  const actions = (ui: ReactNode) =>
    withFleet(
      <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}}>
        {ui}
      </TerminalActions>,
      { machines: [studio] },
    );
  const fleetWorkspace = view({ id: "w1", name: "login-fix" });
  const onFleet: MachineView = { ...studio, workspaces: [fleetWorkspace] };
  const entries = () => screen.getAllByRole("menuitem").map((m) => m.textContent);
  const live = () => runCard(liveRun({ run: "o__r__42__1" }), "building", { workspaces: [{ workspace: fleetWorkspace, machine: onFleet }] });
  const button = (card: HTMLElement) => within(card).getByRole("button", { name: "Card actions" });

  it("draws the menu with the workspace menu's classes", () => {
    const card = show(live(), { machines: [onFleet], wrap: actions });
    fireEvent.contextMenu(card);
    expect(screen.getByRole("menu").className).toBe(menu);
    const source = readFileSync(join(import.meta.dirname, "CardMenu.tsx"), "utf8");
    expect(source).not.toMatch(/const (menu|item)\s*=/);
    expect(source).not.toContain("data-highlighted:");
  });

  it("opens on a touch long-press", async () => {
    const card = show(live(), { machines: [onFleet], wrap: actions });
    fireEvent.pointerDown(card, { pointerType: "touch", clientX: 10, clientY: 10 });
    expect(screen.queryByRole("menu")).toBeNull();
    await waitFor(() => expect(entries()).toEqual(["Changes in login-fix", "New session in login-fix", "New shell in login-fix", "Open #42 on GitHub", "Copy link to #42", "Archive login-fix", "Stop"]), { timeout: 2000 });
  });

  describe("presses on the card's own content", () => {
    const title = (card: HTMLElement) => within(card).getByRole("heading");
    const all = ["Changes in login-fix", "New session in login-fix", "New shell in login-fix", "Open #42 on GitHub", "Copy link to #42", "Archive login-fix", "Stop"];

    it("opens on a touch long-press of the card's title", async () => {
      const card = show(live(), { machines: [onFleet], wrap: actions });
      fireEvent.pointerDown(title(card), { pointerType: "touch", clientX: 10, clientY: 10 });
      expect(screen.queryByRole("menu")).toBeNull();
      await waitFor(() => expect(entries()).toEqual(all), { timeout: 2000 });
    });

    it("opens on a right-click of the card's title", () => {
      const card = show(live(), { machines: [onFleet], wrap: actions });
      expect(fireEvent.contextMenu(title(card))).toBe(false);
      expect(entries()).toEqual(all);
    });

    it("opens the card's menu, not the browser's, on a right-click of the Card actions button", () => {
      const card = show(live(), { machines: [onFleet], wrap: actions });
      fireEvent.pointerDown(button(card), { pointerType: "mouse", button: 2, clientX: 10, clientY: 10 });
      expect(fireEvent.contextMenu(button(card))).toBe(false);
      expect(entries()).toEqual(all);
    });
  });

  describe("presses that are not the card's own", () => {
    const hold = () => new Promise((done) => setTimeout(done, 900));
    const fromButton = (card: HTMLElement) => screen.queryAllByRole("menu").map((m) => m.getAttribute("aria-labelledby") === button(card).id);

    it("opens only the button's menu when a touch holds the Card actions button", async () => {
      const card = show(live(), { machines: [onFleet], wrap: actions });
      fireEvent.pointerDown(button(card), { pointerType: "touch", button: 0, ctrlKey: false, clientX: 10, clientY: 10 });
      await hold();
      expect(fromButton(card)).toEqual([true]);
    });

    it("opens only the button's menu, and not the browser's, when a touch hold on the Card actions button ends in a contextmenu", () => {
      const card = show(live(), { machines: [onFleet], wrap: actions });
      fireEvent.pointerDown(button(card), { pointerType: "touch", button: 0, ctrlKey: false, clientX: 10, clientY: 10 });
      expect(fireEvent.contextMenu(button(card), { clientX: 10, clientY: 10 })).toBe(false);
      expect(fromButton(card)).toEqual([true]);
    });

    it("opens no second menu when a touch holds an item of the open Card actions menu", async () => {
      const card = show(live(), { machines: [onFleet], wrap: actions });
      fireEvent.keyDown(button(card), { key: "Enter" });
      fireEvent.pointerDown(screen.getByRole("menuitem", { name: "Stop" }), { pointerType: "touch", clientX: 10, clientY: 10 });
      await hold();
      expect(fromButton(card)).toEqual([true]);
    });

    it("opens no menu when a touch holds the Stop dialog", async () => {
      const card = show(live(), { machines: [onFleet], wrap: actions });
      fireEvent.keyDown(button(card), { key: "Enter" });
      fireEvent.click(screen.getByRole("menuitem", { name: "Stop" }));
      fireEvent.pointerDown(screen.getByRole("dialog", { name: "Stop this run" }), { pointerType: "touch", clientX: 10, clientY: 10 });
      await hold();
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("leaves a card with no menu as it was, with no touch callout class or menu state", () => {
      const card = show(placed({ key: "p0#7", kind: "ready", column: "next", issue: 7 }), { machines: [onFleet], wrap: actions });
      expect(card.className).not.toContain("touch-callout");
      expect(card.hasAttribute("data-state")).toBe(false);
    });
  });

  it("opens no menu when a touch press ends before the hold", async () => {
    const card = show(live(), { machines: [onFleet], wrap: actions });
    fireEvent.pointerDown(card, { pointerType: "touch", clientX: 10, clientY: 10 });
    fireEvent.pointerUp(card, { pointerType: "touch", clientX: 10, clientY: 10 });
    await new Promise((done) => setTimeout(done, 900));
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it.each([
    ["Enter", "Enter"],
    ["Space", " "],
  ])("opens the same entries from its Card actions button with %s, and Escape returns focus to the button", async (_, key) => {
    const card = show(live(), { machines: [onFleet], wrap: actions });
    const trigger = button(card);
    trigger.focus();
    fireEvent.keyDown(trigger, { key });
    expect(entries()).toEqual(["Changes in login-fix", "New session in login-fix", "New shell in login-fix", "Open #42 on GitHub", "Copy link to #42", "Archive login-fix", "Stop"]);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(document.activeElement).toBe(trigger);
  });

  it("asks before it stops a run picked from the Card actions button", () => {
    const card = show(live(), { machines: [onFleet], wrap: actions });
    fireEvent.keyDown(button(card), { key: "Enter" });
    fireEvent.click(screen.getByRole("menuitem", { name: "Stop" }));
    expect(screen.getByRole("dialog", { name: "Stop this run" })).toBeDefined();
  });

  it.each([
    ["a ready card", placed({ key: "p0#7", kind: "ready", column: "next", issue: 7 })],
    ["an alert card", placed({ key: "a1", kind: "alert", column: "need" })],
    ["a manual card whose machine does not list its workspace", placed({ workspaces: [{ workspace: fleetWorkspace, machine: studio }] })],
  ])("has no Card actions button and no long-press menu on %s", async (_, base) => {
    const workspaces = base.workspaces.length > 0 ? base.workspaces : [{ workspace: fleetWorkspace, machine: onFleet }];
    const card = await (base.column === "need" ? showNeed : show)({ ...base, workspaces }, { machines: [onFleet], wrap: actions });
    expect(within(card).queryByRole("button", { name: "Card actions" })).toBeNull();
    fireEvent.pointerDown(card, { pointerType: "touch", clientX: 10, clientY: 10 });
    await new Promise((done) => setTimeout(done, 900));
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("flow card activity row", () => {
  const copy: [RunActivity, string][] = [
    ["setting_up", "Setting up the build"],
    ["gate_running", "Running the test suite"],
    ["gate_slot", "Waiting for a gate machine"],
    ["gate_session", "Checking the acceptance criteria"],
    ["checks", "Waiting for GitHub checks"],
    ["reviewing", "Reviewing the pull request"],
    ["sending_back", "Sending findings back to the build"],
    ["finishing", "Marking the pull request ready"],
    ["backing_off", "Backing off after a gate error"],
    ["archiving", "Archiving workspace"],
    ["waiting_on_machine", "Waiting for machine"],
    ["waiting_for_turn", "Waiting for session turn"],
    ["council_voting", "The council is voting on a disputed finding"],
  ];

  const activityCard = (activity: RunActivity | undefined, column: Column = "gate", extra: Partial<LiveRun> = {}) =>
    runCard(liveRun({ step: "pr-open", ...(activity && { activity }), activity_since: NOW - 4 * MIN, pr_url: "https://github.com/o/r/pull/7", ...extra }), column, { terminals: [sessionRow("idle")] });

  it.each(copy)("shows %s as %s with its age, in muted text and a dim age", (activity, text) => {
    const card = show(activityCard(activity));
    const row = within(card).getByRole("status");
    expect(row.textContent).toContain(text);
    expect(within(row).getByText(text).className).toContain("text-(--flow-muted)");
    expect(within(row).getByText("4m").className).toContain("text-(--flow-dim)");
    expect(row.className).toContain("text-xs");
  });

  it.each(copy)("shows %s on a Building card too", (activity, text) => {
    const row = within(show(activityCard(activity, "building"))).getByRole("status");
    expect(row.textContent).toContain(text);
  });

  it.each([["unknown"], ["building"], [undefined]] as [RunActivity | undefined][])("shows no row for %s", (activity) => {
    expect(within(show(activityCard(activity))).queryByRole("status")).toBeNull();
    cleanup();
    expect(within(show(activityCard(activity, "building"))).queryByRole("status")).toBeNull();
  });

  describe("while the run waits for a machine", () => {
    const why = "the resume waits for a machine: w3: has not heard from the coordinator for over 5 minutes";
    const note = (card: HTMLElement) => card.querySelector("[data-wait-note]");

    it.each(["building", "gate"] as Column[])("says on a %s card which machine it waits for and why, under the row", (column) => {
      const card = show(activityCard("waiting_on_machine", column, { note: why }));
      expect(note(card)?.textContent).toBe(why);
      const row = within(card).getByRole("status");
      expect(row.compareDocumentPosition(note(card) as Element) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });

    it("shows no line without a note", () => {
      expect(note(show(activityCard("waiting_on_machine")))).toBeNull();
    });

    it("shows no note under any other activity", () => {
      expect(note(show(activityCard("reviewing", "gate", { note: why })))).toBeNull();
    });
  });

  it("leaves the age out when activity_since is absent", () => {
    const row = within(show(activityCard("reviewing", "gate", { activity_since: undefined }))).getByRole("status");
    expect(row.textContent).toBe("Reviewing the pull request");
    expect(row.getAttribute("aria-label")).toBe("Reviewing the pull request");
  });

  it("is named by its text and its age", () => {
    expect(within(show(activityCard("checks"))).getByRole("status", { name: "Waiting for GitHub checks, 4m" })).toBeDefined();
  });

  it("sits between the terminal rows and the meta row", () => {
    const card = show(activityCard("gate_running"));
    const row = within(card).getByRole("status");
    const list = card.querySelector("ul") as HTMLElement;
    const meta = card.querySelector("[data-meta]") as HTMLElement;
    expect(list.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(row.compareDocumentPosition(meta) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("shows a 12px turning loader and no GitHub mark for a non-checks activity", () => {
    const row = within(show(activityCard("gate_session"))).getByRole("status");
    const svgs = row.querySelectorAll("svg");
    expect(svgs).toHaveLength(1);
    const loader = svgs[0];
    for (const c of ["size-3", "flow-activity-spin"]) expect(loader.getAttribute("class")).toContain(c);
    expect(row.querySelector("a")).toBeNull();
  });

  it("puts the GitHub mark before the loader and links the checks row to the pull request's checks", () => {
    const row = within(show(activityCard("checks"))).getByRole("status");
    const [mark, loader] = [...row.querySelectorAll("svg")];
    expect(mark.getAttribute("data-icon")).toBe("github-mark");
    expect(mark.getAttribute("class")).toContain("size-3");
    expect(loader.getAttribute("class")).toContain("flow-activity-spin");
    const link = row.querySelector("a") as HTMLAnchorElement;
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/7/checks");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noreferrer");
    expect(link.className).toContain("hover:underline");
    expect(link.className).toContain("text-(--flow-muted)");
    expect(link.className.split(" ")).not.toContain("underline");
    expect(link.contains(mark)).toBe(true);
  });

  it("shows the checks row as plain text when the run has no pull request", () => {
    const row = within(show(activityCard("checks", "gate", { pr_url: undefined }))).getByRole("status");
    expect(row.querySelector("a")).toBeNull();
    expect(row.querySelectorAll("svg")).toHaveLength(2);
    expect(row.textContent).toContain("Waiting for GitHub checks");
  });

  it("shows no row on a Ready for merge card whose run has an activity", () => {
    expect(within(show(activityCard("finishing", "merge"))).queryByRole("status")).toBeNull();
  });

  it.each([
    ["an Up next card", readyCard({ issue: 9, title: "t", reason: "ready", run: null })],
    ["a live run in Need you", activityCard("checks", "need")],
    ["a held run in Need you", held(heldUp({ kind: "stuck" }))],
    ["a manual card in Gate", placed({ column: "gate", terminals: [sessionRow("idle")] })],
    ["an alert card", placed({ key: "a1", kind: "alert", column: "need" })],
  ] as [string, Placed][])("shows no row on %s", async (_name, card) => {
    const box = card.column === "need" ? await showNeed(card) : show(card);
    expect(within(box).queryByRole("status")).toBeNull();
  });

  it("turns the loader once a second and stops it under reduced motion, in flow.css", () => {
    const css = readFileSync(join(import.meta.dirname, "flow.css"), "utf8").replace(/\s+/g, " ");
    expect(css).toMatch(/@keyframes flow-activity-turn \{ to \{ transform: rotate\(360deg\); \} \}/);
    expect(css).toMatch(/\.flow-activity-spin \{[^}]*animation: flow-activity-turn 1s linear infinite;/);
    expect(css).toMatch(/\.flow-activity-spin path \{ fill: var\(--flow-accent-text\); \}/);
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\) \{ \.flow-activity-spin \{ animation: none; \} \}/);
    expect(css.match(/animation:/g)).toHaveLength(2);
    expect(css.match(/@keyframes/g)).toHaveLength(1);
  });
});

describe("flow card merge", () => {
  const PR = "https://github.com/o/r/pull/7";
  const ready = (extra: Partial<LiveRun> = {}) =>
    runCard(liveRun({ run: "o__r__42__1", title: "Fix login", step: "pr-open", pr_url: PR, ...extra }), "merge", { prUrl: PR });
  const mergeButton = (card: HTMLElement) => within(card).getByRole("button", { name: "Merge" });

  it("shows Merge in ok and a secondary Open PR on a run card at pr-open in Ready for merge", () => {
    const card = show(ready());
    const merge = mergeButton(card);
    for (const look of ["bg-(--flow-ok)", "text-(--flow-on-accent)", "h-[26px]", "max-md:h-10", "max-md:flex-1"]) expect(merge.className).toContain(look);
    expect(merge.querySelector("svg")).not.toBeNull();
    const open = within(card).getByRole("link", { name: "Open PR" });
    expect(open.getAttribute("href")).toBe(PR);
    expect(open.getAttribute("target")).toBe("_blank");
    for (const look of ["h-[26px]", "max-md:h-10"]) expect(open.className).toContain(look);
    expect(open.className).toBe(look(false));
  });

  it.each([
    ["a manual card in Ready for merge", placed({ column: "merge", workspaces: [{ workspace: view({ branch: "fac/1270-1" }), machine: studio }], prUrl: PR })],
    ["a run card that is not at pr-open", runCard(liveRun({ run: "o__r__42__1", step: "building", pr_url: PR }), "merge", { prUrl: PR })],
    ["a run card at pr-open in Gate", runCard(liveRun({ run: "o__r__42__1", step: "pr-open", pr_url: PR }), "gate", { prUrl: PR })],
  ] as [string, Placed][])("shows neither Merge nor Open PR on %s", (_name, placed) => {
    const card = show(placed);
    expect(within(card).queryByRole("button", { name: "Merge" })).toBeNull();
    expect(within(card).queryByRole("link", { name: "Open PR" })).toBeNull();
  });

  it("asks before it merges, and sends nothing until the dialog's Merge is pressed", async () => {
    const daemon = fakeDaemon({}, json(200, { merged: true }));
    fireEvent.click(mergeButton(show(ready())));
    const dialog = screen.getByRole("dialog", { name: "Merge PR #7?" });
    expect(within(dialog).getByText("Fix login")).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Cancel" }).className).toBe(button);
    expect(within(dialog).getByRole("button", { name: "Merge" }).className).toBe(primaryButton);
    expect(daemon.calls).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(daemon.calls).toEqual([]);
  });

  it("posts the merge once the dialog's Merge is pressed, then reads Merged and cannot be pressed again", async () => {
    const daemon = fakeDaemon({}, json(200, { merged: true }));
    const card = show(ready());
    fireEvent.click(mergeButton(card));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    const merged = await within(card).findByRole("button", { name: "Merged" });
    expect((merged as HTMLButtonElement).disabled).toBe(true);
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", "/api/factory/runs/o__r__42__1/merge"]]);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  describe("while the merge is sent", () => {
    it("reads Merging… and is disabled while the post is unanswered, with no Merge on the card, then reads Merged once it answers 200", async () => {
      let answer: (reply: Response) => void = () => {};
      fakeDaemon({}, new Promise<Response>((resolve) => (answer = resolve)));
      const card = show(ready());
      fireEvent.click(mergeButton(card));
      fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
      const sending = await within(card).findByRole("button", { name: "Merging…" });
      expect((sending as HTMLButtonElement).disabled).toBe(true);
      expect(within(card).queryByRole("button", { name: "Merge" })).toBeNull();
      answer(json(200, { merged: true }));
      const merged = await within(card).findByRole("button", { name: "Merged" });
      expect((merged as HTMLButtonElement).disabled).toBe(true);
      expect(within(card).queryByRole("button", { name: "Merging…" })).toBeNull();
    });
  });

  it("shows a refused merge on the card in err, and Merge can be pressed again", async () => {
    const daemon = fakeDaemon({}, json(409, { error: "the gate has not passed on this pull request's head" }));
    const card = show(ready());
    fireEvent.click(mergeButton(card));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    const alert = await within(card).findByRole("alert");
    expect(alert.textContent).toContain("the gate has not passed on this pull request's head");
    expect(alert.className).toContain("text-(--flow-err)");
    expect((mergeButton(card) as HTMLButtonElement).disabled).toBe(false);
    expect(daemon.calls).toHaveLength(1);
  });
});

describe("why the factory has not merged", () => {
  const PR = "https://github.com/o/r/pull/7";
  const HELD = "Not merged by the factory: a seat rated the risk medium.";
  const WAITING = "The factory will merge this once the gate run clears.";
  const ready = (extra: Partial<LiveRun> = {}) =>
    runCard(liveRun({ run: "o__r__42__1", title: "Fix login", step: "pr-open", pr_url: PR, ...extra }), "merge", { prUrl: PR });
  const line = (card: HTMLElement) => card.querySelector("[data-merge-note]");

  it.each([
    ["a held note", { merge_note: HELD }, HELD, "Merge"],
    ["a waiting note", { merge_note: WAITING }, WAITING, "Merge"],
    ["a held note on a conflicting pull request", { merge_note: HELD, conflict: true }, HELD, "Resolve conflicts"],
  ] as [string, Partial<LiveRun>, string, string][])("shows %s as one line above the buttons", (_name, extra, words, action) => {
    const card = show(ready(extra));
    const note = line(card) as HTMLElement;
    expect(note.textContent).toBe(words);
    expect(within(card).getAllByText(words)).toHaveLength(1);
    const pressed = within(card).getByRole("button", { name: action });
    expect(note.compareDocumentPosition(pressed) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it.each([
    ["a held note", HELD],
    ["a waiting note", WAITING],
  ])("shows %s above what GitHub waits for, which stands in place of Merge", (_name, words) => {
    const card = show(ready({ merge_note: words, merge_blocked: "Checks still running" }));
    const note = line(card) as HTMLElement;
    expect(note.textContent).toBe(words);
    expect(within(card).queryByRole("button", { name: "Merge" })).toBeNull();
    const blocked = within(card).getByText("Checks still running");
    expect(note.compareDocumentPosition(blocked) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("shows no line when the run has no note, and keeps Merge", () => {
    const card = show(ready());
    expect(line(card)).toBeNull();
    expect(within(card).getByRole("button", { name: "Merge" })).toBeDefined();
  });

  it("shows no line on a run that is not ready to merge", () => {
    const card = show(runCard(liveRun({ step: "building", pr_url: PR, merge_note: HELD }), "building", { prUrl: PR }));
    expect(line(card)).toBeNull();
  });
});

describe("a Ready for merge card whose pull request conflicts", () => {
  const PR = "https://github.com/o/r/pull/7";
  const ready = (extra: Partial<LiveRun> = {}) =>
    runCard(liveRun({ run: "o__r__42__1", title: "Fix login", step: "pr-open", pr_url: PR, ...extra }), "merge", { prUrl: PR });
  const meta = (card: HTMLElement) => card.querySelector("[data-meta]") as HTMLElement;
  const left = (card: HTMLElement) => meta(card).firstElementChild as HTMLElement;
  const resolveButton = (card: HTMLElement) => within(card).getByRole("button", { name: "Resolve conflicts" });

  it("shows · conflicts in err after · gate passed on its meta's left side", () => {
    const card = show(ready({ conflict: true }));
    expect(left(card).textContent).toBe("foundry-studio · gate passed · conflicts");
    expect(within(left(card)).getByText("· conflicts").className).toContain("text-(--flow-err)");
  });

  it.each([
    ["conflict false", { conflict: false }],
    ["no conflict", {}],
  ] as [string, Partial<LiveRun>][])("keeps its meta as it was with %s", (_name, extra) => {
    const card = show(ready(extra));
    expect(left(card).textContent).toBe("foundry-studio · gate passed");
    expect(within(card).queryByText(/conflicts/)).toBeNull();
  });

  it("shows no conflicts on a card outside Ready for merge whose run has conflict", () => {
    const card = show(runCard(liveRun({ step: "pr-open", gating: true, holds_gate: true, gate_retries_used: 0, conflict: true }), "gate"));
    expect(left(card).textContent).toBe("foundry-studio · attempt 1");
    expect(within(card).queryByText(/conflicts/)).toBeNull();
  });

  it("shows Resolve conflicts in accent with the pull request arrow icon in place of Merge, and keeps Open PR", () => {
    const card = show(ready({ conflict: true }));
    const resolve = resolveButton(card);
    for (const look of ["bg-(--flow-accent)", "text-(--flow-on-accent)", "h-[26px]", "max-md:h-10", "max-md:flex-1"]) expect(resolve.className).toContain(look);
    expect(resolve.querySelector("svg[data-icon='git-pull-request-arrow']")).not.toBeNull();
    expect(within(card).queryByRole("button", { name: "Merge" })).toBeNull();
    expect(within(card).getByRole("link", { name: "Open PR" }).getAttribute("href")).toBe(PR);
  });

  it.each([
    ["conflict false", { conflict: false }],
    ["no conflict", {}],
  ] as [string, Partial<LiveRun>][])("shows Merge and no Resolve conflicts with %s", (_name, extra) => {
    const card = show(ready(extra));
    expect(within(card).getByRole("button", { name: "Merge" })).toBeDefined();
    expect(within(card).queryByRole("button", { name: "Resolve conflicts" })).toBeNull();
  });

  it("posts the resolve-conflicts route at once with no dialog, then reads Session asked and cannot be pressed again", async () => {
    const daemon = fakeDaemon({}, json(200, { asked: true }));
    const card = show(ready({ conflict: true }));
    fireEvent.click(resolveButton(card));
    expect(screen.queryByRole("dialog")).toBeNull();
    const asked = await within(card).findByRole("button", { name: "Session asked" });
    expect((asked as HTMLButtonElement).disabled).toBe(true);
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", "/api/factory/runs/o__r__42__1/resolve-conflicts"]]);
    fireEvent.click(asked);
    expect(daemon.calls).toHaveLength(1);
  });

  it("reads Resolving… and is disabled while the post is unanswered, then Session asked once it answers 200", async () => {
    let answer: (reply: Response) => void = () => {};
    fakeDaemon({}, new Promise<Response>((resolve) => (answer = resolve)));
    const card = show(ready({ conflict: true }));
    fireEvent.click(resolveButton(card));
    const sending = await within(card).findByRole("button", { name: "Resolving…" });
    expect((sending as HTMLButtonElement).disabled).toBe(true);
    expect(within(card).queryByRole("button", { name: "Resolve conflicts" })).toBeNull();
    answer(json(200, { asked: true }));
    const asked = await within(card).findByRole("button", { name: "Session asked" });
    expect((asked as HTMLButtonElement).disabled).toBe(true);
    expect(within(card).queryByRole("button", { name: "Resolving…" })).toBeNull();
  });

  it("shows a refusal in the card's alert line in err, and Resolve conflicts can be pressed again", async () => {
    const daemon = fakeDaemon({}, json(409, { error: "this run is not waiting for merge" }), json(200, { asked: true }));
    const card = show(ready({ conflict: true }));
    fireEvent.click(resolveButton(card));
    const alert = await within(card).findByRole("alert");
    expect(alert.textContent).toContain("this run is not waiting for merge");
    expect(alert.className).toContain("text-(--flow-err)");
    const again = resolveButton(card) as HTMLButtonElement;
    expect(again.disabled).toBe(false);
    fireEvent.click(again);
    await within(card).findByRole("button", { name: "Session asked" });
    expect(within(card).queryByRole("alert")).toBeNull();
    expect(daemon.calls.map((c) => c.url)).toEqual(["/api/factory/runs/o__r__42__1/resolve-conflicts", "/api/factory/runs/o__r__42__1/resolve-conflicts"]);
  });
});

describe("merge_blocked", () => {
  const PR = "https://github.com/o/r/pull/7";
  const WAITS = "Checks still running";
  const ready = (extra: Partial<LiveRun> = {}) =>
    runCard(liveRun({ run: "o__r__42__1", title: "Fix login", step: "pr-open", pr_url: PR, ...extra }), "merge", { prUrl: PR });
  const mergeIn = (scope: HTMLElement) => within(scope).queryByRole("button", { name: "Merge" });
  const dialog = () => screen.queryByRole("dialog");

  function board(first: Placed) {
    const shared = client();
    const ui = (card: Placed) => (
      <QueryClientProvider client={shared}>
        <FlowCard card={card} now={NOW} projects={projects} machines={[studio]} typical={undefined} />
      </QueryClientProvider>
    );
    const { rerender } = render(ui(first));
    return { card: () => screen.getByRole("article"), arrives: (next: Placed) => rerender(ui(next)) };
  }

  it("shows the sentence as muted text in place of Merge, and keeps Open PR", () => {
    const card = show(ready({ merge_blocked: WAITS }));
    expect(mergeIn(card)).toBeNull();
    expect(within(card).getByText(WAITS).className).toContain("text-(--flow-muted)");
    expect(within(card).getByRole("link", { name: "Open PR" }).getAttribute("href")).toBe(PR);
  });

  it("shows Merge on a run without the field, as an older build sends it", () => {
    const card = show(ready());
    expect((mergeIn(card) as HTMLButtonElement).disabled).toBe(false);
  });

  it("still shows Resolve conflicts on a run with conflict, whatever merge_blocked says", () => {
    const card = show(ready({ conflict: true, merge_blocked: WAITS }));
    expect(within(card).getByRole("button", { name: "Resolve conflicts" })).toBeDefined();
    expect(within(card).queryByText(WAITS)).toBeNull();
    expect(mergeIn(card)).toBeNull();
  });

  it("shows Merge again once the reason is gone", () => {
    const { card, arrives } = board(ready({ merge_blocked: WAITS }));
    arrives(ready());
    expect(mergeIn(card())).not.toBeNull();
    expect(within(card()).queryByText(WAITS)).toBeNull();
  });

  it("closes an open merge dialog and posts nothing, and does not open it again once the reason is gone", async () => {
    const daemon = fakeDaemon({}, json(200, { merged: true }));
    const { card, arrives } = board(ready());
    fireEvent.click(mergeIn(card()) as HTMLElement);
    expect(dialog()).not.toBeNull();
    arrives(ready({ merge_blocked: WAITS }));
    await waitFor(() => expect(dialog()).toBeNull());
    expect(within(card()).getByText(WAITS)).toBeDefined();
    arrives(ready());
    expect(mergeIn(card())).not.toBeNull();
    expect(dialog()).toBeNull();
    expect(daemon.calls).toEqual([]);
  });

  it("still reads Merging… and then Merged on a merge already sent", async () => {
    let answer: (reply: Response) => void = () => {};
    fakeDaemon({}, new Promise<Response>((resolve) => (answer = resolve)));
    const { card, arrives } = board(ready());
    fireEvent.click(mergeIn(card()) as HTMLElement);
    fireEvent.click(mergeIn(dialog() as HTMLElement) as HTMLElement);
    await within(card()).findByRole("button", { name: "Merging…" });
    arrives(ready({ merge_blocked: WAITS }));
    expect(within(card()).getByRole("button", { name: "Merging…" })).toBeDefined();
    expect(within(card()).queryByText(WAITS)).toBeNull();
    answer(json(200, { merged: true }));
    await within(card()).findByRole("button", { name: "Merged" });
    expect(within(card()).queryByText(WAITS)).toBeNull();
  });

  it("keeps a refused merge's message, which can wrap anywhere, beside the reason that arrives after it", async () => {
    const refused = "Head sha was modified: 0123456789abcdef0123456789abcdef01234567";
    fakeDaemon({}, json(409, { error: refused }));
    const { card, arrives } = board(ready());
    fireEvent.click(mergeIn(card()) as HTMLElement);
    fireEvent.click(mergeIn(dialog() as HTMLElement) as HTMLElement);
    const alert = await within(card()).findByRole("alert");
    expect(alert.textContent).toBe(refused);
    expect(alert.className).toContain("wrap-anywhere");
    arrives(ready({ merge_blocked: WAITS }));
    expect(within(card()).getByRole("alert").textContent).toBe(refused);
    expect(within(card()).getByText(WAITS)).toBeDefined();
    expect(mergeIn(card())).toBeNull();
  });
});

describe("flow filter chip", () => {
  beforeEach(() => clearFlowFilter());

  it("makes the project chip a button named for the project that sets and clears the project half", () => {
    const onPick = vi.fn();
    render(
      <QueryClientProvider client={client()}>
        <FlowCard card={placed({ project: "p1" })} now={NOW} projects={projects} machines={[studio]} typical={undefined} onPick={onPick} />
      </QueryClientProvider>,
    );
    const chip = screen.getByRole("button", { name: "Filter by beta" });
    expect(chip.textContent).toBe("BE");
    expect(chip.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(chip);
    expect(chip.getAttribute("aria-pressed")).toBe("true");
    expect(JSON.parse(localStorage.getItem("foundry.flow.filter") ?? "null")).toEqual({ project: "p1" });
    fireEvent.click(chip);
    expect(chip.getAttribute("aria-pressed")).toBe("false");
    expect(localStorage.getItem("foundry.flow.filter")).toBeNull();
    expect(onPick).not.toHaveBeenCalled();
  });

  it("switches the project half to the chip's project and keeps the machine half", () => {
    setFlowFilter({ project: "p0", machine: ME });
    show(placed({ project: "p1" }));
    fireEvent.click(screen.getByRole("button", { name: "Filter by beta" }));
    expect(JSON.parse(localStorage.getItem("foundry.flow.filter") ?? "null")).toEqual({ project: "p1", machine: ME });
  });

  it("looks the same pressed and unpressed, with a pointer and the board's own focus outline", () => {
    show(placed({ project: "p0" }));
    const chip = screen.getByRole("button", { name: "Filter by alpha" });
    const before = chip.className;
    for (const c of ["cursor-pointer", "text-(--flow-chip-1)", "bg-(--flow-chip-1-fill)", "px-[5px]", "py-0.5", "text-[10px]"]) expect(before).toContain(c);
    expect(before).not.toMatch(/(^| )(ring|outline|border|underline)( |$)/);
    expect(before).not.toMatch(/focus|ring-|outline-/);
    fireEvent.click(chip);
    expect(chip.className).toBe(before);
  });

  it("leaves the chip a plain span in the peek", () => {
    render(<Head card={placed({ project: "p0" })} projects={projects} machines={[]} peek />);
    expect(screen.queryByRole("button", { name: "Filter by alpha" })).toBeNull();
    expect(screen.getByText("AL").tagName).toBe("SPAN");
  });
});

describe("flow card arbiter ruling", () => {
  const ruling = (extra: Partial<RunRuling> = {}): RunRuling => ({ k: 1, ids: ["f1", "f2"], machine: "forge", workspace: "fac/42-1-a1", ...extra });
  const finding = (id: string, word: string) => ({ id, ruling: word, reason: `reason ${id}` });
  const arbiterCard = (rule: RunRuling | undefined, activity: RunActivity | undefined = "ruling") =>
    runCard(liveRun({ step: "pr-open", ...(activity && { activity }), activity_since: NOW - 4 * MIN, pr_url: "https://github.com/o/r/pull/7", ...(rule && { ruling: rule }) }), "gate", { terminals: [sessionRow("idle")] });

  it("reads Director ruling on disputed findings for the ruling activity", () => {
    const row = within(show(arbiterCard(ruling()))).getByRole("status");
    expect(row.textContent).toContain("Director ruling on disputed findings");
  });

  it("counts each kind in order and leaves out a kind whose count is 0", () => {
    const rule = ruling({ findings: [finding("a", "wrong"), finding("b", "unsure"), finding("c", "wrong")] });
    const card = show(arbiterCard(rule));
    expect(within(card).getByText("Director: 2 wrong · 1 unsure")).toBeDefined();
  });

  it("counts all three kinds", () => {
    const rule = ruling({ findings: [finding("a", "wrong"), finding("b", "wrong"), finding("c", "stands"), finding("d", "unsure")] });
    expect(within(show(arbiterCard(rule, undefined))).getByText("Director: 2 wrong · 1 stands · 1 unsure")).toBeDefined();
  });

  it.each([["a ruling with no findings", ruling()], ["no ruling", undefined]])("shows no count line for %s", (_, rule) => {
    const card = show(arbiterCard(rule, undefined));
    expect(within(card).queryByText(/^Director:/)).toBeNull();
  });

  it("shows no activity text for a ruling activity a page reads from before, as for unknown", () => {
    expect(within(show(arbiterCard(undefined, "unknown"))).queryByRole("status")).toBeNull();
  });
});

describe("flow card waiting for the Director's token", () => {
  const forge: MachineView = { ...studio, id: "m-forge", name: "forge", acting: true };
  const waiting = () => runCard(liveRun({ activity: "waiting_for_director_token", activity_since: NOW - 4 * MIN }), "building", { terminals: [sessionRow("idle")] });

  it("names the acting coordinator in its activity line", () => {
    const row = within(show(waiting(), { machines: [studio, forge] })).getByRole("status");
    expect(row.textContent).toContain("Waiting: the Director's token is not set on forge");
  });

  it("says the acting coordinator when no machine is acting", () => {
    const row = within(show(waiting(), { machines: [studio, { ...forge, acting: false }] })).getByRole("status");
    expect(row.textContent).toContain("Waiting: the Director's token is not set on the acting coordinator");
    expect(row.textContent).not.toContain("forge");
  });
});

describe("the names of what a card on the board unlocks", () => {
  const waits = (issue: number, after: (number | { number: number; repo: string })[] = [42], extra: Partial<FactoryWaiting> = {}): Placed =>
    readyCard({ issue, title: `issue ${issue}`, reason: "ready", run: null, blocked_by: after.map((ref) => (typeof ref === "number" ? { number: ref } : ref)), ...extra }, true);
  const onBoard =
    (next: Placed[]) =>
    (ui: ReactNode): ReactNode => {
      const columns = Object.fromEntries(COLUMNS.map((id) => [id, id === "next" ? next : []])) as unknown as FlowBoard["columns"];
      return <FlowBoardContext.Provider value={{ columns, offBoard: [] }}>{ui}</FlowBoardContext.Provider>;
    };
  const building = () => runCard(liveRun(), "building");
  const names = (card: HTMLElement) => within(card).queryByRole("list", { name: /^Unlocked by/ });
  const lines = (card: HTMLElement) => within(names(card)!).getAllByRole("listitem").map((line) => line.textContent);

  beforeEach(() => {
    localStorage.clear();
    forgetExperiments();
    setExperiment("unlocks", true);
  });

  afterEach(() => forgetExperiments());

  it.each([
    ["Need you", () => held(heldUp({ kind: "stuck" }))],
    ["Building", building],
    ["Gate", () => runCard(liveRun({ step: "gate" }), "gate")],
    ["Ready for merge", () => runCard(liveRun({ step: "pr-open" }), "merge")],
  ])("lists them in %s directly under the title, with the pill in the head", async (_, card) => {
    const shown = await showNeed(card(), { wrap: onBoard([waits(2, [42, 9]), waits(3), waits(4, [9])]) });
    expect(within(shown).getByRole("list", { name: "Unlocked by #42" })).toBe(names(shown));
    expect(lines(shown)).toEqual(["#3issue 3", "#2issue 2still after #9"]);
    expect(within(names(shown)!).getByRole("link", { name: "#3" }).getAttribute("href")).toBe("https://github.com/o/r/issues/3");
    const title = within(shown).getByRole("heading", { level: 3 });
    expect(title.nextElementSibling?.contains(names(shown))).toBe(true);
    const pill = within(shown).getByText("unlocks 2");
    expect(title.previousElementSibling?.contains(pill)).toBe(true);
  });

  it("shows five, then the rest on a press that leaves the focus on the sixth", () => {
    const card = show(building(), { wrap: onBoard([1, 2, 3, 4, 5, 6, 7].map((issue) => waits(issue))) });
    expect(within(card).getByText("unlocks 7")).toBeDefined();
    expect(lines(card)).toHaveLength(5);
    fireEvent.click(within(card).getByRole("button", { name: "2 more" }));
    expect(lines(card)).toHaveLength(7);
    expect(document.activeElement?.textContent).toBe("#6");
    expect(within(card).queryByRole("button", { name: /more$/ })).toBeNull();
  });

  it("leaves out a postponed issue and another project's, and shows nothing when none is left", () => {
    const other: Placed = { ...waits(8, [{ number: 42, repo: "o/r" }]), key: "p1#8", project: "p1" };
    const card = show(building(), { wrap: onBoard([waits(7, [42], { postponed: true }), other]) });
    expect(names(card)).toBeNull();
    expect(within(card).queryByText(/^unlocks/)).toBeNull();
  });

  it("neither picks the card nor opens it on a press in the list, and still does on the rest", () => {
    const onPick = vi.fn();
    const ui = <FlowCard card={building()} now={NOW} projects={projects} machines={[studio]} typical={undefined} onPick={onPick} />;
    render(<QueryClientProvider client={client()}>{onBoard([1, 2, 3, 4, 5, 6].map((issue) => waits(issue)))(ui)}</QueryClientProvider>);
    const card = screen.getByRole("article");
    fireEvent.click(names(card)!);
    fireEvent.click(within(card).getByText("issue 1"));
    fireEvent.click(within(card).getByRole("link", { name: "#1" }));
    fireEvent.click(within(card).getByRole("button", { name: "1 more" }));
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.click(within(card).getByRole("heading", { level: 3 }));
    expect(onPick).toHaveBeenCalledTimes(1);
  });

  it("keeps what merging unlocks on a Ready for merge card, which counts only what can then start", () => {
    const prUrl = "https://github.com/o/r/pull/77";
    const card = () => show(runCard(liveRun({ step: "pr-open", pr_url: prUrl }), "merge", { prUrl }), { wrap: onBoard([waits(2, [42, 9]), waits(3)]) });
    const on = card();
    expect(within(on).getByText("Merging unlocks 1 issue")).toBeDefined();
    expect(lines(on)).toHaveLength(2);
    cleanup();
    setExperiment("unlocks", false);
    const off = card();
    expect(within(off).getByText("Merging unlocks 1 issue")).toBeDefined();
    expect(names(off)).toBeNull();
    expect(within(off).queryByText(/^unlocks/)).toBeNull();
  });
});
