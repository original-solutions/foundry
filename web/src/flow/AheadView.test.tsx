import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Project } from "../api";
import { waitingIssue } from "../test-fixtures";
import type { Ahead, Coming } from "./ahead";
import { AheadPart, ComingUp, StartsIn } from "./AheadView";
import type { FlowCard } from "./place";

const projects: Project[] = [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }];
const base = (issue: number, extra: Partial<FlowCard> = {}): FlowCard => ({ key: `run ${issue}`, kind: "run", column: "building", project: "p1", issue, title: `title ${issue}`, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
const queued = (issue: number) => base(issue, { key: `p1#${issue}`, kind: "ready", column: "next", ready: waitingIssue({ issue, title: `title ${issue}` }) });
const none: Ahead = { runs: new Map(), starts: new Map(), events: [], late: [] };
const slot = (issue: number, left: number, starts?: number): Coming => ({ kind: "slot", card: base(issue), left, ...(starts !== undefined && { starts: queued(starts) }) });

afterEach(cleanup);

describe("what is likely next, above the slots", () => {
  it("lists what frees a slot with what starts then, and what is ready for merge, and a press goes to the run", () => {
    const go = vi.fn();
    render(<ComingUp ahead={{ ...none, events: [slot(1, 4, 10), { kind: "ready", card: base(2, { column: "gate" }), left: 12 }] }} rounds={0} projects={projects} onGo={go} />);
    const view = within(screen.getByRole("region", { name: "Likely next" }));
    expect(view.getByText("Estimates, from how long each project's last runs took")).toBeDefined();
    const [first, second] = view.getAllByRole("listitem");
    for (const text of ["~4m", "#1 frees its slot", "#10 starts"]) expect(within(first).getByText(text)).toBeDefined();
    for (const text of ["~10m", "#2 is ready for merge", "title 2"]) expect(within(second).getByText(text)).toBeDefined();
    fireEvent.click(within(first).getByRole("button"));
    expect(go).toHaveBeenCalledWith("run 1");
  });

  it("shows the six soonest only", () => {
    render(<ComingUp ahead={{ ...none, events: [1, 2, 3, 4, 5, 6, 7].map((n) => slot(n, n)) }} rounds={0} projects={projects} onGo={() => {}} />);
    expect(screen.getAllByRole("listitem")).toHaveLength(6);
  });

  it("names the runs it gives no time for, and the feedback rounds that may take a slot first", () => {
    render(<ComingUp ahead={{ ...none, late: [base(1), base(2), base(3), base(4)] }} rounds={1} projects={projects} onGo={() => {}} />);
    expect(screen.getByText("#1, #2, #3 and 1 more have been building longer than usual, so there is no estimate: those slots can free at any time.")).toBeDefined();
    expect(screen.getByText("1 round of comments on a pull request also waits for a slot, and can take one first.")).toBeDefined();
  });

  it("names two runs without a comma", () => {
    render(<ComingUp ahead={{ ...none, late: [base(1), base(2)] }} rounds={0} projects={projects} onGo={() => {}} />);
    expect(screen.getByText(/^#1 and #2 have been building/)).toBeDefined();
  });

  it("is not there with nothing to say", () => {
    render(<ComingUp ahead={none} rounds={2} projects={projects} onGo={() => {}} />);
    expect(screen.queryByRole("region")).toBeNull();
  });
});

describe("when a queued issue starts", () => {
  it("says it to a screen reader in words", () => {
    render(<StartsIn left={22} />);
    expect(screen.getByText("Likely to start in about 20m")).toBeDefined();
  });

  it("says nothing without an estimate", () => {
    const { container } = render(<StartsIn left={undefined} />);
    expect(container.textContent).toBe("");
  });
});

describe("what is likely next in the peek", () => {
  const card = base(1);
  const show = (ahead: Partial<Ahead>) => render(<AheadPart card={card} ahead={{ ...none, ...ahead }} project="demo" />);

  it("says when a build reaches its pull request and you, what it goes by, and what its slot starts", () => {
    show({ runs: new Map([["run 1", { age: 20, build: { usual: 30, left: 10 }, ready: { usual: 50, left: 30 } }]]), events: [slot(1, 10, 7)] });
    expect(screen.getByText("Likely to open its pull request in about 10m, and be ready for you in about 30m")).toBeDefined();
    expect(screen.getByText("Its slot then goes to #7 title 7")).toBeDefined();
    expect(screen.getByText("Claimed 20m ago. demo usually takes 30m to a pull request and 50m to ready for merge.")).toBeDefined();
  });

  it("gives no time to a run that takes longer than usual, and says so", () => {
    show({ runs: new Map([["run 1", { age: 88, build: { usual: 63 } }]]) });
    expect(screen.getByText("No estimate: it is taking longer than usual to open its pull request")).toBeDefined();
    expect(screen.getByText("Claimed 1h 28m ago. demo usually takes 1h 03m to a pull request.")).toBeDefined();
  });

  it("says nothing of a run with no usual time", () => {
    show({});
    expect(screen.queryByRole("region")).toBeNull();
  });
});
