import { useMutation, useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { createContext, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { handBack, resumeSession, runEvents, stopSession, takeOver, type Blockers, type FactoryStatus, type HostSession, type ManualWorkspace, type RunEvent } from "./api";
import { FactoryMark, RunPr } from "./FactoryMark";
import { parseRun } from "./factory";
import type { FactoryRun } from "./fleet";
import { integrationOf } from "./integrations";
import { archiveOf } from "./Archive";
import { couldNot, plural, sessionGlyph, sessionLabel } from "./labels";
import type { HostRunItem, Lane } from "./lanes";
import { button, dangerButton } from "./Modal";
import { pollEvery } from "./poll";
import { ProjectFace } from "./ProjectFace";
import { glyphText, StateGlyph } from "./StateGlyph";

export interface GateTail {
  gate: number;
  attempt?: number;
  text: string;
  code?: number;
}

export interface GateOutputs {
  tail?: GateTail;
  requested?: number;
  latest?: number;
  spent?: true;
}

const ACTED_ON = new Set(["gate_sent_back", "feedback_relaunching", "feedback_forwarding", "regate_relaunching"]);

const ATTEMPT_STEP = /^(?:gate-requested|gate-failing|ci-waiting) (\d+)( |$)/;

export const TAIL_LINES = 20;

export const GATE_EVERY = 10_000;

export function gateTail(run: string, events: RunEvent[]): GateOutputs {
  const parts = parseRun(run);
  const name = parts ? new RegExp(`^fac/${parts.issue}-${parts.attempt}-g(\\d+)$`) : /^fac\/\d+-\d+-g(\d+)$/;
  let found: { gate: number; text: string } | undefined;
  let requested: number | undefined;
  let latest = 0;
  let spent = false;
  const codes = new Map<number, number>();
  const attempts = new Map<number, number>();
  for (const { event, data } of events) {
    if (typeof data.attempt === "number") latest = Math.max(latest, data.attempt);
    if (event === "gate_cleanup_failed" && typeof data.dir === "string" && typeof data.error === "string") {
      const gate = name.exec(data.dir)?.[1];
      if (gate !== undefined) found = { gate: Number(gate), text: data.error };
    } else if (event === "step_changed" && typeof data.step === "string") {
      const named = ATTEMPT_STEP.exec(data.step);
      if (named) latest = Math.max(latest, Number(named[1]));
      const ended = /^gate-ended (\d+) (-?\d+)$/.exec(data.step);
      if (ended) codes.set(Number(ended[1]), Number(ended[2]));
      const asked = /^gate-requested (\d+) (\d+)( |$)/.exec(data.step);
      if (asked) {
        attempts.set(Number(asked[2]), Number(asked[1]));
        requested = Number(asked[2]);
        spent = false;
      }
    }
    if (ACTED_ON.has(event)) spent = true;
  }
  const attempt = found && attempts.get(found.gate);
  const code = found && codes.get(found.gate);
  const tail = found && { gate: found.gate, ...(attempt !== undefined && { attempt }), text: found.text, ...(code !== undefined && { code }) };
  return { ...(tail && { tail }), ...(requested !== undefined && { requested }), ...(latest > 0 && { latest }), ...(spent && { spent: true as const }) };
}

const failed = (tail: GateTail) => tail.code !== undefined && tail.code !== 0;

function shown(lane: Lane, { tail, requested, latest, spent }: GateOutputs): GateTail | undefined {
  if (!tail) return undefined;
  if (tail.attempt !== undefined && latest !== undefined && tail.attempt !== latest) return undefined;
  if (lane === "gate") return !spent && (requested === undefined || tail.gate === requested) ? tail : undefined;
  return failed(tail) ? tail : undefined;
}

const asksEvents = (run: HostRunItem) => run.lane === "gate" || (run.lane === "building" && (run.mark.gateTries ?? 0) > 0);

function useGateTail(run: HostRunItem): GateTail | undefined {
  const asks = asksEvents(run);
  const { data } = useQuery({
    queryKey: ["runEvents", run.run, run.mark.step, run.mark.gating ?? false, run.mark.gateTries ?? 0],
    queryFn: () => runEvents(run.run),
    enabled: asks,
    retry: false,
    refetchInterval: pollEvery(GATE_EVERY, asks && run.lane === "gate"),
  });
  return asks && data ? shown(run.lane, gateTail(run.run, data)) : undefined;
}

function waitsOn(host: HostRunItem["host"], label: string): string | undefined {
  if (host.waits_on) return `Waits on ${host.waits_on}`;
  if (host.unreachable) return `Waits on ${label}, which is not answering`;
  return undefined;
}

function ShellCommand({ command, running }: { command: string; running: boolean }) {
  const code = useRef<HTMLElement>(null);
  const [copied, setCopied] = useState<"copied" | "selected" | null>(null);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(command);
      setCopied("copied");
    } catch {
      const range = document.createRange();
      if (code.current) range.selectNodeContents(code.current);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);
      setCopied("selected");
    }
  };
  return (
    <span className="flex min-w-0 flex-col gap-0.5">
      <span className="flex min-w-0 items-center gap-2">
        <code ref={code} className="min-w-0 truncate rounded bg-neutral-950 px-1.5 py-0.5 font-mono text-xs text-neutral-300">
          {command}
        </code>
        <button type="button" className={button} onClick={() => void copy()}>
          {copied === "copied" ? "Copied" : "Copy"}
        </button>
      </span>
      {copied === "selected" && <span className="text-xs text-neutral-500">Selected: press Ctrl+C or ⌘C to copy it.</span>}
      {!running && <span className="text-xs text-neutral-500">It works only while the workspace runs.</span>}
    </span>
  );
}

