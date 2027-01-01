import type { KeyboardEvent } from "react";

const TONES = {
  accent: { on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)" },
  status: { on: "border-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-err)/60 bg-(--set-err)/15", knobOff: "bg-(--set-err)" },
  experiment: { on: "border-(--set-ok-text) bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-dim) bg-(--set-bg)", knobOff: "bg-(--set-muted)" },
};

const GROWS = { track: "max-sm:h-8 max-sm:w-14", knob: "shadow-sm max-sm:size-6", on: "max-sm:translate-x-6" };
const DRAWN = { track: "", knob: "", on: "" };

export type SwitchTone = keyof typeof TONES;

export function SwitchTrack({ checked, disabled = false, tone = "accent" }: { checked: boolean; disabled?: boolean; tone?: SwitchTone }) {
  const look = TONES[tone];
  const size = tone === "experiment" ? DRAWN : GROWS;
  return (
    <span
      aria-hidden="true"
      data-switch-track=""
      data-checked={checked ? "" : undefined}
      className={`relative inline-flex h-7 w-12 shrink-0 rounded-full border transition-colors ${size.track} motion-reduce:transition-none ${checked ? look.on : look.off} ${disabled ? "opacity-40" : ""}`}
    >
      <span className={`pointer-events-none absolute top-[3px] left-[3px] size-5 rounded-full transition-transform duration-200 ease-out ${size.knob} motion-reduce:transition-none ${checked ? `translate-x-5 ${look.knobOn} ${size.on}` : look.knobOff}`} />
    </span>
  );
}

export function Switch({ id, label, checked, disabled = false, tone, onChange }: { id?: string; label: string; checked: boolean; disabled?: boolean; tone?: SwitchTone; onChange: (checked: boolean) => void }) {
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
