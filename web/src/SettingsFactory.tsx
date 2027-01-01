import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { Fragment, useId, useRef, useState, type FC, type ReactNode } from "react";
import { outlined } from "./AccountDialog";
import { ArrowUpRightIcon, InfoIcon, LineChevronIcon } from "./accountIcons";
import { factoryOverview, refusedField, saveFactorySettings, type FactoryOverview, type FactorySave, type FactorySettings, type PoolMode } from "./api";
import { numberIn } from "./dial";
import { factoryKey } from "./factory";
import { SettingInput, SettingPick, SettingSelect, type MemberLook } from "./SettingSelect";
import { ClaimBanner, Segmented, Stepper, UsageBar, type Slots } from "./FactoryDial";
import { AGENT_OPTIONS, CODEX_KEYS, codexEfforts, codexMissing, codexSent, everyFactoryField, factoryFields, factoryTexts, POOL_OPTIONS, reportedModels, type AgentChoice, type CodexTexts, type FactoryField, type FactoryGroup, type FactoryTexts } from "./factoryFields";
import { EFFORTS } from "./generated/limits";
import type { AgentHeldModel } from "./generated/wire";
import { hostOn } from "./factoryReadout";
import { couldNot } from "./labels";
import { useLanding } from "./landing";
import { MD, useMediaQuery } from "./media";
import { button } from "./Modal";
import { ModelPicker } from "./ModelPicker";
import { diff, type Refusal } from "./reviewDiff";
import { ReviewBar, useLeaveGuard, useReviewDraft } from "./ReviewBar";
import { SettingsFactoryStatus } from "./SettingsFactoryStatus";
import { changeMark, type PageProps } from "./SettingsRow";
import { categories } from "./settingsNav";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { spotOn } from "./settingSpots";
import { rightNow, slotRoom, type RightNow } from "./slots";

export function DefaultHelp({ help, value }: { help: ReactNode; value: string }) {
  return (
    <>
      {help} <span className="whitespace-nowrap">Default: {value}</span>
    </>
  );
}

export function UseDefault({ label, onUse, disabled = false, className = `${button} mt-1.5`, icon }: { label: string; onUse: () => void; disabled?: boolean; className?: string; icon?: ReactNode }) {
  return (
    <button type="button" disabled={disabled} aria-label={`Use default for ${label}`} className={className} onClick={onUse}>
      Use default
      {icon}
    </button>
  );
}

export function LockedReason({ reason, className = "mt-1" }: { reason: string | undefined; className?: string }) {
  return reason ? <p className={`text-xs text-(--set-muted) ${className}`}>{reason}</p> : null;
}

export function Locked({ access, children }: { access: Access; children: ReactNode }) {
  return (
    <>
      <fieldset disabled={!access.editable} className="m-0 min-w-0 border-0 p-0">
        {children}
      </fieldset>
      <LockedReason reason={access.editable ? undefined : access.reason} />
    </>
  );
}

type CodexOffer = Required<AgentHeldModel>[];

export function CodexControl({ part, id, values, models, member, onChange }: { part: keyof CodexTexts; id: string; values: CodexTexts; models: CodexOffer; member?: MemberLook; onChange: (patch: Partial<CodexTexts>) => void }) {
  const value = values[part];
  if (part === "agent") {
    return (
      <SettingSelect id={id} member={member} value={value} onChange={(e) => onChange({ agent: e.target.value as AgentChoice })} options={AGENT_OPTIONS.map((o) => ({ value: o.value, label: o.text }))} />
    );
  }
  if (part === "codex_model" && models.length === 0) {
    return <SettingInput id={id} member={member} value={value} onChange={(e) => onChange({ codex_model: e.target.value })} />;
  }
  const offered = part === "codex_model" ? models.map((m) => m.model) : codexEfforts(models, values.codex_model);
  const pick = (picked: string) => {
    if (part === "codex_effort") return onChange({ codex_effort: picked });
    const keeps = codexEfforts(models, picked).includes(values.codex_effort);
    onChange({ codex_model: picked, ...(!keeps && { codex_effort: "" }) });
  };
  return <OfferedSelect id={id} member={member} value={value} offered={offered} unset={part === "codex_model" ? CHOOSE_MODEL : "Choose an effort"} onPick={pick} />;
}

