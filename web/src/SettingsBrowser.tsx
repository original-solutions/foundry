import { Link } from "@tanstack/react-router";
import type { FC } from "react";
import { linkButton } from "./Modal";
import { SettingsAppearance } from "./SettingsAppearance";
import { SettingsKeyboard } from "./SettingsKeyboard";
import { watchingLine } from "./settingsNav";
import { SettingsNotifications } from "./SettingsNotifications";
import { Page, type PageProps } from "./SettingsRow";

export const SettingsBrowser: FC<PageProps> = (props) => {
  const line = watchingLine({ away: props.state.settings.away, machines: props.machines, held: props.state.held });
  return (
    <Page
      title="This browser"
      intro="Kept here only. Other browsers and other people keep their own."
      action={
        <>
          {line && <span className="min-w-0 text-[12px] text-(--set-dim)">{line}</span>}
          <Link to="/settings/$category" params={{ category: "watching" }} className={linkButton}>
            When nobody is watching →
          </Link>
        </>
      }
    >
      <div className="flex flex-col gap-8">
        <SettingsNotifications {...props} />
        <SettingsAppearance {...props} />
        <SettingsKeyboard {...props} />
      </div>
    </Page>
  );
};
