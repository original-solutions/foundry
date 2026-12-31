import { Link } from "@tanstack/react-router";
import { useRef, useState, type FC } from "react";
import { CheckIcon, ChevronIcon } from "./accountIcons";
import { refusedField } from "./api";
import { CliUpdates, useCliRows } from "./CliUpdates";
import { waitingReleases, type MachineView } from "./fleet";
import { integrations } from "./integrations";
import { plural } from "./labels";
import { AccountsLink, MachinesPage } from "./MachinesHead";
import { useLanding } from "./landing";
import { limitNumbers, sendFleetLimits } from "./machineApi";
import { machineProviders } from "./machineFacts";
import { FollowMark, limitBlock, limitColumn, MachineRow, providerColumn } from "./MachineRow";
import { limitFields, limitTexts, savedTexts, type LimitKey } from "./machineLimits";
import { LimitStepper } from "./LimitStepper";
import { compactButton, Modal } from "./Modal";
import { StackIcon } from "./overrideIcons";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { diff, type Field, type Refusal } from "./reviewDiff";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { changeMark, Section, type PageProps } from "./SettingsRow";
import { BranchIcon } from "./SplitTasks";
import { TokenEverywhere } from "./TokenEverywhere";
import { UpdateChecklist, useInstalls } from "./UpdateChecklist";
import { useMachineOrder } from "./useMachineOrder";
import { useSamples } from "./useSamples";
import { useSentOut } from "./useSentOut";

const columnLabel: Record<LimitKey, string> = { max_sessions: "Max sessions", max_load_per_core: "Max load / core", min_free_disk_gb: "Min free disk" };

type Texts = Record<LimitKey, string>;

const defs: Field<Texts>[] = limitFields.map((f) => ({ key: f.key, label: f.label, show: (v) => (v.trim() === "" ? "none" : v.trim()), numeric: true }));

export const SettingsMachines: FC<PageProps> = ({ state, machines, here }) => (
  <MachinesPage machines={machines}>
    <Fleet state={state} machines={machines} here={here} />
    <div className="mt-9 flex flex-col gap-8">
      <Release state={state} machines={machines} here={here} />
      <OtherHosts host={state.settings.host} />
      <Section title="GitHub tokens" sub="Store one GitHub login's token on the machines you choose. A machine's own page still sets a token for that machine alone.">
        <Tokens state={state} machines={machines} here={here} />
      </Section>
    </div>
  </MachinesPage>
);

