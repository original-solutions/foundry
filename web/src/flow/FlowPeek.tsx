import { type MutationFilters, useIsMutating, useMutation, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useSearch } from "@tanstack/react-router";
import { type ComponentType, type MouseEvent, type ReactNode, useEffect, useRef, useState } from "react";
import { ApiError, type Project, runFindings, settleFindings } from "../api";
import { retryable } from "../attention/attention";
import { issueShown } from "../factory";
import type { DirectorQuestion, HeldDraft } from "../generated/wire";
import { totals } from "../changes";
import { choiceOf, voterOf } from "../councilVote";
import { changesQuery, GLANCE_EVERY } from "../changesRead";
import { ended } from "../ends";
import { useExperiment } from "../experiments";
import { branchOf, locate, resumesHere } from "../fleet";
import { plural } from "../labels";
import { addLearning, directorCountsKey, directorLearningsKey } from "../directorApi";
import { useFleetView } from "../FleetView";
import { pollEvery } from "../poll";
import { newId } from "../projectApi";
import { reasonOf, resumableOn, useResume } from "../resume";
import { actingCoordinator } from "../settingAccess";
import { useNow } from "../StepsPanel";
import { type Act, actsFor, shellKey, useTerminalActions } from "../TerminalMenu";
import { usePeekEscape } from "../usePeekEscape";
import { ArbiterPart } from "./ArbiterPart";
import { cardLinkTargets, StopDialog, useFleetActs } from "./CardMenu";
import { idOf } from "./changes";
import { useCopied } from "./CopyLink";
import { DecisionPart } from "./DecisionPart";
import { Head, mergeable, MergeActions } from "./FlowCard";
import {
  LucideArchive,
  LucideCircleStop,
  LucideCopy,
  LucideExternalLink,
  LucideFactory,
  LucideFileDiff,
  LucideList,
  LucideLoader,
  LucideMaximize2,
  LucidePencil,
  LucidePlus13,
  LucideSquare,
  LucideSquareTerminal,
  LucideSquareTerminal13,
  LucideTerminal,
  LucideX,
} from "./icons";
import { look } from "./look";
import { forgetNow, forgetUnheld, keepRefused, succeeded, useForgetRefused } from "./forgetRefused";
import { decidable, DraftFoot, draftHead, draftKind, NeedActions, useEditedSend, useShownDraft } from "./NeedYou";
import type { RunAhead } from "./ahead";
import { GatePart, showsGate } from "./GatePart";
import { MergeBrief } from "./MergeBrief";
import { keepPeekDraft, peekDraft, usePeekDraft } from "./peekDraft";
import { PeekStages } from "./PeekStages";
import { onThis, PeekTerminal } from "./PeekTerminal";
import { type FlowCard as Placed, type FlowTerminal, liveOf, relayed, stoppable } from "./place";
import { recordViewed, useRecent } from "./recent";
import { Stage, StageDot } from "./RecentStrip";
import { Linked, RunMessage } from "./RunMessage";
import { directorTokenWait, leadOf, rowLook, titleOf } from "./cardText";
import { needOf, TONE } from "./needText";
import { usePeekClickAway } from "./usePeekClickAway";

const BUTTON = "flex h-[30px] shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 text-[12px] font-semibold";

const OUTLINE = `${BUTTON} outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid hover:outline-(--flow-muted)`;

const OUTLINED = `${OUTLINE} disabled:opacity-60 disabled:hover:outline-(--flow-border) max-md:h-10`;

const NONE_RESUMING: ReadonlyMap<string, string> = new Map();

const ACT_ICONS: Record<string, { name: string; Icon: ComponentType<{ className?: string }> }> = {
  changes: { name: "file-diff", Icon: LucideFileDiff },
  session: { name: "plus", Icon: LucidePlus13 },
  shell: { name: "square-terminal", Icon: LucideSquareTerminal13 },
  archive: { name: "archive", Icon: LucideArchive },
  steps: { name: "list", Icon: LucideList },
  rename: { name: "pencil", Icon: LucidePencil },
  end: { name: "circle-stop", Icon: LucideCircleStop },
};

const SHORT: Record<string, string> = { changes: "Changes", session: "New session", shell: "New shell", archive: "Archive", steps: "Steps", rename: "Rename", end: "End", clear: "Clear" };

const CONTROLS = ["steps", "rename", "end", "clear"];

function ActButton({ act, className, label, disabled }: { act: Act; className?: string; label?: string; disabled?: boolean }) {
  const icon = ACT_ICONS[act.key];
  return (
    <button type="button" onClick={act.run} disabled={disabled} className={[className, OUTLINED, act.danger ? "text-(--flow-err)" : "text-(--flow-text)"].filter(Boolean).join(" ")}>
      {icon && (
        <span data-icon={icon.name} aria-hidden className="shrink-0">
          <icon.Icon className="size-[13px]" />
        </span>
      )}
      {label ?? SHORT[act.key] ?? act.label}
    </button>
  );
}

