import { useQueries, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, useRef, useState, type ReactNode } from "react";
import { focusRing, outlined } from "./AccountDialog";
import { plainButton } from "./AddAccount";
import { refusedField, type Project, type SharedSettings } from "./api";
import { factoryWatched } from "./factoryReadout";
import { BUILT_IN_NOT_YET } from "./generated/limits";
import type { ReviewGateView } from "./generated/rest";
import { onGithub } from "./integrations";
import { projectSpot } from "./landing";
import { readFactoryConfig } from "./ProjectFactoryConfig";
import { ReviewBar, useLeaveGuard, useWholeFormDraft } from "./ReviewBar";
import { gateChanges, gatePatch, gateValues, onKey, promptKey, questionOf, reviewGateKey, sameText, saveReviewGate, useReviewGate, type GateValues } from "./reviewGateApi";
import { actingCoordinator, settingAccess, type Access } from "./settingAccess";
import { LockedReason } from "./SettingsFactory";
import { changeMark, Page, type PageProps } from "./SettingsRow";
import { Switch } from "./Switch";
import { BuiltInReviewIcon, ChevronRightIcon, ResetIcon, WarningIcon } from "./workflowIcons";

const INTRO = "Each persona reads every pull request with its own question. All of them run at the same time.";
const BUILT_IN = "Foundry reviews pull requests itself. Off uses the review-gate checkout on each machine.";
const WARNING = "Every review depends on this text. An edit can let bad changes merge or stop reviews from finishing. If it breaks, reset it.";

const TEXTS = [
  { key: "shared", name: "Shared rules", says: "Every persona gets these after its own prompt." },
  { key: "checker", name: "Checker", says: "Joins duplicate findings and drops the ones it can show are wrong." },
] as const;

const UNREAD = "These settings could not be read again. Press Try again at the top of the page before you save.";
const READING = "Reading these settings again…";

const CONFIG_KEPT_MS = 5 * 60_000;

const card = `overflow-hidden rounded-[10px] bg-(--set-card) ${outlined}`;

export function SettingsReviewGate({ state, machines, here }: PageProps) {
  const read = useReviewGate(state.settings.seq);
  const access = settingAccess("review_gate", actingCoordinator(machines, here), state.protocols, state.protocol);
  return (
    <div className="md:-mt-px">
      <Page title="Review Gate" intro={INTRO}>
        <div className="flex flex-col gap-7 md:mt-7">
          {read.error && (
            <div role="alert" className="flex flex-wrap items-center gap-3 text-[13px] leading-[18px] text-(--set-err)">
              <p>Could not read the Review Gate settings: {read.error.message}</p>
              <button type="button" onClick={() => void read.refetch()} className={`${plainButton} max-md:h-11 ${focusRing}`}>
                Try again
              </button>
            </div>
          )}
          {read.view ? (
            <Gate view={read.view} settings={state.settings} access={access} behind={read.behind ? (read.error ? UNREAD : READING) : undefined} />
          ) : (
            !read.error && (
              <p role="status" className="text-[13px] leading-[18px] text-(--set-muted)">
                Loading the personas…
              </p>
            )
          )}
        </div>
      </Page>
    </div>
  );
}

