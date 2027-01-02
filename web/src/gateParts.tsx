import type { ReactNode } from "react";
import { CheckCircleIcon, TriangleAlertIcon } from "./accountIcons";
import { focusRing, outlined } from "./AccountDialog";
import { FindingsIcon, GateInfoIcon, LensChevronIcon, ListChecksIcon, PullRequestIcon, TargetIcon, TrashIcon, UndoIcon } from "./councilIcons";
import type { AddedLens, CouncilGate, CouncilLens } from "./generated/wire";
import { plural } from "./labels";
import type { SeatDraft } from "./gateSeats";
import { memberName, ordinal } from "./memberFields";
import { AgentField, Alert, card, EffortField, factorys, ModelField, narrowHeading, small, type Fleet } from "./memberParts";
import { rove } from "./roving";
import { allLenses, councilLenses, lensNamed, type Lens } from "./settingSpots";
import { SettingSelect } from "./SettingSelect";
import { ChevronRightIcon } from "./workflowIcons";

const lensIcons = { correctness: ListChecksIcon, shipping_risk: UndoIcon, intent: TargetIcon };

const SHORT: Partial<Record<CouncilLens, string>> = {
  correctness: "Does it work, and is it tested?",
  shipping_risk: "What could break? How hard is it to undo?",
  intent: "Does it do only what the issue asked?",
};

const shortly = ({ lens, help }: Lens) => SHORT[lens] ?? help;

const ROW = 104;

export const outlineButton = `flex items-center justify-center rounded-[7px] bg-(--set-card) text-[13px] font-semibold text-(--set-text) hover:bg-(--set-raised) disabled:opacity-50 ${outlined} ${focusRing}`;
export const fillButton = `flex items-center justify-center rounded-[7px] bg-(--set-accent) text-[13px] font-semibold text-(--set-on-accent) hover:brightness-110 disabled:opacity-50 disabled:hover:brightness-100 ${focusRing}`;
export const narrowButton = "h-[46px] w-full gap-1.5 rounded-[9px] text-[14px]";

const GATES: { gate: CouncilGate; label: string }[] = [
  { gate: "off", label: "Off" },
  { gate: "advises", label: "Advises" },
  { gate: "decides", label: "Decides" },
];

export function GatePicker({ gate, disabled, canTurnOn, describedBy, onPick }: { gate: CouncilGate; disabled: boolean; canTurnOn: boolean; describedBy?: string; onPick: (gate: CouncilGate) => void }) {
  return (
    <div role="radiogroup" aria-label="Council Review Gate" aria-describedby={describedBy} onKeyDown={(event) => rove(event, "[role=radio]:not(:disabled)")} className={`inline-flex h-[34px] w-[217px] shrink-0 rounded-lg bg-(--set-raised) p-[3px] ${outlined}`}>
      {GATES.map(({ gate: option, label }) => {
        const on = option === gate;
        return (
          <button
            key={option}
            type="button"
            role="radio"
            aria-checked={on}
            tabIndex={on ? 0 : -1}
            disabled={disabled || (!on && option !== "off" && !canTurnOn)}
            onClick={() => onPick(option)}
            className={`flex-1 rounded-md text-[13px] disabled:cursor-not-allowed disabled:opacity-50 ${focusRing} ${on ? `bg-(--set-card) font-semibold text-(--set-text) ${outlined}` : "font-medium text-(--set-muted) enabled:hover:text-(--set-text)"}`}
          >
            {label}
          </button>
        );
      })}
    </div>
  );
}

