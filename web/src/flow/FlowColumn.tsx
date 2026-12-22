import { type ReactNode, useState } from "react";
import type { Header } from "./place";

export function FlowColumn({
  name,
  label,
  dot,
  need = false,
  tone = "text-(--flow-text)",
  header,
  aside,
  shown,
  more,
  children,
  notice,
  open: shownAll,
  onOpen,
  walk,
}: {
  name: string;
  label: string;
  dot: string;
  need?: boolean;
  tone?: string;
  header: Header;
  aside?: ReactNode;
  shown?: number;
  more?: string;
  children: ReactNode[];
  notice?: ReactNode;
  open?: boolean;
  onOpen?: () => void;
  walk?: ReactNode;
}) {
  const [openHere, setOpenHere] = useState(false);
  const open = shownAll ?? openHere;
  const cut = !open && shown !== undefined && more !== undefined && children.length > shown;
  return (
    <section aria-label={name} className={`group/column relative flex min-w-0 flex-col gap-2 leading-[normal] ${need ? "self-start rounded-[10px] bg-(--flow-accent-wash) p-2.5 max-md:rounded-xl outline-1 outline-offset-[-0.5px] outline-(--flow-accent-line) outline-solid" : ""}`}>
      <div className={`flex flex-col gap-1.5 border-b border-(--flow-border) px-0.5 pb-2.5 max-md:flex-row max-md:items-center max-md:gap-1.75 max-md:border-b-0 max-md:pb-0 ${need ? "pt-0.5" : "pt-3 max-md:pt-0"}`}>
        <div className="flex items-center gap-1.75">
          <span aria-hidden className={`size-1.5 rounded-full ${dot}`} />
          <h2 className="font-flow-mono text-[10px] font-normal tracking-[1.5px] text-(--flow-muted)">{label}</h2>
        </div>
        <div className="flex items-end gap-2.5 max-md:contents">
          <span className={`font-flow-mono text-[30px] leading-none font-medium max-md:text-xs max-md:leading-[normal] max-md:font-semibold ${tone}`}>{header.count}</span>
          <span className="text-xs leading-[normal] text-(--flow-dim) max-md:ml-auto max-md:text-[11px]">{header.qualifier}{aside}</span>
        </div>
      </div>
      {walk}
      {notice}
      {children.length > 0 && (
        <div className="flex flex-col gap-2">
          {cut ? children.slice(0, shown) : children}
          {cut && (
            <button type="button" onClick={() => (onOpen ? onOpen() : setOpenHere(true))} className="flex rounded-lg px-3 py-2 text-left text-xs leading-[normal] text-(--flow-muted) outline-1 outline-offset-[-0.5px] outline-(--flow-border) outline-dashed">
              {more}
            </button>
          )}
        </div>
      )}
    </section>
  );
}
