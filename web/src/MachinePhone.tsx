import { Link, useLocation } from "@tanstack/react-router";
import { useState, type ReactNode } from "react";
import { focusRing } from "./AccountDialog";
import type { Limits, MachineSample } from "./api";
import type { MachineView } from "./fleet";
import { NO_MAX_SESSIONS } from "./generated/limits";
import { integrations } from "./integrations";
import { compilesWait, plural } from "./labels";
import { isPaused } from "./machineApi";
import type { MachineProvider } from "./machineFacts";
import { limitFields, type LimitField } from "./machineLimits";
import { dropping, lowDisk, MachineGrip, overloaded, ownText } from "./MachineRow";
import { machineEdge } from "./MachinesHead";
import { changeMark } from "./SettingsRow";
import type { Reorder } from "./useMachineOrder";
import { ChevronRightIcon } from "./workflowIcons";

const divider = "relative before:absolute before:top-0 before:right-0 before:h-px before:bg-(--set-border) first:before:hidden";
export const phoneOverlay = "after:absolute after:inset-0 after:z-[2] outline-none focus-visible:after:outline-2 focus-visible:after:-outline-offset-2 focus-visible:after:outline-(--set-accent)";

export const phoneCard = `mt-3.5 overflow-hidden rounded-xl ${machineEdge}`;
export const phoneRow = `${divider} before:left-[15px] flex items-center gap-3 px-[15px]`;
export const phoneLabel = "text-[15px] leading-[18px] text-(--set-text)";
export const phoneSub = "text-[12.5px] leading-[15px] text-(--set-muted)";
export const phoneValue = "shrink-0 text-[14px] leading-[17px] text-(--set-muted)";
export const phoneButton = `mt-3 flex h-[46px] w-full items-center justify-center rounded-[9px] text-[14px] leading-[17px] font-semibold text-(--set-text) disabled:opacity-50 ${focusRing} ${machineEdge}`;
export const phoneLink = "shrink-0 text-[13px] leading-4 font-semibold whitespace-pre text-(--set-accent-text)";

export function PhoneHeading({ id, action, className = "mt-[26px]", children }: { id?: string; action?: ReactNode; className?: string; children: ReactNode }) {
  return (
    <div className={`flex items-center justify-between gap-3 pr-[11px] pl-0.5 ${className}`}>
      <h3 id={id} className="text-[17px] leading-5 text-(--set-text)">
        {children}
      </h3>
      {action}
    </div>
  );
}

export function PhoneSummary({ label, above, title, below, bars }: { label: string; above: ReactNode; title?: ReactNode; below?: ReactNode; bars: string[] }) {
  return (
    <div role="group" aria-label={label} className={`rounded-[13px] px-4 pt-[15px] pb-[11px] ${machineEdge}`}>
      <div className="text-[13px] leading-[15px] text-(--set-muted)">{above}</div>
      {title !== undefined && <p className="mt-[9px] text-[22px] leading-[25px] text-(--set-text)">{title}</p>}
      {below !== undefined && <p className="mt-[9px] text-[13px] leading-[17px] text-(--set-muted)">{below}</p>}
      {bars.length > 0 && (
        <div aria-hidden className="mt-[13px] flex h-1.5 gap-[3px]">
          {bars.map((tone, i) => (
            <span key={i} className={`flex-1 rounded-[2px] ${tone}`} />
          ))}
        </div>
      )}
    </div>
  );
}

