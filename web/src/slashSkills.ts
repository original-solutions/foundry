import { useEffect, useState, type KeyboardEvent, type RefObject } from "react";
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

export function useSkillSuggest({
  id,
  task,
  setTask,
  settings,
  box,
}: {
  id: string;
  task: string;
  setTask: (value: string) => void;
  settings?: SharedSettings;
  box: RefObject<HTMLTextAreaElement | null>;
}) {
  const [pick, setPick] = useState({ task: "", at: 0, hidden: false });
  const matches = pick.task === task && pick.hidden ? [] : skillMatches(task, Object.values(settings?.skills ?? {}), settings?.stamps);
  const at = pick.task === task ? Math.min(pick.at, matches.length - 1) : 0;
  const optionId = (n: number) => `${id}-skill-${n}`;
  const active = matches.length > 0 ? optionId(at) : undefined;
  const complete = (name: string) => {
    setTask(skillCommand(name));
    box.current?.focus();
  };
  const dismiss = () => {
    if (matches.length === 0) return false;
    setPick({ task, at, hidden: true });
    return true;
  };
  const suggesting = (e: KeyboardEvent<HTMLTextAreaElement>): boolean => {
    if (matches.length === 0 || e.nativeEvent.isComposing) return false;
    const plain = !e.shiftKey && !e.altKey && !e.metaKey && !e.ctrlKey;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") setPick({ task, at: (at + (e.key === "ArrowDown" ? 1 : matches.length - 1)) % matches.length, hidden: false });
    else if ((e.key === "Tab" || e.key === "Enter") && plain) complete(matches[at]!.name);
    else if (e.key === "Escape") dismiss();
    else return false;
    e.preventDefault();
    return true;
  };
  useEffect(() => {
    if (active) document.getElementById(active)?.scrollIntoView?.({ block: "nearest" });
  }, [active]);
  return { matches, at, active, optionId, complete, dismiss, suggesting };
}
