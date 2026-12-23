import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, type Schedule } from "./api";
import { safeBranch } from "./branch";
import { clockOf, createSchedule, firstLine, listSchedules, pauseSchedule, removeSchedule, scheduleRuns, scheduleStem, slotText, whenOf, whenText } from "./scheduleApi";
import { json, mockFetch } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const schedule: Schedule = {
  id: "s1",
  project: "p1",
  base: "",
  name: "nightly-deps",
  model: "opus",
  prompt: "Bump the deps",
  when: { every: "weekday", hour: 9, minute: 0 },
  zone: "Australia/Brisbane",
  paused: false,
  armed: 1,
  fired: null,
};

const TUE_9AM_BRISBANE = Date.UTC(2026, 10, 30, 23, 0);

describe("schedule calls", () => {
  it("lists the schedules as GET /api/schedules answers them, in its order", async () => {
    const calls = mockFetch(json(200, { schedules: [{ ...schedule, next: 5 }, { ...schedule, id: "s2", next: null }] }));
    expect(await listSchedules()).toEqual([
      { ...schedule, next: 5 },
      { ...schedule, id: "s2", next: null },
    ]);
    expect(calls).toEqual([{ url: "/api/schedules", method: "GET", body: undefined }]);
  });

  it("creates a schedule with POST /api/schedules and gives back its id and next run", async () => {
    const calls = mockFetch(json(201, { id: "s9", next: TUE_9AM_BRISBANE }));
    const sent = { project: "p1", base: "main", name: "nightly deps", model: "opus", prompt: "Bump the deps", when: { every: "day" as const, hour: 9, minute: 0 }, zone: "Australia/Brisbane" };
    expect(await createSchedule(sent)).toEqual({ id: "s9", next: TUE_9AM_BRISBANE });
    expect(calls).toEqual([{ url: "/api/schedules", method: "POST", body: sent }]);
  });

  it("gives a refused create as an ApiError with the daemon's words", async () => {
    mockFetch(json(409, { error: 'a schedule named "nightly-deps" already exists in this project' }));
    const refused = createSchedule({ project: "p1", base: "", name: "nightly deps", model: "opus", prompt: "x", when: { every: "day", hour: 9, minute: 0 }, zone: "UTC" });
    await expect(refused).rejects.toBeInstanceOf(ApiError);
    await expect(refused).rejects.toThrow('a schedule named "nightly-deps" already exists in this project');
  });

  it("pauses and resumes with POST /api/schedules/{id}/pause", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await pauseSchedule("s1", true);
    await pauseSchedule("s1", false);
    expect(calls).toEqual([
      { url: "/api/schedules/s1/pause", method: "POST", body: { paused: true } },
      { url: "/api/schedules/s1/pause", method: "POST", body: { paused: false } },
    ]);
  });

  it("removes with POST /api/schedules/{id}/remove", async () => {
    const calls = mockFetch(new Response(null, { status: 204 }));
    await removeSchedule("s1");
    expect(calls).toEqual([{ url: "/api/schedules/s1/remove", method: "POST", body: undefined }]);
  });

  it("gives a refused pause or remove as the daemon's words", async () => {
    mockFetch(json(404, { error: "no schedule s1" }), json(409, { error: "not held" }));
    await expect(pauseSchedule("s1", true)).rejects.toThrow("no schedule s1");
    await expect(removeSchedule("s1")).rejects.toThrow("not held");
  });
});

