import { describe, expect, it } from "vitest";
import type { ListedSchedule } from "./scheduleApi";
import { weekAt, weekOf } from "./weekOfSchedules";

const THU_0230_BNE = Date.UTC(2026, 11, 16, 16, 30);
const THU_0715_BNE = Date.UTC(2026, 11, 16, 21, 15);

const base: ListedSchedule = {
  id: "s1",
  project: "p1",
  base: "",
  name: "nightly-deps",
  model: "opus",
  prompt: "Bump the deps\nand run the tests",
  when: { every: "day", hour: 2, minute: 30 },
  zone: "Australia/Brisbane",
  paused: false,
  armed: 0,
  fired: null,
  next: THU_0230_BNE,
};
const daily = base;
const weekdays: ListedSchedule = { ...base, id: "s2", prompt: "Sweep the flaky tests", when: { every: "weekday", hour: 7, minute: 15 }, next: THU_0715_BNE };
const friday: ListedSchedule = { ...base, id: "s3", prompt: "Audit accessibility", when: { every: "week", day: "fri", hour: 16, minute: 45 }, paused: true, next: null };
const alsoNightly: ListedSchedule = { ...base, id: "s4", prompt: "Rebuild the search index", next: THU_0230_BNE };
const orphan: ListedSchedule = { ...base, id: "s5", project: "gone", prompt: "Summarise the week", when: { every: "day", hour: 18, minute: 0 } };
const projects = [{ id: "p1" }];

const marksOf = (week: ReturnType<typeof weekOf>) => week.days.map((d) => `${d.label} ${d.marks.map((m) => `${m.at}×${m.ids.length}`).join(",")}`);

describe("weekOf", () => {
  it("puts a daily schedule on every day, a weekday one on Monday to Friday, and a weekly one on its day, Monday first", () => {
    const week = weekOf([daily, weekdays, friday], projects);
    expect(week.days.map((d) => d.label)).toEqual(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
    expect(marksOf(week)).toEqual([
      "Mon 02:30×1,07:15×1",
      "Tue 02:30×1,07:15×1",
      "Wed 02:30×1,07:15×1",
      "Thu 02:30×1,07:15×1",
      "Fri 02:30×1,07:15×1,16:45×1",
      "Sat 02:30×1",
      "Sun 02:30×1",
    ]);
  });

  it("places each mark at its minute of the day, as a share of the day", () => {
    const mon = weekOf([weekdays], projects).days[0]!;
    expect(mon.marks[0]).toMatchObject({ minute: 435, share: 435 / 1440, at: "07:15" });
  });

  it("counts the runs a week of the schedules that run, leaving out paused ones and ones whose project is gone", () => {
    const week = weekOf([daily, weekdays, friday, orphan], projects);
    expect(week.runs).toBe(12);
    expect(week.paused).toBe(1);
  });

  it("leaves a schedule whose project is gone off the week", () => {
    const week = weekOf([orphan], projects);
    expect(week.days.every((d) => d.marks.length === 0)).toBe(true);
    expect(week.empty).toBe(true);
  });

  it("joins schedules that start in the same minute into one mark, naming each, and finds the busiest one", () => {
    const week = weekOf([daily, alsoNightly, weekdays], projects);
    const mon = week.days[0]!;
    expect(mon.marks[0]).toMatchObject({ at: "02:30", ids: ["s1", "s4"], running: 2 });
    expect(mon.marks[0]!.title).toBe("Mon 02:30 · 2 schedules\nBump the deps\nRebuild the search index");
    expect(week.busiest).toEqual({ text: "Mon 02:30", count: 2 });
  });

  it("names a paused schedule as paused in its mark, and a mark of only paused schedules runs none", () => {
    const fri = weekOf([friday], projects).days[4]!;
    expect(fri.marks[0]).toMatchObject({ running: 0, title: "Fri 16:45\nAudit accessibility (paused)" });
  });

  it("has no busiest mark while no two running schedules start together", () => {
    expect(weekOf([daily, weekdays], projects).busiest).toBeUndefined();
    expect(weekOf([daily, { ...alsoNightly, paused: true, next: null }], projects).busiest).toBeUndefined();
  });

  it("keeps schedules in different zones apart even at the same clock time, and lists the zones", () => {
    const london: ListedSchedule = { ...alsoNightly, zone: "Europe/London" };
    const week = weekOf([daily, london], projects);
    expect(week.days[0]!.marks.map((m) => m.ids)).toEqual([["s1"], ["s4"]]);
    expect(week.zones).toEqual(["Australia/Brisbane", "Europe/London"]);
    expect(week.busiest).toBeUndefined();
  });

  it("marks the soonest next run the daemon reports, on the day it falls in its zone", () => {
    const week = weekOf([weekdays, daily], projects);
    expect(week.next).toEqual({ id: "s1", text: "Thu 17 Dec, 02:30" });
    const flagged = week.days.flatMap((d) => d.marks.filter((m) => m.next).map((m) => `${d.label} ${m.at}`));
    expect(flagged).toEqual(["Thu 02:30"]);
  });

  it("has no next run when no schedule reports one", () => {
    const week = weekOf([friday], projects);
    expect(week.next).toBeUndefined();
    expect(week.days.flatMap((d) => d.marks).some((m) => m.next)).toBe(false);
  });
});

describe("weekAt", () => {
  it("turns a spot on a day's line into that day each week at the nearest quarter hour", () => {
    expect(weekAt("wed", 0)).toEqual({ every: "week", day: "wed", hour: 0, minute: 0 });
    expect(weekAt("wed", 0.5)).toEqual({ every: "week", day: "wed", hour: 12, minute: 0 });
    expect(weekAt("sat", 0.6)).toEqual({ every: "week", day: "sat", hour: 14, minute: 30 });
    expect(weekAt("mon", 7.4 / 24)).toEqual({ every: "week", day: "mon", hour: 7, minute: 30 });
  });

  it("keeps a spot past either end of the line on that day", () => {
    expect(weekAt("sun", 0.999)).toEqual({ every: "week", day: "sun", hour: 23, minute: 45 });
    expect(weekAt("sun", 1.2)).toEqual({ every: "week", day: "sun", hour: 23, minute: 45 });
    expect(weekAt("tue", -0.1)).toEqual({ every: "week", day: "tue", hour: 0, minute: 0 });
  });
});
