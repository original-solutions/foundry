import { clockOf, type ListedSchedule } from "./scheduleApi";
import { daysOf } from "./weekOfSchedules";

export type MarkState = "fired" | "missed" | "due";

export interface TodayMark {
  at: number;
  share: number;
  clock: string;
  state: MarkState;
  runs: { id: string; project: string }[];
  label: string;
}

export interface TodayNext {
  at: number;
  ids: string[];
  project: string | undefined;
  day: string;
  clock: string;
  share: number | undefined;
  until: string;
  text: string;
}

export interface Today {
  day: string;
  clock: string;
  share: number;
  marks: TodayMark[];
  next: TodayNext | undefined;
}

const MINUTE = 60_000;
const DAY = 86_400_000;
const MINUTES_A_DAY = 1440;

const weekdays = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"] as const;

const formats = new Map<string, Intl.DateTimeFormat>();

function wallMs(ms: number, zone: string): number {
  let format = formats.get(zone);
  if (!format) {
    format = new Intl.DateTimeFormat("en-US", { timeZone: zone, year: "numeric", month: "numeric", day: "numeric", hour: "numeric", minute: "numeric", hourCycle: "h23" });
    formats.set(zone, format);
  }
  const part = Object.fromEntries(format.formatToParts(ms).map((p) => [p.type, Number(p.value)]));
  return Date.UTC(part.year, part.month - 1, part.day, part.hour, part.minute);
}

const offsetAt = (ms: number, zone: string) => wallMs(ms, zone) - Math.floor(ms / MINUTE) * MINUTE;

function instantOf(wall: number, zone: string): number {
  const before = offsetAt(wall - DAY, zone);
  const after = offsetAt(wall + DAY, zone);
  if (offsetAt(wall - before, zone) === before) return wall - before;
  if (offsetAt(wall - after, zone) === after) return wall - after;
  return wall - before;
}

function known(zone: string): boolean {
  try {
    wallMs(0, zone);
    return true;
  } catch {
    return false;
  }
}

const midnight = (wall: number) => Math.floor(wall / DAY) * DAY;

function slotsBetween(s: ListedSchedule, from: number, to: number): number[] {
  if (!known(s.zone)) return s.next !== null && s.next >= from && s.next < to ? [s.next] : [];
  const runsOn = daysOf(s.when);
  const slots: number[] = [];
  for (let date = midnight(wallMs(from, s.zone)) - DAY; date <= wallMs(to, s.zone); date += DAY) {
    if (!runsOn.includes(weekdays[new Date(date).getUTCDay()])) continue;
    const at = instantOf(date + (s.when.hour * 60 + s.when.minute) * MINUTE, s.zone);
    if (at >= from && at < to) slots.push(at);
  }
  return slots;
}

const clock = (wall: number) => clockOf(new Date(wall).getUTCHours(), new Date(wall).getUTCMinutes());
const shareOf = (wall: number) => (wall - midnight(wall)) / MINUTE / MINUTES_A_DAY;

const dayFormat = new Intl.DateTimeFormat("en-US", { timeZone: "UTC", weekday: "short", day: "numeric", month: "short" });

function dayText(wall: number): string {
  const part = Object.fromEntries(dayFormat.formatToParts(wall).map((p) => [p.type, p.value]));
  return `${part.weekday} ${part.day} ${part.month}`;
}

function untilText(ms: number): string {
  const minutes = Math.floor(ms / MINUTE);
  if (minutes < 1) return "now";
  const hours = Math.floor(minutes / 60);
  const two = (big: number, unit: string, small: number, under: string) => (small === 0 ? `in ${big}${unit}` : `in ${big}${unit} ${small}${under}`);
  if (hours >= 24) return two(Math.floor(hours / 24), "d", hours % 24, "h");
  return hours > 0 ? two(hours, "h", minutes % 60, "m") : `in ${minutes}m`;
}

const stateWords: Record<MarkState, string> = { fired: "fired", missed: "not fired", due: "due" };
const FIRING = MINUTE;
const standing: MarkState[] = ["missed", "fired", "due"];

export function todayOf(schedules: ListedSchedule[], projects: { id: string; name: string }[], now: number, zone: string): Today {
  const listed = schedules.flatMap((s) => {
    const project = projects.find((p) => p.id === s.project);
    return project ? [{ s, project: project.name }] : [];
  });
  const wall = wallMs(now, zone);
  const from = instantOf(midnight(wall), zone);
  const to = instantOf(midnight(wall) + DAY, zone);

  const runs: { at: number; id: string; project: string; state: MarkState }[] = [];
  for (const { s, project } of listed) {
    if (s.fired !== null && s.fired >= from && s.fired < to) runs.push({ at: s.fired, id: s.id, project, state: "fired" });
    if (s.paused || s.next === null) continue;
    for (const at of slotsBetween(s, from, to)) {
      if (at > s.armed && at > (s.fired ?? 0)) runs.push({ at, id: s.id, project, state: at + FIRING > now ? "due" : "missed" });
    }
  }
  const byTime = new Map<number, typeof runs>();
  for (const run of runs) byTime.set(run.at, [...(byTime.get(run.at) ?? []), run]);
  const marks = [...byTime]
    .sort(([a], [b]) => a - b)
    .map(([at, together]): TodayMark => {
      const there = wallMs(at, zone);
      return {
        at,
        share: shareOf(there),
        clock: clock(there),
        state: standing.find((state) => together.some((run) => run.state === state)) ?? "due",
        runs: together.map(({ id, project }) => ({ id, project })),
        label: `${clock(there)} ${together.map((run) => `${run.project}, ${stateWords[run.state]}`).join("; ")}`,
      };
    });

  const waiting = listed.flatMap(({ s, project }) => {
    if (s.paused || s.next === null) return [];
    const at = s.next > now ? s.next : slotsBetween(s, now + 1, now + 9 * DAY)[0];
    return at === undefined ? [] : [{ at, id: s.id, project }];
  });
  return { day: dayText(wall), clock: clock(wall), share: shareOf(wall), marks, next: nextOf(waiting, now, wall, zone) };
}

function nextOf(waiting: { at: number; id: string; project: string }[], now: number, wall: number, zone: string): TodayNext | undefined {
  if (waiting.length === 0) return undefined;
  const at = Math.min(...waiting.map((run) => run.at));
  const together = waiting.filter((run) => run.at === at);
  const there = wallMs(at, zone);
  const away = (midnight(there) - midnight(wall)) / DAY;
  const day = away === 0 ? "today" : away === 1 ? "tomorrow" : away < 7 ? dayText(there).split(" ")[0] : dayText(there);
  const project = together.length === 1 ? together[0].project : undefined;
  const until = untilText(Math.floor(at / MINUTE) * MINUTE - Math.floor(now / MINUTE) * MINUTE);
  return { at, ids: together.map((run) => run.id), project, day, clock: clock(there), share: away === 0 ? shareOf(there) : undefined, until, text: `next: ${project ?? `${together.length} schedules`} ${day} ${clock(there)} · ${until}` };
}
