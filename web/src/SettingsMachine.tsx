import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useRef, useState, type ReactNode } from "react";
import { PencilIcon } from "./accountIcons";
import { refusedField, type MachineHeld, type MachineSample } from "./api";
import { MachineCliUpdates, useCliRows } from "./CliUpdates";
import { rankedMachines, type MachineView } from "./fleet";
import { readSpot, useLanding } from "./landing";
import { LimitStepper } from "./LimitStepper";
import { machineProviders, ordinal, standing } from "./machineFacts";
import { MachineKept } from "./MachineKept";
import { MachineNow } from "./MachineNow";
import { MachineProviders } from "./MachineProviders";
import { ArrowIcon, FollowMark, MachineRow } from "./MachineRow";
import { AccountsLink, MachinesPage } from "./MachinesHead";
import { limitNumbers, limitsText, pauseMachine, removeMachine, renameMachine, sendLimits, sessionsPaused } from "./machineApi";
import { limitFields, limitKeys, limitShown, limitSteps, limitTexts, savedTexts, type LimitField, type LimitKey } from "./machineLimits";
import { button, compactButton, dangerButton, fieldLook, Modal, primaryButton } from "./Modal";
import { ResetIcon, StackIcon } from "./overrideIcons";
import { plural } from "./labels";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { LockedReason, UseDefault } from "./SettingsFactory";
import { changeMark, Section, type PageProps } from "./SettingsRow";
import { machinePauseCopy, spotOn } from "./settingSpots";
import { BranchIcon } from "./SplitTasks";
import { Switch } from "./Switch";
import { install, rowSays, useInstalls } from "./UpdateChecklist";
import { useMachineOrder } from "./useMachineOrder";
import { useSamples } from "./useSamples";
import { useSentOut } from "./useSentOut";

const split = "@min-[60rem]:grid-cols-[minmax(17rem,round(29.4%,1px))_minmax(0,1fr)]";

export function SettingsMachine({ state, machines, here, machineId }: PageProps & { machineId: string }) {
  const machine = machines.find((m) => m.id === machineId);
  const root = useRef<HTMLDivElement>(null);
  const spot = useLanding(root, machineId, (hash) => readSpot(hash) ?? spotOn("machine")(hash));
  const sampleOf = useSamples(machines, state.records);
  if (!machine)
    return (
      <MachinesPage machines={machines}>
        <Crumbs name={machineId} />
        <p className="mt-5 text-[13px] text-(--set-muted)">{`No machine ${machineId} in this fleet`}</p>
      </MachinesPage>
    );
  const sample = sampleOf(machine.id);
  return (
    <MachinesPage machines={machines}>
      <Crumbs name={machine.name} />
      <div ref={root} className="@container mt-5">
        <div className={`grid overflow-hidden rounded-xl border border-(--set-border) bg-(--set-card) ${split}`}>
          <Others state={state} machines={machines} here={here} chosen={machine.id} />
          <div key={machine.id} className="@container min-w-0">
            <Limits
              machine={machine}
              position={rankedMachines(machines).findIndex((m) => m.id === machine.id) + 1}
              fleetLimits={state.settings.fleet_limits}
              sample={sample}
              pause={<Pause machine={machine} seq={state.settings.seq} access={settingAccess("pause", actingCoordinator(machines, here), state.protocols, state.protocol)} />}
            />
            <MachineProviders state={state} machine={machine} machines={machines} here={here} />
          </div>
        </div>
        <div key={machine.id}>
          <Update machine={machine} machines={machines} held={state.held} here={here} />
          <div className={`mt-6 grid gap-x-8 gap-y-8 ${split}`}>
            <MachineNow state={state} machine={machine} limits={machine.limits} running={sample?.sessions} />
            <div className="min-w-0">
              <MachineKept machine={machine} held={state.held[machine.id]} capabilities={state.capabilities} here={here} login={spot?.login} open={spot?.mark} />
              {machine.listed && here !== undefined && machine.id !== here && <Remove machine={machine} />}
            </div>
          </div>
        </div>
      </div>
    </MachinesPage>
  );
}

