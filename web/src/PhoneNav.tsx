import { createLink, useRouterState } from "@tanstack/react-router";
import type { AnchorHTMLAttributes, ReactNode, Ref } from "react";
import { useFlowNeeds } from "./flow/FlowTopBar";
import { offlineCount } from "./fleet";
import { useFleetView } from "./FleetView";
import { BoardIcon, MachinesIcon } from "./icons";
import { SettingsIcon } from "./ThemeButton";

const item = "relative flex flex-col items-center gap-1 pt-2 pb-1.5 text-[11px] font-medium transition-colors";

export function PhoneNav() {
  const { machines, stale } = useFleetView();
  const path = useRouterState({ select: (s) => s.location.pathname });
  const needs = useFlowNeeds();
  const offline = offlineCount(machines);
  return (
    <nav aria-label="Home" data-fleet data-stale={stale || undefined} className="grid shrink-0 grid-cols-3 border-t border-neutral-800 bg-neutral-900 pb-[env(safe-area-inset-bottom)] md:hidden">
      <Tab
        to="/"
        name="Flow"
        on={path === "/"}
        icon={<BoardIcon />}
        words={needs.words}
        mark={
          needs.words && (
            <span aria-hidden="true" className="absolute -top-1.5 -right-3 min-w-4 rounded-full bg-amber-400 px-1 text-center text-[10px] leading-4 font-semibold text-neutral-950 tabular-nums">
              {needs.unread ? "!" : needs.count}
            </span>
          )
        }
      />
      <Tab
        to="/machines"
        name="Machines"
        on={path.startsWith("/machines")}
        icon={<MachinesIcon />}
        words={offline > 0 ? `${offline} offline` : undefined}
        mark={offline > 0 && <span aria-hidden="true" className="absolute -top-0.5 -right-1.5 size-2 rounded-full bg-red-400" />}
      />
      <Tab to="/settings" name="Settings" on={path.startsWith("/settings")} icon={<SettingsIcon />} />
    </nav>
  );
}

function Underline() {
  return <span aria-hidden="true" className="absolute inset-x-6 top-0 h-0.5 rounded-full bg-neutral-100" />;
}

function TabAnchor({ current, ref, ...props }: AnchorHTMLAttributes<HTMLAnchorElement> & { current: boolean; ref?: Ref<HTMLAnchorElement> }) {
  return <a ref={ref} {...props} aria-current={current ? "page" : undefined} />;
}

const TabLink = createLink(TabAnchor);

function Tab({ to, name, on, icon, words, mark }: { to: "/" | "/machines" | "/settings"; name: string; on: boolean; icon: ReactNode; words?: string; mark?: ReactNode }) {
  return (
    <TabLink to={to} current={on} className={`${item} ${on ? "text-neutral-50" : "text-neutral-500 hover:text-neutral-200"}`}>
      {on && <Underline />}
      <span className="relative [&>svg]:size-5">
        {icon}
        {mark}
      </span>
      <span>
        {name}
        {words && <span className="sr-only">, {words}</span>}
      </span>
    </TabLink>
  );
}
