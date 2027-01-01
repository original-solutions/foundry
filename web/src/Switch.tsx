import type { KeyboardEvent } from "react";

const WIDE = {
  track: "h-7 w-12 border max-sm:h-8 max-sm:w-14",
  knob: "top-[3px] left-[3px] size-5 shadow-sm max-sm:size-6",
  moved: "translate-x-5 max-sm:translate-x-6",
};

const SMALL = {
  track: "h-[22px] w-10 outline-1 outline-offset-[-0.5px] outline-solid max-md:h-[27px] max-md:w-[47px]",
  knob: "top-0.5 left-0.5 size-[18px] max-md:size-[23px]",
  moved: "translate-x-[18px] max-md:translate-x-5",
};

const TONES = {
  accent: { ...WIDE, on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)" },
  status: { ...WIDE, on: "border-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-err)/60 bg-(--set-err)/15", knobOff: "bg-(--set-err)" },
  gate: { ...SMALL, on: "outline-(--set-ok-track)/60 bg-(--set-ok-track)/20", knobOn: "bg-(--set-ok)", off: "outline-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-dim)" },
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
      <span className={`pointer-events-none absolute rounded-full transition-transform duration-200 ease-out motion-reduce:transition-none ${look.knob} ${checked ? `${look.moved} ${look.knobOn}` : look.knobOff}`} />
    </span>
  );
}

export function Switch({ id, label, checked, disabled = false, tone, describedBy, onChange }: { id?: string; label: string; checked: boolean; disabled?: boolean; tone?: SwitchTone; describedBy?: string; onChange: (checked: boolean) => void }) {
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
