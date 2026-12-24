import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState, type FC, type ReactNode } from "react";
import { ApiError, refusedField } from "./api";
import { numberIn, stepped } from "./dial";
import { addLearning, changeLearning, directorCounts, directorCountsKey as countsKey, directorDefaults, directorLearningsKey as learningsKey, listLearnings, removeLearning, saveDirector } from "./directorApi";
import { Stepper } from "./FactoryDial";
import { DefaultHelp, Locked, LockedReason, UseDefault } from "./SettingsFactory";
import type { DirectorCount } from "./generated/rest";
import type { DirectorLearning, DirectorSettings, DisputedFindingMode, NeedsInfoMode, StuckRetryMode } from "./generated/wire";
import { plural } from "./labels";
import { useLanding } from "./landing";
import { button, dangerButton, field, primaryButton } from "./Modal";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { rove } from "./roving";
import { newId } from "./projectApi";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { directorCopy, directorModeText as modeText, spotOn, type DirectorMode as Mode } from "./settingSpots";
import { Page, Row, Section, type PageProps } from "./SettingsRow";
import { Switch } from "./Switch";

interface DirectorTexts {
  needs_info: NeedsInfoMode;
  stuck_retry: StuckRetryMode;
  disputed_finding: DisputedFindingMode;
  answers_per_issue: string;
  compact_at: string;
  days_kept: string;
}

const NEEDS_INFO_OFFERED: NeedsInfoMode[] = ["off", "draft"];
const STUCK_RETRY_OFFERED: StuckRetryMode[] = ["off", "draft", "send"];
const DISPUTED_FINDING_OFFERED: DisputedFindingMode[] = ["off", "rule"];

const ANSWERS_MIN = 1;
const ANSWERS_MAX = 5;
const COMPACT_MIN = 50000;
const COMPACT_MAX = 500000;
const COMPACT_STEP = 10000;
const DAYS_MIN = 1;
const DAYS_MAX = 14;

const fields: Field<DirectorTexts>[] = [
  { key: "needs_info", label: directorCopy.needs_info.label, show: (v) => modeText[v as Mode] ?? String(v) },
  { key: "stuck_retry", label: directorCopy.stuck_retry.label, show: (v) => modeText[v as Mode] ?? String(v) },
  { key: "disputed_finding", label: directorCopy.disputed_finding.label, show: (v) => modeText[v as Mode] ?? String(v) },
  { key: "answers_per_issue", label: directorCopy.answers_per_issue.label, numeric: true },
  { key: "compact_at", label: directorCopy.compact_at.label, numeric: true },
  { key: "days_kept", label: directorCopy.days_kept.label, numeric: true },
];

const texts = (s: DirectorSettings): DirectorTexts => ({
  needs_info: s.needs_info,
  stuck_retry: s.stuck_retry,
  disputed_finding: s.disputed_finding ?? "off",
  answers_per_issue: String(s.answers_per_issue),
  compact_at: String(s.compact_at ?? directorDefaults.compact_at),
  days_kept: String(s.days_kept ?? directorDefaults.days_kept),
});

const byDefault = texts(directorDefaults);

const within = (text: string, min: number, max: number) => {
  const n = numberIn(text);
  return Number.isInteger(n) ? String(Math.min(max, Math.max(min, n))) : text;
};

const compactWithin = (text: string, from: string, saved: string) => {
  const lowered = text === stepped(from, saved, COMPACT_STEP, -1);
  return within(text, lowered ? COMPACT_MIN : -Infinity, COMPACT_MAX);
};

const failed = (e: unknown, fallback: string) => (e instanceof Error ? e.message : fallback);

type Send = (build: (held: DirectorSettings) => DirectorSettings) => Promise<DirectorSettings>;