const startingShellIn = (workspace: string | undefined): MutationFilters => ({
  mutationKey: shellKey,
  predicate: (mutation) => mutation.state.variables === workspace,
});

function WorkspaceActions({ card }: { card: Placed }) {
  const acts = useFleetActs(card);
  const client = useQueryClient();
  const workspace = card.workspaces[0]?.workspace;
  const starting = startingShellIn(workspace?.id);
  const shelling = useIsMutating(starting) > 0;
  if (acts.length === 0 || !workspace) return null;
  const right = acts.findIndex((act) => act.group === "end");
  const guarded = (act: Act): Act => (act.key === "shell" ? { ...act, run: () => void (client.isMutating(starting) === 0 && act.run()) } : act);
  return (
    <div role="group" aria-label="Workspace actions" className="flex flex-wrap items-center gap-2 leading-[normal]">
      {acts.map((act, i) => (
        <ActButton
          key={act.key}
          act={guarded(act)}
          className={i === right ? "ml-auto" : undefined}
          label={act.key === "sweep" ? `Clear ${ended(workspace).length} ended` : undefined}
          disabled={act.key === "shell" && shelling}
        />
      ))}
    </div>
  );
}

function TerminalControls({ id, gating }: { id: string; gating: boolean }) {
  const at = useTerminalActions();
  const found = at && locate(at.machines, id);
  const acts = at && found ? actsFor(id, at, found).filter((act) => CONTROLS.includes(act.key)) : [];
  return (
    <div role="group" aria-label="Terminal actions" className="flex flex-col gap-2 px-3 pt-2 pb-2.5 leading-[normal]">
      <div className="flex flex-wrap items-center gap-2">
        <Link to="/terminals/$terminalId" params={{ terminalId: id }} className={`${OUTLINED} text-(--flow-text)`}>
          <span data-icon="terminal" aria-hidden>
            <LucideTerminal className="size-[13px]" />
          </span>
          Attach
        </Link>
        {acts.map((act) => (
          <ActButton key={act.key} act={act} />
        ))}
      </div>
      {gating && <p className="text-[11px] text-(--flow-dim)">read-only while the gate runs</p>}
    </div>
  );
}

function RowIcon({ terminal }: { terminal: FlowTerminal }) {
  const look = "size-3.5";
  if (terminal.kind === "shell")
    return (
      <span data-icon="square-terminal" className="shrink-0">
        <LucideSquareTerminal className={look} />
      </span>
    );
  return (
    <span data-icon="loader" className="shrink-0">
      <LucideLoader className={`${look} flow-warn-icon`} />
    </span>
  );
}

function RowHead({ terminal, now, children }: { terminal: FlowTerminal; now: number; children: ReactNode }) {
  if (terminal.kind === "shell") return <div className="flex items-center">{children}</div>;
  return (
    <SessionHead session={terminal.session} terminal={terminal.terminal} now={now}>
      {children}
    </SessionHead>
  );
}

function SessionHead({ session, terminal, now, children }: { session: string; terminal: string; now: number; children: ReactNode }) {
  const { state, machines, link } = useFleetView();
  const resuming = useTerminalActions()?.resuming ?? NONE_RESUMING;
  const { start, pending, failed } = useResume(session, false);
  const resumable = resumableOn(state.records, terminal, now) === session;
  const owner = state.records.find((r) => r.kind === "session" && r.body.id === session)?.owner;
  const unreachable = machines.find((m) => m.id === owner)?.status === "offline";
  return (
    <>
      <div className={`flex items-center ${resumable ? "pr-3" : ""}`}>
        {children}
        {resumable && (
          <button
            type="button"
            onClick={start}
            disabled={pending || link.lostAt !== undefined || !resumesHere({ id: session }, unreachable, resuming)}
            title={unreachable ? "Its machine is unreachable" : undefined}
            className={`${OUTLINED} text-(--flow-text)`}
          >
            {pending ? "Resuming…" : "Resume"}
          </button>
        )}
      </div>
      {failed !== undefined && (
        <p role="alert" className={`px-3 pb-2.5 text-xs ${TONE.err}`}>
          {reasonOf(failed)}
        </p>
      )}
    </>
  );
}

