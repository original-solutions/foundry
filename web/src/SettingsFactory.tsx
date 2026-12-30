import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useRef, useState, type FC, type ReactNode } from "react";
import { ChevronIcon, InfoIcon } from "./accountIcons";
import { factoryOverview, refusedField, saveFactorySettings, type FactoryOverview, type FactorySave, type FactorySettings, type PoolMode } from "./api";
import { numberIn } from "./dial";
import { factoryKey } from "./factory";
import { ClaimBanner, Segmented, Stepper, UsageBar } from "./FactoryDial";
import { AGENT_OPTIONS, CODEX_KEYS, codexEfforts, codexMissing, codexSent, everyFactoryField, factoryFields, factoryTexts, POOL_OPTIONS, reportedModels, type AgentChoice, type CodexTexts, type FactoryField, type FactoryGroup, type FactoryTexts } from "./factoryFields";
import { CODEX_OPEN, EFFORTS } from "./generated/limits";
import type { AgentHeldModel } from "./generated/wire";
import { couldNot } from "./labels";
import { useLanding } from "./landing";
import { button, field } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { diff, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { SettingsFactoryStatus } from "./SettingsFactoryStatus";
import { Page, Row, Section, type PageProps } from "./SettingsRow";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { spotOn } from "./settingSpots";
import { rightNow, type RightNow } from "./slots";


export function DefaultHelp({ help, value }: { help: ReactNode; value: string }) {
  return (
    <>
      {help} <span className="whitespace-nowrap">Default: {value}</span>
    </>
  );
}

export function UseDefault({ label, onUse, disabled = false, className = `${button} mt-1.5`, icon }: { label: string; onUse: () => void; disabled?: boolean; className?: string; icon?: ReactNode }) {
  return (
    <button type="button" disabled={disabled} aria-label={`Use default for ${label}`} className={className} onClick={onUse}>
      Use default
      {icon}
    </button>
  );
}

export function LockedReason({ reason, className = "mt-1" }: { reason: string | undefined; className?: string }) {
  return reason ? <p className={`text-xs text-(--set-muted) ${className}`}>{reason}</p> : null;
}

export function Locked({ access, children }: { access: Access; children: ReactNode }) {
  return (
    <>
      <fieldset disabled={!access.editable} className="m-0 min-w-0 border-0 p-0">
        {children}
      </fieldset>
      <LockedReason reason={access.editable ? undefined : access.reason} />
    </>
  );
}

type CodexOffer = Required<AgentHeldModel>[];

export function CodexControl({ part, id, values, models, onChange }: { part: keyof CodexTexts; id: string; values: CodexTexts; models: CodexOffer; onChange: (patch: Partial<CodexTexts>) => void }) {
  const value = values[part];
  if (part === "agent") {
    return (
      <select id={id} value={value} onChange={(e) => onChange({ agent: e.target.value as AgentChoice })} className={field}>
        {AGENT_OPTIONS.map((o) => (
          <option key={o.value} value={o.value}>
            {o.text}
          </option>
        ))}
      </select>
    );
  }
  if (part === "codex_model" && models.length === 0) {
    return <input id={id} autoComplete="off" spellCheck={false} value={value} onChange={(e) => onChange({ codex_model: e.target.value })} className={`${field} font-mono`} />;
  }
  const offered = part === "codex_model" ? models.map((m) => m.model) : codexEfforts(models, values.codex_model);
  const pick = (picked: string) => {
    if (part === "codex_effort") return onChange({ codex_effort: picked });
    const keeps = codexEfforts(models, picked).includes(values.codex_effort);
    onChange({ codex_model: picked, ...(!keeps && { codex_effort: "" }) });
  };
  return <OfferedSelect id={id} value={value} offered={offered} unset={part === "codex_model" ? CHOOSE_MODEL : "Choose an effort"} onPick={pick} />;
}

export const CHOOSE_MODEL = "Choose a model";

export function OfferedSelect({ id, value, offered, unset, onPick }: { id: string; value: string; offered: readonly string[]; unset: string; onPick: (picked: string) => void }) {
  return (
    <select id={id} value={value} onChange={(e) => onPick(e.target.value)} className={`${field} font-mono`}>
      <option value="">{unset}</option>
      {[...offered, ...(value && !offered.includes(value) ? [value] : [])].map((o) => (
        <option key={o} value={o}>
          {o}
        </option>
      ))}
    </select>
  );
}

const pick = "h-10 w-full appearance-none rounded-lg border border-(--set-border) bg-(--set-card) pr-9 pl-3 text-left text-sm text-(--set-text) disabled:opacity-50";

const GROUPS: { group: FactoryGroup; title: string; sub?: string }[] = [
  { group: "runs", title: "Runs", sub: "What each run starts with, and how many run at once" },
  { group: "pool", title: "When the model pool is spent" },
  { group: "timing", title: "Timing" },
];

export const SettingsFactory: FC<PageProps> = ({ state, machines, here }) => {
  const access = settingAccess("factory", actingCoordinator(machines, here), state.protocols, state.protocol);
  const { data: overview, error } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const now = overview && rightNow(overview.projects.map((p) => state.factory?.[p.id] ?? p.status ?? undefined));
  return (
    <Page title="Factory" intro="How every machine runs work. Shared by the whole fleet, so a change here applies everywhere.">
      <div className="grid items-start gap-x-10 gap-y-6 lg:grid-cols-[minmax(0,1fr)_340px]">
        <div className="min-w-0">
          {error && !overview && (
            <p role="alert" className="text-sm text-red-400">
              {couldNot("read the factory settings", error)}
            </p>
          )}
          {!overview && !error && <p className="text-sm text-(--set-muted)">Loading…</p>}
          {overview && now && <Form saved={overview.settings} access={access} models={reportedModels("codex", state.held, machines)} now={now} />}
          <div className="mt-12">
            <SettingsFactoryStatus state={state} machines={machines} overview={overview} />
          </div>
        </div>
        <RightNowPanel now={now} settings={overview?.settings} />
      </div>
    </Page>
  );
};

function Fact({ label, value, note, warm = false }: { label: string; value: string; note?: string; warm?: boolean }) {
  return (
    <div className="grid grid-cols-[6.5rem_minmax(0,1fr)] items-baseline py-1.5">
      <dt className="text-sm text-(--set-muted)">{label}</dt>
      <dd className="flex items-baseline gap-2.5">
        <span className={`font-flow-mono text-2xl tabular-nums ${warm ? "text-(--set-warn)" : "text-(--set-text)"}`}>{value}</span>
        {note && <span className="text-xs text-(--set-dim)">{note}</span>}
      </dd>
    </div>
  );
}

function RightNowPanel({ now, settings }: { now: RightNow | undefined; settings: FactorySettings | undefined }) {
  const dash = "–";
  const full = !!now && !!settings && settings.max_runs > 0 && now.runs >= settings.max_runs;
  return (
    <aside aria-label="Right now" className="lg:sticky lg:top-6">
      <div className="rounded-xl border border-(--set-border) bg-(--set-card) px-5 py-4">
        <h3 className="font-flow-mono text-[11px] tracking-[0.2em] text-(--set-muted) uppercase">Right now</h3>
        <dl className="mt-2">
          <Fact label="Slots" value={now && settings ? `${now.runs}/${settings.max_runs}` : dash} warm={full} />
          <Fact label="Building" value={now ? String(now.building) : dash} note={now?.buildMinutes !== undefined ? `avg ${now.buildMinutes} min` : undefined} />
          <Fact label="Gate" value={now ? String(now.gates) : dash} note={settings ? `of ${settings.max_gates} allowed` : undefined} />
          <Fact label="Waiting" value={now ? String(now.waiting) : dash} note={now && now.blocked > 0 ? `+${now.blocked} blocked` : undefined} />
        </dl>
      </div>
      <p className="mt-4 flex gap-2.5 px-1 text-[13px] leading-5 text-(--set-muted)">
        <InfoIcon className="mt-1 text-(--set-dim)" />
        A change applies to the next session a run starts. A session already going keeps what it started with.
      </p>
    </aside>
  );
}

function Form({ saved, access, models, now: live }: { saved: FactorySettings; access: Access; models: CodexOffer; now: RightNow }) {
  const client = useQueryClient();
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "factory", spotOn("factory"));
  const [refusals, setRefusals] = useState<Refusal[]>([]);

  const now = factoryTexts(saved);
  const draft = useReviewDraft(now, (a, b) => diff(a, b, everyFactoryField), (key, value) => diff(now, { ...now, [key]: value }, everyFactoryField).length === 0);
  const { values } = draft;
  const rows = factoryFields(now, values);
  const changes = diff(now, values, rows);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = <K extends keyof FactoryTexts>(key: K, value: FactoryTexts[K]) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== key));
    draft.set({ [key]: value } as Partial<FactoryTexts>);
  };

  const setCodex = (patch: Partial<CodexTexts>) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => !(CODEX_KEYS as readonly (string | undefined)[]).includes(x.key)));
    draft.set(patch);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const next: FactorySave = {
      paused: values.paused,
      pool: values.pool,
      model: values.model.trim(),
      effort: values.effort.trim(),
      max_runs: numberIn(values.max_runs),
      max_gates: numberIn(values.max_gates),
      poll_seconds: numberIn(values.poll_seconds),
      feedback_seconds: numberIn(values.feedback_seconds),
      ...codexSent(CODEX_OPEN.builds, values, "agent" in draft.edits),
    };
    const refuse = (found: Refusal[]) => {
      setRefusals(found);
      return found;
    };
    const missing = CODEX_OPEN.builds ? codexMissing(values) : undefined;
    if (missing) return refuse([{ key: missing, message: "Choose a Codex model and an effort for builds." }]);
    const sent = Object.keys(draft.edits) as (keyof FactoryTexts)[];
    const settle = draft.send(sent);
    try {
      const answer = await saveFactorySettings(next, saved.codex, saved.project_defaults);
      client.setQueryData<FactoryOverview>(factoryKey, (old) => old && { ...old, settings: answer });
      const answered = factoryTexts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, answered[key]])) as Partial<FactoryTexts>);
      void client.invalidateQueries({ queryKey: factoryKey });
      return refuse([]);
    } catch (e) {
      settle({});
      const named = refusedField(e, [...everyFactoryField.map((d) => d.key), "codex"]);
      return refuse([{ key: named === "codex" ? "codex_model" : named, message: e instanceof Error ? e.message : "The settings were not saved." }]);
    }
  };

  const noteFor = (key: keyof FactoryTexts, def: FactoryField) => {
    const note = refusals.find((r) => r.key === key);
    const shown = def.show ? def.show(now[key]) : now[key];
    if (!note && !stale.includes(key)) return undefined;
    return <p className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>{note ? note.message : `This changed elsewhere, to ${String(shown) || "empty"}, since you edited it.`}</p>;
  };

  const control = (def: FactoryField) => {
    const key = def.key;
    const at = `${id}-${key}`;
    const name = def.name !== undefined && def.name !== def.label ? { "aria-label": def.name } : {};
    if (def.kind === "select")
      return (
        <span className="relative block w-full sm:w-[25rem]">
          <select id={at} value={values.pool} onChange={(e) => set("pool", e.target.value as PoolMode)} className={pick} {...name}>
            {POOL_OPTIONS.map((o) => (
              <option key={o.value} value={o.value}>
                {o.text}
              </option>
            ))}
          </select>
          <ChevronIcon className="pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 text-(--set-muted)" />
        </span>
      );
    if (def.kind === "model")
      return (
        <ModelPicker
          model={values.model}
          onModel={(model) => set("model", model)}
          disabled={!access.editable}
          trigger={() => (
            <button type="button" id={at} className={`${pick} flex items-center gap-2 sm:w-[14rem]`} {...name}>
              <span className="min-w-0 flex-1 truncate">{values.model}</span>
              <ChevronIcon className="-mr-6 shrink-0 text-(--set-muted)" />
            </button>
          )}
        />
      );
    if (def.kind === "effort") return <Segmented id={at} label={def.label} options={EFFORTS} value={values.effort} text={(effort) => (EFFORTS.includes(effort) ? effort : `${effort} (not a known effort)`)} onChange={(effort) => set("effort", effort)} />;
    if (key === "agent" || key === "codex_model" || key === "codex_effort") return <CodexControl part={key} id={at} values={values} models={models} onChange={setCodex} />;
    if (def.numeric) {
      const going = def.uses === "runs" ? live.runs : live.gates;
      return (
        <Stepper id={at} name={def.name ?? def.label} value={values[key] as string} saved={now[key] as string} step={def.step ?? 1} unit={def.unit} scale={def.scale} onChange={(value) => set(key, value)}>
          {def.uses && <UsageBar used={going} of={numberIn(values[key] as string)} words={`${going} ${def.uses === "runs" ? "going" : "checking"} now`} warm={def.uses === "gates"} />}
          {def.uses && values[key] !== "" && numberIn(values[key] as string) === 0 && <p className="text-xs text-(--set-warn)">{def.uses === "runs" ? "No run starts while this is 0." : "No gate starts while this is 0."}</p>}
        </Stepper>
      );
    }
    return <input id={at} autoComplete="off" spellCheck={false} value={values[key] as string} onChange={(e) => set(key, e.target.value)} className={`${field} font-mono`} {...name} />;
  };

  const claims = everyFactoryField.find((def) => def.key === "paused");
  const summary = `${live.runs} of ${now.max_runs} runs going · ${live.gates} of ${now.max_gates} gates checking · looks for issues every ${now.poll_seconds} s`;

  return (
    <>
      <div ref={root}>
        <ClaimBanner id={`${id}-paused`} paused={values.paused} summary={summary} changed={changes.some((c) => c.key === "paused")} stale={stale.includes("paused")} note={claims && noteFor("paused", claims)} disabled={!access.editable} onChange={(paused) => set("paused", paused)} />
        <LockedReason reason={access.editable ? undefined : access.reason} />
        {GROUPS.map(({ group, title, sub }) => (
          <Section key={group} title={title} sub={sub} className="mt-9">
            {rows
              .filter((def) => def.group === group)
              .map((def) => (
                <Row
                  key={def.key}
                  land={def.key}
                  label={def.label}
                  help={def.help}
                  htmlFor={def.kind === "effort" ? undefined : `${id}-${def.key}`}
                  changed={changes.some((c) => c.key === def.key)}
                  stale={stale.includes(def.key)}
                  note={noteFor(def.key, def)}
                >
                  <fieldset disabled={!access.editable} className="m-0 flex min-w-0 justify-end border-0 p-0">
                    {control(def)}
                  </fieldset>
                </Row>
              ))}
          </Section>
        ))}
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}
