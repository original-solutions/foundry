import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useRef, useState } from "react";
import { refusedField, type MachineHeld } from "./api";
import { MachineCliUpdates, useCliRows } from "./CliUpdates";
import type { MachineView } from "./fleet";
import { readSpot, useLanding } from "./landing";
import { MachineGateway } from "./MachineGateway";
import { MachineKept } from "./MachineKept";
import { limitsText, pauseMachine, removeMachine, renameMachine, sendLimits, sessionsPaused } from "./machineApi";
import { limitFields, limitKeys, limitTexts, savedTexts } from "./machineLimits";
import { button, dangerButton, field, Modal, primaryButton } from "./Modal";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { Locked } from "./SettingsFactory";
import { Page, Row, Section, type PageProps } from "./SettingsRow";
import { machinePauseCopy, spotOn } from "./settingSpots";
import { Switch } from "./Switch";
import { install, rowSays, useInstalls } from "./UpdateChecklist";

export function SettingsMachine({ state, machines, here, machineId }: PageProps & { machineId: string }) {
  const machine = machines.find((m) => m.id === machineId);
  const root = useRef<HTMLDivElement>(null);
  const spot = useLanding(root, machineId, (hash) => readSpot(hash) ?? spotOn("machine")(hash));
  if (!machine)
    return (
      <Page title={machineId} intro={`No machine ${machineId} in this fleet`}>
        <Link to="/settings/$category" params={{ category: "machines" }} className="inline-block text-sm text-sky-300 hover:underline">
          Settings → Machines
        </Link>
      </Page>
    );
  return (
    <Page title={machine.name} intro={`${machine.name}'s name and limits are fleet settings. Its logins and keys are kept on ${machine.name} itself.`}>
      <div key={machine.id} ref={root} className="flex flex-col gap-8">
        <Pause machine={machine} seq={state.settings.seq} access={settingAccess("pause", actingCoordinator(machines, here), state.protocols, state.protocol)} />
        <Update machine={machine} machines={machines} held={state.held} here={here} />
        <Shared machine={machine} />
        <MachineGateway machine={machine} held={state.held[machine.id]} capabilities={state.capabilities} here={here} />
        <MachineKept machine={machine} held={state.held[machine.id]} capabilities={state.capabilities} here={here} login={spot?.login} />
        {machine.listed && here !== undefined && machine.id !== here && <Remove machine={machine} />}
      </div>
    </Page>
  );
}

function Pause({ machine, seq, access }: { machine: MachineView; seq: number; access: Access }) {
  const id = useId();
  const saved = machine.paused === true;
  const [pressed, setPressed] = useState<boolean>();
  const [sent, setSent] = useState<{ value: boolean; seq: number }>();
  const [error, setError] = useState<string>();
  const shown = pressed ?? (sent?.seq === seq ? sent.value : saved);
  const press = async (paused: boolean) => {
    setPressed(paused);
    setError(undefined);
    try {
      await pauseMachine({ id: machine.id, paused });
      setSent({ value: paused, seq });
    } catch (e) {
      setError(e instanceof Error ? e.message : "Pause was not saved.");
    } finally {
      setPressed(undefined);
    }
  };
  return (
    <Section id={id} title="New work" className="pb-[0.5px]">
      <Row
        label={machinePauseCopy.label}
        help={machinePauseCopy.help(machine.name)}
        land="pause"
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
            <Switch id={`${id}-pause`} label={machinePauseCopy.label} checked={!shown} disabled={pressed !== undefined || !access.editable || !machine.listed} onChange={(taking) => void press(!taking)} />
            <span className={`inline-flex items-center gap-1.5 text-sm font-medium ${shown ? "text-(--set-warn)" : "text-(--set-text)"}`}>
              {!shown && <span aria-hidden className="size-1.5 rounded-full bg-(--set-ok)" />}
              {shown ? "Paused" : "Taking work"}
            </span>
          </span>
        </Locked>
      </Row>
    </Section>
  );
}

function Update({ machine, machines, held, here }: { machine: MachineView; machines: MachineView[]; held: Record<string, MachineHeld>; here: string | undefined }) {
  const id = useId();
  const installs = useInstalls(machines, here);
  const clis = useCliRows([machine], held);
  const tag = machine.sample?.update_ready ?? undefined;
  if (!tag && clis.length === 0) return null;

  return (
    <Section id={id} title="Update" land="update">
      {tag && <Release machine={machine} here={here} tag={tag} installs={installs} />}
      {clis.length > 0 && <MachineCliUpdates machine={machine} held={held} />}
    </Section>
  );
}