describe("schedule words", () => {
  it("writes an hour and a minute as a 24-hour clock, two digits each", () => {
    expect(clockOf(9, 0)).toBe("09:00");
    expect(clockOf(14, 15)).toBe("14:15");
    expect(clockOf(0, 5)).toBe("00:05");
  });

  it("says each preset in words, with its time on a 24-hour clock", () => {
    expect(whenText({ every: "day", hour: 9, minute: 0 })).toBe("Every day at 09:00");
    expect(whenText({ every: "weekday", hour: 17, minute: 5 })).toBe("Weekdays at 17:05");
    expect(whenText({ every: "week", day: "mon", hour: 0, minute: 30 })).toBe("Every week on Mon at 00:30");
    expect(whenText({ every: "week", day: "sun", hour: 23, minute: 59 })).toBe("Every week on Sun at 23:59");
  });

  it("says an instant as its day and time in the zone given", () => {
    expect(slotText(TUE_9AM_BRISBANE, "Australia/Brisbane")).toBe("Tue 1 Dec, 09:00");
    expect(slotText(TUE_9AM_BRISBANE, "UTC")).toBe("Mon 30 Nov, 23:00");
  });

  it("says an instant in the browser's own zone when the zone given is one it does not know", () => {
    expect(slotText(TUE_9AM_BRISBANE, "Nowhere/Atlantis")).toBe(slotText(TUE_9AM_BRISBANE, Intl.DateTimeFormat().resolvedOptions().timeZone));
  });

  it("names a schedule by its prompt's first line that is not blank", () => {
    expect(firstLine("\n  Bump the deps  \nand run the tests")).toBe("Bump the deps");
    expect(firstLine("one")).toBe("one");
  });
});

describe("schedule fields", () => {
  it("reads a Repeat, a time and a day as a When, with a day only on Every week", () => {
    expect(whenOf("day", "09:00", "mon")).toEqual({ every: "day", hour: 9, minute: 0 });
    expect(whenOf("weekday", "17:05", "fri")).toEqual({ every: "weekday", hour: 17, minute: 5 });
    expect(whenOf("week", "23:59", "sun")).toEqual({ every: "week", day: "sun", hour: 23, minute: 59 });
  });

  it("reads a time a browser gives with seconds, and nothing from a time with more after it", () => {
    expect(whenOf("day", "09:00:30", "mon")).toEqual({ every: "day", hour: 9, minute: 0 });
    expect(whenOf("day", "09:00x", "mon")).toBeUndefined();
  });

  it("reads no When from a blank time or one that is not a time", () => {
    expect(whenOf("day", "", "mon")).toBeUndefined();
    expect(whenOf("day", "9am", "mon")).toBeUndefined();
    expect(whenOf("day", "24:00", "mon")).toBeUndefined();
    expect(whenOf("day", "12:60", "mon")).toBeUndefined();
  });

  const bytes = (name: string) => new TextEncoder().encode(safeBranch(name)).length;

  it("keeps a name whose branch fits the daemon's 40 bytes as it is", () => {
    expect(scheduleStem("bump the deps")).toBe("bump the deps");
    expect(scheduleStem("")).toBe("");
  });

  it("drops words from the end of a name until its branch is 40 bytes at most, as the daemon counts them", () => {
    expect(scheduleStem("проверяй размер базы данных каждый")).toBe("проверяй размер базы");
    expect(bytes("проверяй размер базы")).toBeLessThanOrEqual(40);
  });

  it("keeps a name whose branch is exactly 40 bytes, and cuts one of 41", () => {
    expect(scheduleStem("a".repeat(40))).toBe("a".repeat(40));
    expect(scheduleStem("д".repeat(20))).toBe("д".repeat(20));
    expect(scheduleStem("д".repeat(20) + "a")).toBe("д".repeat(20));
    expect(scheduleStem("a".repeat(41))).toBe("a".repeat(40));
  });

  it("cuts a single word that is still over 40 bytes by characters", () => {
    const stem = scheduleStem("検証".repeat(10));
    expect(stem).toBe("検証".repeat(6) + "検");
    expect(bytes(stem)).toBeLessThanOrEqual(40);
  });
});

describe("unattended work", () => {
  it("reads a schedule's runs from GET /api/schedules/{id}/runs, in the route's order", async () => {
    const slots = [
      { slot: 2, end: "not_started", events: [{ writer: "m1", writer_name: "mac", at: 3, event: { event: "fired", name: "nightly" } }], transcript: "kept" },
      { slot: 1, end: "running", events: [] },
    ];
    const calls = mockFetch(json(200, { slots }));
    expect(await scheduleRuns("s/1")).toEqual(slots);
    expect(calls).toEqual([{ url: "/api/schedules/s%2F1/runs", method: "GET", body: undefined }]);
  });

  it("gives back the daemon's reason when the runs cannot be read", async () => {
    mockFetch(json(500, { error: "the trail is unreadable" }));
    await expect(scheduleRuns("s1")).rejects.toThrow("the trail is unreadable");
  });
});
