import { useState, type ReactNode } from "react";
import { outlined } from "./AccountDialog";
import { PlusIcon } from "./accountIcons";
import { inUnits, numberIn, stepped } from "./dial";
import { MinusIcon } from "./machineIcons";
import { rove } from "./roving";
import { changeMark } from "./SettingsRow";
import { Switch } from "./Switch";

export interface Slots {
  room: number;
  runs: number;
  building: number;
  reviewing: number;
  freeing: number;
}

const ROOM_WITH_GAPS = 40;
const slotBar = "mt-[13px] flex h-1.5";

function SlotBar({ room, runs, building, freeing }: Slots) {
  if (room <= 0) return null;
  const parts: [number, string][] = [
    [building, "bg-(--set-accent)"],
    [runs - building - freeing, "bg-(--set-codex)"],
    [freeing, "bg-(--set-accent)"],
    [Math.max(0, room - runs), "bg-(--set-border)"],
  ];
  if (room > ROOM_WITH_GAPS) {
    return (
      <span aria-hidden className={`${slotBar} overflow-hidden`}>
        {parts.map(([slots, tone], at) => (
          <span key={at} className={`shrink-0 ${tone}`} style={{ width: `${(slots / room) * 100}%` }} />
        ))}
      </span>
    );
  }
  const cells = parts.flatMap(([slots, tone]) => Array.from({ length: slots }, () => tone)).slice(0, room);
  return (
    <span aria-hidden className={`${slotBar} gap-[3px]`}>
      {cells.map((tone, at) => (
        <span key={at} className={`min-w-0 flex-1 rounded-[2px] ${tone}`} />
      ))}
    </span>
  );
}

export function ClaimBanner({ id, paused, summary, slots, changed, stale, note, disabled = false, onChange }: { id: string; paused: boolean; summary: string; slots?: Slots; changed: boolean; stale: boolean; note?: ReactNode; disabled?: boolean; onChange: (paused: boolean) => void }) {
  const on = !paused;
  const mark = changeMark({ changed, stale });
  return (
    <div
      data-land="paused"
      {...mark.attributes}
      className={`flex flex-wrap items-center gap-x-3.5 gap-y-3 rounded-[10px] px-[18px] py-4 outline-1 outline-offset-[-0.5px] outline-solid max-md:gap-y-2.5 max-md:rounded-[13px] max-md:px-4 max-md:pt-3 max-md:pb-[18px] ${on ? "bg-(--set-ok)/(--set-claim-wash) outline-(--set-ok)/47" : "bg-(--set-card) outline-(--set-border)"} ${changed || stale ? mark.className : ""}`}
    >
      <span aria-hidden className={`grid shrink-0 place-items-center max-md:hidden ${on ? "size-4" : "size-[9px]"}`}>
        <span className={`rounded-full ${on ? "size-[7px] bg-(--set-ok)" : "size-[9px] bg-(--set-dim)"}`} />
      </span>
      <div className="flex min-w-0 flex-1 basis-60 flex-col gap-[3px] max-md:basis-40">
        <p className="text-[15px] leading-[normal] font-semibold text-(--set-text)">Claiming new issues</p>
        <p className="text-xs leading-[normal] text-(--set-muted) max-md:hidden">{summary}</p>
        {note}
      </div>
      <div className="flex flex-col items-end gap-1">
        <span className="flex h-[30px] items-center gap-2.5">
          <span className={`text-[15px] leading-[normal] ${on ? "text-(--set-ok-text)" : "text-(--set-muted)"}`}>{on ? "On" : "Off"}</span>
          <Switch id={id} label="Claim new issues" tone="status" checked={on} disabled={disabled} onChange={(claiming) => onChange(!claiming)} />
        </span>
        <span className="text-[11px] leading-[normal] text-(--set-muted) max-md:hidden">{on ? "Active runs finish if turned off" : "Active runs will finish."}</span>
      </div>
      <div className="w-full md:hidden">
        {slots && (
          <>
            <p className="text-[22px] leading-[27px] text-(--set-text)">{`${slots.runs} of ${slots.room} slots busy`}</p>
            <p className="mt-[7px] text-[13px] leading-[17px] text-(--set-muted)">{[`${slots.building} building`, `${slots.reviewing} in review`, ...(slots.freeing > 0 ? [`${slots.freeing} freeing up`] : [])].join(" · ")}</p>
            <SlotBar {...slots} />
          </>
        )}
        <p className="mt-[19px] text-[13px] leading-4 text-(--set-muted)">{on ? "Turning this off lets active runs finish." : "Active runs will finish."}</p>
      </div>
    </div>
  );
}

