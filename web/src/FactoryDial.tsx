import { everyWords, slotBars, stepped, type Bar } from "./dial";

const num = (text: string) => (text.trim() === "" ? NaN : Number(text));

export function ClaimSwitch({ id, paused, onChange }: { id: string; paused: boolean; onChange: (paused: boolean) => void }) {
  return (
    <span className="inline-flex items-center gap-3">
      <span className="relative inline-flex">
        <input
          id={id}
          type="checkbox"
          role="switch"
          checked={paused}
          onChange={(e) => onChange(e.target.checked)}
          className="peer h-7 w-12 cursor-pointer appearance-none rounded-full border border-(--set-border) bg-(--set-raised) transition-colors checked:border-(--set-warn)/60 checked:bg-(--set-warn)/20 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-(--set-accent) max-sm:h-8 max-sm:w-14 motion-reduce:transition-none"
        />
        <span
          aria-hidden
          className="pointer-events-none absolute top-1 left-1 size-5 rounded-full bg-(--set-muted) shadow-sm transition-transform duration-200 ease-out peer-checked:translate-x-5 peer-checked:bg-(--set-warn) max-sm:size-6 max-sm:peer-checked:translate-x-6 motion-reduce:transition-none"
        />
      </span>
      <span className={`inline-flex items-center gap-1.5 text-sm font-medium ${paused ? "text-(--set-warn)" : "text-(--set-text)"}`}>
        {!paused && <span aria-hidden className="size-1.5 rounded-full bg-(--set-ok)" />}
        {paused ? "Paused" : "Claiming"}
      </span>
    </span>
  );
}

const barLook: Record<Bar, string> = {
  kept: "bg-(--set-accent)",
  added: "bg-(--set-accent-text)/50 motion-safe:animate-state-in",
  dropped: "border border-(--set-dim) bg-transparent",
};

function Slots({ saved, now }: { saved: string; now: string }) {
  const { bars, more } = slotBars(num(saved), num(now));
  if (bars.length === 0) return null;
  return (
    <span aria-hidden className="flex flex-wrap items-center gap-1">
      {bars.map((kind, i) => (
        <span key={i} data-slot={kind} className={`h-4 w-2 rounded-[2px] ${barLook[kind]}`} />
      ))}
      {more > 0 && <span className="ml-1 font-flow-mono text-xs text-(--set-dim)">+{more}</span>}
    </span>
  );
}

const stepButton =
  "grid h-9 w-9 place-items-center border border-l-0 border-(--set-border) bg-(--set-raised) text-base leading-none text-(--set-muted) select-none hover:bg-(--set-card) hover:text-(--set-text) active:bg-(--set-border) focus-visible:relative focus-visible:outline-2 focus-visible:outline-(--set-accent) max-sm:h-11 max-sm:w-11";

export function Stepper({
  id,
  name,
  value,
  saved,
  step,
  reads,
  onChange,
}: {
  id: string;
  name: string;
  value: string;
  saved: string;
  step: number;
  reads?: "slots" | "every";
  onChange: (value: string) => void;
}) {
  const every = reads === "every" ? everyWords(num(value)) : undefined;
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
      <div className="flex items-stretch">
        <input
          id={id}
          type="number"
          inputMode="numeric"
          min={0}
          step={step}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          aria-label={name}
          className={`h-9 w-24 rounded-l rounded-r-none px-2 text-center font-flow-mono text-sm tabular-nums border border-(--set-border) bg-(--set-card) text-(--set-text) focus:border-(--set-dim) max-sm:h-11`}
        />
        <button type="button" aria-label={`Lower ${name}`} onClick={() => onChange(stepped(value, saved, step, -1))} className={stepButton}>
          −
        </button>
        <button type="button" aria-label={`Raise ${name}`} onClick={() => onChange(stepped(value, saved, step, 1))} className={`${stepButton} rounded-r`}>
          +
        </button>
      </div>
      {reads === "slots" && <Slots saved={saved} now={value} />}
      {every && <span className="text-xs text-(--set-muted)">{every}</span>}
    </div>
  );
}
