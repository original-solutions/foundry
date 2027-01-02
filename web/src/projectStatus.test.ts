import { describe, expect, it } from "vitest";
import type { FactoryStatus, Project, ProjectFactory } from "./api";
import { IDLE_LEAD } from "./factory";
import type { Shown } from "./factoryReadout";
import { phoneStatusLine, projectStatus, statusLine } from "./projectStatus";
import { keyOn } from "./projectSavePlan";

const project: Project = { id: "p1", name: "demo", repo: "https://github.com/o/demo" };
const saved: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
const run = (attempt: number, over: object = {}) => ({ run: `00000001__7__1__${attempt}`, title: "Issue 7", step: "building", machine: "m1", minutes_used: 1, holds_slot: true, workspaces: [], sessions: [], ...over }) as unknown as FactoryStatus["runs"][number];
const queued = (issue: number, ...on: number[]) => ({ issue, title: `Issue ${issue}`, reason: "ready", run: null, blocked_by: on.map((number) => ({ number })), blockers_read: true });
const status = (over: object = {}) => ({ project: "p1", pass: 1, holds: true, generation: 1, idle: null, ready: [], runs: [], held_up: [], feedback_waiting: [], gate_infra: [], finished: [], foreign: [], ...over }) as unknown as FactoryStatus;
const words = (over: object = {}, rest: { on?: boolean; unread?: string } = {}) =>
  projectStatus({ project, saved, now: { [keyOn("p1")]: rest.on ?? true }, shown: undefined, status: status(over), unread: rest.unread })!;

describe("a project's status words", () => {
  it.each([
    ["says so when nothing is ready", {}, "done for now · nothing ready", "quiet"],
    ["names the first attempt of its only build", { runs: [run(1)] }, "1 building, first attempt", "busy"],
    ["counts a later attempt as a build", { runs: [run(2)] }, "1 building", "busy"],
    ["counts the builds and what is in the gate", { runs: [run(1), run(1), run(1, { holds_gate: true })] }, "2 building · 1 in the gate", "busy"],
    ["counts a run that is stopping apart from the builds", { runs: [run(1), run(1, { stop_requested: true })] }, "1 building · 1 freeing up", "busy"],
    ["is busy while its only run is stopping", { runs: [run(1, { stop_requested: true })] }, "1 freeing up", "busy"],
    ["counts the issues that are ready beside a build", { runs: [run(1)], ready: [queued(51), queued(52)] }, "1 building · 2 ready", "busy"],
    ["names what its one blocked issue waits on", { ready: [queued(97, 73)] }, "idle · #97 waits on #73", "quiet"],
    ["names every issue its one blocked issue waits on", { ready: [queued(97, 73, 74)] }, "idle · #97 waits on #73, #74", "quiet"],
    ["names the repo of a blocker in another one", { ready: [{ ...queued(97), blocked_by: [{ repo: "o/other", number: 73 }] }] }, "idle · #97 waits on o/other#73", "quiet"],
    ["counts what is in review, not done for now", { runs: [run(1, { step: "pr-open", holds_slot: false })] }, "1 in review", "quiet"],
    ["counts what needs attention, not done for now", { held_up: [{}] }, "1 needs attention", "quiet"],
    ["counts both", { runs: [run(1, { step: "pr-open", holds_slot: false })], held_up: [{}, {}] }, "1 in review · 2 need attention", "quiet"],
    ["counts several blocked issues", { ready: [queued(97, 73), queued(98, 73)] }, "idle · 2 blocked", "quiet"],
    ["says nothing is ready while an earlier run is still listed", { runs: [run(1, { holds_slot: false })] }, "nothing ready", "quiet"],
    ["adds what needs attention to a blocked issue", { ready: [queued(97, 73)], held_up: [{}] }, "idle · #97 waits on #73 · 1 needs attention", "quiet"],
    ["adds what needs attention to several blocked issues", { ready: [queued(97, 73), queued(98, 73)], held_up: [{}, {}] }, "idle · 2 blocked · 2 need attention", "quiet"],
    ["adds what needs attention to a ready issue", { ready: [queued(51)], held_up: [{}] }, "1 ready · 1 needs attention", "quiet"],
    ["adds what needs attention to a first attempt", { runs: [run(1)], held_up: [{}] }, "1 building, first attempt · 1 needs attention", "busy"],
    ["adds what is in review to the builds", { runs: [run(2), run(1, { step: "pr-open", holds_slot: false })], held_up: [{}] }, "1 building · 1 in review · 1 needs attention", "busy"],
  ])("%s", (_, over, line, tone) => {
    expect([statusLine(words(over)), words(over).tone]).toEqual([line, tone]);
  });

  it.each([
    ["a first attempt beside a held-up run", { runs: [run(1)], held_up: [{}] }, "1 building · first attempt · 1 needs attention"],
    ["a blocked issue beside a held-up run", { ready: [queued(97, 73)], held_up: [{}] }, "Idle · #97 waits on #73 · 1 needs attention"],
    ["nothing ready", { runs: [run(1, { holds_slot: false })] }, "Nothing ready"],
  ])("writes %s on a phone with a capital and each part apart", (_, over, line) => {
    expect(phoneStatusLine(words(over))).toBe(line);
  });

  it("reads as off when the factory is off, whatever the last status said", () => {
    expect(statusLine(words({ runs: [run(1)] }, { on: false }))).toBe("factory off");
  });

  it.each([
    ["an idle reason", { line: `${IDLE_LEAD}no machine can build it` }, "stopped · no machine can build it"],
    ["a missing config", { line: "no config", createConfig: true as const }, "stopped · .dw/config.yml is missing"],
    ["any other problem in its own words", { line: "the token is refused" }, "the token is refused"],
  ])("leads with %s", (_, problem, line) => {
    const shown = { entry: { id: "p1" }, facts: { problems: [{ key: "k", cards: ["status"], todo: { act: true, parts: [] }, ...problem }] } } as unknown as Shown;
    const stopped = projectStatus({ project, saved, now: { [keyOn("p1")]: true }, shown, status: status({ runs: [run(1)] }), unread: undefined })!;
    expect([statusLine(stopped), stopped.tone]).toEqual([line, "stopped"]);
  });

  it("leads with what stops the factory, and reads any other problem without stopping", () => {
    const owner = { key: "owner", cards: ["owner_ignored:p1"], todo: { act: true, parts: [] }, line: "factory.owner is ignored" };
    const stop = { key: "k", cards: ["status"], todo: { act: true, parts: [] }, line: "the token is refused" };
    const read = (...problems: object[]) => {
      const shown = { entry: { id: "p1" }, facts: { problems } } as unknown as Shown;
      const { line, lead, tone } = projectStatus({ project, saved, now: { [keyOn("p1")]: true }, shown, status: status(), unread: undefined })!;
      return [lead, line, tone];
    };
    expect(read(owner)).toEqual([undefined, "factory.owner is ignored", "problem"]);
    expect(read(owner, stop)).toEqual([undefined, "the token is refused", "stopped"]);
  });

  it("says the status is unread while it is", () => {
    expect(statusLine(words({}, { unread: "reading status…" }))).toBe("reading status…");
  });
});
