import { useQuery } from "@tanstack/react-query";
import { useId, useRef, useState, type FC, type ReactNode } from "react";
import { ChevronIcon } from "./accountIcons";
import { providerLabel } from "./accounts";
import { factoryOverview, post, refused, refusedField } from "./api";
import { EffortPicker } from "./EffortPicker";
import { factoryKey } from "./factory";
import { codexMissing, codexSent, reportedModels, type CodexTexts } from "./factoryFields";
import type { CouncilSaved } from "./generated/rest";
import { CODEX_OPEN } from "./generated/limits";
import type { AgentHeldModel, AgentModel, CouncilSeat, CouncilSettings, SeatAgent } from "./generated/wire";
import { useLanding } from "./landing";
import { field, fieldLook } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { CHOOSE_MODEL, CodexControl, DefaultHelp, Locked, OfferedSelect, UseDefault } from "./SettingsFactory";
import { councilLenses, councilShown, councilTexts, everyCouncilField, FACTORYS, onSeat, seatAgent, seatAgents, seatsChooseAgent, spotOn, type CouncilKey, type CouncilPart, type CouncilTexts } from "./settingSpots";
import { Page, Row, Section, type PageProps } from "./SettingsRow";

type Lens = (typeof councilLenses)[number]["lens"];
type SeatSent = Omit<CouncilSeat, "codex" | "agent"> & { codex?: AgentModel | null; agent?: SeatAgent | null };
type AgentPart = Exclude<CouncilPart, "model" | "effort">;

const fields = everyCouncilField.map((f) => ({ ...f, show: (v: string | undefined) => councilShown(f.part, v) }) satisfies Field<CouncilTexts>);

const HALF = {
  codex: "Choose a Codex model and an effort for this seat.",
  grok: "Choose a Grok model and an effort for this seat.",
  antigravity: "Choose an Antigravity model for this seat.",
};

const refusable = (values: CouncilTexts): Record<string, CouncilKey> => ({
  ...Object.fromEntries(everyCouncilField.map((f) => [f.key, f.key])),
  ...Object.fromEntries(
    councilLenses.flatMap(({ lens }) => {
      const agent = seatAgent(values, lens);
      return [
        [`${lens}_codex`, `${lens}_codex_model`],
        [`${lens}_agent_model`, agent === "claude" ? `${lens}_agent` : `${lens}_${agent}_model`],
        [`${lens}_agent_effort`, agent === "codex" || agent === "grok" ? `${lens}_${agent}_effort` : `${lens}_agent`],
      ];
    }),
  ),
});

const seatCodex = (values: CouncilTexts, lens: Lens): CodexTexts => ({
  agent: values[`${lens}_agent`] === "codex" ? "codex" : "claude",
  codex_model: values[`${lens}_codex_model`] ?? "",
  codex_effort: values[`${lens}_codex_effort`] ?? "",
});

const halfOf = (values: CouncilTexts, lens: Lens): { key: CouncilKey; message: string } | undefined => {
  const agent = seatAgent(values, lens);
  if (agent === "claude") return undefined;
  const parts: Record<typeof agent, () => AgentPart | undefined> = {
    codex: () => codexMissing(seatCodex(values, lens)),
    grok: () => (!values[`${lens}_grok_model`]?.trim() ? "grok_model" : !values[`${lens}_grok_effort`] ? "grok_effort" : undefined),
    antigravity: () => (!values[`${lens}_antigravity_model`]?.trim() ? "antigravity_model" : undefined),
  };
  const missing = parts[agent]();
  return missing && { key: `${lens}_${missing}`, message: HALF[agent] };
};

const agentOf = (values: CouncilTexts, edits: Partial<CouncilTexts>, saved: CouncilSettings, lens: Lens): Pick<SeatSent, "codex" | "agent"> => {
  const agent = seatAgent(values, lens);
  const chosen = `${lens}_agent` in edits;
  if (agent === "grok") return { agent: { provider: agent, model: (values[`${lens}_grok_model`] ?? "").trim(), effort: values[`${lens}_grok_effort`] } };
  const held = saved[lens]?.agent;
  if (agent === "antigravity") {
    const model = (values[`${lens}_antigravity_model`] ?? "").trim();
    const effort = held?.provider === agent && held.model === model ? held.effort : undefined;
    return { agent: { provider: agent, model, ...(effort && { effort }) } };
  }
  if (agent === "claude" && chosen && held && held.provider !== "codex") return { agent: null };
  return codexSent(CODEX_OPEN.seats, seatCodex(values, lens), chosen);
};

const seatOf = (values: CouncilTexts, edits: Partial<CouncilTexts>, saved: CouncilSettings, lens: Lens): SeatSent => {
  const model = values[`${lens}_model`];
  const effort = values[`${lens}_effort`];
  return { ...(model && { model }), ...(effort && { effort }), ...agentOf(values, edits, saved, lens) };
};

const wholeValue = (values: CouncilTexts, edits: Partial<CouncilTexts>, saved: CouncilSettings): Record<Lens, SeatSent> => ({
  correctness: seatOf(values, edits, saved, "correctness"),
  shipping_risk: seatOf(values, edits, saved, "shipping_risk"),
  intent: seatOf(values, edits, saved, "intent"),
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
        <Form saved={saved} access={access} models={reportedModels("codex", state.held, machines)} antigravityModels={reportedModels("antigravity", state.held, machines).map((m) => m.model)} factoryModel={overview?.settings.model || undefined} factoryEffort={overview?.settings.effort || undefined} onSaved={(settings) => setAnswered({ seq, settings })} />
      </div>
    </Page>
  );
};

