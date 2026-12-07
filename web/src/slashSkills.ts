import type { SharedSettings, Skill } from "./api";

const PLUGIN = "foundry";
const TYPING = /^\/(?:foundry:)?([a-z0-9-]*)$/i;

type Stamp = { seq: number; by: string };

export function newerStamp(a: Stamp, b: Stamp): boolean {
  return a.seq > b.seq || (a.seq === b.seq && a.by < b.by);
}

export function skillMatches(task: string, skills: Skill[], stamps: SharedSettings["stamps"] = {}): Skill[] {
  const typed = TYPING.exec(task)?.[1]?.toLowerCase();
  if (typed === undefined) return [];
  const stampOf = (s: Skill) => stamps[`skill:${s.id}`] ?? { seq: -1, by: "" };
  const byName = new Map<string, Skill>();
  for (const s of skills) {
    const held = byName.get(s.name);
    if (s.name.includes(typed) && (!held || newerStamp(stampOf(s), stampOf(held)))) byName.set(s.name, s);
  }
  const rank = (s: Skill) => (s.name.startsWith(typed) ? 0 : 1);
  return [...byName.values()].sort((a, b) => rank(a) - rank(b) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

export function skillCommand(name: string): string {
  return `/${PLUGIN}:${name} `;
}
