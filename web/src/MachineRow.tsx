import { Link } from "@tanstack/react-router";
import type { DragEvent, KeyboardEvent } from "react";
import { ChevronIcon, GripIcon } from "./accountIcons";
import type { MachineSample, Limits } from "./api";
import type { MachineView } from "./fleet";
import { plural } from "./labels";
import { isPaused } from "./machineApi";
import { standing, type MachineProvider } from "./machineFacts";
import { limitFields, limitShown, limitSteps, type LimitField } from "./machineLimits";
import type { Reorder } from "./useMachineOrder";
import { BranchIcon } from "./SplitTasks";

export const limitBlock = "@3xl:w-[66.7%] @3xl:shrink-0";
export const limitColumn = "@3xl:w-[22.2%] @3xl:shrink-0";
export const providerColumn = "min-w-0 flex-1 pl-[10%]";
const columns = "hidden @3xl:flex";

export function ArrowIcon({ className = "" }: { className?: string }) {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" className={`shrink-0 ${className}`}>
      <path d="M2 7h10M7.8 2.8 12 7l-4.2 4.2" />
    </svg>
  );
}

const rounded = (n: number) => n.toFixed(2);

export const overloaded = (sample: MachineSample, limits: Limits | undefined) => limits !== undefined && sample.load_per_core >= limits.max_load_per_core;

export const lowDisk = (sample: MachineSample, limits: Limits | undefined) => limits !== undefined && sample.free_disk < limits.min_free_disk;

function Live({ machine, sample }: { machine: MachineView; sample: MachineSample | undefined }) {
  if (machine.status !== "offline" && isPaused(machine) && (sample?.sessions ?? 0) === 0) return <span className="text-(--set-muted)">No new sessions</span>;
  if (!sample) return <span className="text-(--set-dim)">Not reported yet</span>;
  const low = lowDisk(sample, machine.limits);
  const over = machine.status !== "offline" && (low || overloaded(sample, machine.limits));
  const facts = [plural(sample.sessions, "session"), `${rounded(sample.load_per_core)} load`, ...(low ? [`${(sample.free_disk / 1e9).toFixed(0)} GB free`] : [])];
  return (
    <span className={over ? "text-(--set-err)" : machine.status === "offline" ? "text-(--set-dim)" : "text-(--set-muted)"}>
      {facts.map((fact, i) => (
        <span key={fact}>
          {i > 0 && (
            <span aria-hidden className="mx-2">
              ·
            </span>
          )}
          {fact}
        </span>
      ))}
    </span>
  );
}

function OverrideMark({ text, chosen = false }: { text: string; chosen?: boolean }) {
  return (
    <span className={`relative z-[1] inline-flex h-7 min-w-16 items-center justify-center gap-2.5 rounded-md border border-(--set-accent-text)/35 px-2.5 text-(--set-accent-text) ring-4 ring-(--row) ${chosen ? "bg-[color-mix(in_oklab,var(--set-accent)_14%,var(--set-card))]" : "bg-[color-mix(in_oklab,var(--set-accent)_7%,var(--set-card))]"}`}>
      <BranchIcon className="size-3.5 shrink-0" />
      <span className="font-flow-mono text-[13px] font-medium">{text}</span>
    </span>
  );
}

export const FollowMark = ({ dot = false }: { dot?: boolean }) => (
  <span aria-hidden className={`relative z-[1] inline-grid shrink-0 place-items-center rounded-full bg-(--set-card) ${dot ? "size-3.5 border-[1.5px] border-(--set-accent-text)" : "size-[11px] border-2 border-(--rail)"}`}>
    {dot && <span className="size-[3px] rounded-full bg-(--set-accent-text)" />}
  </span>
);

const ownText = (machine: MachineView, field: LimitField) => {
  const text = machine.ownLimits ? field.read(machine.ownLimits) : "";
  return text === "" ? "" : `${limitShown(field.key, text)}${limitSteps[field.key].unit ? ` ${limitSteps[field.key].unit}` : ""}`;
};

function Rail({ first, last, children }: { first: boolean; last: boolean; children: React.ReactNode }) {
  return (
    <span className={`relative grid self-stretch place-items-center ${limitColumn}`}>
      <span aria-hidden className={`absolute left-1/2 w-0.5 -translate-x-1/2 bg-(--rail) ${first ? "top-0" : "-top-px"} ${last ? "bottom-1/2" : "bottom-0"}`} />
      {children}
    </span>
  );
}

function ProviderBars({ machine, providers }: { machine: string; providers: MachineProvider[] }) {
  const signed = providers.filter((p) => p.signedIn).length;
  return (
    <Link to="/settings/machines/$machine" params={{ machine }} tabIndex={-1} className="relative z-[3] flex items-center gap-3.5" title={providers.map((p) => `${p.label}: ${p.word}`).join("\n")}>
      <span aria-hidden className="flex gap-[3px]">
        {providers.map((p, i) => (
          <span key={p.provider} className={`h-3.5 w-[11px] rounded-[3px] ${i < signed ? "bg-(--set-ok)" : "border border-(--set-border) bg-(--set-raised)"}`} />
        ))}
      </span>
      <span className="font-flow-mono text-[12px] text-(--set-muted)">
        {signed} / {providers.length}
        <span className="sr-only"> AI providers signed in</span>
      </span>
    </Link>
  );
}

