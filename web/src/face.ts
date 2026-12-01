import { createContext } from "react";
import type { Project } from "./api";

export interface Face {
  letters: string;
  hue: number;
}

export const HUES = [130, 330, 195, 265, 100, 355];

export function letters(name: string): string {
  const words = name.split(/[^\p{L}\p{N}]+|(?<=\p{Ll})(?=\p{Lu})/u).filter(Boolean);
  const text = words.length >= 2 ? `${[...words[0]][0]}${[...words[1]][0]}` : [...(words[0] ?? "")].slice(0, 2).join("");
  return text ? text.toUpperCase() : "?";
}

function hash(text: string): number {
  let h = 2166136261;
  for (const c of text) h = Math.imul(h ^ c.codePointAt(0)!, 16777619);
  return h >>> 0;
}

export function faces(projects: Project[]): Map<string, Face> {
  const out = new Map<string, Face>();
  let taken = new Set<number>();
  for (const p of projects) {
    if (taken.size === HUES.length) taken = new Set();
    let at = hash(p.id) % HUES.length;
    while (taken.has(at)) at = (at + 1) % HUES.length;
    taken.add(at);
    out.set(p.name, { letters: letters(p.name), hue: HUES[at] });
  }
  return out;
}

export function faceOf(name: string, listed?: Map<string, Face>): Face {
  return listed?.get(name) ?? { letters: letters(name), hue: HUES[hash(name) % HUES.length] };
}

export const Faces = createContext<Map<string, Face> | undefined>(undefined);