export const CHOOSE_MODEL = "Choose a model";

export function OfferedSelect({ id, value, offered, unset, member, onPick }: { id: string; member?: MemberLook; value: string; offered: readonly string[]; unset: string; onPick: (picked: string) => void }) {
  return (
    <SettingSelect id={id} member={member} value={value} onChange={(e) => onPick(e.target.value)} mono options={[{ value: "", label: unset }, ...[...offered, ...(value && !offered.includes(value) ? [value] : [])].map((o) => ({ value: o, label: o }))]} />
  );
}

const GROUPS: { group: FactoryGroup; title: string; sub?: string }[] = [
  { group: "runs", title: "Runs", sub: "What each run starts with, and how many run at once" },
  { group: "pool", title: "When the model pool is spent" },
  { group: "timing", title: "Timing" },
  { group: "agent", title: "Build agent", sub: "The Director always uses fable." },
];

const RELATED: { category: string; label: string }[] = [
  { category: "projects", label: "Project overrides" },
  { category: "machines", label: "Machine limits" },
  { category: "review-gate", label: "Review Gate" },
];

export function relatedSettings(pages: readonly { category: string }[]) {
  return RELATED.filter((link) => pages.some((page) => page.category === link.category));
}

const XL = "(min-width: 80rem)";

const card = `bg-(--set-card) ${outlined}`;
const phoneCard = "max-md:rounded-xl max-md:bg-(--set-card) max-md:outline-1 max-md:outline-offset-[-0.5px] max-md:outline-(--set-border)";

export const SettingsFactory: FC<PageProps> = ({ state, machines, here }) => {
  const id = useId();
  const access = settingAccess("factory", actingCoordinator(machines, here), state.protocols, state.protocol);
  const { data: overview, error } = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const wide = useMediaQuery(XL, true);
  const phone = !useMediaQuery(MD, true);
  const statuses = overview?.projects.map((p) => state.factory?.[p.id] ?? p.status ?? undefined);
  const now = statuses && rightNow(statuses);
  const room = overview && statuses ? slotRoom(overview.settings.max_runs, machines, statuses, overview.projects.some((p) => hostOn(state.settings, p.id))) : 0;
  const related = wide ? null : <RelatedSettings />;
  const intro = (
    <p id={`${id}-intro`} className="text-[13px] leading-[normal] text-(--set-muted) max-md:leading-[18px]">
      How every machine runs work. Shared by the whole fleet, so a change here applies everywhere.
    </p>
  );
  return (
    <section aria-labelledby={`${id}-title`} aria-describedby={`${id}-intro`} className="flex flex-col gap-6 max-md:gap-[26px] xl:-mt-px xl:flex-row xl:items-start xl:gap-8">
      <div className="flex min-w-0 flex-col gap-6 max-md:gap-[26px] xl:flex-1">
        <header className="flex flex-col gap-1.5">
          <h2 id={`${id}-title`} className="text-[22px] leading-[normal] font-semibold text-(--set-text) max-md:-mb-[11px] max-md:text-[26px] max-md:font-normal">
            Factory
          </h2>
          {!phone && intro}
        </header>
        {error && !overview && (
          <p role="alert" className="text-sm text-(--set-err)">
            {couldNot("read the factory settings", error)}
          </p>
        )}
        {!overview && !error && <p className="text-sm text-(--set-muted)">Loading…</p>}
        {overview && now ? <Form saved={overview.settings} access={access} models={reportedModels("codex", state.held, machines)} now={now} room={room} related={related} /> : related}
        <SettingsFactoryStatus state={state} machines={machines} here={here} overview={overview} />
      </div>
      <div className="flex flex-col gap-6 max-md:gap-[26px] xl:sticky xl:top-6 xl:w-[300px] xl:shrink-0 xl:gap-4">
        <RightNowPanel now={now} settings={overview?.settings} room={room} />
        <div className="flex flex-col gap-1.5 px-1 text-xs leading-[17px] text-(--set-dim)">
          <p className="flex gap-2.5">
            <InfoIcon size={14} />
            Changes apply to the next run claimed. Runs already going keep the settings they started with.
          </p>
          <p className="pl-6">The exception is a new model or effort: a run already going uses it for its next review or gate session, and a run on Claude also uses a new effort for its next build round.</p>
        </div>
        {wide && <RelatedSettings />}
        {phone && intro}
      </div>
    </section>
  );
};

