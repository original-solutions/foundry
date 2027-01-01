import { Link } from "@tanstack/react-router";
import type { DragEvent, KeyboardEvent } from "react";
import { GripIcon } from "./accountIcons";
import type { MachineSample, Limits } from "./api";
import type { MachineView } from "./fleet";
import { compilesWait, plural } from "./labels";
import { isPaused } from "./machineApi";
import { ArrowRightIcon, ChevronRightIcon, GitBranchIcon } from "./machineIcons";
import { standing, type MachineProvider } from "./machineFacts";
import { limitFields, limitShown, limitSteps, type LimitField } from "./machineLimits";
import type { Reorder } from "./useMachineOrder";

export const limitColumn = "@3xl:w-[round(14.8182%,1px)] @3xl:shrink-0";
export const providerColumn = "hidden shrink-0 pl-[round(6.5%,0.5px)] @3xl:flex @3xl:w-[round(25.8637%,0.5px)]";

const rounded = (n: number) => n.toFixed(2);

export const overloaded = (sample: MachineSample, limits: Limits | undefined) => limits !== undefined && sample.load_per_core >= limits.max_load_per_core;

export const lowDisk = (sample: MachineSample, limits: Limits | undefined) => limits !== undefined && sample.free_disk < limits.min_free_disk;

function Live({ machine, sample }: { machine: MachineView; sample: MachineSample | undefined }) {
  if (machine.status !== "offline" && isPaused(machine) && (sample?.sessions ?? 0) === 0) return <span className="text-(--set-muted)">No new sessions</span>;
  if (!sample) return <span className="text-(--set-dim)">Not reported yet</span>;
  const low = lowDisk(sample, machine.limits);
  const over = machine.status !== "offline" && (low || overloaded(sample, machine.limits));
  const facts = [plural(sample.sessions, "session"), `${rounded(sample.load_per_core)} load`, ...(low ? [`${(sample.free_disk / 1e9).toFixed(0)} GB free`] : []), ...(sample.compiles_waiting ? [compilesWait(sample.compiles_waiting)] : [])];
  return (
    <span className={over ? "text-(--set-err)" : machine.status === "offline" ? "text-(--set-dim)" : "text-(--set-muted)"}>
      {facts.join(" · ")}
    </span>
  );
}

function OverrideMark({ text }: { text: string }) {
  return (
    <span className="relative z-[1] inline-flex h-[29px] min-w-[68px] items-start gap-[15px] rounded-md bg-(--set-accent-wash) pr-2.5 pl-[11px] text-(--set-accent-text) outline-1 -outline-offset-[0.5px] outline-(--set-accent-line)">
      <GitBranchIcon className="mt-[7px]" />
      <span className="mt-1.5 font-flow-mono text-[13px] leading-[17px] font-semibold whitespace-nowrap">{text}</span>
    </span>
  );
}

export const FollowMark = () => <span aria-hidden className="relative z-[1] inline-block size-2.5 shrink-0 rounded-full outline-2 -outline-offset-1 outline-(--set-rail)" />;

export const ownText = (machine: MachineView, field: LimitField) => {
  const text = machine.ownLimits ? field.read(machine.ownLimits) : "";
  return text === "" ? "" : `${limitShown(field.key, text)}${limitSteps[field.key].unit ? ` ${limitSteps[field.key].unit}` : ""}`;
};

export const dropping = (machine: MachineView, reorder: Reorder) => {
  const ranked = machine.rank !== undefined;
  return {
    "data-over": reorder.over === machine.id || undefined,
    onDragOver: (e: DragEvent) => {
      if (!reorder.dragging || !ranked) return;
      e.preventDefault();
      reorder.hover(machine.id);
    },
    onDrop: (e: DragEvent) => {
      if (ranked && reorder.drop(machine.id)) e.preventDefault();
    },
  };
};

export const gripping = (machine: MachineView, position: number, of: number, reorder: Reorder) => ({
  draggable: !reorder.pending,
  "aria-disabled": reorder.pending || undefined,
  "aria-label": `Reorder ${machine.name}, ${position} of ${of}. Use the arrow keys or drag.`,
  onDragStart: (e: DragEvent<HTMLButtonElement>) => {
    reorder.start(machine.id);
    e.dataTransfer?.setData("text/plain", machine.name);
    const row = e.currentTarget.closest("li");
    if (row) e.dataTransfer?.setDragImage(row, 0, 0);
  },
  onDragEnd: reorder.end,
  onKeyDown: (e: KeyboardEvent) => {
    const by = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
    if (by === 0) return;
    e.preventDefault();
    reorder.step(machine.id, by);
  },
});

function Rail({ broken, children }: { broken: boolean; children: React.ReactNode }) {
  const line = "absolute left-1/2 w-0.5 -translate-x-1/2 bg-(--set-rail)";
  return (
    <span className={`relative hidden self-stretch place-items-center @3xl:grid ${limitColumn}`}>
      <span aria-hidden className={`${line} top-0 ${broken ? "bottom-[calc(50%+18.5px)]" : "bottom-[calc(50%+5px)]"}`} />
      <span aria-hidden className={`${line} bottom-0 group-last:hidden ${broken ? "top-[calc(50%+19.5px)]" : "top-[calc(50%+5px)]"}`} />
      {children}
    </span>
  );
}