export function PhoneLimit({ field, label, sub, value, accent, mark, note, children }: { field: LimitField; label?: string; sub?: string; value: string; accent?: boolean; mark: ReturnType<typeof changeMark>; note?: ReactNode; children: ReactNode }) {
  const named = useLocation({ select: (l) => l.hash }) === field.key;
  const entry = useLocation({ select: (l) => l.state.__TSR_key });
  const [chosen, setChosen] = useState<{ at: string | undefined; open: boolean }>();
  const open = chosen && (!named || chosen.at === entry) ? chosen.open : named;
  return (
    <div {...mark.attributes} data-land={field.key} role={label === undefined ? undefined : "group"} aria-label={label} className={`${divider} before:left-[13px] ${mark.className}`}>
      <button type="button" data-disclosure aria-expanded={open} onClick={() => setChosen({ at: entry, open: !open })} className={`flex w-full justify-between gap-3 pr-[15px] pl-[13px] text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-(--set-accent) ${sub === undefined ? "min-h-[54px] items-center" : "min-h-[69px] items-start py-3.5"}`}>
        <span className="min-w-0">
          <span className={`block ${phoneLabel}`}>{field.label.replace(" (GB)", "")}</span>
          {sub !== undefined && <span className={`mt-[7px] block ${phoneSub}`}>{sub}</span>}
        </span>{" "}
        <span className={`${phoneValue} ${accent ? "text-(--set-accent-text)!" : ""}`}>{value}</span>
      </button>
      {note && <div className="pr-[15px] pb-3 pl-[13px] empty:hidden">{note}</div>}
      {open && <div className="flex flex-wrap items-center gap-3 pr-[15px] pb-4 pl-[13px]">{children}</div>}
    </div>
  );
}

export function FleetSummary({ machines }: { machines: MachineView[] }) {
  const working = machines.filter((m) => m.status === "online" && !isPaused(m)).length;
  const acting = machines.find((m) => m.acting && m.status !== "offline");
  const tone = (m: MachineView) => (m.status === "offline" ? "bg-(--set-err)" : m.status === "unknown" ? "bg-(--set-dim)" : isPaused(m) ? "bg-(--set-rail)" : m.acting ? "bg-(--set-accent)" : "bg-(--set-ok)");
  return <PhoneSummary label="Fleet summary" above={`${plural(machines.length, "machine")} · ${working} online for work`} title={acting ? `${acting.name} coordinates` : "No machine coordinates"} below="The first online machine takes the lead." bars={machines.map(tone)} />;
}

export function MachineSummary({ machine, naming, facts, sample, limits }: { machine: MachineView; naming: ReactNode; facts: string; sample: MachineSample | undefined; limits: Limits | undefined }) {
  const most = limits && limits.max_sessions !== NO_MAX_SESSIONS ? limits.max_sessions : undefined;
  const running = sample?.sessions;
  const slots = most === undefined || most > 20 ? 0 : most;
  return (
    <PhoneSummary
      label="Machine summary"
      above={
        <div className="flex items-start justify-between gap-3">
          <span>{facts}</span>
          {naming}
        </div>
      }
      title={running === undefined ? `${machine.name} has not reported yet` : most === undefined ? `${plural(running, "session")} running` : `${running} of ${plural(most, "session")} running`}
      below={sample ? `${sample.load_per_core.toFixed(2)} load per core · ${(sample.free_disk / 1e9).toFixed(1)} GB free` : "Its load and disk show here once it does."}
      bars={Array.from({ length: slots }, (_, i) => (i < (running ?? 0) ? "bg-(--set-accent)" : "bg-(--set-raised)"))}
    />
  );
}

function rowFacts(machine: MachineView, sample: MachineSample | undefined, providers: MachineProvider[]): { text: string; over: boolean } {
  const offline = machine.status === "offline";
  const idle = !offline && isPaused(machine) && (sample?.sessions ?? 0) === 0;
  const own = limitFields.filter((field) => ownText(machine, field) !== "").length;
  const low = sample !== undefined && lowDisk(sample, machine.limits);
  const over = sample !== undefined && !offline && !idle && (low || overloaded(sample, machine.limits));
  const acting = machine.acting && !offline;
  const facts = [
    ...(offline ? ["Offline"] : acting ? ["Coordinator"] : machine.status === "unknown" ? ["Unknown"] : []),
    ...(isPaused(machine) && !idle && sample?.sessions ? [plural(sample.sessions, "session")] : []),
    ...(idle ? ["No new sessions"] : !sample ? ["Not reported yet"] : !acting || over ? [`${sample.load_per_core.toFixed(2)} load`] : []),
    ...(low && !idle ? [`${(sample.free_disk / 1e9).toFixed(0)} GB free`] : []),
    ...(sample?.compiles_waiting && !idle ? [compilesWait(sample.compiles_waiting)] : []),
    ...(own > 0 ? [plural(own, "override")] : idle ? [] : [plural(providers.filter((p) => p.signedIn).length, "provider")]),
  ];
  return { text: facts.join(" · "), over };
}

