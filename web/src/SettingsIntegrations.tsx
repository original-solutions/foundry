import { Link } from "@tanstack/react-router";
import { useId, useRef, useState, type FC, type ReactNode } from "react";
import { outlined } from "./AccountDialog";
import { ApiError, saveVimsHost, type VimsHost } from "./api";
import type { MachineView } from "./fleet";
import { integrationOf, vimsFields, vimsSettings, vimsTexts, type IntegrationId, type VimsTexts } from "./integrations";
import { useLanding } from "./landing";
import { diff, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { actingCoordinator, settingAccess } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { changeMark, Page, type PageProps } from "./SettingsRow";
import { spotOn } from "./settingSpots";
import { VimsCapacity } from "./VimsCapacity";
import { ChevronRightIcon } from "./workflowIcons";

const VCPU_MAX = 4294967295;

type TextKey = Exclude<keyof VimsTexts, "relay">;

const shortHelp: Record<keyof VimsTexts, string> = {
  login: "Vims account for new runs",
  vcpu_limit: "Maximum pool size",
  relay: "Route through the relay",
};

const panel = `min-w-0 md:rounded-[10px] md:bg-(--set-card) md:px-6 md:pt-[21px] md:outline-1 md:outline-offset-[-0.5px] md:outline-(--set-border) md:outline-solid`;
const onPhone = "max-md:rounded-xl max-md:bg-(--set-card) max-md:outline-1 max-md:outline-offset-[-0.5px] max-md:outline-(--set-border) max-md:outline-solid";
const heading = "text-[17px] leading-[normal] font-semibold text-(--set-text) max-md:px-0.5 max-md:font-normal";
const under = "mt-1.5 text-[13px] leading-[normal] font-medium text-(--set-muted)";
const button = `flex h-[34px] items-center justify-center rounded-md bg-(--set-card) text-[13px] leading-[normal] font-semibold whitespace-nowrap text-(--set-text) hover:bg-(--set-raised) ${outlined}`;

const normal = (t: VimsTexts): VimsTexts => ({ login: t.login.trim(), vcpu_limit: t.vcpu_limit.trim(), relay: t.relay });

export function refusalKey(field: string | undefined): keyof VimsTexts | undefined {
  return field === "login" || field === "vcpu_limit" || field === "relay" ? field : undefined;
}

export const SettingsIntegrations: FC<PageProps & { integration: string }> = ({ state, machines, here, integration }) => {
  const found = integrationOf(integration);
  if (!found)
    return (
      <Page title={integration} intro={`No integration ${integration}`}>
        <Link to="/settings/integrations/$integration" params={{ integration: "vims" }} className="inline-block text-sm text-sky-300 hover:underline">
          Settings → Vims
        </Link>
      </Page>
    );
  const Form = pages[found.id as IntegrationId];
  return <Form state={state} machines={machines} here={here} title={found.label} intro={found.intro} />;
};

function VimsForm({ state, machines, here, title, intro }: FormProps) {
  const access = settingAccess("host", actingCoordinator(machines, here), state.protocols, state.protocol);
  const reason = access.editable ? undefined : access.reason;
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "vims", spotOn("vims"));
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [answered, setAnswered] = useState<{ value: VimsHost; seq: number }>();
  const saved = answered && answered.seq === state.settings.seq ? answered.value : vimsSettings(state.settings.host);
  const now = vimsTexts(saved);
  const compare = (a: VimsTexts, b: VimsTexts) => diff(normal(a), normal(b), vimsFields);
  const draft = useReviewDraft(now, compare, (key, value) => compare(now, { ...now, [key]: value }).length === 0);
  const { values } = draft;
  const changes = compare(now, values);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = <K extends keyof VimsTexts>(key: K, value: VimsTexts[K]) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== key && x.key !== undefined));
    draft.set({ [key]: value } as Partial<VimsTexts>);
  };
  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const refuse = (found: Refusal[]) => {
      setRefusals(found);
      return found;
    };
    if (!access.editable) return refuse([{ message: access.reason }]);
    const limit = values.vcpu_limit.trim() === "" ? NaN : Number(values.vcpu_limit);
    if (!Number.isInteger(limit) || limit < 1) return refuse([{ key: "vcpu_limit", message: "The vCPU limit must be a whole number, 1 or more" }]);
    if (limit > VCPU_MAX) return refuse([{ key: "vcpu_limit", message: `The vCPU limit must be a whole number, 1 or more, and at most ${VCPU_MAX.toLocaleString("en-US")}` }]);
    const sent = Object.keys(draft.edits) as (keyof VimsTexts)[];
    const settle = draft.send(sent);
    try {
      const answer = await saveVimsHost({ login: values.login.trim(), vcpu_limit: limit, relay: values.relay });
      setAnswered({ value: answer, seq: state.settings.seq });
      const landed = vimsTexts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])) as Partial<VimsTexts>);
      return refuse([]);
    } catch (e) {
      settle({});
      const message = e instanceof Error ? e.message : "The settings were not saved.";
      return refuse([{ key: refusalKey(e instanceof ApiError ? e.field : undefined), message }]);
    }
  };

  return (
    <>
      <section aria-labelledby={`${id}-title`} aria-describedby={`${id}-sub`} className="relative flex flex-col">
        <header className="md:pr-[226px]">
          <h2 id={`${id}-title`} className="text-[24px] leading-[normal] font-normal text-(--set-text) max-md:px-px max-md:text-[26px]">
            {title}
          </h2>
          <p id={`${id}-sub`} className="mt-2.5 text-[14px] leading-[normal] font-medium text-(--set-muted) max-md:hidden">Integrations / Extra capacity for GitHub projects when the fleet is full.</p>
        </header>
        <Link to="/settings/$category" params={{ category: "projects" }} className={`${button} md:absolute md:top-2.5 md:right-0.5 md:w-[208px] max-md:order-1 max-md:mt-3 max-md:h-[46px] max-md:rounded-[9px] max-md:text-[14px]`}>
          <span>
            Project overflow
            <Arrow />
          </span>
        </Link>
        <div ref={root} className="mt-[38px] max-md:mt-3.5">
          <VimsCapacity state={state} limit={saved.vcpu_limit} />
          <div className="mt-[29px] grid grid-cols-1 items-start gap-5 max-md:mt-[26px] max-md:gap-[26px] min-[1180px]:grid-cols-[minmax(0,514fr)_minmax(0,566fr)]">
            <section aria-labelledby={`${id}-host`} className={`${panel} md:pb-[21px]`}>
              <h3 id={`${id}-host`} className={heading}>
                Host settings
              </h3>
              <p className={`${under} max-md:hidden`}>Shared by the fleet.</p>
              {refusals
                .filter((r) => r.key === undefined && r.message)
                .map((r) => (
                  <p key={r.message} role="alert" className="mt-2 text-xs text-red-400">
                    {r.message}
                  </p>
                ))}
              <div className="md:mt-5 max-md:mt-3.5">
                {vimsFields.map((def) => {
                  const key = def.key;
                  const control = `${id}-${key}`;
                  const note = refusals.find((r) => r.key === key);
                  const isStale = stale.includes(key);
                  const described = `${control}-help ${control}-note`;
                  return (
                    <HostRow
                      key={key}
                      name={key}
                      label={def.name}
                      control={control}
                      changed={changes.some((c) => c.key === key)}
                      stale={isStale}
                      note={
                        <>
                          {(note || isStale) && (
                            <p role={note ? "alert" : undefined} className={`mt-1 text-xs ${note ? "text-red-400" : "text-amber-300"}`}>
                              {note ? note.message : `This changed elsewhere, to ${def.show ? def.show(now[key]) : String(now[key])}, since you edited it.`}
                            </p>
                          )}
                          <LockedReason reason={reason} />
                        </>
                      }
                    >
                      {def.kind === "switch" ? (
                        <span className="relative flex h-[26px] w-20 items-start justify-between">
                          <input
                            id={control}
                            type="checkbox"
                            aria-describedby={described}
                            checked={values.relay}
                            disabled={!access.editable}
                            onChange={(e) => set("relay", e.target.checked)}
                            className="peer absolute inset-0 z-10 m-0 size-full cursor-pointer opacity-0 disabled:cursor-not-allowed"
                          />
                          <span aria-hidden="true" className="mt-1 text-[14px] leading-[normal] font-semibold text-(--set-muted)">
                            {values.relay ? "On" : "Off"}
                          </span>
                          <span
                            aria-hidden="true"
                            className={`h-[26px] w-[46px] rounded-[13px] p-[3px] outline-1 outline-offset-[-0.5px] outline-solid peer-focus-visible:ring-2 peer-focus-visible:ring-(--set-accent-text) peer-disabled:opacity-50 ${values.relay ? "bg-(--set-accent) outline-(--set-accent)" : "bg-(--set-bg) outline-(--set-dim)"}`}
                          >
                            <span className={`block size-5 rounded-full ${values.relay ? "ml-5 bg-(--set-on-accent)" : "bg-(--set-muted)"}`} />
                          </span>
                        </span>
                      ) : (
                        <input
                          id={control}
                          autoComplete="off"
                          spellCheck={false}
                          aria-describedby={described}
                          {...(def.numeric ? { type: "number", inputMode: "numeric" as const } : {})}
                          value={values[key as TextKey]}
                          disabled={!access.editable}
                          onChange={(e) => set(key as TextKey, e.target.value)}
                          className={`h-[34px] w-full min-w-0 [appearance:textfield] rounded-md bg-(--set-card) px-2 text-center text-[13px] leading-[normal] font-semibold text-(--set-text) focus:outline-(--set-accent-text) disabled:opacity-60 max-md:h-[49px] max-md:rounded-[9px] max-md:px-3.5 max-md:text-left max-md:text-[15px] max-md:font-medium [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none ${outlined}`}
                        />
                      )}
                    </HostRow>
                  );
                })}
              </div>
            </section>
            <section aria-labelledby={`${id}-tokens`} className={`${panel} md:pb-5 min-[1180px]:row-span-2`}>
              <h3 id={`${id}-tokens`} className={heading}>
                Tokens by machine
              </h3>
              <p className={`${under} max-md:mt-[13px] max-md:px-0.5 max-md:text-[14px] max-md:leading-[19px] max-md:font-normal`}>
                Each machine keeps its own <span className="max-md:hidden">Vims </span>token.
              </p>
              <ul aria-label="Vims token on each machine" className={`md:mt-5 md:border-b md:border-(--set-border) max-md:mt-[13px] ${onPhone}`}>
                {machines
                  .filter((m) => m.listed)
                  .map((m) => (
                    <TokenRow key={m.id} machine={m} held={state.held[m.id]?.vims} />
                  ))}
              </ul>
            </section>
          </div>
        </div>
        <div role="note" aria-label="About these settings" className="mt-7 flex max-w-[760px] flex-col gap-1.5 px-px text-[13px] leading-[19px] text-(--set-muted) max-md:order-2 max-md:mt-6">
          <p>{intro}</p>
          {vimsFields.map((def) => (
            <p key={def.key}>
              <span className="font-semibold text-(--set-text)">{def.name}</span> {def.help}
            </p>
          ))}
          <p>
            <span className="font-semibold text-(--set-text)">Token</span> Each machine keeps its own Vims token. Set it on the machine's page, under Kept on this machine.
          </p>
        </div>
      </section>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}

