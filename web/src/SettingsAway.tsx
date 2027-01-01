import { Link } from "@tanstack/react-router";
import { useId, useState, type ReactNode } from "react";
import { refusedField } from "./api";
import { saveAway } from "./awayApi";
import { rankedMachines, type MachineView } from "./fleet";
import type { AwayKind, AwaySettings } from "./generated/wire";
import { button } from "./Modal";
import { diff, type Field } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useWholeFormDraft } from "./ReviewBar";
import { browserZone } from "./scheduleApi";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { BrowserPage, phoneCard, useWide, wideButton } from "./SettingsBrowserParts";
import { Locked } from "./SettingsFactory";
import { changeMark, type PageProps } from "./SettingsRow";
import { PowerSwitch } from "./Switch";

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

type Held = boolean | undefined;

const webhookWords = (held: Held) => (held === undefined ? "Unknown" : held ? "Set" : "Not set");

const webhookOrder = (held: Held) => (held === undefined ? 1 : held ? 2 : 0);

const SHOWN = 2;

const shortLabels: Partial<Record<AwayKind, string>> = { scheduled_over_limit: "Over the time limit" };

const wideCard = "min-[720px]:rounded-[10px] min-[720px]:bg-(--set-card) min-[720px]:outline min-[720px]:-outline-offset-[0.5px] min-[720px]:outline-(--set-border)";

const cardTitle = "text-[17px] leading-[normal] font-normal text-(--set-text) max-[720px]:px-0.5 min-[720px]:font-semibold";

const cardSub = "text-[14px] leading-[19px] text-(--set-muted) min-[720px]:text-[13px] min-[720px]:leading-[normal] min-[720px]:font-medium";

const cardList = `min-[720px]:mx-6 min-[720px]:mb-5 min-[720px]:border-b min-[720px]:border-(--set-border) ${phoneCard}`;

const cardRow = "flex items-center justify-between gap-4 border-t border-(--set-border) max-[720px]:ml-[15px] max-[720px]:min-h-[54px] max-[720px]:pr-[15px] max-[720px]:first:border-t-0 min-[720px]:min-h-[69px] min-[720px]:pt-3 min-[720px]:pb-3.5";

const rowName = "text-[15px] leading-[normal] font-normal break-words text-(--set-text) min-[720px]:font-semibold";

const rowNote = "text-[13px] leading-[normal] text-(--set-muted)";

const awayField =
  "h-[49px] w-full min-w-0 rounded-[9px] border border-(--set-border) bg-(--set-card) px-[13px] text-[15px] font-medium text-(--set-text) focus-visible:outline-2 focus-visible:outline-(--set-accent) disabled:opacity-60 min-[720px]:h-[41px] min-[720px]:rounded-md min-[720px]:bg-(--set-bg) min-[720px]:px-[11px] min-[720px]:pb-0.5 min-[720px]:text-[14px]";

export function SettingsAway({ state, machines, here, holds }: PageProps & { holds: (machine: string) => boolean | undefined }) {
  const seq = state.settings.seq;
  const access = settingAccess("away", actingCoordinator(machines, here), state.protocols, state.protocol);
  const [answered, setAnswered] = useState<{ seq: number; settings: AwaySettings }>();
  const saved = answered && answered.seq === seq ? answered.settings : state.settings.away;
  const wide = useWide();
  return (
    <BrowserPage
      title="When nobody is watching"
      look="away"
      intro={
        wide ? (
          <>
            <span aria-hidden="true" className="whitespace-pre">
              {"Notifications / "}
            </span>
            <span>These choices apply to every machine and browser.</span>
          </>
        ) : (
          "These choices apply to all machines and browsers."
        )
      }
      action={
        wide && (
          <Link to="/settings/$category" params={{ category: "browser" }} className={`${wideButton} mt-2.5 mr-0.5 w-[208px]`}>
            {"This browser →"}
          </Link>
        )
      }
    >
      <Form saved={saved ?? neverSaved()} off={state.synced && !saved} access={access} onSaved={(settings) => setAnswered({ seq, settings })}>
        <Destinations machines={rankedMachines(machines)} holds={holds} />
      </Form>
    </BrowserPage>
  );
}