export function PhoneMachineRow({ machine, position, of, sample, providers, reorder }: { machine: MachineView; position: number; of: number; sample: MachineSample | undefined; providers: MachineProvider[]; reorder: Reorder }) {
  const ranked = machine.rank !== undefined;
  const own = limitFields.map((field) => ({ field, text: ownText(machine, field) }));
  const overrides = own.some((o) => o.text !== "");
  const { text, over } = rowFacts(machine, sample, providers);
  const most = machine.limits && machine.limits.max_sessions !== NO_MAX_SESSIONS ? machine.limits.max_sessions : undefined;
  const value = isPaused(machine) ? "Paused" : sample ? `${sample.sessions}${most === undefined ? "" : ` / ${most}`}` : "";
  const chip = `grid size-[30px] shrink-0 place-items-center rounded-lg font-flow-mono text-[13px] leading-4 font-semibold ${overrides ? "bg-(--set-accent)/15 text-(--set-accent-text)" : "bg-(--set-raised) text-(--set-muted)"}`;
  const number = ranked ? String(position).padStart(2, "0") : "";
  return (
    <li aria-label={machine.name} {...dropping(machine, reorder)} className={`${divider} before:left-[52px] flex min-h-[69px] items-center gap-2.5 py-2.5 pr-[15px] pl-3 data-over:shadow-[inset_0_2px_0_var(--set-accent)]`}>
      {ranked && of >= 2 ? (
        <MachineGrip machine={machine} position={position} of={of} reorder={reorder} className={`relative z-10 cursor-grab active:cursor-grabbing aria-disabled:cursor-default aria-disabled:opacity-50 ${chip}`}>
          {number}
        </MachineGrip>
      ) : (
        <span className={chip}>{number}</span>
      )}
      <span className="min-w-0 flex-1">
        <span className="flex items-center justify-between gap-3">
          <Link to="/settings/machines/$machine" params={{ machine: machine.id }} title={machine.name} className={`truncate ${phoneLabel} ${phoneOverlay}`}>
            {machine.name}
          </Link>
          {!overrides && <span className={phoneValue}>{value}</span>}
        </span>
        <span className={`mt-[7px] block ${phoneSub} ${over ? "text-(--set-err)!" : ""}`}>{text}</span>
        {own.map((o) => (
          <span key={o.field.key} className="sr-only">{`${o.field.label}: ${o.text || "fleet default"}`}</span>
        ))}
      </span>
      {overrides && (
        <span className={`-mr-[3px] flex gap-1.5 self-stretch ${phoneValue} text-(--set-accent-text)!`}>
          {value}
          <ChevronRightIcon className="self-center text-(--set-dim)" />
        </span>
      )}
    </li>
  );
}

export function PhoneWay({ value, children }: { value?: string; children: ReactNode }) {
  return (
    <li className={`${phoneRow} min-h-[54px] pr-3!`}>
      <span className={`min-w-0 flex-1 ${phoneLabel}`}>{children}</span>
      {value && <span className={`max-w-[55%] text-right ${phoneValue} shrink! text-(--set-accent-text)!`}>{value}</span>}
      <ChevronRightIcon className="-ml-1.5 shrink-0 text-(--set-dim)" />
    </li>
  );
}

export function ManageFleet({ host }: { host: Parameters<(typeof integrations)[number]["summary"]>[0] }) {
  return (
    <>
      <PhoneHeading id="manage-fleet">Manage fleet</PhoneHeading>
      <ul aria-labelledby="manage-fleet" className={phoneCard}>
        <PhoneWay>
          <Link to="/settings/$category" params={{ category: "accounts" }} className={phoneOverlay}>
            AI accounts
          </Link>
        </PhoneWay>
        {integrations.map((i) => (
          <PhoneWay key={i.id} value={i.limits(host)}>
            <Link to="/settings/integrations/$integration" params={{ integration: i.id }} className={phoneOverlay}>
              {i.label}
            </Link>
          </PhoneWay>
        ))}
        <PhoneWay>
          <Link to="/machines" className={phoneOverlay}>
            Fleet overview
          </Link>
        </PhoneWay>
      </ul>
    </>
  );
}
