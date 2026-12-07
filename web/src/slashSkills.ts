import type { Skill } from "./api";

const PLUGIN = "foundry";
const TYPING = /^\/(?:foundry:)?([a-z0-9-]*)$/i;

export function skillMatches(task: string, skills: Skill[]): Skill[] {
  const typed = TYPING.exec(task)?.[1]?.toLowerCase();
  if (typed === undefined) return [];
  const byName = new Map<string, Skill>();
  for (const s of skills) if (s.name.includes(typed) && !byName.has(s.name)) byName.set(s.name, s);
  const rank = (s: Skill) => (s.name.startsWith(typed) ? 0 : 1);
  return [...byName.values()].sort((a, b) => rank(a) - rank(b) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

export function skillCommand(name: string): string {
  return `/${PLUGIN}:${name} `;
}
