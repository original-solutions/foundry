import { highlight, type Piece, type Span } from "./highlight";
import type { Destination, Facet } from "./jump";

export function typed(query: string): string[] {
  return query.toLowerCase().split(/[\s/]+/).filter(Boolean);
}

function lowered(text: string): { lower: string; origin: Span[] } {
  const origin: Span[] = [];
  let at = 0;
  for (const char of text) {
    const span: Span = [at, at + char.length];
    for (let unit = 0; unit < char.toLowerCase().length; unit++) origin.push(span);
    at = span[1];
  }
  return { lower: text.toLowerCase(), origin };
}

export function marks(text: string, words: string[]): Piece[] {
  if (text === "") return [{ text, hit: false }];
  const { lower, origin } = lowered(text);
  return highlight(text, words, (word) => {
    const spans: Span[] = [];
    for (let at = lower.indexOf(word); at >= 0; at = lower.indexOf(word, at + 1)) {
      spans.push([origin[at][0], origin[at + word.length - 1][1]]);
    }
    return spans;
  });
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
  const { lower, origin } = lowered(value);
  const first = Math.min(...words.filter(Boolean).map((word) => lower.indexOf(word)).filter((i) => i >= 0));
  const at = origin.at(first)?.[0] ?? 0;
  return at > LEAD ? `…${value.slice(value.lastIndexOf(" ", at) + 1)}` : value;
}
