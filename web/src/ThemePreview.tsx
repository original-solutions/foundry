import type { ReactNode } from "react";
import type { Theme } from "./theme";

const fills = { short: "w-4", middle: "w-6", long: "w-8" };
const columns: (keyof typeof fills)[][] = [
  ["short", "middle", "long"],
  ["short", "middle"],
  ["short", "middle", "long"],
];

function Look({ look, className = "", children }: { look: Theme; className?: string; children: ReactNode }) {
  return (
    <span data-look={look} aria-hidden="true" className={`block max-[720px]:hidden ${className}`}>
      {children}
    </span>
  );
}

export function ThemePreview({ look, on }: { look: Theme; on: boolean }) {
  return (
    <Look look={look} className="w-full">
      <span className={`flex h-[120px] w-full flex-col gap-1.5 overflow-hidden rounded-lg bg-(--set-bg) p-2.5 ${on ? "outline-2 -outline-offset-1 outline-(--set-accent)" : "outline -outline-offset-[0.5px] outline-(--set-border)"}`}>
        <span className="h-2 shrink-0 rounded-xs bg-(--set-card)" />
        <span className="flex min-h-0 flex-1 gap-1.5">
          {columns.map((cards, column) => (
            <span key={column} className="flex min-w-0 flex-1 flex-col gap-[5px]">
              {cards.map((fill) => (
                <span key={fill} className="relative h-5 shrink-0 overflow-clip rounded-[3px] bg-(--set-card) outline -outline-offset-[0.5px] outline-(--set-border)">
                  <span className={`absolute top-3.5 left-[5px] h-0.5 bg-(--set-accent) ${fills[fill]}`} />
                </span>
              ))}
            </span>
          ))}
        </span>
      </span>
    </Look>
  );
}

export function BothThemesPreview({ on }: { on: boolean }) {
  return (
    <span className={`flex h-[121px] w-full max-w-[214px] rounded-lg bg-(--set-card) px-[9px] py-2 max-[720px]:hidden ${on ? "outline-2 -outline-offset-1 outline-(--set-accent)" : "outline -outline-offset-[0.5px] outline-(--set-border)"}`}>
      {(["light", "dark"] as const).map((look) => (
        <Look key={look} look={look} className="min-w-0 flex-1">
          <span className="flex h-[104px] flex-col gap-3.5 rounded-[5px] bg-(--set-bg) pt-[13px] pr-[13px] pl-2">
            <span className="h-[7px] w-[42px] max-w-full rounded-xs bg-(--set-accent)" />
            <span className="h-[7px] rounded-xs bg-(--set-border)" />
            <span className="h-[7px] rounded-xs bg-(--set-border)" />
            <span className="h-[7px] rounded-xs bg-(--set-border)" />
          </span>
        </Look>
      ))}
    </span>
  );
}
