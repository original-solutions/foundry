import { skipToken, useMutation, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { type ReactNode, type RefObject, useEffect, useRef } from "react";
import type { SessionState } from "../api";
import { closable, dismissable, leaveItem, RETRY_SENT, retryable, retryItem, sendItem, settle, type AttentionItem, type AttentionKind } from "../attention/attention";
import { issueNumber } from "../factory";
import { type MachineView, numbered, resumesHere, type SettledSession, settledUntil } from "../fleet";
import type { HeldDraft, HeldRetry } from "../generated/wire";
import { plural } from "../labels";
import { projectSpot } from "../landing";
import { lostFocus } from "../Modal";
import { useShell } from "../pages";
import { ResumeButton, ResumePanel, useRunResume } from "../ResumeRun";
import { type Context, useTerminalActions } from "../TerminalMenu";
import { agoText } from "../trail";
import { flowAttentionKey } from "./attention";
import { type Forget, refused, RETRIED, useForgetRefused } from "./forgetRefused";
import { LucideFactory } from "./icons";
import { look } from "./look";
import { type FlowCard as Placed, type FlowWorkspace, overLimitSession } from "./place";
import { stripLabel } from "./SlotsStrip";

type Tone = "warn" | "err";

interface Need {
  reason: string;
  tone: Tone;
}

type Goes = "factory" | "machine" | "storage" | "fleet" | "machines" | "settings_machines";

interface Row {
  tone: Tone;
  word?: "project" | "machine" | "fleet";
  opens?: "lead" | "never";
  changes?: "primary" | "secondary";
  goes?: Goes;
}

const NEED: Record<AttentionKind, Row> = {
  session_waiting: { tone: "warn", opens: "lead" },
  session_stuck: { tone: "err", opens: "lead" },
  session_failed: { tone: "err", opens: "lead" },
  scheduled_over_limit: { tone: "warn", opens: "lead" },
  run_stuck: { tone: "err", opens: "never", changes: "secondary" },
  run_needs_info: { tone: "warn", opens: "never", changes: "primary" },
  setup_failed: { tone: "err", opens: "lead" },
  keyboard_held: { tone: "warn", opens: "lead" },
  factory_idle: { tone: "err", word: "project", goes: "factory" },
  gate_infra: { tone: "err", word: "project", opens: "lead" },
  foreign_claim: { tone: "err", word: "project", goes: "factory" },
  director_token_missing: { tone: "warn", word: "project", goes: "settings_machines" },
  machine_offline: { tone: "err", word: "machine", goes: "machine" },
  disk_low: { tone: "warn", word: "machine", goes: "machine" },
  cleanup_failed: { tone: "warn", word: "machine", goes: "storage" },
  update_refused: { tone: "warn", word: "machine", goes: "machine" },
  claude_logged_out: { tone: "err", word: "machine", goes: "machine" },
  gateway_unhealthy: { tone: "err", word: "machine", goes: "machine" },
  gateway_refuses_keys: { tone: "err", word: "machine", goes: "machine" },
  static_key_in_use: { tone: "err", word: "machine", goes: "machine" },
  placement_waiting: { tone: "warn", word: "fleet", goes: "machines" },
  setting_overwritten: { tone: "warn", word: "fleet", goes: "fleet" },
  removed_machine_not_revoked: { tone: "err", word: "machine", goes: "machine" },
  webhook_failing: { tone: "warn", word: "machine", goes: "machine" },
};

const rowOf = (kind: string): Row => (NEED as Partial<Record<string, Row>>)[kind] ?? { tone: "err" };

const NEEDING: Partial<Record<SessionState, { label: string; tone: Tone }>> = {
  waiting_for_you: { label: "Waiting for you", tone: "warn" },
  stuck: { label: "Stuck", tone: "err" },
  failed: { label: "Failed", tone: "err" },
};

export const TONE: Record<Tone, string> = { warn: "text-(--flow-warn)", err: "text-(--flow-err)" };

function splitWhat(what: string): { title: string; detail: string } {
  const at = what.indexOf(": ");
  return at < 0 ? { title: what, detail: what } : { title: what.slice(0, at), detail: what.slice(at + 2) };
}

const kindWord = (item: AttentionItem) => rowOf(item.kind).word ?? (item.project ? "project" : "machine");

const firstParagraph = (text: string) => text.split(/\n\s*\n/)[0].trim();

const sessionsOf = (card: Placed) => card.workspaces.flatMap((w) => w.workspace.sessions);

const leadSession = (card: Placed) => {
  const lead = card.lead?.kind === "session" ? card.lead : undefined;
  return lead && { row: lead, view: sessionsOf(card).find((s) => s.id === lead.session) };
};

function itemReason(card: Placed, item: AttentionItem): string | undefined {
  if (item.kind === "session_waiting") {
    const said = (sessionsOf(card).find((s) => item.terminal !== null && s.terminal === item.terminal) ?? leadSession(card)?.view)?.said;
    return said && firstParagraph(said) ? firstParagraph(said) : item.what;
  }
  if ((item.kind === "run_stuck" || item.kind === "run_needs_info") && card.run?.held !== undefined) return card.run.item.reason;
  if (item.title === undefined) return splitWhat(item.what).detail;
  return item.detail ?? (card.kind === "alert" ? undefined : item.what);
}

export function needOf(card: Placed): Need | undefined {
  const item = card.items[0];
  if (item) {
    const reason = itemReason(card, item);
    return reason === undefined ? undefined : { reason, tone: rowOf(item.kind).tone };
  }
  const lead = leadSession(card);
  const needing = lead && NEEDING[lead.row.state];
  const said = lead?.row.state === "waiting_for_you" && lead.view?.said ? firstParagraph(lead.view.said) : "";
  if (needing && said) return { reason: said, tone: needing.tone };
  if (card.run?.held !== undefined) return { reason: card.run.item.reason, tone: card.run.held === "stuck" ? "err" : "warn" };
  if (needing) return { reason: needing.label, tone: needing.tone };
  return undefined;
}

export function needTitle(card: Placed): string {
  const item = card.items[0];
  return item ? (item.title ?? splitWhat(item.what).title) : card.title;
}

const CHIP = "rounded px-[5px] py-0.5 font-flow-mono text-[10px] leading-[normal] font-semibold";

export function AlertHead({ item, projectChip, machines }: { item: AttentionItem; projectChip: ReactNode; machines: string[] }) {
  const issue = issueNumber(item.issue_url);
  return (
    <div className="flex items-center gap-1.5 leading-[normal]">
      {item.project ? projectChip : <span className={`${CHIP} bg-(--flow-raised) text-(--flow-muted)`}>{stripLabel(item.machine_name, machines)}</span>}
      <span className="font-flow-mono text-[11px] text-(--flow-muted)">{kindWord(item)}</span>
      {issue !== undefined && item.issue_url && (
        <a href={item.issue_url} target="_blank" rel="noreferrer" className="font-flow-mono text-[11px] text-(--flow-muted) hover:underline">
          #{issue}
        </a>
      )}
    </div>
  );
}

const fleetWorkspace = (card: Placed): FlowWorkspace | undefined => card.workspaces.find((w) => w.machine?.workspaces.some((x) => x.id === w.workspace.id) === true);

const RETRY = "retry";

type Does = typeof RETRY | "send" | "leave";

const sentRetry: Forget = (m) => m.options.meta?.does === RETRY && m.state.status === "success";

const refusedOrSent: Forget = (m) => refused(m) || sentRetry(m);

function useSettle<V>(mutationKey: string[], run: (vars: V) => Promise<void>, does?: Does) {
  const client = useQueryClient();
  return useMutation({
    mutationKey,
    mutationFn: run,
    meta: does && { does },
    onSettled: async () => {
      await client.invalidateQueries({ queryKey: flowAttentionKey });
    },
  });
}

type Act =
  | { key: string; does: "open"; terminal: string }
  | { key: string; does: "retry" | "close" | "dismiss" | "send" | "edit" | "leave"; item: AttentionItem }
  | { key: string; does: "changes"; workspace: string }
  | { key: string; does: "resume"; session: SettledSession; run: () => Promise<boolean> }
  | { key: string; does: "goes"; goes: Goes; machine: string; project: string | null };

interface Offered {
  act: Act;
  primary: boolean;
}

const heldDraft = (card: Placed): HeldDraft | undefined => (card.run?.held !== undefined ? card.run.item.draft : undefined);

function directorDraft(card: Placed): HeldDraft | undefined {
  const draft = heldDraft(card);
  const kind = draftKind(draft);
  if (!draft || !kind) return undefined;
  const offered = kind.offered;
  if (decidable(draft) && offered && !card.items.some((one) => one.kind === kind.item && offered(one))) return undefined;
  return draft;
}

const answering = (item: AttentionItem, shown: HeldDraft | undefined): boolean => {
  const kind = draftKind(shown);
  return decidable(shown) && kind !== undefined && item.kind === kind.item && (kind.offered?.(item) ?? true);
};

function changesAct(card: Placed, item: AttentionItem | undefined, primary?: boolean): Offered | undefined {
  const row = item ? rowOf(item.kind) : undefined;
  const workspace = row?.changes ? fleetWorkspace(card) : undefined;
  return workspace && { act: { key: "changes", does: "changes", workspace: workspace.workspace.id }, primary: primary ?? row?.changes === "primary" };
}

function draftActs(card: Placed, item: AttentionItem, kind: DraftKind): Offered[] {
  const send: Offered = { act: { key: `send ${item.id}`, does: "send", item }, primary: true };
  const edit: Offered = { act: { key: `edit ${item.id}`, does: "edit", item }, primary: false };
  const leave: Offered = { act: { key: `leave ${item.id}`, does: "leave", item }, primary: false };
  const changes = kind.changes ? changesAct(card, item, false) : undefined;
  return [send, ...(kind.edits ? [edit] : []), ...(changes ? [changes] : []), leave];
}

function resumeAct(item: AttentionItem, at: Context, now: number): Act | undefined {
  const { machine, session } = overLimitSession(item, at.machines) ?? {};
  if (!machine || !session || (settledUntil(session) ?? now) <= now || !resumesHere(session, machine.status === "offline", at.resuming)) return undefined;
  return { key: `resume ${session.id}`, does: "resume", session, run: () => at.resume(session.id, session.name) };
}

function stoppedNames(card: Placed, machines: MachineView[]): Map<string, string> {
  const stopped = card.items.flatMap((item) => overLimitSession(item, machines)?.session ?? []);
  const names = numbered(stopped.map((s) => s.name));
  return new Map(stopped.map((s, i) => [s.id, names[i]]));
}

function actsOf(card: Placed, item: AttentionItem | undefined, shown: HeldDraft | undefined, resumeOf: (item: AttentionItem) => Act | undefined): Offered[] {
  const kind = draftKind(shown);
  if (item && kind && answering(item, shown)) return draftActs(card, item, kind);
  const row = item ? rowOf(item.kind) : undefined;
  const acts: Offered[] = [];
  const terminal = !item ? card.lead?.terminal : row?.opens === "never" ? undefined : (item.terminal ?? (row?.opens === "lead" ? card.lead?.terminal : undefined));
  const changes = changesAct(card, item);
  const retry = item !== undefined && retryable(item);
  const resume = item && resumeOf(item);
  const otherPrimary = resume !== undefined || retry || row?.goes !== undefined || changes?.primary === true;
  if (resume) acts.push({ act: resume, primary: true });
  if (terminal) acts.push({ act: { key: "open", does: "open", terminal }, primary: !otherPrimary });
  if (item && retry) acts.push({ act: { key: `retry ${item.id}`, does: "retry", item }, primary: true });
  if (changes) acts.push(changes);
  if (item && row?.goes) acts.push({ act: { key: `goes ${row.goes} ${item.machine}`, does: "goes", goes: row.goes, machine: item.machine, project: item.project }, primary: true });
  if (item && closable(item)) acts.push({ act: { key: `close ${item.id}`, does: "close", item }, primary: false });
  if (item && dismissable(item)) acts.push({ act: { key: `dismiss ${item.id}`, does: "dismiss", item }, primary: false });
  return acts;
}

function cardActs(card: Placed, shown: HeldDraft | undefined, resumeOf: (item: AttentionItem) => Act | undefined): Offered[] {
  const [first, ...rest] = card.items.length > 0 ? card.items : [undefined];
  const all = [...actsOf(card, first, shown, resumeOf), ...rest.flatMap((item) => actsOf(card, item, shown, resumeOf).map((one) => ({ ...one, primary: false })))];
  return all.filter((one, at) => all.findIndex((other) => other.act.key === one.act.key) === at);
}

function GoesLink({ goes, machine, project, className, primary, onClick }: { goes: Goes; machine: string; project: string | null; className: string; primary: boolean; onClick: () => void }) {
  const mark = primary || undefined;
  if (goes === "storage")
    return (
      <Link to="/machines/$machine/storage" params={{ machine }} onClick={onClick} className={className} data-primary={mark}>
        Open Storage
      </Link>
    );
  if (goes === "factory")
    return (
      <Link to="/settings/$category" params={{ category: "factory" }} hash={project === null ? undefined : projectSpot(project)} onClick={onClick} className={className} data-primary={mark}>
        Open Settings
      </Link>
    );
  if (goes === "machine")
    return (
      <Link to="/settings/machines/$machine" params={{ machine }} onClick={onClick} className={className} data-primary={mark}>
        Open Settings
      </Link>
    );
  if (goes === "settings_machines")
    return (
      <Link to="/settings/$category" params={{ category: "machines" }} onClick={onClick} className={className} data-primary={mark}>
        Open Settings
      </Link>
    );
  if (goes === "fleet")
    return (
      <Link to="/settings" onClick={onClick} className={className} data-primary={mark}>
        Open Settings
      </Link>
    );
  return (
    <Link to="/machines" onClick={onClick} className={className} data-primary={mark}>
      Open Machines
    </Link>
  );
}

const needKey = (card: Placed) => ["flow-need", card.key];

type Answer = "send" | "leave";

interface Answering {
  item: AttentionItem;
  answers: string;
  text?: string;
}

const isAnswer = (does: unknown): does is Answer => does === "send" || does === "leave";

const answeredCall: Forget = (m) => isAnswer(m.options.meta?.does) && m.state.status === "success";

function useAnswered(card: Placed) {
  const mutationKey = needKey(card);
  const draftNow = directorDraft(card);
  const answers = JSON.stringify(draftNow ?? null);
  const rows = useMutationState({ filters: { mutationKey }, select: (m) => ({ state: m.state, does: m.options.meta?.does, answers: (m.state.variables as Partial<Answering> | undefined)?.answers }) });
  const answered = [...rows].reverse().find((r) => isAnswer(r.does) && r.state.status === "success" && r.answers === answers)?.does;
  const done = isAnswer(answered) ? answered : null;
  const kind = draftKind(draftNow);
  const left = done === "leave" && kind?.leftHides === true;
  return { mutationKey, draftNow, kind, answers, rows, done, left, shown: left ? undefined : draftNow };
}

export function useShownDraft(card: Placed): HeldDraft | undefined {
  return useAnswered(card).shown;
}

function useDraftAnswer(card: Placed) {
  const { mutationKey, draftNow, kind, answers, rows, done, left, shown } = useAnswered(card);
  const sending = useSettle(mutationKey, ({ item, text }: Answering) => sendItem(item.id, text), "send");
  const leaving = useSettle(mutationKey, ({ item }: Answering) => leaveItem(item.id), "leave");
  const client = useQueryClient();
  const drafted = decidable(draftNow);
  const pending = rows.some((r) => r.state.status === "pending");
  const last = rows.at(-1)?.state;
  const succeeded = rows.filter((r) => isAnswer(r.does) && r.state.status === "success").length;
  const id = JSON.stringify(mutationKey);
  useEffect(() => {
    if (drafted || succeeded === 0) return;
    const cache = client.getMutationCache();
    for (const m of cache.findAll({ mutationKey: JSON.parse(id) as string[], exact: true, predicate: answeredCall })) cache.remove(m);
  }, [client, id, drafted, succeeded]);
  const pressed = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    const button = pressed.current;
    if (pending || !button) return;
    pressed.current = null;
    if (button.isConnected && lostFocus()) button.focus();
  }, [pending, last]);
  return {
    item: card.items.find((one) => answering(one, shown)),
    kind,
    shown,
    said: done === null || left ? null : ((done === "send" ? kind?.sent : kind?.leftSays) ?? null),
    disabled: pending || done !== null,
    doing: (does: Answer) => rows.some((r) => r.does === does && r.state.status === "pending"),
    press: (button: HTMLButtonElement, does: Answer, item: AttentionItem) => {
      pressed.current = button;
      (does === "send" ? sending : leaving).mutate({ item, answers });
    },
    sendEdited: (button: HTMLButtonElement, item: AttentionItem, text: string, sent: () => void) => {
      pressed.current = button;
      sending.mutateAsync({ item, answers, text }).then(sent, () => {});
    },
  };
}

