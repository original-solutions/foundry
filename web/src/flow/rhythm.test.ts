import { describe, expect, it } from "vitest";
import type { Mark } from "../api";
import { nearest, rhythmOf } from "./rhythm";

const MIN = 60_000;
const T = 1_800_000_000_000;
const tool = (name: string, text: string, at: number): Mark => ({ kind: "tool", tool: name, text, at: T + at * MIN });
const prompt = (text: string, at: number): Mark => ({ kind: "prompt", text, at: T + at * MIN });
const done = (at: number): Mark => ({ kind: "done", text: "", at: T + at * MIN });

const trail = [prompt("Build issue #42", 0), tool("Read", "Read a.ts", 1), tool("Edit", "Edit a.ts", 2), tool("Bash", "$ npm test", 4), tool("Edit", "Edit a.ts", 9), tool("Bash", "$ npm test", 10)];

describe("the rhythm of a session's steps", () => {
  it("has nothing to draw for a session with no steps", () => {
    expect(rhythmOf([], true, T)).toBeUndefined();
    expect(rhythmOf([done(1)], false, T)).toBeUndefined();
  });

  it("puts each step on its lane, at its share of the time from the first step to now", () => {
    const rhythm = rhythmOf(trail, true, T + 20 * MIN)!;
    expect(rhythm.from).toBe(T);
    expect(rhythm.to).toBe(T + 20 * MIN);
    expect(rhythm.steps.map((s) => [s.lane, s.left])).toEqual([
      [undefined, 0],
      ["read", 5],
      ["edit", 10],
      ["run", 20],
      ["edit", 45],
      ["run", 50],
    ]);
  });

  it("ends at the last thing a session did once it stopped, not at now", () => {
    expect(rhythmOf([...trail, done(12)], false, T + 500 * MIN)!.to).toBe(T + 12 * MIN);
    expect(rhythmOf(trail, false, T + 500 * MIN)!.to).toBe(T + 10 * MIN);
  });

  it("counts reads, edits and runs, and other tools only when there are some", () => {
    const of = (marks: Mark[]) => rhythmOf(marks, false, T)!.lanes.map((l) => [l.name, l.count]);
    expect(of(trail)).toEqual([["Read", 1], ["Edit", 2], ["Run", 2]]);
    expect(of([...trail, tool("Task", "Task look", 11), tool("Grep", "Grep TODO", 12)])).toEqual([["Read", 2], ["Edit", 2], ["Run", 2], ["Other", 1]]);
  });

  it("says which time a command ran or a file was edited, and not for a text the daemon cut short", () => {
    const steps = rhythmOf([...trail, tool("Bash", "$ long…", 11), tool("Bash", "$ long…", 12)], false, T)!.steps;
    expect(steps.map((s) => [s.nth, s.of])).toEqual([[1, 1], [1, 1], [1, 2], [1, 2], [2, 2], [2, 2], [1, 1], [1, 1]]);
  });

  it("times a step up to the next one in its turn, and leaves the wait for a prompt out", () => {
    const steps = rhythmOf([...trail, done(12), prompt("The gate failed", 60), tool("Bash", "$ npm test", 61)], true, T + 64 * MIN)!.steps;
    expect(steps.map((s) => s.lasted && s.lasted / MIN)).toEqual([1, 1, 2, 5, 1, 2, 1, 3]);
    expect(steps.map((s) => s.next)).toEqual(["step", "step", "step", "step", "step", "end", "step", "now"]);
  });

  it("gives no length to the last step of a session that stopped inside a turn", () => {
    const last = rhythmOf(trail, false, T + 64 * MIN)!.steps.at(-1)!;
    expect([last.lasted, last.next]).toEqual([undefined, undefined]);
  });

  it("draws one band per turn, so the wait between turns is a hole", () => {
    expect(rhythmOf([prompt("a", 0), done(5), prompt("b", 15), tool("Bash", "$ x", 16)], true, T + 20 * MIN)!.bands).toEqual([
      { left: 0, width: 25 },
      { left: 75, width: 25 },
    ]);
  });

  it("names the longest step from five minutes up", () => {
    expect(rhythmOf(trail, true, T + 11 * MIN)!.longest?.mark.at).toBe(T + 4 * MIN);
    expect(rhythmOf(trail.slice(0, 3), true, T + 4 * MIN)!.longest).toBeUndefined();
  });

  it("gives two steps of the same moment and text their own keys", () => {
    const keys = rhythmOf([tool("Read", "Read a.ts", 1), tool("Read", "Read a.ts", 1)], false, T)!.steps.map((s) => s.key);
    expect(new Set(keys).size).toBe(2);
  });

  it("keeps a clock that runs behind the machine's from drawing a step past the end", () => {
    const rhythm = rhythmOf(trail, true, T)!;
    expect(rhythm.to).toBe(T + 10 * MIN);
    expect(rhythm.steps.at(-1)!.lasted).toBe(0);
  });

  it("finds the step nearest a point, and the later of two as near", () => {
    const steps = rhythmOf(trail, true, T + 20 * MIN)!.steps;
    expect(nearest(steps, 0)).toBe(0);
    expect(nearest(steps, 30)).toBe(3);
    expect(nearest(steps, 47.5)).toBe(5);
    expect(nearest(steps, 100)).toBe(5);
  });
});
