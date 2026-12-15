import { RadioGroup } from "radix-ui";
import type { FC } from "react";
import { jumpKey } from "./JumpPalette";
import { Page, Row, type PageProps } from "./SettingsRow";
import { setTheme, useTheme, type Theme } from "./theme";
import { viewLook } from "./Modal";

const themes: { theme: Theme; label: string }[] = [
  { theme: "dark", label: "Dark" },
  { theme: "light", label: "Light" },
];

export const SettingsAppearance: FC<PageProps> = () => {
  const theme = useTheme();
  const next: Theme = theme === "dark" ? "light" : "dark";
  return (
    <Page title="Appearance">
      <Row label="Theme" help={`Kept in this browser. Switch to ${next} theme in the jump palette (${jumpKey}) sets the same choice.`}>
        <RadioGroup.Root
          aria-label="Theme"
          orientation="horizontal"
          value={theme}
          onValueChange={(to) => setTheme(to as Theme)}
          className="inline-flex gap-0.5 rounded-lg border border-neutral-800 bg-neutral-900 p-0.5 text-xs"
        >
          {themes.map((t) => (
            <RadioGroup.Item key={t.theme} value={t.theme} className={`rounded-md px-2.5 py-1 font-medium transition-colors ${theme === t.theme ? viewLook.on : viewLook.off}`}>
              {t.label}
            </RadioGroup.Item>
          ))}
        </RadioGroup.Root>
        {theme === "light" && <p className="mt-2 text-xs text-neutral-500">The Flow board and the top bar stay dark in the light theme.</p>}
      </Row>
    </Page>
  );
};