function RelatedSettings() {
  const id = useId();
  return (
    <section aria-labelledby={id} className="border-(--set-border) md:border-t md:pt-3.5">
      <h3 id={id} className="px-0.5 text-sm leading-[normal] font-semibold text-(--set-text) max-md:text-[17px] max-md:font-normal">
        Related settings
      </h3>
      <ul className={`mt-3.5 flex flex-col gap-[13px] max-md:mt-[13px] max-md:gap-0 ${phoneCard}`}>
        {relatedSettings(categories).map(({ category, label }) => (
          <li key={category} className="max-md:relative max-md:not-last:after:absolute max-md:not-last:after:right-0 max-md:not-last:after:bottom-0 max-md:not-last:after:left-[15px] max-md:not-last:after:h-px max-md:not-last:after:bg-(--set-border)">
            <Link
              to="/settings/$category"
              params={{ category }}
              className="flex items-center justify-between rounded pr-5 pl-0.5 text-[13px] leading-4 font-semibold text-(--set-accent-text) hover:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-(--set-accent) max-md:h-[54px] max-md:px-[15px] max-md:text-[15px] max-md:font-normal max-md:text-(--set-text)"
            >
              {label}
              <ArrowUpRightIcon className="max-md:hidden" />
              <LineChevronIcon to="left" size={14} className="rotate-180 text-(--set-muted) md:hidden" />
            </Link>
          </li>
        ))}
      </ul>
    </section>
  );
}

function Fact({ label, value, note, warm = false }: { label: string; value: string; note?: string; warm?: boolean }) {
  return (
    <div className="flex items-end gap-2.5">
      <dt className="w-20 shrink-0 text-xs leading-[normal] text-(--set-muted)">{label}</dt>
      <dd className="flex min-w-0 items-end gap-2.5">
        <span className={`font-flow-mono text-xl leading-5 font-medium ${warm ? "text-(--set-warn)" : "text-(--set-text)"}`}>{value}</span>
        {note && <span className="text-[11px] leading-[normal] text-(--set-dim)">{note}</span>}
      </dd>
    </div>
  );
}

function RightNowPanel({ now, settings, room }: { now: RightNow | undefined; settings: FactorySettings | undefined; room: number }) {
  const dash = "–";
  const full = !!now && room > 0 && now.runs >= room;
  return (
    <aside aria-label="Right now" className={`rounded-[10px] p-4 ${card}`}>
      <h3 className="font-flow-mono text-[10px] leading-[normal] font-normal tracking-[1.5px] text-(--set-muted) uppercase">Right now</h3>
      <dl className="mt-3 flex flex-col gap-3">
        <Fact label="Slots" value={now && settings ? `${now.runs}/${room}` : dash} note={now && now.freeing > 0 ? `${now.freeing} freeing up` : undefined} warm={full} />
        <Fact label="Building" value={now ? String(now.building) : dash} note={now?.buildMinutes !== undefined ? `avg ${now.buildMinutes} min` : undefined} />
        <Fact label="Gate" value={now ? String(now.gates) : dash} note={settings ? `of ${settings.max_gates} allowed` : undefined} />
        <Fact label="Waiting" value={now ? String(now.waiting) : dash} note={now && now.blocked > 0 ? `+${now.blocked} blocked` : undefined} />
      </dl>
    </aside>
  );
}

