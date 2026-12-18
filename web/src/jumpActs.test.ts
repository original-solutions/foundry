import { describe, expect, it, vi } from "vitest";
import type { FoundIssue } from "./api";
import { foundActs } from "./jumpActs";
import type { Context } from "./TerminalMenu";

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
