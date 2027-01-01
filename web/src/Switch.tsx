import type { KeyboardEvent } from "react";

const TONES = {
  accent: { on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)", track: "border max-sm:h-8 max-sm:w-14", knob: "top-[3px] left-[3px] shadow-sm max-sm:size-6", slid: "max-sm:translate-x-6" },
  status: { on: "outline-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "outline-(--set-dim) bg-(--set-bg)", knobOff: "bg-(--set-muted)", track: "outline-1 outline-offset-[-0.5px] outline-solid", knob: "top-1 left-1", slid: "" },
};

export type SwitchTone = keyof typeof TONES;

export function SwitchTrack({ checked, disabled = false, tone = "accent" }: { checked: boolean; disabled?: boolean; tone?: SwitchTone }) {
  const look = TONES[tone];
  return (
    <span
      aria-hidden="true"
      data-switch-track=""
      data-checked={checked ? "" : undefined}
      className={`relative inline-flex h-7 w-12 shrink-0 rounded-full transition-colors motion-reduce:transition-none ${look.track} ${checked ? look.on : look.off} ${disabled ? "opacity-40" : ""}`}
    >
      <span className={`pointer-events-none absolute size-5 rounded-full transition-transform duration-200 ease-out motion-reduce:transition-none ${look.knob} ${checked ? `translate-x-5 ${look.knobOn} ${look.slid}` : look.knobOff}`} />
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
