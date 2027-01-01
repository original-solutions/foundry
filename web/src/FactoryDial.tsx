import { useState, type ReactNode } from "react";
import { PlusIcon } from "./accountIcons";
import { inUnits, numberIn, stepped } from "./dial";
import { MinusIcon } from "./machineIcons";
import { rove } from "./roving";
import { changeMark } from "./SettingsRow";
import { Switch } from "./Switch";

export function ClaimBanner({ id, paused, summary, changed, stale, note, disabled = false, onChange }: { id: string; paused: boolean; summary: string; changed: boolean; stale: boolean; note?: ReactNode; disabled?: boolean; onChange: (paused: boolean) => void }) {
  const on = !paused;
  const mark = changeMark({ changed, stale });
  return (
    <div
      data-land="paused"
      {...mark.attributes}
      className={`flex flex-wrap items-center gap-x-4 gap-y-3 rounded-xl border px-5 py-4 ${on ? "border-(--set-ok)/50 bg-(--set-ok)/5" : "border-(--set-err)/50 bg-(--set-err)/5"} ${changed || stale ? mark.className : ""}`}
    >
      <span aria-hidden className={`size-2 shrink-0 rounded-full ${on ? "bg-(--set-ok)" : "bg-(--set-err)"}`} />
      <div className="min-w-0 flex-1 basis-60">
        <p className="text-[15px] font-semibold text-(--set-text)">{on ? "Claiming new issues" : "Not claiming new issues"}</p>
        <p className="mt-0.5 text-[13px] text-(--set-muted)">{summary}</p>
        {note}
      </div>
      <div className="flex flex-col items-end gap-1.5 max-sm:w-full">
        <span className="flex items-center gap-3">
          <span className={`text-sm font-semibold ${on ? "text-(--set-ok)" : "text-(--set-err)"}`}>{on ? "On" : "Off"}</span>
          <Switch id={id} label="Claim new issues" tone="status" checked={on} disabled={disabled} onChange={(claiming) => onChange(!claiming)} />
        </span>
        <span className="text-xs text-(--set-dim)">Runs already going carry on</span>
      </div>
    </div>
  );
}

export function Segmented<T extends string>({ id, label, options, value, text = (option) => option, disabled = false, onChange }: { id?: string; label: string; options: readonly T[]; value: T; text?: (option: T) => string; disabled?: boolean; onChange: (value: T) => void }) {
  const shown = value && !options.includes(value) ? [...options, value] : options;
  return (
    <div id={id} role="radiogroup" aria-label={label} onKeyDown={(event) => rove(event, "[role=radio]")?.click()} className="inline-flex rounded-lg border border-(--set-border) bg-(--set-card) p-0.5">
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
            className={`h-8 min-w-14 max-sm:min-h-10 rounded-md px-3 text-[13px] focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-(--set-accent-text) disabled:cursor-not-allowed disabled:opacity-50 ${on ? "bg-(--set-raised) font-semibold text-(--set-text)" : "text-(--set-muted) enabled:hover:text-(--set-text)"}`}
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
    <span className="flex items-center gap-3">
      <span aria-hidden className="h-1 w-40 overflow-hidden rounded-full bg-(--set-raised)">
        <span className={`block h-full rounded-full ${warm ? "bg-(--set-warn)" : "bg-(--set-muted)"}`} style={{ width: `${share * 100}%` }} />
      </span>
      <span className="font-flow-mono text-xs whitespace-nowrap text-(--set-muted)">{words}</span>
    </span>
  );
}

const stepButton =
  "grid place-items-center bg-(--set-card) text-base leading-none text-(--set-muted) select-none enabled:hover:bg-(--set-raised) enabled:hover:text-(--set-text) enabled:active:bg-(--set-border) disabled:cursor-not-allowed disabled:opacity-50 focus-visible:relative focus-visible:outline-2 focus-visible:outline-(--set-accent) max-sm:h-11 max-sm:w-11";

const stepLook = {
  regular: { box: "flex rounded-lg divide-x divide-(--set-border) border border-(--set-border)", button: "h-9 w-10", raiseEdge: "", label: "h-9 px-2", input: "text-center text-sm", unit: "text-xs", lower: "−", raise: "+" },
  compact: {
    box: "inline-flex justify-self-start rounded-md outline-1 -outline-offset-[0.5px] outline-(--set-border)",
    button: "h-8 w-8",
    raiseEdge: "border-l border-(--set-border) pr-px",
    label: "-mx-[0.5px] h-8 border-l border-(--set-border) px-3",
    input: "text-left text-[13px] font-medium",
    unit: "-mr-px min-w-[17px] text-[11px]",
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
  disabled?: boolean;
  lowest?: boolean;
  onStep: (by: -1 | 1) => void;
  onType: (text: string) => void;
  onLeave: () => void;
}) {
  const look = compact ? stepLook.compact : stepLook.regular;
  return (
    <div className={`${look.box} items-stretch overflow-hidden`}>
      <button type="button" data-step="" aria-label={`Lower ${name}`} disabled={disabled || lowest} onClick={() => onStep(-1)} className={`${stepButton} ${look.button}`}>
        {look.lower}
      </button>
      <label className={`flex items-center justify-center gap-1 bg-(--set-card) focus-within:outline-2 focus-within:-outline-offset-2 focus-within:outline-(--set-accent) max-sm:h-11 ${look.label}`}>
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
    <div className="flex flex-col items-end gap-2">
      <StepBox
        id={id}
        name={name}
        shown={shown}
        step={step / scale}
        min={0}
        unit={unit}
        width={Math.max(4, shown.length + 2)}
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