function Crumbs({ name }: { name: string }) {
  return (
    <div className="mt-8 flex items-center justify-between gap-4">
      <nav aria-label="Breadcrumb" className="flex min-w-0 items-center gap-3.5 text-[14px] leading-6">
        <Link to="/settings/$category" params={{ category: "machines" }} className="flex shrink-0 items-center gap-2.5 font-medium text-(--set-accent-text) hover:underline">
          <ArrowIcon className="rotate-180" />
          All machines
        </Link>
        <span aria-hidden className="text-(--set-text)">
          /
        </span>
        <span className="truncate font-flow-mono font-medium text-(--set-text)">{name}</span>
      </nav>
      <AccountsLink>AI accounts</AccountsLink>
    </div>
  );
}

function Others({ state, machines, here, chosen }: Pick<PageProps, "state" | "machines" | "here"> & { chosen: string }) {
  const { listed, count, reorder, error } = useMachineOrder(machines);
  const sampleOf = useSamples(machines, state.records);
  return (
    <div className="hidden border-r border-(--set-border) @min-[60rem]:block">
      <Link to="/settings/$category" params={{ category: "machines" }} className="flex h-[96px] flex-col justify-center border-b border-(--set-border) bg-(--set-raised) px-[18px] hover:brightness-[0.98]">
        <span className="flex items-center gap-2.5 text-[18px] leading-6 font-semibold text-(--set-text)">
          <StackIcon />
          All machines
        </span>
        <span className="mt-1.5 text-[13px] text-(--set-muted)">Return to fleet defaults</span>
      </Link>
      {error && (
        <p role="alert" className="px-4 py-2 text-[12px] text-(--set-err)">
          {error.message}
        </p>
      )}
      <ol aria-label="Coordinator order">
        {listed.map((machine, i) => (
          <MachineRow key={machine.id} machine={machine} position={i + 1} of={count} sample={sampleOf(machine.id)} providers={machineProviders(state, here, machine.id)} reorder={reorder} chosen={machine.id === chosen} />
        ))}
      </ol>
    </div>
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
    <div role="group" aria-label="New work" data-land="pause" aria-describedby={helpId("pause")} className="flex flex-col items-end gap-1">
      <span className="flex h-[34px] items-center gap-2.5 text-[13px] font-medium">
        <span className={shown ? "text-(--set-warn)" : "text-(--set-muted)"}>{shown ? "Paused" : "Taking work"}</span>
        <Switch id={`${id}-pause`} label={machinePauseCopy.label} checked={!shown} disabled={pressed !== undefined || !access.editable || !machine.listed} onChange={(taking) => void press(!taking)} />
      </span>
      <LockedReason reason={access.editable ? undefined : access.reason} />
      {error && (
        <p role="alert" className="text-[12px] text-(--set-err)">
          {error}
        </p>
      )}
    </div>
  );
}