function Release({ machine, here, tag, installs: { calls, held } }: { machine: MachineView; here: string | undefined; tag: string; installs: ReturnType<typeof useInstalls> }) {
  const sent = calls[machine.id];
  const call = sent?.call;
  const going = sent?.tag === tag && (call?.kind === "queued" || call?.kind === "out" || (call?.kind === "answered" && call.status === 202));
  const says = sent?.tag === tag && rowSays(sent, machine);

  return (
    <>
      <p className="mt-1 text-sm text-neutral-200">{tag} is ready</p>
      {machine.id === here && (
        <p className="mt-1 text-xs text-amber-300">This machine serves this page: it restarts to install the release, and the page reconnects once it is back. Its terminals keep running.</p>
      )}
      {says && <p className={`mt-1 text-xs ${says.tone}`}>{says.text}</p>}
      {held && !going && <p className="mt-1 text-xs text-amber-300">{held}</p>}
      {!held && !going && (
        <button type="button" className={`${primaryButton} mt-2`} disabled={here === undefined} onClick={() => void install([{ id: machine.id, name: machine.name, tag }], here, false)}>
          Install
        </button>
      )}
    </>
  );
}

function texts(machine: MachineView) {
  return { name: machine.name, ...limitTexts(machine.limits) };
}
type Texts = ReturnType<typeof texts>;
type Key = keyof Texts;

const blankIsNone = (v: string) => (v.trim() === "" ? "none" : v.trim());
const defs: (Field<Texts> & { help: string; attrs?: { step: number | string } })[] = [
  { key: "name", label: "Name", help: "How every machine shows it.", show: (v) => v.trim() },
  ...limitFields.map((f) => ({ key: f.key, label: f.label, help: f.help, show: blankIsNone, numeric: true as const, attrs: { step: f.step } })),
];


const asNumber = (text: string) => (text.trim() === "" ? null : Number(text));

const without = <T extends object>(from: T, keys: readonly (keyof T)[]): T => {
  const out = { ...from };
  for (const key of keys) delete out[key];
  return out;
};

