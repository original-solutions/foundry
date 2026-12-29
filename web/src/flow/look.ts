import type { Column } from "./place";

export const BUTTON = "inline-flex h-[26px] items-center rounded-[5px] px-2.5 text-xs leading-[normal] font-semibold max-md:h-10 max-md:justify-center max-md:rounded-lg max-md:px-4 max-md:text-sm";
export const look = (primary: boolean) => `${BUTTON} ${primary ? "bg-(--flow-accent) text-(--flow-on-accent) max-md:flex-1" : "bg-(--flow-raised) text-(--flow-text)"}`;
export const BAR_BUTTON = "flex h-8 shrink-0 cursor-pointer items-center gap-1.5 rounded-md px-3 text-xs leading-[normal] font-semibold whitespace-nowrap disabled:cursor-default disabled:opacity-40 max-md:h-11 max-md:justify-center max-md:text-sm";
export const barLook = (primary: boolean) => `${BAR_BUTTON} ${primary ? "bg-(--flow-accent) text-(--flow-on-accent) [&_path]:fill-(--flow-on-accent)" : "bg-(--flow-raised) text-(--flow-text) [&_path]:fill-current"}`;

export const STAGE_DOT: Record<Column, string> = {
  need: "bg-(--flow-accent)",
  next: "bg-(--flow-muted)",
  building: "bg-(--flow-accent)",
  gate: "bg-(--flow-warn)",
  merge: "bg-(--flow-ok)",
};