type DraftAnswer = ReturnType<typeof useDraftAnswer>;

function EditButton({ draft, before, fit = "", edit }: { draft: DraftAnswer; before?: () => void; fit?: string; edit: () => void }) {
  return (
    <button type="button" disabled={draft.disabled} onClick={() => {
        before?.();
        edit();
      }} className={`${look(false)} ${fit}`.trim()}>
      Edit
    </button>
  );
}

function DraftButton({ does, item, primary, draft, before, fit = "" }: { does: Answer; item: AttentionItem; primary: boolean; draft: DraftAnswer; before?: () => void; fit?: string }) {
  return (
    <button type="button" disabled={draft.disabled} aria-busy={draft.doing(does) || undefined} onClick={(event) => {
        before?.();
        draft.press(event.currentTarget, does, item);
      }} className={`${look(primary)} ${fit}`.trim()} data-primary={primary || undefined} aria-label={does === "send" ? draft.kind?.sendName : undefined}>
      {does === "send" ? draft.kind?.send : "Leave"}
    </button>
  );
}

export function useEditedSend(card: Placed) {
  const draft = useDraftAnswer(card);
  return { item: draft.item, disabled: draft.disabled, doing: draft.doing("send"), send: draft.sendEdited };
}

export function DraftFoot({ card, edit }: { card: Placed; edit: () => void }) {
  const draft = useDraftAnswer(card);
  if (!draft.item || !draft.kind) return null;
  return (
    <>
      {draftActs(card, draft.item, draft.kind).map(({ act, primary }) =>
        act.does === "edit" ? (
          <EditButton key={act.key} draft={draft} fit="shrink-0 whitespace-nowrap" edit={edit} />
        ) : isAnswer(act.does) && "item" in act ? (
          <DraftButton key={act.key} does={act.does} item={act.item} primary={primary} draft={draft} fit="shrink-0 whitespace-nowrap" />
        ) : null,
      )}
    </>
  );
}