export type DialLook = "regular" | "drawn";

const segmentLook: Record<DialLook, { box: string; option: string }> = {
  regular: { box: "border border-(--set-border) p-0.5", option: "h-8 min-w-14 text-[13px] max-sm:min-h-10 px-3" },
  drawn: { box: `flex-wrap gap-0.5 p-[3px] ${outlined}`, option: "px-3 py-[5px] text-xs leading-[normal] max-md:min-h-10 max-md:px-2" },
};

export function Segmented<T extends string>({ look = "regular", id, label, options, value, text = (option) => option, disabled = false, onChange }: { look?: DialLook; id?: string; label: string; options: readonly T[]; value: T; text?: (option: T) => string; disabled?: boolean; onChange: (value: T) => void }) {
  const shown = value && !options.includes(value) ? [...options, value] : options;
  return (
    <div id={id} role="radiogroup" aria-label={label} onKeyDown={(event) => rove(event, "[role=radio]")?.click()} className={`inline-flex rounded-lg bg-(--set-card) ${segmentLook[look].box}`}>
      {shown.map((option) => {
        const on = option === value;
        return (
          <button
            key={option}
            type="button"
            role="radio"
            aria-checked={on}
            tabIndex={on ? 0 : -1}
            disabled={disabled}
            onClick={() => onChange(option)}
            className={`rounded-md ${segmentLook[look].option} focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-(--set-accent-text) disabled:cursor-not-allowed disabled:opacity-50 ${on ? "bg-(--set-raised) font-semibold text-(--set-text)" : "text-(--set-muted) enabled:hover:text-(--set-text)"}`}
          >
            {text(option)}
          </button>
        );
      })}
    </div>
  );
}

export function UsageBar({ used, of, words, warm = false }: { used: number; of: number; words: string; warm?: boolean }) {
  const share = of > 0 ? Math.min(1, used / of) : 0;
  return (
    <span className="flex items-center gap-2">
      <span aria-hidden className="-mt-[0.5px] h-1 w-35 max-md:hidden overflow-hidden rounded-full bg-(--set-raised)">
        <span className={`block h-full rounded-full ${warm ? "bg-(--set-warn)" : "bg-(--set-muted)"}`} style={{ width: `${share * 100}%` }} />
      </span>
      <span className="font-flow-mono text-[11px] leading-[15px] whitespace-nowrap text-(--set-muted)">{words}</span>
    </span>
  );
}

const stepButton =
  "grid place-items-center text-base leading-none text-(--set-muted) select-none enabled:hover:bg-(--set-raised) enabled:hover:text-(--set-text) enabled:active:bg-(--set-border) disabled:cursor-not-allowed disabled:opacity-50 focus-visible:relative focus-visible:outline-2 focus-visible:outline-(--set-accent)";
const ruled = "divide-x divide-(--set-border) border border-(--set-border)";
const phoneStep = "bg-(--set-card) max-sm:h-11 max-sm:w-11";

const stepLook = {
  regular: { box: `flex rounded-lg ${ruled}`, button: `h-9 w-10 ${phoneStep}`, raiseEdge: "", label: "h-9 justify-center bg-(--set-card) px-2 max-sm:h-11", input: "text-center text-sm", unit: "text-xs", lower: "−", raise: "+" },
  compact: {
    box: "inline-flex justify-self-start rounded-md outline-1 -outline-offset-[0.5px] outline-(--set-border)",
    button: `h-8 w-8 ${phoneStep}`,
    raiseEdge: "border-l border-(--set-border) pr-px",
    label: "-mx-[0.5px] h-8 justify-center bg-(--set-card) max-sm:h-11 border-l border-(--set-border) px-3",
    input: "text-left text-[13px] font-medium",
    unit: "-mr-px min-w-[17px] text-[11px]",
    lower: <MinusIcon />,
    raise: <PlusIcon />,
  },
  drawn: {
    box: `flex rounded-md ${outlined}`,
    button: "h-8 w-8 max-md:h-11 max-md:w-11",
    raiseEdge: "",
    label: "-mx-[0.5px] h-8 border-x border-(--set-border) px-3 max-md:h-11 w-[calc-size(max-content,round(down,size_-_0.3px,1px))]",
    input: "text-center text-[13px] font-medium",
    unit: "text-[11px] leading-[normal] [text-rendering:geometricPrecision]",
    lower: <MinusIcon />,
    raise: <PlusIcon />,
  },
};

