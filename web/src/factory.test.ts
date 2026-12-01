import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryStatus, ProjectFactory } from "./api";
import { checkSettings, githubRepo, issueUrl, keepAnswer, parseRun, runParts, settingsLine, stillKept, tally, useFactoryOverview } from "./factory";
import { json, mockFetch } from "./test-utils";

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

describe("githubRepo", () => {
  it("reads an https GitHub repo, ignoring a user or hidden password", () => {
    expect(githubRepo("https://github.com/acme/foundry.git")).toEqual({ owner: "acme", repo: "foundry" });
    expect(githubRepo("https://***@github.com/acme/foundry")).toEqual({ owner: "acme", repo: "foundry" });
  });
  it("knows nothing of an SSH URL or another host", () => {
    expect(githubRepo("git@github.com:acme/foundry.git")).toBeUndefined();
    expect(githubRepo("/tmp/demo.git")).toBeUndefined();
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
  };
  const run = { run: "a__b__1__1", title: "t", step: "s", machine: "m", gate_retries_used: 0, minutes_used: 0, workspaces: [], sessions: [] };

  it("counts each station across the statuses, and a missing status as nothing", () => {
    const one = { ...empty, ready: [{ issue: 1, title: "a", reason: "r" }], runs: [run], finished: [{ run: "a__b__2__1", title: "x", outcome: "pr-open" as const, pr_end: null, pr_url: null }] };
    const two = { ...empty, ready: [{ issue: 3, title: "b", reason: "r" }], held_up: [{ run: "a__b__4__1", kind: "stuck" as const, reason: "r" }] };
    expect(tally([one, undefined, two])).toEqual({ ready: 2, building: 1, held: 1, finished: 1 });
  });

  it("counts nothing for no statuses", () => {
    expect(tally([])).toEqual({ ready: 0, building: 0, held: 0, finished: 0 });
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
    // A new object with the same setting, its fields in another order, is the same setting.
    expect(stillKept(kept, { paused: false, logins: [], login: "", on: false, priority: "normal" })).toBe(true);
  });

  it("drops an answer once the settings hold it, even one they held when it was sent", () => {
    expect(stillKept(keepAnswer(undefined, a1, a1), { logins: ["bot"], login: "bot", paused: false, on: true, priority: "normal" })).toBe(false);
  });

  it("drops an answer once the settings move to a setting not seen, so it cannot come back if they go back", () => {
    expect(stillKept(keepAnswer(undefined, a1, s0), x)).toBe(false);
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

  it("starts afresh when no answer was kept when the save was sent", () => {
    expect(stillKept(keepAnswer(undefined, a2, a1), s0)).toBe(false);
  });

  it("keeps a priority-only answer over the setting it was sent from, and drops it once the settings hold it", () => {
    const normal: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
    const high: ProjectFactory = { ...normal, priority: "high" };
    const kept = keepAnswer(undefined, high, normal);
    expect(stillKept(kept, normal)).toBe(true);
    expect(stillKept(kept, high)).toBe(false);
    // A setting that names no priority is Normal.
    expect(stillKept(kept, { on: true, logins: ["bot"], login: "bot", paused: false } as ProjectFactory)).toBe(true);
  });
});

describe("checkSettings", () => {
  const ok = { paused: false, model: "opus", effort: "high", max_runs: 1, max_gates: 3, poll_seconds: 30, feedback_seconds: 300 };

  it("names the refused setting apart from what it has to be, so a form can say it with the field's own label", () => {
    expect(checkSettings({ ...ok, poll_seconds: 5 })).toEqual({ key: "poll_seconds", rest: "must be a whole number from 10 to 60" });
    expect(checkSettings({ ...ok, max_gates: 1.5 })).toEqual({ key: "max_gates", rest: "must be a whole number from 0 to 4294967295" });
    expect(checkSettings({ ...ok, effort: "two words" })).toEqual({ key: "effort", rest: 'is one word that does not start with "-"' });
    expect(checkSettings(ok)).toBeNull();
  });
});

describe("settingsLine", () => {
  it("says the fleet's settings in one line, each number with its unit", () => {
    expect(settingsLine({ paused: false, model: "opus", effort: "high", max_runs: 1, max_gates: 3, poll_seconds: 30, feedback_seconds: 300 })).toBe(
      "opus · high effort · 1 run at once · 3 gates at once · looks every 30s · feedback every 300s",
    );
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
