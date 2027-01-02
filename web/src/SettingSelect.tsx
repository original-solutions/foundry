import type { ComponentProps, SelectHTMLAttributes } from "react";
import { focusRing, outlined } from "./AccountDialog";
import { ChevronIcon } from "./accountIcons";
import { EffortPicker } from "./EffortPicker";

type Tone = "plain" | "override";

const LOOK: Record<Tone, { box: string; chevron: string }> = {
  plain: { box: "border-(--set-border) bg-(--set-card) text-(--set-text)", chevron: "text-(--set-muted)" },
  override: { box: "border-(--set-accent-text)/50 bg-(--set-accent-wash) font-medium text-(--set-accent-text)", chevron: "text-(--set-accent-text)" },
};

const memberBox = `h-[34px] rounded-[7px] bg-(--set-card) text-[13px] font-medium text-(--set-text) ${outlined} ${focusRing} has-focus-visible:outline-2 has-focus-visible:outline-(--set-accent-text) [&>select]:outline-none`;

const drawnBox = `h-8 rounded-md bg-(--set-card) text-xs text-(--set-text) ${outlined} ${focusRing} has-focus-visible:outline-2 has-focus-visible:outline-(--set-accent-text) [&>input]:pl-2.5 [&>select]:pl-2.5 [&>select]:outline-none [&>svg]:right-2.5`;

const MEMBER = {
  row: `${memberBox} [&>select]:pt-px`,
  dialog: `${memberBox} max-md:h-[49px] max-md:rounded-[9px] max-md:text-[15px]`,
  drawn: `${drawnBox} max-md:h-11 max-md:bg-transparent max-md:text-sm max-md:text-(--set-muted) max-md:not-focus-visible:not-has-focus-visible:outline-transparent`,
  typed: `${drawnBox} max-md:h-11 max-md:text-sm`,
  field: `${drawnBox} [&>select]:pt-px max-md:[&>select]:pt-0 max-md:h-[49px] max-md:rounded-[9px] max-md:text-[15px] max-md:font-medium max-md:[&>select]:pl-3.5`,
};

export type MemberLook = Exclude<keyof typeof MEMBER, "typed">;

const largeBox = "h-[45px] w-full rounded-[7px] border border-(--set-border) bg-(--set-bg) pb-0.5 font-flow-mono text-[14px] leading-5 font-medium text-(--set-text)";

const LARGE = {
  plain: largeBox,
  icon: `${largeBox} pr-10`,
};

const settingBox = (tone: Tone = "plain", size = "h-10 text-sm") => `${size} w-full rounded-lg border ${LOOK[tone].box}`;

export function SettingPick({ tone = "plain", member, className = "", children, ...pick }: ComponentProps<"button"> & { tone?: Tone; member?: MemberLook }) {
  if (member) {
    return (
      <button {...pick} type="button" className={`relative flex w-full items-center pr-8 pl-3 text-left disabled:opacity-50 ${MEMBER[member]} ${className}`}>
        <span className="truncate leading-4">{children}</span>
        <ChevronIcon className="absolute top-1/2 right-[11px] -translate-y-1/2 text-(--set-muted)" />
      </button>
    );
  }
  return (
    <button {...pick} type="button" className={`${settingBox(tone)} flex items-center gap-2 px-3 text-left disabled:opacity-50 ${className}`}>
      <span className="min-w-0 flex-1 truncate">{children}</span>
      <ChevronIcon className={`shrink-0 ${LOOK[tone].chevron}`} />
    </button>
  );
}

export function SettingInput({ compact = false, member, large, ...input }: Omit<ComponentProps<"input">, "className"> & { compact?: boolean; member?: MemberLook; large?: keyof typeof LARGE }) {
  const look = member ? `w-full min-w-0 placeholder:text-(--set-dim) ${MEMBER[member === "drawn" ? "typed" : member]}` : large ? LARGE[large] : `${settingBox("plain", compact ? "h-[34px] text-[13px]" : undefined)} font-mono`;
  return <input autoComplete="off" spellCheck={false} {...input} className={`${look} px-3 disabled:opacity-50`} />;
}

export function SettingEffort({ tone = "plain", member, className = "", ...effort }: Omit<ComponentProps<typeof EffortPicker>, "chevron"> & { tone?: Tone; member?: MemberLook }) {
  const look = member ? `[&>select]:pl-3 [&>svg]:mr-[11px] ${MEMBER[member]}` : settingBox(tone);
  return <EffortPicker {...effort} className={`${look} ${className}`} chevron={LOOK[tone].chevron} />;
}

export function SettingSelect({ tone = "plain", width = "", mono = false, member, options, ...select }: Omit<SelectHTMLAttributes<HTMLSelectElement>, "className"> & { tone?: Tone; width?: string; mono?: boolean; member?: MemberLook; options: readonly { value: string; label: string; disabled?: boolean }[] }) {
  const box = member ? `${MEMBER[member]} ${select.disabled ? "opacity-50" : ""}` : "";
  const inner = member ? "h-full w-full min-w-0 truncate rounded-[inherit] bg-transparent pr-8 disabled:cursor-not-allowed" : `${settingBox(tone)} pr-9 disabled:opacity-50`;
  return (
    <span className={`relative block ${box} ${width}`}>
      <select {...select} className={`${inner} appearance-none pl-3 ${mono ? "font-mono" : ""}`}>
        {options.map((o) => (
          <option key={o.value} value={o.value} disabled={o.disabled}>
            {o.label}
          </option>
        ))}
      </select>
      <ChevronIcon className={`pointer-events-none absolute top-1/2 ${member ? "right-[11px]" : "right-3"} -translate-y-1/2 ${LOOK[tone].chevron}`} />
    </span>
  );
}
