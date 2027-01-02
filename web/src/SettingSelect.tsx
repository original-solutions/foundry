import type { ComponentProps, ReactNode, SelectHTMLAttributes } from "react";
import { focusRing } from "./AccountDialog";
import { ChevronIcon } from "./accountIcons";
import { EffortPicker } from "./EffortPicker";

type Tone = "plain" | "override";

const LOOK: Record<Tone, { box: string; chevron: string }> = {
  plain: { box: "border-(--set-border) bg-(--set-card) text-(--set-text)", chevron: "text-(--set-muted)" },
  override: { box: "border-(--set-accent-text)/50 bg-(--set-accent-wash) font-medium text-(--set-accent-text)", chevron: "text-(--set-accent-text)" },
};

const memberBox = `rounded-[7px] text-[13px] font-medium outline-1 outline-offset-[-0.5px] outline-solid ${focusRing} has-focus-visible:outline-2 has-focus-visible:outline-(--set-accent-text) [&>select]:outline-none`;

const drawnBox = `h-8 rounded-md text-xs outline-1 outline-offset-[-0.5px] outline-solid ${focusRing} has-focus-visible:outline-2 has-focus-visible:outline-(--set-accent-text) [&>input]:pl-2.5 [&>select]:pl-2.5 [&>select]:outline-none [&>svg]:right-2.5`;

const MEMBER = {
  row: `${memberBox} h-[34px] [&>select]:pt-px`,
  project: `${memberBox} h-[34px] [&>select]:pt-px`,
  scope: `${memberBox} h-[35px]`,
  dialog: `${memberBox} h-[34px] max-md:h-[49px] max-md:rounded-[9px] max-md:text-[15px]`,
  phone: `${memberBox} h-[49px] rounded-[9px] text-[15px] [&>select]:pb-1 [&>select]:pl-3.5 [&>svg]:right-[17px] [&>svg]:size-[18px]!`,
  quiet: `rounded-[7px] text-[14px] ${focusRing} has-focus-visible:outline-2 has-focus-visible:outline-(--set-accent-text) [&>select]:outline-none justify-end [&>select]:h-11 [&>select]:pr-0! [&>select]:pl-0! [&>select]:[text-align-last:right] [&>svg]:hidden pr-0! pl-0! min-h-11`,
  drawn: `${drawnBox} max-md:h-11 max-md:bg-transparent max-md:text-sm max-md:text-(--set-muted) max-md:not-focus-visible:not-has-focus-visible:outline-transparent`,
  typed: `${drawnBox} max-md:h-11 max-md:text-sm`,
  field: `${drawnBox} [&>select]:pt-px max-md:[&>select]:pt-0 max-md:h-[49px] max-md:rounded-[9px] max-md:text-[15px] max-md:font-medium max-md:[&>select]:pl-3.5`,
};

export type MemberLook = Exclude<keyof typeof MEMBER, "typed">;

const MEMBER_TONE: Record<Tone, string> = {
  plain: "bg-(--set-card) text-(--set-text) outline-(--set-border)",
  override: "bg-(--set-accent-wash) text-(--set-accent-text) outline-(--set-accent-line)",
};

const MEMBER_CHEVRON: Partial<Record<keyof typeof MEMBER, Record<Tone, string>>> = {
  project: { plain: "[&>svg]:translate-x-px", override: "[&>svg]:-translate-x-px" },
  scope: { plain: "[&>svg]:right-3", override: "" },
};

const QUIET_TONE: Record<Tone, string> = { plain: "text-(--set-muted)", override: "text-(--set-accent-text)" };

const memberLook = (member: keyof typeof MEMBER, tone: Tone = "plain") => `${MEMBER[member]} ${member === "quiet" ? QUIET_TONE[tone] : MEMBER_TONE[tone]} ${MEMBER_CHEVRON[member]?.[tone] ?? ""}`;

const largeBox = "h-[45px] w-full rounded-[7px] border border-(--set-border) bg-(--set-bg) pb-0.5 font-flow-mono text-[14px] leading-5 font-medium text-(--set-text)";

const LARGE = {
  plain: largeBox,
  icon: `${largeBox} pr-10`,
};

const settingBox = (tone: Tone = "plain", size = "h-10 text-sm") => `${size} w-full rounded-lg border ${LOOK[tone].box}`;

export function SettingPick({ tone = "plain", member, className = "", children, ...pick }: ComponentProps<"button"> & { tone?: Tone; member?: MemberLook }) {
  if (member) {
    return (
      <button {...pick} type="button" className={`relative flex w-full items-center pr-8 pl-3 text-left disabled:opacity-50 ${memberLook(member, tone)} ${className}`}>
        <span className="truncate leading-4">{children}</span>
        <ChevronIcon className={`absolute top-1/2 right-[11px] -translate-y-1/2 ${LOOK[tone].chevron}`} />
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
  const look = member ? `w-full min-w-0 placeholder:text-(--set-dim) ${memberLook(member === "drawn" ? "typed" : member)}` : large ? LARGE[large] : `${settingBox("plain", compact ? "h-[34px] text-[13px]" : undefined)} font-mono`;
  return <input autoComplete="off" spellCheck={false} {...input} className={`${look} px-3 disabled:opacity-50`} />;
}

export function SettingEffort({ tone = "plain", member, className = "", ...effort }: Omit<ComponentProps<typeof EffortPicker>, "chevron"> & { tone?: Tone; member?: MemberLook }) {
  const look = member ? `[&>select]:pl-3 [&>svg]:mr-[11px] ${memberLook(member, tone)}` : settingBox(tone);
  return <EffortPicker {...effort} className={`${look} ${className}`} chevron={LOOK[tone].chevron} />;
}

export function SettingSelect({ tone = "plain", width = "", mono = false, member, icon, options, ...select }: Omit<SelectHTMLAttributes<HTMLSelectElement>, "className"> & { tone?: Tone; width?: string; mono?: boolean; member?: MemberLook; icon?: ReactNode; options: readonly { value: string; label: string; disabled?: boolean }[] }) {
  const box = member ? `${memberLook(member, tone)} ${select.disabled ? "opacity-50" : ""}` : "";
  const inner = member ? "h-full w-full min-w-0 truncate rounded-[inherit] bg-transparent pr-8 disabled:cursor-not-allowed" : `${settingBox(tone)} pr-9 disabled:opacity-50`;
  return (
    <span className={`relative block ${box} ${width}`}>
      {icon && <span className="pointer-events-none absolute top-1/2 left-3 flex -translate-y-1/2">{icon}</span>}
      <select {...select} className={`${inner} appearance-none ${icon ? "pl-10" : "pl-3"} ${mono ? "font-mono" : ""}`}>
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