function Fleet({ state, machines, here }: Pick<PageProps, "state" | "machines" | "here">) {
  const { listed, count, reorder, error } = useMachineOrder(machines);
  const sampleOf = useSamples(machines, state.records);
  const { now, sentOut } = useSentOut(limitTexts(state.settings.fleet_limits));
  const draft = useReviewDraft<Texts>(now, (a, b) => diff(a, b, defs));
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const access = settingAccess("fleet_limits", actingCoordinator(machines, here), state.protocols, state.protocol);
  const changes = diff(now, draft.values, defs);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);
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

  return (
    <>
      <div className="mt-8 flex flex-wrap items-center gap-x-6 gap-y-2">
        <h3 className="text-[17px] leading-6 font-semibold text-(--set-text)">{plural(machines.length, "machine")}</h3>
        <p className="min-w-0 flex-1 text-[13px] max-sm:order-last max-sm:basis-full text-(--set-muted)">
          {count >= 2 ? "Drag to reorder. " : ""}
          The first online machine coordinates the fleet.
        </p>
        <AccountsLink>AI accounts</AccountsLink>
      </div>
      {error && (
        <p role="alert" className="mt-3 text-[12px] text-(--set-err)">
          {error.message}
        </p>
      )}
      <div ref={root} className="@container mt-5 overflow-hidden rounded-xl border border-(--set-border) bg-(--set-card)">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-4 border-b border-(--set-border) bg-(--set-raised) py-4 pr-4 pl-4 @3xl:h-[97px] @3xl:flex-nowrap @3xl:gap-0 @3xl:py-0">
          <div className="min-w-0 flex-1 basis-full @3xl:basis-auto">
            <p className="flex items-center gap-2.5 text-[18px] leading-6 font-semibold text-(--set-text)">
              <StackIcon />
              All machines
            </p>
            <p className="mt-1.5 text-[13px] text-(--set-muted)">Live sessions and load per core</p>
          </div>
          <div className={`flex flex-wrap gap-x-5 gap-y-4 ${limitBlock} @3xl:flex-nowrap @3xl:gap-0`}>
            {limitFields.map((field) => {
              const mark = changeMark({ changed: changes.some((c) => c.key === field.key), stale: stale.includes(field.key) });
              return (
                <div key={field.key} {...mark.attributes} data-land={field.key} className={`flex flex-col gap-2.5 pl-2 @3xl:items-center @3xl:pr-0.5 @3xl:pl-0 ${limitColumn} ${mark.className}`}>
                  <span className="text-[12px] leading-4 font-medium whitespace-nowrap text-(--set-muted)">{columnLabel[field.key]}</span>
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
                </div>
              );
            })}
            <div className={`hidden flex-col gap-2.5 @3xl:flex ${providerColumn}`}>
              <span className="text-[12px] leading-4 font-medium text-(--set-muted)">AI providers</span>
              <span className="flex h-[30px] items-center text-[13px] font-medium text-(--set-text)">Signed in</span>
            </div>
          </div>
          <span className="hidden w-6 shrink-0 @3xl:block" />
        </div>
        <ol aria-label="Coordinator order" className="[--rail:color-mix(in_oklab,var(--set-accent-text)_70%,var(--set-card))]">
          {listed.map((machine, i) => (
            <MachineRow key={machine.id} machine={machine} position={i + 1} of={count} sample={sampleOf(machine.id)} providers={machineProviders(state, here, machine.id)} reorder={reorder} first={i === 0} last={i === listed.length - 1} />
          ))}
        </ol>
      </div>
      {refusals.map((r) => (
        <p key={r.message} className="mt-3 text-[12px] text-(--set-err)">
          {r.message}
        </p>
      ))}
      <LockedReason reason={access.editable ? undefined : access.reason} className="mt-3" />
      <div className="mt-4 flex flex-wrap items-center gap-x-9 gap-y-2 text-[13px] text-(--set-muted) [--rail:color-mix(in_oklab,var(--set-accent-text)_70%,var(--set-card))]">
        <span className="flex items-center gap-2.5">
          <FollowMark />
          Fleet default
        </span>
        <span className="flex items-center gap-2.5">
          <BranchIcon className="size-3.5 shrink-0 text-(--set-accent-text)" />
          Machine override
        </span>
        <span className="@3xl:ml-14">Set max sessions to 0 to pause new work.</span>
      </div>
      <ReviewBar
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
        <Section title="Release">
          <p className="flex items-center gap-2.5 pt-3.5 text-[13px] text-(--set-muted)">
            {same && <CheckIcon className="text-(--set-ok)" />}
            {text}
          </p>
        </Section>
      )}
      {clis.length > 0 && <CliUpdates machines={machines} held={state.held} />}
    </>
  );
}

function HostIcon() {
  return (
    <svg aria-hidden="true" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3" className="shrink-0 text-(--set-muted)">
      <rect x="1.7" y="2" width="12.6" height="5" rx="1.5" />
      <rect x="1.7" y="9" width="12.6" height="5" rx="1.5" />
      <path d="M4.3 4.5h.01M4.3 11.5h.01" strokeWidth="1.6" strokeLinecap="round" />
    </svg>
  );
}

function OtherHosts({ host }: { host: PageProps["state"]["settings"]["host"] }) {
  return (
    <Section title="Other hosts" sub="Hosts runs can build on besides the fleet.">
      <ul>
        {integrations.map((i) => (
          <li key={i.id}>
            <Link to="/settings/integrations/$integration" params={{ integration: i.id }} className="group flex items-center gap-3.5 py-3">
              <HostIcon />
              <span className="min-w-0 flex-1">
                <span className="block text-[13px] font-medium text-(--set-text)">{i.label}</span>
                <span className="mt-0.5 block truncate font-flow-mono text-[12px] text-(--set-dim)">{i.summary(host)}</span>
              </span>
              <ChevronIcon className="mr-1 -rotate-90 text-(--set-muted) group-hover:text-(--set-accent-text)" />
            </Link>
          </li>
        ))}
      </ul>
    </Section>
  );
}

function Tokens({ state, machines, here }: Pick<PageProps, "state" | "machines" | "here">) {
  const [open, setOpen] = useState(false);
  const [sending, setSending] = useState(false);
  return (
    <div className="pt-3.5">
      <Modal open={open} onOpenChange={(next) => setOpen(next || sending)} wide trigger={
          <button type="button" className={compactButton}>
            Store a token
          </button>
        } title="Token on every machine" description="One GitHub login's token, on the machines you choose.">
        <TokenEverywhere machines={machines} held={state.held} capabilities={state.capabilities} here={here} onSending={setSending} />
      </Modal>
    </div>
  );
}
