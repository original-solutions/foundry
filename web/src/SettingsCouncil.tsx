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
import type { AgentHeldModel, AgentModel, CouncilLens, CouncilSeat, CouncilSettings, SeatAgent } from "./generated/wire";
import { useLanding } from "./landing";
import { button, field, fieldLook } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { diff, type Change, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { CHOOSE_MODEL, CodexControl, DefaultHelp, Locked, OfferedSelect, UseDefault } from "./SettingsFactory";
import {
  councilLenses,
  councilParts,
  councilSeats,
  councilShown,
  councilTexts,
  FACTORYS,
  lensNamed,
  onSeat,
  seatAgent,
  seatAgents,
  seatFields,
  seatLabels,
  seatsChooseAgent,
  spotOn,
  type CouncilPart,
  type CouncilTexts,
  type SeatRow,
} from "./settingSpots";
import { Page, Row, Section, type PageProps } from "./SettingsRow";

type SeatSent = Omit<CouncilSeat, "codex" | "agent"> & { codex?: AgentModel | null; agent?: SeatAgent | null };
type AgentPart = Exclude<CouncilPart, "model" | "effort">;

type SeatShown = Omit<SeatRow, "seat">;
type Body = Record<string, SeatSent> | { seats: ({ lens: CouncilLens } & SeatSent)[] };

const lensChoices = (lens: CouncilLens) => (councilLenses.some((l) => l.lens === lens) ? councilLenses : [lensNamed(lens), ...councilLenses]);

const lensOrder = (seats: { lens: CouncilLens }[]) => seats.map((s) => s.lens).join();

const seatTexts = (council: CouncilSettings): CouncilTexts => ({ ...councilTexts(council), ...Object.fromEntries(councilSeats(council).map(({ id, lens }) => [`${id}_lens`, lens])) });

const blank = (key: string) => (key.endsWith("_agent") ? "claude" : undefined);

const ADDED = /^seats_(\d+)_lens$/;
const place = (key: string) => Number(ADDED.exec(key)?.[1] ?? -1);

function seatsShown(values: CouncilTexts, saved: SeatRow[]): SeatShown[] {
  const kept = saved.map(({ id }) => `${id}_lens`);
  const added = Object.keys(values)
    .filter((key) => ADDED.test(key) && !kept.includes(key))
    .sort((a, b) => place(a) - place(b));
  const seats = [...kept, ...added].flatMap((key) => {
    const lens = values[key] as CouncilLens | undefined;
    return lens ? [{ id: key.slice(0, -"_lens".length), lens }] : [];
  });
  const labels = seatLabels(seats.map((s) => s.lens));
  return seats.map((s, i) => ({ ...s, label: labels[i]! }));
}

function seatChanges(now: CouncilTexts, values: CouncilTexts, saved: SeatRow[], shown: SeatShown[]): Change[] {
  const added = shown.filter((s) => !saved.some((row) => row.id === s.id));
  return [...saved, ...added].flatMap((row) => {
    const key = `${row.id}_lens`;
    const seat = shown.find((s) => s.id === row.id);
    if (!seat) return [{ key, label: `${row.label} seat`, before: "listed", after: "removed" }];
    const fields = seatFields(seat).filter((f) => f.part === "model" || f.part === "effort" || onSeat(values, f));
    return [
      ...(now[key] ? diff(now, values, [{ key, label: `${seat.label} lens`, show: (v) => lensNamed(v as CouncilLens).label }]) : [{ key, label: `${seat.label} seat`, before: "not listed", after: "added" }]),
      ...fields.flatMap((f) => diff(now, values, [{ ...f, show: (v) => councilShown(f.part, v) }])),
    ];
  });
}

const HALF = {
  codex: "Choose a Codex model and an effort for this seat.",
  grok: "Choose a Grok model and an effort for this seat.",
  antigravity: "Choose an Antigravity model for this seat.",
};

const refusable = (values: CouncilTexts, sent: { id: string; name: string }[]): Record<string, string> =>
  Object.fromEntries(
    sent.flatMap(({ id, name }) => {
      const agent = seatAgent(values, id);
      return [
        ...["lens", ...councilParts.map((p) => p.part)].map((part) => [`${name}_${part}`, `${id}_${part}`]),
        [`${name}_codex`, `${id}_codex_model`],
        [`${name}_agent_model`, agent === "claude" ? `${id}_agent` : `${id}_${agent}_model`],
        [`${name}_agent_effort`, agent === "codex" || agent === "grok" ? `${id}_${agent}_effort` : `${id}_agent`],
      ];
    }),
  );

const seatCodex = (values: CouncilTexts, id: string): CodexTexts => ({
  agent: values[`${id}_agent`] === "codex" ? "codex" : "claude",
  codex_model: values[`${id}_codex_model`] ?? "",
  codex_effort: values[`${id}_codex_effort`] ?? "",
});

const halfOf = (values: CouncilTexts, id: string): { key: string; message: string } | undefined => {
  const agent = seatAgent(values, id);
  if (agent === "claude") return undefined;
  const parts: Record<typeof agent, () => AgentPart | undefined> = {
    codex: () => codexMissing(seatCodex(values, id)),
    grok: () => (!values[`${id}_grok_model`]?.trim() ? "grok_model" : !values[`${id}_grok_effort`] ? "grok_effort" : undefined),
    antigravity: () => (!values[`${id}_antigravity_model`]?.trim() ? "antigravity_model" : undefined),
  };
  const missing = parts[agent]();
  return missing && { key: `${id}_${missing}`, message: HALF[agent] };
};

const agentOf = (values: CouncilTexts, edits: CouncilTexts, id: string, held: CouncilSeat | undefined): Pick<SeatSent, "codex" | "agent"> => {
  const agent = seatAgent(values, id);
  const chosen = `${id}_agent` in edits;
  if (agent === "grok") return { agent: { provider: agent, model: (values[`${id}_grok_model`] ?? "").trim(), effort: values[`${id}_grok_effort`] } };
  const named = held?.agent;
  if (agent === "antigravity") {
    const model = (values[`${id}_antigravity_model`] ?? "").trim();
    const effort = named?.provider === agent && named.model === model ? named.effort : undefined;
    return { agent: { provider: agent, model, ...(effort && { effort }) } };
  }
  if (agent === "claude" && chosen && named && named.provider !== "codex") return { agent: null };
  return codexSent(CODEX_OPEN.seats, seatCodex(values, id), chosen);
};

const seatOf = (values: CouncilTexts, edits: CouncilTexts, id: string, held: CouncilSeat | undefined): SeatSent => {
  const model = values[`${id}_model`];
  const effort = values[`${id}_effort`];
  return { ...(model && { model }), ...(effort && { effort }), ...agentOf(values, edits, id, held) };
};

const shutAgent = (values: CouncilTexts, edits: CouncilTexts, id: string, held: CouncilSeat | undefined): Pick<SeatSent, "codex" | "agent"> =>
  seatAgent(values, id) === "claude" && !(`${id}_agent` in edits) ? { codex: held?.codex, agent: held?.agent } : {};

function wholeValue(values: CouncilTexts, edits: CouncilTexts, saved: SeatRow[], shown: SeatShown[], asList: boolean): Body {
  const seats = shown.map(({ id, lens }) => {
    const held = saved.find((row) => row.id === id)?.seat;
    return { id, lens, sent: seatOf(values, edits, id, held), shut: shutAgent(values, edits, id, held) };
  });
  if (asList) return { seats: seats.map(({ lens, sent, shut }) => ({ lens, ...shut, ...sent })) };
  return Object.fromEntries(seats.map(({ id, sent }) => [id, sent]));
}

const NONE: CouncilSettings = {};

const fallback = (value: string | undefined) => (value ? `${FACTORYS} (${value})` : FACTORYS);

async function saveCouncil(council: Body): Promise<CouncilSettings> {
  const { status, json } = await post("/api/council/settings", council);
  if (status !== 200) throw refused(status, json);
  return (json as unknown as CouncilSaved).settings;
}

export const SettingsCouncil: FC<PageProps> = ({ state, machines, here }) => {
  const seq = state.settings.seq;
  const access = settingAccess("council", actingCoordinator(machines, here), state.protocols, state.protocol);
  const [answered, setAnswered] = useState<{ seq: number; settings: CouncilSettings }>();
  const saved = answered && answered.seq === seq ? answered.settings : (state.settings.council ?? NONE);
  const { data: overview } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "council", spotOn("council"));
  return (
    <Page title="Council" intro="Read-only sessions review each pull request on their own, one per seat, and must all agree. A seat with no model or effort of its own uses Settings → Factory's.">
      <div ref={root}>
        <Form saved={saved} access={access} models={reportedModels("codex", state.held, machines)} antigravityModels={reportedModels("antigravity", state.held, machines).map((m) => m.model)} factoryModel={overview?.settings.model || undefined} factoryEffort={overview?.settings.effort || undefined} onSaved={(settings) => setAnswered({ seq, settings })} />
      </div>
    </Page>
  );
};

