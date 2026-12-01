export interface Found {
  start: number;
  end: number;
  kind: "url" | "file";
  target: string;
}

const URL = /https?:\/\/[^\s<>"'`]+/g;
const WORD = /[\w.\-/@~+]+/g;
const CLOSERS: Record<string, string> = { ")": "(", "]": "[", "}": "{" };

function trimUrl(url: string): string {
  for (;;) {
    const last = url.at(-1)!;
    const opener = CLOSERS[last];
    if (".,;:!?'\"".includes(last) || (opener && url.split(opener).length <= url.split(last).length - 1)) url = url.slice(0, -1);
    else return url;
  }
}

function fileOf(word: string, files: readonly string[]): string | undefined {
  const path = word.replace(/^\.\//, "");
  if (files.includes(path)) return path;
  if (path.includes("/")) return files.filter((f) => path.endsWith(`/${f}`)).sort((a, b) => b.length - a.length)[0];
  const named = files.filter((f) => f.slice(f.lastIndexOf("/") + 1) === path);
  return named.length === 1 ? named[0] : undefined;
}

export function linksIn(text: string, files: readonly string[]): Found[] {
  const found: Found[] = [];
  for (const m of text.matchAll(URL)) {
    const url = trimUrl(m[0]);
    found.push({ start: m.index, end: m.index + url.length, kind: "url", target: url });
  }
  if (files.length === 0) return found;
  const inUrl = (at: number) => found.some((f) => f.kind === "url" && at >= f.start && at < f.end);
  for (const m of text.matchAll(WORD)) {
    if (inUrl(m.index)) continue;
    const word = m[0].replace(/\.+$/, "");
    const target = word && fileOf(word, files);
    if (target) found.push({ start: m.index, end: m.index + word.length, kind: "file", target });
  }
  return found.sort((a, b) => a.start - b.start);
}

export interface Row {
  isWrapped: boolean;
  length: number;
  getCell(x: number): { getChars(): string; getWidth(): number } | undefined;
}

export function rowText(row: (y: number) => Row | undefined, y: number): { text: string; cells: { x: number; y: number }[] } {
  let first = y;
  while (first > 0 && row(first)?.isWrapped) first--;
  let text = "";
  const cells: { x: number; y: number }[] = [];
  for (let at = first; at === first || row(at)?.isWrapped; at++) {
    const line = row(at);
    if (!line) break;
    for (let x = 0; x < line.length; x++) {
      const cell = line.getCell(x);
      if (!cell || cell.getWidth() === 0) continue;
      const chars = cell.getChars() || " ";
      text += chars;
      for (let i = 0; i < chars.length; i++) cells.push({ x, y: at });
    }
  }
  return { text, cells };
}
