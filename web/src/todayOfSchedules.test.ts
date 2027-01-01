import { describe, expect, it } from "vitest";
import type { ListedSchedule } from "./scheduleApi";
import { todayOf } from "./todayOfSchedules";

const projects = [
  { id: "p1", name: "foundry" },
  { id: "p2", name: "mypick" },
];
const BRISBANE = "Australia/Brisbane";
const at = (day: number, hour: number, minute = 0) => Date.UTC(2026, 11, day, hour - 10, minute);
const now = at(10, 14, 20) + 30_000;

const schedule = (over: Partial<ListedSchedule>): ListedSchedule => ({
  id: "s1",
  project: "p1",
  base: "",
  name: "nightly",
  model: "opus",
  prompt: "Bump the deps",
  when: { every: "day", hour: 8, minute: 0 },
  zone: BRISBANE,
  paused: false,
  armed: 0,
  fired: null,
  next: at(11, 8),
  ...over,
});

const today = (schedules: ListedSchedule[], when = now, zone = BRISBANE) => todayOf(schedules, projects, when, zone);
const marks = (...of: Parameters<typeof today>) => today(...of).marks.map((m) => `${m.clock} ${m.state}`);

describe("todayOf", () => {
  it("names the browser's day and the current time, and places both on the day", () => {
    const shown = today([]);
    expect(shown).toMatchObject({ day: "Thu 10 Dec", clock: "14:20", marks: [], next: undefined });
    expect(shown.share).toBeCloseTo((14 * 60 + 20) / 1440);
  });

  it("marks a run that fired today and one still due, each at its share of the day", () => {
    const shown = today([schedule({ id: "a", fired: at(10, 8) }), schedule({ id: "b", project: "p2", when: { every: "day", hour: 18, minute: 0 }, next: at(10, 18) })]);
    expect(shown.marks.map(({ clock, state, share, label }) => ({ clock, state, share, label }))).toEqual([
      { clock: "08:00", state: "fired", share: 8 / 24, label: "08:00 foundry, fired" },
      { clock: "18:00", state: "due", share: 18 / 24, label: "18:00 mypick, due" },
    ]);
  });

  it("marks a time that passed without a run as not fired, and nothing for a time before the schedule was armed", () => {
    expect(today([schedule({ fired: at(9, 8) })]).marks.map((m) => m.label)).toEqual(["08:00 foundry, not fired"]);
    expect(marks([schedule({ armed: at(10, 9) })])).toEqual([]);
  });

  it("keeps a time due for the minute the daemon has to start its run, then says it was not fired", () => {
    expect(marks([schedule({ fired: at(9, 8) })], at(10, 8) + 5_000)).toEqual(["08:00 due"]);
    expect(marks([schedule({ fired: at(9, 8) })], at(10, 8, 1))).toEqual(["08:00 missed"]);
  });

  it("stands a time as not fired when only one of the schedules that share it fired", () => {
    const shown = today([schedule({ id: "a", fired: at(10, 8) }), schedule({ id: "b", project: "p2", fired: at(9, 8) })]);
    expect(shown.marks.map((m) => [m.state, m.label])).toEqual([["missed", "08:00 foundry, fired; mypick, not fired"]]);
  });

  it("has no mark later today for a paused schedule, and keeps the one that fired", () => {
    const later = { every: "day", hour: 18, minute: 0 } as const;
    expect(marks([schedule({ paused: true, next: null, when: later })])).toEqual([]);
    expect(marks([schedule({ paused: true, next: null, when: later, fired: at(10, 8) })])).toEqual(["08:00 fired"]);
    const stillListed = today([schedule({ paused: true, next: at(10, 18), when: later })]);
    expect(stillListed).toMatchObject({ marks: [], next: undefined });
  });

  it("has no mark and no next run for a schedule whose project was removed", () => {
    expect(today([schedule({ project: "gone", fired: at(10, 8) })])).toMatchObject({ marks: [], next: undefined });
  });

  it("marks only the days a schedule runs on", () => {
    const friday = schedule({ when: { every: "week", day: "fri", hour: 18, minute: 0 }, next: at(11, 18) });
    const thursday = schedule({ when: { every: "week", day: "thu", hour: 18, minute: 0 }, next: at(10, 18) });
    expect(marks([friday])).toEqual([]);
    expect(marks([thursday])).toEqual(["18:00 due"]);
  });

  it("joins schedules that run at one time in one mark", () => {
    const due = { when: { every: "day", hour: 18, minute: 0 } as const, next: at(10, 18) };
    const shown = today([schedule({ id: "a", ...due }), schedule({ id: "b", project: "p2", ...due })]);
    expect(shown.marks.map((m) => [m.label, m.runs.map((r) => r.id)])).toEqual([["18:00 foundry, due; mypick, due", ["a", "b"]]]);
    expect(shown.next?.text).toBe("next: 2 schedules today 18:00 · in 3h 40m");
  });

  it("stands a schedule of another zone at the browser's time for it", () => {
    const shown = today([schedule({ zone: "America/New_York", when: { every: "day", hour: 8, minute: 30 }, next: Date.UTC(2026, 11, 10, 13, 30) })]);
    expect(shown.marks.map((m) => [m.clock, m.state])).toEqual([["23:30", "due"]]);
    expect(shown.marks[0].share).toBeCloseTo(23.5 / 24);
  });

  it("marks a run that falls on the browser's today and the schedule's tomorrow or yesterday", () => {
    const kiritimati = schedule({ zone: "Pacific/Kiritimati", when: { every: "week", day: "fri", hour: 1, minute: 0 }, next: Date.UTC(2026, 11, 10, 11) });
    expect(marks([kiritimati])).toEqual(["21:00 due"]);
  });

  it("names the next run with its day and how long until it", () => {
    const text = (next: number, when = now) => today([schedule({ next, armed: now })], when).next?.text;
    expect(text(at(11, 8))).toBe("next: foundry tomorrow 08:00 · in 17h 40m");
    expect(text(at(10, 14, 25))).toBe("next: foundry today 14:25 · in 5m");
    expect(text(at(12, 17, 20))).toBe("next: foundry Sat 17:20 · in 2d 3h");
    expect(text(at(17, 8))).toBe("next: foundry Thu 17 Dec 08:00 · in 6d 17h");
    expect(text(at(10, 15, 20))).toBe("next: foundry today 15:20 · in 1h");
  });

  it("moves on to the next slot while the list still holds the one that just passed", () => {
    expect(today([schedule({ next: at(10, 8) })]).next).toMatchObject({ at: at(11, 8), text: "next: foundry tomorrow 08:00 · in 17h 40m" });
  });

  it("takes the soonest next run, and none from a paused schedule or one whose zone did not load", () => {
    const list = [schedule({ id: "a", next: at(12, 8) }), schedule({ id: "b", project: "p2", next: at(11, 9) }), schedule({ id: "c", paused: true, next: null }), schedule({ id: "d", zone: "Mars/Olympus", next: null })];
    expect(today(list).next).toMatchObject({ ids: ["b"], project: "mypick", day: "tomorrow", clock: "09:00" });
    expect(today([list[2], list[3]]).next).toBeUndefined();
    expect(marks([schedule({ zone: "Mars/Olympus", next: null, when: { every: "day", hour: 18, minute: 0 } })])).toEqual([]);
  });

  it("marks a schedule whose zone this browser does not know by the run times the daemon gives", () => {
    const odd = { zone: "Not/AZone", fired: at(10, 8), next: at(10, 18) };
    expect(marks([schedule(odd)])).toEqual(["08:00 fired", "18:00 due"]);
    expect(today([schedule(odd)]).next?.text).toBe("next: foundry today 18:00 · in 3h 40m");
    expect(marks([schedule({ ...odd, next: at(11, 8) })])).toEqual(["08:00 fired"]);
  });

  it("places a slot the clock skips one hour later and one it repeats at the first of the two, as the daemon does", () => {
    const sydney = "Australia/Sydney";
    const skipped = schedule({ zone: sydney, when: { every: "day", hour: 2, minute: 30 }, next: 1 });
    const spring = Date.UTC(2026, 9, 3, 15, 0);
    expect(today([skipped], spring, sydney).marks.map((m) => [m.at, m.clock])).toEqual([[Date.UTC(2026, 9, 3, 16, 30), "03:30"]]);
    const autumn = Date.UTC(2027, 3, 3, 14, 0);
    expect(today([skipped], autumn, sydney).marks.map((m) => m.at)).toEqual([Date.UTC(2027, 3, 3, 15, 30)]);
  });
});
