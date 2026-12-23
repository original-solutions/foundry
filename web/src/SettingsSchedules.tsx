import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { sessionDefaults, startEffort } from "./accounts";
import { listMachines, type Placing } from "./api";
import type { MachineView } from "./fleet";
import type { ScheduleChange, ScheduleSlot, SlotEnd, SlotEvent } from "./generated/rest";
import type { Capabilities, OnLimit, TrailState } from "./generated/wire";
import { makeWorkspace, whereOf } from "./launch";
import { button, dangerButton, inlineField } from "./Modal";
import { BOARD_BUSY_EVERY, pollEvery } from "./poll";
import { changeSchedule, endWords, firstLine, limitOf, listSchedules, pauseSchedule, removeSchedule, scheduleRuns, slotText, whenText, type ListedSchedule } from "./scheduleApi";
import { ScheduleEdit } from "./ScheduleEdit";
import { ScheduleWeek } from "./ScheduleWeek";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { Page, pageAction, type PageProps } from "./SettingsRow";
import { took } from "./trail";

const schedulesKey = ["schedules"];

export function SettingsSchedules({ state, machines, here, onSchedule }: PageProps) {
  const acting = actingCoordinator(machines, here);
  const access = settingAccess("schedule", acting, state.protocols, state.protocol);
  const limits = settingAccess("away", acting, state.protocols, state.protocol);
  const reason = access.editable ? undefined : access.reason;
  const seq = state.settings.seq;
  const list = useQuery({ queryKey: [...schedulesKey, seq], queryFn: listSchedules, retry: false, placeholderData: (previous) => previous });
  const projects = state.settings.projects;
  const [lit, setLit] = useState<string[]>([]);
  const defaultEffort = startEffort(sessionDefaults(state.settings.accounts).effort);

  return (
    <Page
      title="Schedules"
      intro="Tasks that start on their own at set times, each in a fresh workspace on any machine with room. A fired run may still be waiting for room."
      action={
        onSchedule && (
          <button type="button" onClick={() => onSchedule({ every: "day", hour: 9, minute: 0 })} disabled={!access.editable} className={pageAction}>
            Add a schedule
          </button>
        )
      }
    >
      <LockedReason reason={onSchedule && reason} className="mb-3" />
      {list.isError && (
        <p role="alert" className="mt-3 text-sm text-red-400">
          Could not read the schedules: {list.error.message}
        </p>
      )}
      {list.data && list.data.length === 0 && <p className="mt-4 text-sm text-neutral-400">No schedules. Choose Repeat in New task to add one.</p>}
      {list.data && list.data.length > 0 && (
        <>
          <ScheduleWeek schedules={list.data} projects={projects} lit={lit} onLight={setLit} onAdd={access.editable ? onSchedule : undefined} />
          <ul className="mt-3">
            {list.data.map((s) => (
              <Row key={s.id} schedule={s} project={projects.find((p) => p.id === s.project)?.name} fleet={machines} lit={lit.includes(s.id)} onLight={setLit} reason={reason} limitLocked={limits.editable ? undefined : limits.reason} here={here} capabilities={state.capabilities} defaultEffort={defaultEffort} />
            ))}
          </ul>
        </>
      )}
    </Page>
  );
}

function nextText(s: ListedSchedule, orphan: boolean): string {
  if (orphan) return "—";
  if (s.paused) return "Paused";
  return s.next === null ? "—" : `Next run ${slotText(s.next, s.zone)}`;
}

