import { type ReactNode, useState } from "react";
import type { Header } from "./place";

export function FlowColumn({
  name,
  label,
  dot,
  need = false,
  header,
  shown,
  more,
  children,
  notice,
  open: shownAll,
  onOpen,
}: {
  name: string;
  label: string;
  dot: string;
  need?: boolean;
  header: Header;
  shown?: number;
  more?: string;
  children: ReactNode[];
  notice?: ReactNode;
  open?: boolean;
  onOpen?: () => void;
}) {
  const [openHere, setOpenHere] = useState(false);
  const open = shownAll ?? openHere;
  const cut = !open && shown !== undefined && more !== undefined && children.length > shown;
  return (
    <section aria-label={name} className={`flex min-w-0 flex-col ${need ? "rounded-[10px] border border-(--flow-accent-line) bg-(--flow-accent-wash) p-2.5" : ""}`}>
      <div className={`flex flex-col gap-2 ${need ? "px-0.5 pt-0.5 pb-2.5" : "border-b border-(--flow-border) px-0.5 pt-3 pb-2.5"}`}>
        <div className="flex items-center gap-1.75">
          <span aria-hidden className={`size-1.5 rounded-full ${dot}`} />
          <h2 className="font-flow-mono text-[10px] font-normal tracking-[1.5px] text-(--flow-muted)">{label}</h2>
        </div>
        <div className="flex min-h-9 items-end gap-2.5">
          <span className="font-flow-mono text-[30px] leading-none font-medium text-(--flow-text)">{header.count}</span>
          <span className="text-xs text-(--flow-dim)">{header.qualifier}</span>
        </div>
      </div>
      {notice}
      {children.length > 0 && (
        <div className="flex flex-col gap-2 pt-3">
          {cut ? children.slice(0, shown) : children}
          {cut && (
            <button type="button" onClick={() => (onOpen ? onOpen() : setOpenHere(true))} className="rounded-lg border border-dashed border-(--flow-border) px-3 py-2 text-xs text-(--flow-muted)">
              {more}
            </button>
          )}
        </div>
      )}
    </section>
  );
}
