import { Link, useParams, useRouterState } from "@tanstack/react-router";
import { useFleetView } from "../FleetView";
import type { MachineHeld } from "../api";
import { offlineCount, waitingCliUpdates, waitingReleases, type MachineView } from "../fleet";
import { useShell } from "../pages";
import { useOnFlow } from "../routing";
import { useFlowAttention } from "./attention";
import { LucideFactory, LucidePlus, LucideSearch } from "./icons";
import type { FlowBoard } from "./place";

type PlaceMark = "needs" | "offline";

const markWords = (mark: PlaceMark, n: number): string => (mark === "needs" ? `${n} ${n === 1 ? "needs" : "need"} you` : `${n} offline`);

export function updateWaiting(machines: MachineView[], held: Record<string, MachineHeld>): string | undefined {
  if (waitingReleases(machines).length > 0) return "release waiting";
  return waitingCliUpdates(machines, held).some(({ machine }) => machine.status !== "offline") ? "CLI update waiting" : undefined;
}

export const needsMark = "min-w-4 rounded-full px-1 text-center text-[10px] leading-4 font-semibold tabular-nums bg-amber-400 text-neutral-950";

const countCorner = "max-md:absolute max-md:-top-3 max-md:left-full max-md:-translate-x-1/2";

const dot = "size-1.5 rounded-full max-md:absolute max-md:top-0 max-md:-right-2";

export type FlowNeeds = { count: number; unread: boolean; words: string | undefined };

export function useFlowNeeds(board: FlowBoard): FlowNeeds {
  const count = board.columns.need.length;
  const unread = useFlowAttention().error !== null;
  return { count, unread, words: unread ? "could not read what needs you" : count > 0 ? markWords("needs", count) : undefined };
}

const link = (on: boolean, phoneNav: boolean) =>
  `relative flex items-center${phoneNav ? " max-md:hidden" : ""} gap-1.5 rounded text-[13px] ${on ? "font-semibold text-(--flow-text)" : "font-normal text-(--flow-muted) hover:text-(--flow-text)"}`;

export function FlowTopBar({ needs }: { needs: FlowNeeds }) {
  const { machines, state } = useFleetView();
  const { openJump, openCreate } = useShell();
  const path = useRouterState({ select: (s) => s.location.pathname });
  const offline = offlineCount(machines);
  const waiting = updateWaiting(machines, state.held);
  const onFlow = useOnFlow();
  const phoneNav = useParams({ strict: false }).terminalId === undefined;
  return (
    <header className="flex h-14 shrink-0 items-center justify-between gap-4 max-md:gap-2 border-b border-(--flow-border) bg-(--flow-bg) px-6 font-flow max-md:px-4 leading-[normal] text-(--flow-text)">
      <nav aria-label="Foundry" className="flex min-w-0 items-center gap-7 max-lg:gap-4 max-md:gap-3">
        <Link to="/" aria-label="Foundry" className={`flex shrink-0 items-center gap-2 text-[15px] font-semibold text-(--flow-text)${phoneNav ? "" : " max-md:hidden"}`}>
          <LucideFactory className="size-4.5 flow-accent-icon" />
          <span aria-hidden>Foundry</span>
        </Link>
        <Link to="/" aria-label={needs.words ? `Flow, ${needs.words}` : "Flow"} className={link(onFlow, phoneNav)}>
          Flow
          {!onFlow && needs.words && (
            <span aria-hidden className={`${needsMark} ${countCorner}`}>
              {needs.unread ? "!" : needs.count}
            </span>
          )}
        </Link>
        <Link to="/machines" className={link(!onFlow && path.startsWith("/machines"), phoneNav)}>
          Machines
          {offline > 0 && (
            <>
              <span aria-hidden className={`${dot} bg-(--flow-err)`} />
              <span className="sr-only">, {markWords("offline", offline)}</span>
            </>
          )}
        </Link>
        <Link to="/director" className={link(!onFlow && path.startsWith("/director"), phoneNav)}>
          Director
        </Link>
        <Link to={waiting ? "/settings/$category" : "/settings"} params={waiting ? { category: "machines" } : undefined} aria-label={waiting ? `Settings, ${waiting}` : "Settings"} className={link(!onFlow && path.startsWith("/settings"), phoneNav)}>
          Settings
          {waiting && <span aria-hidden className={`${dot} bg-(--flow-accent)`} />}
        </Link>
      </nav>
      <div className="flex shrink-0 items-center gap-2.5 max-md:gap-2">
        <button
          type="button"
          aria-label="Jump to"
          onClick={openJump}
          className="flex h-8 items-center gap-2 rounded-md bg-(--flow-card) px-2.5 outline-1 outline-offset-[-0.5px] not-focus-visible:outline-(--flow-border) outline-solid text-[13px] text-(--flow-dim) hover:text-(--flow-muted) md:w-48 lg:w-70 max-md:size-[38px] max-md:justify-center max-md:rounded-lg max-md:px-0"
        >
          <LucideSearch className="size-3.5 shrink-0 max-md:size-4.5" />
          <span className="hidden flex-1 text-left md:inline">Jump to anything</span>
          <kbd className="hidden md:inline font-flow-mono text-[11px]">⌘K</kbd>
        </button>
        <button
          type="button"
          aria-label="New task"
          onClick={() => openCreate()}
          className="flex h-8 items-center gap-1.5 rounded-md bg-(--flow-accent) px-3 text-[13px] font-semibold text-(--flow-on-accent) hover:opacity-90 max-md:size-[38px] max-md:justify-center max-md:gap-0 max-md:rounded-lg max-md:px-0"
        >
          <LucidePlus className="size-3.5 max-md:size-5" />
          <span className="max-md:hidden">New task</span>
        </button>
      </div>
    </header>
  );
}
