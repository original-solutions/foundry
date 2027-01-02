import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useState, type ReactNode } from "react";
import { focusRing, outlined, usePhone } from "./AccountDialog";
import { PlusIcon } from "./accountIcons";
import { sessionDefaults, startEffort } from "./accounts";
import { listMachines, type Placing, type Project } from "./api";
import type { MachineView } from "./fleet";
import type { ScheduleChange, ScheduleSlot, SlotEvent } from "./generated/rest";
import type { Capabilities, OnLimit, TrailState } from "./generated/wire";
import { makeWorkspace, whereOf } from "./launch";
import { MachineOptions } from "./MachineOptions";
import { useMediaQuery } from "./media";
import { button, dangerButton, inlineField } from "./Modal";
import { BOARD_BUSY_EVERY, pollEvery } from "./poll";
import { browserZone, changeSchedule, clockOf, endWords, firstLine, limitOf, listSchedules, pauseSchedule, removeSchedule, repeatText, runsUnasked, scheduleRuns, schedulesKey, sentence, slotText, type ListedSchedule } from "./scheduleApi";
import { ScheduleEdit } from "./ScheduleEdit";
import { groupsOf, lastText, namesOf, nextText, type GroupedBy, type ScheduleGroup } from "./scheduleGroups";
import { PlayIcon, RepeatIcon } from "./scheduleIcons";
import { ProjectChip } from "./ProjectChip";
import { RowMenu, ScheduleLinks } from "./ScheduleParts";
import { ScheduleToday } from "./ScheduleToday";
import { ScheduleWeek } from "./ScheduleWeek";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { Page, pageAction, type PageProps } from "./SettingsRow";
import { useNow } from "./StepsPanel";
import { PowerSwitch } from "./Switch";
import { took } from "./trail";
import { ChevronRightIcon } from "./workflowIcons";

export function SettingsSchedules({ state, machines, here, onSchedule }: PageProps) {
  const acting = actingCoordinator(machines, here);
  const access = settingAccess("schedule", acting, state.protocols, state.protocol);
  const limits = settingAccess("away", acting, state.protocols, state.protocol);
  const reason = access.editable ? undefined : access.reason;
  const seq = state.settings.seq;
  const list = useQuery({ queryKey: [...schedulesKey, seq], queryFn: listSchedules, retry: false, placeholderData: (previous) => previous });
  const projects = state.settings.projects;
  const [lit, setLit] = useState<string[]>([]);
  const [histories, setHistories] = useState<string[]>([]);
  const [editing, setEditing] = useState<ReadonlyMap<string, GroupedBy>>(new Map());
  const [weekOpen, setWeekOpen] = useState(false);
  const defaultEffort = startEffort(sessionDefaults(state.settings.accounts).effort);
  const now = useNow();
  const phone = usePhone();
  const roomy = useMediaQuery("(min-width: 1080px)", true);
  const schedules = list.data ?? [];
  const names = namesOf(schedules, projects);
  const hasWeek = schedules.some((s) => projects.some((p) => p.id === s.project));
  const week = (look: string) =>
    hasWeek && (
      <button type="button" aria-expanded={weekOpen} onClick={() => setWeekOpen((open) => !open)} className={`rounded-md bg-(--set-card) leading-[normal] font-semibold text-(--set-text) hover:bg-(--set-raised) ${outlined} ${focusRing} ${look}`}>
        The week{!phone && <span aria-hidden> →</span>}
      </button>
    );
  const add = (look: string) =>
    onSchedule && (
      <button type="button" onClick={() => onSchedule({ every: "day", hour: 9, minute: 0 })} disabled={!access.editable} className={look}>
        {!phone && <PlusIcon />}
        <span className="md:mt-px">Add schedule</span>
      </button>
    );

  return (
    <div className="relative md:[&>section>header_h2]:leading-[25px] max-md:[&>section>header_h2]:text-[26px] max-md:[&>section>header_h2]:font-normal">
      {roomy && week("absolute top-0.5 left-[300px] z-10 h-[34px] w-[201px] text-[13px]")}
      <Page title="Schedules" intro={phone ? undefined : intro} action={phone ? undefined : add(pageAction)}>
        <div className="-mt-0.5 flex flex-col gap-[22px] font-flow">
          <LockedReason reason={onSchedule && reason} className="" />
          {list.isError && (
            <p role="alert" className="text-[13px] text-(--set-err)">
              Could not read the schedules: {list.error.message}
            </p>
          )}
          {list.data && schedules.length === 0 && <p className="text-[13px] text-(--set-muted)">No schedules. Choose Repeat in New task to add one.</p>}
          {schedules.length > 0 && <ScheduleToday schedules={schedules} projects={projects} now={now} zone={browserZone()} phone={phone} />}
          {phone && (hasWeek || onSchedule) && (
            <div className="-mt-[10px] flex gap-2.5">
              {week("h-[46px] flex-[158] rounded-[9px] text-[14px]")}
              {add(`${pageAction} h-[46px] flex-[190] justify-center rounded-[9px] text-[14px]`)}
            </div>
          )}
          {!phone && !roomy && hasWeek && <div>{week("h-[34px] px-4 text-[13px]")}</div>}
          {weekOpen && hasWeek && <ScheduleWeek schedules={schedules} projects={projects} lit={lit} onLight={setLit} onAdd={access.editable ? onSchedule : undefined} />}
          {groupsOf(schedules, projects, editing).map((group) => (
            <Group key={group.key} group={group} phone={phone}>
              {group.schedules.map((s) => (
                <Row
                  key={s.id}
                  schedule={s}
                  name={names.get(s.id) ?? firstLine(s.prompt)}
                  alone={group.schedules.length === 1}
                  projects={projects}
                  fleet={machines}
                  lit={lit.includes(s.id)}
                  onLight={setLit}
                  history={histories.includes(s.id)}
                  onHistory={() => setHistories((was) => (was.includes(s.id) ? was.filter((id) => id !== s.id) : [...was, s.id]))}
                  editing={editing.has(s.id)}
                  onEditing={(on) => setEditing((was) => new Map([...[...was].filter(([id]) => id !== s.id), ...(on ? [[s.id, s] as const] : [])]))}
                  reason={reason}
                  limitLocked={limits.editable ? undefined : limits.reason}
                  here={here}
                  capabilities={state.capabilities}
                  defaultEffort={defaultEffort}
                  now={now}
                  phone={phone}
                />
              ))}
            </Group>
          ))}
          <ScheduleLinks phone={phone} />
          {phone && <p className="text-[12px] leading-[17px] text-(--set-muted)">{intro}</p>}
          {schedules.length > 0 && <p className="text-[12px] leading-[17px] text-(--set-muted)">{runsUnasked}</p>}
        </div>
      </Page>
    </div>
  );
}

