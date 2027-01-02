import { Link } from "@tanstack/react-router";
import { useRef, useState, type FC } from "react";
import { CheckIcon } from "./accountIcons";
import { usePhone } from "./AccountDialog";
import { AddMachineButton, useAdding, type Adding } from "./AddMachine";
import { refusedField } from "./api";
import { CliUpdates, useCliRows } from "./CliUpdates";
import { waitingReleases, type MachineView } from "./fleet";
import { integrations } from "./integrations";
import { plural } from "./labels";
import { CircleIcon, GitBranchIcon, LayersIcon, ServerIcon } from "./machineIcons";
import { AccountsLink, FleetLink, headed, machineCard, MachinesPage } from "./MachinesHead";
import { useLanding } from "./landing";
import { limitNumbers, sendFleetLimits } from "./machineApi";
import { machineProviders } from "./machineFacts";
import { FleetSummary, ManageFleet, phoneCard, PhoneHeading, PhoneLimit, phoneLink, PhoneMachineRow } from "./MachinePhone";
import { limitColumn, MachineRow, providerColumn } from "./MachineRow";
import { limitFields, limitTexts, savedTexts, shownLimit, type LimitKey } from "./machineLimits";
import { LimitStepper } from "./LimitStepper";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { changeMark, Section, type PageProps } from "./SettingsRow";
import { UpdateChecklist, useInstalls } from "./UpdateChecklist";
import { useMachineOrder } from "./useMachineOrder";
import { useSamples } from "./useSamples";
import { useSentOut } from "./useSentOut";
import { ChevronRightIcon } from "./workflowIcons";

const columnLabel: Record<LimitKey, string> = { max_sessions: "Max sessions", max_load_per_core: "Max load / core", min_free_disk_gb: "Min free disk" };

type Texts = Record<LimitKey, string>;

const defs: Field<Texts>[] = limitFields.map((f) => ({ key: f.key, label: f.label, show: (v) => (v.trim() === "" ? "none" : v.trim()), numeric: true }));

export const SettingsMachines: FC<PageProps> = ({ state, machines, here }) => {
  const phone = usePhone();
  const adding = useAdding();
  return (
  <MachinesPage machines={machines} adding={adding}>
    <Fleet state={state} machines={machines} here={here} adding={adding} />
    <div className="mt-[33px] flex flex-col gap-3">
      <Release state={state} machines={machines} here={here} />
      {!phone && <OtherHosts host={state.settings.host} />}
      <Section title="Credentials" sub="Enter a token once and choose which machines should store it." className={`mt-5 ${headed}`}>
        <div className="pt-3.5">
          <Link to="/settings/$category" params={{ category: "credentials" }} className="text-[13px] font-medium text-(--set-accent-text) hover:underline">
            Manage accounts →
          </Link>
        </div>
      </Section>
    </div>
  </MachinesPage>
  );
};

