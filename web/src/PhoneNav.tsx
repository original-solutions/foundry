import { createLink, useRouterState } from "@tanstack/react-router";
import type { AnchorHTMLAttributes, ReactNode, Ref } from "react";
import type { FactoryStatus } from "./api";
import { BoardIcon, MachinesIcon } from "./Board";
import { FactoryIcon } from "./FactoryMark";
import type { MachineView } from "./fleet";
import { SessionsIcon } from "./SessionList";
import { markTone, markWords, navMarks, type PlaceMark, type PlacePath, places } from "./TopBar";

const icons: Record<PlacePath, ReactNode> = { "/": <BoardIcon />, "/factory": <FactoryIcon className="size-3.5" />, "/machines": <MachinesIcon /> };

const item = "relative flex flex-col items-center gap-1 pt-2 pb-1.5 text-[11px] font-medium transition-colors";

/**
 * The bar at the bottom of a phone, in reach of a thumb, with the places the top bar names on a
 * wide screen: the board (marked with how many terminals need you), the factory (with how many
 * runs are held up) and the machines (with a dot while one is offline), each a link whose page is
 * marked, and Sessions, a tab like them whose page is the list of every terminal (`SessionList`).
 * While `sessions` says that page shows, its tab is the current page and no place is; tapping a
 * place (`onPage`, even the one the address already is) shows that place in its place.
 */
export function PhoneNav({
  machines,
  factory,
  stale,
  sessions,
  onSessions,
  onPage,
}: {
  machines: MachineView[];
  factory: Record<string, FactoryStatus> | undefined;
  stale?: boolean;
  sessions: boolean;
  onSessions: () => void;
  onPage: () => void;
}) {
  const path = useRouterState({ select: (s) => s.location.pathname });
  const marks = navMarks(machines, factory);
  return (
    <nav aria-label="Home" data-fleet data-stale={stale || undefined} className="grid shrink-0 grid-cols-4 border-t border-neutral-800 bg-neutral-900 pb-[env(safe-area-inset-bottom)] md:hidden">
      {places.map((place) => (
        <Tab key={place.to} to={place.to} name={place.name} on={!sessions && place.current(path)} icon={icons[place.to]} mark={place.mark} n={marks[place.mark]} onTap={onPage} />
      ))}
      <button type="button" aria-current={sessions ? "page" : undefined} onClick={onSessions} className={`${item} ${sessions ? "text-neutral-50" : "text-neutral-500 hover:text-neutral-200"}`}>
        {sessions && <Underline />}
        <span className="[&>svg]:size-5">
          <SessionsIcon />
        </span>
        <span>Sessions</span>
      </button>
    </nav>
  );
}

/** The line over the tab of the page shown. */
function Underline() {
  return <span aria-hidden="true" className="absolute inset-x-6 top-0 h-0.5 rounded-full bg-neutral-100" />;
}

/**
 * The tab's anchor, which says itself whether its page is the current one (`current`). The router's
 * Link marks the place the address names as current, but under the Sessions page no place is.
 */
function TabAnchor({ current, ref, ...props }: AnchorHTMLAttributes<HTMLAnchorElement> & { current: boolean; ref?: Ref<HTMLAnchorElement> }) {
  return <a ref={ref} {...props} aria-current={current ? "page" : undefined} />;
}

/** A router link drawn as `TabAnchor`: the router's own click handling, with the tab's own current page. */
const TabLink = createLink(TabAnchor);

/**
 * One tab: a link, its page marked, with its mark (a count, or a red dot on the machines) and the words for it.
 * Tapping it also tells the bar (`onTap`), so a Sessions page that shows gives way to the place, even the one the address already is.
 */
function Tab({ to, name, on, icon, mark, n, onTap }: { to: PlacePath; name: string; on: boolean; icon: ReactNode; mark: PlaceMark; n: number; onTap: () => void }) {
  return (
    <TabLink to={to} current={on} onClick={onTap} className={`${item} ${on ? "text-neutral-50" : "text-neutral-500 hover:text-neutral-200"}`}>
      {on && <Underline />}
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
    </TabLink>
  );
}
