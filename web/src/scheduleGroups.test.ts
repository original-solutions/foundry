import { describe, expect, it } from "vitest";
import type { ListedSchedule } from "./scheduleApi";
import { groupsOf, lastText, namesOf, nextText } from "./scheduleGroups";

const projects = [
  { id: "p1", name: "foundry" },
  { id: "p2", name: "mypick" },
];

const schedule = (over: Partial<ListedSchedule>): ListedSchedule => ({
  id: "s1",
  project: "p1",
  base: "",
  name: "nightly",
  model: "opus",
  prompt: "Bump the deps",
  when: { every: "day", hour: 8, minute: 0 },
  zone: "Australia/Brisbane",
  paused: false,
  armed: 0,
  fired: null,
  next: null,
  ...over,
});

describe("groupsOf", () => {
  it("puts schedules with the same task and repeat in one group whatever their time, in the order the API gives", () => {
    const groups = groupsOf(
      [
        schedule({ id: "a" }),
        schedule({ id: "b", prompt: "Triage" }),
        schedule({ id: "c", project: "p2", when: { every: "day", hour: 9, minute: 30 } }),
      ],
      projects,
    );
    expect(groups.map((g) => [g.task, g.repeat, g.schedules.map((s) => s.id)])).toEqual([
      ["Bump the deps", "every day · 2 projects", ["a", "c"]],
      ["Triage", "every day · 1 project", ["b"]],
    ]);
  });

  it("keeps the same task apart when its repeat or its day differs", () => {
    const groups = groupsOf(
      [
        schedule({ id: "a" }),
        schedule({ id: "b", when: { every: "weekday", hour: 8, minute: 0 } }),
        schedule({ id: "c", when: { every: "week", day: "mon", hour: 8, minute: 0 } }),
        schedule({ id: "d", when: { every: "week", day: "tue", hour: 8, minute: 0 } }),
      ],
      projects,
    );
    expect(groups.map((g) => g.repeat)).toEqual(["every day · 1 project", "weekdays · 1 project", "every week on Mon · 1 project", "every week on Tue · 1 project"]);
    expect(new Set(groups.map((g) => g.key)).size).toBe(4);
  });

  it("keeps two tasks apart when only a later line differs, and shows the first line of each", () => {
    const groups = groupsOf([schedule({ id: "a", prompt: "Bump\none" }), schedule({ id: "b", prompt: "Bump\ntwo" })], projects);
    expect(groups.map((g) => [g.task, g.prompt])).toEqual([
      ["Bump", "Bump\none"],
      ["Bump", "Bump\ntwo"],
    ]);
  });

  it("groups a held schedule by the task and repeat it is held at, and shows them in the head even when it is alone there", () => {
    const changed = schedule({ id: "a", prompt: "Triage", when: { every: "weekday", hour: 8, minute: 0 } });
    const groups = groupsOf([changed, schedule({ id: "b", prompt: "Triage" })], projects, new Map([["a", schedule({})]]));
    expect(groups.map((g) => [g.task, g.prompt, g.repeat, g.schedules])).toEqual([
      ["Bump the deps", "Bump the deps", "every day · 1 project", [changed]],
      ["Triage", "Triage", "every day · 1 project", [schedule({ id: "b", prompt: "Triage" })]],
    ]);
  });

  it("counts a project once however many of its schedules share the group, and never one that was removed", () => {
    expect(groupsOf([schedule({ id: "a" }), schedule({ id: "b" }), schedule({ id: "c", project: "gone" })], projects)[0].repeat).toBe("every day · 1 project");
    expect(groupsOf([schedule({ project: "gone" })], projects)[0].repeat).toBe("every day");
  });
});

describe("namesOf", () => {
  it("names a schedule by its task, and adds its project and time when another schedule has the same task", () => {
    const names = namesOf([schedule({ id: "a" }), schedule({ id: "b", project: "p2" }), schedule({ id: "c", project: "gone" }), schedule({ id: "d", prompt: "Triage" })], projects);
    expect([...names]).toEqual([
      ["a", "Bump the deps · foundry · Every day at 08:00"],
      ["b", "Bump the deps · mypick · Every day at 08:00"],
      ["c", "Bump the deps · project removed · Every day at 08:00"],
      ["d", "Triage"],
    ]);
  });
});

describe("the last and next run of a row", () => {
  const now = Date.UTC(2026, 11, 10, 4, 20);

  it("says today for a run on the schedule's own day, and the date for any other", () => {
    expect(lastText(schedule({ fired: Date.UTC(2026, 11, 9, 22) }), now)).toBe("fired today 08:00");
    expect(lastText(schedule({ fired: Date.UTC(2026, 11, 8, 22) }), now)).toBe("fired Wed 9 Dec 08:00");
    expect(lastText(schedule({}), now)).toBe("never fired");
    expect(nextText(schedule({ next: Date.UTC(2026, 11, 10, 22) }), now)).toBe("next Fri 11 Dec 08:00");
    expect(nextText(schedule({ next: Date.UTC(2026, 11, 10, 5) }), now)).toBe("next today 15:00");
    expect(nextText(schedule({}), now)).toBe("—");
  });

  it("reads the day in the schedule's zone, not the browser's", () => {
    expect(lastText(schedule({ zone: "America/New_York", fired: Date.UTC(2026, 11, 9, 13) }), now)).toBe("fired today 08:00");
  });
});
