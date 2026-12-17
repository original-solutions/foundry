export interface Part {
  text: string;
  hit: boolean;
}

export const wordsOf = (query: string) => query.split(/\s+/).filter((w) => w.length > 0);

const escape = (word: string) => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const pattern = (word: string, flags: string) => new RegExp(escape(word), flags);

export function finds(skill: { name: string; description: string }, words: string[]) {
  return words.every((w) => {
    const one = pattern(w, "iu");
    return one.test(skill.name) || one.test(skill.description);
  });
}

export function marks(text: string, words: string[]): Part[] {
  if (text.length === 0) return [];
  const spans: [number, number][] = [];
  for (const w of words) {
    for (const found of text.matchAll(pattern(w, "giu"))) spans.push([found.index, found.index + found[0].length]);
  }
  spans.sort((a, b) => a[0] - b[0]);
  const joined: [number, number][] = [];
  for (const [from, to] of spans) {
    const last = joined[joined.length - 1];
    if (last && from <= last[1]) last[1] = Math.max(last[1], to);
    else joined.push([from, to]);
  }
  const parts: Part[] = [];
  let at = 0;
  for (const [from, to] of joined) {
    if (from > at) parts.push({ text: text.slice(at, from), hit: false });
    parts.push({ text: text.slice(from, to), hit: true });
    at = to;
  }
  if (at < text.length) parts.push({ text: text.slice(at), hit: false });
  return parts;
}