function Form({ saved, access, models, antigravityModels, factoryModel, factoryEffort, onSaved }: { saved: CouncilSettings; access: Access; models: Required<AgentHeldModel>[]; antigravityModels: string[]; factoryModel?: string; factoryEffort?: string; onSaved: (settings: CouncilSettings) => void }) {
  const id = useId();
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const now = councilTexts(saved);
  const draft = useReviewDraft(now, (a, b) => diff(a, b, fields), (key, value) => diff(now, { ...now, [key]: value }, fields).length === 0);
  const { values } = draft;
  const changes = diff(now, values, fields.filter((f) => f.part === "model" || f.part === "effort" || onSeat(values, f)));
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = (key: CouncilKey, value: string | undefined) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== key));
    draft.set({ [key]: value || undefined } as Partial<CouncilTexts>);
  };

  const setAgent = (lens: Lens, patch: Partial<Record<AgentPart, string>>) => {
    if (!access.editable) return;
    const mine: (string | undefined)[] = everyCouncilField.filter((f) => f.lens === lens && f.part !== "model" && f.part !== "effort").map((f) => f.key);
    setRefusals((r) => r.filter((x) => !mine.includes(x.key)));
    draft.set(Object.fromEntries(Object.entries(patch).map(([part, value]) => [`${lens}_${part}`, value || undefined])) as Partial<CouncilTexts>);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const half = councilLenses.flatMap(({ lens }) => halfOf(values, lens) ?? []);
    if (half.length > 0) {
      setRefusals(half);
      return [...new Set(half.map((h) => h.message))].map((message) => ({ message }));
    }
    const sent = Object.keys(draft.edits) as CouncilKey[];
    const settle = draft.send(sent);
    try {
      const answer = await saveCouncil(wholeValue(values, draft.edits, saved));
      const landed = councilTexts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])) as Partial<CouncilTexts>);
      onSaved(answer);
      setRefusals([]);
      return [];
    } catch (e) {
      settle({});
      const rows = refusable(values);
      const named = refusedField(e, Object.keys(rows));
      const found = [{ key: named && rows[named], message: e instanceof Error ? e.message : "The council settings were not saved." }];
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
      note: (note || isStale) && <p className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>{note ? note.message : `This changed elsewhere, to ${fields.find((f) => f.key === key)!.show(now[key]) || "empty"}, since you edited it.`}</p>,
    };
  };

  const oneVendor = councilLenses.every(({ lens }) => seatAgent(values, lens) === seatAgent(values, "correctness"));

  const agentRow = (lens: Lens, part: AgentPart, label: string, help: ReactNode, control: (id: string) => ReactNode) => {
    const key = `${lens}_${part}` as const;
    return (
      <Row label={label} land={key} htmlFor={`${id}-${key}`} help={help} {...mark(key)}>
        <Locked access={access}>{control(`${id}-${key}`)}</Locked>
      </Row>
    );
  };

  const codexRow = (lens: Lens, part: "codex_model" | "codex_effort", label: string, help: ReactNode) =>
    agentRow(lens, part, label, help, (control) => <CodexControl part={part} id={control} values={seatCodex(values, lens)} models={models} onChange={(patch) => setAgent(lens, patch)} />);

  const modelRow = (lens: Lens, part: "grok_model" | "antigravity_model", label: string, help: ReactNode, offered: string[] = []) =>
    agentRow(lens, part, label, help, (control) => {
      const value = values[`${lens}_${part}`] ?? "";
      const pick = (model: string) => setAgent(lens, { [part]: model });
      if (offered.length > 0) return <OfferedSelect id={control} value={value} offered={offered} unset={CHOOSE_MODEL} onPick={pick} />;
      return <input id={control} autoComplete="off" spellCheck={false} value={value} onChange={(e) => pick(e.target.value)} className={`${field} font-mono`} />;
    });

  return (
    <>
      {oneVendor && <p className="mb-4 text-[13px] text-amber-300">One vendor: these seats can share blind spots.</p>}
      {councilLenses.map((lens) => {
        const agent = seatAgent(values, lens.lens);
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
            {seatsChooseAgent() &&
              agentRow(lens.lens, "agent", "Agent", "The agent this seat reviews on.", (control) => (
                <select id={control} value={agent} onChange={(e) => setAgent(lens.lens, { agent: e.target.value })} className={field}>
                  {seatAgents().map((a) => (
                    <option key={a} value={a}>
                      {providerLabel(a)}
                    </option>
                  ))}
                </select>
              ))}
            {agent === "codex" && (
              <>
                {codexRow(lens.lens, "codex_model", "Codex model", "The model this seat reviews with on Codex.")}
                {codexRow(lens.lens, "codex_effort", "Codex effort", "The effort this seat reviews at on Codex.")}
              </>
            )}
            {agent === "grok" && (
              <>
                {modelRow(lens.lens, "grok_model", "Grok model", "The model this seat reviews with on Grok.")}
                {agentRow(lens.lens, "grok_effort", "Grok effort", "The effort this seat reviews at on Grok.", (control) => (
                  <EffortPicker
                    id={control}
                    disabled={!access.editable}
                    value={values[`${lens.lens}_grok_effort`] ?? ""}
                    unset="Choose an effort"
                    onChange={(effort) => setAgent(lens.lens, { grok_effort: effort })}
                    className={`mt-1 w-full rounded ${fieldLook} py-1 font-mono text-sm focus-within:border-neutral-400`}
                  />
                ))}
              </>
            )}
            {agent === "antigravity" && modelRow(lens.lens, "antigravity_model", "Antigravity model", "The model this seat reviews with on Antigravity.", antigravityModels)}
            {agent === "claude" && (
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
