import type { When } from "./api";
import { days, firstLine, slotText, whenText, type ListedSchedule } from "./scheduleApi";

interface Named {
  id: string;
  name: string;
}

export interface ScheduleGroup {
  key: string;
  task: string;
  prompt: string;
  every: string;
  projects: number;
  repeat: string;
  schedules: ListedSchedule[];
}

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

export function groupsOf(schedules: ListedSchedule[], projects: Named[]): ScheduleGroup[] {
  const byTask = new Map<string, ListedSchedule[]>();
  for (const s of schedules) {
    const key = JSON.stringify([s.prompt, repeatText(s.when)]);
    byTask.set(key, [...(byTask.get(key) ?? []), s]);
  }
  return [...byTask].map(([key, members]) => {
    const [{ prompt, when }] = members;
    const count = projects.filter((p) => members.some((s) => s.project === p.id)).length;
    const every = repeatText(when);
    return { key, task: firstLine(prompt), prompt, every, projects: count, repeat: count === 0 ? every : `${every} · ${projectCount(count)}`, schedules: members };
  });
}

export const projectCount = (n: number) => (n === 1 ? "1 project" : `${n} projects`);

export function namesOf(schedules: ListedSchedule[], projects: Named[]): Map<string, string> {
  const tasks = schedules.map((s) => firstLine(s.prompt));
  return new Map(
    schedules.map((s, at) => {
      const alone = tasks.filter((task) => task === tasks[at]).length === 1;
      const project = projects.find((p) => p.id === s.project)?.name ?? "project removed";
      return [s.id, alone ? tasks[at] : `${tasks[at]} · ${project} · ${whenText(s.when)}`];
    }),
  );
}

function dayAndTime(ms: number, zone: string, now: number, at = " "): string {
  const [day, time] = slotText(ms, zone).split(", ");
  return `${day === slotText(now, zone).split(", ")[0] ? "today" : day}${at}${time}`;
}

export const lastText = (s: ListedSchedule, now: number, at?: string) => (s.fired === null ? "never fired" : `fired ${dayAndTime(s.fired, s.zone, now, at)}`);

export const nextText = (s: ListedSchedule, now: number) => (s.next === null ? "—" : `next ${dayAndTime(s.next, s.zone, now)}`);

export const sentence = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);