function Destinations({ machines, holds }: { machines: MachineView[]; holds: (machine: string) => Held }) {
  const id = useId();
  const wide = useWide();
  const [open, setOpen] = useState(false);
  const first = machines.find((m) => m.acting) ?? machines[0];
  const ordered = [...machines].sort((a, b) => Number(b === first) - Number(a === first) || webhookOrder(holds(a.id)) - webhookOrder(holds(b.id)));
  const rest = ordered.slice(SHOWN);
  const count = (held: Held, words: string) => {
    const of = rest.filter((m) => holds(m.id) === held).length;
    return of ? [`${of} ${words}`] : [];
  };
  const summary = [...count(false, wide ? "without a webhook" : "not set"), ...count(undefined, "unknown"), ...count(true, "set")].join(" · ");
  return (
    <section aria-labelledby={`${id}-title`} className={wideCard}>
      <header className="flex flex-col gap-1.5 max-[720px]:mb-[13px] min-[720px]:min-h-[83px] min-[720px]:px-6 min-[720px]:pt-[21px] min-[720px]:pb-3">
        <h3 id={`${id}-title`} className={cardTitle}>
          {wide ? "Webhook destinations" : "Destinations"}
        </h3>
        <p className={`${cardSub} max-[720px]:sr-only`}>Set the URL on the machine that sends the alert.</p>
      </header>
      <ul aria-label="Webhook on each machine" className={cardList}>
        {ordered.slice(0, SHOWN).map((m) => (
          <Destination key={m.id} machine={m} held={holds(m.id)} wide={wide} />
        ))}
        {rest.length > 0 && (
          <li className={cardRow}>
            <div className="flex min-w-0 flex-col gap-[7px] min-[720px]:gap-1.5 min-[720px]:pb-px">
              <span className={rowName}>Other machines</span>
              {wide && <span className={rowNote}>{summary}</span>}
            </div>
            <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={wide ? `${wideButton} w-[180px]` : `flex min-h-[54px] items-center gap-2 text-right text-[14px] ${rest.some((m) => holds(m.id) === false) ? "text-(--set-accent-text)" : "text-(--set-muted)"}`}>
              {wide ? (
                "Machines →"
              ) : (
                <>
                  <span className="sr-only">Machines</span>
                  <span>{summary}</span>
                  <Chevron open={open} />
                </>
              )}
            </button>
          </li>
        )}
        {open && rest.map((m) => <Destination key={m.id} machine={m} held={holds(m.id)} wide={wide} />)}
      </ul>
    </section>
  );
}

function Chevron({ open = false }: { open?: boolean }) {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" className={`size-4 shrink-0 ${open ? "rotate-90" : ""}`}>
      <path d="m6 4 4 4-4 4" />
    </svg>
  );
}

function Destination({ machine, held, wide }: { machine: MachineView; held: Held; wide: boolean }) {
  const words = webhookWords(held);
  const sets = held === false;
  return (
    <li className={cardRow}>
      <div className="flex min-w-0 flex-col gap-[7px] min-[720px]:gap-1.5 min-[720px]:pb-px">
        <span className={rowName}>{machine.name}</span>
        {(wide || sets) && <span className={`${rowNote} max-[720px]:sr-only`}>{words}</span>}
      </div>
      <Link
        to="/settings/machines/$machine"
        params={{ machine: machine.id }}
        aria-label={sets ? `Set webhook on ${machine.name}` : `Manage ${machine.name}`}
        className={wide ? `${wideButton} w-[180px]` : `flex min-h-[54px] shrink-0 items-center gap-2 text-[14px] ${sets ? "text-(--set-accent-text)" : "text-(--set-muted)"}`}
      >
        {wide ? (
          sets ? "Set webhook →" : "Manage"
        ) : sets ? (
          <>
            <span>Set webhook</span>
            <Chevron />
          </>
        ) : (
          <span>{words}</span>
        )}
      </Link>
    </li>
  );
}