const intro = "Tasks that start on their own at set times, each in a fresh workspace on any machine with room. A fired run may still wait for a slot.";

const phoneCard = `rounded-xl bg-(--set-card) ${outlined}`;

function Group({ group, phone, children }: { group: ScheduleGroup; phone: boolean; children: ReactNode }) {
  const id = useId();
  if (phone) {
    return (
      <section aria-labelledby={id} className="leading-[normal]">
        <div className="mx-0.5">
          <p className="text-[17px] text-(--set-text)">{sentence(group.repeat)}</p>
          <h3 id={id} title={group.prompt} className="mt-[13px] line-clamp-3 text-[14px] leading-[19px] break-words text-(--set-muted)">
            {group.task}
          </h3>
        </div>
        <ul className={`mt-[13px] ${group.schedules.length === 1 ? "" : `divide-y divide-(--set-border) overflow-hidden ${phoneCard}`}`}>{children}</ul>
      </section>
    );
  }
  return (
    <section aria-labelledby={id} className={`@container overflow-hidden rounded-[10px] leading-[normal] ${outlined}`}>
      <header className="flex items-center min-h-10 gap-2.5 bg-(--set-card) px-3.5 py-2">
        <RepeatIcon className="text-(--set-muted)" />
        <h3 id={id} title={group.prompt} className="min-w-0 truncate font-flow-mono text-[12px] font-medium text-(--set-text)">
          {group.task}
        </h3>
        <p className="-mt-px shrink-0 text-[12px] text-(--set-dim)">{group.repeat}</p>
      </header>
      <ul>{children}</ul>
    </section>
  );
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

function Slot({ slot: { slot, end, events, transcript }, zone, fleet }: { slot: ScheduleSlot; zone: string; fleet: MachineView[] }) {
  const time = slotText(slot, zone);
  const at = (kind: SlotEvent["event"]["event"]) => events.find((e) => e.event.event === kind)?.at;
  const machineName = (id: string) => fleet.find((m) => m.id === id)?.name ?? events.find((e) => e.writer === id)?.writer_name ?? id;
  const placed = events.flatMap(({ event }) => (event.event === "placed" ? [machineName(event.machine)] : []));
  const firedAt = end === "not_started" ? at("fired") : undefined;
  const onlyFired = firedAt !== undefined && events.every((e) => e.event.event === "fired");
  const from = at("started");
  const to = at("ended") ?? at("archived");
  const lasted = from !== undefined && to !== undefined ? [took(to - from)] : [];
  const parts = firedAt !== undefined ? [time, `fired at ${slotText(firedAt, zone)}, not started`] : [time, ...placed.slice(-1), endWords[end], ...lasted];
  return (
    <li>
      <div role="group" aria-label={time}>
        <p className="text-neutral-300">{parts.join(" · ")}</p>
        {!onlyFired && (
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
  name,
  alone,
  projects,
  fleet,
  lit,
  onLight,
  history,
  onHistory,
  editing,
  onEditing,
  reason,
  limitLocked,
  here,
  capabilities,
  defaultEffort,
  now,
  phone,
}: {
  schedule: ListedSchedule;
  name: string;
  alone: boolean;
  projects: Project[];
  fleet: MachineView[];
  lit: boolean;
  onLight: (ids: string[]) => void;
  history: boolean;
  onHistory: () => void;
  editing: boolean;
  onEditing: (on: boolean) => void;
  reason: string | undefined;
  limitLocked: string | undefined;
  here: string | undefined;
  capabilities: Record<string, Capabilities>;
  defaultEffort: string;
  now: number;
  phone: boolean;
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
  const change = useMutation({
    mutationFn: (c: ScheduleChange) => changeSchedule(s.id, c),
    onSuccess: async () => {
      await reread();
      onEditing(false);
    },
  });
  const started = fleet.flatMap((m) => m.workspaces.flatMap((w) => w.sessions)).find((session) => session.id === run.data?.session);
  const busy = pause.isPending || remove.isPending || run.isPending || change.isPending;
  const held = busy || reason !== undefined;
  const error = pause.error ?? remove.error ?? run.error ?? change.error;
  const project = projects.find((p) => p.id === s.project)?.name;
  const orphan = project === undefined;
  const limit = limitOf(s);
  const [open, setOpen] = useState(false);
  const shown = alone || open;
  const resetAll = () => {
    pause.reset();
    remove.reset();
    run.reset();
    change.reset();
  };
  const ask = () => {
    resetAll();
    setPicked("");
    setChoice("asking");
  };
  const toggle = () => {
    remove.reset();
    run.reset();
    pause.mutate(!s.paused);
  };
  const edit = () => {
    resetAll();
    setChoice("closed");
    setConfirming(false);
    onEditing(true);
  };
  const askRemove = () => {
    resetAll();
    setChoice("closed");
    onEditing(false);
    setConfirming(true);
  };
  const acts = [
    ...(orphan ? [] : [{ label: "Edit", disabled: held, act: edit }]),
    { label: history ? "Hide history" : "History", act: onHistory },
    { label: "Remove", disabled: held, act: askRemove },
  ];
  const quiet = editing && !orphan;
  const ownZone = s.zone === browserZone() ? "" : `${s.zone} · `;
  const details = `${ownZone}${s.model}${s.effort ? ` · ${s.effort}` : ""} · ${limit.minutes} min, then ${thenWords[limit.then]}`;
  const next = orphan ? "—" : s.paused ? <span className="text-(--set-warn)">paused</span> : nextText(s, now);
  const title = project ?? <span className="text-(--set-warn)">project removed</span>;
  const time = clockOf(s.when.hour, s.when.minute);
  const confirm = (
    <div className="flex shrink-0 items-center gap-2">
      <button type="button" autoFocus onClick={() => setConfirming(false)} disabled={busy} className={button}>
        Cancel
      </button>
      <button type="button" onClick={() => remove.mutate()} disabled={held} className={dangerButton}>
        Remove schedule
      </button>
    </div>
  );
  const rowMenu = <RowMenu name={name} acts={acts} />;
  const power = (children?: ReactNode) => (
    <PowerSwitch label={`Schedule ${name}`} size="small" checked={!s.paused} disabled={held} onChange={toggle}>
      {children}
    </PowerSwitch>
  );
  const wide = (
    <div className="flex min-h-[26px] flex-wrap items-center gap-x-3.5 gap-y-2 @[860px]:flex-nowrap">
      <ProjectChip id={s.project} projects={projects} />
      <p title={project} className="min-w-0 flex-1 truncate text-[13px] font-semibold text-(--set-text) @[860px]:w-[220px] @[860px]:flex-none">
        {title}
      </p>
      <p className="w-[60px] shrink-0 font-flow-mono text-[13px] text-(--set-text)">{time}</p>
      <p className="order-last min-w-0 basis-full text-[12px] text-(--set-muted) @[860px]:order-none @[860px]:flex-1 @[860px]:basis-0">
        {lastText(s, now)} · {next}
        <span data-details=""> · {details}</span>
      </p>
      {confirming ? (
        confirm
      ) : (
        <>
          {!orphan && !quiet && (
            <>
              <button type="button" onClick={ask} disabled={busy} aria-label={`Run now ${name}`} className={`flex h-[26px] shrink-0 items-center gap-1.5 rounded-md px-[9px] text-[12px] font-semibold text-(--set-text) hover:bg-(--set-raised) disabled:opacity-50 ${outlined} ${focusRing}`}>
                <PlayIcon className="text-(--set-muted)" />
                Run now
              </button>
              {power()}
            </>
          )}
          {!quiet && rowMenu}
        </>
      )}
    </div>
  );
  const summary = (
    <>
      {sentence(repeatText(s.when))}
      {!orphan && s.paused && <span className="text-(--set-warn)"> · paused</span>}
    </>
  );
  const controls = !orphan && !quiet && !confirming && (
    <div className="mt-3 flex gap-2.5">
      <div className={`flex h-[46px] w-[158px] shrink-0 items-center rounded-[9px] bg-(--set-card) pl-[14px] ${outlined}`}>
        {power(<span className="block w-[71px] text-[13px] text-(--set-text)">Schedule </span>)}
      </div>
      <button type="button" onClick={ask} disabled={busy} aria-label={`Run now ${name}`} className={`${pageAction} h-[46px] flex-1 justify-center rounded-[9px] text-[14px]`}>
        Run now
      </button>
    </div>
  );
  const narrow = (
    <>
      <div className="relative flex min-h-[69px] items-center gap-3 py-2.5">
        {!alone && <button type="button" aria-expanded={open} aria-label={name} onClick={() => setOpen((was) => !was)} className={`absolute inset-0 rounded-xl ${focusRing}`} />}
        <div className="min-w-0 flex-1">
          <p className="truncate text-[15px] text-(--set-text)">{title}</p>
          <p className="mt-[7px] truncate text-[12.5px] text-(--set-muted)">
            {summary}
            {alone ? (
              <>
                {" · "}
                <button type="button" aria-expanded={history} onClick={onHistory} className={`relative rounded before:absolute before:-inset-2 ${focusRing}`}>
                  {history ? "Hide history" : "View history"}
                </button>
              </>
            ) : (
              ` · ${sentence(lastText(s, now, " at "))}`
            )}
            {ownZone && ` · ${s.zone}`}
          </p>
        </div>
        <p className={`shrink-0 text-[14px] ${alone ? "text-(--set-accent-text)" : "text-(--set-muted)"}`}>{time}</p>
        {shown && !confirming && !quiet ? <span className="relative flex">{rowMenu}</span> : !shown && <ChevronRightIcon className="text-(--set-muted)" />}
      </div>
      {shown && (
        <div className="pb-3">
          <p className="text-[12.5px] leading-[17px] text-(--set-muted)">
            {lastText(s, now)} · {next} · {details}
          </p>
          {confirming ? (
            <div className="mt-3">{confirm}</div>
          ) : (
            !alone && controls
          )}
        </div>
      )}
    </>
  );
  return (
    <li
      aria-label={name}
      data-lit={lit || undefined}
      onMouseEnter={() => onLight([s.id])}
      onMouseLeave={() => onLight([])}
      onFocus={() => onLight([s.id])}
      onBlur={() => onLight([])}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || busy || choice === "closed" || !event.currentTarget.contains(event.target as Node)) return;
        event.stopPropagation();
        setChoice("closed");
      }}
      className={`transition-colors duration-200 ${phone ? (alone ? "" : "px-[15px]") : "border-t border-(--set-border) px-3.5 pt-[11px] pb-3 not-last:pt-[10.75px] not-last:pb-[12.25px]"} ${lit ? "bg-(--set-accent-wash)" : ""}`}
    >
      <div className={phone ? `${alone ? `px-[15px] ${phoneCard}` : ""} ${quiet || history ? "pb-3" : ""}` : undefined}>
        {phone ? narrow : wide}
        {quiet && (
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
              onEditing(false);
            }}
          />
        )}
        <LockedReason reason={reason} />
        {history && <History schedule={s} name={name} fleet={fleet} />}
      </div>
      {phone && alone && controls}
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
                <MachineOptions machines={others} />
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
