import type { FC } from "react";
import { KeyList } from "./KeySheet";
import { Page, type PageProps } from "./SettingsRow";

export const SettingsKeyboard: FC<PageProps> = () => (
  <Page title="Keyboard" intro="Every key Foundry answers, by where it works. You cannot change them here. Press ? anywhere to see this list in a sheet.">
    <div className="space-y-4 text-sm">
      <KeyList />
    </div>
  </Page>
);
