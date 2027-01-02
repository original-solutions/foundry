import type { KeyboardEvent, ReactNode } from "react";

const soft = {
  track: "h-7 w-12 border max-sm:h-8 max-sm:w-14",
  knob: "top-[3px] left-[3px] size-5 shadow-sm max-sm:size-6",
  slid: "translate-x-5 max-sm:translate-x-6",
};
const drawn = { track: "h-7 w-12 border", knob: "top-[3px] left-[3px] size-5", slid: "translate-x-5" };
const solid = {
  track: "h-[26px] w-[46px] outline-1 outline-offset-[-0.5px] outline-solid",
  knob: "top-[3px] left-[3px] size-5",
  slid: "translate-x-5",
};

const outlined = {
  track: "h-7 w-12 outline-1 outline-offset-[-0.5px] outline-solid",
  knob: "top-1 left-1 size-5",
  slid: "translate-x-5",
};
const small = {
  track: "h-[22px] w-10 outline-1 outline-offset-[-0.5px] outline-solid max-md:h-[27px] max-md:w-[47px]",
  knob: "top-0.5 left-0.5 size-[18px] max-md:size-[23px]",
  slid: "translate-x-[18px] max-md:translate-x-5",
};

const TONES = {
  accent: { ...soft, on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)" },
  status: { ...outlined, on: "outline-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "outline-(--set-dim) bg-(--set-bg)", knobOff: "bg-(--set-muted)" },
  solid: { ...solid, on: "bg-(--set-accent) outline-(--set-accent)", knobOn: "bg-(--set-on-accent)", off: "bg-(--set-bg) outline-(--set-dim)", knobOff: "bg-(--set-muted)" },
  gate: { ...small, on: "outline-(--set-ok-track)/60 bg-(--set-ok-track)/20", knobOn: "bg-(--set-ok)", off: "outline-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-dim)" },
  experiment: { ...drawn, on: "border-(--set-ok-text) bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-dim) bg-(--set-bg)", knobOff: "bg-(--set-muted)" },
};

export type SwitchTone = keyof typeof TONES;

export function SwitchTrack({ checked, disabled = false, tone = "accent" }: { checked: boolean; disabled?: boolean; tone?: SwitchTone }) {
  const look = TONES[tone];
  return (
    <span
      aria-hidden="true"
      data-switch-track=""
      data-checked={checked ? "" : undefined}
      className={`relative inline-flex shrink-0 rounded-full transition-colors motion-reduce:transition-none ${look.track} ${checked ? look.on : look.off} ${disabled ? "opacity-40" : ""}`}
    >
      <span className={`pointer-events-none absolute rounded-full transition-transform duration-200 ease-out motion-reduce:transition-none ${look.knob} ${checked ? `${look.slid} ${look.knobOn}` : look.knobOff}`} />
    </span>
  );
}

function CheckboxOver({
  id,
  label,
  checked,
  disabled,
  pending = false,
  landing,
  role = "switch",
  describedBy,
  outline,
  onChange,
}: {
  id?: string;
  label?: string;
  checked: boolean;
  disabled: boolean;
  pending?: boolean;
  landing?: string;
  role?: "switch" | "checkbox";
  describedBy?: string;
  outline: string;
  onChange: (checked: boolean) => void;
}) {
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (role !== "switch" || e.key !== "Enter") return;
    e.preventDefault();
    if (!disabled && !pending) onChange(!checked);
  };
  return (
    <input
      id={id}
      type="checkbox"
      role={role === "switch" ? "switch" : undefined}
      aria-label={label}
      aria-describedby={describedBy}
      data-landing={landing}
      checked={checked}
      disabled={disabled}
      aria-disabled={pending || undefined}
      onClick={(e) => {
        if (pending) e.preventDefault();
      }}
      onChange={(e) => {
        if (!disabled && !pending) onChange(e.target.checked);
      }}
      onKeyDown={onKeyDown}
      className={`absolute inset-0 z-10 m-0 size-full cursor-pointer appearance-none rounded-full focus-visible:outline-2 focus-visible:outline-(--set-accent) disabled:cursor-not-allowed aria-disabled:cursor-default ${outline}`}
    />
  );
}

export function Switch({ id, label, describedBy, checked, disabled = false, pending, tone, onChange }: { id?: string; label: string; describedBy?: string; checked: boolean; disabled?: boolean; pending?: boolean; tone?: SwitchTone; onChange: (checked: boolean) => void }) {
  return (
    <span className="relative isolate inline-flex shrink-0">
      <CheckboxOver id={id} label={label} describedBy={describedBy} checked={checked} disabled={disabled} pending={pending} outline="focus-visible:outline-offset-2" onChange={onChange} />
      <SwitchTrack checked={checked} disabled={disabled} tone={tone} />
    </span>
  );
}

const SIZES = {
  small: { box: "h-5", word: "min-w-[27px] text-[12px]", track: "h-5 w-9", thumb: "top-[3px] size-3.5", on: "left-[19px]" },
  large: { box: "h-[26px]", word: "min-w-[34px] text-[14px]", track: "h-[26px] w-[46px]", thumb: "top-[3px] size-5", on: "left-[23px]" },
};

export function PowerSwitch({
  id,
  label,
  checked,
  disabled = false,
  pending,
  landing,
  size,
  role = "switch",
  describedBy,
  onChange,
  children,
}: {
  id?: string;
  label?: string;
  checked: boolean;
  disabled?: boolean;
  pending?: boolean;
  landing?: string;
  size: keyof typeof SIZES;
  role?: "switch" | "checkbox";
  describedBy?: string;
  onChange: (checked: boolean) => void;
  children?: ReactNode;
}) {
  const look = SIZES[size];
  return (
    <span className={`relative isolate inline-flex shrink-0 items-center ${look.box}`}>
      <CheckboxOver id={id} label={label} checked={checked} disabled={disabled} pending={pending} landing={landing} role={role} describedBy={describedBy} outline="focus-visible:outline-offset-4" onChange={onChange} />
      {children && (
        <span aria-hidden="true" className={disabled ? "opacity-40" : undefined}>
          {children}
        </span>
      )}
      <span aria-hidden="true" className={`mb-px leading-[normal] font-semibold ${disabled ? "opacity-40" : ""} ${look.word} ${checked ? "text-(--set-ok-text)" : "text-(--set-muted)"}`}>
        {checked ? "On" : "Off"}
      </span>
      <span
        aria-hidden="true"
        data-switch-track=""
        data-checked={checked ? "" : undefined}
        className={`relative rounded-full outline -outline-offset-[0.5px] transition-colors motion-reduce:transition-none ${look.track} ${disabled ? "opacity-40" : ""} ${checked ? "bg-(--set-ok)/20 outline-(--set-ok)/60" : "bg-(--set-bg) outline-(--set-dim)"}`}
      >
        <span className={`absolute rounded-full transition-[left] duration-200 ease-out motion-reduce:transition-none ${look.thumb} ${checked ? `bg-(--set-ok) ${look.on}` : "left-[3px] bg-(--set-muted)"}`} />
      </span>
    </span>
  );
}