export const SettingsDirector: FC<PageProps> = ({ state, machines, here }) => {
  const seq = state.settings.seq;
  const acting = actingCoordinator(machines, here);
  const access = settingAccess("director", acting, state.protocols, state.protocol);
  const learningAccess = settingAccess("learning", acting, state.protocols, state.protocol);
  const [answered, setAnswered] = useState<{ seq: number; settings: DirectorSettings }>();
  const saved = answered && answered.seq === seq ? answered.settings : (state.settings.director ?? directorDefaults);
  const latest = useRef(saved);
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  useEffect(() => {
    latest.current = saved;
  }, [saved]);
  const send: Send = (build) => {
    const run = queue.current.then(async () => {
      const answer = await saveDirector(build(latest.current), latest.current);
      latest.current = answer;
      setAnswered({ seq, settings: answer });
      return answer;
    });
    queue.current = run.catch(() => undefined);
    return run;
  };
  const named = state.settings.projects;
  const removed = Object.entries(state.settings.learnings ?? {})
    .filter(([id, held]) => !named.some((p) => p.id === id) && Object.keys(held).length > 0)
    .map(([id]) => ({ id, name: `${id} (removed)`, removed: true }));
  const projects = [...named.map((p) => ({ id: p.id, name: p.name, removed: false })), ...removed];
  const [picked, setPicked] = useState<string>();
  const project = projects.find((p) => p.id === picked) ?? projects[0];
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "director", spotOn("director"));
  return (
    <Page title="Director" intro="Drafts answers and retries for runs that stopped for you, and rules on disputed review findings. You send, edit or leave each draft.">
      <div ref={root}>
        <Pause saved={saved} send={send} access={access} />
        {projects.length > 1 && (
          <Row label="Project" help="The learnings below belong to this project." htmlFor="director-project">
            <select id="director-project" aria-label="Project" value={project.id} onChange={(e) => setPicked(e.target.value)} className="rounded-md border border-(--set-border) bg-(--set-card) px-2 py-1 text-[13px] text-(--set-text) max-sm:min-h-10">
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>
          </Row>
        )}
        <Form saved={saved} send={send} access={access} counted={project && !project.removed ? { project: project.id, seq } : undefined} between={project && <Learnings key={project.id} project={project.id} removed={project.removed} seq={seq} access={learningAccess} />} />
      </div>
    </Page>
  );
};

function Pause({ saved, send, access }: { saved: DirectorSettings; send: Send; access: Access }) {
  const id = useId();
  const [pressed, setPressed] = useState<boolean>();
  const [error, setError] = useState<string>();
  const shown = pressed ?? saved.paused;
  const press = async (paused: boolean) => {
    setPressed(paused);
    setError(undefined);
    try {
      await send((held) => ({ ...held, paused }));
    } catch (e) {
      setError(failed(e, "Pause was not saved."));
    } finally {
      setPressed(undefined);
    }
  };
  return (
    <Row
      label={directorCopy.paused.label}
      help={directorCopy.paused.help}
      land="paused"
      note={
        error && (
          <p role="alert" className="mt-1 text-xs text-red-400">
            {error}
          </p>
        )
      }
    >
      <Locked access={access}>
        <span className="inline-flex items-center gap-3">
          <Switch id={`${id}-pause`} label={directorCopy.paused.label} checked={!shown} disabled={pressed !== undefined || !access.editable} onChange={(running) => void press(!running)} />
          <span className={`inline-flex items-center gap-1.5 text-sm font-medium ${shown ? "text-(--set-warn)" : "text-(--set-text)"}`}>
            {!shown && <span aria-hidden className="size-1.5 rounded-full bg-(--set-ok)" />}
            {shown ? "Paused" : "Running"}
          </span>
        </span>
      </Locked>
    </Row>
  );
}

const onlyOff = (offered: Mode[]) => offered.length === 1 && offered[0] === "off";

const asText = (offered: Mode[], value: Mode, stored: Mode) => onlyOff(offered) && value === "off" && stored === "off";

function Modes<M extends Mode>({ name, offered, value, stored, disabled, onChange }: { name: string; offered: M[]; value: M; stored: M; disabled: boolean; onChange: (mode: M) => void }) {
  if (asText(offered, value, stored)) return <p className="py-1 text-[13px] text-(--set-muted)">Off · not offered yet</p>;
  const shown = offered.includes(value) ? offered : [...offered, value];
  return (
    <div role="radiogroup" aria-label={name} onKeyDown={(event) => rove(event, "[role=radio]", "x")?.click()} className="inline-flex rounded-md border border-(--set-border) bg-(--set-card) p-0.5">
      {shown.map((mode) => {
        const on = mode === value;
        return (
          <button
            key={mode}
            type="button"
            role="radio"
            aria-checked={on}
            tabIndex={on ? 0 : -1}
            disabled={disabled}
            onClick={() => onChange(mode)}
            className={`min-w-14 rounded px-3 py-1 text-[13px] focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-(--set-accent-text) max-sm:min-h-10 ${on ? "bg-(--set-raised) font-semibold text-(--set-text)" : "text-(--set-muted) hover:text-(--set-text)"}`}
          >
            {modeText[mode] ?? mode}
          </button>
        );
      })}
    </div>
  );
}

