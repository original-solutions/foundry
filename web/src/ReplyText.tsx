import type { ReactNode } from "react";

type Block = { kind: "paragraph"; lines: string[] } | { kind: "heading"; level: number; text: string } | { kind: "fence"; text: string } | { kind: "list"; ordered: boolean; items: { number: number; lines: string[] }[] };

const HEADING = /^(#{1,6}) +(\S.*)$/;
const ITEM = /^ *(?:-|(\d{1,9})\.) +(\S.*)$/;
const HEADINGS = ["h3", "h4", "h5", "h6"] as const;

function closingFences(lines: string[]): number[] {
  const closing: number[] = [];
  let next = -1;
  for (let at = lines.length - 1; at >= 0; at -= 1) {
    closing[at] = next;
    if (lines[at].trim() === "```") next = at;
  }
  return closing;
}

function parseBlocks(text: string): Block[] {
  const lines = text.split(/\r?\n/);
  const closing = closingFences(lines);
  const blocks: Block[] = [];
  let open: Block | undefined;
  const add = (block: Block, stays: boolean) => {
    blocks.push(block);
    open = stays ? block : undefined;
  };
  let at = 0;
  while (at < lines.length) {
    const line = lines[at];
    if (line.trim().startsWith("```") && closing[at] >= 0) {
      add({ kind: "fence", text: lines.slice(at, closing[at] + 1).join("\n") }, false);
      at = closing[at] + 1;
      continue;
    }
    at += 1;
    if (line.trim() === "") {
      open = undefined;
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      add({ kind: "heading", level: heading[1].length, text: heading[2] }, false);
      continue;
    }
    const item = ITEM.exec(line);
    if (item) {
      const ordered = item[1] !== undefined;
      const written = { number: ordered ? Number(item[1]) : 1, lines: [item[2]] };
      if (open?.kind === "list" && open.ordered === ordered) open.items.push(written);
      else add({ kind: "list", ordered, items: [written] }, true);
      continue;
    }
    if (open?.kind === "list") open.items[open.items.length - 1].lines.push(line.trim());
    else if (open?.kind === "paragraph") open.lines.push(line);
    else add({ kind: "paragraph", lines: [line] }, true);
  }
  return blocks;
}

function codeIn(line: string): [number, number][] {
  const found: [number, number][] = [];
  let at = line.indexOf("`");
  while (at >= 0) {
    const end = line.indexOf("`", at + 1);
    if (end < 0) break;
    if (end > at + 1) found.push([at, end + 1]);
    at = line.indexOf("`", end + 1);
  }
  return found;
}

const BEFORE_OPENER = /[\s(["'“”‘’]/;
const INSIDE_EDGE = /[^\s*]/;
const AFTER_CLOSER = /[\s\p{P}]/u;

function boldIn(marks: string): [number, number][] {
  const opens = (at: number) => (at === 0 || BEFORE_OPENER.test(marks[at - 1])) && INSIDE_EDGE.test(marks[at + 2] ?? " ");
  const closes = (at: number) => INSIDE_EDGE.test(marks[at - 1]) && AFTER_CLOSER.test(marks[at + 2] ?? " ");
  const found: [number, number][] = [];
  let at = marks.indexOf("**");
  while (at >= 0) {
    if (!opens(at)) {
      at = marks.indexOf("**", at + 1);
      continue;
    }
    const next = marks.indexOf("**", at + 2);
    if (next >= 0 && closes(next)) {
      found.push([at, next + 2]);
      at = marks.indexOf("**", next + 2);
    } else {
      at = next;
    }
  }
  return found;
}

function inlineLine(line: string, key: number): ReactNode[] {
  const code = codeIn(line);
  const parts: string[] = [];
  let done = 0;
  for (const [from, to] of code) {
    parts.push(line.slice(done, from), "x".repeat(to - from));
    done = to;
  }
  const marks = parts.join("") + line.slice(done);
  let span = 0;
  const plain = (from: number, to: number): ReactNode[] => {
    const shown: ReactNode[] = [];
    let at = from;
    while (span < code.length && code[span][1] <= to) {
      const [start, end] = code[span];
      span += 1;
      shown.push(line.slice(at, start));
      shown.push(
        <code key={`${key}.${start}`} className="rounded bg-neutral-800 px-1 py-0.5 font-mono text-[0.85em] wrap-anywhere text-neutral-100">
          {line.slice(start + 1, end - 1)}
        </code>,
      );
      at = end;
    }
    shown.push(line.slice(at, to));
    return shown;
  };
  const shown: ReactNode[] = [];
  let at = 0;
  for (const [from, to] of boldIn(marks)) {
    shown.push(...plain(at, from));
    shown.push(
      <strong key={`${key}.${from}`} className="font-semibold text-neutral-100">
        {plain(from + 2, to - 2)}
      </strong>,
    );
    at = to;
  }
  shown.push(...plain(at, line.length));
  return shown;
}

function inline(lines: string[]): ReactNode[] {
  return lines.flatMap((line, index) => (index === 0 ? inlineLine(line, index) : ["\n", ...inlineLine(line, index)]));
}

function BlockShown({ block }: { block: Block }) {
  switch (block.kind) {
    case "paragraph":
      return <p className="whitespace-pre-line">{inline(block.lines)}</p>;
    case "heading": {
      const Heading = HEADINGS[Math.min(block.level, HEADINGS.length) - 1];
      return <Heading className="font-semibold text-neutral-100">{inline([block.text])}</Heading>;
    }
    case "fence":
      return <pre className="rounded bg-neutral-900 p-2 font-mono text-xs whitespace-pre-wrap wrap-anywhere text-neutral-200">{block.text}</pre>;
    case "list": {
      const items = block.items.map((item, index) => (
        <li key={index} className="whitespace-pre-line" value={block.ordered && index > 0 && item.number !== block.items[index - 1].number + 1 ? item.number : undefined}>
          {inline(item.lines)}
        </li>
      ));
      const look = "flex flex-col gap-1 pl-5 marker:text-neutral-500";
      if (!block.ordered) return <ul className={`list-disc ${look}`}>{items}</ul>;
      return (
        <ol className={`list-decimal ${look}`} start={block.items[0].number === 1 ? undefined : block.items[0].number}>
          {items}
        </ol>
      );
    }
  }
}

export function ReplyText({ text }: { text: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-2 text-sm break-words text-neutral-200">
      {parseBlocks(text).map((block, index) => (
        <BlockShown key={index} block={block} />
      ))}
    </div>
  );
}
