import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { liveRun } from "../test-fixtures";
import type { RunAhead } from "./ahead";
import { PeekStages } from "./PeekStages";
import type { Column, FlowCard } from "./place";

const show = (column: Column, ahead: RunAhead | undefined) => {
  const live = liveRun({ step: column === "gate" ? "pr-open" : "building", gating: column === "gate" });
  const card: FlowCard = { key: live.run, kind: "run", column, project: "p1", issue: 1, title: "t", run: { item: live }, workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false };
  render(<PeekStages card={card} live={live} ahead={ahead} project="demo" />);
};
const time = (name: string) => document.querySelector(`[data-stage=${name}] [data-time]`)?.textContent;

afterEach(cleanup);

describe("when the stages ahead are likely", () => {
  it("gives a build its time to the gate and to you, and says what they go by", () => {
    show("building", { build: { usual: 30, left: 10 }, ready: { usual: 50, left: 30 } });
    expect(time("Gate")).toBe("in ~10m");
    expect(time("Merge")).toBe("in ~30m");
    expect(screen.getByText("demo usually takes 30m to a pull request and 50m to ready for merge")).toBeDefined();
  });

  it("gives a run at the gate only its time to you", () => {
    show("gate", { ready: { usual: 88, left: 14 } });
    expect(time("Gate")).toBe("now");
    expect(time("Merge")).toBe("in ~15m");
    expect(screen.getByText("demo usually takes 1h 28m to ready for merge")).toBeDefined();
  });

  it("gives no time to a run that takes longer than usual, and says so", () => {
    show("building", { build: { usual: 63 } });
    expect(time("Gate")).toBeUndefined();
    expect(time("Merge")).toBeUndefined();
    expect(screen.getByText("Taking longer than demo usually does, so there is no estimate")).toBeDefined();
  });

  it("says nothing of a run with no usual time", () => {
    show("building", undefined);
    expect(time("Gate")).toBeUndefined();
    expect(screen.queryByText(/demo/)).toBeNull();
  });
});
