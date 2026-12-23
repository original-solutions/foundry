import { useQuery } from "@tanstack/react-query";
import { useId, useRef, useState, type FC, type ReactNode } from "react";
import { ChevronIcon } from "./accountIcons";
import { factoryOverview, post, refused, refusedField } from "./api";
import { EffortPicker } from "./EffortPicker";
import { factoryKey } from "./factory";
import { CODEX_KEYS, codexMissing, codexModels, codexSent, type CodexTexts } from "./factoryFields";
import type { CouncilSaved } from "./generated/rest";
import { CODEX_OPEN } from "./generated/limits";
import type { AgentHeldModel, AgentModel, CouncilSeat, CouncilSettings } from "./generated/wire";
import { useLanding } from "./landing";
import { field, fieldLook } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { CodexControl, DefaultHelp, Locked, UseDefault } from "./SettingsFactory";
import { councilLenses, councilShown, councilTexts, everyCouncilField, FACTORYS, spotOn, type CouncilKey, type CouncilTexts } from "./settingSpots";
import { Page, Row, Section, type PageProps } from "./SettingsRow";

type Lens = (typeof councilLenses)[number]["lens"];
type SeatSent = Omit<CouncilSeat, "codex"> & { codex?: AgentModel | null };

const fields: Field<CouncilTexts>[] = everyCouncilField.map((f) => ({ key: f.key, label: f.label, show: (v) => councilShown(f.part, v) }));

const refusable: Record<string, CouncilKey> = {
  ...Object.fromEntries(everyCouncilField.map((f) => [f.key, f.key])),
  ...Object.fromEntries(councilLenses.map(({ lens }) => [`${lens}_codex`, `${lens}_codex_model`])),
};

const seatCodex = (values: CouncilTexts, lens: Lens): CodexTexts => ({
  agent: values[`${lens}_agent`] === "codex" ? "codex" : "claude",
  codex_model: values[`${lens}_codex_model`] ?? "",
  codex_effort: values[`${lens}_codex_effort`] ?? "",
});

const seatOf = (values: CouncilTexts, edits: Partial<CouncilTexts>, lens: Lens): SeatSent => {
  const model = values[`${lens}_model`];
  const effort = values[`${lens}_effort`];
  return { ...(model && { model }), ...(effort && { effort }), ...codexSent(CODEX_OPEN.seats, seatCodex(values, lens), `${lens}_agent` in edits) };
};

const wholeValue = (values: CouncilTexts, edits: Partial<CouncilTexts>): Record<Lens, SeatSent> => ({
  correctness: seatOf(values, edits, "correctness"),
  shipping_risk: seatOf(values, edits, "shipping_risk"),
  intent: seatOf(values, edits, "intent"),
});

const fallback = (value: string | undefined) => (value ? `${FACTORYS} (${value})` : FACTORYS);

async function saveCouncil(council: Record<Lens, SeatSent>): Promise<CouncilSettings> {
  const { status, json } = await post("/api/council/settings", council);
  if (status !== 200) throw refused(status, json);
  return (json as unknown as CouncilSaved).settings;
}

export const SettingsCouncil: FC<PageProps> = ({ state, machines, here }) => {
  const seq = state.settings.seq;
  const access = settingAccess("council", actingCoordinator(machines, here), state.protocols, state.protocol);
  const [answered, setAnswered] = useState<{ seq: number; settings: CouncilSettings }>();
  const saved = answered && answered.seq === seq ? answered.settings : (state.settings.council ?? {});
  const { data: overview } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "council", spotOn("council"));
  return (
    <Page title="Council" intro="Three read-only sessions review each pull request on their own, one per lens, and must all agree. A seat with no model or effort of its own uses Settings → Factory's.">
      <div ref={root}>
        <Form saved={saved} access={access} models={codexModels(state.held, machines)} factoryModel={overview?.settings.model || undefined} factoryEffort={overview?.settings.effort || undefined} onSaved={(settings) => setAnswered({ seq, settings })} />
      </div>
    </Page>
  );
};

