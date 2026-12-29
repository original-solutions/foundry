import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useRef, useState, type FC, type ReactNode } from "react";
import { ChevronIcon } from "./accountIcons";
import { factoryOverview, refusedField, saveFactorySettings, type FactoryOverview, type FactorySave, type FactorySettings, type PoolMode } from "./api";
import { numberIn } from "./dial";
import { factoryKey } from "./factory";
import { ClaimSwitch, Stepper } from "./FactoryDial";
import { EffortPicker } from "./EffortPicker";
import { AGENT_OPTIONS, CODEX_KEYS, codexEfforts, codexMissing, codexSent, defaultText, everyFactoryField, factoryDefaults, factoryFields, factoryTexts, POOL_OPTIONS, reportedModels, type AgentChoice, type CodexTexts, type FactoryTexts } from "./factoryFields";
import { CODEX_OPEN } from "./generated/limits";
import type { AgentHeldModel } from "./generated/wire";
import { couldNot } from "./labels";
import { useLanding } from "./landing";
import { button, field, fieldLook } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { diff, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { SettingsFactoryStatus } from "./SettingsFactoryStatus";
import { Page, Row, type PageProps } from "./SettingsRow";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { spotOn } from "./settingSpots";


export function DefaultHelp({ help, value }: { help: ReactNode; value: string }) {
  return (
    <>
      {help} <span className="whitespace-nowrap">Default: {value}</span>
    </>
  );
}

export function UseDefault({ label, onUse }: { label: string; onUse: () => void }) {
  return (
    <button type="button" aria-label={`Use default for ${label}`} className={`${button} mt-1.5`} onClick={onUse}>
      Use default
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

export const SettingsFactory: FC<PageProps> = ({ state, machines, here }) => {
  const access = settingAccess("factory", actingCoordinator(machines, here), state.protocols, state.protocol);
  const { data: overview, error } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  return (
    <Page title="Factory" intro="How the factory claims issues and builds them, for every project at once.">
      {error && !overview && (
        <p role="alert" className="text-sm text-red-400">
          {couldNot("read the factory settings", error)}
        </p>
      )}
      {!overview && !error && <p className="text-sm text-neutral-500">Loading…</p>}
      <SettingsFactoryStatus state={state} machines={machines} overview={overview} />
      {overview && <Form saved={overview.settings} access={access} models={reportedModels("codex", state.held, machines)} />}
    </Page>
  );
};

function Form({ saved, access, models }: { saved: FactorySettings; access: Access; models: CodexOffer }) {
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
      const answer = await saveFactorySettings(next, saved.codex);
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

  return (
    <>
      <div ref={root}>
        {rows.map((def) => {
          const key = def.key;
          const control = `${id}-${key}`;
          const name = def.name !== undefined && def.name !== def.label ? { "aria-label": def.name } : {};
          const note = refusals.find((r) => r.key === key);
          const isStale = stale.includes(key);
          const shown = def.show ? def.show(now[key]) : now[key];
          const offDefault = !def.required && diff(values, { ...values, [key]: factoryDefaults[key] }, [def]).length > 0;
          return (
            <Row
              key={key}
              land={key}
              label={def.label}
              help={def.required ? def.help : <DefaultHelp help={def.help} value={defaultText(def)} />}
              htmlFor={control}
              changed={changes.some((c) => c.key === key)}
              stale={isStale}
              note={
                (note || isStale) && (
                  <p className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>
                    {note ? note.message : `This changed elsewhere, to ${String(shown) || "empty"}, since you edited it.`}
                  </p>
                )
              }
            >
              <Locked access={access}>
                {def.kind === "switch" ? (
                  <ClaimSwitch id={control} paused={values.paused} onChange={(paused) => set("paused", paused)} />
                ) : def.kind === "select" ? (
                  <select id={control} value={values.pool} onChange={(e) => set("pool", e.target.value as PoolMode)} className={field} {...name}>
                    {POOL_OPTIONS.map((o) => (
                      <option key={o.value} value={o.value}>
                        {o.text}
                      </option>
                    ))}
                  </select>
                ) : def.kind === "model" ? (
                  <ModelPicker
                    model={values.model}
                    onModel={(model) => set("model", model)}
                    disabled={!access.editable}
                    trigger={() => (
                      <button type="button" id={control} className={`${field} flex items-center gap-2 text-left font-mono`} {...name}>
                        <span className="min-w-0 flex-1 truncate">{values.model}</span>
                        <ChevronIcon className="shrink-0 text-(--set-muted)" />
                      </button>
                    )}
                  />
                ) : def.kind === "effort" ? (
                  <EffortPicker id={control} disabled={!access.editable} value={values.effort} onChange={(effort) => set("effort", effort)} className={`mt-1 w-full rounded ${fieldLook} py-1 font-mono text-sm focus-within:border-neutral-400`} />
                ) : key === "agent" || key === "codex_model" || key === "codex_effort" ? (
                  <CodexControl part={key} id={control} values={values} models={models} onChange={setCodex} />
                ) : def.numeric ? (
                  <Stepper id={control} name={def.name ?? def.label} value={values[key] as string} saved={now[key] as string} step={def.step ?? 1} reads={def.reads} onChange={(value) => set(key, value)} />
                ) : (
                  <input id={control} autoComplete="off" spellCheck={false} value={values[key] as string} onChange={(e) => set(key, e.target.value)} className={`${field} font-mono`} {...name} />
                )}
                {offDefault && <UseDefault label={def.label} onUse={() => set(key, factoryDefaults[key])} />}
              </Locked>
            </Row>
          );
        })}
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}
