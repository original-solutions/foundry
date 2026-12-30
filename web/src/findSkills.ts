import { highlight, type Piece } from "./highlight";

export const wordsOf = (query: string) => query.split(/\s+/).filter((w) => w.length > 0);

const escape = (word: string) => word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

export function finds(skill: { name: string; description: string }, words: string[]) {
  return words.every((w) => {
    const one = new RegExp(escape(w), "iu");
    return one.test(skill.name) || one.test(skill.description);
  });
}

export function marks(text: string, words: string[]): Piece[] {
  return highlight(text, words, (word) =>
    Array.from(text.matchAll(new RegExp(`(?=(${escape(word)}))`, "giu")), (found) => [found.index, found.index + found[1].length]),
  );
}
