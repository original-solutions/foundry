import { get, post, refused, type Schedule, type When } from "./api";
import { safeBranch } from "./branch";
import { SCHEDULE_LIMIT_DEFAULT, SCHEDULE_LIMIT_MAX, SCHEDULE_LIMIT_MIN } from "./generated/limits";
import type { ScheduleAsk, ScheduleChange, ScheduleSlot, SlotEnd } from "./generated/rest";
import type { OnLimit } from "./generated/wire";

export type ListedSchedule = Schedule & { next: number | null };

export const schedulesKey = ["schedules"];

export interface NextRun {
  at: number;
  zone: string;
}

export type NewSchedule = ScheduleAsk;

export async function listSchedules(): Promise<ListedSchedule[]> {
  const json = await get("/api/schedules");
  return Array.isArray(json.schedules) ? (json.schedules as ListedSchedule[]) : [];
}

export async function createSchedule(schedule: NewSchedule): Promise<{ id: string; next: number | null }> {
  const { status, json } = await post("/api/schedules", schedule);
  if (status !== 201) throw refused(status, json);
  return { id: String(json.id), next: typeof json.next === "number" ? json.next : null };
}

export async function pauseSchedule(id: string, paused: boolean): Promise<void> {
  const { status, json } = await post(`/api/schedules/${encodeURIComponent(id)}/pause`, { paused });
  if (status !== 204) throw refused(status, json);
}

export async function changeSchedule(id: string, change: ScheduleChange): Promise<void> {
  const { status, json } = await post(`/api/schedules/${encodeURIComponent(id)}/change`, change);
  if (status !== 204) throw refused(status, json);
}

export async function removeSchedule(id: string): Promise<void> {
  const { status, json } = await post(`/api/schedules/${encodeURIComponent(id)}/remove`);
  if (status !== 204) throw refused(status, json);
}

export async function scheduleRuns(id: string): Promise<ScheduleSlot[]> {
  const json = await get(`/api/schedules/${encodeURIComponent(id)}/runs`);
  return Array.isArray(json.slots) ? (json.slots as ScheduleSlot[]) : [];
}

export interface Limit {
  minutes: number | undefined;
  then: OnLimit;
}

export const limitOf = (s: Pick<Schedule, "limit_minutes" | "on_limit">) => ({ minutes: s.limit_minutes ?? SCHEDULE_LIMIT_DEFAULT, then: s.on_limit ?? "stop" }) satisfies Limit;

export const minutesOf = (typed: string) => (/^\d+$/.test(typed) ? Number(typed) : undefined);

export const limitInRange = ({ minutes }: Limit) => minutes !== undefined && minutes >= SCHEDULE_LIMIT_MIN && minutes <= SCHEDULE_LIMIT_MAX;

export const runsUnasked = "A run does not ask before it edits a file or runs a command, and it has no sandbox.";

export const limitOutOfRange = `Stop after is ${SCHEDULE_LIMIT_MIN} to ${SCHEDULE_LIMIT_MAX} minutes.`;

export function limitChange(from: Limit, to: Limit): Pick<ScheduleChange, "limit_minutes" | "on_limit"> {
  return { ...(to.minutes === from.minutes ? {} : { limit_minutes: to.minutes }), ...(to.then === from.then ? {} : { on_limit: to.then }) };
}

export type Day = Extract<When, { every: "week" }>["day"];

export const days: { day: Day; label: string }[] = [
  { day: "mon", label: "Mon" },
  { day: "tue", label: "Tue" },
  { day: "wed", label: "Wed" },
  { day: "thu", label: "Thu" },
  { day: "fri", label: "Fri" },
  { day: "sat", label: "Sat" },
  { day: "sun", label: "Sun" },
];

const twoDigits = (n: number) => String(n).padStart(2, "0");

export const clockOf = (hour: number, minute: number) => `${twoDigits(hour)}:${twoDigits(minute)}`;

export function repeatText(when: When): string {
  switch (when.every) {
    case "day":
      return "every day";
    case "weekday":
      return "weekdays";
    case "week":
      return `every week on ${days.find((d) => d.day === when.day)?.label ?? when.day}`;
  }
}

export const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

export const whenText = (when: When) => `${sentence(repeatText(when))} at ${clockOf(when.hour, when.minute)}`;

export function whenOf(every: When["every"], time: string, day: Day): When | undefined {
  const at = /^(\d{2}):(\d{2})(?::\d{2})?$/.exec(time);
  if (!at) return undefined;
  const hour = Number(at[1]);
  const minute = Number(at[2]);
  if (hour > 23 || minute > 59) return undefined;
  return every === "week" ? { every, day, hour, minute } : { every, hour, minute };
}

export const STEM_AT_MOST = 40;

const branchBytes = (name: string) => new TextEncoder().encode(safeBranch(name)).length;

export function scheduleStem(name: string): string {
  let words = name.split(" ");
  while (words.length > 1 && branchBytes(words.join(" ")) > STEM_AT_MOST) words = words.slice(0, -1);
  let stem = words.join(" ");
  while (stem !== "" && branchBytes(stem) > STEM_AT_MOST) stem = Array.from(stem).slice(0, -1).join("");
  return stem;
}

export const browserZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;

function parts(ms: number, zone: string | undefined) {
  const format = new Intl.DateTimeFormat("en-US", { timeZone: zone, weekday: "short", year: "numeric", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  return Object.fromEntries(format.formatToParts(ms).map((p) => [p.type, p.value]));
}

function partsOr(ms: number, zone: string) {
  try {
    return parts(ms, zone);
  } catch {
    return parts(ms, undefined);
  }
}

const DAY = 86_400_000;

export function nextRunText({ at, zone }: NextRun, now: number): string {
  const run = partsOr(at, zone);
  const today = partsOr(now, zone);
  const dayOf = (p: Record<string, string>) => Date.parse(`${p.day} ${p.month} ${p.year} UTC`);
  const away = (dayOf(run) - dayOf(today)) / DAY;
  const day = away === 0 ? "today" : away === 1 ? "tomorrow" : run.weekday;
  return `next ${run.hour}:${run.minute} ${day}`;
}

export function nextOf(listed: ListedSchedule[] | undefined): NextRun | undefined {
  const waiting = (listed ?? []).flatMap((s) => (s.paused || s.next === null ? [] : [{ at: s.next, zone: s.zone }]));
  return waiting.sort((a, b) => a.at - b.at)[0];
}

export const endWords: Record<SlotEnd, string> = { not_started: "not started", place_failed: "placement failed", running: "still running", ended: "ended", archived: "archived" };

export function slotText(ms: number, zone: string): string {
  const p = partsOr(ms, zone);
  return `${p.weekday} ${p.day} ${p.month}, ${p.hour}:${p.minute}`;
}

export function firstLine(prompt: string): string {
  return (prompt.split("\n").find((l) => l.trim() !== "") ?? "").trim();
}