function Shared({ machine }: { machine: MachineView }) {
  const id = useId();
  const [sentOut, setSentOut] = useState<Partial<Record<Key, { value: string; was: string }>>>({});
  const [refusals, setRefusals] = useState<Refusal[]>([]);

  const saved = texts(machine);
  const landed = (Object.keys(sentOut) as Key[]).filter((key) => sentOut[key]!.was !== saved[key]);
  if (landed.length > 0) setSentOut((s) => without(s, landed));
  const now: Texts = { ...saved };
  for (const key of Object.keys(sentOut) as Key[]) if (!landed.includes(key)) now[key] = sentOut[key]!.value;

  const draft = useReviewDraft(now, (a, b) => diff(a, b, defs));
  const { values, moved } = draft;
  const blank = (t: Texts) => limitKeys.every((k) => t[k].trim() === "");
  const clearing = blank(values) && !blank(now);
  const fieldChanges = diff(now, { ...values, name: values.name.trim() }, defs);
  const changes = clearing
    ? [...fieldChanges.filter((c) => c.key === "name"), { key: "limits", label: "Limits", before: machine.limits ? limitsText(machine.limits) : "", after: "none" }]
    : fieldChanges;
  const staleFields = fieldChanges.map((c) => c.key).filter((key) => moved.has(key));
  const stale = clearing ? [...staleFields.filter((k) => k === "name"), ...(limitKeys.some((k) => moved.has(k)) ? ["limits"] : [])] : staleFields;
  useLeaveGuard(changes.length > 0);

  const listed = machine.listed;
  const set = (patch: Partial<Texts>) => {
    const keys = Object.keys(patch) as Key[];
    setRefusals((r) => r.filter((x) => x.key === undefined || !(keys as string[]).includes(x.key) && !(x.key === "limits" && keys.some((k) => k !== "name"))));
    draft.set(patch);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const name = values.name.trim();
    const renaming = changes.some((c) => c.key === "name");
    const limiting = changes.some((c) => c.key !== "name");
    const limitKey = changes.find((c) => c.key !== "name")?.key;
    const sends: Promise<{ keys: readonly Key[]; error?: Refusal }>[] = [];
    const answer = (keys: readonly Key[], key: string | undefined, sent: Promise<void>) =>
      sent.then(
        () => ({ keys }),
        (e: unknown) => ({ keys, error: { key: refusedField(e, keys) ?? key, message: e instanceof Error ? e.message : "The change was not saved." } }),
      );
    if (renaming) sends.push(answer(["name"], "name", renameMachine({ id: machine.id, name })));
    if (limiting) {
      const action = clearing
        ? ("clear" as const)
        : { fields: { max_sessions: asNumber(values.max_sessions), max_load_per_core: asNumber(values.max_load_per_core), min_free_disk_gb: asNumber(values.min_free_disk_gb) } };
      sends.push(answer(limitKeys, limitKey, sendLimits({ id: machine.id, action })));
    }
    const out: Key[] = [...(renaming ? (["name"] as const) : []), ...(limiting ? limitKeys : [])];
    const settle = draft.send(out);
    const results = await Promise.all(sends);
    const done = results.filter((r) => !r.error).flatMap((r) => r.keys);
    const sentValues: Texts = { ...values, ...savedTexts(values), name };
    setSentOut((s) => ({ ...s, ...Object.fromEntries(done.map((key) => [key, { value: sentValues[key], was: saved[key] }])) }));
    settle(Object.fromEntries(done.map((key) => [key, sentValues[key]])) as Partial<Texts>);
    const found = results.flatMap((r) => (r.error ? [r.error] : []));
    setRefusals(found);
    return found;
  };

  return (
    <Section id={id} title="In the shared settings">
      {!listed && <p className="mt-1 text-xs text-neutral-500">The fleet's machine list does not hold this machine yet, so its name and limits cannot be set.</p>}
      {sessionsPaused(machine.limits) && (
        <p className="mt-1 text-xs text-amber-300">
          <span className="mr-1.5 rounded-full bg-amber-400/10 px-2 py-px text-[11px] font-medium">Paused (Max sessions 0)</span>
          Placement starts no new runs, review-gate rounds, Director sessions or rulings here, but every project's gates still come. To keep gates off too, turn off Take new work. To resume, set Max sessions back to what it was, or clear the limits.
        </p>
      )}
      <div className="mt-2">
        {defs.map((def) => {
          const key = def.key;
          const control = `${id}-${key}`;
          const refusal = refusals.find((r) => r.key === key || (r.key === "limits" && key !== "name"));
          const isStale = stale.includes(key) || (clearing && key !== "name" && stale.includes("limits"));
          return (
            <Row
              key={key}
              label={def.label}
              help={def.help}
              htmlFor={control}
              changed={changes.some((c) => c.key === key || (c.key === "limits" && key !== "name"))}
              stale={isStale}
              note={
                (refusal || isStale) && (
                  <p className={`mt-1 text-xs ${refusal ? "text-red-400" : "text-amber-300"}`}>
                    {refusal ? refusal.message : `This changed elsewhere, to ${blankIsNone(now[key])}, since you edited it.`}
                  </p>
                )
              }
            >
              {def.numeric ? (
                <input
                  id={control}
                  data-land={key}
                  type="number"
                  inputMode="decimal"
                  {...def.attrs}
                  placeholder={values[key].trim() === "" ? "No limit" : undefined}
                  disabled={!listed}
                  value={values[key]}
                  onChange={(e) => set({ [key]: e.target.value })}
                  className={field}
                />
              ) : (
                <input id={control} autoComplete="off" spellCheck={false} disabled={!listed} value={values[key]} onChange={(e) => set({ [key]: e.target.value })} className={field} />
              )}
            </Row>
          );
        })}
      </div>
      <div className="mt-3 flex justify-end">
        <button type="button" className={button} disabled={!listed || blank(values)} onClick={() => set(limitTexts(undefined))}>
          Clear limits
        </button>
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </Section>
  );
}

function Remove({ machine }: { machine: MachineView }) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const remove = useMutation({ mutationFn: removeMachine, onSuccess: () => setOpen(false) });
  const change = (next: boolean) => {
    remove.reset();
    setOpen(next);
  };
  return (
    <Section id={id} title="Remove from the fleet">
      <div className="mt-2">
        <Modal
          open={open}
          onOpenChange={change}
          trigger="Remove from fleet"
          title={`Remove ${machine.name}`}
          description={`${machine.name} will be cut off from every machine and cannot join again under its current identity. Its workspaces stay on its disk.`}
        >
          <div className="mt-3 flex flex-col gap-2">
            {remove.isError && (
              <p role="alert" className="text-xs text-red-400">
                {remove.error.message}
              </p>
            )}
            <div className="flex justify-end gap-2">
              <button type="button" className={button} onClick={() => change(false)}>
                Cancel
              </button>
              <button type="button" className={dangerButton} disabled={remove.isPending} onClick={() => remove.mutate(machine.id)}>
                Remove from fleet
              </button>
            </div>
          </div>
        </Modal>
      </div>
    </Section>
  );
}
