import { get, post, refused, type Schedule, type When } from "./api";

/** A schedule as `GET /api/schedules` lists it: with its next run, `null` when it is paused or its project is gone. */
export type ListedSchedule = Schedule & { next: number | null };

/** What a create sends. The daemon arms it, and makes the name safe for a branch. */
export interface NewSchedule {
  project: string;
  base: string;
  name: string;
  model: string;
  prompt: string;
  when: When;
  zone: string;
}

/** Every schedule in this machine's copy of the settings, in the order the daemon gives them. */
export async function listSchedules(): Promise<ListedSchedule[]> {
  const json = await get("/api/schedules");
  return Array.isArray(json.schedules) ? (json.schedules as ListedSchedule[]) : [];
}

/** Makes a schedule through the daemon, which sends it to the acting coordinator; its id and its first run. */
export async function createSchedule(schedule: NewSchedule): Promise<{ id: string; next: number | null }> {
  const { status, json } = await post("/api/schedules", schedule);
  if (status !== 201) throw refused(status, json);
  return { id: String(json.id), next: typeof json.next === "number" ? json.next : null };
}

/** Pauses a schedule, or resumes it, which skips the slots that passed while it was paused. */
export async function pauseSchedule(id: string, paused: boolean): Promise<void> {
  const { status, json } = await post(`/api/schedules/${encodeURIComponent(id)}/pause`, { paused });
  if (status !== 204) throw refused(status, json);
}

/** Removes a schedule from the fleet, for good. */
export async function removeSchedule(id: string): Promise<void> {
  const { status, json } = await post(`/api/schedules/${encodeURIComponent(id)}/remove`);
  if (status !== 204) throw refused(status, json);
}

/** The days a weekly schedule runs on, Monday first, as `When` names them and as they are shown. */
export const days: { day: Extract<When, { every: "week" }>["day"]; label: string }[] = [
  { day: "mon", label: "Mon" },
  { day: "tue", label: "Tue" },
  { day: "wed", label: "Wed" },
  { day: "thu", label: "Thu" },
  { day: "fri", label: "Fri" },
  { day: "sat", label: "Sat" },
  { day: "sun", label: "Sun" },
];

const twoDigits = (n: number) => String(n).padStart(2, "0");

/** `when` in words: `Every day at 09:00`, `Weekdays at 09:00`, `Every week on Mon at 09:00`. */
export function whenText(when: When): string {
  const at = `${twoDigits(when.hour)}:${twoDigits(when.minute)}`;
  switch (when.every) {
    case "day":
      return `Every day at ${at}`;
    case "weekday":
      return `Weekdays at ${at}`;
    case "week":
      return `Every week on ${days.find((d) => d.day === when.day)?.label ?? when.day} at ${at}`;
  }
}

/** The zone this browser is in, as the IANA name a schedule carries. */
export const browserZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;

/** The pieces of `ms` in `zone`: weekday, day, month, hour and minute. */
function parts(ms: number, zone: string | undefined) {
  const format = new Intl.DateTimeFormat("en-US", { timeZone: zone, weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  return Object.fromEntries(format.formatToParts(ms).map((p) => [p.type, p.value]));
}

/**
 * An instant as `Tue 1 Dec, 09:00`, in `zone`: the schedule's own, so it reads beside the zone it
 * is shown with. A zone this browser does not know is shown in the browser's own.
 */
export function slotText(ms: number, zone: string): string {
  let p: Record<string, string>;
  try {
    p = parts(ms, zone);
  } catch {
    p = parts(ms, undefined);
  }
  return `${p.weekday} ${p.day} ${p.month}, ${p.hour}:${p.minute}`;
}

/** The first line of a prompt that is not blank, trimmed: what a schedule is known by in a list. */
export function firstLine(prompt: string): string {
  return (prompt.split("\n").find((l) => l.trim() !== "") ?? "").trim();
}
