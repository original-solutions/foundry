import { Link } from "@tanstack/react-router";
import { useId, useState } from "react";
import { refusedField } from "./api";
import { saveAway } from "./awayApi";
import { rankedMachines, type MachineView } from "./fleet";
import type { AwayKind, AwaySettings } from "./generated/wire";
import { button, inlineField } from "./Modal";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { browserZone } from "./scheduleApi";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { Locked } from "./SettingsFactory";
import { Row, Section, type PageProps } from "./SettingsRow";

type Values = Pick<AwaySettings, "digest_at" | "zone"> & Record<AwayKind, boolean>;
type Key = keyof Values;

const kindLabels: Record<AwayKind, string> = {
  session_waiting: "Session waiting for you",
  session_stuck: "Session stuck",
  session_failed: "Session failed",
  run_stuck: "Run stuck",
  run_needs_info: "Run needs info",
  scheduled_over_limit: "Scheduled session over its limit",
};

const kinds = Object.keys(kindLabels) as AwayKind[];

const scheduledOnly: ReadonlySet<AwayKind> = new Set<AwayKind>(["session_waiting", "session_stuck", "session_failed"]);

const DIGEST = "Morning digest at";

const words = (value: Values[Key]) => (typeof value === "boolean" ? (value ? "on" : "off") : value || "not set");

const fields: Field<Values>[] = [{ key: "digest_at", label: DIGEST, show: words }, { key: "zone", label: "Zone", show: words }, ...kinds.map((kind) => ({ key: kind, label: kindLabels[kind], show: words }))];

const refusable = ["digest_at", "zone", "notify"];

const valuesOf = ({ digest_at, zone, notify }: AwaySettings): Values => ({ digest_at, zone, ...(Object.fromEntries(kinds.map((kind) => [kind, notify.includes(kind)])) as Record<AwayKind, boolean>) });

const wholeValue = (values: Values): AwaySettings => ({ digest_at: values.digest_at, zone: values.zone, notify: kinds.filter((kind) => values[kind]) });

const neverSaved = (): AwaySettings => ({ digest_at: "07:30", zone: browserZone(), notify: kinds });

const refusalKey = (key: Key) => (key === "digest_at" || key === "zone" ? key : "notify");

const webhookWords = (holds: boolean | undefined) => (holds === undefined ? "unknown" : holds ? "holds the webhook" : "no webhook");

export function SettingsAway({ state, machines, here, holds }: PageProps & { holds: (machine: string) => boolean | undefined }) {
  const seq = state.settings.seq;
  const access = settingAccess("away", actingCoordinator(machines, here), state.protocols, state.protocol);
  const [answered, setAnswered] = useState<{ seq: number; settings: AwaySettings }>();
  const saved = answered && answered.seq === seq ? answered.settings : state.settings.away;
  return (
    <Section title="When nobody is watching" sub="For every machine and browser." className="mt-8">
      <Form saved={saved ?? neverSaved()} off={state.synced && !saved} access={access} onSaved={(settings) => setAnswered({ seq, settings })} />
      <Machines machines={rankedMachines(machines)} holds={holds} />
    </Section>
  );
}

function Machines({ machines, holds }: { machines: MachineView[]; holds: (machine: string) => boolean | undefined }) {
  return (
    <ul aria-label="Webhook on each machine" className="flex flex-col gap-1 py-3.5 pl-3 text-[13px]">
      {machines.map((m) => (
        <li key={m.id} className="break-words">
          <Link to="/settings/machines/$machine" params={{ machine: m.id }} className="text-sky-300 hover:underline">
            {m.name}: {webhookWords(holds(m.id))}
          </Link>
        </li>
      ))}
    </ul>
  );
}

function Form({ saved, off, access, onSaved }: { saved: AwaySettings; off: boolean; access: Access; onSaved: (settings: AwaySettings) => void }) {
  const id = useId();
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [turning, setTurning] = useState(false);
  const now = valuesOf(saved);
  const draft = useReviewDraft(now, (a, b) => diff(a, b, fields), (key, value) => diff(now, { ...now, [key]: value }, fields).length === 0);
  const { values } = draft;
  const changes = diff(now, values, fields);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = (key: Key, value: string | boolean) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== refusalKey(key)));
    draft.set({ [key]: value } as Partial<Values>);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const sent = Object.keys(draft.edits) as Key[];
    const settle = draft.send(sent);
    try {
      const answer = await saveAway(wholeValue(values));
      const landed = valuesOf(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])) as Partial<Values>);
      onSaved(answer);
      setRefusals([]);
      return [];
    } catch (e) {
      settle({});
      const found = [{ key: refusedField(e, refusable), message: e instanceof Error ? e.message : "The notification settings were not saved." }];
      setRefusals(found);
      return found;
    }
  };

  const turnOn = async () => {
    if (!access.editable) return;
    setTurning(true);
    await save();
    setTurning(false);
  };

  const mark = (keys: Key[]) => {
    const notes = refusals.filter((r) => keys.some((key) => refusalKey(key) === r.key));
    const moved = fields.filter((f) => keys.includes(f.key) && stale.includes(f.key));
    return {
      changed: changes.some((c) => keys.some((key) => key === c.key)),
      stale: moved.length > 0,
      note: (
        <>
          {notes.map((note) => (
            <p key={note.key} className="mt-1 text-xs text-red-400">
              {note.message}
            </p>
          ))}
          {moved.map((f) => (
            <p key={f.key} className="mt-1 text-xs text-amber-300">
              {keys.length > 1 && `${f.label}: `}This changed elsewhere, to {words(now[f.key])}, since you edited it.
            </p>
          ))}
        </>
      ),
    };
  };

  return (
    <>
      <Locked access={access}>
        {off && (
          <div className="flex flex-wrap items-center gap-2 py-3.5 pl-3 text-[13px]">
            <p>Nothing is sent to a webhook until you turn this on.</p>
            {changes.length === 0 && (
              <button type="button" onClick={() => void turnOn()} disabled={turning} className={button}>
                Turn on
              </button>
            )}
            {changes.length === 0 &&
              refusals
                .filter((r) => r.key === undefined)
                .map((r) => (
                  <p key={r.message} role="alert" className="basis-full text-xs text-red-400">
                    {r.message}
                  </p>
                ))}
          </div>
        )}
        <Row label={DIGEST} htmlFor={`${id}-digest`} {...mark(["digest_at", "zone"])}>
          <div className="flex flex-wrap gap-2">
            <input id={`${id}-digest`} type="time" value={values.digest_at} onChange={(e) => set("digest_at", e.target.value)} className={inlineField} />
            <input aria-label="Zone" value={values.zone} spellCheck={false} onChange={(e) => set("zone", e.target.value)} className={`${inlineField} min-w-0 flex-1 basis-40`} />
          </div>
        </Row>
        <Row label="Send to the webhook" {...mark(kinds)}>
          <div role="group" aria-label="Send to the webhook" className="flex flex-col gap-2">
            {kinds.map((kind) => (
              <div key={kind}>
                <label className="flex items-center gap-2 text-[13px]">
                  <input type="checkbox" checked={values[kind]} aria-describedby={scheduledOnly.has(kind) ? `${id}-${kind}` : undefined} onChange={(e) => set(kind, e.target.checked)} className="accent-(--set-accent)" />
                  {kindLabels[kind]}
                </label>
                {scheduledOnly.has(kind) && (
                  <p id={`${id}-${kind}`} className="pl-[21px] text-[12px] leading-[17px] text-(--set-dim)">
                    Scheduled sessions only.
                  </p>
                )}
              </div>
            ))}
          </div>
        </Row>
      </Locked>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}