function Group({ title, sub, carded, children }: { title: string; sub?: string; carded: boolean; children: ReactNode }) {
  const id = useId();
  const phone = !useMediaQuery(MD, true);
  const about = sub && (
    <p id={`${id}-sub`} className="text-xs leading-[normal] text-(--set-dim) max-md:mt-2 max-md:px-0.5">
      {sub}
    </p>
  );
  return (
    <section aria-labelledby={`${id}-title`} aria-describedby={sub ? `${id}-sub` : undefined} className="flex flex-col">
      <header className="flex flex-col gap-0.5 -mb-[0.5px] border-b border-(--set-border) pb-[7.5px] max-md:contents">
        <h3 id={`${id}-title`} className="text-[13px] leading-[normal] font-semibold text-(--set-text) max-md:mb-[13px] max-md:px-0.5 max-md:text-[17px] max-md:font-normal">
          {title}
        </h3>
        {!phone && about}
      </header>
      <div className={carded ? phoneCard : ""}>{children}</div>
      {phone && about}
    </section>
  );
}

function helpText({ help, aside }: FactoryField): ReactNode {
  if (!aside) return help;
  const [before, after] = help.split(aside);
  return (
    <>
      {before}
      <span>{aside}</span>
      {after}
    </>
  );
}

type RowShape = "line" | "tall" | "field";

const SHAPES: Record<RowShape, { row: string; label: string; control: string }> = {
  line: { row: "max-md:items-center", label: "max-md:flex-1", control: "max-md:max-w-[62%]" },
  tall: { row: "max-md:flex-col max-md:items-stretch max-md:gap-1.5", label: "", control: "max-md:w-full" },
  field: { row: "max-md:flex-col max-md:items-stretch max-md:gap-0", label: "", control: "max-md:w-full max-md:items-stretch" },
};

function FactoryRow({ def, htmlFor, changed, stale, waits = false, note, children }: { def: FactoryField; htmlFor?: string; changed: boolean; stale: boolean; waits?: boolean; note?: ReactNode; children: ReactNode }) {
  const id = useId();
  const [open, setOpen] = useState(false);
  const mark = changeMark({ changed, stale });
  const shape = def.kind === "effort" ? "tall" : def.kind === "select" ? "field" : "line";
  const look = SHAPES[shape];
  const field = shape === "field";
  const name = `max-md:max-w-[calc(100%-32px)] text-[13px] leading-[normal] font-medium text-(--set-text) ${field ? "max-md:font-normal max-md:text-(--set-muted)" : "max-md:text-[15px] max-md:font-normal"}`;
  return (
    <div
      {...mark.attributes}
      data-land={def.key}
      className={`relative flex gap-6 pt-[13.75px] pb-[14.25px] pl-3 after:absolute after:right-0 after:-bottom-[0.5px] after:left-3 after:h-px after:bg-(--set-border) max-md:gap-3 max-md:last:after:hidden md:-ml-3.5 md:flex-wrap md:items-center ${field ? "max-md:-ml-0.5 max-md:pt-0 max-md:pb-0 max-md:pl-0.5" : "max-md:min-h-[54px] max-md:pt-[5px] max-md:pb-[5px] max-md:pr-[15px] max-md:pl-[13px]"} ${look.row} ${mark.className}`}
    >
      <div className={`min-w-0 max-md:flex max-md:flex-wrap max-md:items-center max-md:gap-x-1 md:flex-1 md:basis-56 ${look.label}`}>
        {htmlFor ? (
          <label htmlFor={htmlFor} className={`block ${name}`}>
            {def.label}
          </label>
        ) : (
          <div className={name}>{def.label}</div>
        )}
        {def.help && (
          <>
            <button
              type="button"
              data-term
              aria-label={`About ${def.label}`}
              aria-expanded={open}
              aria-controls={`${id}-help`}
              onClick={() => setOpen(!open)}
              className="-my-1 grid size-7 place-items-center rounded-md text-(--set-dim) focus-visible:outline-2 focus-visible:outline-(--set-accent) md:hidden"
            >
              <InfoIcon size={14} />
            </button>
            <p id={`${id}-help`} className={`mt-[3px] text-xs leading-[17px] text-(--set-dim) max-md:mb-1 max-md:w-full ${open ? "" : "max-md:hidden"}`}>
              {helpText(def)}
            </p>
          </>
        )}
      </div>
      <div className={`flex min-w-0 flex-col items-end gap-1.5 md:ml-auto md:w-[340px] md:max-w-full ${look.control}`}>
        {children}
        {note}
      </div>
      {waits && <p className="mt-2.5 text-sm leading-[19px] text-(--set-muted) md:hidden">Matching issues wait until an account is available.</p>}
    </div>
  );
}

