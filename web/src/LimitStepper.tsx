import { useState } from "react";
import { limitShown, limitStepped, limitSteps, type LimitKey } from "./machineLimits";

const step = "grid w-[31px] shrink-0 place-items-center text-(--set-muted) enabled:hover:bg-(--set-raised) enabled:hover:text-(--set-text) disabled:opacity-40 max-sm:w-10";

function Sign({ plus = false }: { plus?: boolean }) {
  return (
    <svg aria-hidden="true" width="10" height="10" viewBox="0 0 10 10" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round">
      <path d={plus ? "M1 5h8M5 1v8" : "M1 5h8"} />
    </svg>
  );
}

export function LimitStepper({ id, limit, label, value, disabled = false, onChange }: { id?: string; limit: LimitKey; label: string; value: string; disabled?: boolean; onChange: (value: string) => void }) {
  const [typed, setTyped] = useState<string>();
  const { least, unit } = limitSteps[limit];
  const shown = typed !== undefined && typed === value ? typed : limitShown(limit, value);
  const blank = value.trim() === "";
  const to = (by: -1 | 1) => {
    setTyped(undefined);
    onChange(limitStepped(limit, value, by));
  };
  return (
    <span className="inline-flex h-8 items-stretch justify-self-start divide-x divide-(--set-border) overflow-hidden rounded-md border border-(--set-border) bg-(--set-card) max-sm:h-10">
      <button type="button" data-step="" aria-label={`Lower ${label}`} disabled={disabled || (!blank && Number(value) <= least)} onClick={() => to(-1)} className={step}>
        <Sign />
      </button>
      <label className="flex items-center justify-center gap-1 px-2.5 focus-within:outline-2 focus-within:-outline-offset-2 focus-within:outline-(--set-accent)">
        <input
          id={id}
          type="number"
          inputMode="decimal"
          step="any"
          aria-label={label}
          disabled={disabled}
          value={shown}
          placeholder="none"
          onChange={(e) => {
            setTyped(e.target.value);
            onChange(e.target.value);
          }}
          onBlur={() => setTyped(undefined)}
          style={{ width: `${blank ? 4 : Math.max(1, shown.length)}ch` }}
          className="h-full appearance-none bg-transparent text-center font-flow-mono text-[13px] font-medium text-(--set-text) tabular-nums outline-none [appearance:textfield] placeholder:font-normal placeholder:text-(--set-dim) disabled:opacity-50 [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
        />
        {unit && !blank && <span className="font-flow-mono text-[11px] text-(--set-dim)">{unit}</span>}
      </label>
      <button type="button" data-step="" aria-label={`Raise ${label}`} disabled={disabled} onClick={() => to(1)} className={step}>
        <Sign plus />
      </button>
    </span>
  );
}