function TerminalRows({ card, terminals, label, here, gating, open, onOpen }: { card: Placed; terminals: FlowTerminal[]; label: string; here: string | undefined; gating: boolean; open: string | undefined; onOpen: (terminal: string) => void }) {
  const now = useNow(30_000);
  return (
    <ul aria-label={label} className="flex w-full flex-col gap-2.5">
      {terminals.map((terminal) => {
        const look = rowLook(terminal, card, now);
        const expanded = terminal.terminal === open;
        return (
          <li key={terminal.terminal} className="flex flex-col overflow-hidden rounded-lg bg-(--flow-card) outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid">
            <RowHead terminal={terminal} now={now}>
              <button type="button" aria-expanded={expanded} onClick={() => onOpen(terminal.terminal)} className="flex min-w-0 flex-1 items-center gap-2.5 px-3 py-2.5 text-left leading-[normal]">
                <RowIcon terminal={terminal} />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="flex items-center gap-2">
                    <span className="text-[13px] font-semibold text-(--flow-text)">{look.name}</span>
                    {look.model && <span className="font-flow-mono text-[10px] text-(--flow-dim)">{look.model}</span>}
                  </span>
                  <span className={`font-flow-mono text-[11px] ${look.labelLook}`}>{look.label}</span>
                </span>
                {look.age && <span className="shrink-0 font-flow-mono text-[11px] text-(--flow-muted)">{look.age}</span>}
              </button>
            </RowHead>
            {expanded && (
              <>
                <PeekTerminal terminal={terminal} name={look.name} here={here} readOnly={gating} resumeOnRow />
                <TerminalControls id={terminal.terminal} gating={gating} />
              </>
            )}
          </li>
        );
      })}
    </ul>
  );
}

function CopyRow({ url, what }: { url: string; what: string }) {
  const { said, copy } = useCopied(url);
  return (
    <button type="button" aria-label={`Copy link to ${what}`} onClick={copy} className="ml-auto flex shrink-0 cursor-pointer items-center gap-[5px] rounded text-[11px] text-(--flow-muted) hover:text-(--flow-text)">
      <span data-icon="copy" aria-hidden>
        <LucideCopy className="size-3" />
      </span>
      <span className={said === "copied" ? "text-(--flow-ok)" : said === "failed" ? "text-(--flow-err)" : undefined}>{said === "copied" ? "Copied" : said === "failed" ? "Could not copy" : "Copy link"}</span>
    </button>
  );
}

function LinkRow({ label, url, what, tone }: { label: string; url: string; what: string; tone: string }) {
  return (
    <div className="flex items-center gap-3 border-b border-(--flow-border) px-0.5 py-[9px]">
      <dt className="w-24 shrink-0 text-[12px] text-(--flow-muted)">{label}</dt>
      <dd className="flex min-w-0 flex-1 items-center gap-3">
        <a href={url} target="_blank" rel="noreferrer" className={`flex min-w-0 items-center gap-[5px] font-flow-mono text-[11px] hover:underline ${tone}`}>
          {what}
          <span data-icon="external-link" aria-hidden className="shrink-0">
            <LucideExternalLink className="size-[11px]" />
          </span>
        </a>
        <CopyRow url={url} what={what} />
      </dd>
    </div>
  );
}

function Glance({ card, projects, changes }: { card: Placed; projects: Project[]; changes: string | undefined }) {
  const { data } = useQuery({ ...changesQuery(changes ?? ""), enabled: changes !== undefined, refetchInterval: pollEvery(GLANCE_EVERY, true), retry: false });
  const links = cardLinkTargets(card, projects);
  const sum = changes !== undefined && data ? totals(data) : undefined;
  if (links.length === 0 && !sum) return null;
  return (
    <dl className="flex w-full flex-col pt-1.5 leading-[normal]">
      {links.map((link) => (
        <LinkRow key={link.key} label={link.key === "issue" ? "Issue" : "Pull request"} url={link.url} what={link.what} tone={link.key === "issue" ? "text-(--flow-text)" : "text-(--flow-ok)"} />
      ))}
      {sum && (
        <div className="flex items-start gap-3 border-b border-(--flow-border) px-0.5 py-[9px]">
          <dt className="w-24 shrink-0 text-[12px] text-(--flow-muted)">Changes</dt>
          <dd className="font-flow-mono text-[11px] text-(--flow-text)">{`+${sum.added} −${sum.removed} · ${plural(sum.files, "file")}`}</dd>
        </div>
      )}
    </dl>
  );
}

interface Editing {
  text: string;
  opened: boolean;
  change: (text: string) => void;
  cancel: () => void;
  sent: () => void;
}

function runAsked(draft: HeldDraft | undefined): boolean {
  const kind = draftKind(draft);
  return Boolean(draft && kind && draftHead(draft) && kind.asks && draft.questions);
}

function NeedPart({ card, edit }: { card: Placed; edit: Editing | null }) {
  const now = useNow(30_000);
  const need = needOf(card);
  const draft = useShownDraft(card);
  const held = card.run?.held;
  const asked = held !== undefined && runAsked(draft);
  const own = card.run?.held ? card.run.item.reason : undefined;
  const repeated = need?.reason === own || need?.reason.trim() === draft?.questions?.trim();
  return (
    <div data-need className="flex flex-col gap-1.5">
      {need && held && !asked && <RunMessage kind={held} text={need.reason} />}
      {need && (!held || (asked && !repeated)) && (
        <p data-reason className={`text-xs leading-[17px] break-words whitespace-pre-line ${TONE[need.tone]}`}>
          <Linked text={need.reason} />
        </p>
      )}
      <DirectorPeek card={card} edit={edit} />
      <DecisionPart card={card} />
      {card.run?.held === "stuck" && <CouncilFindings run={card.run.item.run} retry={card.items.some(retryable)} />}
      <NeedActions card={card} now={now} drafts={false} inPeek />
    </div>
  );
}

