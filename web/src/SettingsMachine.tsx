import { useMutation } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useRef, useState, type ReactNode } from "react";
import { usePhone } from "./AccountDialog";
import { useAdding } from "./AddMachine";
import { PencilIcon } from "./accountIcons";
import { refusedField, type MachineHeld, type MachineSample } from "./api";
import { MachineCliUpdates, useCliRows } from "./CliUpdates";
import { rankedMachines, type MachineView } from "./fleet";
import { readSpot, useLanding } from "./landing";
import { LimitStepper } from "./LimitStepper";
import { machineProviders, ordinal, standing } from "./machineFacts";
import { MachineKept } from "./MachineKept";
import { MachineNow } from "./MachineNow";
import { MachineSummary, phoneButton, phoneCard, PhoneHeading, phoneLabel, PhoneLimit, phoneOverlay, phoneRow, phoneSub, PhoneWay } from "./MachinePhone";
import { MachineProviders } from "./MachineProviders";
import { ArrowLeftIcon, ChevronRightSmallIcon, CircleDotIcon, GitBranchIcon, GitBranchLargeIcon, LayersIcon, RotateIcon, TrashIcon } from "./machineIcons";
import { MachineRow } from "./MachineRow";
import { AccountsLink, machineButton, machineDanger, machineEdge, MachinesPage } from "./MachinesHead";
import { limitNumbers, limitsText, pauseMachine, removeMachine, renameMachine, sendLimits, sessionsPaused } from "./machineApi";
import { limitFields, limitKeys, limitSteps, limitTexts, savedTexts, shownLimit, type LimitField, type LimitKey } from "./machineLimits";
import { button, dangerButton, Modal, primaryButton } from "./Modal";
import { plural } from "./labels";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { LockedReason, UseDefault } from "./SettingsFactory";
import { SettingInput } from "./SettingSelect";
import { changeMark, Section, type PageProps } from "./SettingsRow";
import { machinePauseCopy, spotOn } from "./settingSpots";
import { Switch } from "./Switch";
import { install, rowSays, useInstalls } from "./UpdateChecklist";
import { useMachineOrder } from "./useMachineOrder";
import { useSamples } from "./useSamples";
import { useSentOut } from "./useSentOut";

const split = "@min-[60rem]:grid-cols-[minmax(17rem,round(29.4546%,1px))_minmax(0,1fr)]";

export function SettingsMachine({ state, machines, here, machineId }: PageProps & { machineId: string }) {
  const machine = machines.find((m) => m.id === machineId);
  const root = useRef<HTMLDivElement>(null);
  const spot = useLanding(root, machineId, (hash) => readSpot(hash) ?? spotOn("machine")(hash));
  const sampleOf = useSamples(machines, state.records);
  const phone = usePhone();
  const adding = useAdding();
  const pausing = usePause(machineId, state.settings.seq);
  if (!machine)
    return (
      <MachinesPage machines={machines} adding={adding}>
        {!phone && <Crumbs name={machineId} />}
        <p className="mt-5 text-[13px] text-(--set-muted)">{`No machine ${machineId} in this fleet`}</p>
      </MachinesPage>
    );
  const sample = sampleOf(machine.id);
  const pause = <Pause machine={machine} pausing={pausing} access={settingAccess("pause", actingCoordinator(machines, here), state.protocols, state.protocol)} />;
  const update = (
    <div key="update" className={phone ? undefined : "col-span-full min-w-0"}>
      <Update machine={machine} machines={machines} held={state.held} here={here} />
    </div>
  );
  const now = (
    <div key="now" className={phone ? undefined : "mt-5 min-w-0"}>
      <MachineNow state={state} machine={machine} limits={machine.limits} running={sample?.sessions} />
    </div>
  );
  return (
    <MachinesPage machines={machines} adding={adding} name={phone ? machine.name : undefined}>
      {!phone && <Crumbs name={machine.name} />}
      <div ref={root} className={phone ? "@container" : "@container mt-[25px]"}>
        <div className={phone ? undefined : `grid ${split}`}>
          {!phone && <Others state={state} machines={machines} here={here} chosen={machine.id} />}
          <div key={machine.id} className={phone ? undefined : `@container min-w-0 overflow-clip rounded-[10px] @min-[60rem]:rounded-l-none ${machineEdge}`}>
            <Limits
              machine={machine}
              position={rankedMachines(machines).findIndex((m) => m.id === machine.id) + 1}
              fleetLimits={state.settings.fleet_limits}
              sample={sample}
              pause={phone ? undefined : pause}
            />
            <MachineProviders state={state} machine={machine} machines={machines} here={here} />
          </div>
        </div>
        {phone && (
          <ul aria-label="This machine" className={phoneCard}>
            <li className={`${phoneRow} py-3`}>{pause}</li>
            <PhoneWay>
              <Link to="/machines/$machine/storage" params={{ machine: machine.id }} className={phoneOverlay}>
                Storage
              </Link>
            </PhoneWay>
          </ul>
        )}
        <div key={`${machine.id}-below`} className={phone ? undefined : `grid gap-x-6 ${split}`}>
          {phone ? [now, update] : [update, now]}
          <div className={phone ? "mt-[26px]" : "mt-8 min-w-0 @min-[60rem]:mt-5"}>
            <MachineKept machine={machine} held={state.held[machine.id]} capabilities={state.capabilities} here={here} login={spot?.login} open={spot?.mark} />
            {machine.listed && here !== undefined && machine.id !== here && <Remove machine={machine} />}
          </div>
        </div>
      </div>
    </MachinesPage>
  );
}

