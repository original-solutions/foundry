import { useEffect, useId, useRef, useState, type FC } from "react";
import { refusedField } from "./api";
import { numberIn } from "./dial";
import { directorDefaults, saveDirector } from "./directorApi";
import { Stepper } from "./FactoryDial";
import { DefaultHelp, Locked, UseDefault } from "./SettingsFactory";
import type { DirectorSettings, DisputedFindingMode, NeedsInfoMode, StuckRetryMode } from "./generated/wire";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { rove } from "./roving";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { Page, Row, Section, type PageProps } from "./SettingsRow";
import { Switch } from "./Switch";

interface DirectorTexts {
  needs_info: NeedsInfoMode;
  stuck_retry: StuckRetryMode;
  disputed_finding: DisputedFindingMode;
  answers_per_issue: string;
}

type Mode = NeedsInfoMode | StuckRetryMode | DisputedFindingMode;

const modeText: Record<Mode, string> = { off: "Off", draft: "Draft", send: "Send", rule: "Rule" };

const NEEDS_INFO_OFFERED: NeedsInfoMode[] = ["off", "draft"];
const STUCK_RETRY_OFFERED: StuckRetryMode[] = ["off"];
const DISPUTED_FINDING_OFFERED: DisputedFindingMode[] = ["off", "rule"];

const ANSWERS_MIN = 1;
const ANSWERS_MAX = 5;

const fields: Field<DirectorTexts>[] = [
  { key: "needs_info", label: "Run needs info", show: (v) => modeText[v as Mode] ?? String(v) },
  { key: "stuck_retry", label: "Stuck on a fault that is not the run's", show: (v) => modeText[v as Mode] ?? String(v) },
  { key: "disputed_finding", label: "Disputed finding", show: (v) => modeText[v as Mode] ?? String(v) },
  { key: "answers_per_issue", label: "Answers per issue", numeric: true },
];

const texts = (s: DirectorSettings): DirectorTexts => ({ needs_info: s.needs_info, stuck_retry: s.stuck_retry, disputed_finding: s.disputed_finding ?? "off", answers_per_issue: String(s.answers_per_issue) });

const byDefault = texts(directorDefaults);

const answersWithin = (text: string) => {
  const n = numberIn(text);
  return Number.isInteger(n) ? String(Math.min(ANSWERS_MAX, Math.max(ANSWERS_MIN, n))) : text;
};

const failed = (e: unknown, fallback: string) => (e instanceof Error ? e.message : fallback);

type Send = (build: (held: DirectorSettings) => DirectorSettings) => Promise<DirectorSettings>;

export const SettingsDirector: FC<PageProps> = ({ state, machines, here }) => {
  const seq = state.settings.seq;
  const access = settingAccess("director", actingCoordinator(machines, here), state.protocols, state.protocol);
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
  return (
    <Page title="Director" intro="Drafts answers and retries for runs that stopped for you, and rules on disputed review findings. You send, edit or leave each draft.">
      <Pause saved={saved} send={send} access={access} />
      <Form saved={saved} send={send} access={access} />
    </Page>
  );
};

function Pause({ saved, send, access }: { saved: DirectorSettings; send: Send; access: Access }) {
  const id = useId();
  const [pressed, setPressed] = useState<boolean>();
  const [error, setError] = useState<string>();
  const press = async (paused: boolean) => {
    if (!access.editable) return;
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
      label="Pause Director"
      help="Drafts stay. Nothing is sent, and no ruling is asked."
      note={
        error && (
          <p role="alert" className="mt-1 text-xs text-red-400">
            {error}
          </p>
        )
      }
    >
      <Locked access={access}>
        <Switch id={`${id}-pause`} label="Pause Director" checked={pressed ?? saved.paused} disabled={pressed !== undefined || !access.editable} tone="warn" onChange={(paused) => void press(paused)} />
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

function Form({ saved, send, access }: { saved: DirectorSettings; send: Send; access: Access }) {
  const id = useId();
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

  const needsInfo = mode("needs_info", "The run asked questions before building.", NEEDS_INFO_OFFERED);
  const stuckRetry = mode("stuck_retry", "A server error from the model, or a required check that is red on main too. The factory writes the retry itself.", STUCK_RETRY_OFFERED);
  const disputed = mode("disputed_finding", "When a build session disputes a review finding, the Director rules on it with no person: wrong, stands or unsure.", DISPUTED_FINDING_OFFERED);
  const answersLimit = withDefault("answers_per_issue", "A run that stops again after the Director answered goes to you.");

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
      <Section title="What it may answer" sub="Each kind of stop earns its own trust. Draft shows you the answer first." className="mt-8">
        <Row label="Run needs info" help={needsInfo.help} {...mark("needs_info")}>
          <Locked access={access}>
            <Modes name="Run needs info" offered={NEEDS_INFO_OFFERED} value={values.needs_info} stored={now.needs_info} disabled={!access.editable} onChange={(mode) => set("needs_info", mode)} />
            {needsInfo.reset}
          </Locked>
        </Row>
        <Row label="Stuck on a fault that is not the run's" help={stuckRetry.help} {...mark("stuck_retry")}>
          <Locked access={access}>
            <Modes name="Stuck on a fault that is not the run's" offered={STUCK_RETRY_OFFERED} value={values.stuck_retry} stored={now.stuck_retry} disabled={!access.editable} onChange={(mode) => set("stuck_retry", mode)} />
            {stuckRetry.reset}
          </Locked>
        </Row>
        <Row label="Disputed finding" help={disputed.help} {...mark("disputed_finding")}>
          <Locked access={access}>
            <Modes name="Disputed finding" offered={DISPUTED_FINDING_OFFERED} value={values.disputed_finding} stored={now.disputed_finding} disabled={!access.editable} onChange={(mode) => set("disputed_finding", mode)} />
            {disputed.reset}
          </Locked>
        </Row>
      </Section>
      <Section title="Limits" sub="What stops it from going round in circles" className="mt-8">
        <Row label="Answers per issue" help={answersLimit.help} htmlFor={`${id}-answers`} {...mark("answers_per_issue")}>
          <Locked access={access}>
            <Stepper id={`${id}-answers`} name="Answers per issue" value={values.answers_per_issue} saved={now.answers_per_issue} step={1} onChange={(value) => set("answers_per_issue", answersWithin(value))} />
            {answersLimit.reset}
          </Locked>
        </Row>
      </Section>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}
