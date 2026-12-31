import type { ComponentProps, SelectHTMLAttributes } from "react";
import { ChevronIcon } from "./accountIcons";
import { EffortPicker } from "./EffortPicker";

type Tone = "plain" | "override";

const LOOK: Record<Tone, { box: string; chevron: string }> = {
  plain: { box: "border-(--set-border) bg-(--set-card) text-(--set-text)", chevron: "text-(--set-muted)" },
  override: { box: "border-(--set-accent-text)/50 bg-(--set-accent-wash) font-medium text-(--set-accent-text)", chevron: "text-(--set-accent-text)" },
};

const settingBox = (tone: Tone = "plain", size = "h-10 text-sm") => `${size} w-full rounded-lg border ${LOOK[tone].box}`;

export function SettingPick({ tone = "plain", className = "", children, ...pick }: ComponentProps<"button"> & { tone?: Tone }) {
  return (
    <button {...pick} type="button" className={`${settingBox(tone)} flex items-center gap-2 px-3 text-left disabled:opacity-50 ${className}`}>
      <span className="min-w-0 flex-1 truncate">{children}</span>
      <ChevronIcon className={`shrink-0 ${LOOK[tone].chevron}`} />
    </button>
  );
}

export function SettingInput({ compact = false, ...input }: Omit<ComponentProps<"input">, "className"> & { compact?: boolean }) {
  return <input autoComplete="off" spellCheck={false} {...input} className={`${settingBox("plain", compact ? "h-[34px] text-[13px]" : undefined)} px-3 font-mono disabled:opacity-50`} />;
}

export function SettingEffort({ tone = "plain", className = "", ...effort }: Omit<ComponentProps<typeof EffortPicker>, "chevron"> & { tone?: Tone }) {
  return <EffortPicker {...effort} className={`${settingBox(tone)} ${className}`} chevron={LOOK[tone].chevron} />;
}

export function SettingSelect({ tone = "plain", width = "", mono = false, options, ...select }: Omit<SelectHTMLAttributes<HTMLSelectElement>, "className"> & { tone?: Tone; width?: string; mono?: boolean; options: readonly { value: string; label: string; disabled?: boolean }[] }) {
  return (
    <span className={`relative block ${width}`}>
      <select {...select} className={`${settingBox(tone)} appearance-none pr-9 pl-3 disabled:opacity-50 ${mono ? "font-mono" : ""}`}>
        {options.map((o) => (
          <option key={o.value} value={o.value} disabled={o.disabled}>
            {o.label}
          </option>
        ))}
      </select>
      <ChevronIcon className={`pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 ${LOOK[tone].chevron}`} />
    </span>
  );
}
