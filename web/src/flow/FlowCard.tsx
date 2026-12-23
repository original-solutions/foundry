import { type Mutation, useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { type MouseEvent, type ReactNode, useRef, useState } from "react";
import { type LiveRun, mergeRun, type Project, resolveConflictsRun, type SessionState, type TerminalState } from "../api";
import type { IssueRef, RunActivity } from "../generated/wire";
import { letters } from "../face";
import { gateWorkspace, inReview, prNumber } from "../factory";
import { NO_RUN_SLOT } from "../generated/limits";
import { type MachineView, stuckBuildText } from "../fleet";
import { PointMenuTrigger } from "../TerminalMenu";
import { CardMenu, CardMenuButton, StopDialog, useCardActs } from "./CardMenu";
import { ChangeFlag } from "./ChangeFlag";
import { CopyLink } from "./CopyLink";
import { button, Modal, primaryButton } from "../Modal";
import { GithubMark, LucideFactory, LucideGitMerge, LucideGitPullRequestArrow, LucideLoader } from "./icons";
import { BUTTON, look } from "./look";
import { AlertHead, DirectorBlock, NeedActions, needOf, needTitle, TONE } from "./NeedYou";
import { useForgetRefused } from "./forgetRefused";
import { toggleProject, useFlowFilter } from "./filter";
import { pastUsual } from "./lanes";
import { MergeCheck, UnlocksLine } from "./MergeBrief";
import type { Reach } from "./reach";
import { longerThanClamp, RunMessage } from "./RunMessage";
import { OfflineLine, Stranded } from "./OfflineLine";
import { ageText, type FlowCard as Placed, type FlowEnded, type FlowTerminal, issueOf, newestGate } from "./place";

const CHIPS = [
  "text-(--flow-chip-1) bg-(--flow-chip-1-fill)",
  "text-(--flow-chip-2) bg-(--flow-chip-2-fill)",
  "text-(--flow-chip-3) bg-(--flow-chip-3-fill)",
  "text-(--flow-chip-4) bg-(--flow-chip-4-fill)",
  "text-(--flow-chip-5) bg-(--flow-chip-5-fill)",
];

const SESSION: Record<SessionState, { label: string; dot: string; text: string }> = {
  starting: { label: "Starting", dot: "bg-(--flow-accent)", text: "text-(--flow-accent-text)" },
  working: { label: "Working", dot: "bg-(--flow-accent)", text: "text-(--flow-accent-text)" },
  waiting_for_you: { label: "Waiting for you", dot: "bg-(--flow-warn)", text: "text-(--flow-warn)" },
  failed: { label: "Failed", dot: "bg-(--flow-err)", text: "text-(--flow-err)" },
  stuck: { label: "Stuck", dot: "bg-(--flow-err)", text: "text-(--flow-err)" },
  idle: { label: "Idle", dot: "bg-(--flow-dim)", text: "text-(--flow-muted)" },
  finished: { label: "Ended", dot: "bg-(--flow-dim)", text: "text-(--flow-muted)" },
  unreachable: { label: "Unreachable", dot: "bg-(--flow-dim)", text: "text-(--flow-muted)" },
};

const SHELL: Record<TerminalState, string> = { running: "Open", exited: "Ended", unreachable: "Unreachable" };

export const leadOf = (card: Placed) => card.lead?.terminal ?? card.terminals[0]?.terminal;

export const liveOf = (card: Placed): LiveRun | undefined => (card.run && card.run.held === undefined ? card.run.item : undefined);

export const attemptOf = (live: LiveRun): number => live.gate_attempt ?? live.gate_retries_used + 1;

function Row({ dot, name, nameLook = "text-(--flow-text)", label, labelLook, model, age }: { dot: string; name: string; nameLook?: string; label: string; labelLook: string; model?: string; age?: string }) {
  return (
    <li className="flex min-w-0 flex-wrap items-center gap-1.5 py-[3px] text-xs leading-[normal]">
      <span data-dot aria-hidden className={`size-1.5 shrink-0 rounded-full ${dot}`} />
      <span className={nameLook}>{name}</span>
      {model && <span className="font-flow-mono text-[10px] leading-[normal] text-(--flow-dim) @max-[200px]:hidden">{model}</span>}
      <span className="ml-auto flex max-w-full items-center gap-1.5">
        <span className={`min-w-0 text-[11px] ${labelLook}`}>{label}</span>
        {age && <span className="shrink-0 font-flow-mono text-[11px] text-(--flow-muted)">{age}</span>}
      </span>
    </li>
  );
}

export type RowLook = { dot: string; name: string; nameLook?: string; label: string; labelLook: string; model?: string; age?: string };

function sessionLook(session: { state: SessionState; since?: number; model?: string; workspace: string }, card: Placed, now: number): RowLook {
  const age = session.since === undefined ? undefined : ageText(now - session.since);
  const home = card.workspaces.find((w) => w.workspace.id === session.workspace)?.workspace.name;
  const name = home !== undefined && gateWorkspace(home) ? "gate" : "claude";
  if (card.column === "merge" && card.kind === "run" && session.state === "idle") return { dot: "bg-(--flow-ok)", name, label: "Done", labelLook: "text-(--flow-ok)", model: session.model, age };
  const look = SESSION[session.state];
  return { dot: look.dot, name, label: look.label, labelLook: look.text, model: session.model, age };
}

export function rowLook(terminal: FlowTerminal, card: Placed, now: number): RowLook {
  if (terminal.kind === "shell") return { dot: "bg-(--flow-dim)", name: "shell", nameLook: "text-(--flow-muted)", label: SHELL[terminal.state], labelLook: "text-(--flow-muted)" };
  const look = sessionLook(terminal, card, now);
  return terminal.settled && card.run?.held ? { ...look, label: stuckBuildText(card.run.item) } : look;
}

function TerminalRow({ terminal, card, now }: { terminal: FlowTerminal; card: Placed; now: number }) {
  return <Row {...rowLook(terminal, card, now)} />;
}

function EndedRow({ ended, card, now }: { ended: FlowEnded; card: Placed; now: number }) {
  return <Row {...sessionLook(ended, card, now)} />;
}

const ACTIVITY: Record<RunActivity, string | null> = {
  setting_up: "Setting up the build",
  building: null,
  gate_running: "Running the test suite",
  gate_slot: "Waiting for a gate machine",
  gate_session: "Checking the acceptance criteria",
  checks: "Waiting for GitHub checks",
  reviewing: "Reviewing the pull request",
  ruling: "Director ruling on disputed findings",
  sending_back: "Sending findings back to the build",
  finishing: "Marking the pull request ready",
  backing_off: "Backing off after a gate error",
  archiving: "Archiving workspace",
  waiting_on_machine: "Waiting for machine",
  waiting_for_turn: "Waiting for session turn",
  waiting_for_director_token: null,
  unknown: null,
};

export function directorTokenWait(machines: MachineView[]): string {
  const acting = machines.find((machine) => machine.acting === true);
  return `Waiting: the Director's token is not set on ${acting?.name ?? "the acting coordinator"}`;
}

export function activityText(live: LiveRun, machines: MachineView[]): string | null | undefined {
  return live.activity === "waiting_for_director_token" ? directorTokenWait(machines) : live.activity && ACTIVITY[live.activity];
}

const KINDS = ["wrong", "stands", "unsure"] as const;

function ArbiterCount({ card }: { card: Placed }) {
  const findings = liveOf(card)?.ruling?.findings ?? [];
  const parts = KINDS.map((kind) => ({ kind, count: findings.filter((finding) => finding.ruling === kind).length })).filter(({ count }) => count > 0);
  if (parts.length === 0) return null;
  return <div className="min-w-0 truncate text-xs leading-[normal] text-(--flow-muted)">{`Director: ${parts.map(({ kind, count }) => `${count} ${kind}`).join(" · ")}`}</div>;
}

function Activity({ card, machines, now, reach }: { card: Placed; machines: MachineView[]; now: number; reach?: Reach }) {
  const live = liveOf(card);
  if (!live || (card.column !== "building" && card.column !== "gate")) return null;
  const text = activityText(live, machines);
  if (!text) return null;
  if (reach?.offline) return <p className="min-w-0 truncate text-xs leading-[normal] text-(--flow-dim)">{`Last known: ${text}`}</p>;
  const age = live.activity_since === undefined ? undefined : ageText(now - live.activity_since);
  const checks = live.activity === "checks";
  const parts = (
    <>
      {checks && <GithubMark className="size-3 shrink-0" />}
      <LucideLoader className={`${reach ? "opacity-50" : "flow-activity-spin"} size-3 shrink-0`} />
      <span className="min-w-0 truncate text-(--flow-muted)">{text}</span>
    </>
  );
  return (
    <div role="status" aria-label={age === undefined ? text : `${text}, ${age}`} className="flex min-w-0 items-center gap-1.5 text-xs leading-[normal]">
      {checks && live.pr_url ? (
        <a href={`${live.pr_url}/checks`} target="_blank" rel="noreferrer" className="flex min-w-0 items-center gap-1.5 text-(--flow-muted) hover:underline">
          {parts}
        </a>
      ) : (
        parts
      )}
      {age !== undefined && <span className="ml-auto shrink-0 text-(--flow-dim)">{age}</span>}
    </div>
  );
}

const blockerText = (b: IssueRef) => (b.repo ? `${b.repo}#${b.number}` : `#${b.number}`);

function machineText(id: string, machines: MachineView[], reach: Reach | undefined): string {
  const machine = machines.find((m) => m.id === id);
  if (machine === undefined) return "";
  return machine.status === "offline" && reach === undefined ? `${machine.name} (offline)` : machine.name;
}

function Meta({ card, machines, reach }: { card: Placed; machines: MachineView[]; reach?: Reach }) {
  const failed = card.prReadFailed === true && <span className="shrink-0 text-(--flow-warn)">PR read failed</span>;
  if (card.column === "need")
    return (
      failed && (
        <div data-meta className="flex items-center gap-2 text-[11px]">
          {failed}
        </div>
      )
    );
  const dim = "text-(--flow-dim)";
  let left: ReactNode;
  let right: string | null = null;
  const live = liveOf(card);
  if (card.ready) {
    const blockers = card.blocked ? (card.ready.blocked_by ?? []) : [];
    left = blockers.length > 0 ? `after ${blockers.map(blockerText).join(", ")} ${blockers.length === 1 ? "lands" : "land"}` : card.ready.high_priority ? "high priority" : "normal";
  } else if (live) {
    const built = machineText(live.machine, machines, reach);
    const gate = card.column === "gate" && live.gate_machine !== undefined && live.gate_machine !== live.machine ? machineText(live.gate_machine, machines, reach) : "";
    const where = live.host?.kind === "vims" ? `${live.host.workspace}${live.host.waits_on ? ` waits on ${live.host.waits_on}` : ""}` : gate || built;
    const wait = card.waitsForGateSlot ? "waiting for a gate slot" : card.feedbackWaiting ? "waiting for a feedback slot" : undefined;
    if (wait) {
      left = [where, wait].filter(Boolean).join(" · ");
    } else {
      const step = card.column === "gate" ? `attempt ${attemptOf(live)}` : card.column === "merge" ? "gate passed" : "";
      const text = [where, step, gate !== "" && live.host === undefined && built !== "" && `built on ${built}`].filter(Boolean).join(" · ");
      left =
        card.column === "merge" && live.conflict === true ? (
          <>
            {text}
            <span className={TONE.err}> · conflicts</span>
          </>
        ) : (
          text
        );
    }
    right = ageText(live.minutes_used * 60_000);
  } else {
    left = card.workspaces[0]?.machine?.name ?? null;
  }
  return (
    <div data-meta className="flex items-center gap-2 text-[11px]">
      {left !== null && left !== "" && <span title={typeof left === "string" ? left : undefined} className={`min-w-0 truncate ${dim}`}>{left}</span>}
      {failed}
      {(right !== null || card.dead) && (
        <span className="ml-auto flex items-center gap-1.5">
          {card.dead && <span className="text-(--flow-err)">dead</span>}
          {right !== null && <span className="font-flow-mono text-(--flow-muted)">{right}</span>}
        </span>
      )}
    </div>
  );
}

function Progress({ card, typical, still }: { card: Placed; typical: number | undefined; still: boolean }) {
  const live = liveOf(card);
  if (!live || card.waitsForGateSlot || typical === undefined || typical <= 0 || (card.column !== "building" && card.column !== "gate")) return null;
  const share = Math.min(live.minutes_used / typical, 1);
  const warn = card.column === "gate" || pastUsual(live.minutes_used, typical) !== undefined;
  return (
    <div role="progressbar" aria-label={`${live.minutes_used} of a typical ${typical} minutes`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(share * 100)} className="h-[3px] overflow-hidden rounded-full bg-(--flow-raised)">
      <div className={`h-full rounded-full ${still ? "bg-(--flow-dim)" : warn ? "bg-(--flow-warn)" : "bg-(--flow-accent)"}`} style={{ width: `${Math.round(share * 1000) / 10}%` }} />
    </div>
  );
}

export function titleOf(card: Placed): string {
  if (card.kind === "ready") return card.ready?.title ?? card.title;
  if (card.kind === "run") return card.title || (card.issue !== undefined ? `#${card.issue}` : "");
  if (card.kind === "manual") {
    const lead = card.lead?.kind === "session" ? card.lead.session : undefined;
    const title = card.workspaces.flatMap((w) => w.workspace.sessions).find((s) => s.id === lead)?.title;
    return title || card.workspaces[0]?.workspace.name || card.title;
  }
  if (card.kind === "alert") return needTitle(card);
  return card.title;
}

export function projectChip(id: string | undefined, projects: Project[]): { project: Project; letters: string; look: string } | undefined {
  const at = projects.findIndex((p) => p.id === id);
  if (at < 0) return undefined;
  return { project: projects[at], letters: letters(projects[at].name), look: `rounded px-[5px] py-0.5 font-flow-mono text-[10px] leading-[normal] font-semibold ${CHIPS[at % CHIPS.length]}` };
}

export function Head({ card, projects, machines, peek = false }: { card: Placed; projects: Project[]; machines: MachineView[]; peek?: boolean }) {
  const face = projectChip(card.project, projects);
  const issue = issueOf(card, projects);
  const pr = card.kind === "run" || card.kind === "manual" ? prNumber(card.prUrl) : undefined;
  const size = peek ? "text-[12px]" : "text-[11px]";
  const link = `font-flow-mono ${size} hover:underline`;
  const gap = peek ? "gap-2" : "gap-1.5";
  const chosen = useFlowFilter().project;
  const chip =
    face &&
    (peek ? (
      <span className={face.look}>{face.letters}</span>
    ) : (
      <button
        type="button"
        aria-label={`Filter by ${face.project.name}`}
        aria-pressed={chosen === face.project.id}
        onClick={() => toggleProject(face.project.id)}
        className={`${face.look} cursor-pointer`}
      >
        {face.letters}
      </button>
    ));
  const alert = card.kind === "alert" ? card.items[0] : undefined;
  if (alert) return <AlertHead item={alert} projectChip={chip} machines={machines.map((m) => m.name)} />;
  const gate = card.kind === "run" ? newestGate(card.workspaces)?.workspace.name : undefined;
  return (
    <div className={`group/head flex items-center leading-[normal] pointer-coarse:flex-wrap pointer-coarse:gap-y-7 ${gap}`}>
      {chip}
      {issue &&
        (issue.url ? (
          <span className={`inline-flex items-center pointer-coarse:flex-wrap pointer-coarse:gap-y-7 ${gap}`}>
            <a href={issue.url} target="_blank" rel="noreferrer" className={`${link} text-(--flow-muted)`}>
              #{issue.issue}
            </a>
            {!peek && <CopyLink url={issue.url} what={`#${issue.issue}`} />}
          </span>
        ) : (
          <span className={`font-flow-mono ${size} text-(--flow-muted)`}>#{issue.issue}</span>
        ))}
      {pr !== undefined && card.prUrl && (
        <span className={`inline-flex items-center pointer-coarse:flex-wrap pointer-coarse:gap-y-7 ${gap}`}>
          <a href={card.prUrl} target="_blank" rel="noreferrer" className={`${link} text-(--flow-ok)`}>
            PR #{pr}
          </a>
          {!peek && <CopyLink url={card.prUrl} what={`PR #${pr}`} />}
        </span>
      )}
      {gate !== undefined && (
        <span data-gate-workspace title={`Gate workspace ${gate}`} className="ml-auto min-w-0 truncate rounded pointer-coarse:max-w-fit pointer-coarse:grow pointer-coarse:basis-0 bg-(--flow-raised) px-1 font-flow-mono text-[10px] text-(--flow-muted)">
          gate · {gate}
        </span>
      )}
    </div>
  );
}

const settled = (m: Mutation<unknown, Error, unknown>) => m.state.status === "error" || m.state.status === "success";

function ResolveConflicts({ run, url }: { run: string; url: string }) {
  const client = useQueryClient();
  const mutationKey = ["flow-resolve-conflicts", run];
  const resolve = useMutation({ mutationKey, mutationFn: resolveConflictsRun });
  useForgetRefused(mutationKey, settled);
  const states = useMutationState({ filters: { mutationKey }, select: (m) => m.state });
  const last = states.at(-1);
  const asked = states.some((s) => s.status === "success");
  const resolving = last?.status === "pending";
  const failed = last?.status === "error" ? last.error : null;
  return (
    <div className="flex flex-col gap-1 pt-1">
      <div data-actions className="flex flex-wrap gap-1.5 max-md:gap-2">
        <button
          type="button"
          disabled={asked || resolving}
          onClick={() => {
            const cache = client.getMutationCache();
            for (const m of cache.findAll({ mutationKey, predicate: (m) => m.state.status === "error" })) cache.remove(m);
            resolve.reset();
            resolve.mutate(run);
          }}
          className={`${look(true)} gap-1.5 disabled:opacity-60`}
        >
          <LucideGitPullRequestArrow className="size-3.5 shrink-0 max-md:size-4" />
          {asked ? "Session asked" : resolving ? "Resolving…" : "Resolve conflicts"}
        </button>
        <a href={url} target="_blank" rel="noreferrer" className={look(false)}>
          Open PR
        </a>
      </div>
      {failed && (
        <p role="alert" className={`text-xs ${TONE.err}`}>
          {failed.message}
        </p>
      )}
    </div>
  );
}

export const mergeable = (card: Placed): boolean => {
  const live = liveOf(card);
  return card.kind === "run" && card.column === "merge" && live !== undefined && inReview(live) && prNumber(live.pr_url ?? card.prUrl) !== undefined;
};

export function MergeActions({ card, projects }: { card: Placed; projects: Project[] }) {
  const [asking, setAsking] = useState(false);
  const client = useQueryClient();
  const live = liveOf(card);
  const mutationKey = ["flow-merge", live?.run ?? card.key];
  const merge = useMutation({ mutationKey, mutationFn: mergeRun });
  useForgetRefused(mutationKey);
  const states = useMutationState({ filters: { mutationKey }, select: (m) => m.state });
  const last = states.at(-1);
  const merged = states.some((s) => s.status === "success");
  const pending = last?.status === "pending";
  const failed = last?.status === "error" ? last.error : null;
  const url = live?.pr_url ?? card.prUrl;
  const pr = prNumber(url);
  if (!mergeable(card) || !live || !url) return null;
  if (live.conflict === true) return <ResolveConflicts run={live.run} url={url} />;
  const title = titleOf(card);
  const confirm = () => {
    setAsking(false);
    merge.mutate(live.run);
  };
  return (
    <div className="flex flex-col gap-1 pt-1">
      <div data-actions className="flex flex-wrap gap-1.5 max-md:gap-2">
        <button
          type="button"
          disabled={merged || pending}
          onClick={() => {
            const cache = client.getMutationCache();
            for (const m of cache.findAll({ mutationKey, predicate: (m) => m.state.status === "error" })) cache.remove(m);
            merge.reset();
            setAsking(true);
          }}
          className={`${BUTTON} gap-1.5 bg-(--flow-ok) text-(--flow-on-accent) disabled:opacity-60 max-md:flex-1`}
        >
          <LucideGitMerge className="size-3.5 shrink-0 max-md:size-4" />
          {merged ? "Merged" : pending ? "Merging…" : "Merge"}
        </button>
        <a href={url} target="_blank" rel="noreferrer" className={look(false)}>
          Open PR
        </a>
      </div>
      {failed && (
        <p role="alert" className={`text-xs ${TONE.err}`}>
          {failed.message}
        </p>
      )}
      <Modal open={asking} onOpenChange={setAsking} title={`Merge PR #${pr}?`} description={title} wide>
        <MergeCheck card={card} projects={projects} />
        <div className="mt-3 flex justify-end gap-2">
          <button type="button" onClick={() => setAsking(false)} className={button}>
            Cancel
          </button>
          <button type="button" onClick={confirm} className={primaryButton}>
            Merge
          </button>
        </div>
      </Modal>
    </div>
  );
}

const WHOLE_REASON_AFTER = 160;

export const INNER = "a, button, input, textarea, select, label, [role=menu], [role=menuitem], [role=dialog]";

export function focusCard(root: ParentNode | null | undefined, key?: string, still = false): boolean {
  const cards = [...(root?.querySelectorAll<HTMLElement>("article[data-card]") ?? [])];
  const card = key === undefined ? cards[0] : cards.find((a) => a.dataset.card === key);
  card?.focus({ preventScroll: still });
  return card !== undefined;
}

const DIRECTOR_DID = { answered: "Director answered", retried: "Director retried" } as const;

function DirectorLine({ card }: { card: Placed }) {
  const director = card.ready?.director;
  if (director !== "answered" && director !== "retried") return null;
  return (
    <p data-director-line className="flex items-center gap-1.5 border-t border-(--flow-border) pt-1.5 text-xs leading-[normal] text-(--flow-accent-text)">
      <LucideFactory className="flow-accent-icon size-3 shrink-0" />
      {DIRECTOR_DID[director]}
    </p>
  );
}

export function FlowCard({
  card,
  now,
  projects,
  machines,
  typical,
  selected = false,
  onPick,
  reach,
  stranded,
}: {
  card: Placed;
  now: number;
  projects: Project[];
  machines: MachineView[];
  typical: number | undefined;
  selected?: boolean;
  onPick?: (event: MouseEvent) => void;
  reach?: Reach;
  stranded?: { cards: Placed[]; since: number | undefined; onGo: (card: Placed) => void };
}) {
  const [menuAt, setMenuAt] = useState<{ x: number; y: number }>();
  const [stopping, setStopping] = useState(false);
  const box = useRef<HTMLElement>(null);
  const acts = useCardActs(card, projects, () => setStopping(true));
  const menu = card.kind !== "alert" && acts.length > 0;
  const title = titleOf(card);
  const need = card.column === "need" ? needOf(card) : undefined;
  const clamps = card.kind === "run" || card.kind === "manual";
  const openMenu = menu ? setMenuAt : undefined;
  const onClick = (event: MouseEvent) => {
    if (!(event.target instanceof Element) || event.target.closest(INNER) || !box.current?.contains(event.target)) return;
    if (card.kind === "alert") {
      box.current.querySelector<HTMLElement>("[data-primary]")?.click();
      return;
    }
    onPick?.(event);
  };
  return (
    <div className="@container">
      <PointMenuTrigger open={openMenu}>
        <article
          ref={box}
          tabIndex={-1}
          data-card={card.key}
          aria-label={title}
          aria-current={selected ? "true" : undefined}
          onClick={onClick}
          className={`group/card relative flex cursor-pointer scroll-my-16 flex-col gap-2 rounded-lg bg-(--flow-card) p-3 leading-[normal] ${reach?.offline && !selected ? "outline-dashed" : "outline-solid"} ${selected ? "outline-[1.5px] outline-offset-[-0.75px] outline-(--flow-accent)" : `outline-1 outline-offset-[-0.5px] ${need?.tone === "err" && card.kind !== "alert" ? "outline-(--flow-err-line)" : reach?.offline ? "outline-(--flow-dim)" : "outline-(--flow-border)"}`}`}
        >
          <ChangeFlag card={card} />
          <div className="flex items-center gap-1.5">
            <div className="min-w-0 flex-1">
              <Head card={card} projects={projects} machines={machines} />
            </div>
            {menu && card.kind !== "ready" && <CardMenuButton acts={acts} />}
          </div>
          <h3 title={title} className="line-clamp-5 break-words text-[13px] leading-[18px] font-normal text-(--flow-text)">
            {title}
          </h3>
          {card.ready?.reason && card.ready.reason !== NO_RUN_SLOT && (
            <p data-ready-reason className="text-xs leading-[17px] break-words text-(--flow-muted)">
              {card.ready.reason}
            </p>
          )}
          {need && card.run?.held && <RunMessage kind={card.run.held} text={need.reason} clamp={clamps} tight={clamps && need.reason.length <= WHOLE_REASON_AFTER && longerThanClamp(need.reason)} />}
          {need && !card.run?.held && (
            <p data-reason className={`text-xs leading-[17px] break-words ${clamps ? "line-clamp-8 " : ""}${TONE[need.tone]}`}>
              {need.reason}
            </p>
          )}
          {need && clamps && need.reason.length > WHOLE_REASON_AFTER && (
            <button type="button" onClick={(event) => onPick?.(event)} className="self-start text-xs text-(--flow-muted) underline underline-offset-2">
              Whole reason
            </button>
          )}
          {card.column === "need" && <DirectorBlock card={card} />}
          {card.kind !== "alert" && (card.terminals.length > 0 || card.ended) && (
            <ul className="flex flex-col border-t border-(--flow-border) pt-1.5">
              {card.terminals
                .filter((t) => t.kind === "session")
                .map((t) => (
                  <TerminalRow key={t.terminal} terminal={t} card={card} now={now} />
                ))}
              {card.ended && <EndedRow key={card.ended.workspace} ended={card.ended} card={card} now={now} />}
              {card.terminals
                .filter((t) => t.kind === "shell")
                .map((t) => (
                  <TerminalRow key={t.terminal} terminal={t} card={card} now={now} />
                ))}
            </ul>
          )}
          {reach?.offline && <OfflineLine reach={reach} now={now} />}
          {stranded && <Stranded {...stranded} now={now} />}
          <Activity card={card} machines={machines} now={now} reach={reach} />
          <ArbiterCount card={card} />
          <Meta card={card} machines={machines} reach={reach} />
          <DirectorLine card={card} />
          <Progress card={card} typical={typical} still={reach !== undefined} />
          {card.column === "need" && <NeedActions card={card} />}
          {mergeable(card) && <UnlocksLine card={card} projects={projects} />}
          <MergeActions card={card} projects={projects} />
          {menu && <CardMenu acts={acts} at={menuAt} onClose={() => setMenuAt(undefined)} onEscape={() => box.current?.focus()} />}
          <StopDialog card={card} open={stopping} onOpenChange={setStopping} />
        </article>
      </PointMenuTrigger>
    </div>
  );
}
