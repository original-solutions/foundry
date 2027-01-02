import { describe, expect, it } from "vitest";
import { placeLabels } from "./ScheduleToday";
import type { Today } from "./todayOfSchedules";

const day = (share: number, ...marks: [number, string, "fired" | "due"][]): Today => ({
  day: "Thu 10 Dec",
  clock: "14:20",
  share,
  next: undefined,
  marks: marks.map(([at, clock, state]) => ({ at, share: at, clock, state, runs: [], label: clock })),
});

describe("placeLabels", () => {
  it("puts a mark's time over its dot and the current time beside its line", () => {
    expect(placeLabels(day(0.6, [0.25, "06:00", "due"]), 1000)).toEqual({ now: 606, marks: [245] });
  });

  it("puts the current time before its line at the end of the day", () => {
    expect(placeLabels(day(0.99), 1000).now).toBe(930);
  });

  it("moves an earlier time aside when two would touch, and drops it when there is no room", () => {
    expect(placeLabels(day(0.6, [0.25, "06:00", "due"], [0.26, "06:15", "due"]), 1000).marks).toEqual([200, 255]);
    expect(placeLabels(day(0.6, [0.24, "05:45", "due"], [0.25, "06:00", "due"], [0.26, "06:15", "due"]), 1000).marks).toEqual([undefined, 200, 255]);
  });

  it("keeps every time clear of the current time and inside the line", () => {
    expect(placeLabels(day(0.6, [0.62, "14:53", "due"]), 1000).marks).toEqual([570]);
    expect(placeLabels(day(0.3, [0.999, "23:58", "due"]), 1000).marks).toEqual([949]);
    expect(placeLabels(day(0.3, [0.001, "00:01", "due"]), 1000).marks).toEqual([undefined]);
  });
});