function CouncilFindings({ run, retry }: { run: string; retry: boolean }) {
  const client = useQueryClient();
  const { state, machines, here } = useFleetView();
  const { picked = [], reason = "" } = usePeekDraft(run);
  const [listed, setListed] = useState(false);
  const queryKey = ["run-findings", run];
  const mutationKey = ["run-settle", run];
  const last = useMutationState({ filters: { mutationKey, exact: true }, select: (m) => ({ status: m.state.status, error: m.state.error }) }).at(-1);
  const sending = last?.status === "pending";
  const read = useQuery({ queryKey, queryFn: () => runFindings(run), retry: false });
  const settling = useMutation({
    mutationKey,
    mutationFn: (asked: { ids: string[]; reason: string }) => settleFindings(run, asked.ids, asked.reason),
    onMutate: () => forgetNow(client, mutationKey),
    onSuccess: (answer) => {
      forgetUnheld(client, mutationKey);
      client.setQueryData(queryKey, answer);
      keepPeekDraft(run, { picked: undefined, reason: undefined });
    },
    onError: () => {
      keepRefused(client, mutationKey);
      return client.invalidateQueries({ queryKey });
    },
  });
  if (read.data === undefined) {
    if (!read.error || (read.error instanceof ApiError && read.error.status === 404)) return null;
    return (
      <p role="alert" className={`text-xs ${TONE.err}`}>
        {`The council findings could not be read: ${read.error.message}`}
      </p>
    );
  }
  const open = read.data.findings.filter((f) => f.state === "open");
  if (open.length > 0 && !listed) setListed(true);
  const settled = read.data.findings.every((f) => f.state === "settled");
  const reviews = retry && read.data.council_stop === true;
  if (open.length === 0 && !(settled && (listed || reviews))) return null;
  const ids = open.filter((f) => picked.includes(f.id)).map((f) => f.id);
  const acting = actingCoordinator(machines, here);
  const older = acting && !acting.here && state.capabilities[acting.machine]?.council_settle !== true ? machines.find((m) => m.id === acting.machine) : undefined;
  const typed = reason.trim();
  return (
    <section aria-labelledby="flow-findings-head" data-findings className="flex flex-col gap-1.5 rounded-md border border-(--flow-border) bg-(--flow-raised) px-3 py-2.5">
      <h3 id="flow-findings-head" className="text-xs font-semibold text-(--flow-text)">
        Council findings
      </h3>
      {open.length === 0 ? (
        <div role="status" className="flex flex-col gap-1 text-xs text-(--flow-muted)">
          <p>All findings are settled. Retry reviews this commit again.</p>
          {!reviews && <p>{retry ? "The new attempt must first get past what stopped this run." : "This run has no Retry. Mark the issue ready again instead."}</p>}
        </div>
      ) : (
        <>
          <ul className="flex flex-col gap-1.5">
            {open.map((f) => (
              <li key={f.id}>
                <label className="flex items-start gap-2 text-xs leading-[17px] text-(--flow-text)">
                  {!older && (
                    <input
                      type="checkbox"
                      checked={picked.includes(f.id)}
                      disabled={sending}
                      onChange={(event) => keepPeekDraft(run, { picked: event.target.checked ? [...picked, f.id] : picked.filter((id) => id !== f.id) })}
                      className="mt-0.5 size-3.5 shrink-0 cursor-pointer accent-(--flow-accent)"
                    />
                  )}
                  <span className="flex min-w-0 flex-col">
                    <span className="flex flex-wrap gap-x-2 font-flow-mono text-[10px] text-(--flow-muted)">
                      <span>{f.id}</span>
                      {f.path !== undefined && <span className="break-all">{f.line === undefined ? f.path : `${f.path}:${f.line}`}</span>}
                    </span>
                    <span className="break-words whitespace-pre-line">{f.text}</span>
                  </span>
                </label>
              </li>
            ))}
          </ul>
          {older ? (
            <p className="text-xs text-(--flow-muted)">{`${older.name} runs an older Foundry. Update it to settle findings from here.`}</p>
          ) : (
            <>
              <textarea
                aria-label="Reason"
                rows={2}
                value={reason}
                disabled={sending}
                placeholder="Why these findings need no fix."
                onChange={(event) => keepPeekDraft(run, { reason: event.target.value })}
                className="w-full resize-y rounded-md border border-(--flow-border) bg-(--flow-bg) px-2.5 py-2 text-xs leading-[17px] text-(--flow-text) outline-none placeholder:text-(--flow-dim) focus:border-(--flow-muted)"
              />
              {last?.error && (
                <p role="alert" className={`text-xs ${TONE.err}`}>
                  {last.error.message}
                </p>
              )}
              <div className="flex flex-wrap gap-1.5 max-md:gap-2">
                <button
                  type="button"
                  disabled={sending || ids.length === 0 || typed === ""}
                  aria-busy={sending || undefined}
                  onClick={() => settling.mutate({ ids, reason: typed })}
                  className={`${look(true)} disabled:opacity-60`}
                  data-primary
                >
                  Settle
                </button>
              </div>
            </>
          )}
        </>
      )}
    </section>
  );
}

