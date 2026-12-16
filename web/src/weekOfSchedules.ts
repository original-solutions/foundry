import type { When } from "./api";
import { days, firstLine, slotText, type Day, type ListedSchedule } from "./scheduleApi";

export interface WeekMark {
  minute: number;
  share: number;
  at: string;
  zone: string;
  ids: string[];
  running: number;
  next: boolean;
  title: string;
}

export interface WeekDay {
  day: Day;
  label: string;
  marks: WeekMark[];
}

export interface Week {
  days: WeekDay[];
  empty: boolean;
  runs: number;
  paused: number;
  zones: string[];
  busiest?: { text: string; count: number };
  next?: { id: string; text: string };
}

const MINUTES_A_DAY = 24 * 60;
const weekdays: Day[] = ["mon", "tue", "wed", "thu", "fri"];

function daysOf(when: When): Day[] {
  switch (when.every) {
    case "day":
      return days.map((d) => d.day);
    case "weekday":
      return weekdays;
    case "week":
      return [when.day];
  }
}

const twoDigits = (n: number) => String(n).padStart(2, "0");

function dayIn(ms: number, zone: string): Day | undefined {
  let short: string;
  try {
    short = new Intl.DateTimeFormat("en-US", { timeZone: zone, weekday: "short" }).format(ms);
  } catch {
    return undefined;
  }
  return days.find((d) => d.label === short)?.day;
}

export function weekOf(schedules: ListedSchedule[], projects: { id: string }[]): Week {
  const listed = schedules.filter((s) => projects.some((p) => p.id === s.project));
  const soonest = listed.filter((s) => !s.paused && s.next !== null).sort((a, b) => a.next! - b.next!)[0];
  const nextDay = soonest && dayIn(soonest.next!, soonest.zone);
  const week: WeekDay[] = days.map(({ day, label }) => {
    const marks = new Map<string, WeekMark & { names: string[] }>();
    for (const s of listed) {
      if (!daysOf(s.when).includes(day)) continue;
      const minute = s.when.hour * 60 + s.when.minute;
      const at = `${twoDigits(s.when.hour)}:${twoDigits(s.when.minute)}`;
      const key = `${minute} ${s.zone}`;
      const mark = marks.get(key) ?? { minute, share: minute / MINUTES_A_DAY, at, zone: s.zone, ids: [], running: 0, next: false, title: "", names: [] };
      mark.ids.push(s.id);
      mark.names.push(s.paused ? `${firstLine(s.prompt)} (paused)` : firstLine(s.prompt));
      if (!s.paused) mark.running += 1;
      if (soonest?.id === s.id && nextDay === day) mark.next = true;
      marks.set(key, mark);
    }
    const sorted = [...marks.values()].sort((a, b) => a.minute - b.minute || a.zone.localeCompare(b.zone));
    return {
      day,
      label,
      marks: sorted.map(({ names, ...mark }) => ({
        ...mark,
        title: [`${label} ${mark.at}${names.length > 1 ? ` · ${names.length} schedules` : ""}`, ...names].join("\n"),
      })),
    };
  });
  let busiest: Week["busiest"];
  for (const d of week) {
    for (const m of d.marks) {
      if (m.running >= 2 && m.running > (busiest?.count ?? 0)) busiest = { text: `${d.label} ${m.at}`, count: m.running };
    }
  }
  return {
    days: week,
    empty: listed.length === 0,
    runs: listed.filter((s) => !s.paused).reduce((sum, s) => sum + daysOf(s.when).length, 0),
    paused: listed.filter((s) => s.paused).length,
    zones: [...new Set(listed.map((s) => s.zone))].sort(),
    busiest,
    next: soonest && { id: soonest.id, text: slotText(soonest.next!, soonest.zone) },
  };
}

const QUARTER = 15;

export function weekAt(day: Day, share: number): Extract<When, { every: "week" }> {
  const quarters = Math.round((Math.min(Math.max(share, 0), 1) * MINUTES_A_DAY) / QUARTER);
  const minute = Math.min(quarters * QUARTER, MINUTES_A_DAY - QUARTER);
  return { every: "week", day, hour: Math.floor(minute / 60), minute: minute % 60 };
}