function Fleet({ state, machines, here, adding }: Pick<PageProps, "state" | "machines" | "here"> & { adding: Adding }) {
  const { listed, count, reorder, error } = useMachineOrder(machines);
  const sampleOf = useSamples(machines, state.records);
  const { now, sentOut } = useSentOut(limitTexts(state.settings.fleet_limits));
  const draft = useReviewDraft<Texts>(now, (a, b) => diff(a, b, defs));
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const access = settingAccess("fleet_limits", actingCoordinator(machines, here), state.protocols, state.protocol);
  const changes = diff(now, draft.values, defs);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);
  const phone = usePhone();
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "machines");

  const save = async (): Promise<Refusal[]> => {
    const sent = savedTexts(draft.values);
    const keys = Object.keys(sent) as LimitKey[];
    const settle = draft.send(keys);
    try {
      await sendFleetLimits(limitNumbers(draft.values));
      sentOut(sent);
      settle(sent);
      setRefusals([]);
      return [];
    } catch (e) {
      settle({});
      const found = [{ key: refusedField(e, keys) ?? changes[0]?.key, message: e instanceof Error ? e.message : "The change was not saved." }];
      setRefusals(found);
      return found;
    }
  };

  const limits = limitFields.map((field) => ({
    field,
    mark: changeMark({ changed: changes.some((c) => c.key === field.key), stale: stale.includes(field.key) }),
    stepper: (
      <LimitStepper
        limit={field.key}
        label={`${field.label} for all machines`}
        value={draft.values[field.key]}
        disabled={!access.editable}
        onChange={(value) => {
          setRefusals((r) => r.filter((x) => x.key !== field.key));
          draft.set({ [field.key]: value });
        }}
      />
    ),
  }));
  const refused = refusals.map((r) => (
    <p key={r.message} className="mt-3 text-[12px] text-(--set-err)">
      {r.message}
    </p>
  ));
  const locked = <LockedReason reason={access.editable ? undefined : access.reason} className="mt-3" />;
  const review = (
    <ReviewBar
      key="review"
      changes={changes}
      onSave={save}
      onDiscard={() => {
        draft.discard();
        setRefusals([]);
      }}
      stale={stale}
      onLook={draft.look}
      access={access}
    />
  );
  const failed = error && (
    <p role="alert" className="mt-3 text-[12px] text-(--set-err)">
      {error.message}
    </p>
  );

  if (phone)
    return (
      <>
        <FleetSummary machines={machines} />
        <div ref={root}>
          <PhoneHeading action={<AddMachineButton adding={adding} plain={phoneLink} />}>All machines</PhoneHeading>
          <div className={phoneCard}>
            {limits.map(({ field, mark, stepper }) => (
              <PhoneLimit key={field.key} field={field} value={shownLimit(field.key, draft.values[field.key])} mark={mark}>
                {stepper}
              </PhoneLimit>
            ))}
          </div>
          {refused}
          {locked}
          <PhoneHeading>Coordinator order</PhoneHeading>
          {failed}
          <ol aria-label="Coordinator order" className={phoneCard}>
            {listed.map((machine, i) => (
              <PhoneMachineRow key={machine.id} machine={machine} position={i + 1} of={count} sample={sampleOf(machine.id)} providers={machineProviders(state, here, machine.id)} reorder={reorder} />
            ))}
          </ol>
        </div>
        <ManageFleet host={state.settings.host} />
        <p className="mt-3 px-0.5 text-[12.5px] leading-[17px] text-(--set-muted)">{`${count >= 2 ? "Drag to reorder. " : ""}Set max sessions to 0 to pause new work.`}</p>
        {review}
      </>
    );

  return (
    <>
      <div className="mt-8 flex flex-wrap items-start gap-x-[23px] gap-y-2">
        <h3 className="min-w-[91px] pt-px text-[16px] leading-[19px] font-semibold text-(--set-text)">{plural(machines.length, "machine")}</h3>
        <p className="min-w-0 flex-1 pt-[3px] text-[13px] leading-4 font-medium max-sm:order-last max-sm:basis-full text-(--set-muted)">
          {`${count >= 2 ? "Drag to reorder. " : ""}The first online machine coordinates the fleet.`}
        </p>
        <span className="pt-[3px] pr-px">
          <AccountsLink>AI accounts</AccountsLink>
        </span>
      </div>
      {failed}
      <div ref={root} className={`@container mt-6 overflow-hidden pb-px ${machineCard}`}>
        <div className="flex flex-wrap items-center gap-x-5 gap-y-4 bg-(--set-raised) px-4 py-4 @3xl:h-[97px] @3xl:flex-nowrap @3xl:items-start @3xl:gap-0 @3xl:p-0">
          <div className="min-w-0 flex-1 basis-full @3xl:basis-auto @3xl:pt-[22px] @3xl:pl-[18px]">
            <p className="flex items-start gap-[11px] text-[18px] leading-[21px] font-semibold text-(--set-text)">
              <LayersIcon className="mt-0.5 text-(--set-accent-text)" />
              All machines
            </p>
            <p className="mt-[13px] text-[13px] leading-4 font-medium text-(--set-muted)">Live sessions and load per core</p>
          </div>
            {limits.map(({ field, mark, stepper }) => (
                <div key={field.key} {...mark.attributes} data-land={field.key} className={`flex flex-col gap-[11px] pl-2 @3xl:items-center @3xl:pt-[17px] @3xl:pr-0.5 @3xl:pl-0 ${limitColumn} ${mark.className}`}>
                  <span className="text-[12px] leading-[15px] font-semibold whitespace-nowrap text-(--set-muted) @3xl:self-start @3xl:pl-[round(17.9%,0.5px)]">{columnLabel[field.key]}</span>
                  {stepper}
                </div>
            ))}
          <div className={`flex-col gap-[15px] pt-[19px] font-semibold ${providerColumn}`}>
            <span className="text-[12px] leading-[15px] text-(--set-muted)">AI providers</span>
            <span className="text-[14px] leading-[17px] text-(--set-text)">Signed in</span>
          </div>
        </div>
        <ol aria-label="Coordinator order">
          {listed.map((machine, i) => (
            <MachineRow key={machine.id} machine={machine} position={i + 1} of={count} sample={sampleOf(machine.id)} providers={machineProviders(state, here, machine.id)} reorder={reorder} />
          ))}
        </ol>
      </div>
      {refused}
      {locked}
      <div className="mt-[17px] flex flex-wrap items-start gap-x-8 gap-y-2 text-[12px] leading-[15px] font-medium text-(--set-muted)">
        <span className="flex items-start gap-[9px]">
          <CircleIcon className="mt-px text-(--set-rail)" />
          <span className="min-w-[77px]">Fleet default</span>
        </span>
        <span className="flex items-start gap-2">
          <GitBranchIcon className="mt-px text-(--set-accent-text)" />
          <span className="min-w-[102px]">Machine override</span>
        </span>
        <span className="sm:ml-[58px]">Set max sessions to 0 to pause new work.</span>
        <span className="ml-auto pt-0.5">
          <FleetLink>Fleet overview</FleetLink>
        </span>
      </div>
      {review}
    </>
  );
}

