import type { FC } from "react";
import { blockedHint, Choice, type DesktopStatus } from "./AlertsBell";
import { notifyChoices } from "./notify";
import { SettingsAway } from "./SettingsAway";
import { Page, type PageProps } from "./SettingsRow";

const permission: Record<DesktopStatus, string> = { unsupported: "not supported", blocked: "blocked", ask: "not asked yet", allowed: "allowed" };

export const SettingsNotifications: FC<PageProps> = (props) => {
  const { notify, desktop, onChoose } = props.notify;
  const desktopOn = notify.desktop && desktop === "allowed";
  return (
    <Page title="Notifications" intro="When a session you are not looking at finishes its turn or needs you. Each one reaches you once.">
      <div className="flex flex-col gap-1 rounded-lg border border-neutral-800 p-1.5">
        <div data-land="cards">
          <Choice label={notifyChoices.cards.label} checked={notify.cards} onChange={(cards) => onChoose({ cards })} disabled={false}>
            {notifyChoices.cards.help}
          </Choice>
        </div>
        <div data-land="desktop">
          <Choice label={notifyChoices.desktop.label} checked={desktopOn} onChange={(on) => onChoose({ desktop: on })} disabled={desktop === "blocked" || desktop === "unsupported"}>
            {blockedHint[desktop] ?? notifyChoices.desktop.help}
          </Choice>
        </div>
        <p className="px-2.5 pb-1.5 text-xs text-neutral-400">Browser permission: {permission[desktop]}</p>
        <div data-land="away">
          <Choice label={notifyChoices.away.label} checked={notify.away} onChange={(away) => onChoose({ away })} disabled={false}>
            {notifyChoices.away.help}
          </Choice>
        </div>
      </div>
      <p className="mt-3 text-[11px] leading-4 text-neutral-500">Always on: the tab's title and icon show what needs you, and a screen reader hears each one.</p>
      <SettingsAway {...props} holds={(machine) => props.state.held[machine]?.notify_webhook} />
    </Page>
  );
};
