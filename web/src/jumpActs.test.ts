import { describe, expect, it, vi } from "vitest";
import type { AnyRecord, FoundIssue } from "./api";
import { fleet, withFactory, type MachineView } from "./fleet";
import { destinations, type Destination } from "./jump";
import { actsName, foundActs, rowActs } from "./jumpActs";
import type { Context } from "./TerminalMenu";
import { factoryStatus, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

const at = (): Context =>
  ({
    machines: [],
    stale: false,
    onOpen: vi.fn(),
    onBeside: vi.fn(),
    onSteps: vi.fn(),
    onChanges: vi.fn(),
    onFind: vi.fn(),
    onNewSession: vi.fn(),
    onNewTask: vi.fn(),
    rename: vi.fn(),
    stopRenaming: vi.fn(),
    end: vi.fn(),
    clear: vi.fn(),
    shell: vi.fn(),
    archive: vi.fn(),
    shellFrom: vi.fn(),
    resume: vi.fn(),
    resuming: new Map(),
  }) as Context;

const item = (extra: Partial<FoundIssue>): FoundIssue => ({ project: "p1", number: 1760, title: "Cart badge shows 0", url: "https://github.com/o/r/issues/1760", kind: "issue", state: "open", ...extra });

describe("foundActs", () => {
  it("starts a Claude session or a shell for an issue in any state, then opens or copies its link", () => {
    const context = at();
    const acts = foundActs(item({ state: "closed" }), context);
    expect(acts.map((a) => a.label)).toEqual(["New Claude session for #1760", "New shell for #1760", "Open #1760 on GitHub", "Copy link to #1760"]);
    acts[0].run();
    expect(context.onNewTask).toHaveBeenCalledWith({ project: "p1", task: "Issue #1760: https://github.com/o/r/issues/1760\n\n", name: "issue-1760" });
    acts[1].run();
    expect(context.shellFrom).toHaveBeenCalledWith({ project: "p1", name: "issue-1760", pr: undefined });
  });

  it("works on an open or draft pull request on its branch", () => {
    const context = at();
    const acts = foundActs(item({ kind: "pull_request", draft: true, number: 1751, url: "https://github.com/o/r/pull/1751" }), context);
    expect(acts.map((a) => a.label)).toEqual(["New Claude session for PR #1751", "New shell for PR #1751", "Open PR #1751 on GitHub", "Copy link to PR #1751"]);
    acts[0].run();
    expect(context.onNewTask).toHaveBeenCalledWith({ project: "p1", task: "PR #1751: https://github.com/o/r/pull/1751\n\n", name: "pr-1751", pr: 1751 });
  });

  it("offers only the link of a merged or closed pull request", () => {
    for (const state of ["merged", "closed"] as const) {
      expect(foundActs(item({ kind: "pull_request", state, number: 1744, url: "https://github.com/o/r/pull/1744" }), at()).map((a) => a.label)).toEqual(["Open PR #1744 on GitHub", "Copy link to PR #1744"]);
    }
  });
});

describe("an ended session's acts", () => {
  const DAY = 24 * 60 * 60 * 1000;
  const talked = (id: string, w: string, t: string, name?: string): AnyRecord => {
    const r = session(ME, id, w, t, "failed", { since: Date.now() - 2 * DAY, name });
    return { ...r, body: { ...r.body, conversation: `c-${id}` } } as AnyRecord;
  };
  const records = (gone = false): AnyRecord[] => [
    sample(ME, 1),
    workspace(ME, "w1", "fix login", { deleted: gone }),
    ...(gone ? [] : [terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working", { model: "sonnet" })]),
    terminal(ME, "t5", "w1", "exited", { deleted: true }),
    talked("s5", "w1", "t5", "auth spike"),
  ];
  const view = (all: AnyRecord[], online = [ME]) => fleet(all, settings(), {}, online, undefined, { now: Date.now() });
  const ended = (machines: MachineView[]) => destinations(machines).find((d): d is Extract<Destination, { kind: "settled" }> => d.kind === "settled")!;

  it("resumes it first, then opens its page, then offers what its live workspace offers", () => {
    const machines = view(records());
    const context = { ...at(), machines, here: ME };
    const acts = rowActs(ended(machines), context, machines, [])!;
    expect(acts.map((a) => a.label)).toEqual(["Resume", "Open its page", "Changes in fix login", "New session in fix login", "New shell in fix login", "Archive fix login…"]);
    acts[0].run();
    expect(context.resume).toHaveBeenCalledWith("s5", "auth spike");
    acts[1].run();
    expect(context.onOpen).toHaveBeenCalledWith("t5");
  });

  it("waits on Resume, and offers it no second time while it is being resumed", () => {
    const machines = view(records());
    const acts = rowActs(ended(machines), { ...at(), machines, here: ME }, machines, [])!;
    expect(acts[0]).toMatchObject({ label: "Resume", waits: true });
    const busy = rowActs(ended(machines), { ...at(), machines, here: ME, resuming: new Map([["s5", "auth spike"]]) }, machines, [])!;
    expect(busy.map((a) => a.label)).toEqual(["Open its page", "Changes in fix login", "New session in fix login", "New shell in fix login", "Archive fix login…"]);
  });

  it("offers no Resume while its machine is unreachable", () => {
    const machines = view(records(), []);
    const acts = rowActs(ended(machines), { ...at(), machines }, machines, [])!;
    expect(acts.map((a) => a.label)).toEqual(["Open its page", "Changes in fix login", "Archive fix login…"]);
  });

  it("offers only Resume and its page once its workspace is archived", () => {
    const machines = view(records(true));
    const acts = rowActs(ended(machines), { ...at(), machines, here: ME }, machines, [])!;
    expect(acts.map((a) => a.label)).toEqual(["Resume", "Open its page"]);
  });
});

describe("factory build session", () => {
  const RUN = "o__r__12__1";
  const built = (): AnyRecord => {
    const r = session(ME, "s5", "w1", "t5", "failed", { since: Date.now() });
    return { ...r, body: { ...r.body, conversation: "c-s5", run: RUN } } as AnyRecord;
  };
  const records = [sample(ME, 1), workspace(ME, "w1", "fac/12-1", { deleted: true }), terminal(ME, "t5", "w1", "exited", { deleted: true }), built()];

  it("offers a stuck run's ended build session its page and no Resume", () => {
    const machines = withFactory(fleet(records, settings(), {}, [ME], undefined, { now: Date.now() }), factoryStatus("p1", {}, { [RUN]: { kind: "stuck" } }));
    const ended = destinations(machines).find((d): d is Extract<Destination, { kind: "settled" }> => d.kind === "settled")!;
    expect(ended.ended.run).toBe(RUN);
    const acts = rowActs(ended, { ...at(), machines, here: ME }, machines, [])!;
    expect(acts.map((a) => a.label)).toEqual(["Open its page"]);
  });
});

describe("a workspace row's acts", () => {
  const records = (): AnyRecord[] => [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), workspace(ME, "w2", "quiet one")];
  const view = (online = [ME]) => fleet(records(), settings(), {}, online, undefined, { now: Date.now() });
  const row = (machines: MachineView[], kind: "shell" | "archive", name: string) => destinations(machines).find((d) => d.kind === kind && d.title.includes(name))!;

  it("lists what its workspace offers on a New shell row, as the board's workspace menu does", () => {
    const machines = view();
    const context = { ...at(), machines, here: ME };
    const acts = rowActs(row(machines, "shell", "fix login"), context, machines, [])!;
    expect(acts.map((a) => a.label)).toEqual(["Changes in fix login", "New session in fix login", "New shell in fix login", "Archive fix login…"]);
    acts[1].run();
    expect(context.onNewSession).toHaveBeenCalledWith("w1", "fix login");
  });

  it("lists nothing on an Archive row, whose Enter asks first", () => {
    const machines = view();
    expect(rowActs(row(machines, "archive", "quiet one"), { ...at(), machines, here: ME }, machines, [])).toBeUndefined();
  });

  it("starts nothing on a machine that is unreachable", () => {
    const machines = view([]);
    const acts = rowActs(row(machines, "shell", "fix login"), { ...at(), machines }, machines, [])!;
    expect(acts.map((a) => a.label)).toEqual(["Changes in fix login", "Archive fix login…"]);
  });

  it("names the list by the row, apart from an ended session of the same workspace", () => {
    const machines = view();
    expect(actsName(row(machines, "shell", "fix login"))).toBe("New shell in fix login");
  });
});
