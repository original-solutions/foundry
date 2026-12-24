import type { KeyboardEvent } from "react";

export function SwitchTrack({ checked, disabled = false }: { checked: boolean; disabled?: boolean }) {
  return (
    <span
      aria-hidden="true"
      data-switch-track=""
      data-checked={checked ? "" : undefined}
      className={`relative inline-flex h-7 w-12 shrink-0 rounded-full border transition-colors max-sm:h-8 max-sm:w-14 motion-reduce:transition-none ${checked ? "border-(--set-accent)/60 bg-(--set-accent)/20" : "border-(--set-border) bg-(--set-raised)"} ${disabled ? "opacity-40" : ""}`}
    >
      <span className={`pointer-events-none absolute top-[3px] left-[3px] size-5 rounded-full shadow-sm transition-transform duration-200 ease-out max-sm:size-6 motion-reduce:transition-none ${checked ? "translate-x-5 bg-(--set-accent) max-sm:translate-x-6" : "bg-(--set-muted)"}`} />
    </span>
  );
}

export function Switch({ id, label, checked, disabled = false, onChange }: { id?: string; label: string; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void }) {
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
      <SwitchTrack checked={checked} disabled={disabled} />
    </span>
  );
}
