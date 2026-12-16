import type { FC } from "react";
import { blockedHint, Choice, type DesktopStatus } from "./AlertsBell";
import { notifyChoices } from "./notify";
import { Page, type PageProps } from "./SettingsRow";

const permission: Record<DesktopStatus, string> = { unsupported: "not supported", blocked: "blocked", ask: "not asked yet", allowed: "allowed" };

export const SettingsNotifications: FC<PageProps> = ({ notify: { notify, desktop, onChoose } }) => {
  const desktopOn = notify.desktop && desktop === "allowed";
  return (
    <Page title="Notifications">
      <p className="text-xs leading-4 text-neutral-500">When a session you are not looking at finishes its turn or needs you. Each one reaches you once.</p>
      <div className="mt-3 flex flex-col gap-1 rounded-lg border border-neutral-800 p-1.5">
        <Choice label={notifyChoices.cards.label} land="cards" checked={notify.cards} onChange={(cards) => onChoose({ cards })} disabled={false}>
          {notifyChoices.cards.help}
        </Choice>
        <Choice label={notifyChoices.desktop.label} land="desktop" checked={desktopOn} onChange={(on) => onChoose({ desktop: on })} disabled={desktop === "blocked" || desktop === "unsupported"}>
          {blockedHint[desktop] ?? notifyChoices.desktop.help}
        </Choice>
        <p className="px-2.5 pb-1.5 text-xs text-neutral-400">Browser permission: {permission[desktop]}</p>
        <Choice label={notifyChoices.away.label} land="away" checked={notify.away} onChange={(away) => onChoose({ away })} disabled={false}>
          {notifyChoices.away.help}
        </Choice>
      </div>
      <p className="mt-3 text-[11px] leading-4 text-neutral-500">Always on: the tab's title and icon show what needs you, and a screen reader hears each one.</p>
    </Page>
  );
};
