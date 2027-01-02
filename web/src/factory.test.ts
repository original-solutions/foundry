import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus, ProjectFactory } from "./api";
import { atBuildingStep, branchIssue, buildingNow, byIssue, gateMadeAgain, gateWorkspace, inRepo, inReview, issueNumber, issueShown, issueUrl, keepAnswer, namesRun, parseRun, PR_OPEN, projectLine, readyBlocked, runParts, runWorkspace, settingsLine, shadowWorkspace, stepStage, upNext, stillKept, tally, useFactoryOverview } from "./factory";
import { browserZone, slotText } from "./scheduleApi";
import { json, mockFetch } from "./test-utils";
import { factoryStatus, heldUp, liveRun, waitingIssue } from "./test-fixtures";

afterEach(() => vi.unstubAllGlobals());

describe("runParts", () => {
  const parts = { owner: "acme", repo: "foundry", issue: 12, attempt: 2 };

  it("reads the parts the daemon sent with a run, not its id", () => {
    expect(runParts({ run: "not-an-id", parts })).toEqual(parts);
  });

  it("takes the id apart for an older daemon that sends no parts", () => {
    expect(runParts({ run: "acme__foundry__12__2" })).toEqual(parts);
  });

  it("has none for an item with no run", () => {
    expect(runParts({ run: null })).toBeUndefined();
    expect(runParts({})).toBeUndefined();
  });
});

describe("issueNumber", () => {
  it.each([
    ["https://github.com/example/tally-sheets/issues/2410", 2410],
    ["https://github.com/o/r/issues/7", 7],
  ])("reads the number from %s", (url, n) => {
    expect(issueNumber(url)).toBe(n);
  });

  it.each([null, undefined, "", "https://gitlab.com/o/r/-/issues/3", "https://github.com/o/r/pull/7", "https://github.com/o/issues/7", "https://github.com/o/r/issues/7/comments", "https://github.com/o/r/issues/x", "http://github.com/o/r/issues/7", "https://example.com/github.com/o/r/issues/7", "https://example.com/?to=https://github.com/o/r/issues/7"])("gives undefined for %s", (url) => {
    expect(issueNumber(url)).toBeUndefined();
  });
});

describe("parseRun", () => {
  it.each([
    ["tom_tc__softfac__8__1", { owner: "tom_tc", repo: "softfac", issue: 8, attempt: 1 }],
    ["tom_tc__a__b__8__1", { owner: "tom_tc", repo: "a__b", issue: 8, attempt: 1 }],
    ["a_b_c___x___8__1", { owner: "a_b_c", repo: "_x_", issue: 8, attempt: 1 }],
    ["rawphp__my_app__12__3", { owner: "rawphp", repo: "my_app", issue: 12, attempt: 3 }],
    ["rawphp__a__b__8__1", { owner: "rawphp", repo: "a__b", issue: 8, attempt: 1 }],
    ["x__y__0__0", { owner: "x", repo: "y", issue: 0, attempt: 0 }],
  ])("takes %s apart", (id, parts) => {
    expect(parseRun(id)).toEqual(parts);
  });

  it.each(["", "nope", "a__b", "a__b__8", "a__b__x__1", "a__b__8__y", "a__b__08__1", "a__b__8__-1", "__b__8__1", "a____8__1"])("refuses %j", (id) => {
    expect(parseRun(id)).toBeUndefined();
  });

  it("links an issue of its repo", () => {
    expect(issueUrl({ owner: "acme", repo: "foundry", issue: 12 })).toBe("https://github.com/acme/foundry/issues/12");
  });
});

describe("the issue a branch names", () => {
  it.each([
    ["t3/1262", 1262],
    ["t3/1262-login", 1262],
    ["t3/1262abc", 1262],
    ["fac/1262-1", 1262],
  ])("reads the issue from %s", (branch, issue) => {
    expect(branchIssue(branch)).toBe(issue);
  });

  it.each(["", "main", "fac/1262", "x/fac/12-1", "t3/x", "login-fix"])("reads no issue from %j", (branch) => {
    expect(branchIssue(branch)).toBeUndefined();
  });
});

describe("a factory run's workspace name", () => {
  it.each(["fac/1262-1", "fac/12-3-g1", "fac/8-1-f1", "fac/8-1-v2", "fac/8-2-r1"])("knows %s for a run's", (name) => {
    expect(namesRun(name)).toBe(true);
  });

  it.each(["", "main", "fac/1262", "fac/x-1", "x/fac/12-1", "t3/1262", "feat/pr-12"])("knows %j for no run's", (name) => {
    expect(namesRun(name)).toBe(false);
  });
});

