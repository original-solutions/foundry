import { Link } from "@tanstack/react-router";
import type { FC } from "react";
import { SettingsAppearance } from "./SettingsAppearance";
import { BrowserPage, useWide, wideButton } from "./SettingsBrowserParts";
import { SettingsKeyboard } from "./SettingsKeyboard";
import { watchingLine } from "./settingsNav";
import { SettingsNotifications } from "./SettingsNotifications";
import type { PageProps } from "./SettingsRow";

export const SettingsBrowser: FC<PageProps> = (props) => {
  const wide = useWide();
  const line = watchingLine({ away: props.state.settings.away, machines: props.machines, held: props.state.held });
  const watching = (
    <>
      <Link to="/settings/$category" params={{ category: "watching" }} className={`${wideButton} min-[720px]:w-[242px] max-[720px]:h-[46px] max-[720px]:rounded-[9px] max-[720px]:text-[14px]`}>
        {wide ? "When nobody is watching →" : "When nobody is watching"}
      </Link>
      {line && <span className="min-w-0 text-[12px] text-(--set-dim) max-[720px]:mt-2 max-[720px]:text-center">{line}</span>}
    </>
  );
  return (
    <BrowserPage title="This browser" intro={wide ? "Kept here only. Other browsers and other people keep their own." : "Notification and appearance choices stay in this browser."} look="browser">
      <div className="flex flex-col min-[720px]:gap-[26px]">
        <SettingsNotifications {...props} />
        {!wide && <div className="mt-3 flex flex-col">{watching}</div>}
        <SettingsAppearance {...props} />
        <SettingsKeyboard {...props} />
        {wide && (
          <div className="mt-[19px] flex flex-wrap items-center gap-[18px]">
            {watching}
            <button type="button" onClick={props.onKeys} className={`${wideButton} w-[180px]`}>
              {"All shortcuts →"}
            </button>
          </div>
        )}
      </div>
    </BrowserPage>
  );
};
