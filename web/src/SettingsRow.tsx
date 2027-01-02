import { useId, type ReactNode } from "react";
import type { DesktopStatus } from "./AlertsBell";
import type { When } from "./api";
import type { FleetState, MachineView } from "./fleet";
import type { Notify } from "./notify";

export interface PageProps {
  state: FleetState;
  machines: MachineView[];
  here: string | undefined;
  notify: { notify: Notify; desktop: DesktopStatus; onChoose: (change: Partial<Notify>) => void };
  onSchedule?: (when: When) => void;
  onKeys?: () => void;
}

export const pageAction = "flex h-[30px] items-center gap-1.5 rounded-md bg-(--set-accent) px-[11px] text-[12px] font-semibold whitespace-nowrap text-(--set-on-accent) hover:brightness-110 disabled:opacity-50 disabled:hover:brightness-100";
export const largePageAction = "whitespace-nowrap text-[14px] leading-[normal] font-semibold not-disabled:hover:brightness-110 disabled:opacity-50 max-md:absolute max-md:top-[48px] max-md:right-[10px] max-md:h-8 max-md:text-(--set-accent-text) md:mt-1 md:mr-px md:h-10 md:rounded-lg md:bg-(--set-accent) md:px-4 md:text-(--set-on-accent)";

const PAGE = {
  plain: { page: "", header: "items-end", words: "gap-1.5", title: "text-[22px] font-semibold max-md:text-[26px] max-md:font-normal", intro: "text-[13px] leading-[18px]", body: "mt-6" },
  large: { page: "relative", header: "items-start", words: "gap-[9px]", title: "text-[25px] font-normal", intro: "text-[14px] leading-[normal] font-medium max-md:sr-only", body: "mt-[11px] md:mt-[39px]" },
};

export function Page({ title, intro, action, look = "plain", headless = false, children }: { title: string; intro?: ReactNode; action?: ReactNode; look?: keyof typeof PAGE; headless?: boolean; children: ReactNode }) {
  const own = PAGE[look];
  const id = useId();
  return (
    <section aria-labelledby={`${id}-title`} aria-describedby={intro ? `${id}-intro` : undefined} className={own.page || undefined}>
      <header className={`${headless ? "hidden" : "flex"} flex-wrap gap-x-4 gap-y-3 ${own.header}`}>
        <div className={`flex min-w-0 flex-1 basis-64 flex-col ${own.words}`}>
          <h2 id={`${id}-title`} className={`leading-[normal] break-words text-(--set-text) ${own.title}`}>
            {title}
          </h2>
          {intro && (
            <p id={`${id}-intro`} className={`text-(--set-muted) ${own.intro}`}>
              {intro}
            </p>
          )}
        </div>
        {action && <div className="flex max-w-full shrink-0 flex-wrap items-center gap-3">{action}</div>}
      </header>
      <div className={headless ? undefined : own.body}>{children}</div>
    </section>
  );
}

export function Section({ id, title, sub, action, land, className, children }: { id?: string; title: string; sub?: ReactNode; action?: ReactNode; land?: string; className?: string; children: ReactNode }) {
  const own = useId();
  const heading = id ?? `${own}-title`;
  return (
    <section aria-labelledby={heading} aria-describedby={sub ? `${own}-sub` : undefined} data-land={land} className={className}>
      <header className="flex flex-wrap items-end gap-x-4 gap-y-2 border-b border-(--set-border) pb-2">
        <div className="flex min-w-0 flex-1 basis-56 flex-col gap-0.5">
          <h3 id={heading} className="text-[13px] leading-[normal] font-semibold text-(--set-text)">
            {title}
          </h3>
          {sub && (
            <p id={`${own}-sub`} className="text-[12px] leading-[17px] text-(--set-dim)">
              {sub}
            </p>
          )}
        </div>
        {action}
      </header>
      {children}
    </section>
  );
}

const markEdges = {
  border: { stale: "border-l-2 border-l-amber-400", changed: "border-l-2 border-l-sky-400", none: "border-l-2 border-l-transparent" },
  inset: { stale: "shadow-[inset_2px_0_0_var(--color-amber-400)]", changed: "shadow-[inset_2px_0_0_var(--color-sky-400)]", none: "" },
};

export function changeMark({ changed = false, stale = false, edge = "border" }: { changed?: boolean; stale?: boolean; edge?: keyof typeof markEdges }) {
  return {
    className: markEdges[edge][stale ? "stale" : changed ? "changed" : "none"],
    attributes: { "data-row": "", "data-changed": changed || undefined, "data-moved": stale || undefined },
  };
}

export function Row({
  label,
  help,
  htmlFor,
  changed = false,
  stale = false,
  note,
  stacked = false,
  land,
  children,
}: {
  label: string;
  help?: ReactNode;
  htmlFor?: string;
  changed?: boolean;
  stale?: boolean;
  note?: ReactNode;
  stacked?: boolean;
  land?: string;
  children: ReactNode;
}) {
  const mark = changeMark({ changed, stale });
  const columns = stacked ? "gap-y-3" : "gap-y-2 sm:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)]";
  return (
    <div {...mark.attributes} data-land={land} className={`grid gap-x-8 border-b border-b-(--set-border) py-3.5 pl-3 ${columns} ${mark.className}`}>
      <div className="min-w-0">
        {htmlFor ? (
          <label htmlFor={htmlFor} className="block text-[13px] font-medium text-(--set-text)">
            {label}
          </label>
        ) : (
          <div className="text-[13px] font-medium text-(--set-text)">{label}</div>
        )}
        {help && <p className="mt-[3px] text-[12px] leading-[17px] text-(--set-dim)">{help}</p>}
      </div>
      <div className="min-w-0 self-center">
        {children}
        {note}
      </div>
    </div>
  );
}
