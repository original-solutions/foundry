import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useContext, useEffect, useRef } from "react";
import { useLeaving } from "./Archive";
import { changesQuery, GLANCE_EVERY } from "./changesRead";
import { findKey } from "./FindBar";
import { totals } from "./changes";
import { branchOf, newestHostSessions, type Located } from "./fleet";
import { titleOf } from "./flow/cardText";
import { idOf } from "./flow/changes";
import { COLUMN_NAMES, type FlowCard } from "./flow/place";
import { findCardForTerminal, recordViewed } from "./flow/recent";
import { StageDot } from "./flow/RecentStrip";
import { FlowBoardContext } from "./flow/useFlowBoard";
import { machineQuery } from "./api";
import { buildingNow, issueShown } from "./factory";
import { KeyboardButton, Keyboards } from "./HostRunCard";
import { LineCounts } from "./LineCounts";
import { useWidth } from "./media";
import { pollEvery } from "./poll";
import { jumpKey, SearchIcon } from "./JumpPalette";
import { button, pressed } from "./Modal";
import { NextSteps, offersNext } from "./NextSteps";
import { refocusTerminal } from "./panes";
import { words } from "./labels";
import { reply } from "./reply";
import { StepsIcon } from "./StepsPanel";
import { TabStrip } from "./TabStrip";
import { TerminalMenuButton } from "./TerminalMenu";
import { ProjectFace } from "./ProjectFace";
import { ShipChip } from "./ShipLine";

export const splitKey = jumpKey === "⌘K" ? "⌘\\" : "Ctrl \\";

export type Fit = "wide" | "snug" | "tight";

export function headerFit(width: number | undefined): Fit {
  if (width === undefined || width >= WIDE) return "wide";
  return width >= SNUG ? "snug" : "tight";
}

const WIDE = 1120;
const SNUG = 640;

function useViewed(card: FlowCard | undefined, terminal: string | undefined, focused: boolean) {
  const recorded = useRef<string>(undefined);
  useEffect(() => {
    if (!focused) recorded.current = undefined;
    else if (card) {
      const viewing = `${terminal} ${idOf(card)}`;
      if (recorded.current === viewing) return;
      recorded.current = viewing;
      recordViewed(card, titleOf(card));
    }
  }, [card, terminal, focused]);
}

function StageLink({ card, worded }: { card: FlowCard; worded: boolean }) {
  return (
    <Link
      to="/"
      search={{ card: card.key }}
      state={{ focusCard: true }}
      title="Show this card on Flow"
      className={`flex shrink-0 items-center gap-1.5 rounded-full border border-neutral-700 text-xs whitespace-nowrap text-neutral-300 hover:bg-neutral-800 hover:text-neutral-100 ${worded ? "px-2 py-0.5 pointer-coarse:h-10 pointer-coarse:px-3" : "justify-center p-1.5 pointer-coarse:size-10"}`}
    >
      <StageDot column={card.column} />
      <span className={worded ? undefined : "sr-only"}>{COLUMN_NAMES[card.column]}</span>
    </Link>
  );
}

