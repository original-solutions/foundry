import type { FC } from "react";
import { jumpKey } from "./JumpPalette";
import { rove } from "./roving";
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
        <div role="radiogroup" aria-label="Theme" onKeyDown={(event) => rove(event, "[role=radio]")?.click()} className="inline-flex gap-0.5 rounded-lg border border-neutral-800 bg-neutral-900 p-0.5 text-xs">
          {themes.map((t) => (
            <button
              key={t.theme}
              type="button"
              role="radio"
              aria-checked={theme === t.theme}
              tabIndex={theme === t.theme ? 0 : -1}
              onClick={() => setTheme(t.theme)}
              className={`rounded-md px-2.5 py-1 font-medium transition-colors ${theme === t.theme ? viewLook.on : viewLook.off}`}
            >
              {t.label}
            </button>
          ))}
        </div>
        {theme === "light" && <p className="mt-2 text-xs text-neutral-500">The Flow board and the top bar stay dark in the light theme.</p>}
      </Row>
    </Page>
  );
};