export function MachineRow({ machine, position, of, sample, providers, reorder, chosen, first = false, last = false }: { machine: MachineView; position: number; of: number; sample: MachineSample | undefined; providers: MachineProvider[]; reorder: Reorder; chosen?: boolean; first?: boolean; last?: boolean }) {
  const compact = chosen !== undefined;
  const { word, dot } = standing(machine);
  const ranked = machine.rank !== undefined;
  const movable = ranked && of >= 2;
  const own = limitFields.map((field) => ({ field, text: ownText(machine, field) }));
  return (
    <li
      aria-label={machine.name}
      data-over={reorder.over === machine.id || undefined}
      onDragOver={(e: DragEvent) => {
        if (!reorder.dragging || !ranked) return;
        e.preventDefault();
        reorder.hover(machine.id);
      }}
      onDrop={(e: DragEvent) => {
        if (ranked && reorder.drop(machine.id)) e.preventDefault();
      }}
      className={`group relative flex min-h-[58px] items-center border-b border-(--set-border) pr-4 pl-3.5 last:border-b-0 data-over:shadow-[inset_0_2px_0_var(--set-accent)] ${compact && chosen ? "shadow-[inset_2px_0_0_var(--set-accent)]" : ""} ${chosen ? "[--row:color-mix(in_oklab,var(--set-accent)_7%,var(--set-card))]" : "[--row:var(--set-card)] hover:[--row:color-mix(in_oklab,var(--set-accent)_7%,var(--set-card))]"} bg-(--row)`}
    >
      <span className="flex w-10 shrink-0 items-center gap-2">
        {movable ? (
          <button
            type="button"
            draggable={!reorder.pending}
            aria-disabled={reorder.pending || undefined}
            aria-label={`Reorder ${machine.name}, ${position} of ${of}. Use the arrow keys or drag.`}
            onDragStart={(e: DragEvent<HTMLButtonElement>) => {
              reorder.start(machine.id);
              e.dataTransfer?.setData("text/plain", machine.name);
              const row = e.currentTarget.closest("li");
              if (row) e.dataTransfer?.setDragImage(row, 0, 0);
            }}
            onDragEnd={reorder.end}
            onKeyDown={(e: KeyboardEvent) => {
              const by = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
              if (by === 0) return;
              e.preventDefault();
              reorder.step(machine.id, by);
            }}
            className="relative z-10 flex cursor-grab rounded-sm text-(--set-dim) hover:text-(--set-text) active:cursor-grabbing aria-disabled:cursor-default aria-disabled:opacity-50"
          >
            <GripIcon />
          </button>
        ) : (
          <span className="w-3.5" />
        )}
        <span className="font-flow-mono text-[12px] text-(--set-dim) tabular-nums">{ranked ? position : ""}</span>
      </span>
      <span className="min-w-0 flex-1 py-2.5">
        <span className="flex items-center gap-3">
          <Link
            to="/settings/machines/$machine"
            params={{ machine: machine.id }}
            aria-current={chosen || undefined}
            title={machine.name}
            className="w-[118px] shrink-0 truncate font-flow-mono text-[13px] font-medium text-(--set-text) outline-none after:absolute after:inset-0 after:z-[2] focus-visible:after:outline-2 focus-visible:after:-outline-offset-2 focus-visible:after:outline-(--set-accent)"
          >
            {machine.name}
          </Link>
          <span className="flex min-w-0 items-center gap-2 text-[13px] text-(--set-muted)">
            <span aria-hidden className={`size-1.5 shrink-0 rounded-full ${dot}`} />
            <span className="truncate">{word}</span>
          </span>
        </span>
        <span className="mt-1 block truncate text-[13px]">
          <Live machine={machine} sample={sample} />
        </span>
        {!compact && (
          <span className="mt-1.5 flex flex-wrap items-center gap-2 @3xl:hidden">
            {own
              .filter((o) => o.text !== "")
              .map((o) => (
                <OverrideMark key={o.field.key} text={`${o.field.label.replace(" (GB)", "")} ${o.text}`} />
              ))}
            <ProviderBars machine={machine.id} providers={providers} />
          </span>
        )}
      </span>
      {!compact && (
        <span className={`self-stretch ${columns} ${limitBlock}`}>
          {own.map(({ field, text }) => (
            <Rail key={field.key} first={first} last={last}>
              {text === "" ? <FollowMark /> : <OverrideMark text={text} />}
              <span className="sr-only">{`${field.label}: ${text || "fleet default"}`}</span>
            </Rail>
          ))}
          <span className={`flex items-center ${providerColumn}`}>
            <ProviderBars machine={machine.id} providers={providers} />
          </span>
        </span>
      )}
      <span aria-hidden className={`grid w-6 shrink-0 place-items-center ${chosen ? "text-(--set-accent-text)" : "text-(--set-muted) group-hover:text-(--set-accent-text)"}`}>
        {chosen ? (
          <ArrowIcon />
        ) : (
          <>
            <ChevronIcon className="-rotate-90 group-hover:hidden" />
            <ArrowIcon className="hidden group-hover:block" />
          </>
        )}
      </span>
    </li>
  );
}