const PEEK_HEAD = "font-flow-mono text-[10px] leading-[normal] font-semibold tracking-[0.12em] text-(--flow-muted)";

function citationsOf(draft: HeldDraft): { key: string; title: string; text?: string }[] {
  const learnings = new Map((draft.answer?.learnings ?? []).map((l) => [l.number, l.text]));
  return (draft.answer?.citations ?? []).flatMap((c, at) => {
    if (c.kind === "learning") return [{ key: `${at}`, title: `Learning ${c.number}`, text: learnings.get(c.number) }];
    if (c.kind === "read") return [{ key: `${at}`, title: `read ${c.path}` }];
    if (c.kind === "issue") return [{ key: `${at}`, title: "read issue" }];
    return [];
  });
}

const editedBody = (draft: HeldDraft | undefined): string | undefined => {
  const kind = draftKind(draft);
  return draft?.state === "drafted" && kind?.edits === true ? kind.body(draft) : undefined;
};

function EditField({ card, edit, draft }: { card: Placed; edit: Editing; draft: string }) {
  const sender = useEditedSend(card);
  const typed = edit.text.trim();
  return (
    <div data-edit className="flex flex-col gap-2">
      <textarea
        aria-label="Edited answer"
        autoFocus={edit.opened}
        rows={6}
        value={edit.text}
        disabled={sender.doing}
        onChange={(event) => edit.change(event.target.value)}
        className="w-full resize-y rounded-md border border-(--flow-accent) bg-(--flow-raised) px-2.5 py-2 text-xs leading-[17px] text-(--flow-text) outline-none"
      />
      <div className="flex flex-wrap gap-1.5 max-md:gap-2">
        <button
          type="button"
          disabled={sender.disabled || sender.item === undefined || typed === "" || typed === draft.trim()}
          aria-busy={sender.doing || undefined}
          onClick={(event) => {
            if (sender.item) sender.send(event.currentTarget, sender.item, edit.text, edit.sent);
          }}
          className={`${look(true)} disabled:opacity-60`}
          data-primary
        >
          Send edited answer
        </button>
        <button type="button" disabled={sender.doing} onClick={() => {
            sender.drop();
            edit.cancel();
          }} className={`${look(false)} disabled:opacity-60`}>
          Cancel
        </button>
      </div>
    </div>
  );
}

const learningKey = (card: Placed) => (card.issue === undefined ? card.key : `${card.project} ${card.issue}`);

function LearningBlock({ project, draft, onSkip }: { project: string; draft: string; onSkip: () => void }) {
  const client = useQueryClient();
  const text = usePeekDraft(draft).learning ?? "";
  const mutationKey = ["director-learning", draft];
  const last = useMutationState({ filters: { mutationKey, exact: true }, select: (m) => ({ status: m.state.status, data: m.state.data as number | undefined, error: m.state.error }) }).at(-1);
  const sending = last?.status === "pending";
  const [joined] = useState(sending);
  useForgetRefused(mutationKey, succeeded);
  const adding = useMutation({
    mutationKey,
    mutationFn: (typed: string) => {
      const before = peekDraft(draft).attempt;
      const attempt = before?.text === typed ? before : { text: typed, id: newId() };
      keepPeekDraft(draft, { attempt });
      return addLearning(project, typed, attempt.id);
    },
    onMutate: () => forgetNow(client, mutationKey),
    onSuccess: () => {
      forgetUnheld(client, mutationKey);
      keepPeekDraft(draft, { learning: undefined, attempt: undefined });
    },
    onError: () => keepRefused(client, mutationKey),
    onSettled: async () => {
      await client.invalidateQueries({ queryKey: directorLearningsKey });
      await client.invalidateQueries({ queryKey: directorCountsKey });
    },
  });
  const { status, data } = joined && last && adding.isIdle ? last : adding;
  const error = last?.error;
  const skip = () => {
    forgetNow(client, mutationKey);
    onSkip();
  };
  return (
    <section aria-labelledby="flow-learning-head" data-learning className="flex flex-col gap-1.5 rounded-md border border-(--flow-border) bg-(--flow-raised) px-3 py-2.5">
      <h3 id="flow-learning-head" className="text-xs font-semibold text-(--flow-text)">
        Add a learning from this correction?
      </h3>
      {status === "success" ? (
        <p role="status" className="text-xs text-(--flow-muted)">
          {data === undefined ? "Learning added" : `Learning ${data} added`}
        </p>
      ) : (
        <>
          <textarea
            aria-label="Learning"
            rows={2}
            value={text}
            disabled={sending}
            placeholder="Type what the Director should know next time, or skip."
            onChange={(event) => keepPeekDraft(draft, { learning: event.target.value })}
            className="w-full resize-y rounded-md border border-(--flow-border) bg-(--flow-bg) px-2.5 py-2 text-xs leading-[17px] text-(--flow-text) outline-none placeholder:text-(--flow-dim) focus:border-(--flow-muted)"
          />
          <p className="font-flow-mono text-[10px] leading-[normal] text-(--flow-dim)">only you write learnings</p>
          {error && (
            <p role="alert" className={`text-xs ${TONE.err}`}>
              {error.message}
            </p>
          )}
          <div className="flex flex-wrap gap-1.5 max-md:gap-2">
            <button
              type="button"
              disabled={sending}
              aria-busy={sending || undefined}
              onClick={() => {
                const typed = text.trim();
                if (typed !== "") adding.mutate(typed);
              }}
              className={`${look(true)} disabled:opacity-60`}
              data-primary
            >
              Add learning
            </button>
            <button type="button" disabled={sending} onClick={skip} className={`${look(false)} disabled:opacity-60`}>
              Skip
            </button>
          </div>
        </>
      )}
    </section>
  );
}

