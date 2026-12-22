import type { ReactNode } from "react";
import { linksIn } from "../links";

type Held = "stuck" | "needs_info";

const HEAD: Record<Held, { text: string; tone: string }> = {
  stuck: { text: "RUN · STUCK", tone: "text-(--flow-err)" },
  needs_info: { text: "RUN · NEEDS INFO", tone: "text-(--flow-warn)" },
};

const BULLET = /^\s*- (.*)$/;
const NUMBERED = /^\s*\d+\. (.*)$/;

type Block = { kind: "p"; text: string } | { kind: "ul" | "ol"; items: string[] };

function blocksOf(text: string): Block[] {
  const blocks: Block[] = [];
  for (const chunk of text.split(/\n\s*\n/)) {
    let last: Block | undefined;
    for (const line of chunk.split("\n")) {
      const bullet = BULLET.exec(line);
      const numbered = bullet ? null : NUMBERED.exec(line);
      const list = bullet ? "ul" : numbered ? "ol" : null;
      if (list) {
        const item = (bullet ?? numbered)![1];
        if (last?.kind === list) last.items.push(item);
        else blocks.push((last = { kind: list, items: [item] }));
      } else if (last?.kind === "p") {
        last.text += `\n${line}`;
      } else if (line.trim()) {
        blocks.push((last = { kind: "p", text: line }));
      }
    }
  }
  return blocks;
}

export function Linked({ text }: { text: string }) {
  const parts: ReactNode[] = [];
  let at = 0;
  for (const { start, end, target } of linksIn(text, [])) {
    parts.push(text.slice(at, start));
    parts.push(
      <a key={start} href={target} target="_blank" rel="noopener noreferrer" className="underline">
        {text.slice(start, end)}
      </a>,
    );
    at = end;
  }
  parts.push(text.slice(at));
  return <>{parts}</>;
}

function inline(text: string, key: string): ReactNode[] {
  const out: ReactNode[] = [];
  let plain = "";
  const flush = () => {
    if (plain) out.push(<Linked key={`${key}t${out.length}`} text={plain} />);
    plain = "";
  };
  let at = 0;
  while (at < text.length) {
    if (text[at] === "`") {
      const end = text.indexOf("`", at + 1);
      if (end > at + 1 && !text.slice(at + 1, end).includes("\n")) {
        flush();
        out.push(
          <code key={`${key}c${at}`} className="font-flow-mono text-[11px]">
            {text.slice(at + 1, end)}
          </code>,
        );
        at = end + 1;
        continue;
      }
    }
    if (text.startsWith("**", at)) {
      const end = text.indexOf("**", at + 2);
      if (end > at + 2) {
        flush();
        out.push(
          <strong key={`${key}b${at}`} className="font-semibold">
            {inline(text.slice(at + 2, end), `${key}b${at}`)}
          </strong>,
        );
        at = end + 2;
        continue;
      }
    }
    plain += text[at];
    at += 1;
  }
  flush();
  return out;
}

function capitalised(text: string): string {
  const trimmed = text.trim();
  return trimmed.charAt(0).toUpperCase() + trimmed.slice(1);
}

const ROW_CHARS = 32;

export function longerThanClamp(text: string): boolean {
  const rows = text
    .split("\n")
    .filter((line) => line.trim())
    .reduce((sum, line) => sum + Math.ceil(line.trim().length / ROW_CHARS), 0);
  return rows > 6;
}

export function RunMessage({ kind, text, clamp = false }: { kind: Held; text: string; clamp?: boolean }) {
  const head = HEAD[kind];
  return (
    <div data-run-message={kind} className="-m-px flex flex-col gap-1 rounded-md border border-(--flow-border) bg-(--flow-raised) px-2.5 py-2">
      <p className={`font-flow-mono text-[10px] leading-[normal] font-semibold tracking-[0.12em] ${head.tone}`}>{head.text}</p>
      <div data-run-text className={`text-xs leading-[17px] break-words text-(--flow-text)${clamp ? " line-clamp-6" : ""}`}>
        {blocksOf(capitalised(text)).map((block, at) => {
          const gap = at > 0 ? "mt-1.5" : "";
          if (block.kind === "p")
            return (
              <p key={at} className={`whitespace-pre-line ${gap}`}>
                {inline(block.text, `${at}`)}
              </p>
            );
          const List = block.kind;
          return (
            <List key={at} className={`${List === "ul" ? "list-disc pl-4" : "list-decimal pl-5"} ${gap}`}>
              {block.items.map((item, i) => (
                <li key={i}>{inline(item, `${at}.${i}`)}</li>
              ))}
            </List>
          );
        })}
      </div>
    </div>
  );
}
