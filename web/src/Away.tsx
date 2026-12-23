import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useCallback, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { digest, type AnyRecord, type FactoryStatus, type Mark } from "./api";
import { AWAY_MS, awayAgain, keepLeft, leaving, moved, settle, since, takeLeft, type Absence, type Left, type Moved } from "./absence";
import { issueUrl } from "./factory";
import { IN_CONTACT, waitsForAny } from "./contact";
import type { MachineView } from "./fleet";
import { useFleetView, useHeardSince } from "./FleetView";
import { PEERS_BACK_SECONDS } from "./generated/limits";
import type { Digest, DigestHeld, DigestNeed, DigestRun, DigestSlot, SlotWedged } from "./generated/rest";
import { githubRepo } from "./integrations";
import { addsSteps, plural } from "./labels";
import { localTimes } from "./localTimes";
import { Named, Now } from "./Now";
import { pollEvery, readAgainOnlyOnChange, useRereadTrailsOnChange } from "./poll";
import { browserZone, endWords, slotText } from "./scheduleApi";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";
import { ago, tally, took } from "./trail";
import { STEPS_EVERY, trailQuery } from "./trailRead";

export function Away({
  records,
  synced,
  machines,
  onOpen,
  onShown,
}: {
  records: AnyRecord[];
  synced: boolean;
  machines: MachineView[];
  onOpen: (terminal: string) => void;
  onShown?: (sessions: string[]) => void;
}) {
  const client = useQueryClient();
  const { stale, state, contact = IN_CONTACT } = useFleetView();
  const left = useLeft(records, synced);
  const [gone, setGone] = useState<{ of?: number; ids: string[] }>({ ids: [] });
  const dismissed = gone.of === left.since?.at ? gone.ids : [];
  const list = left.since && synced ? moved(left.since, records, machines).filter((m) => !dismissed.includes(m.row.session)) : [];
  const trails = useQueries({
    queries: list.map((m) => ({
      ...trailQuery(m.row.session),
      ...readAgainOnlyOnChange(client, trailQuery(m.row.session).queryKey),
      retry: false,
      refetchInterval: pollEvery(STEPS_EVERY, addsSteps.includes(m.row.glyph)),
    })),
  });
  useRereadTrailsOnChange(list.map((m) => `${m.row.session}=${m.row.glyph}`).join("\n"));
  const shown = left.since ? list.map((m) => m.row.session).join(" ") : "";
  const tell = useRef(onShown);
  useLayoutEffect(() => {
    tell.current = onShown;
  });
  useLayoutEffect(() => {
    tell.current?.(shown ? shown.split(" ") : []);
  }, [shown]);
  const fleet = useQuery({
    queryKey: ["digest", left.since?.at, left.since?.back],
    queryFn: () => digest(left.since?.at ?? 0),
    enabled: left.since !== undefined,
    staleTime: Infinity,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const listed = fleet.data !== undefined && hasEntries(fleet.data);
  const inTouch = synced && !stale;
  const heard = useHeardSince(inTouch && fleet.isFetched ? Math.max(fleet.dataUpdatedAt, fleet.errorUpdatedAt) : undefined, PEERS_BACK_SECONDS * 1000);
  const everyone = state.settings.machines.length > 0 && state.settings.machines.every((m) => heard.machines.includes(m.id));
  const quiet = list.length === 0 && !listed && !fleet.isError;
  const over = left.since !== undefined && quiet && inTouch && (everyone || heard.late) && !waitsForAny(contact.awaited);
  const { close, hear } = left;
  useLayoutEffect(() => {
    if (over) close();
    else if (heard.machines.length > 0) hear(heard.machines);
  }, [over, close, hear, heard.machines]);
  if (!left.since || quiet) return null;
  const from = left.since.at;

  const did = trails.map((t) => since(t.data ?? [], from));
  const turns = did.reduce((n, d) => n + d.turns, 0);
  const tools = did.reduce((n, d) => n + d.steps.filter((s) => s.kind === "tool").length, 0);
  const need = list.filter((m) => m.needs).length;
  const sum = [plural(list.length, "session"), turns > 0 && plural(turns, "turn"), tools > 0 && plural(tools, "tool call"), need > 0 && `${need} need${need === 1 ? "s" : ""} you`].filter(Boolean).join(" · ");

  const open = (m: Moved) => {
    onOpen(m.row.terminal);
    if (list.length === 1 && !listed && !fleet.isPending) left.close();
    else setGone({ of: from, ids: [...dismissed, m.row.session] });
  };

  return (
    <aside
      aria-label="While you were away"
      onKeyDown={(event) => event.key === "Escape" && left.close()}
      className="pointer-events-auto flex max-h-[min(32rem,55dvh)] flex-col overflow-hidden rounded-xl border border-neutral-700/70 bg-neutral-900 text-sm text-neutral-100 shadow-2xl shadow-black/50 motion-safe:animate-sheet-in"
    >
      <header className="flex items-start gap-3 border-b border-neutral-800 px-4 pt-3 pb-2.5">
        <div className="min-w-0 flex-1">
          <h2 className="flex items-baseline gap-2 font-semibold">
            While you were away
            <span className="rounded bg-sky-400/15 px-1.5 font-mono text-[11px] font-medium text-sky-300">{ago(from, left.since.back)}</span>
          </h2>
          {list.length > 0 && <p className="mt-0.5 text-xs text-neutral-400">{sum}</p>}
        </div>
        <button type="button" aria-label="Dismiss" title="Dismiss (Esc)" onClick={left.close} className="-mr-1 rounded p-1 text-neutral-500 hover:bg-neutral-800 hover:text-neutral-200">
          <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true">
            <path d="M4 4l8 8M12 4l-8 8" strokeLinecap="round" />
          </svg>
        </button>
      </header>
      <div className="overflow-y-auto">
        {listed && <Fleet of={fleet.data} />}
        {fleet.isError && <p role="alert" className="px-4 py-2.5 text-xs text-red-400">Could not read the fleet's digest: {fleet.error.message}</p>}
        {list.length > 0 && (
          <ul className="flex flex-col gap-0.5 p-1.5">
            {list.map((m, i) => (
              <li key={m.row.session}>
                <Line m={m} turns={did[i].turns} steps={did[i].steps} onOpen={() => open(m)} />
              </li>
            ))}
          </ul>
        )}
      </div>
    </aside>
  );
}

const wedgedWords: Record<SlotWedged, string> = { stuck: "stuck", failed: "failed", over_limit: "over its limit" };

function hasEntries({ needs_you, wedged_runs, wedged_slots, ready, merged, merged_by_factory, held, ended, scheduled }: Digest): boolean {
  return [needs_you, wedged_runs, wedged_slots, ready, merged, merged_by_factory, held, ended, scheduled].some((list) => list.length > 0);
}

const finishedRuns = ({ merged, merged_by_factory, ended }: Digest): Set<string> => new Set([...merged, ...merged_by_factory, ...ended].map((run) => run.run));

const isCurrent = (run: DigestRun, status: FactoryStatus | undefined): boolean => [...(status?.runs ?? []), ...(status?.held_up ?? [])].some((current) => current.run === run.run);

function Fleet({ of }: { of: Digest }) {
  const { factory } = useFleetView().state;
  const finished = finishedRuns(of);
  const hasCard = (run: DigestRun) => !finished.has(run.run) && isCurrent(run, factory?.[run.project]);
  return (
    <section aria-label="Fleet" className="flex flex-col gap-3 border-b border-neutral-800 px-4 py-3">
      <Part heading="Needs you now" shown={of.needs_you.length > 0}>
        <Entries>
          {of.needs_you.map((need) => (
            <NeedEntry key={need.item.id} need={need} />
          ))}
        </Entries>
      </Part>
      <Part heading="Wedged since" shown={of.wedged_runs.length + of.wedged_slots.length > 0}>
        <Entries>
          {of.wedged_runs.map((run) => (
            <RunEntry key={run.run} run={run} card={hasCard(run)} />
          ))}
          {of.wedged_slots.map(({ slot, why }) => (
            <SlotEntry key={`${slot.schedule}@${slot.slot}`} slot={slot} why={wedgedWords[why]} />
          ))}
        </Entries>
      </Part>
      <Part heading="Ready for review" shown={of.ready.length + of.merged.length + of.merged_by_factory.length + of.held.length > 0}>
        {of.ready.length > 0 && (
          <Entries>
            {of.ready.map((run) => (
              <RunEntry key={run.run} run={run} card={hasCard(run)} />
            ))}
          </Entries>
        )}
        {of.merged.length > 0 && (
          <Entries heading="Merged">
            {of.merged.map((run) => (
              <RunEntry key={run.run} run={run} />
            ))}
          </Entries>
        )}
        {of.merged_by_factory.length > 0 && (
          <Entries heading="Merged by the factory">
            {of.merged_by_factory.map((run) => (
              <RunEntry key={run.run} run={run} />
            ))}
          </Entries>
        )}
        {of.held.length > 0 && (
          <Entries heading="Held">
            {of.held.map((held) => (
              <HeldEntry key={`${held.project}#${held.issue}`} held={held} />
            ))}
          </Entries>
        )}
      </Part>
      <Part heading="Ended without a merge" help='Runs whose pull request was closed unmerged, or whose issue was closed. Foundry has no "reverted" state; this is the closest it has.' shown={of.ended.length > 0}>
        <Entries>
          {of.ended.map((run) => (
            <RunEntry key={run.run} run={run} />
          ))}
        </Entries>
      </Part>
      <Part heading="Scheduled sessions" shown={of.scheduled.length > 0}>
        <Entries>
          {of.scheduled.map((slot) => (
            <SlotEntry key={`${slot.schedule}@${slot.slot}`} slot={slot} />
          ))}
        </Entries>
      </Part>
    </section>
  );
}

function Part({ heading, help, shown, children }: { heading: string; help?: string; shown: boolean; children: ReactNode }) {
  if (!shown) return null;
  return (
    <section aria-label={heading}>
      <h3 className="text-xs font-semibold text-neutral-300">{heading}</h3>
      {help && <p className="text-[11px] text-neutral-500">{help}</p>}
      {children}
    </section>
  );
}

function Entries({ heading, children }: { heading?: string; children: ReactNode }) {
  return (
    <>
      {heading && <h4 className="mt-1.5 text-[11px] font-medium text-neutral-400">{heading}</h4>}
      <ul aria-label={heading} className="mt-0.5 flex flex-col gap-1">
        {children}
      </ul>
    </>
  );
}

const linked = "text-sky-300 hover:underline";

function Entry({ to, name, facts }: { to?: ReactNode; name: string; facts: (string | undefined)[] }) {
  const said = facts.filter(Boolean).join(" · ");
  return (
    <li className="min-w-0 text-xs">
      <span className="block break-words">{to ?? name}</span>
      {said && <span className="line-clamp-2 text-[11px] break-words text-neutral-500">{said}</span>}
    </li>
  );
}

const outside = (href: string, name: string) => (
  <a href={href} target="_blank" rel="noreferrer" className={linked}>
    {name}
  </a>
);

function useOpenTerminal(): (terminal: string | null | undefined, name: string) => ReactNode {
  const { records } = useFleetView().sent;
  return (terminal, name) =>
    terminal && records.some((r) => r.kind === "terminal" && r.body.id === terminal && !r.deleted) ? (
      <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} className={linked}>
        {name}
      </Link>
    ) : undefined;
}

function NeedEntry({ need: { item, waiting_for } }: { need: DigestNeed }) {
  const openTerminal = useOpenTerminal();
  const name = localTimes(item.title ?? item.what);
  return <Entry to={openTerminal(item.terminal, name) ?? (item.issue_url ? outside(item.issue_url, name) : undefined)} name={name} facts={[item.machine_name, waiting_for && `waiting for ${waiting_for}`]} />;
}

function RunEntry({ run, card = false }: { run: DigestRun; card?: boolean }) {
  const name = [`${run.project_name} #${run.issue}`, run.title].filter(Boolean).join(" ");
  const to = card ? (
    <Link to="/" search={{ card: run.run }} className={linked}>
      {name}
    </Link>
  ) : (
    outside(run.pr_url ?? run.issue_url, name)
  );
  return <Entry to={to} name={name} facts={[run.code, run.reason && localTimes(run.reason), run.squash?.slice(0, 7)]} />;
}

function HeldEntry({ held }: { held: DigestHeld }) {
  const { settings } = useFleetView().sent;
  const repo = githubRepo(settings.projects.find((p) => p.id === held.project)?.repo ?? "");
  const name = `${held.project_name} #${held.issue} ${held.title}`;
  return <Entry to={repo && outside(issueUrl({ ...repo, issue: held.issue }), name)} name={name} facts={[localTimes(held.reason)]} />;
}

function SlotEntry({ slot, why }: { slot: DigestSlot; why?: string }) {
  const { settings } = useFleetView().sent;
  const openTerminal = useOpenTerminal();
  const zone = settings.schedules?.[slot.schedule]?.zone ?? browserZone();
  const facts =
    slot.end === "not_started" && slot.fired_at !== undefined
      ? [`fired at ${slotText(slot.fired_at, zone)}, not started`]
      : [slot.machine_name ?? "no machine", endWords[slot.end], slot.place_failed, slot.started_at !== undefined && slot.ended_at !== undefined ? took(slot.ended_at - slot.started_at) : undefined];
  return <Entry to={openTerminal(slot.terminal, slot.name)} name={slot.name} facts={[why, ...facts]} />;
}

function Line({ m, turns, steps, onOpen }: { m: Moved; turns: number; steps: Mark[]; onOpen: () => void }) {
  const { row } = m;
  const what = [turns > 0 && plural(turns, "turn"), steps.length > 0 && tally(steps)].filter(Boolean).join(" · ");
  return (
    <button
      type="button"
      aria-label={`Open ${row.name} in ${m.workspace}: ${row.fullLabel}`}
      onClick={onOpen}
      className={`flex w-full flex-col gap-0.5 rounded-lg px-2.5 py-2 text-left hover:bg-neutral-800/70 focus-visible:outline-2 focus-visible:outline-sky-400 ${m.needs ? "bg-amber-400/5" : ""}`}
    >
      <span className="flex items-center gap-2">
        <StateGlyph glyph={row.glyph} />
        <span className="flex min-w-0 flex-1">
          <Named name={row.name} title={row.title} />
        </span>
        <StateLabel of={row} className={`shrink-0 text-xs ${glyphText[row.glyph]}`} />
      </span>
      <span className="flex gap-1.5 pl-5 text-[11px] text-neutral-500">
        <span className="truncate">{m.workspace}</span>
        {m.fresh && <span className="rounded bg-emerald-400/10 px-1 font-medium text-emerald-300">New</span>}
        {what && <span className="truncate text-neutral-400">· {what}</span>}
      </span>
      {row.now ? (
        <Now step={row.now} className="pl-5" />
      ) : (
        row.said && <span className="line-clamp-2 border-l border-neutral-700 ml-5 pl-2 text-xs whitespace-pre-line text-neutral-300">{row.said}</span>
      )}
    </button>
  );
}

function useLeft(records: AnyRecord[], synced: boolean): { since?: Absence; hear: (machines: string[]) => void; close: () => void } {
  const [left, setLeft] = useState<Absence>();
  const latest = useRef({ records, synced });
  useLayoutEffect(() => {
    latest.current = { records, synced };
  });
  useLayoutEffect(() => {
    let held: Left | undefined;
    const cameBack = (from: Left | undefined) => {
      const back = Date.now();
      const { records } = latest.current;
      if (from && back - from.at >= AWAY_MS) setLeft((open) => (open ? awayAgain(open, from, records, back) : { ...from, back }));
    };
    const hide = () => {
      if (held || !latest.current.synced) return;
      held = leaving(latest.current.records, Date.now());
      keepLeft(held);
    };
    const change = () => {
      if (document.visibilityState === "hidden") return hide();
      const from = held ?? takeLeft();
      takeLeft();
      held = undefined;
      cameBack(from);
    };
    if (document.visibilityState === "visible") cameBack(takeLeft());
    document.addEventListener("visibilitychange", change);
    window.addEventListener("pagehide", hide);
    return () => {
      document.removeEventListener("visibilitychange", change);
      window.removeEventListener("pagehide", hide);
    };
  }, []);
  const hear = useCallback((machines: string[]) => setLeft((open) => open && settle(open, latest.current.records, machines)), []);
  const close = useCallback(() => setLeft(undefined), []);
  return { since: left, hear, close };
}
