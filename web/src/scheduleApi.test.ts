import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, type Schedule } from "./api";
import { createSchedule, firstLine, listSchedules, pauseSchedule, removeSchedule, slotText, whenText } from "./scheduleApi";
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

/** 2026-12-01 09:00 in Brisbane, which keeps UTC+10 all year. */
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
