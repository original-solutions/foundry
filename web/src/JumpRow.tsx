import { Fragment } from "react";
import type { Destination, Facet } from "./jump";
import { because, clip, marks } from "./jumpMatch";
import { ClockIcon } from "./Peek";
import { StateGlyph, StateLabel } from "./StateGlyph";
import { ARCHIVE_ICON, Icon } from "./TerminalMenu";
import { SettingsIcon } from "./ThemeButton";

export function Marked({ text, words }: { text: string; words: string[] }) {
  if (words.length === 0) return text;
  return (
    <>
      {marks(text, words).map((piece, i) =>
        piece.hit ? (
          <mark key={i} className="bg-transparent font-semibold text-neutral-50 underline decoration-neutral-500 underline-offset-[3px]">
            {piece.text}
          </mark>
        ) : (
          piece.text
        ),
      )}
    </>
  );
}

function Because({ facets, words, many }: { facets: Facet[]; words: string[]; many: boolean }) {
  return facets.map((f, i) => (
    <Fragment key={f.name}>
      {i > 0 && " "}
      <span className={`inline-flex min-w-0 max-w-full items-baseline gap-1 rounded border border-neutral-700/70 px-1 text-[11px] leading-4 text-neutral-300 ${f.name === "machine" && many ? "sm:hidden" : ""}`}>
        <span className="text-neutral-500">{f.name}</span>{" "}
        <span className="truncate font-flow-mono">
          <Marked text={clip(f.value, words)} words={words} />
        </span>
      </span>
    </Fragment>
  ));
}

function sameFacet(a: Facet, b: Facet): boolean {
  return a.name === b.name && a.value === b.value;
}

export function foundBy(d: Destination, words: string[], lead?: Destination): Facet[] {
  const own = because(d, words);
  if (!lead) return own;
  const led = because(lead, words);
  return own.filter((f) => !led.some((l) => sameFacet(l, f)));
}

interface Part {
  text: string;
  mono?: boolean;
}

function second(d: Destination, wide: boolean): Part[] {
  if (d.kind === "terminal") return [...(d.work ? [{ text: d.path, mono: true }] : []), ...(d.subtitle ? [{ text: d.subtitle }] : [])];
  if (d.kind === "settled") return d.subtitle ? [{ text: d.subtitle }] : [];
  if (d.kind === "command") return wide ? [] : [{ text: d.command.about }];
  if (d.kind === "card" || d.kind === "found") return [{ text: d.subtitle }];
  if (d.kind === "setting") return [{ text: d.setting.where }];
  return [];
}

function Lead({ d, words }: { d: Destination; words: string[] }) {
  if (d.kind === "terminal" && d.work) {
    return (
      <>
        <span className="font-flow-mono text-neutral-400">
          <Marked text={`#${d.work.issue}`} words={words} />
        </span>{" "}
        <Marked text={d.work.title} words={words} />
      </>
    );
  }
  return <Marked text={d.title} words={d.kind === "workspace" ? [] : words} />;
}

function RowIcon({ d }: { d: Destination }) {
  if (d.kind === "terminal")
    return (
      <span className="flex w-4 justify-center">
        <StateGlyph glyph={d.glyph} />
      </span>
    );
  if (d.kind === "command") return <span className="flex w-4 justify-center text-neutral-400">{d.command.icon}</span>;
  if (d.kind === "setting") return <SettingsIcon className="size-4 shrink-0 text-neutral-500" />;
  if (d.kind === "card" || d.kind === "found") return <HashIcon className="size-4 shrink-0 text-neutral-500" />;
  if (d.kind === "settled") return <ClockIcon className="size-4 shrink-0 text-neutral-500" />;
  if (d.kind === "more") return <ChevronIcon className="size-4 shrink-0 text-neutral-500" />;
  if (d.kind === "archive")
    return (
      <span className="flex w-4 justify-center text-neutral-500">
        <Icon d={ARCHIVE_ICON} />
      </span>
    );
  return <PlusIcon className="size-4 shrink-0 text-neutral-500" />;
}