function Form({ saved, off, access, onSaved, children }: { saved: AwaySettings; off: boolean; access: Access; onSaved: (settings: AwaySettings) => void; children: ReactNode }) {
  const id = useId();
  const wide = useWide();
  const [turning, setTurning] = useState(false);
  const now = valuesOf(saved);
  const draft = useWholeFormDraft(now, (a, b) => diff(a, b, fields), (key, value) => diff(now, { ...now, [key]: value }, fields).length === 0);
  const { values, refusals, setRefusals } = draft;
  const changes = diff(now, values, fields);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = (key: Key, value: string | boolean) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== refusalKey(key)));
    draft.set({ [key]: value } as Partial<Values>);
  };

  const save = () =>
    draft.submit({
      request: () => saveAway(wholeValue(values)),
      read: valuesOf,
      onSaved,
      refusedKey: (e) => refusedField(e, refusable),
      unsaved: "The notification settings were not saved.",
    });

  const turnOn = async () => {
    if (!access.editable) return;
    setTurning(true);
    await save();
    setTurning(false);
  };

  const mark = (keys: Key[]) => {
    const notes = refusals.filter((r) => keys.some((key) => refusalKey(key) === r.key));
    const moved = fields.filter((f) => keys.includes(f.key) && stale.includes(f.key));
    const { className, attributes } = changeMark({ changed: changes.some((c) => keys.some((key) => key === c.key)), stale: moved.length > 0 });
    return {
      attributes,
      bar: <span aria-hidden="true" className={`pointer-events-none absolute inset-y-2.5 left-0 max-[720px]:-left-2.5 ${className}`} />,
      note: notes.length + moved.length > 0 && (
        <div className="min-[720px]:px-6 min-[720px]:pb-4">
          {notes.map((note) => (
            <p key={note.key} className="mt-1 text-xs text-(--set-err)">
              {note.message}
            </p>
          ))}
          {moved.map((f) => (
            <p key={f.key} className="mt-1 text-xs text-(--set-warn)">
              {keys.length > 1 && `${f.label}: `}This changed elsewhere, to {words(now[f.key])}, since you edited it.
            </p>
          ))}
        </div>
      ),
    };
  };
  const digest = mark(["digest_at", "zone"]);
  const webhook = mark(kinds);

  return (
    <>
      <div className="grid items-start gap-x-[22px] gap-y-[30px] min-[720px]:gap-y-8 min-[1200px]:grid-cols-[minmax(0,594fr)_minmax(0,484fr)] [&>fieldset]:contents [&>p]:order-first [&>p]:col-span-full">
        <Locked access={access}>
          {off && (
            <div className="col-span-full flex flex-wrap items-center gap-2 text-[13px]">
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
                    <p key={r.message} role="alert" className="basis-full text-xs text-(--set-err)">
                      {r.message}
                    </p>
                  ))}
            </div>
          )}
          <div role="group" aria-labelledby={`${id}-digest-title`} {...digest.attributes} className={`relative col-span-full ${wideCard}`}>
            {digest.bar}
            <div className="flex flex-wrap justify-between gap-x-6 gap-y-3 min-[720px]:pr-[23px] min-[720px]:pl-6 min-[720px]:pt-[30px] min-[720px]:pb-12">
              <div className="flex min-w-0 flex-col gap-1.5">
                <h3 id={`${id}-digest-title`} className={cardTitle}>
                  Morning digest
                </h3>
                <p className={`${cardSub} max-[720px]:sr-only`}>Send a summary to each configured webhook.</p>
              </div>
              <div className="flex w-full gap-4 max-[720px]:flex-col min-[720px]:mt-px min-[720px]:w-[533px] min-[720px]:gap-[22px]">
                <div className="flex flex-col gap-[7px] min-[720px]:w-[166px] min-[720px]:shrink-0 min-[720px]:gap-2">
                  <label htmlFor={`${id}-digest`} className={`${rowNote} max-[720px]:px-0.5 min-[720px]:font-medium`}>
                    Send at
                  </label>
                  <input
                    id={`${id}-digest`}
                    type="time"
                    value={values.digest_at}
                    onChange={(e) => set("digest_at", e.target.value)}
                    className={`${awayField} [&::-webkit-calendar-picker-indicator]:opacity-0 hover:[&::-webkit-calendar-picker-indicator]:opacity-60 focus:[&::-webkit-calendar-picker-indicator]:opacity-60 dark:[color-scheme:dark] [&::-webkit-datetime-edit]:p-0 [&::-webkit-datetime-edit-fields-wrapper]:p-0 [&::-webkit-datetime-edit-hour-field]:p-0 [&::-webkit-datetime-edit-minute-field]:p-0`}
                  />
                </div>
                <div className="flex min-w-0 flex-1 flex-col gap-[7px] min-[720px]:gap-2">
                  <label htmlFor={`${id}-zone`} className={`${rowNote} max-[720px]:px-0.5 min-[720px]:font-medium`}>
                    Zone
                  </label>
                  <input id={`${id}-zone`} value={values.zone} spellCheck={false} onChange={(e) => set("zone", e.target.value)} className={awayField} />
                </div>
              </div>
            </div>
            {digest.note}
          </div>
          <div {...webhook.attributes} className={`relative min-w-0 ${wideCard}`}>
            {webhook.bar}
            <header className="flex flex-col gap-[13px] max-[720px]:mb-[13px] min-[720px]:min-h-[83px] min-[720px]:gap-1.5 min-[720px]:px-6 min-[720px]:pt-[21px] min-[720px]:pb-3">
              <h3 className={cardTitle}>Send to the webhook</h3>
              <p className={`${cardSub} max-[720px]:min-h-[38px] max-[720px]:px-0.5`}>{wide ? "Session notifications apply to scheduled sessions only." : "Session alerts apply to scheduled sessions only."}</p>
            </header>
            <div role="group" aria-label="Send to the webhook" className={cardList}>
              {kinds.map((kind) => {
                const short = wide ? undefined : shortLabels[kind];
                return (
                  <div key={kind} className={cardRow}>
                    <div className="flex min-w-0 flex-col gap-[7px] min-[720px]:gap-1.5 min-[720px]:pb-px">
                      <label htmlFor={`${id}-${kind}`} className={rowName}>
                        {short && <span aria-hidden="true">{short}</span>}
                        {short ? <span className="sr-only">{kindLabels[kind]}</span> : kindLabels[kind]}
                      </label>
                      <p id={`${id}-${kind}-scope`} className={`${rowNote} max-[720px]:sr-only`}>
                        {scheduledOnly.has(kind) ? "Scheduled sessions" : "All projects"}
                      </p>
                    </div>
                    <PowerSwitch id={`${id}-${kind}`} role="checkbox" size="large" checked={values[kind]} describedBy={`${id}-${kind}-scope`} onChange={(on) => set(kind, on)} />
                  </div>
                );
              })}
            </div>
            {webhook.note}
          </div>
        </Locked>
        {children}
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={draft.discard} stale={stale} onLook={draft.look} access={access} />
    </>
  );
}
