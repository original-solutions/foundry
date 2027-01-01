import type { KeyboardEvent } from "react";

const soft = {
  track: "h-7 w-12 border max-sm:h-8 max-sm:w-14",
  knob: "size-5 shadow-sm max-sm:size-6",
  slid: "translate-x-5 max-sm:translate-x-6",
};
const solid = {
  track: "h-[26px] w-[46px] outline-1 outline-offset-[-0.5px] outline-solid",
  knob: "size-5",
  slid: "translate-x-5",
};

const TONES = {
  accent: { ...soft, on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)" },
  status: { ...soft, on: "border-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-err)/60 bg-(--set-err)/15", knobOff: "bg-(--set-err)" },
  solid: { ...solid, on: "bg-(--set-accent) outline-(--set-accent)", knobOn: "bg-(--set-on-accent)", off: "bg-(--set-bg) outline-(--set-dim)", knobOff: "bg-(--set-muted)" },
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
      <span className={`pointer-events-none absolute top-[3px] left-[3px] rounded-full transition-transform duration-200 ease-out motion-reduce:transition-none ${look.knob} ${checked ? `${look.slid} ${look.knobOn}` : look.knobOff}`} />
    </span>
  );
}

export function Switch({ id, label, describedBy, checked, disabled = false, tone, onChange }: { id?: string; label: string; describedBy?: string; checked: boolean; disabled?: boolean; tone?: SwitchTone; onChange: (checked: boolean) => void }) {
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (!disabled) onChange(!checked);
  };
  return (
    <span className="relative inline-flex shrink-0">
      <input
        id={id}
        type="checkbox"
        role="switch"
        aria-label={label}
        aria-describedby={describedBy}
        checked={checked}
        disabled={disabled}
        onChange={(e) => {
          if (!disabled) onChange(e.target.checked);
        }}
        onKeyDown={onKeyDown}
        className="absolute inset-0 z-10 m-0 size-full cursor-pointer appearance-none rounded-full focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-(--set-accent) disabled:cursor-not-allowed"
      />
      <SwitchTrack checked={checked} disabled={disabled} tone={tone} />
    </span>
  );
}
