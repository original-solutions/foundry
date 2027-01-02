import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { type MouseEvent, type ReactNode, useContext, useRef, useState } from "react";
import { mergeRun, type Project } from "../api";
import type { IssueRef } from "../generated/wire";
import { useExperiment } from "../experiments";
import { inRepo, inReview, issueShown, prNumber } from "../factory";
import { NO_RUN_SLOT } from "../generated/limits";
import { offlineNamed, type MachineView } from "../fleet";
import { PointMenuTrigger } from "../TerminalMenu";
import { CardMenu, CardMenuButton, StopDialog, useCardActs } from "./CardMenu";
import { ChangeFlag } from "./ChangeFlag";
import { CopyLink } from "./CopyLink";
import { button, Modal, primaryButton } from "../Modal";
import { GithubMark, LucideFactory, LucideGitMerge, LucideLoader } from "./icons";
import { BUTTON, look } from "./look";
import { DecisionPart } from "./DecisionPart";
import { AlertHead, DirectorBlock, NeedActions } from "./NeedYou";
import { forgetNow, useForgetRefused } from "./forgetRefused";
import { toggleProject, useFlowFilter } from "./filter";
import { pastUsual } from "./lanes";
import { MergeCheck, UnlocksLine } from "./MergeBrief";
import { QueueActions } from "./QueueActions";
import type { Reach } from "./reach";
import { ResolveButton, ResolveRefusal } from "./ResolveButton";
import { ReviewIcon } from "./ReviewIcon";
import { longerThanClamp, RunMessage } from "./RunMessage";
import { OfflineLine, Stranded } from "./OfflineLine";
import { ageText, attemptOf, type FlowCard as Placed, type FlowEnded, type FlowTerminal, issueOf, liveOf, newestGate } from "./place";
import { needOf, TONE } from "./needText";
import { idOf, lookAt } from "./changes";
import { activityText, lastKnown, projectChip, rowLook, sessionLook, shadowLook, titleOf } from "./cardText";
import { Names, namesOf, Unlocks } from "./Unlocked";
import { FlowBoardContext } from "./useFlowBoard";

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

function TerminalRow({ terminal, card, now }: { terminal: FlowTerminal; card: Placed; now: number }) {
  return <Row {...rowLook(terminal, card, now)} />;
}

function EndedRow({ ended, card, now }: { ended: FlowEnded; card: Placed; now: number }) {
  return <Row {...sessionLook(ended, card, now)} />;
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
  if (reach?.offline) return <p className="min-w-0 truncate text-xs leading-[normal] text-(--flow-dim)">{lastKnown(text, reach)}</p>;
  const age = live.activity_since === undefined ? undefined : ageText(now - live.activity_since);
  const checks = live.activity === "checks";
  const parts = (
    <>
      {checks && <GithubMark className="size-3 shrink-0" />}
      <LucideLoader className={`${reach ? "flow-muted-icon" : "flow-activity-spin"} size-3 shrink-0`} />
      <span className="min-w-0 truncate text-(--flow-muted)">{text}</span>
    </>
  );
  const waits = live.activity === "waiting_on_machine" && live.note;
  return (
    <>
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
      {waits && (
        <p data-wait-note className="text-xs leading-[17px] break-words text-(--flow-muted)">
          {waits}
        </p>
      )}
    </>
  );
}

const blockerText = (b: IssueRef) => inRepo(b.repo, b.number);

