import { type MutationFilters, useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useSearch } from "@tanstack/react-router";
import { type ComponentType, useRef, useState } from "react";
import { ApiError, type LiveRun, type Project, runFindings, settleFindings } from "../api";
import { retryable } from "../attention/attention";
import type { HeldDraft } from "../generated/wire";
import { totals } from "../changes";
import { changesQuery, GLANCE_EVERY } from "../changesRead";
import { ended } from "../ends";
import { stepStage, useProjectFactory } from "../factory";
import { branchOf, locate } from "../fleet";
import { plural } from "../labels";
import { addLearning, directorCountsKey, directorLearningsKey } from "../directorApi";
import { useFleetView } from "../FleetView";
import { pollEvery } from "../poll";
import { newId } from "../projectApi";
import { actingCoordinator } from "../settingAccess";
import { useNow } from "../StepsPanel";
import { type Act, actsFor, shellKey, useTerminalActions } from "../TerminalMenu";
import { TerminalPane } from "../TerminalPane";
import { usePeekEscape } from "../usePeekEscape";
import { ArbiterPart } from "./ArbiterPart";
import { cardLinkTargets, StopDialog, useFleetActs } from "./CardMenu";
import { useCopied } from "./CopyLink";
import { directorTokenWait, Head, leadOf, liveOf, MergeActions, rowLook, titleOf } from "./FlowCard";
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
import { decidable, DraftFoot, draftHead, draftKind, NeedActions, needOf, TONE, useEditedSend, useShownDraft } from "./NeedYou";
import { type FlowCard as Placed, type FlowTerminal, stoppable } from "./place";
import { Linked, RunMessage } from "./RunMessage";
import type { MachineView } from "../fleet";

const onThis = (machine: MachineView | undefined, here: string | undefined) => machine !== undefined && machine.id === here;

const relayed = (card: Placed, workspace: string) => card.terminals.some((t) => t.kind === "session" && t.relay === true && t.workspace === workspace);

const BUTTON = "flex h-[30px] shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 text-[12px] font-semibold";

const OUTLINE = `${BUTTON} outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-solid hover:outline-(--flow-muted)`;

const OUTLINED = `${OUTLINE} disabled:opacity-60 disabled:hover:outline-(--flow-border) max-md:h-10`;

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

const STAGES = ["Claimed", "Built", "Gate", "Merge"] as const;

type Stage = { name: (typeof STAGES)[number]; state: "done" | "current" | "todo"; time?: string };

const clock = (ms: number) => {
  const at = new Date(ms);
  return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
};

function currentStage(card: Placed, live: LiveRun): number {
  if (live.gating === true || card.column === "gate") return 2;
  const stage = stepStage(live);
  if (stage === "review" || card.column === "merge") return 3;
  return stage === "triage" ? 0 : 1;
}

function stagesOf(card: Placed, live: LiveRun): Stage[] {
  const at = currentStage(card, live);
  const times = [live.claimed_at, live.built_at, live.gate_at, undefined];
  return STAGES.map((name, i) => {
    const state = i < at ? "done" : i === at ? "current" : "todo";
    if (state === "todo") return { name, state };
    if (name === "Gate" && state === "current") return { name, state, time: "now" };
    const ms = times[i];
    return { name, state, time: ms === undefined ? undefined : clock(ms) };
  });
}

