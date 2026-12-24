import type { ReactNode } from "react";

type Block = { kind: "paragraph"; text: string } | { kind: "heading"; level: number; text: string } | { kind: "written"; text: string } | { kind: "list"; ordered: boolean; items: { number: number; text: string }[] };

const FENCE = /^\s*`{3,}[^`]*$/;
const HEADING = /^\s*(#{1,6}) +(\S.*)$/;
const ITEM = /^\s*(?:-|(\d{1,9})\.) +(\S.*)$/;
const HEADINGS = ["h3", "h4", "h5", "h6"] as const;

function parseBlocks(text: string): Block[] {
  const lines = text.split(/\r?\n/);
  const blocks: Block[] = [];
  let open: Block | undefined;
  const add = (block: Block, stays: boolean) => {
    blocks.push(block);
    open = stays ? block : undefined;
  };
  let at = 0;
  while (at < lines.length) {
    const line = lines[at];
    at += 1;
    if (FENCE.test(line)) {
      const from = at - 1;
      while (at < lines.length && !FENCE.test(lines[at])) at += 1;
      at += 1;
      add({ kind: "written", text: lines.slice(from, at).join("\n") }, false);
      continue;
    }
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
      const written = { number: ordered ? Number(item[1]) : 1, text: item[2] };
      if (open?.kind === "list" && open.ordered === ordered) open.items.push(written);
      else add({ kind: "list", ordered, items: [written] }, true);
      continue;
    }
    if (open?.kind === "list") open.items[open.items.length - 1].text += `\n${line.trim()}`;
    else if (open?.kind === "paragraph") open.text += `\n${line}`;
    else add({ kind: "paragraph", text: line }, true);
  }
  return blocks;
}

const WORD = /[\p{L}\p{N}]/u;
const word = (char: string | undefined) => char !== undefined && WORD.test(char);
const space = (char: string | undefined) => char === undefined || /\s/.test(char);
const AFTER_NO_OPENER = /^[/.,;:!?)\]}]/;
const BEFORE_NO_CLOSER = /^[/([{]/;

type Token = { kind: "text"; text: string } | { kind: "code"; text: string } | { kind: "stars"; opens: boolean; closes: boolean };

function runOf(text: string, from: number): number {
  let end = from;
  while (text[end] === text[from]) end += 1;
  return end - from;
}

function closingTicks(text: string, from: number, count: number): number {
  let at = text.indexOf("`", from);
  while (at >= 0) {
    const run = runOf(text, at);
    if (run === count) return at;
    at = text.indexOf("`", at + run);
  }
  return -1;
}

function tokens(text: string): Token[] {
  const found: Token[] = [];
  const unclosed = new Set<number>();
  let plain = "";
  const flush = () => {
    if (plain) found.push({ kind: "text", text: plain });
    plain = "";
  };
  let at = 0;
  while (at < text.length) {
    const char = text[at];
    if (char !== "`" && char !== "*") {
      plain += char;
      at += 1;
      continue;
    }
    const run = runOf(text, at);
    const before = text[at - 1];
    const after = text[at + run];
    if (char === "`") {
      const close = unclosed.has(run) ? -1 : closingTicks(text, at + run, run);
      if (close >= 0) {
        flush();
        found.push({ kind: "code", text: text.slice(at + run, close) });
        at = close + run;
        continue;
      }
      unclosed.add(run);
    } else if (run === 2) {
      const opens = !word(before) && !space(after) && !AFTER_NO_OPENER.test(after ?? "");
      const closes = !space(before) && !BEFORE_NO_CLOSER.test(before ?? "");
      if (opens || closes) {
        flush();
        found.push({ kind: "stars", opens, closes });
        at += run;
        continue;
      }
    }
    plain += text.slice(at, at + run);
    at += run;
  }
  flush();
  return found;
}

function inline(text: string): ReactNode[] {
  const found = tokens(text);
  const closer = new Map<number, number>();
  let opener = -1;
  found.forEach((token, index) => {
    if (token.kind !== "stars") return;
    if (opener >= 0 && token.closes && index > opener + 1) {
      closer.set(opener, index);
      opener = -1;
    } else if (token.opens) {
      opener = index;
    }
  });
  const piece = (token: Token, index: number): ReactNode => {
    if (token.kind === "text") return token.text;
    if (token.kind === "stars") return "**";
    return (
      <code key={index} className="rounded bg-neutral-800 px-1 py-0.5 font-mono text-[0.85em] wrap-anywhere text-neutral-100">
        {token.text}
      </code>
    );
  };
  const shown: ReactNode[] = [];
  let at = 0;
  while (at < found.length) {
    const end = closer.get(at);
    if (end === undefined) {
      shown.push(piece(found[at], at));
      at += 1;
      continue;
    }
    const from = at + 1;
    shown.push(
      <strong key={at} className="font-semibold text-neutral-100">
        {found.slice(from, end).map((token, index) => piece(token, from + index))}
      </strong>,
    );
    at = end + 1;
  }
  return shown;
}

function BlockShown({ block }: { block: Block }) {
  switch (block.kind) {
    case "paragraph":
      return <p className="whitespace-pre-line">{inline(block.text)}</p>;
    case "heading": {
      const Heading = HEADINGS[Math.min(block.level, HEADINGS.length) - 1];
      return <Heading className="font-semibold text-neutral-100">{inline(block.text)}</Heading>;
    }
    case "written":
      return <pre className="rounded bg-neutral-900 p-2 font-mono text-xs whitespace-pre-wrap wrap-anywhere text-neutral-200">{block.text}</pre>;
    case "list": {
      const items = block.items.map((item, index) => (
        <li key={index} className="whitespace-pre-line" value={block.ordered && index > 0 && item.number !== block.items[index - 1].number + 1 ? item.number : undefined}>
          {inline(item.text)}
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
