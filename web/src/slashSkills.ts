import { useEffect, useState, type KeyboardEvent, type RefObject } from "react";
import type { MachineHeld } from "./api";
import type { HubSkill } from "./generated/wire";

const TYPING = /^\/([a-z0-9-]*)$/i;
const NAMED = /^\/([a-z0-9-]+)(\s|$)/;

type Stamp = { seq: number; by: string };

export function newerStamp(a: Stamp, b: Stamp): boolean {
  return a.seq > b.seq || (a.seq === b.seq && a.by < b.by);
}

export function hubSkills(held: Record<string, MachineHeld>): HubSkill[] {
  const byName = new Map<string, HubSkill>();
  for (const id of Object.keys(held).sort()) {
    for (const s of held[id]?.hub ?? []) {
      const have = byName.get(s.name);
      if (!have) byName.set(s.name, s);
      else if (have.description === "" && s.description !== "") byName.set(s.name, s);
    }
  }
  return [...byName.values()];
}

export function namedSkill(prompt: string, hub: HubSkill[]): string | undefined {
  const name = NAMED.exec(prompt)?.[1];
  return name !== undefined && hub.some((s) => s.name === name) ? name : undefined;
}

export function hubOf(held: Record<string, MachineHeld>, machine: string | undefined, me: string | undefined): HubSkill[] | undefined {
  if (machine === "choose") return undefined;
  const id = machine === undefined || machine === "vims" ? me : machine;
  return id === undefined ? undefined : (held[id]?.hub ?? []);
}

export function skillMatches(task: string, hub: HubSkill[]): HubSkill[] {
  const typed = TYPING.exec(task)?.[1]?.toLowerCase();
  if (typed === undefined) return [];
  const byName = new Map<string, HubSkill>();
  for (const s of hub) if (s.name.includes(typed) && !byName.has(s.name)) byName.set(s.name, s);
  const rank = (s: HubSkill) => (s.name.startsWith(typed) ? 0 : 1);
  return [...byName.values()].sort((a, b) => rank(a) - rank(b) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

export function skillCommand(name: string): string {
  return `/${name} `;
}

export function useSkillSuggest({
  id,
  task,
  setTask,
  hub,
  box,
}: {
  id: string;
  task: string;
  setTask: (value: string) => void;
  hub: HubSkill[];
  box: RefObject<HTMLTextAreaElement | null>;
}) {
  const [pick, setPick] = useState({ task: "", at: 0, hidden: false });
  const matches = pick.task === task && pick.hidden ? [] : skillMatches(task, hub);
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