function Form({ saved, access, models, now: live, room, related }: { saved: FactorySettings; access: Access; models: CodexOffer; now: RightNow; room: number; related: ReactNode }) {
  const client = useQueryClient();
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "factory", spotOn("factory"));
  const [refusals, setRefusals] = useState<Refusal[]>([]);

  const now = factoryTexts(saved);
  const draft = useReviewDraft(now, (a, b) => diff(a, b, everyFactoryField), (key, value) => diff(now, { ...now, [key]: value }, everyFactoryField).length === 0);
  const { values } = draft;
  const rows = factoryFields(now, values);
  const changes = diff(now, values, rows);
  const stale = changes.map((c) => c.key).filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const set = <K extends keyof FactoryTexts>(key: K, value: FactoryTexts[K]) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => x.key !== key));
    draft.set({ [key]: value } as Partial<FactoryTexts>);
  };

  const setCodex = (patch: Partial<CodexTexts>) => {
    if (!access.editable) return;
    setRefusals((r) => r.filter((x) => !(CODEX_KEYS as readonly (string | undefined)[]).includes(x.key)));
    draft.set(patch);
  };

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const save = async (): Promise<Refusal[]> => {
    const next: FactorySave = {
      paused: values.paused,
      pool: values.pool,
      model: values.model.trim(),
      effort: values.effort.trim(),
      max_runs: numberIn(values.max_runs),
      max_gates: numberIn(values.max_gates),
      poll_seconds: numberIn(values.poll_seconds),
      feedback_seconds: numberIn(values.feedback_seconds),
      ...codexSent(values, "agent" in draft.edits),
    };
    const refuse = (found: Refusal[]) => {
      setRefusals(found);
      return found;
    };
    const missing = codexMissing(values);
    if (missing) return refuse([{ key: missing, message: "Choose a Codex model and an effort for builds." }]);
    const sent = Object.keys(draft.edits) as (keyof FactoryTexts)[];
    const settle = draft.send(sent);
    try {
      const answer = await saveFactorySettings(next, saved.codex, saved.project_defaults);
      client.setQueryData<FactoryOverview>(factoryKey, (old) => old && { ...old, settings: answer });
      const answered = factoryTexts(answer);
      settle(Object.fromEntries(sent.map((key) => [key, answered[key]])) as Partial<FactoryTexts>);
      void client.invalidateQueries({ queryKey: factoryKey });
      return refuse([]);
    } catch (e) {
      settle({});
      const named = refusedField(e, [...everyFactoryField.map((d) => d.key), "codex"]);
      return refuse([{ key: named === "codex" ? "codex_model" : named, message: e instanceof Error ? e.message : "The settings were not saved." }]);
    }
  };

  const noteFor = (key: keyof FactoryTexts, def: FactoryField) => {
    const note = refusals.find((r) => r.key === key);
    const shown = def.show ? def.show(now[key]) : now[key];
    if (!note && !stale.includes(key)) return undefined;
    return <p className={`text-xs ${note ? "text-(--set-err)" : "text-(--set-warn)"}`}>{note ? note.message : `This changed elsewhere, to ${String(shown) || "empty"}, since you edited it.`}</p>;
  };

  const control = (def: FactoryField) => {
    const key = def.key;
    const at = `${id}-${key}`;
    const name = def.name !== undefined && def.name !== def.label ? { "aria-label": def.name } : {};
    if (def.kind === "select")
      return (
        <SettingSelect id={at} member="field" width="w-full md:w-[300px]" value={values.pool} onChange={(e) => set("pool", e.target.value as PoolMode)} options={POOL_OPTIONS.map((o) => ({ value: o.value, label: o.text }))} {...name} />
      );
    if (def.kind === "model")
      return (
        <ModelPicker
          model={values.model}
          onModel={(model) => set("model", model)}
          disabled={!access.editable}
          trigger={() => (
            <SettingPick id={at} member="drawn" className="pl-2.5! md:w-40" {...name}>
              {values.model}
            </SettingPick>
          )}
        />
      );
    if (def.kind === "effort") return <Segmented look="drawn" id={at} label={def.label} options={EFFORTS} value={values.effort} text={(effort) => (EFFORTS.includes(effort) ? effort : `${effort} (not a known effort)`)} onChange={(effort) => set("effort", effort)} />;
    if (key === "agent" || key === "codex_model" || key === "codex_effort") return <CodexControl part={key} id={at} values={values} models={models} member="drawn" onChange={setCodex} />;
    if (def.numeric) {
      const going = def.uses === "runs" ? live.runs : live.gates;
      return (
        <Stepper look="drawn" id={at} name={def.name ?? def.label} value={values[key] as string} saved={now[key] as string} step={def.step ?? 1} unit={def.unit} scale={def.scale} onChange={(value) => set(key, value)}>
          {def.uses && <UsageBar used={going} of={numberIn(values[key] as string)} words={`${going} ${def.uses === "runs" ? "going" : "checking"} now`} warm={def.uses === "gates"} />}
          {def.uses && values[key] !== "" && numberIn(values[key] as string) === 0 && <p className="text-xs text-(--set-warn)">{def.uses === "runs" ? "No run starts while this is 0." : "No gate starts while this is 0."}</p>}
        </Stepper>
      );
    }
    return <SettingInput id={at} member="drawn" value={values[key] as string} onChange={(e) => set(key, e.target.value)} {...name} />;
  };

  const claims = everyFactoryField.find((def) => def.key === "paused");
  const summary = `${live.runs} of ${now.max_runs} runs going · ${live.gates} of ${now.max_gates} gates checking`;
  const looks = now.paused ? "" : ` · looks for issues every ${now.poll_seconds} s`;
  const slots: Slots = { room, runs: live.runs, building: live.building, reviewing: live.gates, freeing: live.freeing };

  return (
    <>
      <div ref={root} className="flex flex-col gap-6 max-md:gap-[26px]">
        <div>
          <ClaimBanner id={`${id}-paused`} paused={values.paused} summary={`${summary}${looks}`} slots={slots} changed={changes.some((c) => c.key === "paused")} stale={stale.includes("paused")} note={claims && noteFor("paused", claims)} disabled={!access.editable} onChange={(paused) => set("paused", paused)} />
          <LockedReason reason={access.editable ? undefined : access.reason} className="mt-2" />
        </div>
        {GROUPS.map(({ group, title, sub }) => (
          <Fragment key={group}>
            {group === "agent" && related}
            <Group title={title} sub={sub} carded={group !== "pool"}>
              {rows
                .filter((def) => def.group === group)
                .map((def) => (
                  <FactoryRow
                    key={def.key}
                    def={def}
                    htmlFor={def.kind === "effort" ? undefined : `${id}-${def.key}`}
                    changed={changes.some((c) => c.key === def.key)}
                    stale={stale.includes(def.key)}
                    waits={def.key === "pool" && values.pool === "defer_bulk"}
                    note={noteFor(def.key, def)}
                  >
                    <fieldset disabled={!access.editable} className={`m-0 flex max-w-full min-w-0 justify-end border-0 p-0 ${def.kind === "select" ? "max-md:w-full" : ""}`}>
                      {control(def)}
                    </fieldset>
                  </FactoryRow>
                ))}
            </Group>
          </Fragment>
        ))}
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={discard} stale={stale} onLook={draft.look} />
    </>
  );
}