const Arrow = () => (
  <span aria-hidden="true" className="whitespace-pre max-md:hidden">
    {" →"}
  </span>
);

function HostRow({ name, label, control, changed, stale, note, children }: { name: keyof VimsTexts; label: string; control: string; changed: boolean; stale: boolean; note: ReactNode; children: ReactNode }) {
  const mark = changeMark({ changed, stale });
  const card = name === "relay";
  const line = "before:absolute before:top-0 before:right-0 before:left-3 before:h-px before:bg-(--set-border) max-md:before:hidden";
  const last = "md:after:absolute md:after:right-0 md:after:-bottom-px md:after:left-3 md:after:h-px md:after:bg-(--set-border)";
  const phone = card ? `max-md:mt-4 max-md:min-h-[69px] max-md:pr-[15px] max-md:pl-[13px] max-md:pt-3 max-md:pb-[14px] ${onPhone}` : "max-md:mt-4 max-md:first:mt-0 max-md:border-l-0";
  return (
    <div {...mark.attributes} data-land={name} className={`relative md:min-h-[69px] md:pb-[13px] md:-ml-3.5 md:pl-3 md:pt-[13px] ${line} ${card ? last : ""} ${phone} ${mark.className}`}>
      <div className={`flex items-start justify-between gap-4 ${card ? "" : "max-md:flex-col max-md:items-stretch max-md:gap-[7px]"}`}>
        <div className="min-w-0">
          <label htmlFor={control} className={`block text-[15px] leading-[normal] font-semibold text-(--set-text) ${card ? "max-md:font-normal" : "max-md:px-0.5 max-md:text-[13px] max-md:font-normal max-md:text-(--set-muted)"}`}>
            {label}
          </label>
          <p id={`${control}-help`} className={`mt-1.5 text-[13px] leading-[normal] text-(--set-muted) ${card ? "max-md:text-[12.5px]" : "max-md:sr-only"}`}>
            {shortHelp[name]}
            {card && <span className="md:hidden">.</span>}
          </p>
        </div>
        <div className={`shrink-0 ${card ? "mt-2 max-md:mt-[9px]" : "mt-1 w-[180px] max-md:mt-0 max-md:w-full"}`}>{children}</div>
      </div>
      <div id={`${control}-note`}>{note}</div>
    </div>
  );
}

