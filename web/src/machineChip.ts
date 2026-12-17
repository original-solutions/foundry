export const machineChip = {
  coordinator: "border-(--set-ok)/40 text-(--set-ok)",
  offline: "border-(--set-err)/40 text-(--set-err)",
  paused: "border-(--set-warn)/40 text-(--set-warn)",
  "update ready": "border-(--set-accent-text)/40 text-(--set-accent-text)",
} as const;

export const machineChipLook = "rounded-full border px-1.5 text-[10px] leading-[14px]";
