import type { SelectHTMLAttributes } from "react";
import { ChevronIcon } from "./accountIcons";

type Tone = "plain" | "override";

const LOOK: Record<Tone, { box: string; chevron: string }> = {
  plain: { box: "border-(--set-border) bg-(--set-card) text-(--set-text)", chevron: "text-(--set-muted)" },
  override: { box: "border-(--set-accent-text)/50 bg-(--set-accent-wash) font-medium text-(--set-accent-text)", chevron: "text-(--set-accent-text)" },
};

export const settingBox = (tone: Tone = "plain") => `h-10 w-full rounded-lg border text-sm ${LOOK[tone].box}`;
export const settingPick = (tone: Tone = "plain") => `${settingBox(tone)} flex items-center gap-2 pr-9 pl-3 text-left disabled:opacity-50`;

export function SettingSelect({ tone = "plain", width = "", mono = false, options, ...select }: Omit<SelectHTMLAttributes<HTMLSelectElement>, "className"> & { tone?: Tone; width?: string; mono?: boolean; options: readonly { value: string; label: string }[] }) {
  return (
    <span className={`relative block ${width}`}>
      <select {...select} className={`${settingBox(tone)} appearance-none pr-9 pl-3 disabled:opacity-50 ${mono ? "font-mono" : ""}`}>
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      <ChevronIcon className={`pointer-events-none absolute top-1/2 right-3 -translate-y-1/2 ${LOOK[tone].chevron}`} />
    </span>
  );
}