function Count({ count }: { count: DirectorCount | undefined }) {
  if (!count) return null;
  if (count.decided === 0) return <p className="mb-2 font-mono text-[11px] text-(--set-dim)">no drafts decided yet</p>;
  return (
    <div className="mb-2">
      <p className="font-mono text-[11px] text-(--set-dim)">
        {count.unchanged} of last {count.decided} sent unchanged
      </p>
      <div data-count-bar aria-hidden="true" className="mt-1 h-1 max-w-48 overflow-hidden rounded-full bg-(--set-border)">
        <div className="h-full rounded-full bg-(--set-ok)" style={{ width: `${(count.unchanged / count.decided) * 100}%` }} />
      </div>
    </div>
  );
}


function Form({ saved, send, access, counted, between }: { saved: DirectorSettings; send: Send; access: Access; counted: { project: string; seq: number } | undefined; between: ReactNode }) {
  const id = useId();
  const counts = useQuery({ queryKey: [...countsKey, counted?.project, counted?.seq], queryFn: () => directorCounts(counted!.project), enabled: counted !== undefined, retry: false });
  const shownCounts = counted ? counts.data : undefined;
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const now = texts(saved);
  const draft = useReviewDraft(now, (a, b) => diff(a, b, fields), (key, value) => diff(now, { ...now, [key]: value }, fields).length === 0);
  const { values } = draft;
  const changes = diff(now, values, fields);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = <K extends keyof DirectorTexts>(key: K, value: DirectorTexts[K]) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== key));
    draft.set({ [key]: value } as Partial<DirectorTexts>);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const next = (held: DirectorSettings): DirectorSettings => ({
      needs_info: values.needs_info,
      stuck_retry: values.stuck_retry,
      answers_per_issue: numberIn(values.answers_per_issue),
      paused: held.paused,
      disputed_finding: values.disputed_finding,
      compact_at: numberIn(values.compact_at),
      days_kept: numberIn(values.days_kept),
    });
    const sent = Object.keys(draft.edits) as (keyof DirectorTexts)[];
    const settle = draft.send(sent);
    try {
      const answer = await send(next);
      const landed = texts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])) as Partial<DirectorTexts>);
      setRefusals([]);
      return [];
    } catch (e) {
      settle({});
      const found = [{ key: refusedField(e, fields.map((f) => f.key)), message: failed(e, "The settings were not saved.") }];
      setRefusals(found);
      return found;
    }
  };

  const offDefault = (key: keyof DirectorTexts) => diff(values, { ...values, [key]: byDefault[key] }, fields.filter((f) => f.key === key)).length > 0;

  const withDefault = (key: keyof DirectorTexts, help: string) => {
    const def = fields.find((f) => f.key === key)!;
    return {
      help: <DefaultHelp help={help} value={def.show?.(byDefault[key]) ?? byDefault[key]} />,
      reset: offDefault(key) && <UseDefault label={def.label} onUse={() => set(key, byDefault[key])} />,
    };
  };

  const mode = <K extends "needs_info" | "stuck_retry" | "disputed_finding">(key: K, help: string, offered: Mode[]) =>
    asText(offered, values[key], now[key]) ? { help, reset: undefined } : withDefault(key, help);

  const needsInfo = mode("needs_info", directorCopy.needs_info.help, NEEDS_INFO_OFFERED);
  const stuckRetry = mode("stuck_retry", directorCopy.stuck_retry.help, STUCK_RETRY_OFFERED);
  const disputed = mode("disputed_finding", directorCopy.disputed_finding.help, DISPUTED_FINDING_OFFERED);
  const answersLimit = withDefault("answers_per_issue", directorCopy.answers_per_issue.help);
  const compactAt = withDefault("compact_at", directorCopy.compact_at.help);
  const daysKept = withDefault("days_kept", directorCopy.days_kept.help);

  const mark = (key: keyof DirectorTexts) => {
    const note = refusals.find((r) => r.key === key);
    const isStale = stale.includes(key);
    const shown = fields.find((f) => f.key === key)!.show?.(now[key]) ?? now[key];
    return {
      changed: changes.some((c) => c.key === key),
      stale: isStale,
      note: (note || isStale) && <p className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>{note ? note.message : `This changed elsewhere, to ${shown}, since you edited it.`}</p>,
    };
  };

  return (
    <>
      <Section title="What it may answer" sub="Each kind of stop earns its own trust. Draft shows you the answer first. Send retries without you." className="mt-8">
        <Row label={directorCopy.needs_info.label} help={needsInfo.help} land="needs_info" {...mark("needs_info")}>
          <Count count={shownCounts?.needs_info} />
          <Locked access={access}>
            <Modes name={directorCopy.needs_info.label} offered={NEEDS_INFO_OFFERED} value={values.needs_info} stored={now.needs_info} disabled={!access.editable} onChange={(mode) => set("needs_info", mode)} />
            {needsInfo.reset}
          </Locked>
        </Row>
        <Row label={directorCopy.stuck_retry.label} help={stuckRetry.help} land="stuck_retry" {...mark("stuck_retry")}>
          <Count count={shownCounts?.stuck_retry} />
          <Locked access={access}>
            <Modes name={directorCopy.stuck_retry.label} offered={STUCK_RETRY_OFFERED} value={values.stuck_retry} stored={now.stuck_retry} disabled={!access.editable} onChange={(mode) => set("stuck_retry", mode)} />
            {stuckRetry.reset}
          </Locked>
        </Row>
        <Row label={directorCopy.disputed_finding.label} help={disputed.help} land="disputed_finding" {...mark("disputed_finding")}>
          <Locked access={access}>
            <Modes name={directorCopy.disputed_finding.label} offered={DISPUTED_FINDING_OFFERED} value={values.disputed_finding} stored={now.disputed_finding} disabled={!access.editable} onChange={(mode) => set("disputed_finding", mode)} />
            {disputed.reset}
          </Locked>
        </Row>
      </Section>
      {between}
      <Section title="Limits" sub="What stops it from going round in circles" className="mt-8">
        <Row label={directorCopy.answers_per_issue.label} help={answersLimit.help} htmlFor={`${id}-answers`} land="answers_per_issue" {...mark("answers_per_issue")}>
          <Locked access={access}>
            <Stepper id={`${id}-answers`} name={directorCopy.answers_per_issue.label} value={values.answers_per_issue} saved={now.answers_per_issue} step={1} onChange={(value) => set("answers_per_issue", within(value, ANSWERS_MIN, ANSWERS_MAX))} />
            {answersLimit.reset}
          </Locked>
        </Row>
        <Row label={directorCopy.compact_at.label} help={compactAt.help} htmlFor={`${id}-compact`} land="compact_at" {...mark("compact_at")}>
          <Locked access={access}>
            <Stepper id={`${id}-compact`} name={directorCopy.compact_at.label} value={values.compact_at} saved={now.compact_at} step={COMPACT_STEP} onChange={(value) => set("compact_at", compactWithin(value, values.compact_at, now.compact_at))} />
            {compactAt.reset}
          </Locked>
        </Row>
        <Row label={directorCopy.days_kept.label} help={daysKept.help} htmlFor={`${id}-days`} land="days_kept" {...mark("days_kept")}>
          <Locked access={access}>
            <Stepper id={`${id}-days`} name={directorCopy.days_kept.label} value={values.days_kept} saved={now.days_kept} step={1} onChange={(value) => set("days_kept", within(value, DAYS_MIN, DAYS_MAX))} />
            {daysKept.reset}
          </Locked>
        </Row>
      </Section>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}