function SessionResumeButton({ act, name, now, primary, before, refocusRef }: { act: Extract<Act, { does: "resume" }>; name: string | undefined; now: number; primary: boolean; before: () => void; refocusRef: RefObject<string | undefined> }) {
  const button = useRef<HTMLButtonElement>(null);
  const { key, session, run } = act;
  useEffect(() => {
    if (refocusRef.current !== key) return;
    refocusRef.current = undefined;
    if (lostFocus()) button.current?.focus();
  }, [key, refocusRef]);
  const press = async () => {
    before();
    refocusRef.current = key;
    if ((await run()) && refocusRef.current === key) refocusRef.current = undefined;
  };
  const title = name === undefined || session.since === undefined ? undefined : `${name}, ended ${agoText(session.since, now)}`;
  return (
    <button ref={button} type="button" title={title} onClick={() => void press()} className={`${look(primary)} max-w-full`} data-primary={primary || undefined}>
      <span className="truncate">{name === undefined ? "Resume" : `Resume ${name}`}</span>
    </button>
  );
}

export function NeedActions({ card, now, drafts = true }: { card: Placed; now: number; drafts?: boolean }) {
  const at = useTerminalActions();
  const { openChanges } = useShell();
  const client = useQueryClient();
  const mutationKey = needKey(card);
  const settling = useSettle(mutationKey, settle);
  const retriedKey = [RETRIED, ...mutationKey];
  const retried = useQuery<string[]>({ queryKey: retriedKey, queryFn: skipToken }).data ?? [];
  const retrying = useSettle(mutationKey, async (item: AttentionItem) => {
    await retryItem(item.id);
    client.setQueryData<string[]>(retriedKey, (ids = []) => [...ids, item.id]);
  }, RETRY);
  const draft = useDraftAnswer(card);
  const names = stoppedNames(card, at?.machines ?? []);
  const refocusRef = useRef<string | undefined>(undefined);
  const navigate = useNavigate();
  useForgetRefused(mutationKey, refusedOrSent);
  const rows = useMutationState({ filters: { mutationKey }, select: (m) => ({ state: m.state, retry: m.options.meta?.does === RETRY }) });
  const last = rows.at(-1)?.state;
  const busy = rows.some((r) => r.state.status === "pending");
  const acts = cardActs(card, draft.shown, (item) => at && resumeAct(item, at, now)).filter(({ act }) => drafts || (act.does !== "send" && act.does !== "edit" && act.does !== "leave"));
  const failed = last?.status === "error" ? last.error : null;
  const sent = rows.at(-1)?.retry === true && last?.status === "success";
  const forgetSent = () => {
    const cache = client.getMutationCache();
    for (const m of cache.findAll({ mutationKey, exact: true, predicate: sentRetry })) cache.remove(m);
  };
  const pressed = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    const button = pressed.current;
    if (busy || !button) return;
    pressed.current = null;
    if (button.isConnected && lostFocus()) button.focus();
  }, [busy, last]);
  const resume = useRunResume(card.run?.held ? card.run.item : undefined, card.resumable === true);
  if (acts.length === 0 && !resume.offered && !sent && draft.said === null && (drafts || failed === null)) return null;
  const resumeAt = acts.findIndex(({ act }) => act.does === "retry" || act.does === "send") + 1;
  const button = ({ act, primary }: (typeof acts)[number]) => {
    const className = look(primary);
    switch (act.does) {
      case "open":
        return (
          <Link key={act.key} to="/terminals/$terminalId" params={{ terminalId: act.terminal }} onClick={forgetSent} className={className} data-primary={primary || undefined}>
            Open
          </Link>
        );
      case "retry": {
        const doing = rows.at(-1)?.retry === true && last?.status === "pending";
        const done = retried.includes(act.item.id);
        return (
          <button key={act.key} type="button" disabled={busy || done} aria-busy={doing || undefined} onClick={(event) => {
              pressed.current = event.currentTarget;
              forgetSent();
              retrying.mutate(act.item);
            }} className={`${className} disabled:opacity-60`} data-primary={primary || undefined}>
            {done ? "Retried" : doing ? "Retrying…" : "Retry"}
          </button>
        );
      }
      case "changes":
        return (
          <button key={act.key} type="button" onClick={() => {
              forgetSent();
              openChanges(act.workspace);
            }} className={className} data-primary={primary || undefined}>
            Changes
          </button>
        );
      case "resume":
        return <SessionResumeButton key={act.key} act={act} name={card.items.length > 1 ? names.get(act.session.id) : undefined} now={now} primary={primary} before={forgetSent} refocusRef={refocusRef} />;
      case "send":
      case "leave":
        return <DraftButton key={act.key} does={act.does} item={act.item} primary={primary} draft={draft} before={forgetSent} />;
      case "edit":
        return <EditButton key={act.key} draft={draft} before={forgetSent} edit={() => void navigate({ to: "/", search: (s) => ({ ...s, card: card.key, edit: card.key }) })} />;
      case "goes":
        return <GoesLink key={act.key} goes={act.goes} machine={act.machine} project={act.project} className={className} primary={primary} onClick={forgetSent} />;
      case "close":
      case "dismiss":
        return (
          <button key={act.key} type="button" disabled={busy} onClick={(event) => {
              pressed.current = event.currentTarget;
              forgetSent();
              settling.mutate(act.item);
            }} className={className} data-primary={primary || undefined}>
            {act.does === "close" ? "Close terminal" : "Dismiss"}
          </button>
        );
    }
  };
  return (
    <div className="flex flex-col gap-1 pt-1">
      <div data-actions className="flex flex-wrap gap-1.5 max-md:gap-2">
        {acts.slice(0, resumeAt).map(button)}
        <ResumeButton resume={resume} className={look(false)} />
        {acts.slice(resumeAt).map(button)}
      </div>
      <ResumePanel resume={resume} look="flow" />
      {failed && (
        <p role="alert" className={`text-xs ${TONE.err}`}>
          {failed.message}
        </p>
      )}
      {sent && (
        <p role="status" className="text-xs text-(--flow-muted)">
          {RETRY_SENT}
        </p>
      )}
      {draft.said && (
        <p role="status" className="text-xs text-(--flow-muted)">
          {draft.said}
        </p>
      )}
    </div>
  );
}