describe("a key with a prefix", () => {
  it("is read from a run id", () => {
    expect(parseRun("acme__widgets__ISS-123__2")).toEqual({ owner: "acme", repo: "widgets", issue: "ISS-123", attempt: 2 });
    expect(parseRun("acme__widgets-12__7__1")).toEqual({ owner: "acme", repo: "widgets-12", issue: 7, attempt: 1 });
    expect(parseRun("acme__WID-12__ISS-7__1")).toEqual({ owner: "acme", repo: "WID-12", issue: "ISS-7", attempt: 1 });
  });

  it.each(["iss-1", "ISS-01", "ISS1", "-1", "1SS-1", "ISS-", "ABCDEFGHIJK-1", "ISS-1-1"])("refuses %j in a run id", (key) => {
    expect(parseRun(`acme__widgets__${key}__1`)).toBeUndefined();
  });

  it("is in its run's branch and is read back from it", () => {
    expect(runWorkspace({ issue: "ISS-123", attempt: 1 })).toBe("fac/ISS-123-1");
    expect(branchIssue("fac/ISS-123-1")).toBe("ISS-123");
    expect(branchIssue("fac/iss-123-1")).toBeUndefined();
    expect(branchIssue("fac/ISS-123")).toBeUndefined();
  });

  it("is in each workspace of its run", () => {
    expect(namesRun("fac/ISS-123-1")).toBe(true);
    expect(namesRun("fac/ISS-123-1-g2")).toBe(true);
    expect(namesRun("fac/release-manager")).toBe(false);
    expect(gateWorkspace("fac/ISS-123-1-g2")).toEqual({ run: "fac/ISS-123-1", gate: 2 });
    expect(shadowWorkspace("fac/ISS-123-1-s2")).toEqual({ run: "fac/ISS-123-1", issue: "ISS-123", shadow: 2 });
  });

  it("shows as it is written, and a GitHub issue shows with a hash", () => {
    expect(issueShown(123)).toBe("#123");
    expect(issueShown("ISS-123")).toBe("ISS-123");
  });

  it("shows in its repo", () => {
    expect([inRepo("acme/app", 5), inRepo("acme/app", "ISS-5"), inRepo(undefined, 5), inRepo(undefined, "ISS-5")]).toEqual(["acme/app#5", "acme/app ISS-5", "#5", "ISS-5"]);
  });

  it("has no GitHub link", () => {
    expect(issueUrl({ owner: "acme", repo: "widgets", issue: "ISS-123" })).toBeUndefined();
  });

  it("sorts after GitHub's numbers, by prefix and then by number", () => {
    expect(["ISS-10", 10, "ABC-1", "ISS-2", 2, "ISS-1", 1].sort(byIssue)).toEqual([1, 2, 10, "ABC-1", "ISS-1", "ISS-2", "ISS-10"]);
  });

  it("is another issue than the same number under none or another prefix", () => {
    const status = { ...Object.values(factoryStatus("p1", {}))[0], ready: [waitingIssue({ issue: 1 }), waitingIssue({ issue: "ISS-1" }), waitingIssue({ issue: "ABC-1" })], runs: [liveRun({ run: "acme__foundry__ISS-1__1" })] };
    expect(upNext(status).map((e) => e.issue)).toEqual([1, "ABC-1"]);
  });
});

describe("factory workspace names", () => {
  it("names a run's build workspace by its issue and attempt", () => {
    expect(runWorkspace({ issue: 12, attempt: 3 })).toBe("fac/12-3");
  });

  it.each([
    ["fac/12-3-g1", { run: "fac/12-3", gate: 1 }],
    ["fac/0-0-g10", { run: "fac/0-0", gate: 10 }],
  ])("takes the gate workspace %s apart", (name, parts) => {
    expect(gateWorkspace(name)).toEqual(parts);
  });

  it("takes a shadow council's workspace apart", () => {
    expect(shadowWorkspace("fac/12-3-s10")).toEqual({ run: "fac/12-3", issue: 12, shadow: 10 });
  });

  it.each(["", "fac/12-3", "fac/12-3-g1", "fac/12-3-a1", "fac/12-3-s", "fac/12-3-sx", "x/fac/12-3-s1", "fac/12-3-s1/x"])("refuses %j as a shadow workspace", (name) => {
    expect(shadowWorkspace(name)).toBeUndefined();
  });

  it.each(["", "fac/12-3", "fac/12-g1", "fac/12-3-g", "fac/12-3-gx", "x/fac/12-3-g1", "fac/12-3-g1/x", "fac/12-3-g1 "])("refuses %j as a gate workspace", (name) => {
    expect(gateWorkspace(name)).toBeUndefined();
  });
});

