import { useId, type ReactNode } from "react";
import { useMediaQuery } from "./media";

export const useWide = () => useMediaQuery("(min-width: 720px)", true);

export const wideButton = "flex h-[34px] shrink-0 items-center justify-center rounded-md border border-(--set-border) bg-(--set-card) text-[13px] leading-[normal] font-semibold whitespace-pre text-(--set-text) hover:bg-(--set-raised)";

export function BrowserPage({ title, intro, look, action, children }: { title: string; intro: ReactNode; look: "browser" | "away"; action?: ReactNode; children: ReactNode }) {
  const id = useId();
  const looks = {
    browser: { head: "min-[720px]:-mt-px min-[720px]:gap-1.5", title: "min-[720px]:text-[22px] min-[720px]:font-semibold", intro: "min-[720px]:text-[13px] min-[720px]:leading-[18px]", body: "min-[720px]:mt-[26px]" },
    away: { head: "min-[720px]:gap-2.5", title: "min-[720px]:text-[24px]", intro: "min-[720px]:text-[14px] min-[720px]:leading-[normal] min-[720px]:font-medium", body: "min-[720px]:mt-8" },
  }[look];
  return (
    <section aria-labelledby={`${id}-title`} aria-describedby={`${id}-intro`}>
      <header className="flex items-start gap-4">
        <div className={`flex min-w-0 flex-1 flex-col gap-3.5 ${looks.head}`}>
          <h2 id={`${id}-title`} className={`text-[26px] leading-[normal] font-normal break-words text-(--set-text) ${looks.title}`}>
            {title}
          </h2>
          <p id={`${id}-intro`} className={`text-[14px] leading-[19px] text-(--set-muted) max-[720px]:min-h-[38px] max-[720px]:px-0.5 ${looks.intro}`}>
            {intro}
          </p>
        </div>
        {action}
      </header>
      <div className={`mt-[27px] ${looks.body}`}>{children}</div>
    </section>
  );
}

export function BrowserSection({ title, sub, land, small = false, action, className = "", children }: { title: string; sub: string; land: string; small?: boolean; action?: ReactNode; className?: string; children: ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={`${id}-title`} aria-describedby={`${id}-sub`} data-land={land} className={className}>
      <header className="flex items-center justify-between gap-4 border-(--set-border) max-[720px]:px-0.5 max-[720px]:pb-[13px] min-[720px]:-mb-[0.5px] min-[720px]:border-b min-[720px]:pb-[7.5px]">
        <div className="flex min-w-0 flex-col gap-0.5">
          <h3 id={`${id}-title`} className={`leading-[normal] text-(--set-text) min-[720px]:text-[13px] min-[720px]:font-semibold ${small ? "text-[15px] font-semibold" : "text-[17px] font-normal"}`}>
            {title}
          </h3>
          <p id={`${id}-sub`} className="text-[12px] leading-[normal] text-(--set-dim) max-[720px]:sr-only">
            {sub}
          </p>
        </div>
        {action}
      </header>
      {children}
    </section>
  );
}

export const phoneCard = "max-[720px]:overflow-hidden max-[720px]:rounded-xl max-[720px]:border max-[720px]:border-(--set-border) max-[720px]:bg-(--set-card)";