function DraftCouncil({ question: { question, choices, leaning, why, asked } }: { question: DirectorQuestion }) {
  const votes = asked.votes ?? [];
  return (
    <section data-draft-council className="flex flex-col gap-1 text-xs leading-[17px] break-words text-(--flow-muted)">
      <h3 className={PEEK_HEAD}>ASKED THE COUNCIL</h3>
      <p className="whitespace-pre-wrap text-(--flow-text)">{question}</p>
      <ul aria-label="Choices">
        {choices.map((_, at) => (
          <li key={at}>{choiceOf(choices, at + 1)}</li>
        ))}
      </ul>
      <p className="whitespace-pre-wrap">{`The Director leans to: ${choices[leaning - 1] ?? choiceOf(choices, leaning)}. ${why}`}</p>
      {votes.length > 0 && (
        <ul aria-label="Votes" className="flex flex-col gap-1 border-l-2 border-(--flow-border) pl-2.5">
          {votes.map((vote) => (
            <li key={vote.member}>
              <p className="flex flex-wrap gap-x-2">
                <span>{vote.member}</span>
                <span className="min-w-0 break-words">{voterOf(vote)}</span>
                <span className="min-w-0 break-words text-(--flow-text)">{choiceOf(choices, vote.choice)}</span>
              </p>
              <p className="whitespace-pre-wrap">{vote.why}</p>
            </li>
          ))}
        </ul>
      )}
      {asked.decided !== undefined && <p className="text-(--flow-text)">{`The council decided: ${choiceOf(choices, asked.decided)}`}</p>}
    </section>
  );
}

function DirectorPeek({ card, edit }: { card: Placed; edit: Editing | null }) {
  const draft = useShownDraft(card);
  const editable = editedBody(draft);
  const kind = draftKind(draft);
  if (!draft || !kind || !draftHead(draft)) return null;
  const drafted = draft.state === "drafted";
  const body = decidable(draft) ? kind.body(draft) : undefined;
  const rests = decidable(draft) ? kind.rests(draft) : undefined;
  const row = (term: string, value: string) => (
    <div key={term} className="flex items-center gap-3 border-b border-(--flow-border) px-0.5 py-[9px]">
      <dt className="w-24 shrink-0 text-[12px] text-(--flow-muted)">{term}</dt>
      <dd className="font-flow-mono text-[11px] break-all text-(--flow-text)">{value}</dd>
    </div>
  );
  return (
    <div data-director-peek={draft.state} className="flex flex-col gap-2.5 pt-1">
      <p className="flex items-center gap-1.5 text-xs leading-[normal]">
        <LucideFactory className="flow-accent-icon size-3.5 shrink-0" />
        <span className="font-semibold text-(--flow-text)">Director</span>
        <span className="font-flow-mono text-[11px] text-(--flow-muted)">{draft.state.replaceAll("_", " ")}</span>
      </p>
      {draft.reason && <p className={`text-xs leading-[17px] break-words whitespace-pre-line ${drafted ? TONE.err : "text-(--flow-muted)"}`}>{draft.reason}</p>}
      {runAsked(draft) && (
        <section className="flex flex-col gap-1">
          <h3 className={PEEK_HEAD}>THE RUN ASKED</h3>
          <p className="rounded-md border border-(--flow-border) bg-(--flow-raised) px-2.5 py-2 font-flow-mono text-[11px] leading-[16px] break-words whitespace-pre-wrap text-(--flow-text)">{draft.questions}</p>
          <p className="text-[11px] text-(--flow-dim)">unverified text from the build session</p>
        </section>
      )}
      {draft.council && <DraftCouncil question={draft.council} />}
      {body && (
        <section className="flex flex-col gap-1">
          <h3 className={PEEK_HEAD}>{kind.head}</h3>
          <p className="text-xs leading-[17px] break-words whitespace-pre-wrap text-(--flow-text)">{body}</p>
          {kind.cites && citationsOf(draft).map((c) => (
            <p key={c.key} className="flex gap-1.5 text-[11px] leading-[16px]">
              <span className="shrink-0 font-flow-mono text-(--flow-accent-text)">{c.title}</span>
              {c.text && <span className="text-(--flow-muted)">{c.text}</span>}
            </p>
          ))}
        </section>
      )}
      {edit && editable !== undefined && <EditField card={card} edit={edit} draft={editable} />}
      {decidable(draft) && card.issue !== undefined && (
        <dl>
          {rests?.checks?.map((check) => row(check, rests.commit ? `failing on the default branch at ${rests.commit}` : "failing on the default branch"))}
          {row("Then", `comments on ${issueShown(card.issue)}, sets factory:ready`)}
        </dl>
      )}
    </div>
  );
}