describe("a run's stage, read from its lifecycle step", () => {
  it.each([
    ["claimed", false, "triage"],
    ["triage", false, "triage"],
    ["building", false, "building"],
    ["building", true, "gate"],
    ["pr-open", false, "review"],
    ["needs-info", false, undefined],
    ["stuck", false, undefined],
    ["constructor", false, undefined],
    [undefined, false, undefined],
  ] as const)("reads step %s with gating %s as %s", (step, gating, stage) => {
    expect(stepStage({ step, gating })).toBe(stage);
  });

  it.each(["building", "pr-open", "claimed"])("reads a run's gate workspace at step %s as at its gate", (step) => {
    expect(stepStage({ step, gate: true })).toBe("gate");
  });

  it("says a run's gate workspace is not building now", () => {
    expect(buildingNow({ step: "building", gate: true })).toBe(false);
  });

  it("says a run is at its building step whether or not it is gating", () => {
    expect(atBuildingStep({ step: "building" })).toBe(true);
    const gating = { step: "building", gating: true };
    expect(atBuildingStep(gating)).toBe(true);
    expect(atBuildingStep({ step: "triage" })).toBe(false);
    expect(atBuildingStep({})).toBe(false);
  });

  it("says a run is building now only at its building step and not gating", () => {
    expect(buildingNow({ step: "building" })).toBe(true);
    expect(buildingNow({ step: "building", gating: true })).toBe(false);
    expect(buildingNow({ step: "pr-open" })).toBe(false);
    expect(buildingNow(undefined)).toBe(false);
  });

  it("says a run is in review at its pr-open step", () => {
    expect(PR_OPEN).toBe("pr-open");
    expect(inReview({ step: PR_OPEN })).toBe(true);
    expect(inReview({ step: "building" })).toBe(false);
  });
});

describe("Up next", () => {
  const status = (extra: Partial<FactoryStatus>): FactoryStatus => ({ ...Object.values(factoryStatus("p1", {}))[0], ...extra });

  it("leaves out a ready issue that already has a live or a held run", () => {
    const ready = [waitingIssue({ issue: 1 }), waitingIssue({ issue: 2 }), waitingIssue({ issue: 3 })];
    const runs = [liveRun({ run: "acme__foundry__1__1" })];
    const held_up = [heldUp({ run: "acme__foundry__3__2" })];
    expect(upNext(status({ ready, runs, held_up })).map((e) => e.issue)).toEqual([2]);
  });

  it("keeps every ready issue when nothing runs", () => {
    expect(upNext(status({ ready: [waitingIssue({ issue: 4 })] })).map((e) => e.issue)).toEqual([4]);
  });

  it("calls an entry blocked once a read of its blockers found some", () => {
    expect(readyBlocked(waitingIssue({ blockers_read: true, blocked_by: [{ number: 9 }] }))).toBe(true);
    expect(readyBlocked(waitingIssue({ blockers_read: true, blocked_by: [] }))).toBe(false);
    expect(readyBlocked(waitingIssue({}))).toBe(false);
    expect(readyBlocked(waitingIssue({ blockers_read: false, blocked_by: [{ number: 9 }] }))).toBe(false);
  });
});

describe("tally", () => {
  const empty: FactoryStatus = {
    project: "p",
    pass: 1,
    holds: true,
    generation: 1,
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
  };
  const run = liveRun({ run: "a__b__1__1", title: "t", step: "s", machine: "m", gate_retries_used: 0, minutes_used: 0, workspaces: [], sessions: [] });

  it("counts each station across the statuses, and a missing status as nothing", () => {
    const one = { ...empty, ready: [waitingIssue({ issue: 1, title: "a", reason: "r" })], runs: [run], finished: [{ run: "a__b__2__1", title: "x", outcome: "pr-open" as const, pr_end: null, pr_url: null }] };
    const two = { ...empty, ready: [waitingIssue({ issue: 3, title: "b", reason: "r" })], held_up: [heldUp({ run: "a__b__4__1", kind: "stuck" as const, reason: "r" })] };
    expect(tally([one, undefined, two])).toEqual({ ready: 2, building: 1, review: 0, held: 1, finished: 1 });
  });

  it("counts a run whose pull request is open as in review, not building", () => {
    const open = { ...run, run: "a__b__5__1", step: "pr-open" };
    expect(tally([{ ...empty, runs: [run, open] }])).toEqual({ ready: 0, building: 1, review: 1, held: 0, finished: 0 });
  });

  it("counts nothing for no statuses", () => {
    expect(tally([])).toEqual({ ready: 0, building: 0, review: 0, held: 0, finished: 0 });
  });
});

