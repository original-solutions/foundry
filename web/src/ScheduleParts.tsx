import { Link } from "@tanstack/react-router";
import { DropdownMenu } from "radix-ui";
import type { KeyboardEvent, ReactNode } from "react";
import { focusRing, outlined } from "./AccountDialog";
import { letters } from "./face";
import { chipStyle, projectTone } from "./projectTone";
import { CalendarClockIcon, EllipsisIcon } from "./scheduleIcons";
import { menu, menuItem } from "./SettingsAccounts";
import { ArrowUpRightIcon, ChevronRightIcon } from "./workflowIcons";

export function ProjectChip({ id, projects }: { id: string; projects: { id: string; name: string }[] }) {
  const project = projects.find((p) => p.id === id);
  return (
    <span aria-hidden className="shrink-0 rounded px-[5px] py-0.5 font-flow-mono text-[10px] leading-[normal] font-semibold" style={chipStyle(projectTone(id, projects))}>
      {project ? letters(project.name) : "?"}
    </span>
  );
}

export function PowerSwitch({ label, on, disabled, onChange, children }: { label: string; on: boolean; disabled: boolean; onChange: () => void; children?: ReactNode }) {
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key !== "Enter") return;
    event.preventDefault();
    if (!disabled) onChange();
  };
  return (
    <span className={`relative inline-flex h-5 shrink-0 items-center leading-[normal] ${disabled ? "opacity-50" : ""}`}>
      <input
        type="checkbox"
        role="switch"
        aria-label={label}
        checked={on}
        disabled={disabled}
        onChange={onChange}
        onKeyDown={onKeyDown}
        className="absolute inset-0 z-10 m-0 size-full cursor-pointer appearance-none rounded-full focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-(--set-accent-text) disabled:cursor-not-allowed"
      />
      <span aria-hidden className={`flex h-5 min-w-[27px] items-start pt-0.5 pr-2 font-semibold whitespace-nowrap ${children ? "text-[13px] text-(--set-text)" : `text-[12px] ${on ? "text-(--set-ok-text)" : "text-(--set-muted)"}`}`}>
        {children}
        {on ? "On" : "Off"}
      </span>
      <span aria-hidden className={`relative h-5 w-9 rounded-[10px] outline-1 outline-offset-[-0.5px] outline-solid ${on ? "bg-(--set-ok)/20 outline-(--set-ok)/60" : "bg-(--set-raised) outline-(--set-border)"}`}>
        <span className={`absolute top-[3px] size-3.5 rounded-full transition-[left] motion-reduce:transition-none ${on ? "left-[19px] bg-(--set-ok)" : "left-[3px] bg-(--set-dim)"}`} />
      </span>
    </span>
  );
}

export interface RowAct {
  label: string;
  disabled?: boolean;
  act: () => void;
}

export function RowMenu({ name, acts }: { name: string; acts: RowAct[] }) {
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button type="button" aria-label={`More actions for ${name}`} className={`relative shrink-0 rounded text-(--set-dim) before:absolute before:-inset-2 hover:text-(--set-text) data-[state=open]:text-(--set-text) ${focusRing}`}>
          <EllipsisIcon className="block" />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} collisionPadding={8} className={menu}>
          {acts.map(({ label, disabled, act }) => (
            <DropdownMenu.Item key={label} disabled={disabled} onSelect={act} className={`${menuItem} data-disabled:opacity-50 max-md:py-2.5`}>
              {label}
            </DropdownMenu.Item>
          ))}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

const settingsPages = [
  { category: "accounts", wide: "AI accounts", width: "w-[106px]", phone: "AI account defaults" },
  { category: "skills", wide: "Skills", width: "w-[63px]", phone: "Available skills" },
];

export function ScheduleLinks({ phone }: { phone: boolean }) {
  if (phone) {
    return (
      <section aria-label="New sessions" className="leading-[normal]">
        <h3 className="ml-0.5 text-[17px] text-(--set-text)">New sessions</h3>
        <ul className={`mt-[13px] divide-y divide-(--set-border) rounded-xl bg-(--set-card) ${outlined}`}>
          {settingsPages.map(({ category, phone: label }) => (
            <li key={category}>
              <Link to="/settings/$category" params={{ category }} className={`flex h-[54px] items-center justify-between rounded-xl px-[15px] text-[15px] text-(--set-text) ${focusRing}`}>
                {label}
                <ChevronRightIcon className="text-(--set-muted)" />
              </Link>
            </li>
          ))}
        </ul>
      </section>
    );
  }
  return (
    <div className="flex min-h-[54px] flex-wrap items-start gap-x-4 gap-y-2 rounded-lg bg-(--set-raised) py-[18px] pr-[39px] pl-[18px] leading-[normal]">
      <CalendarClockIcon className="text-(--set-accent-text)" />
      <p className="min-w-0 flex-1 basis-64 text-[13px] font-medium text-(--set-muted)">New schedules use the session defaults and commands available to the fleet.</p>
      <div className="flex gap-x-[82px]">
        {settingsPages.map(({ category, wide, width }) => (
          <Link key={category} to="/settings/$category" params={{ category }} className={`flex justify-between rounded ${width} text-[13px] font-semibold text-(--set-accent-text) ${focusRing}`}>
            {wide}
            <ArrowUpRightIcon size={16} />
          </Link>
        ))}
      </div>
    </div>
  );
}