export function TerminalHeader({
  id,
  located,
  onJump,
  onChanges,
  onSteps,
  stepsOpen = false,
  onFind,
  finding = false,
  onSplit,
  onClosePane,
  beside = false,
  changed = none,
}: {
  id?: string;
  located?: Located;
  onJump: () => void;
  onChanges: (workspace: string) => void;
  onSteps?: (keyboard: boolean) => void;
  stepsOpen?: boolean;
  onFind?: () => void;
  finding?: boolean;
  onSplit?: () => void;
  onClosePane?: () => void;
  beside?: boolean;
  changed?: Set<string>;
}) {
  const { data: here } = useQuery(machineQuery);
  const bar = useRef<HTMLElement>(null);
  const fit = headerFit(useWidth(bar));
  const apart = !!onClosePane || fit === "tight";
  const { sessions, factory } = useContext(Keyboards);
  const held = located?.relay && id ? newestHostSessions(sessions).find((s) => s.session === id) : undefined;
  const task = held?.task;
  const run = task?.kind === "factory" ? Object.values(factory ?? {}).flatMap((s) => s.runs).find((r) => r.run === task.run) : undefined;
  const building = buildingNow(run);
  const issue = located?.workspace.factory?.issue;
  const issueUrl = located?.workspace.factory?.url;
  const board = useContext(FlowBoardContext);
  const card = board && findCardForTerminal(board, id, located?.workspace.id);
  useViewed(card, id, !beside);
  return (
    <header
      ref={bar}
      aria-label={beside ? "Terminal beside" : "Open terminal"}
      className={`relative min-h-11 min-w-0 flex-1 flex-wrap items-center ${fit === "tight" ? "gap-x-2" : "gap-x-3"} border-b border-neutral-800 bg-neutral-900 px-3 text-sm ${apart ? "" : "md:flex-nowrap"} ${beside ? "hidden opacity-60 transition-opacity hover:opacity-100 md:flex" : "flex"}`}
    >
      {onClosePane && !beside && <span aria-hidden="true" className="absolute inset-x-0 bottom-0 h-0.5 bg-sky-400/70" />}
      {located ? (
        <>
          <div className={`flex h-11 min-w-0 flex-1 items-center gap-2 ${apart ? "" : "md:max-w-96 md:grow-0 md:basis-auto"}`}>
            <ProjectFace project={located.workspace.project} className="size-4 text-[8px] max-md:hidden" />
            <span className="max-w-[16ch] shrink-0 truncate text-neutral-300" title={located.workspace.project}>
              {located.workspace.project}
            </span>
            <span aria-hidden="true" className="text-neutral-600">
              /
            </span>
            <span className="truncate font-medium text-neutral-100" title={`${branchOf(located.workspace)} · ${located.workspace.project}`}>
              {located.workspace.name}
            </span>
            {fit === "wide" && (
              <span className="shrink-0 text-xs text-neutral-500" title={`Runs on ${located.machine.name}`}>
                {located.machine.name}
              </span>
            )}
          </div>
          {issue !== undefined &&
            (issueUrl ? (
              <a href={issueUrl} target="_blank" rel="noreferrer" aria-label={`Issue ${issueShown(issue)}`} className="shrink-0 text-xs text-sky-300 hover:underline">
                {issueShown(issue)}
              </a>
            ) : (
              <span className="shrink-0 text-xs text-neutral-300">{issueShown(issue)}</span>
            ))}
          {card && <StageLink card={card} worded={fit !== "tight"} />}
          <ShipChip located={located} />
          {id && !located.relay ? <TabStrip workspace={located.workspace} machine={located.machine} active={id} changed={changed} apart={apart} /> : <span className="flex-1" />}
          {id && !located.relay && !onClosePane && fit === "wide" && offersNext(located, here) && (
            <div className="hidden pointer-fine:contents">
              <NextSteps workspace={located.workspace.id} name={located.name} send={(prompt) => reply(id, prompt)} look="header" />
            </div>
          )}
          {fit !== "tight" && !located.relay && <ChangesButton workspace={located.workspace.id} onClick={() => onChanges(located.workspace.id)} worded={fit === "wide"} />}
          {onSteps && !located.relay && fit !== "tight" && (
            <button
              type="button"
              aria-label="Steps"
              aria-pressed={stepsOpen}
              title="Every prompt, tool and question of this session, turn by turn"
              onClick={(event) => onSteps(event.detail === 0)}
              className={`flex shrink-0 items-center gap-1.5 ${button} ${pressed}`}
            >
              <StepsIcon className="size-3.5" />
              <span className={fit === "wide" ? undefined : "sr-only"}>Steps</span>
            </button>
          )}
          {held && <KeyboardButton session={held} building={building} />}
          {onFind && (
            <button
              type="button"
              aria-label="Find"
              aria-pressed={finding}
              title={`Find in this terminal's scrollback (${findKey})`}
              onClick={onFind}
              className={`hidden shrink-0 rounded p-1.5 md:block ${finding ? "bg-sky-400/10 text-sky-200" : "text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200"}`}
            >
              <FindIcon className="size-4" />
            </button>
          )}
        </>
      ) : (
        <span className="flex-1 text-neutral-500">Terminal</span>
      )}
      {onSplit && (
        <button
          type="button"
          aria-label="Open beside"
          title={`Open another terminal beside this one (${splitKey})`}
          onClick={onSplit}
          className="hidden rounded p-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 md:block"
        >
          <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
            <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
            <path d="M8 2.5v11" />
          </svg>
        </button>
      )}
      {onClosePane && (
        <button
          type="button"
          aria-label="Close pane"
          title="Close this side (the terminal keeps running)"
          onClick={() => {
            onClosePane();
            refocusTerminal();
          }}
          className="hidden rounded p-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 md:block"
        >
          <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
            <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
            <path d="M6 6l4 4M10 6l-4 4" strokeLinecap="round" />
          </svg>
        </button>
      )}
      {id && <TerminalMenuButton id={id} />}
      <button
        type="button"
        aria-label="Jump to"
        title={`Jump to (${jumpKey})`}
        onClick={onJump}
        className="-mr-1 shrink-0 rounded p-1.5 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 pointer-coarse:p-3 md:hidden"
      >
        <SearchIcon className="size-4" />
      </button>
    </header>
  );
}

const none = new Set<string>();

function ChangesButton({ workspace, onClick, worded }: { workspace: string; onClick: () => void; worded: boolean }) {
  const leaving = useLeaving(workspace);
  const { data } = useQuery({ ...changesQuery(workspace), enabled: (query) => !leaving && query.state.data !== undefined, refetchInterval: pollEvery(GLANCE_EVERY, true), retry: false });
  const t = data && !leaving && totals(data);
  return (
    <button
      type="button"
      onClick={onClick}
      title={words.changes}
      className={`flex shrink-0 items-center gap-1.5 ${button}`}
    >
      <svg viewBox="0 0 16 16" className="size-3.5" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
        <path d="M8 2.5v6M5 5.5h6M5 12.5h6" strokeLinecap="round" />
      </svg>
      <span className={worded ? undefined : "sr-only"}>Changes</span>
      {t && t.files > 0 && (
        <span className="font-mono">
          <LineCounts added={t.added} removed={t.removed} />
        </span>
      )}
    </button>
  );
}

function FindIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
      <path d="M2 3.5h10M2 7h5M2 10.5h3.5" strokeLinecap="round" />
      <circle cx="10.5" cy="10" r="2.75" />
      <path d="M12.5 12l1.75 1.75" strokeLinecap="round" />
    </svg>
  );
}