describe("keepAnswer and stillKept", () => {
  const s0: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };
  const a1: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
  const a2: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" };
  const x: ProjectFactory = { on: false, logins: ["x"], login: "x", paused: false, priority: "normal" };

  it("keeps an answer while the settings hold what they held when it was sent", () => {
    const kept = keepAnswer(undefined, a1, s0);
    expect(kept.value).toEqual(a1);
    expect(stillKept(kept, s0)).toBe(true);
    expect(stillKept(kept, { paused: false, logins: [], login: "", on: false, priority: "normal" })).toBe(true);
  });

  it("drops an answer once the settings hold it, even one they held when it was sent", () => {
    expect(stillKept(keepAnswer(undefined, a1, a1), { logins: ["bot"], login: "bot", paused: false, on: true, priority: "normal" })).toBe(false);
  });

  it("drops an answer once the settings move to a setting not seen, so it cannot come back if they go back", () => {
    expect(stillKept(keepAnswer(undefined, a1, s0), x)).toBe(false);
  });

  it("tells apart two settings that differ only in their allowed machines, whatever order they are listed in", () => {
    const kept = keepAnswer(undefined, { ...a1, machines: ["m1", "m2"] }, a1);
    expect(stillKept(kept, { ...a1, machines: [] })).toBe(true);
    expect(stillKept(kept, { ...a1, machines: ["m2", "m1"] })).toBe(false);
    expect(stillKept(kept, { ...a1, machines: ["m3"] })).toBe(false);
  });

  it("tells apart two settings that differ only in their council review", () => {
    const kept = keepAnswer(undefined, { ...a1, council_gate: "off" }, a1);
    expect(stillKept(kept, a1)).toBe(true);
    expect(stillKept(kept, { ...a1, council_gate: "off" })).toBe(false);
  });

  it("tells apart two settings that differ only in their model, their effort or what they follow", () => {
    for (const own of [{ model: "sonnet" }, { effort: "low" }, { follows: { login: true, on: false, priority: false } }]) {
      const kept = keepAnswer(undefined, { ...a1, ...own }, a1);
      expect(stillKept(kept, a1)).toBe(true);
      expect(stillKept(kept, { ...a1, ...own })).toBe(false);
    }
  });

  it("keeps the newest answer of a chain while the settings catch up to an answer before it", () => {
    const first = keepAnswer(undefined, a1, s0);
    const second = keepAnswer(first, a2, s0);
    expect(second.value).toEqual(a2);
    expect(stillKept(second, s0)).toBe(true);
    expect(stillKept(second, a1)).toBe(true);
    expect(stillKept(second, a2)).toBe(false);
    expect(stillKept(second, x)).toBe(false);
  });

  it("keeps the newest answer of a chain of three while the settings catch up to the first", () => {
    const a3: ProjectFactory = { on: true, logins: ["x"], login: "x", paused: true, priority: "normal" };
    const third = keepAnswer(keepAnswer(keepAnswer(undefined, a1, s0), a2, s0), a3, s0);
    expect(stillKept(third, a1)).toBe(true);
    expect(stillKept(third, a2)).toBe(true);
    expect(stillKept(third, a3)).toBe(false);
  });

  it("drops an answer once the settings hold it, whatever arbiter login they still carry", () => {
    expect(stillKept(keepAnswer(undefined, a1, s0), { ...a1, arbiter: "foundry-arbiter" })).toBe(false);
  });

  it("starts afresh when no answer was kept when the save was sent", () => {
    expect(stillKept(keepAnswer(undefined, a2, a1), s0)).toBe(false);
  });

  it.each([{ merge_queue: "auto" as const }, { release_manager: false }])("keeps an answer that changed only %o until the settings hold it, reading an absent field as its default", (changed) => {
    const kept = keepAnswer(undefined, { ...a1, ...changed }, a1);
    expect(stillKept(kept, a1)).toBe(true);
    expect(stillKept(kept, { ...a1, merge_queue: "off", release_manager: true })).toBe(true);
    expect(stillKept(kept, { ...a1, ...changed })).toBe(false);
  });

  it("keeps a priority-only answer over the setting it was sent from, and drops it once the settings hold it", () => {
    const normal: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
    const high: ProjectFactory = { ...normal, priority: "high" };
    const kept = keepAnswer(undefined, high, normal);
    expect(stillKept(kept, normal)).toBe(true);
    expect(stillKept(kept, high)).toBe(false);
    expect(stillKept(kept, { on: true, logins: ["bot"], login: "bot", paused: false } as ProjectFactory)).toBe(true);
  });
});