export function RowBody({ d, child, lead, words, wide, many }: { d: Destination; child?: string; lead?: Destination; words: string[]; wide: boolean; many: boolean }) {
  const facets = foundBy(d, words, lead);
  const parts = second(d, wide);
  const onlyMachine = many && parts.length === 0 && facets.every((f) => f.name === "machine");
  return (
    <>
      <RowIcon d={d} />
      {child ? (
        <span className="min-w-0 flex-1 truncate">
          {d.kind === "terminal" && child === d.name && (
            <>
              <span className="sr-only">{`${d.place} /`}</span>{" "}
            </>
          )}
          <span data-under className={d.kind === "terminal" && d.work ? "font-flow-mono text-xs" : ""}>
            <Marked text={child} words={words} />
          </span>
          {d.kind === "terminal" && d.subtitle && (
            <span className="text-xs text-neutral-500">
              {" · "}
              <Marked text={d.subtitle} words={words} />
            </span>
          )}
          {facets.length > 0 && (
            <>
              {" "}
              <Because facets={facets} words={words} many={many} />
            </>
          )}
        </span>
      ) : (
        <span className="min-w-0 flex-1">
          <span className="block truncate">
            <Lead d={d} words={words} />
            {d.kind === "more" && d.names.length > 0 && <span className="text-xs text-neutral-500">{` · ${d.names.join(", ")}`}</span>}
          </span>
          {(parts.length > 0 || facets.length > 0) && (
            <span className={`flex min-w-0 items-baseline gap-1.5 text-xs text-neutral-500 ${onlyMachine ? "sm:hidden" : ""}`}>
              {parts.length > 0 && (
                <span className="min-w-0 shrink-[4] truncate">
                  {parts.map((part, i) => (
                    <span key={i}>
                      {i > 0 && " · "}
                      <span className={part.mono ? "font-flow-mono" : undefined}>
                        <Marked text={part.text} words={words} />
                      </span>
                    </span>
                  ))}
                </span>
              )}
              {parts.length > 0 && facets.length > 0 && " "}
              <Because facets={facets} words={words} many={many} />
            </span>
          )}
        </span>
      )}
      {d.kind === "terminal" && <StateLabel of={d} className="shrink-0 text-xs text-neutral-400" />}
      {d.kind === "setting" && d.setting.value !== undefined && (
        <span title={d.setting.value} className="max-w-40 shrink-0 truncate rounded border border-neutral-700 px-1.5 py-0.5 font-mono text-[11px] text-neutral-300">
          {d.setting.value}
        </span>
      )}
      {d.kind === "settled" && d.unreachable && <span className="shrink-0 text-xs text-neutral-400">Unreachable</span>}
      {d.kind === "settled" && <span className="w-14 shrink-0 text-right font-flow-mono text-xs tabular-nums text-neutral-400">{d.ago}</span>}
      {d.kind === "command" && d.command.hint && <span className={`shrink-0 text-xs ${d.command.hint === "Here" ? "text-neutral-200" : "text-neutral-400"}`}>{d.command.hint}</span>}
      {d.kind === "command" && d.command.keys && (
        <kbd className="hidden shrink-0 rounded border border-neutral-700 px-1.5 py-0.5 font-sans text-[10px] text-neutral-400 sm:block">{d.command.keys}</kbd>
      )}
      {many && (
        <span className={`hidden max-w-32 shrink-0 truncate text-xs text-neutral-500 sm:inline ${child ? "invisible" : ""}`}>
          <Marked text={d.machine} words={words} />
        </span>
      )}
    </>
  );
}

export function HashIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M6.5 2.5l-1.5 11M11 2.5l-1.5 11M3 6h10.5M2.5 10H13" strokeLinecap="round" />
    </svg>
  );
}

function ChevronIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M4 6l4 4 4-4" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function PlusIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M8 3v10M3 8h10" strokeLinecap="round" />
    </svg>
  );
}
