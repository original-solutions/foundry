export interface Piece {
  text: string;
  hit: boolean;
}

export type Span = [start: number, end: number];

export function highlight(text: string, words: string[], find: (word: string) => Span[]): Piece[] {
  const joined: Span[] = [];
  for (const [start, end] of words.filter(Boolean).flatMap(find).sort((a, b) => a[0] - b[0])) {
    const last = joined.at(-1);
    if (last && start <= last[1]) last[1] = Math.max(last[1], end);
    else joined.push([start, end]);
  }
  const pieces: Piece[] = [];
  let from = 0;
  for (const [start, end] of joined) {
    if (start > from) pieces.push({ text: text.slice(from, start), hit: false });
    pieces.push({ text: text.slice(start, end), hit: true });
    from = end;
  }
  if (from < text.length) pieces.push({ text: text.slice(from), hit: false });
  return pieces;
}
