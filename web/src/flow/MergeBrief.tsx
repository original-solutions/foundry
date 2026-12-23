import { useQueries, useQuery, type UseQueryResult } from "@tanstack/react-query";
import { useContext } from "react";
import { type FileChange, type Project, workspaceChanges } from "../api";
import { splitPath, totals } from "../changes";
import { changesQuery } from "../changesRead";
import { couldNot, plural } from "../labels";
import { useShell } from "../pages";
import { fewAtOnce, pollEvery } from "../poll";
import { CHECKS_EVERY, checksPending, SHIPPING_STALE, shippingQuery } from "../shippingRead";
import { titleOf } from "./cardText";
import { buildAt, type Fact, type FactTone, factsOf, filesOf, nameOf, type Overlap, overlapsOf, type Read, type Unlocked, unlockedBy, verdictOf } from "./mergeFacts";
import type { FlowCard } from "./place";
import { CROSS, StatusMark, TICK } from "./StatusMark";
import { FlowBoardContext, useShowCard } from "./useFlowBoard";

const MONO = "font-flow-mono text-[11px]";
const NAMED = 4;

const TONES: Record<FactTone, { text: string; mark: string; path: string }> = {
  err: { text: "text-(--flow-err)", mark: "text-(--flow-err)", path: CROSS },
  warn: { text: "text-(--flow-warn)", mark: "text-(--flow-warn)", path: "M8 4v5M8 11.6v.2" },
  unknown: { text: "text-(--flow-warn)", mark: "text-(--flow-warn)", path: "M6 6.4a2 2 0 1 1 2.8 1.8c-.5.2-.8.6-.8 1.1M8 11.6v.2" },
  wait: { text: "text-(--flow-muted)", mark: "text-(--flow-dim)", path: "M5 8h.01M8 8h.01M11 8h.01" },
  ok: { text: "text-(--flow-text)", mark: "text-(--flow-ok)", path: TICK },
  quiet: { text: "text-(--flow-muted)", mark: "text-(--flow-dim)", path: "M5 8h6" },
};

const stillReading = (query: UseQueryResult<unknown>) => query.isStale && query.fetchStatus !== "idle";

function read<T extends object>(query: UseQueryResult<T>, on: boolean, what: string, polled = false): Read<T> {
  if (!on) return undefined;
  if (query.isError) return { failed: couldNot(what, query.error) };
  if (query.data === undefined || (stillReading(query) && !polled)) return "reading";
  return query.data;
}

const AT_ONCE = 3;
export const COMPARE_WITHIN = 30_000;
const readFew = fewAtOnce(AT_ONCE, COMPARE_WITHIN);

interface Brief {
  workspace?: string;
  facts: Fact[];
  files: FileChange[];
  size?: string;
  overlaps: Overlap[];
}

function useBrief(card: FlowCard): Brief {
  const merge = useContext(FlowBoardContext)?.columns.merge ?? [];
  const at = buildAt(card);
  const workspace = at.workspace;
  const on = workspace !== undefined;
  const shipping = useQuery({ ...shippingQuery(workspace ?? ""), enabled: on, staleTime: SHIPPING_STALE, retry: false, refetchInterval: (query) => pollEvery(CHECKS_EVERY, on && checksPending(query.state.data))(query) });
  const changes = useQuery({ ...changesQuery(workspace ?? ""), enabled: on, staleTime: SHIPPING_STALE, retry: false });
  const others = on ? merge.flatMap((one) => (one.key !== card.key && one.project === card.project ? [{ card: one, workspace: buildAt(one).workspace }] : [])) : [];
  const near = others.flatMap((one) => (one.workspace === undefined ? [] : [{ card: one.card, workspace: one.workspace }]));
  const theirs = useQueries({ queries: near.map((one) => ({ ...changesQuery(one.workspace), queryFn: ({ signal }: { signal: AbortSignal }) => readFew(signal, (limited) => workspaceChanges(one.workspace, limited)), staleTime: SHIPPING_STALE, retry: false })) });
  const mine = read(changes, on, "read what it changes");
  const known = changes.data;
  const files = known?.files ?? [];
  const overlaps = overlapsOf(
    files,
    near.map((one, i) => ({ card: one.card, files: theirs[i]?.isError ? [] : (theirs[i]?.data?.files ?? []) })),
  );
  const comparing = files.length > 0 && theirs.some((one) => !one.isError && stillReading(one));
  const unread = files.length === 0 ? [] : others.filter(({ workspace }) => workspace === undefined || theirs[near.findIndex((one) => one.workspace === workspace)]?.isError).map((one) => one.card);
  const facts = factsOf({ card, shipping: read(shipping, on, "read GitHub's checks", checksPending(shipping.data)), changes: mine, overlaps, comparing, unread, away: at.away });
  const sum = known && totals(known);
  return { workspace, facts, files, overlaps, ...(sum && { size: `+${sum.added} −${sum.removed} · ${plural(sum.files, "file")}` }) };
}

