export const BUTTON = "inline-flex h-[26px] items-center rounded-[5px] px-2.5 text-xs leading-[normal] font-semibold max-md:h-10 max-md:justify-center max-md:rounded-lg max-md:px-4 max-md:text-sm";
export const look = (primary: boolean) => `${BUTTON} ${primary ? "bg-(--flow-accent) text-(--flow-on-accent) max-md:flex-1" : "bg-(--flow-raised) text-(--flow-text)"}`;
