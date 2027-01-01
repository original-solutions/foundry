import { Link } from "@tanstack/react-router";
import { useRef, useState, type CSSProperties } from "react";
import { Modal } from "./Modal";
import { categoryLink, groupLooks, type Category, type NavBadge, type NavEntry, type NavGroup } from "./settingsNav";

const testIds: Partial<Record<Category, string>> = { accounts: "ai-accounts-nav-item" };

interface Where {
  category: Category;
  deeper: boolean;
}

const badgeTones: Record<NavBadge["tone"], string> = {
  err: "bg-[color-mix(in_srgb,var(--set-err)_var(--set-menu-wash),transparent)] text-(--set-err)",
  warn: "bg-[color-mix(in_srgb,var(--set-warn)_var(--set-menu-wash),transparent)] text-(--set-warn)",
  new: "bg-[color-mix(in_srgb,var(--set-accent)_var(--set-menu-new),transparent)] text-(--set-accent-text)",
};

function entryLook({ here, full, ruled }: { here: boolean; full: boolean; ruled: boolean }) {
  const at = here ? "-ml-0.5 rounded-[5px] border-l-4 border-(--group) bg-(--group-wash) pl-3" : "rounded-md pl-3 hover:bg-(--set-raised)";
  const name = here ? "font-bold text-(--group)" : "font-medium text-(--set-menu-text)";
  return full
    ? { rule: ruled ? "border-t border-(--set-border) pt-0.5" : "", link: `min-h-11 pr-8 ${at}`, name: `text-[16px] ${name}` }
    : { rule: "", link: `h-[47px] pr-2.5 ${at}`, name: `text-[14px] ${name}` };
}

function Entry({ entry, active, deeper, full, ruled, onPick }: { entry: NavEntry; active: boolean; deeper: boolean; full: boolean; ruled: boolean; onPick?: () => void }) {
  const here = active && !deeper;
  const badges = entry.badges ?? [];
  const look = entryLook({ here, full, ruled });
  return (
    <div className={`shrink-0 ${look.rule}`}>
      <Link
        {...categoryLink(entry.category)}
        activeOptions={{ exact: true }}
        aria-current={here ? "page" : undefined}
        aria-label={[entry.label, ...badges.map((b) => b.says ?? b.text), ...(entry.summary ? [entry.summary] : [])].join(" ")}
        data-open={active || undefined}
        data-testid={full ? undefined : testIds[entry.category]}
        onClick={onPick}
        className={`relative flex flex-col items-start justify-center gap-px py-1.5 font-flow leading-[normal] whitespace-nowrap ${look.link}`}
      >
        <span className={`flex w-full items-center gap-1.5 ${look.name}`}>
          <span className="min-w-0 flex-1 truncate">{entry.label}</span>
          {badges.map((badge) => (
            <span key={badge.tone} title={badge.says} className={`shrink-0 rounded-lg px-1.5 py-px font-flow-mono text-[10px] leading-[normal] font-semibold ${badgeTones[badge.tone]}`}>
              {badge.text}
            </span>
          ))}
        </span>
        {entry.summary && (
          <span title={entry.summary} className="w-full truncate text-[12px] text-(--set-menu-dim)">
            {entry.summary}
          </span>
        )}
        {full && (
          <span aria-hidden className="absolute top-1/2 right-3 -translate-y-1/2 text-[16px] text-(--set-menu-dim)">
            ›
          </span>
        )}
      </Link>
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
    <p className={`flex ${full ? "text-[14px]" : "text-[13px]"} ${first ? "h-[23px]" : "h-[35px] pt-2.5"} shrink-0 items-center gap-2 px-2 font-flow leading-[normal] font-bold tracking-[0.7px] whitespace-nowrap text-(--group) uppercase`}>
      <Icon size={`${full ? "size-[19px]" : "size-[17px]"} shrink-0`} />
      <span>{title}</span>
      <span aria-hidden className="h-px flex-1 bg-(--group-line)" />
    </p>
  );
}

export function NavGroups({ groups, where, full = false, onPick }: { groups: NavGroup[]; where: Where; full?: boolean; onPick?: () => void }) {
  return groups.map((group, at) => (
    <div key={group.title} data-group={group.title} style={groupColours(group.title)} className="flex flex-col gap-0.5">
      <Heading title={group.title} first={at === 0} full={full} />
      {group.entries.map((entry, i) => (
        <Entry
          key={entry.category}
          entry={entry}
          active={entry.category === where.category}
          deeper={where.deeper}
          full={full}
          ruled={full && i > 0}
          onPick={onPick}
        />
      ))}
    </div>
  ));
}

export interface Parent {
  label: string;
  to: "/settings/$category";
  params: { category: Category };
  hash?: string;
}

const backLook = "flex h-full min-w-0 items-start gap-[3px] pt-[14px] pr-3 pl-[13px] font-flow text-[14px] leading-[17px] font-semibold text-(--set-accent-text) focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-(--set-accent)";

const besideLook = "flex h-full shrink-0 items-start pt-[15px] pr-[22px] pl-4 text-(--set-muted) focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-(--set-accent)";

function SlidersIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 24 24" className="size-[18px] shrink-0 fill-none stroke-current stroke-2" strokeLinecap="round" strokeLinejoin="round">
      <path d="M10 5H3M12 19H3M14 3v4M16 17v4M21 12h-9M21 19h-5M21 5h-7M8 10v4M8 12H3" />
    </svg>
  );
}

function BackTo({ children }: { children: string }) {
  return (
    <>
      <svg aria-hidden="true" viewBox="0 0 24 24" className="size-5 shrink-0 fill-none stroke-current stroke-2" strokeLinecap="round" strokeLinejoin="round">
        <path d="m15 18-6-6 6-6" />
      </svg>
      <span className="mt-px min-w-0 truncate">{children}</span>
    </>
  );
}

export function SettingsBack({ groups, where, parent }: { groups: NavGroup[]; where: Where; parent: Parent | undefined }) {
  return (
    <div data-testid="settings-back" className="flex h-8 shrink-0 justify-between min-[720px]:hidden">
      {parent && (
        <Link to={parent.to} params={parent.params} hash={parent.hash} className={backLook}>
          <BackTo>{parent.label}</BackTo>
        </Link>
      )}
      <AllSettings groups={groups} where={where} beside={parent !== undefined} />
    </div>
  );
}

function AllSettings({ groups, where, beside }: { groups: NavGroup[]; where: Where; beside: boolean }) {
  const [open, setOpen] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const toHere = (event: Event) => {
    const here = list.current?.querySelector<HTMLElement>('[aria-current="page"]');
    if (!here) return;
    event.preventDefault();
    here.focus();
    here.scrollIntoView?.({ block: "nearest" });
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
        <button type="button" aria-label="All settings" title="All settings" className={beside ? besideLook : backLook}>
          {beside ? <SlidersIcon /> : <BackTo>Settings</BackTo>}
        </button>
      }
    >
      <div ref={list} className="mt-4 flex flex-col gap-0.5">
        <NavGroups groups={groups} where={where} full onPick={() => setOpen(false)} />
      </div>
    </Modal>
  );
}
