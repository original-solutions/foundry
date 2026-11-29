import { Link, useRouterState } from "@tanstack/react-router";
import type { ReactNode } from "react";
import type { FactoryStatus } from "./api";
import { BoardIcon, MachinesIcon } from "./Board";
import { FactoryIcon } from "./FactoryMark";
import type { MachineView } from "./fleet";
import { needing } from "./needing";
import { heldUp } from "./TopBar";

const item = "relative flex flex-col items-center gap-1 pt-2 pb-1.5 text-[11px] font-medium transition-colors";

/**
 * The bar at the bottom of a phone, in reach of a thumb, with the places the top bar names on a
 * wide screen: the board (marked with how many terminals need you), the factory (with how many
 * runs are held up) and the machines (with a dot while one is offline), each a link whose page is
 * marked, and the workspaces, which open as a drawer.
 */
export function PhoneNav({ machines, factory, onMenu }: { machines: MachineView[]; factory: Record<string, FactoryStatus> | undefined; onMenu: () => void }) {
  const path = useRouterState({ select: (s) => s.location.pathname });
  const needs = needing(machines).length;
  const held = heldUp(factory);
  const offline = machines.filter((m) => m.status === "offline").length;
  const onBoard = path === "/" || path === "/shipping" || path === "/timeline";
  return (
    <nav aria-label="Home" className="grid shrink-0 grid-cols-4 border-t border-neutral-800 bg-neutral-900 pb-[env(safe-area-inset-bottom)] md:hidden">
      <Tab to="/" name="Board" on={onBoard} icon={<BoardIcon />} count={needs} tone="bg-amber-400 text-neutral-950" words={`${needs} ${needs === 1 ? "needs" : "need"} you`} />
      <Tab to="/factory" name="Factory" on={path === "/factory"} icon={<FactoryIcon className="size-3.5" />} count={held} tone="bg-neutral-700 text-neutral-200" words={`${held} held up`} />
      <Tab to="/machines" name="Machines" on={path === "/machines"} icon={<MachinesIcon />} dot={offline > 0} words={`${offline} offline`} />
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

/** One tab: a link, its page marked, with a count (amber on the board, muted on the factory) or a red dot, and the words for it. */
function Tab({ to, name, on, icon, count = 0, tone = "", dot = false, words }: { to: "/" | "/factory" | "/machines"; name: string; on: boolean; icon: ReactNode; count?: number; tone?: string; dot?: boolean; words: string }) {
  const marked = count > 0 || dot;
  return (
    <Link to={to} aria-current={on ? "page" : undefined} className={`${item} ${on ? "text-neutral-50" : "text-neutral-500 hover:text-neutral-200"}`}>
      {on && <span aria-hidden="true" className="absolute inset-x-6 top-0 h-0.5 rounded-full bg-neutral-100" />}
      <span className="relative [&>svg]:size-5">
        {icon}
        {count > 0 && (
          <span aria-hidden="true" className={`absolute -top-1.5 -right-3 min-w-4 rounded-full px-1 text-center text-[10px] leading-4 font-semibold tabular-nums ${tone}`}>
            {count}
          </span>
        )}
        {dot && <span aria-hidden="true" className="absolute -top-0.5 -right-1.5 size-2 rounded-full bg-red-400" />}
      </span>
      <span>
        {name}
        {marked && <span className="sr-only">, {words}</span>}
      </span>
    </Link>
  );
}
