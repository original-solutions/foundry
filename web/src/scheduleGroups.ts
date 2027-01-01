import { firstLine, repeatText, slotText, whenText, type ListedSchedule } from "./scheduleApi";

interface Named {
  id: string;
  name: string;
}

export interface ScheduleGroup {
  key: string;
  task: string;
  prompt: string;
  repeat: string;
  schedules: ListedSchedule[];
}

export type GroupedBy = Pick<ListedSchedule, "prompt" | "when">;

export function groupsOf(schedules: ListedSchedule[], projects: Named[], held: ReadonlyMap<string, GroupedBy> = new Map()): ScheduleGroup[] {
  const byTask = new Map<string, GroupedBy & { members: ListedSchedule[] }>();
  for (const s of schedules) {
    const { prompt, when } = held.get(s.id) ?? s;
    const key = JSON.stringify([prompt, repeatText(when)]);
    byTask.set(key, { prompt, when, members: [...(byTask.get(key)?.members ?? []), s] });
  }
  return [...byTask].map(([key, { prompt, when, members }]) => {
    const count = projects.filter((p) => members.some((s) => s.project === p.id)).length;
    const every = repeatText(when);
    return { key, task: firstLine(prompt), prompt, repeat: count === 0 ? every : `${every} · ${projectCount(count)}`, schedules: members };
  });
}

const projectCount = (n: number) => (n === 1 ? "1 project" : `${n} projects`);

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