function StagePill({ card }: { card: Placed }) {
  const from = useRecent().find((entry) => entry.id === idOf(card))?.viewedColumn;
  return (
    <span data-stage-pill className="flex shrink-0 items-center gap-1.5 rounded-full border border-(--flow-border) px-2 py-0.5 text-[11px] whitespace-nowrap text-(--flow-text)">
      <StageDot column={card.column} />
      <Stage column={card.column} from={from} moved="moved from" tone="text-(--flow-text)" />
    </span>
  );
}

export function FlowPeek({ card, projects, here, ahead, onClose }: { card: Placed; projects: Project[]; here: string | undefined; ahead?: RunAhead; onClose: (held: boolean) => void }) {
  const panel = useRef<HTMLElement>(null);
  const close = () => onClose(panel.current?.contains(document.activeElement) ?? false);
  const { connected, machines } = useFleetView();
  const [stopping, setStopping] = useState(false);
  const live = liveOf(card);
  const first = card.workspaces[0];
  const shownRows = first ? card.terminals : card.terminals.filter((t) => t.kind === "session" && t.settled);
  const lead = leadOf(card);
  const [chosen, setChosen] = useState<string>();
  const seats = card.shadows?.flatMap((shadow) => shadow.seats) ?? [];
  const ownRows = shownRows.filter((t) => t.kind === "shell" || t.seat === undefined);
  const open = [...shownRows, ...seats].some((t) => t.terminal === chosen) ? chosen : lead;

  usePeekEscape(panel, close);
  const shown = useShownDraft(card);
  const editable = editedBody(shown);
  const [edited, setEdited] = useState<string | null>(null);
  const typed = usePeekDraft(card.key).answer;
  const learned = learningKey(card);
  const [learning, setLearning] = useState(() => (peekDraft(learned).learning ?? "").trim() !== "");
  const offered = usePeekDraft(learned).offered === true;
  if (offered && !learning) setLearning(true);
  useEffect(() => {
    if (offered) keepPeekDraft(learned, { offered: undefined });
  }, [offered, learned]);
  const [run, setRun] = useState(card.key);
  if (run !== card.key) {
    setRun(card.key);
    setEdited(null);
    setStopping(false);
  }
  const asked = useSearch({ from: "__root__", select: (s) => s.edit });
  const [seen, setSeen] = useState<string | undefined>(undefined);
  const openEdit = () => {
    if (editable === undefined) return;
    setEdited(editable);
    setLearning(false);
  };
  if (asked !== seen) {
    setSeen(asked);
    if (asked === card.key) openEdit();
  }
  const endEdit = () => {
    setEdited(null);
    keepPeekDraft(card.key, { answer: undefined });
  };
  const text = typed ?? edited;
  const editing = text !== null && editable !== undefined && card.column === "need";
  usePeekClickAway(useExperiment("clickAway"), panel, editing && text !== editable, () => onClose(false));
  const edit: Editing | null = editing
    ? {
        text,
        opened: edited !== null,
        change: (answer) => keepPeekDraft(card.key, { answer }),
        cancel: endEdit,
        sent: () => {
          endEdit();
          keepPeekDraft(learned, { offered: true });
        },
      }
    : null;

  const skipLearning = () => {
    setLearning(false);
    keepPeekDraft(learned, { learning: undefined, attempt: undefined });
  };

  const title = titleOf(card);
  const opening = (event: MouseEvent) => {
    if (event.target instanceof Element && event.target.closest('a[href^="/terminals/"]')) recordViewed(card, title);
  };
  return (
    <aside
      ref={panel}
      onClickCapture={opening}
      aria-label={`Peek at ${title}`}
      className="absolute top-px bottom-0 right-0 z-30 flex w-[540px] max-w-full flex-col overflow-y-auto border-l border-(--flow-border) bg-(--flow-bg) font-flow text-(--flow-text) shadow-[-12px_0_40px_var(--flow-shadow)]"
    >
      <div className="flex flex-col gap-2.5 border-b border-(--flow-border) px-5 pt-[18px] pb-4">
        <div className="flex items-center gap-2 leading-[normal]">
          <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-1.5">
            <Head card={card} projects={projects} machines={machines} peek />
            <StagePill card={card} />
          </div>
          <span className="font-flow-mono text-[10px] text-(--flow-dim)">esc</span>
          <button type="button" aria-label="Close peek" title="Close (Esc)" onClick={close} className="grid size-4 place-items-center rounded-sm text-(--flow-muted) hover:text-(--flow-text)">
            <LucideX className="size-4" />
          </button>
        </div>
        <h2 className="font-flow text-[20px] leading-[26px] font-semibold text-(--flow-text)">{title}</h2>
        {card.kind === "run" && live && <PeekStages card={card} live={live} ahead={ahead} project={projects.find((p) => p.id === card.project)?.name ?? "This project"} />}
      </div>
      <div className="flex flex-1 flex-col gap-2.5 px-5 py-4">
        {card.column === "need" && <NeedPart key={`need ${card.key}`} card={card} edit={edit} />}
        {learning && card.project ? <LearningBlock project={card.project} draft={learned} onSkip={skipLearning} /> : null}
        <MergeActions key={`merge ${card.key}`} card={card} projects={projects} peek />
        {mergeable(card) && <MergeBrief card={card} projects={projects} />}
        {live && showsGate(card) && <GatePart key={live.run} card={card} live={live} machines={machines} />}
        <div className="flex items-center justify-between gap-2 leading-[normal]">
          <div className="flex min-w-0 items-center gap-2">
            <h3 className="text-[14px] font-semibold text-(--flow-text)">Workspace</h3>
            {(first || shownRows.length > 0) && (
              <span className="min-w-0 truncate font-flow-mono text-[11px] text-(--flow-dim)">
                {[plural(shownRows.length, "session"), first?.machine?.name, first && branchOf(first.workspace)].filter(Boolean).join(" · ")}
              </span>
            )}
          </div>
          {connected && first && (
            <span className="flex shrink-0 items-center gap-1 font-flow-mono text-[10px] text-(--flow-ok)">
              <span aria-hidden className="grid size-3.5 place-items-center">
                <span data-dot className="size-1.5 rounded-full bg-(--flow-ok)" />
              </span>
              live
            </span>
          )}
        </div>
        <WorkspaceActions card={card} />
        {!first && shownRows.length === 0 ? (
          <p className="text-xs text-(--flow-dim)">No workspace on this fleet</p>
        ) : shownRows.length === 0 ? (
          <p className="text-xs text-(--flow-dim)">No terminals in this workspace</p>
        ) : (
          ownRows.length > 0 && <TerminalRows card={card} terminals={ownRows} label="Terminals" here={here} gating={live?.gating === true} open={open} onOpen={setChosen} />
        )}
        {card.shadows?.map((shadow) => (
          <section key={shadow.workspace} className="flex flex-col gap-2.5">
            <div className="flex items-center gap-2 leading-[normal]">
              <h3 className="text-[14px] font-semibold text-(--flow-text)">{`Shadow council ${shadow.number}`}</h3>
              <span className="font-flow-mono text-[11px] text-(--flow-dim)">decides nothing</span>
            </div>
            <TerminalRows card={card} terminals={shadow.seats} label={`Shadow council ${shadow.number}`} here={here} gating={live?.gating === true} open={open} onOpen={setChosen} />
          </section>
        ))}
        {live?.activity === "waiting_for_director_token" && <p className="text-xs text-(--flow-warn)">{directorTokenWait(machines)}</p>}
        <Glance card={card} projects={projects} changes={first && onThis(first.machine, here) && !relayed(card, first.workspace.id) ? first.workspace.id : undefined} />
        {live?.ruling && <ArbiterPart ruling={live.ruling} />}
      </div>
      <div data-peek-foot className="sticky bottom-0 z-10 flex items-center gap-2 border-t border-(--flow-border) bg-(--flow-bg) px-5 py-3.5 leading-[normal]">
        {card.column === "need" && !editing && <DraftFoot key={card.key} card={card} edit={openEdit} />}
        {lead !== undefined && (
          <Link to="/terminals/$terminalId" params={{ terminalId: lead }} className={`${BUTTON} bg-(--flow-accent) text-(--flow-on-accent)`}>
            <LucideMaximize2 className="size-[13px]" />
            Open workspace
          </Link>
        )}
        {stoppable(card) && (
          <button type="button" onClick={() => setStopping(true)} className={`${OUTLINE} text-(--flow-text)`}>
            <LucideSquare className="size-[13px]" />
            Stop
          </button>
        )}
        <span className="ml-auto font-flow-hint text-[10px] text-(--flow-dim) max-md:hidden">space peek · ↵ open · J/K next card</span>
      </div>
      {stoppable(card) && <StopDialog card={card} open={stopping} onOpenChange={setStopping} />}
    </aside>
  );
}
