import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { AnyRecord } from "./api";
import { fleet, withFactory, type MachineView } from "./fleet";
import type { FlowCard } from "./flow/place";
import { destinations, type Destination } from "./jump";
import { RowBody } from "./JumpRow";
import { factoryStatus, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

const DAY = 24 * 60 * 60 * 1000;

function factoryRun(): MachineView[] {
  const records = [sample(ME, 1), workspace(ME, "w1", "fac/1759-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
  const statuses = factoryStatus("p1", { o__r__1759__1: ["w1"] });
  statuses.p1.runs[0] = { ...statuses.p1.runs[0], title: "fix: the cart total drops the discount when a coupon is removed" };
  return withFactory(fleet(records, settings(), {}, [ME]), statuses);
}

function endedAway(): MachineView[] {
  const ended = session(ME, "s5", "w1", "t5", "failed", { since: Date.now() - 2 * DAY, name: "auth spike" });
  const records: AnyRecord[] = [
    sample(ME, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1", "running"),
    session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }),
    terminal(ME, "t5", "w1", "exited", { deleted: true }),
    { ...ended, body: { ...ended.body, conversation: "c-s5" } } as AnyRecord,
  ];
  return fleet(records, settings(), {}, []);
}

const pick = (machines: MachineView[], kind: Destination["kind"]) => destinations(machines).find((d) => d.kind === kind)!;

function row(d: Destination, wide: boolean, words: string[] = []) {
  const { container } = render(
    <ul>
      <li role="option" aria-selected="false">
        <RowBody d={d} words={words} wide={wide} many={false} />
      </li>
    </ul>,
  );
  const option = container.querySelector("li")!;
  return {
    option,
    name: option.querySelector("[data-name]")!,
    lines: Array.from(option.querySelectorAll("[data-line]")).map((l) => l.textContent),
  };
}

describe("a palette row on a phone", () => {
  it("gives the name its own line that wraps to two, and puts the state first on the line under it, before the path", () => {
    const d = pick(factoryRun(), "terminal");
    const { name, lines, option } = row(d, false);
    expect(name.textContent).toBe("#1759 fix: the cart total drops the discount when a coupon is removed");
    expect(name.className).toMatch(/line-clamp-2/);
    expect(name.className).not.toMatch(/truncate/);
    expect(lines).toEqual([`${d.kind === "terminal" && d.label} · fac/1759-1 / opus`]);
    expect(option.lastElementChild?.hasAttribute("data-state")).toBe(false);
  });

  it("puts the state of a hand-made session, which has no path, on the line under its name", () => {
    const d = pick(endedAway(), "terminal");
    expect(row(d, false).lines).toEqual(["Working"]);
  });

  it("says an ended session's machine is unreachable on the line under its name, and keeps its age apart", () => {
    const { lines, option } = row(pick(endedAway(), "settled"), false);
    expect(lines).toEqual(["Unreachable · fix login · opus"]);
    expect(option.lastElementChild?.textContent).toBe("2d ago");
  });

  it("puts the tags of what found a row on a line of their own under the state", () => {
    const { lines } = row(pick(factoryRun(), "terminal"), false, ["demo"]);
    expect(lines).toHaveLength(2);
    expect(lines[1]).toBe("project demo");
  });
});

describe("a palette row on a wide screen", () => {
  it("keeps the name on one line and the state in its column at the right", () => {
    const d = pick(factoryRun(), "terminal");
    const { name, lines, option } = row(d, true);
    expect(name.className).toMatch(/truncate/);
    expect(lines).toEqual(["fac/1759-1 / opus"]);
    expect(option.querySelector("[data-state]")?.textContent).toBe(d.kind === "terminal" && d.label);
  });

  it("keeps Unreachable in a column of an ended session's row", () => {
    const { lines, option } = row(pick(endedAway(), "settled"), true);
    expect(lines).toEqual(["fix login · opus"]);
    expect(option.querySelector("[data-state]")?.textContent).toBe("Unreachable");
  });
});

describe("an issue or pull request row with work under way", () => {
  function workingCard(): Destination {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1285-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "waiting_for_you")];
    const [machine] = fleet(records, settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }] }));
    const card: FlowCard = { key: "o__r__1285__1", kind: "run", column: "building", project: "p1", title: "jump to an issue", issue: 1285, workspaces: [{ workspace: machine.workspaces[0], machine }], terminals: [], lead: { kind: "session", terminal: "t1", session: "s1", state: "waiting_for_you", workspace: "w1" }, items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false };
    const headings = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };
    return destinations([], [], { cards: [card], projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }], headings }).find((d) => d.kind === "card")!;
  }

  it("shows its lead terminal's glyph and state at the right, and the terminal's path after its column", () => {
    const { option, lines } = row(workingCard(), true);
    expect(option.querySelector("[data-glyph]")?.getAttribute("data-glyph")).toBe("waiting");
    expect(option.querySelector("[data-state]")?.textContent).toBe("Needs you");
    expect(lines).toEqual(["demo · Building · fac/1285-1 / opus"]);
  });

  it("puts the state first on the line under its name on a phone", () => {
    const { option, lines } = row(workingCard(), false);
    expect(lines).toEqual(["Needs you · demo · Building · fac/1285-1 / opus"]);
    expect(option.querySelector("[data-state]")).toBeNull();
  });
});
