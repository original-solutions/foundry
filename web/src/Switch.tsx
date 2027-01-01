import type { KeyboardEvent } from "react";

const TONES = {
  accent: { on: "border-(--set-accent)/60 bg-(--set-accent)/20", knobOn: "bg-(--set-accent)", off: "border-(--set-border) bg-(--set-raised)", knobOff: "bg-(--set-muted)" },
  status: { on: "border-(--set-ok)/60 bg-(--set-ok)/20", knobOn: "bg-(--set-ok)", off: "border-(--set-err)/60 bg-(--set-err)/15", knobOff: "bg-(--set-err)" },
};

export type SwitchTone = keyof typeof TONES;

export function SwitchTrack({ checked, disabled = false, tone = "accent" }: { checked: boolean; disabled?: boolean; tone?: SwitchTone }) {
  const look = TONES[tone];
  return (
    <span
      aria-hidden="true"
      data-switch-track=""
      data-checked={checked ? "" : undefined}
      className={`relative inline-flex h-7 w-12 shrink-0 rounded-full border transition-colors max-sm:h-8 max-sm:w-14 motion-reduce:transition-none ${checked ? look.on : look.off} ${disabled ? "opacity-40" : ""}`}
    >
      <span className={`pointer-events-none absolute top-[3px] left-[3px] size-5 rounded-full shadow-sm transition-transform duration-200 ease-out max-sm:size-6 motion-reduce:transition-none ${checked ? `translate-x-5 ${look.knobOn} max-sm:translate-x-6` : look.knobOff}`} />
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

const SIZES = {
  small: { box: "h-5 w-[63px]", word: "text-[12px]", track: "h-5 w-9", thumb: "top-[3px] size-3.5", on: "left-[19px]" },
  large: { box: "h-[26px] w-20", word: "text-[14px]", track: "h-[26px] w-[46px]", thumb: "top-[3px] size-5", on: "left-[23px]" },
};

export function PowerSwitch({
  id,
  label,
  checked,
  disabled = false,
  size,
  role = "switch",
  describedBy,
  onChange,
}: {
  id?: string;
  label?: string;
  checked: boolean;
  disabled?: boolean;
  size: keyof typeof SIZES;
  role?: "switch" | "checkbox";
  describedBy?: string;
  onChange: (checked: boolean) => void;
}) {
  const look = SIZES[size];
  return (
    <span className={`relative inline-flex shrink-0 items-center justify-between ${look.box}`}>
      <input
        id={id}
        type="checkbox"
        role={role === "switch" ? "switch" : undefined}
        aria-label={label}
        aria-describedby={describedBy}
        checked={checked}
        disabled={disabled}
        onChange={(e) => {
          if (!disabled) onChange(e.target.checked);
        }}
        onKeyDown={(e) => {
          if (role !== "switch" || e.key !== "Enter") return;
          e.preventDefault();
          if (!disabled) onChange(!checked);
        }}
        className="absolute inset-0 z-10 m-0 size-full cursor-pointer appearance-none rounded-full focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-(--set-accent) disabled:cursor-not-allowed"
      />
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