function TokenRow({ machine, held }: { machine: MachineView; held: boolean | null | undefined }) {
  const missing = held === false;
  const known = held === true || missing;
  return (
    <li className="relative flex min-h-[69px] items-start justify-between gap-4 border-t border-(--set-border) pt-3 pb-3 max-md:ml-[15px] max-md:min-h-[54px] max-md:gap-0 max-md:pr-[15px] max-md:items-center max-md:py-0 max-md:first:border-t-0">
      <div className="min-w-0 max-md:flex max-md:flex-1 max-md:items-center max-md:justify-between max-md:gap-3">
        <span className="block truncate text-[15px] leading-[normal] font-semibold text-(--set-text) max-md:font-normal">{machine.name}</span>
        <span className={`mt-1.5 block text-[13px] leading-[normal] text-(--set-muted) max-md:mt-0 max-md:shrink-0 max-md:text-[14px] ${missing ? "max-md:sr-only" : ""} ${held === true ? "max-md:text-(--set-ok-text)" : ""}`}>
          {known ? missing ? "No token stored" : <><span className="max-md:hidden">Token </span><span className="max-md:capitalize">set</span></> : "unknown"}
        </span>
      </div>
      <Link
        to="/settings/machines/$machine"
        params={{ machine: machine.id }}
        hash="vims"
        aria-label={`${missing ? "Set" : "Manage"} token on ${machine.name}`}
        className="flex shrink-0 items-center text-[13px] leading-[normal] font-semibold whitespace-nowrap text-(--set-text) max-md:text-[14px] max-md:font-normal max-md:text-(--set-accent-text) max-md:after:absolute max-md:after:inset-0 max-md:focus-visible:outline-none max-md:focus-visible:after:rounded-md max-md:focus-visible:after:ring-2 max-md:focus-visible:after:ring-(--set-accent-text) md:mt-1 md:h-[34px] md:w-[180px] md:justify-center md:rounded-md md:bg-(--set-card) md:outline-1 md:outline-offset-[-0.5px] md:outline-(--set-border) md:outline-solid md:hover:bg-(--set-raised)"
      >
        <span className={missing ? "" : "max-md:hidden"}>
          {missing ? "Set token" : "Manage"}
          <Arrow />
        </span>
        {missing && (
          <span aria-hidden="true" className="ml-1 text-(--set-muted) md:hidden">
            <ChevronRightIcon />
          </span>
        )}
      </Link>
    </li>
  );
}

type FormProps = { state: PageProps["state"]; machines: MachineView[]; here: string | undefined; title: string; intro: string };

const pages: Record<IntegrationId, FC<FormProps>> = { vims: VimsForm };