const useUnlocked = (card: FlowCard, projects: Project[]): Unlocked[] => unlockedBy(card, useContext(FlowBoardContext)?.columns.next ?? [], projects);

const startable = (unlocked: Unlocked[]) => unlocked.filter(({ also }) => also.length === 0).length;

const unlocksText = (count: number) => `Merging unlocks ${plural(count, "issue")}`;

export function UnlocksLine({ card, projects }: { card: FlowCard; projects: Project[] }) {
  const count = startable(useUnlocked(card, projects));
  return count === 0 ? null : <p className="text-xs leading-[normal] text-(--flow-accent-text)">{unlocksText(count)}</p>;
}

function FactRows({ facts }: { facts: Fact[] }) {
  return (
    <ul className="flex flex-col gap-1.5">
      {facts.map(({ tone, text }) => (
        <li key={text} className={`flex gap-2 text-xs leading-4 ${TONES[tone].text}`}>
          <StatusMark path={TONES[tone].path} className={TONES[tone].mark} />
          <span className="min-w-0 break-words">{text}</span>
        </li>
      ))}
    </ul>
  );
}

function Verdict({ facts }: { facts: Fact[] }) {
  const { tone, text } = verdictOf(facts);
  return (
    <p role="status" data-verdict={tone} className={`text-[13px] leading-[18px] font-semibold ${tone === "ok" ? "text-(--flow-ok)" : TONES[tone].text}`}>
      {text}
    </p>
  );
}

function Bar({ file, most }: { file: FileChange; most: number }) {
  const share = (lines: number | null) => ({ width: `${most === 0 ? 0 : ((lines ?? 0) / most) * 100}%` });
  return (
    <span aria-hidden className="flex h-1.5 w-16 shrink-0 gap-px overflow-hidden rounded-[2px] bg-(--flow-raised)">
      <span className="bg-(--flow-ok)" style={share(file.added)} />
      <span className="bg-(--flow-err)" style={share(file.removed)} />
    </span>
  );
}

function Files({ workspace, files, overlaps }: { workspace: string; files: FileChange[]; overlaps: Overlap[] }) {
  const { openChanges } = useShell();
  const showCard = useShowCard();
  const { shown, more } = filesOf(files);
  const most = Math.max(...shown.map((file) => (file.added ?? 0) + (file.removed ?? 0)));
  const others = [...new Map(overlaps.flatMap(({ cards }) => cards).map((card) => [card.key, card])).values()];
  return (
    <div className="flex flex-col">
      {shown.map((file) => {
        const { dir, name } = splitPath(file.path);
        const cards = overlaps.find(({ path }) => path === file.path)?.cards;
        const also = cards && `also in ${cards.map(nameOf).join(", ")}`;
        const lines = file.added === null ? "binary" : `+${file.added} −${file.removed ?? 0}`;
        return (
          <button
            key={file.path}
            type="button"
            title={file.path}
            aria-label={[file.path, lines, also].filter(Boolean).join(", ")}
            onClick={() => openChanges(workspace, file.path)}
            className="group/file flex cursor-pointer flex-col gap-0.5 border-t border-(--flow-border) px-0.5 py-1.5 text-left leading-[normal] max-md:py-3"
          >
            <span className="flex w-full items-center gap-3">
              <span className={`flex min-w-0 flex-1 ${MONO}`}>
                <span className="min-w-0 truncate text-(--flow-dim)">{dir}</span>
                <span className="max-w-full shrink-0 truncate text-(--flow-text) group-hover/file:underline">{name}</span>
              </span>
              <Bar file={file} most={most} />
              <span className={`w-20 shrink-0 text-right text-(--flow-muted) ${MONO}`}>{lines}</span>
            </span>
            {also && <span className="text-[11px] text-(--flow-warn)">{also}</span>}
          </button>
        );
      })}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t border-(--flow-border) px-0.5 pt-2 text-xs empty:hidden">
        {more > 0 && (
          <button type="button" onClick={() => openChanges(workspace)} className="cursor-pointer text-(--flow-muted) hover:text-(--flow-text) hover:underline max-md:py-2">
            {`${more} smaller ${more === 1 ? "file" : "files"}`}
          </button>
        )}
        {others.map((one) => (
          <button key={one.key} type="button" title={titleOf(one)} onClick={() => showCard(one.key)} className="cursor-pointer text-(--flow-muted) hover:text-(--flow-text) hover:underline max-md:py-2">
            {`Look at ${nameOf(one)}`}
          </button>
        ))}
      </div>
    </div>
  );
}