function machineText(id: string, machines: MachineView[], reach: Reach | undefined): string {
  const machine = machines.find((m) => m.id === id);
  if (machine === undefined) return "";
  return offlineNamed(machine.name, machine.status === "offline" && reach === undefined);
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

export function ReadyReason({ card }: { card: Placed }) {
  const reason = card.ready?.reason;
  if (!reason || reason === NO_RUN_SLOT) return null;
  return (
    <p data-ready-reason className="text-xs leading-[17px] break-words text-(--flow-muted)">
      {reason}
    </p>
  );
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
  const looked = () => lookAt([idOf(card)]);
  if (alert) return <AlertHead item={alert} onIssue={looked} projectChip={chip} machines={machines.map((m) => m.name)} />;
  const gate = card.kind === "run" ? newestGate(card.workspaces)?.workspace.name : undefined;
  return (
    <div className={`group/head flex items-center leading-[normal] pointer-coarse:flex-wrap pointer-coarse:gap-y-7 ${gap}`}>
      {chip}
      {issue &&
        (issue.url ? (
          <span className={`inline-flex items-center pointer-coarse:flex-wrap pointer-coarse:gap-y-7 ${gap}`}>
            <a href={issue.url} target="_blank" rel="noreferrer" onClick={looked} className={`${link} text-(--flow-muted)`}>
              {issueShown(issue.issue)}
            </a>
            {!peek && <CopyLink url={issue.url} what={issueShown(issue.issue)} />}
          </span>
        ) : (
          <span className={`font-flow-mono ${size} text-(--flow-muted)`}>{issueShown(issue.issue)}</span>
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

function MergeNote({ note }: { note: string | undefined }) {
  if (!note) return null;
  return (
    <p data-merge-note className="text-xs leading-[17px] break-words text-(--flow-muted)">
      {note}
    </p>
  );
}

function ResolveConflicts({ run, url, note }: { run: string; url: string; note: string | undefined }) {
  return (
    <div className="flex flex-col gap-1 pt-1">
      <MergeNote note={note} />
      <div data-actions className="flex flex-wrap gap-1.5 max-md:gap-2">
        <ResolveButton run={run} />
        <a href={url} target="_blank" rel="noreferrer" className={look(false)}>
          Open PR
        </a>
      </div>
      <ResolveRefusal run={run} />
    </div>
  );
}

export const mergeable = (card: Placed): boolean => {
  const live = liveOf(card);
  return card.kind === "run" && card.column === "merge" && live !== undefined && inReview(live) && prNumber(live.pr_url ?? card.prUrl) !== undefined;
};

export function MergeActions({ card, projects, peek = false }: { card: Placed; projects: Project[]; peek?: boolean }) {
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
  const blocked = merged || pending ? undefined : live?.merge_blocked;
  if (asking && (blocked || live?.queue)) setAsking(false);
  const url = live?.pr_url ?? card.prUrl;
  const pr = prNumber(url);
  if (!mergeable(card) || !live || !url) return null;
  if (live.queue) return <QueueActions run={live.run} queue={live.queue} url={url} pr={pr} title={titleOf(card)} peek={peek} conflict={live.conflict === true} check={<MergeCheck card={card} projects={projects} />} />;
  if (live.conflict === true) return <ResolveConflicts run={live.run} url={url} note={live.merge_note} />;
  const title = titleOf(card);
  const confirm = () => {
    setAsking(false);
    merge.mutate(live.run);
  };
  return (
    <div className="flex flex-col gap-1 pt-1">
      <MergeNote note={live.merge_note} />
      <div data-actions className="flex flex-wrap gap-1.5 max-md:gap-2">
        {blocked ? (
          <span className="min-w-0 self-center text-xs wrap-anywhere text-(--flow-muted) max-md:flex-1">{blocked}</span>
        ) : (
          <button
            type="button"
            disabled={merged || pending}
            onClick={() => {
              forgetNow(client, mutationKey);
              merge.reset();
              setAsking(true);
            }}
            className={`${BUTTON} gap-1.5 bg-(--flow-ok) text-(--flow-on-accent) disabled:opacity-60 max-md:flex-1`}
          >
            <LucideGitMerge className="size-3.5 shrink-0 max-md:size-4" />
            {merged ? "Merged" : pending ? "Merging…" : "Merge"}
          </button>
        )}
        <a href={url} target="_blank" rel="noreferrer" className={look(false)}>
          Open PR
        </a>
      </div>
      {failed && (
        <p role="alert" className={`min-w-0 text-xs wrap-anywhere ${TONE.err}`}>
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
  onReview,
  reach,
  stranded,
}: {
  card: Placed;
  now: number;
  projects: Project[];
  machines: MachineView[];
  typical: number | undefined;
  selected?: boolean;
  onPick?: (event: MouseEvent, keep?: boolean) => void;
  onReview?: (event: MouseEvent) => void;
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
  const naming = useExperiment("unlocks");
  const board = useContext(FlowBoardContext);
  const names = naming ? namesOf(card, board?.columns.next ?? [], projects) : [];
  const named = names.length > 0;
  const onClick = (event: MouseEvent) => {
    if (!(event.target instanceof Element) || event.target.closest(`${INNER}, [data-unlocked]`) || !box.current?.contains(event.target)) return;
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
          <div className={`flex items-center gap-1.5 ${named ? "flex-wrap" : ""}`}>
            <div className={`min-w-0 ${named ? "flex-auto" : "flex-1"}`}>
              <Head card={card} projects={projects} machines={machines} />
            </div>
            <div className={named ? "ml-auto flex items-center gap-1.5" : "contents"}>
              <Unlocks count={named ? names.length : undefined} />
              {menu && card.kind !== "ready" && <CardMenuButton acts={acts} />}
            </div>
          </div>
          <h3 title={title} className="line-clamp-5 break-words text-[13px] leading-[18px] font-normal text-(--flow-text)">
            {title}
          </h3>
          {named && <Names card={card} names={names} />}
          {card.review && (
            <button type="button" data-review onClick={onReview} className="flex max-w-full items-center gap-[5px] self-start text-left text-[11px] text-(--flow-muted) hover:text-(--flow-text)">
              <ReviewIcon review={card.review} className="size-[11px]" />
              {card.review.line}
            </button>
          )}
          <ReadyReason card={card} />
          {need && card.run?.held && <RunMessage kind={card.run.held} text={need.reason} clamp={clamps} tight={clamps && need.reason.length <= WHOLE_REASON_AFTER && longerThanClamp(need.reason)} />}
          {need && !card.run?.held && (
            <p data-reason className={`text-xs leading-[17px] break-words ${clamps ? "line-clamp-8 " : ""}${TONE[need.tone]}`}>
              {need.reason}
            </p>
          )}
          {need && clamps && need.reason.length > WHOLE_REASON_AFTER && (
            <button type="button" onClick={(event) => onPick?.(event, true)} className="self-start text-xs text-(--flow-muted) underline underline-offset-2">
              Whole reason
            </button>
          )}
          {card.column === "need" && <DirectorBlock card={card} />}
          {card.column === "need" && <DecisionPart card={card} />}
          {card.kind !== "alert" && (card.terminals.length > 0 || card.ended || card.shadows) && (
            <ul className="flex flex-col border-t border-(--flow-border) pt-1.5">
              {card.terminals
                .filter((t) => t.kind === "session" && t.seat === undefined)
                .map((t) => (
                  <TerminalRow key={t.terminal} terminal={t} card={card} now={now} />
                ))}
              {card.ended && <EndedRow key={card.ended.workspace} ended={card.ended} card={card} now={now} />}
              {card.shadows?.map((shadow) => (
                <Row key={shadow.workspace} {...shadowLook(shadow, card, now)} />
              ))}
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
          {card.column === "need" && <NeedActions card={card} now={now} quiet />}
          {mergeable(card) && <UnlocksLine card={card} projects={projects} />}
          <MergeActions card={card} projects={projects} />
          {menu && <CardMenu acts={acts} at={menuAt} onClose={() => setMenuAt(undefined)} onEscape={() => box.current?.focus()} />}
          <StopDialog card={card} open={stopping} onOpenChange={setStopping} />
        </article>
      </PointMenuTrigger>
    </div>
  );
}
