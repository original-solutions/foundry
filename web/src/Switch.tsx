import type { KeyboardEvent } from "react";

const TONES = {
  accent: { on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)" },
  status: { on: "border-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-err)/60 bg-(--set-err)/15", knobOff: "bg-(--set-err)" },
  gate: { on: "outline-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "outline-(--set-dim) bg-(--set-bg)", knobOff: "bg-(--set-muted)" },
};

const SIZES = {
  regular: { track: "h-7 w-12 border max-sm:h-8 max-sm:w-14", knob: "shadow-sm max-sm:size-6", slid: "max-sm:translate-x-6" },
  compact: { track: "h-[26px] w-[46px] outline-1 -outline-offset-[0.5px]", knob: "", slid: "" },
};

export type SwitchTone = keyof typeof TONES;

interface TrackProps {
  checked: boolean;
  disabled?: boolean;
  tone?: SwitchTone;
  size?: keyof typeof SIZES;
}

export function SwitchTrack({ checked, disabled = false, tone = "accent", size = "regular" }: TrackProps) {
  const look = TONES[tone];
  const { track, knob, slid } = SIZES[size];
  return (
    <span
      aria-hidden="true"
      data-switch-track=""
      data-checked={checked ? "" : undefined}
      className={`relative inline-flex shrink-0 rounded-full transition-colors ${track} motion-reduce:transition-none ${checked ? look.on : look.off} ${disabled ? "opacity-40" : ""}`}
    >
      <span className={`pointer-events-none absolute top-[3px] left-[3px] size-5 rounded-full transition-transform duration-200 ease-out ${knob} motion-reduce:transition-none ${checked ? `translate-x-5 ${look.knobOn} ${slid}` : look.knobOff}`} />
    </span>
  );
}

interface SwitchProps extends TrackProps {
  id?: string;
  label: string;
  describedBy?: string;
  onChange: (checked: boolean) => void;
}

export function Switch({ id, label, describedBy, checked, disabled = false, tone, size, onChange }: SwitchProps) {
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
      <SwitchTrack checked={checked} disabled={disabled} tone={tone} size={size} />
    </span>
  );
}