function Unlocks({ unlocked }: { unlocked: Unlocked[] }) {
  const count = startable(unlocked);
  if (unlocked.length === 0) return null;
  const said = count > 0 ? unlocksText(count) : "Merging unlocks nothing on its own";
  return (
    <div className="flex flex-col gap-1.5">
      <p className={`text-xs font-semibold ${count > 0 ? "text-(--flow-accent-text)" : "text-(--flow-muted)"}`}>{said}</p>
      <ul aria-label={said} className="flex flex-col gap-1 text-xs leading-[17px]">
        {unlocked.slice(0, NAMED).map(({ card, also }) => (
          <li key={card.key} className="flex gap-2">
            <span className={`shrink-0 text-(--flow-muted) ${MONO}`}>#{card.issue}</span>
            <span className="min-w-0 flex-1 break-words">{titleOf(card)}</span>
            {also.length > 0 && <span className="shrink-0 text-(--flow-warn)">{`still after ${also.join(", ")}`}</span>}
          </li>
        ))}
        {unlocked.length > NAMED && <li className="text-(--flow-muted)">{`and ${unlocked.length - NAMED} more`}</li>}
      </ul>
    </div>
  );
}

export function MergeBrief({ card, projects }: { card: FlowCard; projects: Project[] }) {
  const { workspace, facts, files, size, overlaps } = useBrief(card);
  const unlocked = useUnlocked(card, projects);
  return (
    <section aria-labelledby="flow-merge-head" className="flex flex-col gap-2.5 pt-1.5 pb-3">
      <div className="flex items-baseline gap-2 leading-[normal]">
        <h3 id="flow-merge-head" className="text-[14px] font-semibold text-(--flow-text)">
          Before you merge
        </h3>
        {size && <span className={`min-w-0 truncate text-(--flow-dim) ${MONO}`}>{size}</span>}
      </div>
      <div className="flex flex-col gap-2">
        <Verdict facts={facts} />
        <FactRows facts={facts} />
      </div>
      {workspace !== undefined && files.length > 0 && <Files workspace={workspace} files={files} overlaps={overlaps} />}
      <Unlocks unlocked={unlocked} />
    </section>
  );
}

export function MergeCheck({ card, projects }: { card: FlowCard; projects: Project[] }) {
  const { facts, size } = useBrief(card);
  const unlocked = useUnlocked(card, projects);
  const count = startable(unlocked);
  return (
    <div data-merge-check className="mt-3 flex h-36 flex-col gap-2 overflow-y-auto border-t border-(--flow-border) pt-3 font-flow">
      <div className="flex flex-wrap items-baseline gap-x-2">
        <Verdict facts={facts} />
        {size && <span className={`ml-auto text-(--flow-muted) ${MONO}`}>{size}</span>}
      </div>
      <FactRows facts={facts} />
      {count > 0 && <p className="text-xs text-(--flow-accent-text)">{unlocksText(count)}</p>}
    </div>
  );
}
