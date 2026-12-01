import type { Mark } from "./api";
import { kindOf, type StepKind } from "./trail";

export interface Touch {
  at: number;
  edit: boolean;
}

export interface FileTouch {
  path: string;
  edits: number;
  reads: number;
  touches: Touch[];
}

export interface Ran {
  text: string;
  kind: StepKind;
  count: number;
  touches: Touch[];
}

const onFile = new Set<StepKind>(["edit", "read"]);

export function pathOf(mark: Mark): string | undefined {
  if (mark.kind !== "tool" || mark.tool === undefined || !onFile.has(kindOf(mark))) return undefined;
  const head = `${mark.tool} `;
  if (!mark.text.startsWith(head)) return undefined;
  const path = mark.text.slice(head.length);
  return path === "" || path.endsWith("…") ? undefined : path;
}

export function touched(trail: Mark[]): { files: FileTouch[]; commands: Ran[]; others: Ran[]; turns: number[] } {
  const files = new Map<string, FileTouch & { last: number }>();
  const commands = new Map<string, Ran & { last: number }>();
  const others = new Map<string, Ran & { last: number }>();
  const turns: number[] = [];
  const span = Math.max(trail.length - 1, 1);
  trail.forEach((mark, i) => {
    const at = i / span;
    if (mark.kind === "prompt" && i > 0) turns.push(at);
    if (mark.kind !== "tool") return;
    const kind = kindOf(mark);
    const path = pathOf(mark);
    if (path !== undefined) {
      const file = files.get(path) ?? { path, edits: 0, reads: 0, touches: [], last: i };
      const edit = kind === "edit";
      if (edit) file.edits += 1;
      else file.reads += 1;
      file.touches.push({ at, edit });
      file.last = i;
      files.set(path, file);
      return;
    }
    const text = kind === "command" ? mark.text.replace(/^\$ /, "") : mark.text;
    const group = kind === "command" ? commands : others;
    const ran = group.get(text) ?? { text, kind, count: 0, touches: [], last: i };
    ran.count += 1;
    ran.touches.push({ at, edit: false });
    ran.last = i;
    group.set(text, ran);
  });
  const newest = <T extends { last: number }>(a: T, b: T) => b.last - a.last;
  return {
    files: [...files.values()].sort((a, b) => Number(b.edits > 0) - Number(a.edits > 0) || newest(a, b)).map(({ path, edits, reads, touches }) => ({ path, edits, reads, touches })),
    commands: [...commands.values()].sort(newest).map(({ text, kind, count, touches }) => ({ text, kind, count, touches })),
    others: [...others.values()].sort(newest).map(({ text, kind, count, touches }) => ({ text, kind, count, touches })),
    turns,
  };
}