const DRAFT_HEAD: Partial<Record<string, string>> = {
  left_for_person: "LEFT FOR YOU",
  waiting: "WAITING",
  drafting: "DRAFTING",
  sending: "SENDING",
  posted: "SENT",
  readied: "SENT",
  dead: "DRAFT DROPPED",
  refused: "RESTART REFUSED",
};

const DRAFT_SAID: Partial<Record<string, string>> = { left_for_person: "Left for you by the Director" };

interface DraftKind {
  item: AttentionKind;
  offered?: (item: AttentionItem) => boolean;
  head: string;
  heldHead?: string;
  named: string;
  body: (draft: HeldDraft) => string | undefined;
  asks: boolean;
  cites: boolean;
  rests: (draft: HeldDraft) => HeldRetry | undefined;
  send: string;
  sendName?: string;
  sent: string | null;
  leftSays: string | null;
  leftHides: boolean;
  notSent: boolean;
  changes: boolean;
  edits: boolean;
}

const DRAFT_KINDS: Partial<Record<string, DraftKind>> = {
  needs_info: {
    item: "run_needs_info",
    head: "DRAFT ANSWER",
    named: "Director's draft answer",
    body: (draft) => draft.answer?.text,
    asks: true,
    cites: true,
    rests: () => undefined,
    send: "Send answer",
    sent: "Answer sent. The Director comments on the issue and sets factory:ready.",
    leftSays: "Draft left. Answer on the issue yourself.",
    leftHides: false,
    notSent: true,
    changes: false,
    edits: true,
  },
  stuck_retry: {
    item: "run_stuck",
    offered: retryable,
    head: "RETRY DRAFT",
    heldHead: "RETRY HELD",
    named: "Director's retry draft",
    body: (draft) => draft.retry?.reason,
    asks: false,
    cites: false,
    rests: (draft) => draft.retry,
    send: "Retry",
    sendName: "Retry, and post the Director's reason",
    sent: "Retry sent. The Director posts the reason on the issue and sets factory:ready.",
    leftSays: null,
    leftHides: true,
    notSent: false,
    changes: true,
    edits: false,
  },
};

