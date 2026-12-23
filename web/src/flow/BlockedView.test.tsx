import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryWaiting, Project } from "../api";
import type { IssueRef } from "../generated/wire";
import { BlockedView } from "./BlockedView";
import { HoldsList } from "./HoldsView";
import type { Column, FlowBoard, FlowCard } from "./place";

const projects: Project[] = [
  { id: "p1", name: "demo", repo: "https://github.com/o/r" },
  { id: "p2", name: "tools", repo: "https://github.com/o/t" },
];

const base = (extra: Partial<FlowCard>): FlowCard => ({ key: "k", kind: "ready", column: "next", title: "t", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });

const waiting = (issue: number, blocked_by: IssueRef[]): FactoryWaiting => ({ issue, title: `issue ${issue}`, reason: "r", run: null, blocked_by });

const blockedCard = (project: string, issue: number, blocked_by: IssueRef[]): FlowCard =>
  base({ key: `${project}-${issue}`, project, issue, issueUrl: `https://github.com/o/r/issues/${issue}`, title: `issue ${issue}`, ready: waiting(issue, blocked_by), blocked: true });

const runCard = (project: string, issue: number, column: Column): FlowCard => base({ key: `run-${project}-${issue}`, kind: "run", column, project, issue, title: `run ${issue}` });

const boardOf = (cards: FlowCard[]): FlowBoard => {
  const columns: FlowBoard["columns"] = { need: [], next: [], building: [], gate: [], merge: [] };
  for (const card of cards) columns[card.column].push(card);
  return { columns, offBoard: [] };
};

afterEach(cleanup);

describe("blocked view", () => {
  function show(blocked: FlowCard[], others: FlowCard[] = [], open = vi.fn(), back = vi.fn()) {
    render(
      <BlockedView count={blocked.length} onBack={back}>
        <HoldsList all waiting={blocked} board={boardOf([...others, ...blocked])} factory={undefined} projects={projects} machines={[]} reachOf={() => undefined} now={0} onGo={() => {}} onIssue={open} />
      </BlockedView>,
    );
    return { open, back };
  }

  it("puts cards with no blocker in a last group headed OTHER", () => {
    show([blockedCard("p1", 10, []), blockedCard("p1", 11, [{ number: 4 }]), blockedCard("p1", 12, [])]);
    const groups = screen.getAllByRole("group");
    expect(groups.map((g) => g.getAttribute("aria-label"))).toEqual(["After #4", "Other"]);
    expect(within(groups[1]).getByText("OTHER")).toBeDefined();
    expect(within(groups[1]).getAllByRole("button").map((b) => b.textContent)).toEqual([expect.stringContaining("#10"), expect.stringContaining("#12")]);
  });

  it("says where a blocker's run is only when it is in the same project as the blocked card", () => {
    show([blockedCard("p1", 10, [{ number: 4 }]), blockedCard("p2", 11, [{ number: 5 }])], [runCard("p2", 4, "gate"), runCard("p2", 5, "merge")]);
    expect(screen.getAllByRole("group").map((g) => g.getAttribute("aria-label"))).toEqual(["After #5", "After #4"]);
    expect(within(screen.getByRole("region", { name: "YOU CAN MOVE THESE" })).getByText("Ready for merge")).toBeDefined();
    expect(within(screen.getByRole("region", { name: "NOT ON THE BOARD" })).getByRole("group", { name: "After #4" })).toBeDefined();
    expect(screen.queryByText("Gate")).toBeNull();
  });

  it("keeps the same issue number in two projects apart", () => {
    show([blockedCard("p1", 10, [{ number: 4 }]), blockedCard("p2", 11, [{ number: 4 }]), blockedCard("p1", 12, [{ number: 4 }])]);
    const groups = screen.getAllByRole("group");
    expect(groups).toHaveLength(2);
    expect(within(groups[0]).getAllByRole("button")).toHaveLength(2);
  });

  it("shows each row's project chip, issue and title, opens it on click, and calls back on Back", () => {
    const { open, back } = show([blockedCard("p2", 10, [{ number: 4 }])]);
    const row = screen.getByRole("button", { name: /issue 10/ });
    expect(row.textContent).toContain("#10");
    expect(row.textContent).toContain("TO");
    fireEvent.click(row);
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ key: "p2-10" }));
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(back).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("heading", { name: "Blocked" })).toBeDefined();
  });
});
