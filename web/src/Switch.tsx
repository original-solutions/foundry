import type { KeyboardEvent, ReactNode } from "react";

const TONES = {
  accent: { on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)" },
  status: { on: "border-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-err)/60 bg-(--set-err)/15", knobOff: "bg-(--set-err)" },
  power: { on: "border-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-dim)" },
};

const SIZES = {
  regular: { track: "h-7 w-12 max-sm:h-8 max-sm:w-14", knob: "top-[3px] left-[3px] size-5 shadow-sm max-sm:size-6", slide: "translate-x-5 max-sm:translate-x-6" },
  compact: { track: "h-5 w-9", knob: "top-0.5 left-0.5 size-3.5", slide: "translate-x-4" },
};

export type SwitchTone = keyof typeof TONES;
export type SwitchSize = keyof typeof SIZES;

export function SwitchTrack({ checked, disabled = false, tone = "accent", size = "regular" }: { checked: boolean; disabled?: boolean; tone?: SwitchTone; size?: SwitchSize }) {
  const look = TONES[tone];
  const shape = SIZES[size];
  return (
    <span
      aria-hidden="true"
      data-switch-track=""
      data-checked={checked ? "" : undefined}
      className={`relative inline-flex shrink-0 rounded-full border transition-colors ${shape.track} motion-reduce:transition-none ${checked ? look.on : look.off} ${disabled ? "opacity-40" : ""}`}
    >
      <span className={`pointer-events-none absolute rounded-full transition-transform duration-200 ease-out motion-reduce:transition-none ${shape.knob} ${checked ? `${shape.slide} ${look.knobOn}` : look.knobOff}`} />
    </span>
  );
}

export function Switch({ id, label, checked, disabled = false, tone, size, onChange, children }: { id?: string; label: string; checked: boolean; disabled?: boolean; tone?: SwitchTone; size?: SwitchSize; onChange: (checked: boolean) => void; children?: ReactNode }) {
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (!disabled) onChange(!checked);
  };
  return (
    <span className="relative isolate inline-flex shrink-0 items-center">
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
      {children && (
        <span aria-hidden="true" className={disabled ? "opacity-40" : undefined}>
          {children}
        </span>
      )}
      <SwitchTrack checked={checked} disabled={disabled} tone={tone} size={size} />
    </span>
  );
}