function Gate({ view, settings, access, behind }: { view: ReviewGateView; settings: SharedSettings; access: Access; behind?: string }) {
  const queries = useQueryClient();
  const title = useId();
  const why = useId();
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const now = gateValues(view);
  const draft = useWholeFormDraft<GateValues>(now, (a, b) => gateChanges(view, a, b));
  const { values } = draft;
  const changes = gateChanges(view, now, values);
  const keys = changes.map((c) => c.key);
  const stale = keys.filter((key) => draft.moved.has(key));
  useLeaveGuard(changes.length > 0);

  const locked = !access.editable;
  const switches = new Set(view.personas.map(({ id }) => onKey(id)));
  const edit = (key: string, value: boolean | string) => {
    draft.set({ [key]: value });
    draft.setRefusals((found) => found.filter((one) => one.key !== key && !(switches.has(key) && switches.has(one.key ?? ""))));
  };
  const toggle = (key: string) =>
    setOpen((was) => {
      const next = new Set(was);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  const save = async () => {
    const found = await draft.submit({
      request: () => saveReviewGate(gatePatch(view, values, keys)),
      read: gateValues,
      onSaved: (answer) => queries.setQueriesData({ queryKey: reviewGateKey }, answer),
      refusedKey: (e) => refusedField(e, keys),
      unsaved: "The Review Gate settings were not saved.",
    });
    setOpen((was) => new Set([...was, ...found.flatMap(({ key }) => key ?? [])]));
    return found;
  };

  const about = (...of: string[]): RowState => ({
    changed: of.some((key) => keys.includes(key)),
    stale: of.some((key) => stale.includes(key)),
    refusals: draft.refusals.flatMap(({ key, message }) => (key !== undefined && of.includes(key) ? [message] : [])),
  });
  const prompt = (key: string, standard: string) => ({
    value: String(values[key]),
    standard,
    refused: draft.refusals.some((one) => one.key === key),
    locked,
    open: open.has(key),
    onToggle: () => toggle(key),
    onChange: (text: string) => edit(key, text),
  });
  const on = view.personas.filter(({ id }) => values[onKey(id)]).length;
  const builtIn = values.built_in === true;
  const builtInMark = changeMark({ ...about("built_in"), edge: "inset" });
  const notYet = !view.built_in;

  return (
    <>
      {!access.editable && <LockedReason reason={access.reason} className="" />}
      <div {...builtInMark.attributes} className={`flex items-center gap-4 rounded-[10px] bg-(--set-raised) px-5 py-[18px] max-md:bg-(--set-card) max-md:px-4 ${outlined} ${builtInMark.className}`}>
        <BuiltInReviewIcon className="text-(--set-accent-text) max-md:hidden" />
        <div className="flex min-w-0 flex-1 flex-col gap-[5px] leading-[normal]">
          <span className="text-[15px] font-semibold text-(--set-text)">Built-in review</span>
          <span className="text-[13px] text-(--set-muted)">{BUILT_IN}</span>
          {notYet && (
            <span id={why} className="text-[13px] text-(--set-muted)">
              {BUILT_IN_NOT_YET}
            </span>
          )}
          <RowNotes {...about("built_in")} />
        </div>
        <span aria-hidden="true" className={`text-sm leading-[normal] font-semibold max-md:hidden ${builtIn ? "text-(--set-ok-text)" : "text-(--set-muted)"}`}>
          {builtIn ? "On" : "Off"}
        </span>
        <Switch label="Built-in review" tone="gate" describedBy={notYet ? why : undefined} checked={builtIn} disabled={locked || notYet} onChange={(next) => edit("built_in", next)} />
      </div>
      <ReplacedByCouncil settings={settings} />
      <section aria-labelledby={title} className="flex flex-col gap-3.5">
        <div className="flex items-end justify-between gap-4 leading-[normal]">
          <h3 id={title} className="text-lg leading-[normal] font-semibold text-(--set-text)">
            Personas
          </h3>
          <p className="text-[13px] text-(--set-muted)">{`${on} of ${view.personas.length} on`}</p>
        </div>
        <ul aria-labelledby={title} className={`flex flex-col divide-y divide-(--set-border) ${card}`}>
          {view.personas.map(({ id, name, default_prompt }) => (
            <PromptRow
              key={id}
              as="li"
              name={name}
              says={questionOf(String(values[promptKey(id)]))}
              dim={!values[onKey(id)]}
              row={about(onKey(id), promptKey(id))}
              prompt={prompt(promptKey(id), default_prompt)}
              control={<Switch label={name} tone="gate" checked={values[onKey(id)] === true} disabled={locked} onChange={(next) => edit(onKey(id), next)} />}
            />
          ))}
        </ul>
      </section>
      <div className="flex flex-col gap-3 max-md:-mt-3.5">
        {TEXTS.map(({ key, name, says }) => (
          <div key={key} className={card}>
            <PromptRow name={name} says={says} warning={WARNING} row={about(key)} prompt={prompt(key, view[key].default_prompt)} />
          </div>
        ))}
      </div>
      <ReviewBar changes={changes} onSave={save} onDiscard={draft.discard} stale={stale} onLook={draft.look} access={access.editable && behind ? { editable: false, reason: behind } : access} />
    </>
  );
}

interface RowState {
  changed: boolean;
  stale: boolean;
  refusals: string[];
}

function RowNotes({ refusals, stale }: RowState) {
  return (
    <>
      {refusals.map((message) => (
        <p key={message} className="text-[13px] leading-[18px] text-(--set-err)">
          {message}
        </p>
      ))}
      {stale && <p className="text-[13px] leading-[18px] text-(--set-warn)">This changed elsewhere since you edited it.</p>}
    </>
  );
}

interface PromptState {
  value: string;
  standard: string;
  refused: boolean;
  locked: boolean;
  open: boolean;
  onToggle: () => void;
  onChange: (text: string) => void;
}

function PromptRow({
  as: Row = "div",
  name,
  says,
  dim = false,
  warning,
  row,
  prompt,
  control,
}: {
  as?: "li" | "div";
  name: string;
  says: string;
  dim?: boolean;
  warning?: string;
  row: RowState;
  prompt: PromptState;
  control?: ReactNode;
}) {
  const id = useId();
  const box = useRef<HTMLTextAreaElement>(null);
  const { value, standard, open } = prompt;
  const standing = sameText(value, standard);
  const noted = row.refusals.length > 0 || row.stale;
  const inset = control ? "md:pl-[50px]" : "";
  const mark = changeMark({ ...row, edge: "inset" });
  return (
    <Row {...mark.attributes} className={mark.className}>
      <div className="flex min-h-[50px] items-center gap-3.5 pr-5 leading-[normal] max-md:pr-4">
        <button type="button" aria-expanded={open} aria-controls={open ? `${id}-editor` : undefined} onClick={prompt.onToggle} className={`flex min-h-[50px] min-w-0 flex-1 items-center gap-3.5 pl-5 text-left max-md:py-3 max-md:pl-4 ${focusRing} focus-visible:-outline-offset-2`}>
          <ChevronRightIcon className={`text-(--set-muted) ${control ? "max-md:hidden" : "max-md:order-last"} ${open ? "rotate-90" : ""}`} />
          <span className="flex min-w-0 flex-1 items-center gap-3.5 max-md:flex-wrap max-md:gap-x-2 max-md:gap-y-1">
            <span className={`text-sm leading-[normal] font-semibold md:w-[150px] md:shrink-0 ${dim ? "text-(--set-muted)" : "text-(--set-text)"}`}>{name}</span>{" "}
            <span className="min-w-0 text-[13px] leading-[normal] break-words text-(--set-muted) max-md:order-last max-md:basis-full md:flex-1">{says}</span>{" "}
            {!standing && <span className="flex h-5 shrink-0 items-center rounded-[10px] bg-[color-mix(in_srgb,var(--set-accent)_var(--set-menu-new),transparent)] px-2 text-[11px] leading-[normal] font-semibold text-(--set-accent-text)">Edited</span>}
          </span>
        </button>
        {control}
      </div>
      {noted && (
        <div role="group" id={`${id}-notes`} className={`flex flex-col gap-1 px-5 pb-3 max-md:px-4 ${inset}`}>
          <RowNotes {...row} />
        </div>
      )}
      {open && (
        <div id={`${id}-editor`} className={`flex flex-col gap-3 px-5 pb-5 max-md:px-4 max-md:pb-4 ${inset}`}>
          {warning && (
            <p className="flex items-center gap-2.5 rounded-lg bg-(--set-warn)/10 px-3.5 py-2.5 text-[13px] leading-[18px] text-(--set-text)">
              <WarningIcon className="text-(--set-warn)" />
              <span id={`${id}-warning`} className="min-w-0 flex-1">
                {warning}
              </span>
            </p>
          )}
          <textarea
            ref={box}
            aria-label={`${name} prompt`}
            aria-describedby={[warning && `${id}-warning`, noted && `${id}-notes`].filter(Boolean).join(" ") || undefined}
            aria-invalid={prompt.refused || undefined}
            value={value}
            readOnly={prompt.locked}
            spellCheck={false}
            rows={Math.max(4, value.split("\n").length)}
            onChange={(e) => prompt.onChange(e.target.value)}
            className={`block w-full resize-none rounded-lg bg-(--set-bg) px-4 py-3.5 font-flow-mono text-xs leading-[19px] text-(--set-text) [field-sizing:content] ${outlined} ${focusRing}`}
          />
          <button
            type="button"
            disabled={prompt.locked || standing}
            onClick={() => {
              prompt.onChange(standard);
              box.current?.focus();
            }}
            className={`flex h-8 items-center justify-center gap-[7px] self-end rounded-md bg-(--set-card) px-3 text-xs leading-[normal] font-semibold text-(--set-text) enabled:hover:bg-(--set-raised) disabled:opacity-50 max-md:h-11 max-md:w-full max-md:text-sm ${outlined} ${focusRing}`}
          >
            <ResetIcon className="text-(--set-muted)" />
            Reset to default
          </button>
        </div>
      )}
    </Row>
  );
}

function ReplacedByCouncil({ settings }: { settings: SharedSettings }) {
  const title = useId();
  const projects = settings.projects.filter((one) => onGithub(one.repo) && factoryWatched(settings, one.id));
  const reads = useQueries({
    queries: projects.map(({ id }) => ({
      queryKey: ["review-in-effect", id, settings.project_factory?.[id]?.council_gate ?? settings.council?.gate],
      queryFn: () => readFactoryConfig(id),
      retry: false,
      staleTime: CONFIG_KEPT_MS,
      gcTime: CONFIG_KEPT_MS,
      refetchOnWindowFocus: false,
      refetchOnReconnect: false,
    })),
  });
  const replaced: Project[] = [];
  const unknown: Project[] = [];
  projects.forEach((project, i) => {
    const { data, isPending, isError } = reads[i]!;
    const stored = settings.project_factory?.[project.id]?.council_gate;
    if (isPending) return;
    if (data?.review !== undefined ? data.review === "council" : stored === "decides") replaced.push(project);
    else if (isError && data === undefined && stored === undefined) unknown.push(project);
  });
  return (
    <>
      {replaced.length > 0 && (
        <section aria-labelledby={title} className={`flex flex-col gap-2 px-5 py-[18px] leading-[normal] max-md:px-4 ${card}`}>
          <h3 id={title} className="text-[15px] leading-[normal] font-semibold text-(--set-text)">
            Replaced by Council
          </h3>
          <p className="text-[13px] leading-[18px] text-(--set-muted)">In these projects Council Review Gate decides, so this gate does not review.</p>
          <ul className="flex flex-wrap gap-x-4 gap-y-1">
            {replaced.map(({ id, name }) => (
              <li key={id}>
                <Link to="/settings/$category" params={{ category: "projects" }} hash={projectSpot(id)} className={`text-[13px] font-semibold text-(--set-accent-text) hover:underline ${focusRing}`}>
                  {name}
                </Link>
              </li>
            ))}
          </ul>
        </section>
      )}
      {unknown.length > 0 && <p className="text-[13px] leading-[18px] text-(--set-muted)">{`Could not check which review decides for ${unknown.map((one) => one.name).join(", ")}.`}</p>}
    </>
  );
}