const SHOWN = 20;

function Learnings({ project, removed, seq, access }: { project: string; removed: boolean; seq: number; access: Access }) {
  const client = useQueryClient();
  const list = useQuery({ queryKey: [...learningsKey, project, seq], queryFn: () => listLearnings(project), retry: false, placeholderData: (previous) => previous });
  const [adding, setAdding] = useState(false);
  const [all, setAll] = useState(false);
  const attempt = useRef<{ text: string; id: string }>(undefined);
  const reload = () => client.invalidateQueries({ queryKey: learningsKey });
  const held = [...(list.data ?? [])].sort((a, b) => b.number - a.number);
  const shown = all ? held : held.slice(0, SHOWN);
  const rest = held.length - shown.length;
  return (
    <Section
      title="Learnings"
      sub={`${plural(held.length, "learning")} · you wrote each one`}
      className="mt-8"
      action={
        !adding &&
        !removed && (
          <button type="button" onClick={() => setAdding(true)} disabled={!access.editable} className={button}>
            Add a learning
          </button>
        )
      }
    >
      <LockedReason reason={access.editable ? undefined : access.reason} />
      {list.error && (
        <p role="alert" className="mt-2 text-xs text-red-400">
          {failed(list.error, "The learnings were not loaded.")}
        </p>
      )}
      {adding && (
        <div className="mt-3">
          <LearningField
            initial=""
            save={async (text) => {
              if (attempt.current?.text !== text) attempt.current = { text, id: newId() };
              try {
                await addLearning(project, text, attempt.current.id);
              } catch (e) {
                if (e instanceof ApiError && e.status !== 504) attempt.current = undefined;
                void reload();
                throw e;
              }
              attempt.current = undefined;
              await reload();
              setAdding(false);
            }}
            cancel={() => setAdding(false)}
          />
        </div>
      )}
      {list.data && held.length === 0 && !adding && <p className="mt-3 text-[13px] text-(--set-muted)">No learnings yet. Add one, or add one after you edit an answer.</p>}
      <ul className="mt-2 divide-y divide-(--set-border)">
        {shown.map((l) => (
          <LearningItem key={l.number} project={project} removed={removed} learning={l} reload={reload} editable={access.editable} />
        ))}
      </ul>
      {rest > 0 && (
        <button type="button" onClick={() => setAll(true)} className={`${button} mt-2`}>
          {rest} more
        </button>
      )}
    </Section>
  );
}

