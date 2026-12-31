import { Fragment } from "react";
import { issueShown } from "./factory";
import type { Row } from "./fleet";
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
  if (d.kind === "card") return [{ text: d.subtitle }, ...(d.doing ? [{ text: d.doing.path, mono: true }] : [])];
  if (d.kind === "found") return [{ text: d.subtitle }];
  if (d.kind === "family") return [{ text: d.names.join(", ") }];
  if (d.kind === "setting") return [{ text: d.setting.where }];
  return [];
}

function Lead({ d, words, family }: { d: Destination; words: string[]; family?: string }) {
  if (family !== undefined && d.title.startsWith(family)) {
    return (
      <>
        <span data-family className="text-neutral-500">
          <Marked text={family} words={words} />
        </span>
        <Marked text={d.title.slice(family.length)} words={words} />
      </>
    );
  }
  if (d.kind === "terminal" && d.work) {
    return (
      <>
        <span className="font-flow-mono text-neutral-400">
          <Marked text={issueShown(d.work.issue)} words={words} />
        </span>{" "}
        <Marked text={d.work.title} words={words} />
      </>
    );
  }
  if (d.kind === "workspace") {
    if (!d.project) return d.title;
    return (
      <>
        {`New task “${d.name}”`}
        <span className="text-neutral-500"> in </span>
        <span className="text-neutral-300">{d.project.name}</span>
      </>
    );
  }
  return <Marked text={d.title} words={words} />;
}

export function RowIcon({ d }: { d: Destination }) {
  if (d.kind === "family") return <RowIcon d={d.members[0]} />;
  const live = liveOf(d);
  if (live)
    return (
      <span className="flex w-4 justify-center">
        <StateGlyph glyph={live.glyph} />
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

function liveOf(d: Destination): Pick<Row, "glyph" | "label" | "fullLabel"> | undefined {
  if (d.kind === "terminal") return d;
  return d.kind === "card" && !d.standing ? d.doing?.row : undefined;
}

function Parts({ parts, words }: { parts: Part[]; words: string[] }) {
  return parts.map((part, i) => (
    <span key={i}>
      {i > 0 && " · "}
      <span className={part.mono ? "font-flow-mono" : undefined}>
        <Marked text={part.text} words={words} />
      </span>
    </span>
  ));
}

function stateOf(d: Destination, className: string, busy?: string) {
  if (busy) return <span className={className}>{busy}</span>;
  const live = liveOf(d);
  if (live) return <StateLabel of={live} className={className} />;
  if (d.kind === "settled" && d.unreachable) return <span className={className}>Unreachable</span>;
  return undefined;
}

export function RowBody({ d, child, lead, words, wide, many, family, busy }: { d: Destination; child?: string; lead?: Destination; words: string[]; wide: boolean; many: boolean; family?: string; busy?: string }) {
  const facets = foundBy(d, words, lead);
  const live = liveOf(d);
  const parts = second(d, wide);
  const onlyMachine = many && facets.every((f) => f.name === "machine");
  const below = child || wide ? undefined : stateOf(d, busy ? "text-neutral-100" : "text-neutral-300", busy);
  const tags = facets.length > 0 && <Because facets={facets} words={words} many={many} />;
  return (
    <>
      <span className="flex h-5 shrink-0 items-center">
        <RowIcon d={d} />
      </span>
      {child ? (
        <span className="min-w-0 flex-1 truncate">
          {d.kind === "terminal" && child === d.name && (
            <>
              <span className="sr-only">{`${d.place} /`}</span>{" "}
            </>
          )}
          {d.kind === "card" && (
            <>
              <span className="sr-only">{`${d.title},`}</span>{" "}
            </>
          )}
          <span data-under className={d.kind === "terminal" && d.work ? "font-flow-mono text-xs" : ""}>
            <Marked text={child} words={words} />
          </span>
          {(d.kind === "terminal" || d.kind === "card") && d.subtitle && (
            <span className="text-xs text-neutral-500">
              {" · "}
              <Marked text={d.subtitle} words={words} />
            </span>
          )}
          {tags && <> {tags}</>}
        </span>
      ) : (
        <span className="min-w-0 flex-1">
          <span data-name className={wide ? "block truncate" : "line-clamp-2 break-words"}>
            <Lead d={d} words={words} family={family} />
            {d.kind === "more" && d.names.length > 0 && <span className="text-xs text-neutral-500">{` · ${d.names.join(", ")}`}</span>}
          </span>
          {wide
            ? (parts.length > 0 || tags) && (
                <span data-line className={`flex min-w-0 items-baseline gap-1.5 text-xs text-neutral-500 ${parts.length === 0 && onlyMachine ? "sm:hidden" : ""}`}>
                  {parts.length > 0 && (
                    <span className="min-w-0 shrink-[4] truncate">
                      <Parts parts={parts} words={words} />
                    </span>
                  )}
                  {parts.length > 0 && tags && " "}
                  {tags}
                </span>
              )
            : (below || parts.length > 0) && (
                <span data-line className="block truncate text-xs text-neutral-500">
                  {below}
                  {below && parts.length > 0 && " · "}
                  <Parts parts={parts} words={words} />
                </span>
              )}
          {!wide && tags && (
            <span data-line className={`mt-0.5 flex min-w-0 flex-wrap items-baseline gap-1 text-xs ${onlyMachine ? "sm:hidden" : ""}`}>
              {tags}
            </span>
          )}
        </span>
      )}
      {live && !below && (
        <span data-state className={`shrink-0 text-xs text-neutral-400 ${d.kind === "card" ? "max-w-36 truncate" : ""}`}>
          <StateLabel of={live} />
        </span>
      )}
      {d.kind === "setting" && d.setting.value !== undefined && (
        <span title={d.setting.value} className="max-w-40 shrink-0 truncate rounded border border-neutral-700 px-1.5 py-0.5 font-mono text-[11px] text-neutral-300">
          {d.setting.value}
        </span>
      )}
      {busy && !below && (
        <span data-state className="flex shrink-0 items-center gap-1.5 text-xs text-neutral-100">
          <StateGlyph glyph="starting" />
          {busy}
        </span>
      )}
      {d.kind === "settled" && d.unreachable && !below && !busy && (
        <span data-state className="shrink-0 text-xs text-neutral-400">
          Unreachable
        </span>
      )}
      {d.kind === "settled" && <span className="w-14 shrink-0 text-right font-flow-mono text-xs leading-5 tabular-nums text-neutral-400">{d.ago}</span>}
      {d.kind === "command" && d.command.hint && <span className={`shrink-0 text-xs leading-5 ${d.command.hint === "Here" ? "text-neutral-200" : "text-neutral-400"}`}>{d.command.hint}</span>}
      {d.kind === "family" && d.on.length > 0 && <span className="max-w-40 shrink-0 truncate text-xs leading-5 text-neutral-200">{`On · ${d.on.join(", ")}`}</span>}
      {d.kind === "family" && (
        <span className="flex shrink-0 items-center gap-1 font-flow-mono text-xs leading-5 tabular-nums text-neutral-400">
          {d.members.length}
          <ChevronIcon className="size-3.5 -rotate-90 text-neutral-500" />
        </span>
      )}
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
