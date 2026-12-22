import { Link } from "@tanstack/react-router";
import { useRef, useState } from "react";
import { machineChip, machineChipLook } from "./machineChip";
import { Modal } from "./Modal";
import type { Category, NavEntry, NavGroup } from "./settingsNav";

const testIds: Partial<Record<Category, string>> = { accounts: "ai-accounts-nav-item" };

interface Where {
  category: Category;
  machine: string | undefined;
  integration: string | undefined;
}

function Entry({ entry, active, machine, integration, full, onPick }: { entry: NavEntry; active: boolean; machine: string | undefined; integration: string | undefined; full: boolean; onPick?: () => void }) {
  const deeper = machine !== undefined || integration !== undefined;
  const wide = full ? "block" : "hidden min-[720px]:block";
  return (
    <div className="shrink-0">
      <Link
        to="/settings/$category"
        params={{ category: entry.category }}
        activeOptions={{ exact: true }}
        aria-current={active && !deeper ? "page" : undefined}
        data-open={active || undefined}
        data-testid={full ? undefined : testIds[entry.category]}
        onClick={onPick}
        className={`flex flex-col items-start gap-0.5 rounded-md px-2.5 font-flow leading-[normal] whitespace-nowrap ${full ? "min-h-11 justify-center py-1.5" : "py-2"} ${active && !deeper ? "bg-(--set-raised)" : `hover:bg-(--set-raised)${active ? " max-[719px]:bg-(--set-raised)" : ""}`}`}
      >
        <span className={`flex w-full items-baseline gap-2 text-[13px] ${active && !deeper ? "font-semibold text-(--set-text)" : full ? "font-medium text-(--set-text)" : "font-medium text-(--set-muted)"}`}>
          {entry.label}
          {entry.alert && (
            <span className="ml-auto flex items-center gap-1 text-[11px] font-medium text-(--set-warn)">
              <span aria-hidden className="size-1.5 rounded-full bg-(--set-warn)" />
              {entry.alert}
            </span>
          )}
        </span>
        {entry.summary && (
          <span title={entry.summary} className={`${wide} w-full truncate text-[11px] text-(--set-dim)`}>
            {entry.summary}
          </span>
        )}
      </Link>
      {entry.machines && entry.machines.length > 0 && (
        <ul className={`mt-0.5 ml-3 ${wide} border-l border-(--set-border)`}>
          {entry.machines.map((m) => (
            <li key={m.id}>
              <Link
                to="/settings/machines/$machine"
                params={{ machine: m.id }}
                aria-current={machine === m.id ? "page" : undefined}
                onClick={onPick}
                className={`flex items-baseline justify-between gap-2 rounded-md px-2.5 text-xs ${full ? "min-h-10 items-center" : "py-1"} ${machine === m.id ? "bg-(--set-raised) text-(--set-text)" : "text-(--set-muted) hover:bg-(--set-raised)"}`}
              >
                <span title={m.name} className="min-w-0 truncate">
                  {m.name}
                </span>
                {m.chip && <span className={`shrink-0 ${machineChipLook} ${machineChip[m.chip]}`}>{m.chip}</span>}
              </Link>
            </li>
          ))}
        </ul>
      )}
      {entry.integrations && entry.integrations.length > 0 && (
        <ul className={`mt-0.5 ml-3 ${wide} border-l border-(--set-border)`}>
          {entry.integrations.map((i) => (
            <li key={i.id}>
              <Link
                to="/settings/integrations/$integration"
                params={{ integration: i.id }}
                aria-current={integration === i.id ? "page" : undefined}
                onClick={onPick}
                className={`block rounded-md px-2.5 text-xs ${full ? "py-2" : "py-1"} ${integration === i.id ? "bg-(--set-raised) text-(--set-text)" : "text-(--set-muted) hover:bg-(--set-raised)"}`}
              >
                <span className="block truncate">{i.name}</span>
                <span title={i.summary} className="block truncate text-[11px] text-(--set-dim)">
                  {i.summary}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function NavGroups({ groups, where, full = false, onPick }: { groups: NavGroup[]; where: Where; full?: boolean; onPick?: () => void }) {
  return groups.map((group, at) => (
    <div key={group.title} className={full ? `flex flex-col gap-0.5 ${at > 0 ? "mt-4" : ""}` : `flex gap-1 min-[720px]:flex-col min-[720px]:gap-0.5 ${at > 0 ? "min-[720px]:mt-4" : ""}`}>
      <p className={`${full ? "block" : "hidden min-[720px]:block"} px-2.5 pt-1.5 pb-1 font-flow-mono text-[10px] leading-[normal] tracking-[1.5px] whitespace-nowrap text-(--set-dim) uppercase`}>{group.title}</p>
      {group.entries.map((entry) => (
        <Entry
          key={entry.category}
          entry={entry}
          active={entry.category === where.category}
          machine={entry.category === "machines" ? where.machine : undefined}
          integration={entry.category === "integrations" ? where.integration : undefined}
          full={full}
          onPick={onPick}
        />
      ))}
    </div>
  ));
}

export function AllSettings({ groups, where }: { groups: NavGroup[]; where: Where }) {
  const [open, setOpen] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const toHere = (event: Event) => {
    const here = list.current?.querySelectorAll<HTMLElement>('[aria-current="page"]');
    const last = here?.[here.length - 1];
    if (!last) return;
    event.preventDefault();
    last.focus();
    last.scrollIntoView?.({ block: "nearest" });
  };
  return (
    <Modal
      open={open}
      onOpenChange={setOpen}
      wide
      title="All settings"
      description="Every category with what it holds now. Pick one to open it."
      onOpenAutoFocus={toHere}
      trigger={
        <button
          type="button"
          aria-label="All settings"
          title="All settings"
          className="group absolute top-0 right-0 bottom-px flex items-center bg-[linear-gradient(to_right,transparent,var(--set-bg)_14px)] pr-2 pl-5 font-flow focus-visible:outline-none min-[720px]:hidden"
        >
          <span className="flex h-8 items-center gap-1.5 rounded-md border border-(--set-border) bg-(--set-bg) px-2 text-[12px] font-medium text-(--set-muted) group-hover:bg-(--set-raised) group-hover:text-(--set-text) group-focus-visible:outline-2 group-focus-visible:outline-(--set-accent)">
            <svg aria-hidden="true" viewBox="0 0 16 16" className="size-3.5 fill-current">
              <rect x="2" y="2" width="5" height="5" rx="1" />
              <rect x="9" y="2" width="5" height="5" rx="1" />
              <rect x="2" y="9" width="5" height="5" rx="1" />
              <rect x="9" y="9" width="5" height="5" rx="1" />
            </svg>
            All
          </span>
        </button>
      }
    >
      <div ref={list} className="mt-4 flex flex-col">
        <NavGroups groups={groups} where={where} full onPick={() => setOpen(false)} />
      </div>
    </Modal>
  );
}