function Form({ saved, access, models, antigravityModels, factoryModel, factoryEffort, onSaved }: { saved: CouncilSettings; access: Access; models: Required<AgentHeldModel>[]; antigravityModels: string[]; factoryModel?: string; factoryEffort?: string; onSaved: (settings: CouncilSettings) => void }) {
  const id = useId();
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [from, setFrom] = useState(saved);
  const [seen, setSeen] = useState(saved);
  const [listing, setListing] = useState(false);
  const addButton = useRef<HTMLButtonElement>(null);
  const rows = councilSeats(from);
  const now = seatTexts(from);
  const same = (key: string, value: string | undefined) => (value ?? blank(key)) === (now[key] ?? blank(key));
  const draft = useReviewDraft<CouncilTexts>(now, (a, b) => Object.keys({ ...a, ...b }).flatMap((key) => diff(a, b, [{ key, label: key }])), same);
  const { values } = draft;
  const elsewhere = lensOrder(rows) !== lensOrder(councilSeats(saved));
  if (from !== saved && (!elsewhere || Object.keys(draft.edits).length === 0)) {
    setFrom(saved);
    setSeen(saved);
  }
  const replaced = elsewhere && !listing;
  const shown = seatsShown(values, rows);
  const changes = seatChanges(now, values, rows, shown);
  const unseen = replaced && JSON.stringify(seen) !== JSON.stringify(saved);
  const stale = changes.map((c) => c.key).filter((key) => unseen || draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const edit = (patch: CouncilTexts, touched: (key: string) => boolean) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => !x.key || !touched(x.key)));
    draft.set(Object.fromEntries(Object.entries(patch).map(([key, value]) => [key, value || undefined])));
  };

  const set = (key: string, value: string | undefined) => edit({ [key]: value }, (k) => k === key);

  const setAgent = (id: string, patch: Partial<Record<AgentPart, string>>) => {
    const mine = councilParts.filter((p) => p.part !== "model" && p.part !== "effort").map((p) => `${id}_${p.part}`);
    edit(Object.fromEntries(Object.entries(patch).map(([part, value]) => [`${id}_${part}`, value])), (key) => mine.includes(key));
  };

  const add = () => set(`seats_${Math.max(rows.length - 1, ...Object.keys(values).map(place)) + 1}_lens`, "correctness");

  const remove = (id: string) => {
    const parts = councilParts.map((p) => `${id}_${p.part}`);
    edit({ ...Object.fromEntries(parts.map((key) => [key, now[key]])), [`${id}_lens`]: undefined }, (key) => key.startsWith(`${id}_`));
    addButton.current?.focus();
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const half = shown.flatMap(({ id }) => halfOf(values, id) ?? []);
    if (half.length > 0) {
      setRefusals(half);
      return [...new Set(half.map((h) => h.message))].map((message) => ({ message }));
    }
    const moving = lensOrder(shown) !== lensOrder(rows) || shown.some((s, i) => s.id !== rows[i]!.id);
    const asList = moving || replaced || !!from.seats?.length;
    const sent = Object.keys(draft.edits);
    const settle = draft.send(sent);
    setListing(moving || replaced);
    try {
      const answer = await saveCouncil(wholeValue(values, draft.edits, rows, shown, asList));
      const landed = seatTexts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])));
      onSaved(answer);
      setRefusals([]);
      return [];
    } catch (e) {
      settle({});
      const fields = refusable(
        values,
        shown.map(({ id }, i) => ({ id, name: asList ? `seats_${i}` : id })),
      );
      const named = refusedField(e, Object.keys(fields));
      const found = [{ key: named && fields[named], message: e instanceof Error ? e.message : "The council settings were not saved." }];
      setRefusals(found);
      return found;
    } finally {
      setListing(false);
    }
  };

  const mark = (key: string, show: (value: string | undefined) => string) => {
    const note = refusals.find((r) => r.key === key);
    const isStale = stale.includes(key);
    return {
      changed: changes.some((c) => c.key === key),
      stale: isStale,
      note: (note || (isStale && !unseen)) && <p className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>{note ? note.message : `This changed elsewhere, to ${show(now[key]) || "empty"}, since you edited it.`}</p>,
    };
  };

  const oneVendor = shown.length > 1 && new Set(shown.map(({ id }) => seatAgent(values, id))).size === 1;

  const unchecked = councilLenses.filter(({ lens }) => !shown.some((s) => s.lens === lens));

  const look = () => {
    setSeen(saved);
    draft.look();
  };

  const agentRow = (seat: string, part: AgentPart, label: string, help: ReactNode, control: (id: string) => ReactNode) => {
    const key = `${seat}_${part}`;
    return (
      <Row label={label} land={key} htmlFor={`${id}-${key}`} help={help} {...mark(key, (v) => councilShown(part, v))}>
        <Locked access={access}>{control(`${id}-${key}`)}</Locked>
      </Row>
    );
  };

  const codexRow = (seat: string, part: "codex_model" | "codex_effort", label: string, help: ReactNode) =>
    agentRow(seat, part, label, help, (control) => <CodexControl part={part} id={control} values={seatCodex(values, seat)} models={models} onChange={(patch) => setAgent(seat, patch)} />);

  const modelRow = (seat: string, part: "grok_model" | "antigravity_model", label: string, help: ReactNode, offered: string[] = []) =>
    agentRow(seat, part, label, help, (control) => {
      const value = values[`${seat}_${part}`] ?? "";
      const pick = (model: string) => setAgent(seat, { [part]: model });
      if (offered.length > 0) return <OfferedSelect id={control} value={value} offered={offered} unset={CHOOSE_MODEL} onPick={pick} />;
      return <input id={control} autoComplete="off" spellCheck={false} value={value} onChange={(e) => pick(e.target.value)} className={`${field} font-mono`} />;
    });

  return (
    <>
      {oneVendor && <p className="mb-4 text-[13px] text-amber-300">One vendor: these seats can share blind spots.</p>}
      {unchecked.map(({ lens, label }) => (
        <p key={lens} className="mb-4 text-[13px] text-amber-300">
          No seat checks {label.toLowerCase()}. The factory will not merge on its own.
        </p>
      ))}
      {replaced && <p className="mb-4 text-[13px] text-amber-300">The list of seats changed elsewhere since you edited it. Save replaces it with this one; Discard shows it.</p>}
      <fieldset disabled={listing} className="m-0 min-w-0 border-0 p-0">
        {shown.map(({ id: seat, lens, label }) => {
          const agent = seatAgent(values, seat);
          const lensKey = `${seat}_lens`;
          const modelKey = `${seat}_model`;
          const effortKey = `${seat}_effort`;
          const modelControl = `${id}-${modelKey}`;
          const effortControl = `${id}-${effortKey}`;
          const ownModel = values[modelKey];
          const ownEffort = values[effortKey];
          const modelLabel = `${label} model`;
          const effortLabel = `${label} effort`;
          return (
            <Section
              key={seat}
              title={label}
              sub={lensNamed(lens).help}
              className="mb-6"
              action={
                <button type="button" aria-label={`Remove seat ${label}`} disabled={!access.editable || shown.length === 1} onClick={() => remove(seat)} className={button}>
                  Remove seat
                </button>
              }
            >
              <Row label="Lens" htmlFor={`${id}-${lensKey}`} help="What this seat looks for." {...mark(lensKey, (v) => (v ? lensNamed(v as CouncilLens).label : ""))}>
                <Locked access={access}>
                  <select id={`${id}-${lensKey}`} value={lens} onChange={(e) => set(lensKey, e.target.value)} className={field}>
                    {lensChoices(lens).map((l) => (
                      <option key={l.lens} value={l.lens}>
                        {l.label}
                      </option>
                    ))}
                  </select>
                </Locked>
              </Row>
              {seatsChooseAgent() &&
                agentRow(seat, "agent", "Agent", "The agent this seat reviews on.", (control) => (
                  <select id={control} value={agent} onChange={(e) => setAgent(seat, { agent: e.target.value })} className={field}>
                    {seatAgents().map((a) => (
                      <option key={a} value={a}>
                        {providerLabel(a)}
                      </option>
                    ))}
                  </select>
                ))}
              {agent === "codex" && (
                <>
                  {codexRow(seat, "codex_model", "Codex model", "The model this seat reviews with on Codex.")}
                  {codexRow(seat, "codex_effort", "Codex effort", "The effort this seat reviews at on Codex.")}
                </>
              )}
              {agent === "grok" && (
                <>
                  {modelRow(seat, "grok_model", "Grok model", "The model this seat reviews with on Grok.")}
                  {agentRow(seat, "grok_effort", "Grok effort", "The effort this seat reviews at on Grok.", (control) => (
                    <EffortPicker
                      id={control}
                      disabled={!access.editable}
                      value={values[`${seat}_grok_effort`] ?? ""}
                      unset="Choose an effort"
                      onChange={(effort) => setAgent(seat, { grok_effort: effort })}
                      className={`mt-1 w-full rounded ${fieldLook} py-1 font-mono text-sm focus-within:border-neutral-400`}
                    />
                  ))}
                </>
              )}
              {agent === "antigravity" && modelRow(seat, "antigravity_model", "Antigravity model", "The model this seat reviews with on Antigravity.", antigravityModels)}
              {agent === "claude" && (
                <>
                  <Row
                    label="Model"
                    land={modelKey}
                    htmlFor={modelControl}
                    help={<DefaultHelp help="The model this seat reviews with." value={factoryModel ? `${FACTORYS} model, ${factoryModel}` : `${FACTORYS} model`} />}
                    {...mark(modelKey, (v) => councilShown("model", v))}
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
                    {...mark(effortKey, (v) => councilShown("effort", v))}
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
        <button ref={addButton} type="button" disabled={!access.editable} onClick={add} className={button}>
          Add seat
        </button>
      </fieldset>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={look} />
    </>
  );
}