function TailView({ tail }: { tail: GateTail }) {
  const text = tail.text.split("\n").slice(-TAIL_LINES).join("\n");
  const box = useRef<HTMLPreElement>(null);
  useLayoutEffect(() => {
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [text]);
  return (
    <section aria-label="Gate output" className="flex flex-col gap-1">
      <span className="flex items-center gap-2 text-xs text-neutral-400">
        Gate output
        <span className="text-neutral-500">gate {tail.gate}</span>
        {failed(tail) && <span className="text-amber-300">Exit code {tail.code}</span>}
      </span>
      <pre ref={box} className="max-h-40 overflow-auto rounded bg-neutral-950 px-2 py-1.5 font-mono text-[11px] leading-4 whitespace-pre-wrap text-neutral-300">
        {text}
      </pre>
    </section>
  );
}

export function RunCard({
  mark,
  title,
  project,
  minutes,
  machine,
  list,
  accent,
  children,
}: {
  mark: FactoryRun;
  title: string;
  project: string;
  minutes: number;
  machine?: string;
  list: boolean;
  accent: string;
  children?: ReactNode;
}) {
  const id = useId();
  const name = title || (mark.issue === undefined ? mark.run : `Issue ${mark.issue}`);
  const heading = mark.prUrl ? (
    <a href={mark.prUrl} target="_blank" rel="noreferrer" className="hover:underline hover:decoration-neutral-600 hover:underline-offset-4">
      {name}
    </a>
  ) : (
    name
  );
  const issue = <FactoryMark run={mark} compact />;
  const face = (
    <span className="flex min-w-0 items-center gap-1.5">
      <ProjectFace project={project} />
      <span className="truncate">{project}</span>
    </span>
  );
  const pr = <RunPr run={mark} />;
  const facts = (
    <>
      {pr}
      {mark.prUrl && <span className="text-neutral-600">·</span>}
      <span className="shrink-0">{plural(minutes, "min")}</span>
      {machine && <span className="shrink-0">· {machine}</span>}
    </>
  );
  if (list)
    return (
      <article aria-labelledby={id} className="flex flex-col gap-1.5 px-4 py-2.5">
        <span className="flex items-center gap-3">
          <h3 id={id} className="min-w-0 flex-1 truncate text-sm font-medium text-neutral-100" title={title}>
            {heading}
          </h3>
          {issue}
          <span className="hidden min-w-0 items-center gap-1.5 text-xs text-neutral-500 sm:flex">
            {face}
            <span className="text-neutral-600">·</span>
            {facts}
          </span>
        </span>
        {children}
      </article>
    );
  return (
    <article aria-labelledby={id} className="relative flex flex-col gap-1 overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60 px-4 py-3">
      <span aria-hidden="true" className={`absolute inset-y-0 left-0 w-1 ${accent}`} />
      <div className="flex items-baseline gap-2">
        <h3 id={id} className="line-clamp-2 min-w-0 flex-1 text-[15px] font-semibold text-neutral-100" title={title}>
          {heading}
        </h3>
        {issue}
      </div>
      <span className="flex min-w-0 flex-col gap-0.5 text-xs text-neutral-500">
        {face}
        <span className="flex min-w-0 items-center gap-1.5">{facts}</span>
      </span>
      {children}
    </article>
  );
}

const accent: Partial<Record<Lane, string>> = { gate: "bg-violet-500/70", review: "bg-emerald-500/70" };

export const Keyboards = createContext<{ sessions?: HostSession[]; factory?: Record<string, FactoryStatus> }>({});

export const buildingNow = (run: { step?: string; gating?: boolean } | undefined) => run?.step === "building" && !run.gating;

export function keyboardOffer(session: HostSession | undefined, building: boolean): "take" | "hand" | undefined {
  if (!session || session.task.kind !== "factory" || session.state === "finished" || session.state === "failed") return undefined;
  if (session.keyboard.holder === "person") return "hand";
  return session.keyboard.holder === "factory" && building ? "take" : undefined;
}

export function KeyboardButton({ session, building }: { session: HostSession; building: boolean }) {
  const offer = keyboardOffer(session, building);
  const take = useMutation({ mutationFn: () => takeOver(session.session) });
  const hand = useMutation({ mutationFn: () => handBack(session.session) });
  const resetTake = take.reset;
  const resetHand = hand.reset;
  useEffect(() => {
    resetTake();
    resetHand();
  }, [offer, resetTake, resetHand]);
  if (!offer) return null;
  const mutation = offer === "take" ? take : hand;
  return (
    <span className="flex shrink-0 flex-col items-start gap-1">
      <button type="button" disabled={mutation.isPending} onClick={() => mutation.mutate()} className={`shrink-0 ${button}`}>
        {offer === "take" ? "Take over" : "Hand back"}
      </button>
      {mutation.isError && (
        <span role="alert" className="text-xs text-red-400">
          {couldNot(offer === "take" ? "take over" : "hand back", mutation.error)}
        </span>
      )}
    </span>
  );
}

export function HostRunCard({ run, machine, list = false }: { run: HostRunItem; machine?: string; list?: boolean }) {
  const tail = useGateTail(run);
  const kind = integrationOf(run.host.kind);
  const label = kind?.label ?? run.host.kind;
  const power = run.host.power ?? "unknown";
  const waits = waitsOn(run.host, label);
  const ofRun = newestHostSessions(useContext(Keyboards).sessions).filter((s) => s.task.kind === "factory" && s.task.run === run.run);
  const session = ofRun.find((s) => s.state !== "finished" && s.state !== "failed") ?? ofRun[0];
  const building = buildingNow(run.mark);
  return (
    <RunCard mark={run.mark} title={run.title} project={run.project} minutes={run.minutes} machine={machine} list={list} accent={accent[run.lane] ?? "bg-sky-500/70"}>
      <span className={`flex min-w-0 gap-x-3 gap-y-1 text-xs text-neutral-500 ${list ? "flex-wrap items-center" : "flex-col"}`}>
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="shrink-0 text-neutral-400">{label}</span>
          <span className="truncate font-mono text-neutral-300">{run.host.workspace}</span>
          <span className="text-neutral-600">·</span>
          <span className="shrink-0 rounded border border-neutral-700 px-1 text-[11px] text-neutral-300">{power}</span>
        </span>
        {waits && <span className="text-amber-300">{waits}</span>}
        {kind && <ShellCommand command={kind.open(run.host.workspace)} running={power === "running"} />}
      </span>
      {session && <KeyboardButton session={session} building={building} />}
      {tail && <TailView tail={tail} />}
    </RunCard>
  );
}

export function newestHostSessions(sessions: HostSession[] | undefined): HostSession[] {
  const newest = new Map<string, HostSession>();
  for (const s of sessions ?? []) {
    const had = newest.get(s.session);
    if (!had || s.generation > had.generation) newest.set(s.session, s);
  }
  return [...newest.values()];
}

export function attachCommand(vimsId: string, session: HostSession): string {
  return `vims exec ${vimsId} --tty -- tmux attach-session ${session.task.kind === "factory" ? "-r " : ""}-t foundry-${session.session}`;
}

const powerWord: Record<Exclude<HostSession["power"], "running">, string> = { asleep: "asleep", paused: "asleep", stopped: "stopped", unknown: "unknown" };

const reasons = (blockers: Blockers): string[] => [
  ...(blockers.error ? [blockers.error] : []),
  ...(blockers.uncommitted.length > 0 ? [`Uncommitted: ${blockers.uncommitted.join(", ")}`] : []),
  ...(blockers.unpushed.length > 0 ? [`Unpushed: ${blockers.unpushed.join(", ")}`] : []),
  ...(blockers.submodules.length > 0 ? [`Submodules: ${blockers.submodules.join(", ")}`] : []),
  ...(blockers.detached ? ["Its folder is no longer a git worktree"] : []),
];

export function RelayCard({
  session,
  workspace,
  project,
  unreachable,
  machine,
  list = false,
}: {
  session: HostSession;
  workspace: ManualWorkspace;
  project: string;
  unreachable: boolean;
  machine?: string;
  list?: boolean;
}) {
  const id = useId();
  const standing = `${session.state}:${session.generation}:${workspace.removal_asked === true}:${workspace.removed === true}`;
  const [refused, setBlockers] = useState<{ blockers: Blockers; at: string }>();
  const blockers = refused?.at === standing ? refused.blockers : undefined;
  const stop = useMutation({ mutationFn: () => stopSession(session.session) });
  const resume = useMutation({ mutationFn: () => resumeSession(session.session) });
  const archive = useMutation(archiveOf(workspace.workspace));
  const state = unreachable ? "unreachable" : session.state;
  const glyph = sessionGlyph[state];
  const ended = session.state === "failed" || session.state === "finished";
  const gone = workspace.removed === true;
  const leaving = workspace.removal_asked === true && !gone;
  const open = !gone && !leaving;
  const failed = [
    { mutation: stop, what: "stop" },
    { mutation: resume, what: "resume" },
    { mutation: archive, what: "archive" },
  ].find(({ mutation }) => mutation.isError);
  const doStop = () => {
    resume.reset();
    archive.reset();
    stop.mutate();
  };
  const doResume = () => {
    stop.reset();
    archive.reset();
    resume.mutate();
  };
  const doArchive = (force: boolean) => {
    stop.reset();
    resume.reset();
    const at = standing;
    archive.mutate(force, { onSuccess: (found) => setBlockers(found ? { blockers: found, at } : undefined) });
  };
  const labels = [
    session.stop_pending && "Stop pending",
    session.prompt_unconfirmed && "First prompt unconfirmed",
    session.fresh_resume && "Resume started a fresh session",
  ].filter((label): label is string => typeof label === "string");
  return (
    <article aria-labelledby={id} className={list ? "flex flex-col gap-1.5 px-4 py-2.5" : "relative flex flex-col gap-1.5 overflow-hidden rounded-xl border border-neutral-800 bg-neutral-900/60 px-4 py-3"}>
      <div className="flex items-baseline gap-2">
        <h3 id={id} className="min-w-0 flex-1 truncate font-mono text-[15px] font-semibold text-neutral-100">
          {workspace.name}
        </h3>
        {machine && <span className="shrink-0 text-xs text-neutral-500">{machine}</span>}
      </div>
      <p className="flex min-w-0 items-center gap-1.5 font-mono text-xs text-neutral-500">
        <ProjectFace project={project} />
        <span className="truncate">
          {project} · {workspace.branch}
        </span>
      </p>
      <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-neutral-500">
        <span className="flex items-center gap-1.5">
          <StateGlyph glyph={glyph} still />
          <span className={glyphText[glyph]}>{sessionLabel[state]}</span>
        </span>
        {session.power !== "running" && <span className="rounded border border-neutral-700 px-1 text-[11px] text-neutral-300">{powerWord[session.power]}</span>}
        <span>model: Vims</span>
        {gone && <span className="text-neutral-300">Archived</span>}
        {leaving && <span className="text-neutral-300">Archiving</span>}
        {labels.map((label) => (
          <span key={label} className="text-amber-300">
            {label}
          </span>
        ))}
      </p>
      {session.failure !== undefined && (
        <section className="flex flex-col gap-1">
          <span className="text-xs text-amber-300">Launch failed</span>
          <pre className="max-h-40 overflow-auto rounded bg-neutral-950 px-2 py-1.5 font-mono text-[11px] leading-4 whitespace-pre-wrap text-neutral-300">{session.failure}</pre>
        </section>
      )}
      {open && workspace.vims_id && (
        <>
          <ShellCommand command={attachCommand(workspace.vims_id, session)} running={session.power === "running"} />
          <span className="text-xs text-neutral-500">This command does not go through Foundry's fence.</span>
          <span className="text-xs text-neutral-500">Vims keeps the end of what the terminal shows for 7 days, readable by its organisation's admins.</span>
        </>
      )}
      {failed && (
        <p role="alert" className="text-xs text-red-400">
          {couldNot(`${failed.what} ${workspace.name}`, failed.mutation.error)}
        </p>
      )}
      {blockers && (
        <section className="flex flex-col gap-0.5">
          <span className="text-xs font-medium text-red-400">Archiving now would lose this work</span>
          <ul className="flex flex-col gap-0.5 text-xs text-amber-300">
            {reasons(blockers).map((reason) => (
              <li key={reason}>{reason}</li>
            ))}
          </ul>
        </section>
      )}
      <span className="flex flex-wrap items-center gap-1.5 pt-1">
        {open && (
          <>
            <Link to="/terminals/$terminalId" params={{ terminalId: session.session }} className={button}>
              Open terminal
            </Link>
            {!ended && (
              <button type="button" className={button} disabled={stop.isPending} onClick={doStop}>
                Stop
              </button>
            )}
            {ended && (
              <button type="button" className={button} disabled={resume.isPending} onClick={doResume}>
                Resume
              </button>
            )}
            <button type="button" className={button} disabled={archive.isPending} onClick={() => doArchive(false)}>
              Archive
            </button>
            {blockers && (
              <>
                <button type="button" className={dangerButton} disabled={archive.isPending} onClick={() => doArchive(true)}>
                  Archive anyway
                </button>
                <button type="button" className={button} onClick={() => setBlockers(undefined)}>
                  Cancel
                </button>
              </>
            )}
          </>
        )}
      </span>
    </article>
  );
}