function LearningItem({ project, removed, learning, reload, editable }: { project: string; removed: boolean; learning: DirectorLearning; reload: () => Promise<unknown>; editable: boolean }) {
  const [editing, setEditing] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const cancel = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (confirming) cancel.current?.focus();
  }, [confirming]);
  const discard = useMutation({ mutationFn: () => removeLearning(project, learning.number), onSuccess: reload, onSettled: () => setConfirming(false) });
  if (editing) {
    return (
      <li className="py-3">
        <LearningField
          initial={learning.text}
          save={async (text) => {
            await changeLearning(project, learning.number, text);
            await reload();
            setEditing(false);
          }}
          cancel={() => setEditing(false)}
        />
      </li>
    );
  }
  return (
    <li className="flex flex-wrap items-start gap-x-3 gap-y-1 py-3 text-[13px]">
      <span className="w-8 shrink-0 font-mono text-(--set-dim)">{learning.number}</span>
      <span className="min-w-0 flex-1 basis-56 whitespace-pre-wrap text-(--set-text)">{learning.text}</span>
      <span className="flex items-center gap-2">
        {confirming ? (
          <>
            <span className="text-xs text-(--set-muted)">Discard learning {learning.number}? Drafts that used it keep its text.</span>
            <button type="button" ref={cancel} onClick={() => setConfirming(false)} disabled={discard.isPending} className={button}>
              Cancel
            </button>
            <button type="button" onClick={() => discard.mutate()} disabled={discard.isPending} className={dangerButton}>
              Discard learning
            </button>
          </>
        ) : (
          <>
            {!removed && (
              <button type="button" onClick={() => setEditing(true)} disabled={!editable} className={button}>
                Edit
              </button>
            )}
            <button
              type="button"
              onClick={() => {
                discard.reset();
                setConfirming(true);
              }}
              disabled={!editable}
              className={button}
            >
              Discard
            </button>
          </>
        )}
      </span>
      {discard.error && (
        <p role="alert" className="basis-full text-xs text-red-400">
          {discard.error.message}
        </p>
      )}
    </li>
  );
}

function LearningField({ initial, save, cancel }: { initial: string; save: (text: string) => Promise<void>; cancel: () => void }) {
  const [text, setText] = useState(initial);
  const [error, setError] = useState<string>();
  const [pending, setPending] = useState(false);
  const submit = async () => {
    setPending(true);
    setError(undefined);
    try {
      await save(text);
    } catch (e) {
      setError(failed(e, "The learning was not saved."));
      setPending(false);
    }
  };
  return (
    <div>
      <textarea aria-label="Learning" value={text} rows={2} autoFocus disabled={pending} onChange={(e) => setText(e.target.value)} className={`${field} mt-0`} />
      {error && (
        <p role="alert" className="mt-1 text-xs text-red-400">
          {error}
        </p>
      )}
      <div className="mt-2 flex gap-2">
        <button type="button" onClick={() => void submit()} disabled={pending} className={primaryButton}>
          Save
        </button>
        <button type="button" onClick={cancel} disabled={pending} className={button}>
          Cancel
        </button>
      </div>
    </div>
  );
}
