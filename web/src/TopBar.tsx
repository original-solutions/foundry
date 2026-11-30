import { Link, useRouterState } from "@tanstack/react-router";
import type { ReactNode, Ref } from "react";
import type { FactoryStatus } from "./api";
import type { FleetAlertsSummary } from "./attention/AttentionList";
import { lensOf } from "./Board";
import { sessionsKey } from "./collapsed";
import { SparkIcon } from "./FirstPrompt";
import type { MachineView } from "./fleet";
import { jumpKey, SearchIcon } from "./JumpPalette";
import { Mark } from "./Mark";
import { button, viewLook } from "./Modal";
import { needing } from "./needing";
import { SessionsIcon } from "./SessionList";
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

/** What a place carries: how many terminals need you, how many runs are held up, or whether a machine is offline. */
export type PlaceMark = "needs" | "held" | "offline";

/** Where the three places are. */
export type PlacePath = "/" | "/factory" | "/machines";

/** The three places both bars name, in order: where each goes, what it carries, and the paths it is the current page on. */
export const places: { to: PlacePath; name: string; mark: PlaceMark; current: (path: string) => boolean }[] = [
  { to: "/", name: "Board", mark: "needs", current: (path) => lensOf(path) !== undefined },
  { to: "/factory", name: "Factory", mark: "held", current: (path) => path === "/factory" },
  { to: "/machines", name: "Machines", mark: "offline", current: (path) => path === "/machines" },
];

/** Whether `path` is the place at `to`'s page, by the same rule both bars mark it with. */
export const onPlace = (to: PlacePath, path: string): boolean => places.some((place) => place.to === to && place.current(path));

/** The colours of a place's count: amber on the board, muted on the factory. The machines carry a dot, not a count. */
export const markTone: Record<PlaceMark, string> = { needs: "bg-amber-400 text-neutral-950", held: "bg-neutral-700 text-neutral-200", offline: "bg-red-400" };

/** What a screen reader hears for a place's mark of `n`. */
export const markWords = (mark: PlaceMark, n: number): string => (mark === "needs" ? `${n} ${n === 1 ? "needs" : "need"} you` : mark === "held" ? `${n} held up` : `${n} offline`);

const destination = "relative hidden items-center gap-1.5 rounded-md px-2.5 py-1 text-sm font-medium transition-colors md:flex";

/**
 * The bar across the top of every page: the app's name, the three places to look (the board, the
 * factory and the machines, the page you are on marked), Jump to and New task, and Settings at the
 * right. The board carries how many terminals need you and a grey dot while the fleet has alerts
 * (`alerts`: how many, or that they could not be read; the board's Fleet alerts group lists them), the factory how many runs are held up, the
 * machines a dot while one is offline, and Settings a dot while a release waits (its link then goes
 * to Settings → Machines, where the checklist installs it). Beside Jump to, the Sessions button
 * (with its key) opens or closes the list of every terminal (`SessionList`); `sessionsOpen` says
 * whether it shows, and `sessionsButton` is the ref the list gives the focus back to. Below `md` it keeps the mark and the
 * three buttons: the phone bar (`PhoneNav`) carries the places and Sessions.
 */
export function TopBar({
  machines,
  factory,
  alerts,
  sessionsOpen,
  sessionsButton,
  onSessions,
  onJump,
  onCreate,
}: {
  machines: MachineView[];
  factory: Record<string, FactoryStatus> | undefined;
  alerts: FleetAlertsSummary;
  sessionsOpen: boolean;
  sessionsButton?: Ref<HTMLButtonElement>;
  onSessions: () => void;
  onJump: () => void;
  onCreate: () => void;
}) {
  const path = useRouterState({ select: (s) => s.location.pathname });
  const marks = navMarks(machines, factory);
  const release = releaseWaiting(machines);
  return (
    <header className="flex shrink-0 items-center gap-1 border-b border-neutral-800 bg-neutral-900 px-3 py-2 text-neutral-100">
      <Link to="/" aria-label="Foundry" className="flex shrink-0 items-center gap-1.5 rounded pr-2 text-lg font-semibold">
        <Mark className="size-3.5 shrink-0 text-emerald-400" />
        <span className="hidden md:inline">Foundry</span>
      </Link>
      <nav aria-label="Foundry" className="contents">
        {places.map((place) => {
          const current = place.current(path);
          const n = marks[place.mark];
          return (
            <Link key={place.to} to={place.to} aria-current={current ? "page" : undefined} className={`${destination} ${current ? viewLook.on : viewLook.off}`}>
              {place.name}
              {n > 0 && (
                <>
                  {place.mark === "offline" ? <span aria-hidden="true" className={`size-1.5 rounded-full ${markTone.offline}`} /> : <Badge tone={markTone[place.mark]}>{n}</Badge>}
                  <span className="sr-only">, {markWords(place.mark, n)}</span>
                </>
              )}
              {place.mark === "needs" && alerts.present && (
                <>
                  <span aria-hidden="true" className="size-1.5 rounded-full bg-neutral-400" />
                  <span className="sr-only">{alerts.failed ? ", fleet alerts could not be read" : `, ${alerts.count} fleet ${alerts.count === 1 ? "alert" : "alerts"}`}</span>
                </>
              )}
            </Link>
          );
        })}
      </nav>
      <div className="ml-auto flex shrink-0 items-center gap-1">
        <button
          ref={sessionsButton}
          type="button"
          aria-expanded={sessionsOpen}
          title={`Every terminal by state (${sessionsKey})`}
          onClick={onSessions}
          className="hidden items-center gap-1.5 rounded p-1 text-sm text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 md:flex md:px-2"
        >
          <SessionsIcon className="size-4" />
          Sessions
          <kbd aria-hidden="true" className="rounded border border-neutral-700 px-1 font-mono text-[11px] text-neutral-500">
            {sessionsKey}
          </kbd>
        </button>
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
