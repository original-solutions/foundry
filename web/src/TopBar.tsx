import { Link, useRouterState } from "@tanstack/react-router";
import type { ReactNode } from "react";
import type { FactoryStatus } from "./api";
import { lensOf } from "./Board";
import { SparkIcon } from "./FirstPrompt";
import type { MachineView } from "./fleet";
import { jumpKey, SearchIcon } from "./JumpPalette";
import { Mark } from "./Mark";
import { button } from "./Modal";
import { needing } from "./needing";
import { SettingsIcon } from "./ThemeButton";

/** Whether any listed machine has a release waiting: the Settings link's dot. */
export const releaseWaiting = (machines: MachineView[]): boolean => machines.some((m) => m.listed && m.sample?.update_ready);

/** How many runs are held up across every project's factory. */
export const heldUp = (factory: Record<string, FactoryStatus> | undefined): number => Object.values(factory ?? {}).reduce((n, status) => n + status.held_up.length, 0);

/** The three marks on the places: how many terminals need you, how many runs are held up, how many machines are offline. */
export const navMarks = (machines: MachineView[], factory: Record<string, FactoryStatus> | undefined) => ({
  needs: needing(machines).length,
  held: heldUp(factory),
  offline: machines.filter((m) => m.status === "offline").length,
});

const destination = "relative hidden items-center gap-1.5 rounded-md px-2.5 py-1 text-sm font-medium transition-colors md:flex";

/**
 * The bar across the top of every page: the app's name, the three places to look (the board, the
 * factory and the machines, the page you are on marked), Jump to and New task, and Settings at the
 * right. The board carries how many terminals need you, the factory how many runs are held up, the
 * machines a dot while one is offline, and Settings a dot while a release waits (its link then goes
 * to Settings → Machines, where the checklist installs it). Below `md` it keeps the mark and the
 * three buttons: the phone bar (`PhoneNav`) carries the places.
 */
export function TopBar({ machines, factory, onJump, onCreate }: { machines: MachineView[]; factory: Record<string, FactoryStatus> | undefined; onJump: () => void; onCreate: () => void }) {
  const path = useRouterState({ select: (s) => s.location.pathname });
  const { needs, held, offline } = navMarks(machines, factory);
  const release = releaseWaiting(machines);
  const on = (current: boolean) => (current ? "bg-neutral-700 text-neutral-50" : "text-neutral-400 hover:text-neutral-200");
  const onBoard = lensOf(path) !== undefined;
  const here = (current: boolean) => (current ? ("page" as const) : undefined);
  return (
    <header className="flex shrink-0 items-center gap-1 border-b border-neutral-800 bg-neutral-900 px-3 py-2 text-neutral-100">
      <Link to="/" aria-label="Foundry" className="flex shrink-0 items-center gap-1.5 rounded pr-2 text-lg font-semibold">
        <Mark className="size-3.5 shrink-0 text-emerald-400" />
        <span className="hidden md:inline">Foundry</span>
      </Link>
      <nav aria-label="Foundry" className="contents">
        <Link to="/" aria-current={here(onBoard)} className={`${destination} ${on(onBoard)}`}>
          Board
          {needs > 0 && (
            <>
              <Badge tone="bg-amber-400 text-neutral-950">{needs}</Badge>
              <span className="sr-only">
                , {needs} {needs === 1 ? "needs" : "need"} you
              </span>
            </>
          )}
        </Link>
        <Link to="/factory" aria-current={here(path === "/factory")} className={`${destination} ${on(path === "/factory")}`}>
          Factory
          {held > 0 && (
            <>
              <Badge tone="bg-neutral-700 text-neutral-200">{held}</Badge>
              <span className="sr-only">, {held} held up</span>
            </>
          )}
        </Link>
        <Link to="/machines" aria-current={here(path === "/machines")} className={`${destination} ${on(path === "/machines")}`}>
          Machines
          {offline > 0 && (
            <>
              <span aria-hidden="true" className="size-1.5 rounded-full bg-red-400" />
              <span className="sr-only">, {offline} offline</span>
            </>
          )}
        </Link>
      </nav>
      <div className="ml-auto flex shrink-0 items-center gap-1">
        <button type="button" aria-label="Jump to" title={`Jump to (${jumpKey})`} onClick={onJump} className="flex items-center gap-1.5 rounded p-1 text-sm text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 md:px-2">
          <SearchIcon className="size-4" />
          <span aria-hidden="true" className="hidden md:inline">
            Jump to
          </span>
          <kbd aria-hidden="true" className="hidden rounded border border-neutral-700 px-1 font-mono text-[11px] text-neutral-500 md:inline">
            {jumpKey}
          </kbd>
        </button>
        <button type="button" onClick={onCreate} className={`${button} flex items-center gap-1 whitespace-nowrap`}>
          <SparkIcon className="size-3 text-emerald-400" />
          New task
        </button>
        <Link
          to={release ? "/settings/$category" : "/settings"}
          params={release ? { category: "machines" } : undefined}
          aria-label={release ? "Settings, release waiting" : "Settings"}
          title={release ? "Settings: a release is waiting" : "Settings"}
          className="relative rounded p-1 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200"
        >
          <SettingsIcon />
          {release && <span aria-hidden="true" className="absolute top-0.5 right-0.5 size-2 rounded-full bg-sky-300" />}
        </Link>
      </div>
    </header>
  );
}

/** A count beside a destination's name; its words are read by the link's own screen-reader text. */
function Badge({ tone, children }: { tone: string; children: ReactNode }) {
  return (
    <span aria-hidden="true" className={`min-w-4 rounded-full px-1 text-center text-[10px] leading-4 font-semibold tabular-nums ${tone}`}>
      {children}
    </span>
  );
}
