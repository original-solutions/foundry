import type { Destination, Facet } from "./jump";

export interface Piece {
  text: string;
  hit: boolean;
}

export function typed(query: string): string[] {
  return query.toLowerCase().split(/[\s/]+/).filter(Boolean);
}

export function marks(text: string, words: string[]): Piece[] {
  const lower = text.toLowerCase();
  const spans: [number, number][] = [];
  for (const word of words) {
    for (let at = lower.indexOf(word); at >= 0; at = lower.indexOf(word, at + 1)) spans.push([at, at + word.length]);
  }
  spans.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const [start, end] of spans) {
    const last = merged.at(-1);
    if (last && start <= last[1]) last[1] = Math.max(last[1], end);
    else merged.push([start, end]);
  }
  const pieces: Piece[] = [];
  let from = 0;
  for (const [start, end] of merged) {
    if (start > from) pieces.push({ text: text.slice(from, start), hit: false });
    pieces.push({ text: text.slice(start, end), hit: true });
    from = end;
  }
  if (from < text.length || pieces.length === 0) pieces.push({ text: text.slice(from), hit: false });
  return pieces;
}

function shown(d: Destination): string {
  if (d.kind === "terminal") return `${d.title} ${d.path} ${d.subtitle ?? ""} ${d.label}`;
  if (d.kind === "settled") return `${d.title} ${d.subtitle}${d.unreachable ? " unreachable" : ""}`;
  return d.title;
}

export function because(d: Destination, words: string[]): Facet[] {
  if (!("facets" in d)) return [];
  const seen = shown(d).toLowerCase();
  const named: Facet[] = [];
  for (const word of words) {
    if (seen.includes(word)) continue;
    const facet = d.facets.find((f) => f.value.toLowerCase().includes(word));
    if (facet && !named.includes(facet)) named.push(facet);
  }
  return named;
}

export function hides(d: Destination, words: string[]): boolean {
  return because(d, words).some((f) => f.name !== "machine");
}

const LEAD = 24;

export function clip(value: string, words: string[]): string {
  const lower = value.toLowerCase();
  const at = Math.min(...words.map((word) => lower.indexOf(word)).filter((i) => i >= 0));
  return Number.isFinite(at) && at > LEAD ? `…${value.slice(value.lastIndexOf(" ", at) + 1)}` : value;
}
