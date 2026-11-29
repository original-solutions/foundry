import { Link, useRouterState } from "@tanstack/react-router";
import type { ReactNode } from "react";
import type { FactoryStatus } from "./api";
import { BoardIcon, MachinesIcon } from "./Board";
import { FactoryIcon } from "./FactoryMark";
import type { MachineView } from "./fleet";
import { markTone, markWords, navMarks, type PlaceMark, type PlacePath, places } from "./TopBar";

const icons: Record<PlacePath, ReactNode> = { "/": <BoardIcon />, "/factory": <FactoryIcon className="size-3.5" />, "/machines": <MachinesIcon /> };

const item = "relative flex flex-col items-center gap-1 pt-2 pb-1.5 text-[11px] font-medium transition-colors";

/**
 * The bar at the bottom of a phone, in reach of a thumb, with the places the top bar names on a
 * wide screen: the board (marked with how many terminals need you), the factory (with how many
 * runs are held up) and the machines (with a dot while one is offline), each a link whose page is
 * marked, and the workspaces, which open as a drawer.
 */
export function PhoneNav({ machines, factory, stale, onMenu }: { machines: MachineView[]; factory: Record<string, FactoryStatus> | undefined; stale?: boolean; onMenu: () => void }) {
  const path = useRouterState({ select: (s) => s.location.pathname });
  const marks = navMarks(machines, factory);
  return (
    <nav aria-label="Home" data-fleet data-stale={stale || undefined} className="grid shrink-0 grid-cols-4 border-t border-neutral-800 bg-neutral-900 pb-[env(safe-area-inset-bottom)] md:hidden">
      {places.map((place) => (
        <Tab key={place.to} to={place.to} name={place.name} on={place.current(path)} icon={icons[place.to]} mark={place.mark} n={marks[place.mark]} />
      ))}
      <button type="button" aria-controls="sidebar" onClick={onMenu} className={`${item} text-neutral-500 hover:text-neutral-200`}>
        <span className="[&>svg]:size-5">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
            <path d="M2 4h12M2 8h12M2 12h12" />
          </svg>
        </span>
        <span>Workspaces</span>
      </button>
    </nav>
  );
}

/** One tab: a link, its page marked, with its mark (a count, or a red dot on the machines) and the words for it. */
function Tab({ to, name, on, icon, mark, n }: { to: PlacePath; name: string; on: boolean; icon: ReactNode; mark: PlaceMark; n: number }) {
  return (
    <Link to={to} aria-current={on ? "page" : undefined} className={`${item} ${on ? "text-neutral-50" : "text-neutral-500 hover:text-neutral-200"}`}>
      {on && <span aria-hidden="true" className="absolute inset-x-6 top-0 h-0.5 rounded-full bg-neutral-100" />}
      <span className="relative [&>svg]:size-5">
        {icon}
        {n > 0 && mark !== "offline" && (
          <span aria-hidden="true" className={`absolute -top-1.5 -right-3 min-w-4 rounded-full px-1 text-center text-[10px] leading-4 font-semibold tabular-nums ${markTone[mark]}`}>
            {n}
          </span>
        )}
        {n > 0 && mark === "offline" && <span aria-hidden="true" className={`absolute -top-0.5 -right-1.5 size-2 rounded-full ${markTone.offline}`} />}
      </span>
      <span>
        {name}
        {n > 0 && <span className="sr-only">, {markWords(mark, n)}</span>}
      </span>
    </Link>
  );
}