function StageTrack({ stages }: { stages: Stage[] }) {
  return (
    <ol aria-label="Stages" className="flex items-center gap-1.5 text-[12px] leading-[normal]">
      {stages.map((stage, i) => (
        <li key={stage.name} data-stage={stage.name} data-state={stage.state} className="contents">
          {i > 0 && <span data-line aria-hidden className={`min-w-3 flex-1 ${stages[i - 1].state === "current" ? "h-0.5 border-t-2 border-dashed border-(--flow-warn)" : "h-px bg-(--flow-border)"}`} />}
          <span data-dot aria-hidden className={`size-2 shrink-0 rounded-full ${stage.state === "done" ? "bg-(--flow-ok)" : stage.state === "current" ? "bg-(--flow-warn)" : "outline-1 outline-offset-[-0.5px] outline-(--flow-dim) outline-solid"}`} />
          <span className={stage.state === "todo" ? "text-(--flow-dim)" : stage.state === "current" ? "font-semibold text-(--flow-text)" : "text-(--flow-text)"}>{stage.name}</span>
          {stage.time !== undefined && (
            <span data-time className="font-flow-mono text-[10px] text-(--flow-dim)">
              {stage.time}
            </span>
          )}
        </li>
      ))}
    </ol>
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

function TerminalRows({ card, here, gating }: { card: Placed; here: string | undefined; gating: boolean }) {
  const now = useNow(30_000);
  const [chosen, setOpen] = useState<string>();
  const open = card.terminals.some((t) => t.terminal === chosen) ? chosen : leadOf(card);
  return (
    <ul aria-label="Terminals" className="flex w-full flex-col gap-2.5">
      {card.terminals.map((terminal) => {
        const look = rowLook(terminal, card, now);
        const expanded = terminal.terminal === open;
        const local = terminal.kind !== "session" || terminal.relay !== true;
        return (
          <li key={terminal.terminal} className="flex flex-col overflow-hidden rounded-lg bg-(--flow-card) outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid">
            <button type="button" aria-expanded={expanded} onClick={() => setOpen(terminal.terminal)} className="flex w-full min-w-0 items-center gap-2.5 px-3 py-2.5 text-left leading-[normal]">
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
            {expanded && (
              <>
                <TerminalPane
                  id={terminal.terminal}
                  running={terminal.kind === "shell" ? terminal.state === "running" : undefined}
                  name={look.name}
                  command={terminal.kind === "shell"}
                  here={local && onThis(terminal.machine, here)}
                  workspace={local && terminal.kind === "session" ? terminal.workspace : undefined}
                  changesOf={local ? terminal.workspace : undefined}
                  look="flow"
                  readOnly={gating}
                />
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
  change: (text: string) => void;
  cancel: () => void;
  sent: () => void;
}

function runAsked(draft: HeldDraft | undefined): boolean {
  const kind = draftKind(draft);
  return Boolean(draft && kind && draftHead(draft) && kind.asks && draft.questions);
}

function NeedPart({ card, edit }: { card: Placed; edit: Editing | null }) {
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
      {card.run?.held === "stuck" && <CouncilFindings run={card.run.item.run} retry={card.items.some(retryable)} />}
      <NeedActions card={card} drafts={false} />
    </div>
  );
}

function CouncilFindings({ run, retry }: { run: string; retry: boolean }) {
  const client = useQueryClient();
  const { state, machines, here } = useFleetView();
  const [picked, setPicked] = useState<string[]>([]);
  const [reason, setReason] = useState("");
  const [listed, setListed] = useState(false);
  const queryKey = ["run-findings", run];
  const read = useQuery({ queryKey, queryFn: () => runFindings(run), retry: false });
  const settling = useMutation({
    mutationFn: (asked: { ids: string[]; reason: string }) => settleFindings(run, asked.ids, asked.reason),
    onSuccess: (answer) => {
      client.setQueryData(queryKey, answer);
      setPicked([]);
      setReason("");
    },
    onError: () => client.invalidateQueries({ queryKey }),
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
                      disabled={settling.isPending}
                      onChange={(event) => setPicked(event.target.checked ? [...picked, f.id] : picked.filter((id) => id !== f.id))}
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
                disabled={settling.isPending}
                placeholder="Why these findings need no fix."
                onChange={(event) => setReason(event.target.value)}
                className="w-full resize-y rounded-md border border-(--flow-border) bg-(--flow-bg) px-2.5 py-2 text-xs leading-[17px] text-(--flow-text) outline-none placeholder:text-(--flow-dim) focus:border-(--flow-muted)"
              />
              {settling.error && (
                <p role="alert" className={`text-xs ${TONE.err}`}>
                  {settling.error.message}
                </p>
              )}
              <div className="flex flex-wrap gap-1.5 max-md:gap-2">
                <button
                  type="button"
                  disabled={settling.isPending || ids.length === 0 || typed === ""}
                  aria-busy={settling.isPending || undefined}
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
        autoFocus
        rows={6}
        value={edit.text}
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
        <button type="button" onClick={edit.cancel} className={look(false)}>
          Cancel
        </button>
      </div>
    </div>
  );
}

function LearningBlock({ project, onSkip }: { project: string; onSkip: () => void }) {
  const client = useQueryClient();
  const [text, setText] = useState("");
  const attempt = useRef<{ text: string; id: string } | undefined>(undefined);
  const adding = useMutation({
    mutationFn: (typed: string) => {
      if (attempt.current?.text !== typed) attempt.current = { text: typed, id: newId() };
      return addLearning(project, typed, attempt.current.id);
    },
    onSettled: async () => {
      await client.invalidateQueries({ queryKey: directorLearningsKey });
      await client.invalidateQueries({ queryKey: directorCountsKey });
    },
  });
  const added = adding.isSuccess;
  return (
    <section aria-labelledby="flow-learning-head" data-learning className="flex flex-col gap-1.5 rounded-md border border-(--flow-border) bg-(--flow-raised) px-3 py-2.5">
      <h3 id="flow-learning-head" className="text-xs font-semibold text-(--flow-text)">
        Add a learning from this correction?
      </h3>
      {added ? (
        <p role="status" className="text-xs text-(--flow-muted)">
          {adding.data === undefined ? "Learning added" : `Learning ${adding.data} added`}
        </p>
      ) : (
        <>
          <textarea
            aria-label="Learning"
            rows={2}
            value={text}
            disabled={adding.isPending}
            placeholder="Type what the Director should know next time, or skip."
            onChange={(event) => setText(event.target.value)}
            className="w-full resize-y rounded-md border border-(--flow-border) bg-(--flow-bg) px-2.5 py-2 text-xs leading-[17px] text-(--flow-text) outline-none placeholder:text-(--flow-dim) focus:border-(--flow-muted)"
          />
          <p className="font-flow-mono text-[10px] leading-[normal] text-(--flow-dim)">only you write learnings</p>
          {adding.error && (
            <p role="alert" className={`text-xs ${TONE.err}`}>
              {adding.error.message}
            </p>
          )}
          <div className="flex flex-wrap gap-1.5 max-md:gap-2">
            <button
              type="button"
              disabled={adding.isPending}
              aria-busy={adding.isPending || undefined}
              onClick={() => {
                const typed = text.trim();
                if (typed !== "") adding.mutate(typed);
              }}
              className={`${look(true)} disabled:opacity-60`}
              data-primary
            >
              Add learning
            </button>
            <button type="button" disabled={adding.isPending} onClick={onSkip} className={`${look(false)} disabled:opacity-60`}>
              Skip
            </button>
          </div>
        </>
      )}
    </section>
  );
}

function DirectorPeek({ card, edit }: { card: Placed; edit: Editing | null }) {
  const login = useProjectFactory()?.[card.project ?? ""]?.director;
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
      {decidable(draft) && (
        <dl>
          {rests?.checks?.map((check) => row(check, rests.commit ? `failing on the default branch at ${rests.commit}` : "failing on the default branch"))}
          {login && row("Sends as", login)}
          {row("Then", `comments on #${card.issue}, sets factory:ready`)}
        </dl>
      )}
    </div>
  );
}

export function FlowPeek({ card, projects, here, onClose }: { card: Placed; projects: Project[]; here: string | undefined; onClose: (held: boolean) => void }) {
  const panel = useRef<HTMLElement>(null);
  const close = () => onClose(panel.current?.contains(document.activeElement) ?? false);
  const { connected, machines } = useFleetView();
  const [stopping, setStopping] = useState(false);
  const live = liveOf(card);
  const first = card.workspaces[0];
  const shownRows = first ? card.terminals : card.terminals.filter((t) => t.kind === "session" && t.settled);
  const lead = leadOf(card);

  usePeekEscape(panel, close);
  const shown = useShownDraft(card);
  const editable = editedBody(shown);
  const [edited, setEdited] = useState<string | null>(null);
  const [learning, setLearning] = useState(false);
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
  const editing = edited !== null && editable !== undefined && card.column === "need";
  const edit: Editing | null = editing
    ? {
        text: edited,
        change: setEdited,
        cancel: () => setEdited(null),
        sent: () => {
          setEdited(null);
          setLearning(true);
        },
      }
    : null;

  const title = titleOf(card);
  return (
    <aside
      ref={panel}
      aria-label={`Peek at ${title}`}
      className="absolute top-px bottom-0 right-0 z-30 flex w-[540px] max-w-full flex-col overflow-y-auto border-l border-(--flow-border) bg-(--flow-bg) font-flow text-(--flow-text) shadow-[-12px_0_40px_var(--flow-shadow)]"
    >
      <div className="flex flex-col gap-2.5 border-b border-(--flow-border) px-5 pt-[18px] pb-4">
        <div className="flex items-center gap-2 leading-[normal]">
          <Head card={card} projects={projects} machines={machines} peek />
          <span className="ml-auto font-flow-mono text-[10px] text-(--flow-dim)">esc</span>
          <button type="button" aria-label="Close peek" title="Close (Esc)" onClick={close} className="grid size-4 place-items-center rounded-sm text-(--flow-muted) hover:text-(--flow-text)">
            <LucideX className="size-4" />
          </button>
        </div>
        <h2 className="font-flow text-[20px] leading-[26px] font-semibold text-(--flow-text)">{title}</h2>
        {card.kind === "run" && live && <StageTrack stages={stagesOf(card, live)} />}
      </div>
      <div className="flex flex-1 flex-col gap-2.5 px-5 py-4">
        {card.column === "need" && <NeedPart card={card} edit={edit} />}
        {learning && card.project ? <LearningBlock project={card.project} onSkip={() => setLearning(false)} /> : null}
        <MergeActions card={card} />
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
          <TerminalRows card={first ? card : { ...card, terminals: shownRows }} here={here} gating={live?.gating === true} />
        )}
        {live?.activity === "waiting_for_director_token" && <p className="text-xs text-(--flow-warn)">{directorTokenWait(machines)}</p>}
        <Glance card={card} projects={projects} changes={first && onThis(first.machine, here) && !relayed(card, first.workspace.id) ? first.workspace.id : undefined} />
        {live?.ruling && <ArbiterPart ruling={live.ruling} />}
      </div>
      <div data-peek-foot className="flex items-center gap-2 border-t border-(--flow-border) px-5 py-3.5 leading-[normal]">
        {card.column === "need" && !editing && <DraftFoot card={card} edit={openEdit} />}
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