export function StepBox({
  id,
  name,
  shown,
  step,
  min,
  unit,
  width,
  placeholder,
  compact = false,
  look: drawn = "regular",
  disabled = false,
  lowest = false,
  onStep,
  onType,
  onLeave,
}: {
  id?: string;
  name: string;
  shown: string;
  step: number | "any";
  min?: number;
  unit?: string;
  width: number;
  placeholder?: string;
  compact?: boolean;
  look?: DialLook;
  disabled?: boolean;
  lowest?: boolean;
  onStep: (by: -1 | 1) => void;
  onType: (text: string) => void;
  onLeave: () => void;
}) {
  const look = stepLook[compact ? "compact" : drawn];
  return (
    <div className={`${look.box} items-stretch overflow-hidden`}>
      <button type="button" data-step="" aria-label={`Lower ${name}`} disabled={disabled || lowest} onClick={() => onStep(-1)} className={`${stepButton} ${look.button}`}>
        {look.lower}
      </button>
      <label className={`flex items-center gap-1 focus-within:outline-2 focus-within:-outline-offset-2 focus-within:outline-(--set-accent) ${look.label}`}>
        <input
          id={id}
          type="number"
          inputMode={step === "any" ? "decimal" : "numeric"}
          min={min}
          step={step}
          value={shown}
          placeholder={placeholder}
          disabled={disabled}
          onChange={(e) => onType(e.target.value)}
          onBlur={onLeave}
          aria-label={name}
          style={{ width: compact ? `round(up, ${width}ch, 1px)` : `${width}ch` }}
          className={`h-full appearance-none bg-transparent font-flow-mono tabular-nums text-(--set-text) outline-none [appearance:textfield] placeholder:font-normal placeholder:text-(--set-dim) disabled:cursor-not-allowed disabled:opacity-50 [&::-webkit-inner-spin-button]:appearance-none ${look.input}`}
        />
        {unit && <span className={`${look.unit} text-(--set-dim)`}>{unit}</span>}
      </label>
      <button type="button" data-step="" aria-label={`Raise ${name}`} disabled={disabled} onClick={() => onStep(1)} className={`${stepButton} ${look.button} ${look.raiseEdge}`}>
        {look.raise}
      </button>
    </div>
  );
}

const scaled = (value: string, scale: number) => (scale === 1 || !Number.isFinite(numberIn(value)) ? value : inUnits(numberIn(value), scale));
const unscaled = (typed: string, scale: number) => (scale === 1 || !Number.isFinite(numberIn(typed)) ? typed : String(Math.round(numberIn(typed) * scale)));

export function Stepper({
  look = "regular",
  id,
  name,
  value,
  saved,
  step,
  unit,
  scale = 1,
  onChange,
  children,
}: {
  look?: DialLook;
  id: string;
  name: string;
  value: string;
  saved: string;
  step: number;
  unit?: string;
  scale?: number;
  onChange: (value: string) => void;
  children?: ReactNode;
}) {
  const [typed, setTyped] = useState<string>();
  const shown = typed !== undefined && unscaled(typed, scale) === value ? typed : scaled(value, scale);
  return (
    <div className={`flex flex-col items-end ${look === "drawn" ? "relative gap-1.5 has-[>:nth-child(2)]:top-[0.25px]" : "gap-2"}`}>
      <StepBox
        look={look}
        id={id}
        name={name}
        shown={shown}
        step={step / scale}
        min={0}
        unit={unit}
        width={look === "drawn" ? Math.max(1, shown.length) : Math.max(4, shown.length + 2)}
        onStep={(by) => onChange(stepped(value, saved, step, by))}
        onType={(text) => {
          setTyped(text);
          onChange(unscaled(text, scale));
        }}
        onLeave={() => setTyped(undefined)}
      />
      {children}
    </div>
  );
}