function runNowName(name: string, zone: string, ms: number): string {
  const format = new Intl.DateTimeFormat("en-US", { timeZone: zone, year: "2-digit", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
  const p = Object.fromEntries(format.formatToParts(ms).map((part) => [part.type, part.value]));
  return `${name}-${p.year}${p.month}${p.day}-${p.hour}${p.minute}-now`;
}

const thenWords: Record<OnLimit, string> = { stop: "end", notify: "tell" };

const stateWords: Record<TrailState, string> = { working: "working", idle: "idle", waiting_for_you: "waiting for you", stuck: "stuck", failed: "failed", unknown: "unknown" };

function eventWords({ event, writer_name }: SlotEvent, transcript: ScheduleSlot["transcript"], machineName: (id: string) => string): string {
  switch (event.event) {
    case "placed":
      return `placed on ${machineName(event.machine)}`;
    case "place_failed":
      return `could not place: ${event.reason}`;
    case "started":
      return `started with a ${event.limit_minutes}-minute limit, then ${thenWords[event.on_limit]}`;
    case "first_prompt":
      if (event.transcript === undefined) return "first prompt";
      if (transcript === "gone") return "first prompt · transcript gone";
      return `first prompt · ${event.transcript}${transcript === "elsewhere" ? ` on ${writer_name}` : ""}`;
    case "prompted":
      return "prompted by a person";
    case "state":
      return event.waiting_for === undefined ? stateWords[event.to] : `${stateWords[event.to]}, waiting for ${event.waiting_for}`;
    case "over_limit":
      return `over its limit after ${event.limit_minutes} minutes`;
    case "limit_done":
      return event.action === "stop" ? "stopped at its limit" : "told at its limit";
    case "stop_failed":
      return "could not stop it";
    case "ended":
      return event.code === undefined ? "ended" : `ended (${event.code})`;
    default:
      return event.event;
  }
}

function endOf(events: SlotEvent[]): SlotEnd {
  const has = (kind: SlotEvent["event"]["event"]) => events.some((e) => e.event.event === kind);
  if (has("archived")) return "archived";
  if (has("ended")) return "ended";
  if (has("place_failed")) return "place_failed";
  return has("fired") && !has("placed") ? "not_started" : "running";
}

function History({ schedule: s, name, fleet }: { schedule: ListedSchedule; name: string; fleet: MachineView[] }) {
  const runs = useQuery({ queryKey: ["schedule-runs", s.id], queryFn: () => scheduleRuns(s.id), retry: false, refetchInterval: pollEvery(BOARD_BUSY_EVERY, true) });
  if (runs.isLoadingError)
    return (
      <p role="alert" className="mt-2 text-xs text-red-400">
        Could not read the history: {runs.error.message}
      </p>
    );
  if (!runs.data) return <p className="mt-2 text-xs text-neutral-500">Loading…</p>;
  if (runs.data.length === 0) return <p className="mt-2 text-xs text-neutral-400">No runs yet.</p>;
  return (
    <ul aria-label={`History of ${name}`} className="mt-2 space-y-3 border-l border-neutral-800 pl-3 text-xs">
      {runs.data.map((slot) => (
        <Slot key={slot.slot} slot={slot} zone={s.zone} fleet={fleet} />
      ))}
    </ul>
  );
}

function Slot({ slot: { slot, events, transcript }, zone, fleet }: { slot: ScheduleSlot; zone: string; fleet: MachineView[] }) {
  const time = slotText(slot, zone);
  const at = (kind: SlotEvent["event"]["event"]) => events.find((e) => e.event.event === kind)?.at;
  const machineName = (id: string) => fleet.find((m) => m.id === id)?.name ?? events.find((e) => e.writer === id)?.writer_name ?? id;
  const placed = events.flatMap(({ event }) => (event.event === "placed" ? [machineName(event.machine)] : []));
  const only = events.length > 0 && events.every((e) => e.event.event === "fired") ? events[0] : undefined;
  const from = at("started");
  const to = at("ended") ?? at("archived");
  const lasted = from !== undefined && to !== undefined ? [took(to - from)] : [];
  const parts = only ? [time, `fired at ${slotText(only.at, zone)}, not started`] : [time, ...placed.slice(-1), endWords[endOf(events)], ...lasted];
  return (
    <li>
      <div role="group" aria-label={time}>
        <p className="text-neutral-300">{parts.join(" · ")}</p>
        {!only && (
          <ol className="mt-1 space-y-0.5 text-neutral-500">
            {events.map((e, i) => (
              <li key={i} className="break-words">
                <span className="tabular-nums">{slotText(e.at, zone)}</span> {eventWords(e, transcript, machineName)}
              </li>
            ))}
          </ol>
        )}
      </div>
    </li>
  );
}

const runQuestion = "Do you want to choose the machine to run on or let Foundry choose?";

function Row({
  schedule: s,
  project,
  fleet,
  lit,
  onLight,
  reason,
  limitLocked,
  here,
  capabilities,
  defaultEffort,
}: {
  schedule: ListedSchedule;
  project: string | undefined;
  fleet: MachineView[];
  lit: boolean;
  onLight: (ids: string[]) => void;
  reason: string | undefined;
  limitLocked: string | undefined;
  here: string | undefined;
  capabilities: Record<string, Capabilities>;
  defaultEffort: string;
}) {
  const client = useQueryClient();
  const reread = () => client.invalidateQueries({ queryKey: schedulesKey });
  const pause = useMutation({ mutationFn: (paused: boolean) => pauseSchedule(s.id, paused), onSuccess: reread });
  const [confirming, setConfirming] = useState(false);
  const remove = useMutation({ mutationFn: () => removeSchedule(s.id), onSuccess: reread, onSettled: () => setConfirming(false) });
  const [choice, setChoice] = useState<"closed" | "asking" | "picking">("closed");
  const [picked, setPicked] = useState("");
  const machines = useQuery({ queryKey: ["machines"], queryFn: listMachines, retry: false, enabled: choice === "picking" });
  const others = machines.data ? machines.data.machines.filter((m) => m.id !== machines.data.me) : [];
  const run = useMutation({
    mutationFn: (where: Placing) =>
      makeWorkspace({ project: s.project, base: s.base ?? "", name: runNowName(s.name, s.zone, Date.now()), where, model: s.model, effort: s.effort, capabilities, here, prompt: s.prompt }, client),
    onSuccess: () => setChoice("closed"),
  });
  const [editing, setEditing] = useState(false);
  const [history, setHistory] = useState(false);
  const change = useMutation({
    mutationFn: (c: ScheduleChange) => changeSchedule(s.id, c),
    onSuccess: async () => {
      await reread();
      setEditing(false);
    },
  });
  const started = fleet.flatMap((m) => m.workspaces.flatMap((w) => w.sessions)).find((session) => session.id === run.data?.session);
  const busy = pause.isPending || remove.isPending || run.isPending || change.isPending;
  const held = busy || reason !== undefined;
  const error = pause.error ?? remove.error ?? run.error ?? change.error;
  const name = firstLine(s.prompt);
  const orphan = project === undefined;
  const limit = limitOf(s);
  return (
    <li
      aria-label={name}
      data-lit={lit || undefined}
      onMouseEnter={() => onLight([s.id])}
      onMouseLeave={() => onLight([])}
      onFocus={() => onLight([s.id])}
      onBlur={() => onLight([])}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || busy || choice === "closed") return;
        event.stopPropagation();
        setChoice("closed");
      }}
      className={`border-b border-neutral-800 py-3.5 transition-[background-color,box-shadow] duration-200 ${lit ? "bg-(--set-accent-wash) shadow-[-8px_0_0_var(--set-accent-wash),8px_0_0_var(--set-accent-wash)]" : ""}`}
    >
      {editing && !orphan ? (
        <ScheduleEdit
          schedule={s}
          pending={change.isPending}
          locked={reason !== undefined}
          limitLocked={limitLocked}
          defaultEffort={defaultEffort}
          onSave={(c) => {
            if (reason === undefined) change.mutate(c);
          }}
          onCancel={() => {
            change.reset();
            setEditing(false);
          }}
        />
      ) : (
        <div className="flex flex-wrap items-start gap-x-4 gap-y-2">
          <div className="min-w-0 flex-1 space-y-0.5">
            <p className="text-sm font-medium text-neutral-100 max-sm:line-clamp-3 sm:truncate" title={name}>
              {name}
            </p>
            <p className="text-xs text-neutral-400">
              {orphan ? <span className="text-amber-300">project removed</span> : project} · {whenText(s.when)} · {s.zone} · {s.model}
              {s.effort ? ` · ${s.effort}` : ""} · {limit.minutes} min, then {thenWords[limit.then]}
            </p>
            <p className="text-xs text-neutral-500">
              <span className={s.paused && !orphan ? "text-amber-300" : undefined}>{nextText(s, orphan)}</span> · {s.fired === null ? "Never fired" : `Last fired ${slotText(s.fired, s.zone)}`}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {confirming ? (
              <>
                <button type="button" onClick={() => setConfirming(false)} disabled={busy} className={button}>
                  Cancel
                </button>
                <button type="button" onClick={() => remove.mutate()} disabled={held} className={dangerButton}>
                  Remove schedule
                </button>
              </>
            ) : (
              <>
                {!orphan && (
                  <button
                    type="button"
                    onClick={() => {
                      pause.reset();
                      remove.reset();
                      run.reset();
                      setPicked("");
                      setChoice("asking");
                    }}
                    disabled={busy}
                    aria-label={`Run now ${name}`}
                    className={button}
                  >
                    Run now
                  </button>
                )}
                {!orphan && (
                  <button
                    type="button"
                    onClick={() => {
                      remove.reset();
                      run.reset();
                      pause.mutate(!s.paused);
                    }}
                    disabled={held}
                    aria-label={`${s.paused ? "Resume" : "Pause"} ${name}`}
                    className={button}
                  >
                    {s.paused ? "Resume" : "Pause"}
                  </button>
                )}
                {!orphan && (
                  <button
                    type="button"
                    onClick={() => {
                      pause.reset();
                      remove.reset();
                      run.reset();
                      change.reset();
                      setChoice("closed");
                      setConfirming(false);
                      setEditing(true);
                    }}
                    disabled={held}
                    aria-label={`Edit ${name}`}
                    className={button}
                  >
                    Edit
                  </button>
                )}
                <button type="button" onClick={() => setHistory((open) => !open)} aria-expanded={history} aria-label={`History ${name}`} className={button}>
                  History
                </button>
                <button
                  type="button"
                  onClick={() => {
                    pause.reset();
                    remove.reset();
                    run.reset();
                    change.reset();
                    setChoice("closed");
                    setConfirming(true);
                  }}
                  disabled={held}
                  aria-label={`Remove ${name}`}
                  className={button}
                >
                  Remove
                </button>
              </>
            )}
          </div>
        </div>
      )}
      <LockedReason reason={reason} />
      {history && <History schedule={s} name={name} fleet={fleet} />}
      {choice !== "closed" && !orphan && (
        <div className="mt-2 flex flex-wrap items-center gap-2 text-xs text-neutral-300">
          <span>{runQuestion}</span>
          {choice === "asking" ? (
            <>
              <button type="button" onClick={() => run.mutate({ on: "choose" })} disabled={busy} className={button}>
                Let Foundry choose
              </button>
              <button type="button" onClick={() => setChoice("picking")} disabled={busy} className={button}>
                Choose a machine
              </button>
            </>
          ) : (
            <>
              <select name="machine" aria-label="Machine" value={picked} disabled={busy} onChange={(e) => setPicked(e.target.value)} className={`${inlineField} font-sans`}>
                <option value="">this machine</option>
                {others.map((m) => (
                  <option key={m.id} value={m.id} disabled={!m.online}>
                    {m.online ? m.name : `${m.name} (offline)`}
                  </option>
                ))}
              </select>
              <button type="button" onClick={() => run.mutate(whereOf(picked || undefined))} disabled={busy} className={button}>
                Run
              </button>
            </>
          )}
          <button type="button" onClick={() => setChoice("closed")} disabled={busy} className={button}>
            Cancel
          </button>
        </div>
      )}
      {choice === "picking" && machines.isError && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          Could not read the machines: {machines.error.message}
        </p>
      )}
      {run.isSuccess && (
        <div className="mt-1 flex flex-wrap items-baseline gap-x-2 text-xs text-neutral-400">
          <p role="status">{run.data.session === null ? "Waiting for a machine with room" : run.data.warning ? `Started. ${run.data.warning}` : "Started"}</p>
          {started && (
            <Link to="/terminals/$terminalId" params={{ terminalId: started.terminal }} className="text-sky-300 hover:underline">
              Open its session
            </Link>
          )}
        </div>
      )}
      {error && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {error.message}
        </p>
      )}
    </li>
  );
}
