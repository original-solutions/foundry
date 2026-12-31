import { Link } from "@tanstack/react-router";
import { useRef, useState, type CSSProperties } from "react";
import { machineChip, machineChipLook } from "./machineChip";
import { Modal } from "./Modal";
import { categoryLink, groupLooks, type Category, type NavEntry, type NavGroup } from "./settingsNav";

const testIds: Partial<Record<Category, string>> = { accounts: "ai-accounts-nav-item" };

interface Where {
  category: Category;
  machine: string | undefined;
  deeper: boolean;
}

function entryLook({ open, deeper, full, ruled }: { open: boolean; deeper: boolean; full: boolean; ruled: boolean }) {
  const here = open && !deeper;
  if (full) {
    const at = here ? "-ml-0.5 rounded-[5px] border-l-4 border-(--group) bg-(--group-wash) pl-2.5" : "rounded-md pl-3 hover:bg-(--set-raised)";
    return { rule: ruled ? "border-t border-(--set-border) pt-0.5" : "", link: `min-h-11 justify-center gap-px py-1.5 pr-8 ${at}`, name: `text-[16px] ${here ? "font-bold text-(--group)" : "font-medium text-(--set-menu-text)"}` };
  }
  const bar = here ? "min-[720px]:-ml-0.5 min-[720px]:rounded-[5px] min-[720px]:border-l-4 min-[720px]:border-(--group) min-[720px]:pl-2.5" : "min-[720px]:pl-3";
  const wash = here ? "bg-(--group-wash)" : `hover:bg-(--set-raised)${open ? " max-[719px]:bg-(--group-wash)" : ""}`;
  const name = here ? "font-bold text-(--group)" : open ? "max-[719px]:font-bold max-[719px]:text-(--group) min-[720px]:font-medium min-[720px]:text-(--set-menu-text)" : "font-medium text-(--set-muted) min-[720px]:text-(--set-menu-text)";
  return { rule: "", link: `gap-0.5 rounded-md px-2.5 py-2 min-[720px]:h-[47px] min-[720px]:justify-center min-[720px]:gap-px min-[720px]:py-1.5 ${bar} ${wash}`, name: `text-[13px] min-[720px]:text-[14px] ${name}` };
}

function Entry({ entry, active, deeper, machine, full, ruled, onPick }: { entry: NavEntry; active: boolean; deeper: boolean; machine: string | undefined; full: boolean; ruled: boolean; onPick?: () => void }) {
  const wide = full ? "block" : "hidden min-[720px]:block";
  const look = entryLook({ open: active, deeper, full, ruled });
  return (
    <div className={`shrink-0 ${look.rule}`}>
      <Link
        {...categoryLink(entry.category)}
        activeOptions={{ exact: true }}
        aria-current={active && !deeper ? "page" : undefined}
        data-open={active || undefined}
        data-testid={full ? undefined : testIds[entry.category]}
        onClick={onPick}
        className={`relative flex flex-col items-start font-flow leading-[normal] whitespace-nowrap ${look.link}`}
      >
        <span className={`flex w-full items-baseline gap-2 ${look.name}`}>
          {entry.label}
          {entry.alert && (
            <span className="ml-auto flex items-center gap-1 text-[11px] font-medium text-(--set-warn)">
              <span aria-hidden className="size-1.5 rounded-full bg-(--set-warn)" />
              {entry.alert}
            </span>
          )}
        </span>
        {entry.summary && (
          <span title={entry.summary} className={`${wide} w-full truncate text-[12px] text-(--set-menu-dim)`}>
            {entry.summary}
          </span>
        )}
        {full && (
          <span aria-hidden className="absolute top-1/2 right-3 -translate-y-1/2 text-[16px] text-(--set-menu-dim)">
            ›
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
                className={`flex items-baseline justify-between gap-2 rounded-md px-2.5 text-xs ${full ? "min-h-10 items-center" : "py-1"} ${machine === m.id ? "bg-(--group-wash)" : "hover:bg-(--set-raised)"}`}
              >
                <span title={m.name} className={`min-w-0 truncate ${machine === m.id ? "font-bold text-(--group)" : "text-(--set-menu-text)"}`}>
                  {m.name}
                </span>
                {m.chip && <span className={`shrink-0 ${machineChipLook} ${machineChip[m.chip]}`}>{m.chip}</span>}
              </Link>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function groupColours(title: NavGroup["title"]) {
  const colour = `var(${groupLooks[title].colour})`;
  const faded = (alpha: string) => `color-mix(in srgb, ${colour} var(${alpha}), transparent)`;
  return { "--group": colour, "--group-wash": faded("--set-menu-wash"), "--group-line": faded("--set-menu-line") } as CSSProperties;
}

function Heading({ title, first, full }: { title: NavGroup["title"]; first: boolean; full: boolean }) {
  const { Icon } = groupLooks[title];
  return (
    <p className={`${full ? "flex text-[14px]" : "hidden text-[13px] min-[720px]:flex"} ${first ? "h-[23px]" : "h-[35px] pt-2.5"} shrink-0 items-center gap-2 px-2 font-flow leading-[normal] font-bold tracking-[0.7px] whitespace-nowrap text-(--group) uppercase`}>
      <Icon size={`${full ? "size-[19px]" : "size-[17px]"} shrink-0`} />
      <span>{title}</span>
      <span aria-hidden className="h-px flex-1 bg-(--group-line)" />
    </p>
  );
}

export function NavGroups({ groups, where, full = false, onPick }: { groups: NavGroup[]; where: Where; full?: boolean; onPick?: () => void }) {
  return groups.map((group, at) => (
    <div key={group.title} data-group={group.title} style={groupColours(group.title)} className={full ? "flex flex-col gap-0.5" : "flex gap-1 min-[720px]:flex-col min-[720px]:gap-0.5"}>
      <Heading title={group.title} first={at === 0} full={full} />
      {group.entries.map((entry, i) => (
        <Entry
          key={entry.category}
          entry={entry}
          active={entry.category === where.category}
          deeper={where.deeper}
          machine={entry.category === "machines" ? where.machine : undefined}
          full={full}
          ruled={full && i > 0}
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
      <div ref={list} className="mt-4 flex flex-col gap-0.5">
        <NavGroups groups={groups} where={where} full onPick={() => setOpen(false)} />
      </div>
    </Modal>
  );
}