function Crumbs({ name }: { name: string }) {
  return (
    <div className="mt-8 flex items-center justify-between gap-4">
      <nav aria-label="Breadcrumb" className="flex min-w-0 items-center gap-3 text-[14px] leading-[17px] font-semibold">
        <Link to="/settings/$category" params={{ category: "machines" }} className="flex shrink-0 items-center gap-[9px] text-(--set-accent-text) hover:underline">
          <ArrowLeftIcon className="mt-px" />
          <span className="min-w-[91px]">All machines</span>
        </Link>
        <span className="truncate pt-0.5 font-flow-mono text-(--set-text)">{`/ ${name}`}</span>
      </nav>
      <span className="mr-px pt-[3px]">
        <AccountsLink>AI accounts</AccountsLink>
      </span>
    </div>
  );
}

function Others({ state, machines, here, chosen }: Pick<PageProps, "state" | "machines" | "here"> & { chosen: string }) {
  const { listed, count, reorder, error } = useMachineOrder(machines);
  const sampleOf = useSamples(machines, state.records);
  return (
    <div className={`hidden overflow-clip rounded-l-[10px] pb-px @min-[60rem]:block ${machineEdge}`}>
      <Link to="/settings/$category" params={{ category: "machines" }} className="flex h-[97px] flex-col bg-(--set-raised) px-[18px] pt-[22px] hover:brightness-[0.98]">
        <span className="flex items-center gap-[11px] text-[18px] leading-[22px] font-semibold text-(--set-text)">
          <LayersIcon className="mt-0.5 text-(--set-accent-text)" />
          All machines
        </span>
        <span className="mt-[13px] text-[13px] leading-4 font-medium text-(--set-muted)">Return to fleet defaults</span>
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

interface PauseCall {
  id: string;
  pressed?: boolean;
  sent?: { value: boolean; seq: number };
  error?: string;
}

function usePause(id: string, seq: number) {
  const [call, setCall] = useState<PauseCall>({ id });
  if (call.id !== id) setCall({ id });
  const press = async (paused: boolean) => {
    const end = (ended: Omit<PauseCall, "id" | "pressed">) => setCall((c) => (c.id === id ? { id, sent: c.sent, ...ended } : c));
    setCall((c) => ({ id, sent: c.sent, pressed: paused }));
    try {
      await pauseMachine({ id, paused });
      end({ sent: { value: paused, seq } });
    } catch (e) {
      end({ error: e instanceof Error ? e.message : "Pause was not saved." });
    }
  };
  return { shown: call.pressed ?? (call.sent?.seq === seq ? call.sent.value : undefined), busy: call.pressed !== undefined, error: call.error, press };
}

function Pause({ machine, pausing: { shown: pressed, busy, error, press }, access }: { machine: MachineView; pausing: ReturnType<typeof usePause>; access: Access }) {
  const id = useId();
  const shown = pressed ?? machine.paused === true;
  const phone = usePhone();
  const control = (
    <>
      <span className={shown ? "text-(--set-warn)" : "text-(--set-muted)"}>{shown ? "Paused" : "Taking work"}</span>
      <Switch id={`${id}-pause`} label={machinePauseCopy.label} checked={!shown} disabled={busy || !access.editable || !machine.listed} onChange={(taking) => void press(!taking)} />
    </>
  );
  const trouble = (
    <>
      <LockedReason reason={access.editable ? undefined : access.reason} />
      {error && (
        <p role="alert" className="text-[12px] text-(--set-err)">
          {error}
        </p>
      )}
    </>
  );
  if (phone)
    return (
      <div role="group" aria-label="New work" data-land="pause" aria-describedby={helpId("pause")} className="min-w-0 flex-1">
        <span className="flex items-center gap-2.5 text-[14px] leading-[18px]">
          <span aria-hidden className={`flex-1 ${phoneLabel}`}>
            {machinePauseCopy.label}
          </span>
          {control}
        </span>
        <p id={helpId("pause")} className={`mt-[7px] ${phoneSub}`}>
          {machinePauseCopy.help(machine.name)}
        </p>
        {trouble}
      </div>
    );
  return (
    <div role="group" aria-label="New work" data-land="pause" aria-describedby={helpId("pause")} className="flex flex-col items-end gap-1">
      <span className="flex h-[30px] items-center gap-2.5 text-[13px] font-medium">{control}</span>
      {trouble}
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
      <p className="mt-1 text-[13px] text-(--set-text)">{tag} is ready</p>
      {machine.id === here && (
        <p className="mt-1 text-[12px] text-(--set-warn)">This machine serves this page: it restarts to install the release, and the page reconnects once it is back. Its terminals keep running.</p>
      )}
      {says && <p className={`mt-1 text-xs ${says.tone}`}>{says.text}</p>}
      {held && !going && <p className="mt-1 text-[12px] text-(--set-warn)">{held}</p>}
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
  const phone = usePhone();
  const nameInput = <SettingInput compact id={`${id}-name`} aria-label="Name" autoFocus value={values.name} onChange={(e) => set({ name: e.target.value })} />;
  const unlisted = !listed && "The fleet's machine list does not hold this machine yet, so its name and limits cannot be set.";
  const review = <ReviewBar key="review" changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />;
  const limits = limitFields.map((field) => {
    const key = field.key;
    const on = overridden(key);
    return {
      field,
      on,
      fact: liveFact(key, machine, sample),
      changed: changes.some((c) => c.key === key || (c.key === "limits" && now[key] !== "")),
      note: (
        <>
          {key === "max_sessions" && sessionsPaused(machine.limits) && <p className="mt-1 text-[12px] text-(--set-warn)">Paused at 0: no new runs, review rounds or rulings start here. Gates still come, unless you turn off Take new work.</p>}
          {noteOf(key)}
        </>
      ),
      value: on ? (
        <LimitStepper id={`${id}-${key}`} limit={key} label={field.label} value={values[key]} disabled={!listed} onChange={(value) => { setOpened((o) => (o.includes(key) ? o : [...o, key])); set({ [key]: value }); }} />
      ) : (
        <span className="text-[13px] leading-4 font-medium text-(--set-muted) @3xl:mt-2">Inherited</span>
      ),
      act: on ? (
        <UseDefault label={field.label} disabled={!listed} onUse={() => close([key])} className={`${machineButton} w-[142px] pr-2.5! @3xl:mt-px`} icon={<RotateIcon className="text-(--set-muted)" />} />
      ) : (
        <button type="button" aria-label={`Override ${field.label}`} disabled={!listed} onClick={() => override(key)} className={`${machineButton} w-[142px] pr-2.5! @3xl:mt-px`}>
          Override
          <GitBranchIcon className="text-(--set-muted)" />
        </button>
      ),
    };
  });

  if (phone)
    return (
      <section aria-label={machine.name}>
        <MachineSummary
          machine={machine}
          facts={facts.slice(0, -1).join(" · ")}
          sample={sample}
          limits={machine.limits}
          naming={
            listed && !naming ? (
              <button type="button" aria-label={`Rename ${now.name}`} title="Rename" onClick={() => setRenaming(true)} className="-m-2.5 rounded p-2.5 text-(--set-dim) hover:text-(--set-text)">
                <PencilIcon />
              </button>
            ) : undefined
          }
        />
        {naming && <div className="mt-3">{nameInput}</div>}
        {noteOf("name")}
        {unlisted && <p className={`mt-3 ${phoneSub}`}>{unlisted}</p>}
        <PhoneHeading>Placement limits</PhoneHeading>
        <div className={phoneCard}>
          {limits.map(({ field, on, fact, changed, note, value, act }) => (
            <PhoneLimit
              key={field.key}
              field={field}
              label={field.label}
              sub={on ? `Fleet default · ${shownLimit(field.key, fleetTexts[field.key])}` : "Inherited from fleet"}
              value={shownLimit(field.key, on ? values[field.key] : fleetTexts[field.key])}
              accent={on}
              mark={changeMark({ changed, stale: staleOn(field.key) })}
              note={note}
            >
              <p className={`basis-full ${phoneSub}`}>{fact}</p>
              <p className={`basis-full ${phoneSub}`}>{field.help}</p>
              {on && value}
              {act}
            </PhoneLimit>
          ))}
        </div>
        <button type="button" className={phoneButton} disabled={!listed || overrides === 0} onClick={() => close(limitKeys)}>
          Reset to fleet defaults
        </button>
        {review}
      </section>
    );

  return (
    <section aria-label={machine.name}>
      <header className="flex min-h-[97px] flex-wrap items-center gap-x-6 gap-y-3 bg-(--set-raised) px-4 py-4 @3xl:pt-[15px] @3xl:pr-[25px] @3xl:pb-5 @3xl:pl-[22px]">
        <div className="min-w-0 flex-1 basis-64">
          {naming ? (
            <div className="max-w-64">{nameInput}</div>
          ) : (
            <h3 className="group flex items-center gap-2 font-flow-mono text-[19px] leading-[25px] font-semibold text-(--set-text)">
              <span className="truncate">{now.name}</span>
              {listed && (
                <button type="button" aria-label={`Rename ${now.name}`} title="Rename" onClick={() => setRenaming(true)} className="rounded p-1 text-(--set-dim) opacity-0 group-hover:opacity-100 hover:text-(--set-text) focus-visible:opacity-100 pointer-coarse:opacity-100">
                  <PencilIcon />
                </button>
              )}
            </h3>
          )}
          {noteOf("name")}
          <p className="mt-[11px] text-[13px] leading-4 font-medium text-(--set-muted)">
            {facts.join(" · ")}
          </p>
        </div>
        {pause}
        <button type="button" className={`${machineButton} w-[194px] pr-2.5!`} disabled={!listed || overrides === 0} onClick={() => close(limitKeys)}>
          Reset to fleet defaults
          <RotateIcon className="text-(--set-muted)" />
        </button>
      </header>
      {unlisted && <p className="px-4 py-3 text-[12px] text-(--set-muted) @3xl:px-[22px]">{unlisted}</p>}
      <div aria-hidden className={`hidden h-[42px] pt-[13px] text-[12px] leading-[15px] font-semibold text-(--set-muted) @3xl:grid ${cells} pr-[25px] pl-[22px]`}>
        <span>Placement limits</span>
        <span className="col-span-2">Fleet default</span>
        <span className="col-span-2">{machine.name}</span>
      </div>
      {limits.map(({ field, on, fact, changed, note, value, act }) => (
        <LimitRow key={field.key} field={field} fact={fact} fleet={fleetTexts[field.key]} on={on} changed={changed} stale={staleOn(field.key)} note={note}>
          {value}
          {act}
        </LimitRow>
      ))}
      <ul aria-label="What these controls do" className="flex flex-col gap-1 border-t border-(--set-border) px-4 py-3.5 text-[12px] leading-[17px] text-(--set-dim) @3xl:px-[22px]">
        <Help control="pause" label={machinePauseCopy.label} text={machinePauseCopy.help(machine.name)} />
        {limitFields.map((field) => (
          <Help key={field.key} control={field.key} label={rowLabel[field.key]} text={field.help} />
        ))}
      </ul>
      {review}
    </section>
  );
}

const cells = "@3xl:grid-cols-[round(35.53%,1px)_round(8.37%,1px)_round(15.91%,1px)_minmax(0,1fr)_142px]";

const helpId = (control: LimitKey | "pause") => `machine-help-${control}`;

function Help({ control, label, text }: { control: LimitKey | "pause"; label: string; text: string }) {
  return (
    <li>
      <span className="font-medium text-(--set-muted)">{label}:</span> <span id={helpId(control)}>{text}</span>
    </li>
  );
}

function LimitRow({ field, fact, fleet, on, changed, stale, note, children }: { field: LimitField; fact: string; fleet: string; on: boolean; changed: boolean; stale: boolean; note: ReactNode; children: ReactNode }) {
  const mark = changeMark({ changed, stale });
  return (
    <div
      role="group"
      aria-label={field.label}
      {...mark.attributes}
      data-land={field.key}
      aria-describedby={helpId(field.key)}
      className={`grid min-h-[65px] grid-cols-[minmax(0,1fr)_auto] items-center gap-y-2 border-t border-t-(--set-border) px-4 py-3 @3xl:items-start @3xl:pt-[15px] @3xl:pr-[25px] @3xl:pb-0 @3xl:pl-5 ${on ? "bg-(--set-accent-wash)" : ""} ${cells} ${mark.className}`}
    >
      <div className="min-w-0 pr-3 @max-3xl:col-span-2 @3xl:-mt-[5px] @3xl:pb-2">
        <p className="text-[14px] leading-[17px] font-semibold text-(--set-text)">{rowLabel[field.key]}</p>
        <p className="mt-1.5 text-[12px] leading-[15px] font-medium text-(--set-muted)">{fact}</p>
        {note}
      </div>
      <span className="font-flow-mono text-[14px] leading-[18px] font-medium whitespace-nowrap text-(--set-text) @3xl:mt-[7px] @max-3xl:col-span-2 @max-3xl:text-(--set-muted)">
        <span className="font-flow font-normal @3xl:sr-only">Fleet default </span>
        {shownLimit(field.key, fleet)}
      </span>
      <span aria-hidden className="mt-2 hidden h-4 items-center @3xl:flex">
        <span className="h-px w-[35px] bg-(--set-border)" />
        {on ? <GitBranchLargeIcon className="ml-2 text-(--set-accent-text)" /> : <CircleDotIcon className="ml-2 text-(--set-accent-text)" />}
        <span className={`ml-2 h-px w-[30px] ${on ? "bg-(--set-accent-text)" : "bg-(--set-border)"}`} />
        <ChevronRightSmallIcon className={`-ml-[5px] ${on ? "text-(--set-accent-text)" : "text-(--set-muted)"}`} />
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
    <div className="flex flex-wrap items-center justify-between gap-3 pt-3.5 pb-0.5">
      <p id={id} className="pt-px text-[12px] leading-[14px] text-(--set-dim)">
        Sessions already running here carry on, outside the fleet.
      </p>
      <Modal
        open={open}
        onOpenChange={change}
        trigger={
          <button type="button" aria-describedby={id} className={machineDanger}>
            <TrashIcon />
            Remove from fleet
          </button>
        }
        title={`Remove ${machine.name}`}
        description={`${machine.name} will be cut off from every machine and cannot join again under its current identity. Its workspaces stay on its disk. Sessions already running here carry on, outside the fleet.`}
      >
        <div className="mt-3 flex flex-col gap-2">
          {remove.isError && (
            <p role="alert" className="text-[12px] text-(--set-err)">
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
