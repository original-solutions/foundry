import { useId, type FC, type ReactNode } from "react";
import { blockedHint, type DesktopStatus } from "./AlertsBell";
import { notifyChoices, type Notify } from "./notify";
import { BrowserSection, phoneCard, useWide } from "./SettingsBrowserParts";
import type { PageProps } from "./SettingsRow";
import { PowerSwitch } from "./Switch";

const permission: Record<Exclude<DesktopStatus, "allowed">, string> = { unsupported: "not supported", blocked: "blocked", ask: "not asked yet" };

const onPhone: Record<keyof Notify, { label: string; help: string }> = {
  cards: { label: "Cards in the page", help: "While you are in Foundry." },
  desktop: { label: "Desktop alerts", help: "While Foundry is in the background." },
  away: { label: "Catch-up on return", help: "After two minutes away." },
};

export const SettingsNotifications: FC<PageProps> = ({ notify: { notify, desktop, onChoose } }) => {
  const wide = useWide();
  const words = wide ? notifyChoices : onPhone;
  const asks = desktop === "ask" && !wide;
  return (
    <BrowserSection title="Notifications" sub="When a session you're not looking at finishes its turn or needs you. Each one reaches you once." land="notifications">
      <div className={phoneCard}>
        <Choice name="cards" {...words.cards} checked={notify.cards} onChange={(cards) => onChoose({ cards })} />
        <Choice
          name="desktop"
          label={words.desktop.label}
          help={
            <>
              {!asks && <span className="block">{blockedHint[desktop] ?? words.desktop.help}</span>}
              {desktop !== "allowed" && (
                <span className={`block ${wide ? "mt-[3px] text-[11px] text-(--set-warn)" : ""}`}>{asks ? "Permission not requested." : `Browser permission ${permission[desktop]}`}</span>
              )}
            </>
          }
          checked={notify.desktop && desktop === "allowed"}
          disabled={desktop === "blocked" || desktop === "unsupported"}
          onChange={(on) => onChoose({ desktop: on })}
        />
        <Choice name="away" {...words.away} checked={notify.away} onChange={(away) => onChoose({ away })} />
      </div>
      <p className="text-[11px] leading-[normal] text-(--set-dim) max-[720px]:mt-2 max-[720px]:px-0.5">Always on: the tab title and icon show what needs you, and a screen reader hears each one.</p>
    </BrowserSection>
  );
};

function Choice({ name, label, help, checked, disabled, onChange }: { name: keyof Notify; label: string; help: ReactNode; checked: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  const id = useId();
  const wide = useWide();
  return (
    <div
      data-row=""
      data-land={name}
      className="flex items-center gap-5 border-b border-(--set-border) max-[720px]:ml-[15px] max-[720px]:min-h-[69px] max-[720px]:py-3 max-[720px]:pr-[15px] max-[720px]:last:border-b-0 min-[720px]:-mb-[0.5px] min-[720px]:min-h-[60.5px] min-[720px]:py-[12.25px]"
    >
      <div className="flex min-w-0 flex-1 flex-col gap-[3px] max-[720px]:gap-1.5">
        <label htmlFor={id} className="text-[13px] leading-[normal] font-medium text-(--set-text) max-[720px]:text-[15px] max-[720px]:font-normal">
          {label}
        </label>
        <div className="text-[12px] leading-[normal] text-(--set-dim) max-[720px]:text-[12.5px] max-[720px]:text-(--set-muted)">{help}</div>
      </div>
      <PowerSwitch id={id} label={notifyChoices[name].label} checked={checked} disabled={disabled} size={wide ? "small" : "large"} onChange={onChange} />
    </div>
  );
}
