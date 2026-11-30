import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useState, type FC } from "react";
import { factoryOverview, HIDDEN, saveFactorySettings, type FactoryOverview, type FactorySettings } from "./api";
import { checkSettings, factoryKey } from "./factory";
import { couldNot } from "./labels";
import { field } from "./Modal";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { Page, Row, type PageProps } from "./SettingsPage";

function texts(s: FactorySettings) {
  return {
    paused: s.paused,
    model: s.model,
    effort: s.effort,
    max_runs: String(s.max_runs),
    max_gates: String(s.max_gates),
    poll_seconds: String(s.poll_seconds),
    feedback_seconds: String(s.feedback_seconds),
  };
}
type Texts = ReturnType<typeof texts>;

const num = (text: string) => (text.trim() === "" ? NaN : Number(text));

interface Def extends Field<Texts> {
  name?: string;
  help: string;
  kind: "switch" | "word" | "number";
}
const defs: Def[] = [
  { key: "paused", label: "Pause claims", help: "Stop every project from claiming new issues. Runs already going carry on.", kind: "switch", show: (v) => (v ? "on" : "off") },
  { key: "model", label: "Model", help: "The model a run's session starts with.", kind: "word" },
  { key: "effort", label: "Effort", help: "The effort a run's session starts with.", kind: "word" },
  { key: "max_runs", label: "Runs at once", name: "Max runs", help: "How many runs build at the same time.", kind: "number" },
  { key: "max_gates", label: "Gates at once", name: "Max gates", help: "How many runs check their work at the same time.", kind: "number" },
  { key: "poll_seconds", label: "Poll interval", name: "Poll seconds", help: "How often it looks for issues to claim, from 10 to 60 seconds.", kind: "number" },
  { key: "feedback_seconds", label: "Feedback interval", name: "Feedback seconds", help: "How long it waits between looks for feedback on a pull request, in seconds.", kind: "number" },
];

export const SettingsFactory: FC<PageProps> = () => {
  const { data: overview, error } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  return (
    <Page title="Factory">
      {error && !overview && (
        <p role="alert" className="text-sm text-red-400">
          {couldNot("read the factory settings", error)}
        </p>
      )}
      {!overview && !error && <p className="text-sm text-neutral-500">Loading…</p>}
      {overview && <Form saved={overview.settings} />}
    </Page>
  );
};

function Form({ saved: overview }: { saved: FactorySettings }) {
  const client = useQueryClient();
  const id = useId();
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [known, setKnown] = useState({ model: overview.model === HIDDEN ? "" : overview.model, effort: overview.effort === HIDDEN ? "" : overview.effort });
  const [seen, setSeen] = useState({ model: overview.model, effort: overview.effort });
  if (overview.model !== seen.model || overview.effort !== seen.effort) {
    setSeen({ model: overview.model, effort: overview.effort });
    setKnown({ model: overview.model === HIDDEN ? known.model : overview.model, effort: overview.effort === HIDDEN ? known.effort : overview.effort });
  }
  const saved: FactorySettings = { ...overview, model: overview.model === HIDDEN ? known.model : overview.model, effort: overview.effort === HIDDEN ? known.effort : overview.effort };

  const now = texts(saved);
  const draft = useReviewDraft(now, (a, b) => diff(a, b, defs), (key, value) => diff(now, { ...now, [key]: value }, defs).length === 0);
  const { values } = draft;
  const changes = diff(now, values, defs);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = <K extends keyof Texts>(key: K, value: Texts[K]) => {
    setRefusals((r) => r.filter((x) => x.key !== key));
    draft.set({ [key]: value } as Partial<Texts>);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const next: FactorySettings = {
      paused: values.paused,
      model: values.model.trim(),
      effort: values.effort.trim(),
      max_runs: num(values.max_runs),
      max_gates: num(values.max_gates),
      poll_seconds: num(values.poll_seconds),
      feedback_seconds: num(values.feedback_seconds),
    };
    const refuse = (found: Refusal[]) => {
      setRefusals(found);
      return found;
    };
    const wrong = checkSettings(next);
    if (wrong !== null) {
      const def = defs.find((d) => d.key === wrong.key);
      return refuse([{ key: wrong.key, message: `${def?.label ?? wrong.key} ${wrong.rest}` }]);
    }
    const sent = Object.keys(draft.edits) as (keyof Texts)[];
    const settle = draft.send(sent);
    try {
      const answer = await saveFactorySettings(next);
      const settings = { ...answer, model: answer.model === HIDDEN ? next.model : answer.model, effort: answer.effort === HIDDEN ? next.effort : answer.effort };
      setKnown({ model: settings.model, effort: settings.effort });
      client.setQueryData<FactoryOverview>(factoryKey, (old) => old && { ...old, settings });
      const answered = texts(settings);
      settle(Object.fromEntries(sent.map((key) => [key, answered[key]])) as Partial<Texts>);
      void client.invalidateQueries({ queryKey: factoryKey });
      return refuse([]);
    } catch (e) {
      settle({});
      return refuse([{ message: e instanceof Error ? e.message : "The settings were not saved." }]);
    }
  };

  return (
    <>
      <div>
        {defs.map((def) => {
          const key = def.key;
          const control = `${id}-${key}`;
          const name = def.name !== undefined && def.name !== def.label ? { "aria-label": def.name } : {};
          const note = refusals.find((r) => r.key === key);
          const isStale = stale.includes(key);
          const shown = def.show ? def.show(now[key]) : now[key];
          return (
            <Row
              key={key}
              label={def.label}
              help={def.help}
              htmlFor={control}
              changed={changes.some((c) => c.key === key)}
              stale={isStale}
              note={
                (note || isStale) && (
                  <p className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>
                    {note ? note.message : `This changed elsewhere, to ${String(shown)}, since you edited it.`}
                  </p>
                )
              }
            >
              {def.kind === "switch" ? (
                <input id={control} type="checkbox" checked={values.paused} onChange={(e) => set("paused", e.target.checked)} {...name} />
              ) : def.kind === "number" ? (
                <input id={control} type="number" inputMode="numeric" value={values[key] as string} onChange={(e) => set(key, e.target.value)} className={field} {...name} />
              ) : (
                <input id={control} autoComplete="off" spellCheck={false} value={values[key] as string} onChange={(e) => set(key, e.target.value)} className={`${field} font-mono`} {...name} />
              )}
            </Row>
          );
        })}
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}
