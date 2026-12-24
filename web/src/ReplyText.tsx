import type { ReactNode } from "react";

type Part = { kind: "text"; lines: string[] } | { kind: "list"; list: List } | { kind: "fence"; text: string };

interface Item {
  number: number;
  content: number;
  parts: Part[];
}

interface List {
  ordered: boolean;
  start: number;
  indent: number;
  items: Item[];
}

type Block = { kind: "paragraph"; text: string } | { kind: "heading"; level: number; text: string } | { kind: "fence"; text: string } | { kind: "list"; list: List };

const FENCE_OPEN = /^ {0,3}(`{3,})[^`]*$/;
const FENCE_CLOSE = /^ {0,3}(`{3,})\s*$/;
const HEADING = /^ {0,3}(#{1,6}) +(\S.*)$/;
const ITEM = /^( *)(?:(-)|(\d{1,9})\.) +(\S.*)$/;
const HEADINGS = ["h3", "h4", "h5", "h6"] as const;

const blank = (line: string) => line.trim() === "";
const opensFence = (line: string) => FENCE_OPEN.exec(line)?.[1].length ?? 0;
const closesFence = (line: string, run: number) => (FENCE_CLOSE.exec(line)?.[1].length ?? 0) >= run;

interface Marker {
  indent: number;
  ordered: boolean;
  start: number;
  content: number;
  text: string;
}

function marker(line: string): Marker | null {
  const found = ITEM.exec(line);
  if (!found) return null;
  return { indent: found[1].length, ordered: found[2] === undefined, start: found[3] === undefined ? 1 : Number(found[3]), content: line.length - found[4].length, text: found[4] };
}

function startsBlock(line: string, inParagraph: boolean): boolean {
  if (opensFence(line) || HEADING.test(line)) return true;
  const item = marker(line);
  return item !== null && (!inParagraph || !item.ordered || item.start === 1);
}

const indentOf = (line: string) => line.length - line.trimStart().length;

function addText(item: Item, line: string) {
  const last = item.parts.at(-1);
  if (last?.kind === "text") last.lines.push(line);
  else item.parts.push({ kind: "text", lines: [line] });
}

type CloserAfter = (from: number, run: number, margin: number, ordered: boolean, indent: number) => number;

function seeker(length: number, test: (at: number) => boolean): (from: number) => number {
  let start = Infinity;
  let found = length;
  return (from) => {
    if (from < start || found < from) {
      start = from;
      found = from;
      while (found < length && !test(found)) found += 1;
    }
    return found;
  };
}

function closers(lines: string[]): CloserAfter {
  const runs = lines.map((line) => FENCE_CLOSE.exec(line.trimStart())?.[1].length ?? 0);
  const fences = lines.map((line) => (FENCE_OPEN.test(line.trimStart()) ? indentOf(line) : Infinity));
  const markers = lines.map(marker);
  const indents = lines.map(indentOf);
  const sibling = (at: number, margin: number, ordered: boolean) => {
    const item = markers[at];
    return item !== null && (item.indent < margin || (item.indent <= margin + 1 && item.ordered === ordered));
  };
  const seekers = new Map<string, (from: number) => number>();
  const seek = (key: string, test: (at: number) => boolean) => {
    let found = seekers.get(key);
    if (!found) {
      found = seeker(lines.length, test);
      seekers.set(key, found);
    }
    return found;
  };
  return (from, run, margin, ordered, indent) => {
    const at = seek(`close ${run}`, (line) => runs[line] >= run)(from + 1);
    if (at >= lines.length) return -1;
    const barrier = seek(`barrier ${margin} ${ordered}`, (line) => fences[line] <= margin || sibling(line, margin, ordered))(from + 1);
    const pause = seek("blank", (line) => blank(lines[line]))(from + 1);
    if (fences[at] > margin && barrier < at && seek(`under ${indent}`, (line) => !blank(lines[line]) && indents[line] < indent)(from + 1) < barrier) {
      if (seek(`left ${indent}`, (line) => !blank(lines[line]) && indents[line] < indent)(pause + 1) < at) return -1;
      const outer = seek(`outer ${margin}`, (line) => fences[line] <= margin || (markers[line]?.indent ?? Infinity) < margin)(from + 1);
      return outer < at ? -1 : at;
    }
    if (barrier < at) return -1;
    if (fences[at] > margin) return at;
    if (pause > at) return at;
    const code = seek("code", (line) => !blank(lines[line]))(from + 1);
    const keep = Math.min(indent, indents[code]);
    const left = seek(`left ${keep}`, (line) => !blank(lines[line]) && indents[line] < keep)(pause + 1);
    return left < at ? -1 : at;
  };
}

function itemFence(lines: string[], from: number, indent: number, run: number, list: List, closerAfter: CloserAfter): [string, number] {
  const closer = closerAfter(from, run, list.indent, list.ordered, indent);
  const end = closer < 0 ? lines.length : closer + 1;
  const shown = [lines[from].slice(indent)];
  let at = from + 1;
  let kept = at;
  while (at < end) {
    const line = lines[at];
    const own = indentOf(line);
    if (closer < 0 && !blank(line) && own < indent) break;
    shown.push(line.slice(Math.min(own, indent)));
    at += 1;
    if (!blank(line)) kept = at;
  }
  return [shown.slice(0, kept - from).join("\n"), kept];
}

function parseList(lines: string[], from: number, first: Marker, closerAfter: CloserAfter): [List, number] {
  const list: List = { ordered: first.ordered, start: first.start, indent: first.indent, items: [] };
  let at = from;
  while (at < lines.length) {
    const line = lines[at];
    if (blank(line)) {
      let next = at;
      while (next < lines.length && blank(lines[next])) next += 1;
      const follow = lines[next] ?? "";
      const last = list.items.at(-1);
      if (last && !blank(follow) && !marker(follow) && indentOf(follow) > list.indent) {
        if (opensFence(follow.trimStart())) {
          at = next;
          continue;
        }
        if (indentOf(follow) >= last.content && !HEADING.test(follow)) {
          last.parts.push({ kind: "text", lines: [follow.trim()] });
          at = next + 1;
          continue;
        }
      }
      const item = next < lines.length ? marker(lines[next]) : null;
      if (!item || item.indent < list.indent || (item.indent <= list.indent + 1 && item.ordered !== list.ordered)) return [list, at];
      at = next;
      continue;
    }
    const item = marker(line);
    const last = list.items.at(-1);
    if (item) {
      if (item.indent < list.indent) return [list, at];
      if (item.indent <= list.indent + 1 || !last) {
        if (item.ordered !== list.ordered) return [list, at];
        const opens = opensFence(item.text);
        if (opens) {
          const [fence, next] = itemFence(lines, at, item.content, opens, list, closerAfter);
          list.items.push({ number: item.start, content: item.content, parts: [{ kind: "fence", text: fence }] });
          at = next;
          continue;
        }
        list.items.push({ number: item.start, content: item.content, parts: [{ kind: "text", lines: [item.text] }] });
        at += 1;
        continue;
      }
      const [nested, next] = parseList(lines, at, item, closerAfter);
      last.parts.push({ kind: "list", list: nested });
      at = next;
      continue;
    }
    const indent = indentOf(line);
    const run = opensFence(line.trimStart());
    if (run && last && indent > list.indent) {
      const [fence, next] = itemFence(lines, at, indent, run, list, closerAfter);
      last.parts.push({ kind: "fence", text: fence });
      at = next;
      continue;
    }
    if (run || HEADING.test(line) || !last) return [list, at];
    if (last.parts.at(-1)?.kind !== "text" && indent <= list.indent) return [list, at];
    addText(last, line.trim());
    at += 1;
  }
  return [list, at];
}

function parseBlocks(text: string): Block[] {
  const lines = text.split(/\r?\n/);
  const closerAfter = closers(lines);
  const blocks: Block[] = [];
  let at = 0;
  while (at < lines.length) {
    const line = lines[at];
    if (blank(line)) {
      at += 1;
      continue;
    }
    const run = opensFence(line);
    if (run) {
      let end = at + 1;
      while (end < lines.length && !closesFence(lines[end], run)) end += 1;
      blocks.push({ kind: "fence", text: lines.slice(at, end + 1).join("\n") });
      at = end + 1;
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      blocks.push({ kind: "heading", level: heading[1].length, text: heading[2] });
      at += 1;
      continue;
    }
    const item = marker(line);
    if (item) {
      const [list, next] = parseList(lines, at, item, closerAfter);
      blocks.push({ kind: "list", list });
      at = next;
      continue;
    }
    const paragraph = [line];
    at += 1;
    while (at < lines.length && !blank(lines[at]) && !startsBlock(lines[at], true)) {
      paragraph.push(lines[at]);
      at += 1;
    }
    blocks.push({ kind: "paragraph", text: paragraph.join("\n") });
  }
  return blocks;
}

function ticks(text: string, from: number): number {
  let end = from;
  while (text[end] === "`") end += 1;
  return end - from;
}