export function GateNotice({ tone, icon, title, children, className = "" }: { tone: "warn" | "accent"; icon?: ReactNode; title: string; children?: ReactNode; className?: string }) {
  return (
    <div className={`flex min-h-[55px] gap-[11px] rounded-lg pt-2 pr-3.5 pb-3 pl-3.5 ${tone === "warn" ? "bg-(--set-warn-wash)" : "bg-(--set-accent-wash)"} ${className}`}>
      <span className={`mt-2.5 shrink-0 ${tone === "warn" ? "text-(--set-warn)" : "text-(--set-accent-text)"}`}>{icon ?? <TriangleAlertIcon className="size-[18px]" />}</span>
      <div className="min-w-0">
        <p className="text-[13px] leading-4 font-semibold break-words text-(--set-text)">{title}</p>
        {children && <p className="mt-1 text-[12px] leading-[15px] font-medium break-words text-(--set-muted)">{children}</p>}
      </div>
    </div>
  );
}

export function HowReviewsWork({ narrow, decides }: { narrow: boolean; decides: boolean }) {
  if (narrow) {
    return (
      <section aria-labelledby="how-reviews-work" className="mt-[27px]">
        <h2 id="how-reviews-work" className={narrowHeading}>
          How reviews work
        </h2>
        <ul className={`mt-[13px] overflow-hidden rounded-xl ${card}`}>
          {councilLenses.map((lens, at) => (
            <li key={lens.lens} className={`ml-4 min-h-[69px] pr-4 pb-[17px] ${at > 0 ? "border-t border-(--set-border) pt-[11px]" : "pt-3"}`}>
              <p className="text-[15px] leading-[18px] text-(--set-text)">{lens.label}</p>
              <p className="mt-[7px] text-[12.5px] leading-[15px] text-(--set-muted)">{shortly(lens)}</p>
            </li>
          ))}
        </ul>
      </section>
    );
  }
  return (
    <section aria-labelledby="how-reviews-work" className="mt-10">
      <h2 id="how-reviews-work" className="text-[18px] leading-[normal] font-semibold text-(--set-text)">
        How reviews work
      </h2>
      <p className={`mt-[9px] leading-4 ${small}`}>A lens defines what to check. Assign as many review seats as you need to each lens.</p>
      <table className={`mt-[25px] block overflow-hidden rounded-[10px] ${card}`}>
        <thead className="block bg-(--set-raised)">
          <tr className="grid h-[46px] grid-cols-[minmax(0,288px)_minmax(0,1fr)] items-center pl-[22px] text-left text-[12px] text-(--set-muted)">
            <th className="p-0 font-semibold">Review lens</th>
            <th className="p-0 font-semibold">Question for the reviewer</th>
          </tr>
        </thead>
        <tbody className="block">
          {councilLenses.map(({ lens, label, help }) => {
            const Icon = lensIcons[lens];
            return (
              <tr key={lens} className="grid h-[90px] grid-cols-[minmax(0,288px)_minmax(0,1fr)] items-center border-t border-(--set-border) pb-1 pl-[22px]">
                <td className="flex items-center gap-5 p-0 text-[15px] font-semibold text-(--set-text)">
                  <Icon className="ml-px shrink-0 text-(--set-accent-text)" />
                  <span className="pt-0.5">{label}</span>
                </td>
                <td className="p-0 pr-5 text-[14px] font-medium text-(--set-muted)">{help}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
      <p className={`mt-[31px] flex items-start gap-[9px] leading-4 ${small}`}>
        <GateInfoIcon className="shrink-0 text-(--set-muted)" />
        {decides ? "Review Gate decides whether a pull request passes, except where Council is the only gate." : "Review Gate decides whether a pull request passes. Council reviews are advisory."}
      </p>
    </section>
  );
}

function Curves({ count, side }: { count: number; side: "in" | "out" }) {
  const height = count * ROW;
  const [near, far] = side === "in" ? [0, 48] : [48, 0];
  return (
    <div className={`absolute top-[45px] bottom-px w-12 ${side === "in" ? "left-[54px]" : "left-px"}`}>
      <svg viewBox={`0 0 48 ${height}`} preserveAspectRatio="none" fill="none" className="size-full text-(--set-diagram)">
        {Array.from({ length: count }, (_, at) => (
          <path key={at} d={`M${near} ${height / 2}C24 ${height / 2} 24 ${(at + 0.5) * ROW} ${far} ${(at + 0.5) * ROW}`} stroke="currentColor" strokeWidth={1.5} vectorEffect="non-scaling-stroke" />
        ))}
      </svg>
      {Array.from({ length: count }, (_, at) => (
        <span key={at} style={{ top: `${((at + 0.5) / count) * 100}%` }} className={`absolute -mt-[3px] size-[7px] rounded-full bg-(--set-diagram) ${side === "in" ? "right-0" : "left-0"}`} />
      ))}
    </div>
  );
}

export function FlowSide({ count, side }: { count: number; side: "in" | "out" }) {
  const In = side === "in";
  return (
    <div aria-hidden="true" className="relative">
      <Curves count={count} side={side} />
      <div className={`absolute top-[calc(50%+22px)] w-[54px] -translate-y-1/2 ${In ? "left-0" : "left-[49px]"}`}>
        <div className={`flex h-[46px] items-center justify-center rounded-[10px] ${In ? card : `bg-(--set-accent-wash) ${outlined}`}`}>{In ? <PullRequestIcon className="text-(--set-text)" /> : <FindingsIcon className="text-(--set-accent-text)" />}</div>
        <p className={`absolute top-[57px] text-[12px] leading-[15px] font-medium text-(--set-muted) ${In ? "left-[18px]" : "-left-0.5"}`}>{In ? "PR" : "Findings"}</p>
      </div>
    </div>
  );
}

export const seatColumns = "grid grid-cols-[58px_minmax(0,213fr)_minmax(0,216fr)_minmax(0,182fr)_minmax(0,170fr)_37px] pl-[18px]";

export interface SeatView {
  at: number;
  id?: string;
  label: string;
  draft: SeatDraft;
  added: boolean;
  missing?: string;
  problem?: string;
}

const spotOf = ({ id, draft }: SeatView, part: "agent" | "model" | "effort") => {
  const { provider } = draft.texts;
  return id && `${id}_${part === "agent" || provider === "claude" ? "" : `${provider}_`}${part}`;
};

export function SeatTableRow({ view, fleet, lenses, disabled, onChange, onRemove }: { view: SeatView; fleet: Fleet; lenses: AddedLens[] | undefined; disabled: boolean; onChange: (next: SeatDraft) => void; onRemove?: () => void }) {
  const { at, label, draft, added } = view;
  const { texts } = draft;
  const shown = allLenses(lenses);
  const lens = lensNamed(draft.lens, lenses);
  const choices = shown.some((l) => l.lens === draft.lens) ? shown : [lens, ...shown];
  const part = { ...fleet, texts, disabled, member: "row" as const, onChange: (next: SeatDraft["texts"]) => onChange({ ...draft, texts: next }) };
  const { factoryModel, factoryEffort, ...on } = part;
  return (
    <li data-row className={`relative min-h-[104px] content-start border-t border-(--set-border) pt-[17px] pb-4 ${seatColumns} ${added ? "bg-(--set-accent-wash)" : ""}`}>
      <span className={`mt-0.5 flex size-8 items-center rounded-full pl-2 text-[12px] font-semibold ${added ? "bg-(--set-accent) text-(--set-on-accent)" : "bg-(--set-raised) text-(--set-muted)"}`}>{ordinal(at)}</span>
      <div className="pr-[19px]">
        <SettingSelect member="row" aria-label={`${label} lens`} value={draft.lens} disabled={disabled} options={choices.map((l) => ({ value: l.lens, label: l.label }))} onChange={(event) => onChange({ ...draft, lens: event.target.value as CouncilLens })} />
      </div>
      <div className="pr-[19px]">
        <AgentField {...on} aria-label={`${label} agent and account`} data-land={spotOf(view, "agent")} />
      </div>
      <div className="pr-[21px]">
        <ModelField {...on} factoryModel={factoryModel} aria-label={`${label} model`} data-land={spotOf(view, "model")} />
      </div>
      <div className="pr-[23px]">
        <EffortField {...on} factoryEffort={factoryEffort} aria-label={`${label} effort`} data-land={spotOf(view, "effort")} />
      </div>
      <button type="button" aria-label={`Remove ${label}`} disabled={disabled || !onRemove} onClick={onRemove} className={`mt-px -ml-2 size-8 rounded-md p-2 text-(--set-muted) hover:text-(--set-text) disabled:opacity-50 ${focusRing}`}>
        <TrashIcon size={16} />
      </button>
      <div className={`col-start-2 col-end-7 mt-[13px] ${added ? "pr-[126px]" : "pr-6"}`}>
        <p className="text-[13px] leading-4 break-words text-(--set-muted)">{lens.help}</p>
        {view.missing && <p className="mt-1.5 text-[13px] leading-[18px] text-(--set-warn)">{view.missing}</p>}
        {view.problem && <Alert className="mt-1.5">{view.problem}</Alert>}
      </div>
      {added && <span className="absolute top-[64px] right-[69px] min-w-[41px] text-left text-[12px] leading-[15px] font-semibold text-(--set-accent-text)">Added</span>}
    </li>
  );
}

export function SeatNarrowRow({ view, fleet, lenses, disabled, onOpen }: { view: SeatView; fleet: Fleet; lenses: AddedLens[] | undefined; disabled: boolean; onOpen: () => void }) {
  const { at, label, draft, added } = view;
  const { texts } = draft;
  const claude = texts.provider === "claude";
  const model = texts.model || (claude ? factorys(fleet.factoryModel) : "No model");
  const effort = texts.effort || (claude ? (fleet.factoryEffort ?? "Factory") : undefined);
  return (
    <li data-row>
      <button type="button" aria-label={`Edit ${label}`} disabled={disabled} onClick={onOpen} data-land={spotOf(view, "agent")} className={`flex min-h-[69px] w-full items-center pl-3 text-left disabled:opacity-50 ${added ? "bg-(--set-accent-wash)" : ""} ${focusRing} focus-visible:-outline-offset-2`}>
        <span className="mr-2.5 flex size-[30px] shrink-0 items-center justify-center rounded-lg bg-(--set-raised) font-mono text-[12px] text-(--set-text)">{ordinal(at)}</span>
        <span className={`flex min-h-[69px] min-w-0 flex-1 items-center gap-1.5 pr-[13px] pb-[17px] ${at > 0 ? "border-t border-(--set-border) pt-[11px]" : "pt-3"}`}>
          <span className="min-w-0 flex-1">
            <span className="block truncate text-[15px] leading-[18px] text-(--set-text)">{lensNamed(draft.lens, lenses).label}</span>
            <span className="mt-[7px] block truncate text-[12.5px] leading-[15px] text-(--set-muted)">
              <span data-land={spotOf(view, "model")}>{model}</span>
              {effort && (
                <>
                  {"  ·  "}
                  <span data-land={spotOf(view, "effort")}>{effort}</span>
                </>
              )}
            </span>
          </span>
          <span className="mt-px max-w-[45%] self-start truncate text-[14px] leading-[17px] text-(--set-accent-text)">{memberName(texts, fleet.state.accounts)}</span>
          <ChevronRightIcon className="mt-[5px] shrink-0 text-(--set-muted)" />
        </span>
      </button>
      {view.missing && <p className="px-3 pb-3 text-[13px] leading-[18px] text-(--set-warn)">{view.missing}</p>}
      {view.problem && <Alert className="px-3 pb-3">{view.problem}</Alert>}
    </li>
  );
}

export function LensLibrary({ lenses, count, disabled, narrow, className, onOpen, onAdd }: { lenses: Lens[]; count: (lens: CouncilLens) => number; disabled: boolean; narrow: boolean; className: string; onOpen: (lens: Lens) => void; onAdd: () => void }) {
  const unseated = lenses.filter((l) => count(l.lens) === 0).at(-1);
  const line = unseated ? `${unseated.label} is ready. Assign a seat to include it in pull request reviews.` : "Select a lens to edit its question or manage its seats.";
  if (narrow) {
    return (
      <section aria-labelledby="review-lenses" className={className}>
        <h2 id="review-lenses" className={narrowHeading}>
          Review lenses
        </h2>
        {unseated && <p className="mt-2 ml-0.5 text-[13px] leading-[18px] text-(--set-muted)">{line}</p>}
        <ul className={`mt-[13px] overflow-hidden rounded-xl ${card}`}>
          {lenses.map((lens, at) => (
            <li key={lens.lens}>
              <button type="button" disabled={disabled} onClick={() => onOpen(lens)} className={`flex min-h-[69px] w-full pl-4 text-left disabled:opacity-50 ${focusRing} focus-visible:-outline-offset-2`}>
                <span className={`flex min-h-[69px] min-w-0 flex-1 items-center gap-1.5 pr-[13px] pb-[17px] ${at > 0 ? "border-t border-(--set-border) pt-[11px]" : "pt-3"}`}>
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-[15px] leading-[18px] text-(--set-text)">{lens.label}</span>
                    <span className="mt-[7px] block truncate text-[12.5px] leading-[15px] text-(--set-muted)">{shortly(lens)}</span>
                  </span>
                  <span className="mt-px shrink-0 self-start text-[14px] leading-[17px] text-(--set-accent-text)">{plural(count(lens.lens), "seat")}</span>
                  <ChevronRightIcon className="mt-[5px] shrink-0 text-(--set-muted)" />
                </span>
              </button>
            </li>
          ))}
        </ul>
      </section>
    );
  }
  return (
    <section aria-labelledby="review-lenses" className={`min-h-[102px] rounded-[10px] px-[18px] pt-3.5 pb-[11px] ${card} ${className}`}>
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0">
          <h2 id="review-lenses" className="text-[14px] leading-[17px] font-semibold text-(--set-text)">
            Review lenses
          </h2>
          <p className="mt-2 text-[12px] leading-[15px] font-medium break-words text-(--set-muted)">{line}</p>
        </div>
        <button type="button" disabled={disabled} onClick={onAdd} className={`mt-[3px] min-w-[83px] shrink-0 rounded-sm text-left text-[13px] leading-4 font-semibold text-(--set-accent-text) disabled:opacity-50 ${focusRing}`}>
          + Add lens
        </button>
      </div>
      <ul className="mt-2 flex flex-wrap gap-[11px]">
        {lenses.map((lens) => {
          const seats = count(lens.lens);
          return (
            <li key={lens.lens} className="max-w-full">
              <button
                type="button"
                disabled={disabled}
                onClick={() => onOpen(lens)}
                className={`flex h-[29px] max-w-full items-center justify-between gap-2 rounded-md pr-[9px] text-[12px] disabled:opacity-50 ${seats === 0 ? "min-w-[212px] bg-(--set-accent-wash) pl-2.5 font-semibold text-(--set-accent-text)" : "min-w-[140px] bg-(--set-raised) pl-[9px] font-medium text-(--set-text)"} ${focusRing}`}
              >
                <span className="truncate">
                  {lens.label}{seats === 0 && " · 0 seats"}
                </span>
                <LensChevronIcon className={`shrink-0 ${seats === 0 ? "" : "text-(--set-muted)"}`} />
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export function GateSaved({ text, className }: { text: string; className: string }) {
  return (
    <p role="status" className={`flex items-start gap-2.5 leading-4 ${small} ${className}`}>
      <span className="shrink-0 text-(--set-ok)">
        <CheckCircleIcon size={17} />
      </span>
      {text}
    </p>
  );
}
