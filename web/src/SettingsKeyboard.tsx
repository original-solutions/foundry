import type { FC } from "react";
import { keyGroups } from "./KeySheet";
import { BrowserSection, phoneCard, useWide } from "./SettingsBrowserParts";
import type { PageProps } from "./SettingsRow";

const anywhere = keyGroups.find((group) => group.where === "Anywhere")!.keys;

const columns: { cap: string; does: string; onPhone: string }[][] = [
  [
    { cap: "K", does: "Jump to anything, or give Claude a new task", onPhone: "Jump to anything" },
    { cap: "J", does: "Next terminal that needs you", onPhone: "Next waiting terminal" },
    { cap: "\\", does: "Open a terminal beside this one", onPhone: "Open beside" },
  ],
  [
    { cap: "F", does: "Find in the open terminal", onPhone: "Find in terminal" },
    { cap: ",", does: "Settings", onPhone: "Settings" },
    { cap: "Esc", does: "Close what's on top", onPhone: "Close" },
    { cap: "?", does: "Every key, in a sheet", onPhone: "Every key" },
  ],
];

const capsOf = (cap: string) => anywhere.find(([caps]) => caps.at(-1) === cap)?.[0] ?? [cap];

export const SettingsKeyboard: FC<PageProps> = ({ onKeys }) => {
  const wide = useWide();
  return (
    <BrowserSection
      title="Keyboard"
      sub="Anywhere in Foundry. Press ? for every key, grouped by where it works."
      land="keyboard"
      className="max-[720px]:mt-7"
      action={
        !wide && (
          <button type="button" onClick={onKeys} className="text-[13px] leading-[normal] font-semibold text-(--set-accent-text) hover:underline">
            All shortcuts →
          </button>
        )
      }
    >
      <dl className={`grid min-[720px]:grid-flow-row-dense min-[720px]:grid-cols-2 min-[720px]:gap-x-6 min-[720px]:gap-y-2.5 min-[720px]:pt-3 ${phoneCard}`}>
        {columns.flatMap((keys, at) =>
          keys.map(({ cap, does, onPhone }) => (
            <div
              key={cap}
              className={`flex min-w-0 items-center border-(--set-border) max-[720px]:ml-[15px] max-[720px]:h-[54px] max-[720px]:flex-row-reverse max-[720px]:justify-between max-[720px]:border-b max-[720px]:pr-[15px] max-[720px]:last:border-b-0 min-[720px]:gap-3 ${at === 0 ? "min-[720px]:col-start-1" : "min-[720px]:col-start-2"}`}
            >
              <dt className="flex shrink-0 gap-1 min-[720px]:w-16">
                {capsOf(cap).map((one) => (
                  <kbd
                    key={one}
                    className="font-flow text-[14px] leading-[normal] text-(--set-muted) min-[720px]:-mb-px min-[720px]:rounded min-[720px]:border-b-2 min-[720px]:border-(--set-border) min-[720px]:bg-(--set-raised) min-[720px]:px-1.5 min-[720px]:py-0.5 min-[720px]:font-flow-mono min-[720px]:text-[11px] min-[720px]:leading-[14px] min-[720px]:text-(--set-text)"
                  >
                    {one}
                  </kbd>
                ))}
              </dt>
              <dd className="min-w-0 text-[15px] leading-[normal] text-(--set-text) min-[720px]:flex-1 min-[720px]:text-[12px] min-[720px]:text-(--set-muted)">{wide ? does : onPhone}</dd>
            </div>
          )),
        )}
      </dl>
    </BrowserSection>
  );
};