function closingTicks(text: string, from: number, count: number): number {
  let at = from;
  while (at < text.length) {
    if (text[at] !== "`") {
      at += 1;
      continue;
    }
    const run = ticks(text, at);
    if (run === count) return at;
    at += run;
  }
  return -1;
}

const WORD = /[\p{L}\p{N}\p{M}]/u;
const PUNCTUATION = /[\p{P}\p{S}]/u;

const space = (char: string | undefined) => char === undefined || /\s/.test(char);
const punctuation = (char: string | undefined) => char !== undefined && PUNCTUATION.test(char);
const wordOrSlash = (char: string | undefined) => char !== undefined && (char === "/" || WORD.test(char));
const STOP = /[,.:;!?)\]}>”’»|]/u;
const stop = (char: string | undefined, next: string | undefined) => char !== undefined && (STOP.test(char) || ((char === '"' || char === "'") && (space(next) || punctuation(next))));
const OPENING = /[([{<“‘«"']/u;
const GLOB = /[/_-]/u;

function opensBold(before: string | undefined, after: string | undefined): boolean {
  return !space(after) && (!punctuation(after) || space(before) || punctuation(before));
}

function closesBold(before: string | undefined, after: string | undefined): boolean {
  return !space(before) && (!punctuation(before) || space(after) || punctuation(after));
}

type Token = { kind: "text"; text: string } | { kind: "code"; text: string } | { kind: "bold"; opens: boolean; closes: boolean; wordBefore: boolean; wordAfter: boolean; slashBefore: boolean; slashAfter: boolean; globBefore: boolean; stopAfter: boolean; pair: number };

function tokens(text: string): Token[] {
  const found: Token[] = [];
  let plain = "";
  const flush = () => {
    if (plain) found.push({ kind: "text", text: plain });
    plain = "";
  };
  let at = 0;
  while (at < text.length) {
    if (text[at] === "`") {
      const run = ticks(text, at);
      const close = closingTicks(text, at + run, run);
      if (close < 0) {
        plain += text.slice(at, at + run);
        at += run;
        continue;
      }
      flush();
      found.push({ kind: "code", text: text.slice(at + run, close) });
      at = close + run;
      continue;
    }
    if (text[at] === "*") {
      let end = at;
      while (text[end] === "*") end += 1;
      const before = text[at - 1];
      const after = text[end];
      const opens = opensBold(before, after);
      const closes = closesBold(before, after);
      if (end - at === 2 && !(before === "/" && after === "/") && (opens || closes)) {
        flush();
        found.push({ kind: "bold", opens, closes, wordBefore: wordOrSlash(before), wordAfter: wordOrSlash(after), slashBefore: before === "/", slashAfter: after === "/", globBefore: before !== undefined && GLOB.test(before), stopAfter: stop(after, text[end + 1]) && !(before !== undefined && OPENING.test(before) && WORD.test(text[end + 1] ?? "")), pair: -1 });
      } else {
        plain += text.slice(at, end);
      }
      at = end;
      continue;
    }
    plain += text[at];
    at += 1;
  }
  flush();
  return found;
}

function afterClosedBold(found: Token[], index: number): boolean {
  const slash = found[index - 1];
  const bold = found[index - 2];
  return slash?.kind === "text" && slash.text === "/" && bold?.kind === "bold" && bold.pair >= 0;
}

function pairBold(found: Token[]) {
  const open: number[] = [];
  found.forEach((token, index) => {
    if (token.kind !== "bold") return;
    const opener = open.at(-1);
    const match = opener === undefined ? undefined : found[opener];
    if (token.closes && opener !== undefined && match?.kind === "bold" && !(match.closes && match.wordBefore && token.opens && token.wordAfter) && !(match.slashBefore && token.slashBefore) && !(match.slashAfter && token.globBefore)) {
      open.pop();
      token.pair = opener;
      match.pair = index;
      return;
    }
    if (token.opens && !(token.closes && token.stopAfter && !afterClosedBold(found, index))) open.push(index);
  });
}

function inline(text: string): ReactNode[] {
  const found = tokens(text);
  pairBold(found);
  const frames: ReactNode[][] = [[]];
  found.forEach((token, index) => {
    const shown = frames[frames.length - 1];
    if (token.kind === "text") {
      shown.push(token.text);
      return;
    }
    if (token.kind === "code") {
      shown.push(
        <code key={index} className="rounded bg-neutral-800 px-1 py-0.5 font-mono text-[0.85em] wrap-anywhere text-neutral-100">
          {token.text}
        </code>,
      );
      return;
    }
    if (token.pair < 0) {
      shown.push("**");
      return;
    }
    if (token.pair > index) {
      frames.push([]);
      return;
    }
    const inner = frames.pop() ?? [];
    frames[frames.length - 1].push(
      <strong key={index} className="font-semibold text-neutral-100">
        {inner}
      </strong>,
    );
  });
  return frames[0];
}

function Fence({ text }: { text: string }) {
  return <pre className="rounded bg-neutral-900 p-2 font-mono text-xs whitespace-pre-wrap wrap-anywhere text-neutral-200">{text}</pre>;
}

function PartShown({ part, first }: { part: Part; first: boolean }) {
  switch (part.kind) {
    case "text":
      if (!first) return <p className="mt-1">{inline(part.lines.join("\n"))}</p>;
      return <>{inline(part.lines.join("\n"))}</>;
    case "list":
      return <ListShown list={part.list} />;
    case "fence":
      return <Fence text={part.text} />;
  }
}

function ListShown({ list }: { list: List }) {
  const items = list.items.map((item, index) => (
    <li key={index} className="whitespace-pre-line" value={list.ordered && index > 0 && item.number !== list.items[index - 1].number + 1 ? item.number : undefined}>
      {item.parts.map((part, at) => (
        <PartShown key={at} part={part} first={at === 0} />
      ))}
    </li>
  ));
  const look = "flex flex-col gap-1 pl-5 marker:text-neutral-500";
  if (!list.ordered) return <ul className={`list-disc ${look}`}>{items}</ul>;
  return (
    <ol className={`list-decimal ${look}`} start={list.start === 1 ? undefined : list.start}>
      {items}
    </ol>
  );
}

function BlockShown({ block }: { block: Block }) {
  switch (block.kind) {
    case "paragraph":
      return <p className="whitespace-pre-line">{inline(block.text)}</p>;
    case "heading": {
      const Heading = HEADINGS[Math.min(block.level, HEADINGS.length) - 1];
      return <Heading className="font-semibold text-neutral-100">{inline(block.text)}</Heading>;
    }
    case "fence":
      return <Fence text={block.text} />;
    case "list":
      return <ListShown list={block.list} />;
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