function releaseLine(machines: MachineView[]): { text: string; same: boolean } {
  const running = machines.map((m) => m.sample?.version);
  if (running.some((version) => !version)) return { text: "No release is waiting. Some machines have not reported the release they run.", same: false };
  if (new Set(running).size > 1) return { text: "Machines run different releases. When one is waiting, it shows here with an Install button.", same: false };
  return { text: "Every machine is on the same release. When one is waiting, it shows here with an Install button.", same: true };
}

function Release({ state, machines, here }: Pick<PageProps, "state" | "machines" | "here">) {
  const { batch } = useInstalls(machines, here);
  const clis = useCliRows(machines, state.held);
  const { text, same } = releaseLine(machines);
  return (
    <>
      {batch || waitingReleases(machines).length > 0 ? (
        <UpdateChecklist machines={machines} here={here} />
      ) : (
        <Section title="Release" className={headed}>
          <p className="flex min-h-[37.5px] items-start gap-2 pt-[11.5px] text-[12px] leading-[15px] text-(--set-muted)">
            {same && <CheckIcon className="mt-[0.5px] text-(--set-ok)" />}
            {text}
          </p>
        </Section>
      )}
      {clis.length > 0 && <CliUpdates machines={machines} held={state.held} />}
    </>
  );
}

function OtherHosts({ host }: { host: PageProps["state"]["settings"]["host"] }) {
  return (
    <Section title="Other hosts" sub="Hosts runs can build on besides the fleet." className={headed}>
      <ul>
        {integrations.map((i) => (
          <li key={i.id}>
            <Link to="/settings/integrations/$integration" params={{ integration: i.id }} className="group flex items-center gap-3 pt-[11.5px] pb-2.5">
              <ServerIcon className="text-(--set-muted)" />
              <span className="min-w-0 flex-1">
                <span className="block text-[13px] leading-4 font-semibold text-(--set-text)">{i.label}</span>
                <span className="mt-0.5 block truncate font-flow-mono text-[11px] leading-[14px] text-(--set-dim)">{i.summary(host)}</span>
              </span>
              <ChevronRightIcon className="text-(--set-dim) group-hover:text-(--set-accent-text)" />
            </Link>
          </li>
        ))}
      </ul>
    </Section>
  );
}