export const draftKind = (draft: HeldDraft | undefined): DraftKind | undefined => (draft ? DRAFT_KINDS[draft.kind] : undefined);

export const decidable = (draft: HeldDraft | undefined): boolean => draft?.state === "drafted" || (draft?.state === "held" && draftKind(draft)?.heldHead !== undefined);

export const draftHead = (draft: HeldDraft): string | undefined => {
  if (draft.state === "drafted") return draftKind(draft)?.head;
  if (draft.state === "held") return draftKind(draft)?.heldHead;
  return DRAFT_HEAD[draft.state];
};

export const learningsCited = (draft: HeldDraft) => new Set(draft.answer?.citations?.flatMap((c) => (c.kind === "learning" ? [c.number] : []))).size;

export function DirectorBlock({ card }: { card: Placed }) {
  const draft = useShownDraft(card);
  const head = draft && draftHead(draft);
  if (!draft || !head) return null;
  const kind = draftKind(draft);
  const drafted = draft.state === "drafted";
  const muted = draft.state === "left_for_person";
  const said = drafted ? kind?.named : DRAFT_SAID[draft.state];
  const answer = decidable(draft) ? kind?.body(draft) : undefined;
  const learnings = learningsCited(draft);
  return (
    <div data-director={draft.state} className="flex flex-col gap-1 rounded-md border border-(--flow-border) bg-(--flow-raised) px-2.5 py-2">
      <p aria-hidden={said ? true : undefined} className={`flex items-center gap-1.5 font-flow-mono text-[10px] leading-[normal] font-semibold tracking-[0.12em] ${muted ? "text-(--flow-muted)" : "text-(--flow-accent-text)"}`}>
        <LucideFactory className={`size-3 shrink-0 ${muted ? "flow-muted-icon" : "flow-accent-icon"}`} />
        {`DIRECTOR · ${head}`}
      </p>
      {said && <span className="sr-only">{said}</span>}
      {answer && <p className="text-xs leading-[17px] break-words whitespace-pre-wrap text-(--flow-text)">{answer}</p>}
      {draft.state === "drafting" && draft.machine && <p className="font-flow-mono text-[11px] text-(--flow-muted)">{`on ${draft.machine}`}</p>}
      {draft.reason && <p className={`text-xs leading-[17px] break-words whitespace-pre-line ${draft.state === "drafted" ? TONE.err : muted ? "text-(--flow-muted)" : "text-(--flow-text)"}`}>{draft.reason}</p>}
      {drafted && kind?.notSent && (
        <p data-director-foot className="font-flow-mono text-[10px] leading-[normal] text-(--flow-dim)">
          {learnings > 0 ? `from ${plural(learnings, "learning")} · not sent` : "not sent"}
        </p>
      )}
    </div>
  );
}