function ProviderBars({ machine, providers }: { machine: string; providers: MachineProvider[] }) {
  const signed = providers.filter((p) => p.signedIn).length;
  return (
    <Link to="/settings/machines/$machine" params={{ machine }} tabIndex={-1} className="relative z-[3] flex items-center gap-[17px]" title={providers.map((p) => `${p.label}: ${p.word}`).join("\n")}>
      <span aria-hidden className="flex gap-[5px]">
        {providers.map((p, i) => (
          <span key={p.provider} data-provider={p.provider} className={`h-[15px] w-[11px] rounded-[3px] outline-1 -outline-offset-[0.5px] ${i < signed ? "bg-(--set-ok) outline-(--set-ok)" : "bg-(--set-raised) outline-(--set-border)"}`} />
        ))}
      </span>
      <span data-signed-in="" className="pb-px font-flow-mono text-[12px] leading-4 font-medium text-(--set-muted)">
        {signed} / {providers.length}
        <span className="sr-only"> AI providers signed in</span>
      </span>
    </Link>
  );
}

export function MachineRow({ machine, position, of, sample, providers, reorder, chosen }: { machine: MachineView; position: number; of: number; sample: MachineSample | undefined; providers: MachineProvider[]; reorder: Reorder; chosen?: boolean }) {
  const compact = chosen !== undefined;
  const { word, dot } = standing(machine);
  const ranked = machine.rank !== undefined;
  const movable = ranked && of >= 2;
  const own = limitFields.map((field) => ({ field, text: ownText(machine, field) }));
  return (
    <li
      aria-label={machine.name}
      {...dropping(machine, reorder)}
      className={`group relative flex min-h-[63px] items-center before:absolute before:inset-x-0 before:top-0 before:h-px before:bg-(--set-border) data-over:shadow-[inset_0_2px_0_var(--set-accent)] ${chosen ? "bg-(--set-accent-wash) shadow-[inset_3px_0_0_var(--set-accent)]" : "hover:bg-(--set-accent-wash)"}`}
    >
      <span className="flex w-[58px] shrink-0 items-center gap-1.5 pb-px pl-[13px]">
        {movable ? (
          <button
            type="button"
            {...gripping(machine, position, of, reorder)}
            className="relative z-10 flex cursor-grab rounded-sm text-(--set-dim) hover:text-(--set-text) active:cursor-grabbing aria-disabled:cursor-default aria-disabled:opacity-50"
          >
            <GripIcon />
          </button>
        ) : (
          <span className="w-3.5" />
        )}
        <span className="font-flow-mono text-[11px] leading-[14px] text-(--set-dim) tabular-nums">{ranked ? position : ""}</span>
      </span>
      <span className="min-w-0 flex-1 py-2.5 @3xl:pt-0 @3xl:pb-0.5">
        <span className="flex items-center gap-[15px]">
          <Link
            to="/settings/machines/$machine"
            params={{ machine: machine.id }}
            aria-current={chosen || undefined}
            title={machine.name}
            className="w-[118px] shrink-0 truncate font-flow-mono text-[13px] leading-[17px] font-semibold text-(--set-text) outline-none after:absolute after:inset-0 after:z-[2] focus-visible:after:outline-2 focus-visible:after:-outline-offset-2 focus-visible:after:outline-(--set-accent)"
          >
            {machine.name}
          </Link>
          <span className="flex min-w-0 items-center gap-2 text-[12px] leading-[15px] font-medium text-(--set-muted)">
            <span aria-hidden className={`mt-px size-1.5 shrink-0 rounded-full ${dot}`} />
            <span className="truncate">{word}</span>
          </span>
        </span>
        <span className="mt-[7px] block truncate text-[12px] leading-[15px] font-medium">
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
        <>
          {own.map(({ field, text }) => (
            <Rail key={field.key} broken={text !== ""}>
              {text === "" ? <FollowMark /> : <OverrideMark text={text} />}
              <span className="sr-only">{`${field.label}: ${text || "fleet default"}`}</span>
            </Rail>
          ))}
          <span className={`items-center ${providerColumn}`}>
            <ProviderBars machine={machine.id} providers={providers} />
          </span>
        </>
      )}
      <span aria-hidden className={`absolute pb-px ${compact ? "right-[15px]" : "right-[25px]"} ${chosen ? "text-(--set-accent-text)" : "text-(--set-muted) group-hover:text-(--set-accent-text)"}`}>
        {chosen ? (
          <ArrowRightIcon />
        ) : (
          <>
            <ChevronRightIcon className="group-hover:hidden" />
            <ArrowRightIcon className="hidden group-hover:block" />
          </>
        )}
      </span>
    </li>
  );
}