function Update({ machine, machines, held, here }: { machine: MachineView; machines: MachineView[]; held: Record<string, MachineHeld>; here: string | undefined }) {
  const id = useId();
  const installs = useInstalls(machines, here);
  const clis = useCliRows([machine], held);
  const tag = machine.sample?.update_ready ?? undefined;
  if (!tag && clis.length === 0) return null;

  return (
    <Section id={id} title="Update" land="update" className="mt-6">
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
  return { name: machine.name, ...limitTexts(machine.ownLimits) };
}
type Texts = ReturnType<typeof texts>;
type Key = keyof Texts;

const blankIsDefault = (v: string) => (v.trim() === "" ? "fleet default" : v.trim());
const defs: Field<Texts>[] = [{ key: "name", label: "Name", show: (v) => v.trim() }, ...limitFields.map((f) => ({ key: f.key, label: f.label, show: blankIsDefault, numeric: true as const }))];

const rowLabel: Record<LimitKey, string> = { max_sessions: "Max sessions", max_load_per_core: "Max load per core", min_free_disk_gb: "Min free disk" };

function liveFact(key: LimitKey, machine: MachineView, sample: MachineSample | undefined): string {
  if (!sample) return "Not reported yet";
  if (key === "max_sessions") return `${sample.sessions} running${machine.limits && sample.sessions >= machine.limits.max_sessions ? " · full" : ""}`;
  if (key === "max_load_per_core") return `${sample.load_per_core.toFixed(2)} load per core now`;
  return `${(sample.free_disk / 1e9).toFixed(1)} GB free now`;
}

function Limits({ machine, position, fleetLimits, sample, pause }: { machine: MachineView; position: number; fleetLimits: PageProps["state"]["settings"]["fleet_limits"]; sample: MachineSample | undefined; pause: ReactNode }) {
  const id = useId();
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [opened, setOpened] = useState<readonly LimitKey[]>([]);
  const [renaming, setRenaming] = useState(false);
  const { now, sentOut } = useSentOut(texts(machine));
  const fleetTexts = limitTexts(fleetLimits);

  const draft = useReviewDraft(now, (a, b) => diff(a, b, defs));
  const { values, moved } = draft;
  const blank = (t: Texts) => limitKeys.every((k) => t[k].trim() === "");
  const clearing = blank(values) && !blank(now);
  const fieldChanges = diff(now, { ...values, name: values.name.trim() }, defs);
  const changes = clearing
    ? [...fieldChanges.filter((c) => c.key === "name"), { key: "limits", label: "Limits", before: machine.ownLimits ? limitsText(machine.ownLimits) : "", after: "fleet defaults" }]
    : fieldChanges;
  const staleFields = fieldChanges.map((c) => c.key).filter((key) => moved.has(key));
  const stale = clearing ? [...staleFields.filter((k) => k === "name"), ...(limitKeys.some((k) => moved.has(k)) ? ["limits"] : [])] : staleFields;
  useLeaveGuard(changes.length > 0);

  const listed = machine.listed;
  const set = (patch: Partial<Texts>) => {
    const keys: string[] = Object.keys(patch);
    setRefusals((r) => r.filter((x) => x.key === undefined || (!keys.includes(x.key) && !(x.key === "limits" && keys.some((k) => k !== "name")))));
    draft.set(patch);
  };
  const close = (keys: readonly LimitKey[]) => {
    setOpened((o) => o.filter((k) => !keys.includes(k)));
    set(Object.fromEntries(keys.map((k) => [k, ""])));
  };
  const override = (key: LimitKey) => {
    setOpened((o) => [...o, key]);
    set({ [key]: fleetTexts[key] || String(limitSteps[key].start) });
  };
  const discard = () => {
    draft.discard();
    setRefusals([]);
    setOpened([]);
    setRenaming(false);
  };

  const save = async (): Promise<Refusal[]> => {
    const name = values.name.trim();
    const names = changes.some((c) => c.key === "name");
    const limiting = changes.some((c) => c.key !== "name");
    const limitKey = changes.find((c) => c.key !== "name")?.key;
    const sentValues: Texts = { ...values, ...savedTexts(values), name };
    const lost = limitKeys.find((key) => values[key].trim() !== "" && sentValues[key] === "" && fleetTexts[key] !== "");
    if (lost) {
      const found = [{ key: lost, message: `${name || machine.name} cannot turn this fleet limit off. Set a value, or use the default.` }];
      setRefusals(found);
      return found;
    }
    const sends: Promise<{ keys: readonly Key[]; error?: Refusal }>[] = [];
    const answer = (keys: readonly Key[], key: string | undefined, sent: Promise<void>) =>
      sent.then(
        () => ({ keys }),
        (e: unknown) => ({ keys, error: { key: refusedField(e, keys) ?? key, message: e instanceof Error ? e.message : "The change was not saved." } }),
      );
    if (names) sends.push(answer(["name"], "name", renameMachine({ id: machine.id, name })));
    if (limiting) sends.push(answer(limitKeys, limitKey, sendLimits({ id: machine.id, action: clearing ? "clear" : { fields: limitNumbers(values) } })));
    const settle = draft.send([...(names ? (["name"] as const) : []), ...(limiting ? limitKeys : [])]);
    const results = await Promise.all(sends);
    const done = results.filter((r) => !r.error).flatMap((r) => r.keys);
    const landed = Object.fromEntries(done.map((key) => [key, sentValues[key]])) as Partial<Texts>;
    sentOut(landed);
    settle(landed);
    setOpened((o) => o.filter((key) => !done.includes(key)));
    if (done.includes("name")) setRenaming(false);
    const found = results.flatMap((r) => (r.error ? [r.error] : []));
    setRefusals(found);
    return found;
  };

  const overridden = (key: LimitKey) => values[key].trim() !== "" || opened.includes(key);
  const overrides = limitKeys.filter(overridden).length;
  const staleOn = (key: Key) => stale.includes(key) || (clearing && key !== "name" && moved.has(key));
  const noteOf = (key: Key) => {
    const refusal = refusals.find((r) => r.key === key || (r.key === "limits" && key !== "name"));
    if (refusal) return <p className="mt-1 text-[12px] text-(--set-err)">{refusal.message}</p>;
    if (!staleOn(key)) return null;
    return <p className="mt-1 text-[12px] text-(--set-warn)">{`This changed elsewhere, to ${blankIsDefault(now[key])}, since you edited it.`}</p>;
  };
  const facts = [standing(machine).word, ...(position > 0 ? [`${ordinal(position)} in coordinator order`] : []), overrides === 0 ? "Fleet defaults" : plural(overrides, "override")];
  const naming = renaming || values.name.trim() !== now.name;

  return (
    <section aria-label={machine.name}>
      <header className="flex min-h-[96px] flex-wrap items-center gap-x-6 gap-y-3 border-b border-(--set-border) bg-(--set-raised) px-5 py-4 @3xl:px-8">
        <div className="min-w-0 flex-1 basis-64">
          {naming ? (
            <input id={`${id}-name`} aria-label="Name" autoFocus autoComplete="off" spellCheck={false} value={values.name} onChange={(e) => set({ name: e.target.value })} className={`h-7 w-full max-w-64 rounded-md ${fieldLook} px-2 font-flow-mono text-[15px]`} />
          ) : (
            <h3 className="group flex items-center gap-2 font-flow-mono text-[18px] leading-6 font-medium text-(--set-text)">
              <span className="truncate">{now.name}</span>
              {listed && (
                <button type="button" aria-label={`Rename ${now.name}`} title="Rename" onClick={() => setRenaming(true)} className="rounded p-1 text-(--set-dim) opacity-0 group-hover:opacity-100 hover:text-(--set-text) focus-visible:opacity-100 pointer-coarse:opacity-100">
                  <PencilIcon />
                </button>
              )}
            </h3>
          )}
          {noteOf("name")}
          <p className="mt-1.5 text-[13px] text-(--set-muted)">
            {facts.map((fact, i) => (
              <span key={fact} className="whitespace-nowrap">
                {i > 0 && (
                  <span aria-hidden className="mx-2.5">
                    ·
                  </span>
                )}
                {fact}
              </span>
            ))}
          </p>
        </div>
        {pause}
        <button type="button" className={`${compactButton} w-[200px]`} disabled={!listed || overrides === 0} onClick={() => close(limitKeys)}>
          Reset to fleet defaults
          <ResetIcon />
        </button>
      </header>
      {!listed && <p className="border-b border-(--set-border) px-5 py-3 text-[12px] text-(--set-muted) @3xl:px-8">The fleet's machine list does not hold this machine yet, so its name and limits cannot be set.</p>}
      <div aria-hidden className={`hidden h-[43px] items-center border-b border-(--set-border) text-[12px] font-medium text-(--set-muted) @3xl:grid ${cells} border-l-2 border-l-transparent px-8`}>
        <span>Placement limits</span>
        <span className="col-span-2">Fleet default</span>
        <span className="col-span-2 font-flow">{machine.name}</span>
      </div>
      {limitFields.map((field) => {
        const key = field.key;
        const on = overridden(key);
        return (
          <LimitRow
            key={key}
            field={field}
            fact={liveFact(key, machine, sample)}
            fleet={fleetTexts[key]}
            on={on}
            changed={changes.some((c) => c.key === key || (c.key === "limits" && now[key] !== ""))}
            stale={staleOn(key)}
            note={
              <>
                {key === "max_sessions" && sessionsPaused(machine.limits) && <p className="mt-1 text-[12px] text-(--set-warn)">Paused at 0: no new runs, review rounds or rulings start here. Gates still come, unless you turn off Take new work.</p>}
                {noteOf(key)}
              </>
            }
          >
            {on ? (
              <LimitStepper id={`${id}-${key}`} limit={key} label={field.label} value={values[key]} disabled={!listed} onChange={(value) => { setOpened((o) => (o.includes(key) ? o : [...o, key])); set({ [key]: value }); }} />
            ) : (
              <span className="text-[13px] text-(--set-muted)">Inherited</span>
            )}
            {on ? (
              <UseDefault label={field.label} disabled={!listed} onUse={() => close([key])} className={`${compactButton} w-[152px]`} icon={<ResetIcon />} />
            ) : (
              <button type="button" aria-label={`Override ${field.label}`} disabled={!listed} onClick={() => override(key)} className={`${compactButton} w-[152px]`}>
                Override
                <BranchIcon className="size-3.5 shrink-0 text-(--set-muted)" />
              </button>
            )}
          </LimitRow>
        );
      })}
      <ul aria-label="What these controls do" className="flex flex-col gap-1 px-5 py-3.5 text-[12px] leading-[17px] text-(--set-dim) @3xl:px-8">
        <Help control="pause" label={machinePauseCopy.label} text={machinePauseCopy.help(machine.name)} />
        {limitFields.map((field) => (
          <Help key={field.key} control={field.key} label={rowLabel[field.key]} text={field.help} />
        ))}
      </ul>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </section>
  );
}

const cells = "@3xl:grid-cols-[34.7%_7.9%_15.8%_minmax(0,1fr)_auto]";

const helpId = (control: LimitKey | "pause") => `machine-help-${control}`;

function Help({ control, label, text }: { control: LimitKey | "pause"; label: string; text: string }) {
  return (
    <li>
      <span className="font-medium text-(--set-muted)">{label}:</span> <span id={helpId(control)}>{text}</span>
    </li>
  );
}

function LimitRow({ field, fact, fleet, on, changed, stale, note, children }: { field: LimitField; fact: string; fleet: string; on: boolean; changed: boolean; stale: boolean; note: ReactNode; children: ReactNode }) {
  const unit = limitSteps[field.key].unit;
  const mark = changeMark({ changed, stale });
  return (
    <div
      role="group"
      aria-label={field.label}
      {...mark.attributes}
      data-land={field.key}
      aria-describedby={helpId(field.key)}
      className={`grid min-h-[67px] grid-cols-[minmax(0,1fr)_auto] items-center gap-y-2 border-b border-b-(--set-border) px-5 py-3 @3xl:py-2 @3xl:px-8 ${on ? "bg-(--set-accent-wash)" : ""} ${cells} ${mark.className}`}
    >
      <div className="min-w-0 pr-3 @max-3xl:col-span-2">
        <p className="text-[14px] leading-5 font-medium text-(--set-text)">{rowLabel[field.key]}</p>
        <p className="mt-0.5 text-[12px] text-(--set-muted)">{fact}</p>
        {note}
      </div>
      <span className="font-flow-mono text-[13px] font-medium whitespace-nowrap text-(--set-text) @max-3xl:col-span-2 @max-3xl:text-(--set-muted)">
        <span className="font-flow font-normal @3xl:sr-only">Fleet default </span>
        {fleet === "" ? "none" : `${limitShown(field.key, fleet)}${unit ? ` ${unit}` : ""}`}
      </span>
      <span aria-hidden className={`mr-3.5 ml-1 hidden items-center gap-2.5 @3xl:flex ${on ? "text-(--set-accent-text)" : "text-(--set-muted)"}`}>
        <span className="h-px flex-1 bg-(--set-border)" />
        {on ? <BranchIcon className="size-[15px] shrink-0" /> : <FollowMark dot />}
        <svg viewBox="0 0 34 10" className="h-2.5 w-[34px] shrink-0" fill="none" strokeLinecap="round" strokeLinejoin="round">
          <path d="M0 5h32" className={on ? "stroke-current" : "stroke-(--set-border)"} />
          <path d="M29 1.5 32.5 5 29 8.5" className="stroke-current" strokeWidth="1.2" />
        </svg>
      </span>
      {children}
    </div>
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
    <div className="flex flex-wrap items-center justify-between gap-3 pt-4">
      <p id={id} className="text-[13px] text-(--set-dim)">
        Sessions already running here carry on, outside the fleet.
      </p>
      <Modal
        open={open}
        onOpenChange={change}
        trigger={
          <button type="button" className="flex h-[34px] items-center gap-2 rounded-lg border border-(--set-err)/40 px-3.5 text-[13px] font-medium whitespace-nowrap text-(--set-err) hover:bg-(--set-err)/5">
            <TrashIcon />
            Remove from fleet
          </button>
        }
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
  );
}

function TrashIcon() {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" strokeLinejoin="round" className="shrink-0">
      <path d="M1.8 3.5h10.4M5 3.5V2.2a.7.7 0 0 1 .7-.7h2.6a.7.7 0 0 1 .7.7v1.3M3 3.5l.5 8a1 1 0 0 0 1 1h5a1 1 0 0 0 1-1l.5-8M5.8 6v4M8.2 6v4" />
    </svg>
  );
}