function Form({ saved, access, models, factoryModel, factoryEffort, onSaved }: { saved: CouncilSettings; access: Access; models: Required<AgentHeldModel>[]; factoryModel?: string; factoryEffort?: string; onSaved: (settings: CouncilSettings) => void }) {
  const id = useId();
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const now = councilTexts(saved);
  const draft = useReviewDraft(now, (a, b) => diff(a, b, fields), (key, value) => diff(now, { ...now, [key]: value }, fields).length === 0);
  const { values } = draft;
  const changes = diff(now, values, fields).filter(({ key }) => !councilLenses.some(({ lens }) => key.startsWith(`${lens}_codex_`) && values[`${lens}_agent`] !== "codex"));
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = (key: CouncilKey, value: string | undefined) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== key));
    draft.set({ [key]: value || undefined } as Partial<CouncilTexts>);
  };

  const setCodex = (lens: Lens, patch: Partial<CodexTexts>) => {
    if (!access.editable) return;
    const mine: (string | undefined)[] = CODEX_KEYS.map((part) => `${lens}_${part}`);
    setRefusals((r) => r.filter((x) => !mine.includes(x.key)));
    draft.set(Object.fromEntries(Object.entries(patch).map(([part, value]) => [`${lens}_${part}`, value || undefined])) as Partial<CouncilTexts>);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const half = councilLenses.flatMap(({ lens }) => {
      const missing = CODEX_OPEN.seats ? codexMissing(seatCodex(values, lens)) : undefined;
      return missing ? [{ key: `${lens}_${missing}`, message: "Choose a Codex model and an effort for this seat." }] : [];
    });
    if (half.length > 0) {
      setRefusals(half);
      return half;
    }
    const sent = Object.keys(draft.edits) as CouncilKey[];
    const settle = draft.send(sent);
    try {
      const answer = await saveCouncil(wholeValue(values, draft.edits));
      const landed = councilTexts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])) as Partial<CouncilTexts>);
      onSaved(answer);
      setRefusals([]);
      return [];
    } catch (e) {
      settle({});
      const named = refusedField(e, Object.keys(refusable));
      const found = [{ key: named && refusable[named], message: e instanceof Error ? e.message : "The council settings were not saved." }];
      setRefusals(found);
      return found;
    }
  };

  const mark = (key: CouncilKey) => {
    const note = refusals.find((r) => r.key === key);
    const isStale = stale.includes(key);
    return {
      changed: changes.some((c) => c.key === key),
      stale: isStale,
      note: (note || isStale) && <p className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>{note ? note.message : `This changed elsewhere, to ${fields.find((f) => f.key === key)!.show!(now[key]) || "empty"}, since you edited it.`}</p>,
    };
  };

  const oneVendor = !CODEX_OPEN.seats || councilLenses.every(({ lens }) => values[`${lens}_agent`] === values.correctness_agent);

  const codexRow = (lens: Lens, part: keyof CodexTexts, label: string, help: ReactNode) => {
    const key = `${lens}_${part}` as const;
    return (
      <Row label={label} land={key} htmlFor={`${id}-${key}`} help={help} {...mark(key)}>
        <Locked access={access}>
          <CodexControl part={part} id={`${id}-${key}`} values={seatCodex(values, lens)} models={models} onChange={(patch) => setCodex(lens, patch)} />
        </Locked>
      </Row>
    );
  };

  return (
    <>
      {oneVendor && <p className="mb-4 text-[13px] text-amber-300">One vendor: these seats can share blind spots.</p>}
      {councilLenses.map((lens) => {
        const onCodex = CODEX_OPEN.seats && values[`${lens.lens}_agent`] === "codex";
        const modelKey = `${lens.lens}_model` as const;
        const effortKey = `${lens.lens}_effort` as const;
        const modelControl = `${id}-${modelKey}`;
        const effortControl = `${id}-${effortKey}`;
        const ownModel = values[modelKey];
        const ownEffort = values[effortKey];
        const modelLabel = fields.find((f) => f.key === modelKey)!.label;
        const effortLabel = fields.find((f) => f.key === effortKey)!.label;
        return (
          <Section key={lens.lens} title={lens.label} sub={lens.help} className="mb-6">
            {CODEX_OPEN.seats && codexRow(lens.lens, "agent", "Agent", "The agent this seat reviews on.")}
            {onCodex ? (
              <>
                {codexRow(lens.lens, "codex_model", "Codex model", "The model this seat reviews with on Codex.")}
                {codexRow(lens.lens, "codex_effort", "Codex effort", "The effort this seat reviews at on Codex.")}
              </>
            ) : (
              <>
                <Row
                  label="Model"
                  land={modelKey}
                  htmlFor={modelControl}
                  help={<DefaultHelp help="The model this seat reviews with." value={factoryModel ? `${FACTORYS} model, ${factoryModel}` : `${FACTORYS} model`} />}
                  {...mark(modelKey)}
                >
                  <Locked access={access}>
                    <ModelPicker
                      model={ownModel ?? factoryModel ?? ""}
                      onModel={(model) => set(modelKey, model)}
                      disabled={!access.editable}
                      trigger={() => (
                        <button type="button" id={modelControl} className={`${field} flex items-center gap-2 text-left font-mono`}>
                          <span className="min-w-0 flex-1 truncate">{ownModel ?? fallback(factoryModel)}</span>
                          <ChevronIcon className="shrink-0 text-(--set-muted)" />
                        </button>
                      )}
                    />
                    {ownModel && <UseDefault label={modelLabel} onUse={() => set(modelKey, undefined)} />}
                  </Locked>
                </Row>
                <Row
                  label="Effort"
                  land={effortKey}
                  htmlFor={effortControl}
                  help={<DefaultHelp help="The effort this seat reviews at." value={factoryEffort ? `${FACTORYS} effort, ${factoryEffort}` : `${FACTORYS} effort`} />}
                  {...mark(effortKey)}
                >
                  <Locked access={access}>
                    <EffortPicker
                      id={effortControl}
                      disabled={!access.editable}
                      value={ownEffort ?? ""}
                      unset={fallback(factoryEffort)}
                      onChange={(effort) => set(effortKey, effort)}
                      className={`mt-1 w-full rounded ${fieldLook} py-1 font-mono text-sm focus-within:border-neutral-400`}
                    />
                    {ownEffort && <UseDefault label={effortLabel} onUse={() => set(effortKey, undefined)} />}
                  </Locked>
                </Row>
              </>
            )}
          </Section>
        );
      })}
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}