describe("settingsLine", () => {
  const settings = { paused: false, model: "opus", effort: "high", max_runs: 1, max_gates: 3, poll_seconds: 30, feedback_seconds: 300 };

  it("says the model, the effort, the runs and the gates", () => {
    expect(settingsLine(settings)).toBe("opus · high · 1 run · 3 gates");
  });

  it("starts with the Codex model and effort while the settings hold them for builds", () => {
    expect(settingsLine({ ...settings, codex: { model: "gpt-5.6-sol", effort: "medium" } })).toBe("gpt-5.6-sol · medium · 1 run · 3 gates");
  });
});

describe("projectLine: a spent GitHub limit in local time", () => {
  const instant = "2026-12-17T03:00:00.000Z";
  const spent = `GitHub's REST limit for softfac-bot is spent until ${instant}`;
  const local = `Idle: GitHub's REST limit for softfac-bot is spent until ${slotText(Date.parse(instant), browserZone())}`;
  const on: ProjectFactory = { on: true, logins: ["softfac-bot"], login: "softfac-bot", paused: false, priority: "normal" };
  const status = (over: Partial<FactoryStatus>) => ({ ...factoryStatus("p1", {}).p1!, idle: spent, ...over });
  const entry = (s: FactoryStatus) => ({ id: "p1", name: "p1", factory: on, writer: "m1", status: s });

  it("shows the instant in a holding status's Idle line in the browser's time zone", () => {
    const holding = status({ holds: true });
    expect(projectLine(entry(holding), holding, (m) => m)).toContain(local);
  });

  it("shows the instant in a status that does not hold in the browser's time zone", () => {
    const idle = status({ holds: false });
    expect(projectLine(entry(idle), idle, (m) => m)).toEqual([local]);
  });
});

describe("useFactoryOverview", () => {
  const overview = { settings: { paused: false, model: "opus", effort: "high", max_runs: 1, max_gates: 1, poll_seconds: 30, feedback_seconds: 300 }, projects: [] };
  const reads = (calls: { url: string; method: string }[]) => calls.filter((c) => c.url === "/api/factory" && c.method === "GET").length;

  function start(statuses: Record<string, FactoryStatus> | undefined, seq: number) {
    const calls = mockFetch(json(200, overview), json(200, overview), json(200, overview), json(200, overview));
    const client = new QueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client }, children);
    const view = renderHook((props: { statuses: Record<string, FactoryStatus> | undefined; seq: number }) => useFactoryOverview(props.statuses, props.seq), { wrapper, initialProps: { statuses, seq } });
    return { calls, view };
  }

  it("reads the overview once on mount, and gives the query", async () => {
    const { calls, view } = start(undefined, 1);
    await waitFor(() => expect(view.result.current.data).toEqual(overview));
    expect(reads(calls)).toBe(1);
  });

  it("reads it again when the settings' seq changes, and when the statuses change, not otherwise", async () => {
    const same = {};
    const { calls, view } = start(same, 1);
    await waitFor(() => expect(view.result.current.data).toBeDefined());
    view.rerender({ statuses: same, seq: 1 });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(reads(calls)).toBe(1);

    view.rerender({ statuses: same, seq: 2 });
    await waitFor(() => expect(reads(calls)).toBe(2));
    view.rerender({ statuses: {}, seq: 2 });
    await waitFor(() => expect(reads(calls)).toBe(3));
  });
});

describe("a gate's workspace made again for a Resume", () => {
  it.each([
    ["gate #3001 · 1-1", true],
    ["gate ENG-7 · 2-3", true],
    ["fac/3001-1-g1", false],
    ["gate #3001", false],
    ["my gate #3001 · 1-1", false],
    ["gate #3001 · 1-1 notes", false],
  ])("%s: %s", (name, made) => {
    expect(gateMadeAgain(name)).toBe(made);
  });
});
