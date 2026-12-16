import type { FC } from "react";
import { jumpKey } from "./JumpPalette";
import { rove } from "./roving";
import { Page, Row, type PageProps } from "./SettingsRow";
import { revealTheme, useTheme, type Theme } from "./theme";
import { ThemePreview } from "./ThemePreview";

const themes: { theme: Theme; label: string }[] = [
  { theme: "dark", label: "Dark" },
  { theme: "light", label: "Light" },
];

export const SettingsAppearance: FC<PageProps> = () => {
  const theme = useTheme();
  const next: Theme = theme === "dark" ? "light" : "dark";
  return (
    <Page title="Appearance" intro="How Foundry looks in this browser.">
      <Row stacked label="Theme" help={`Kept in this browser. Switch to ${next} theme in the jump palette (${jumpKey}) sets the same choice.`}>
        <div role="radiogroup" aria-label="Theme" onKeyDown={(event) => rove(event, "[role=radio]")?.click()} className="grid max-w-2xl grid-cols-2 gap-3 sm:gap-5">
          {themes.map((t) => {
            const on = theme === t.theme;
            return (
              <button
                key={t.theme}
                type="button"
                role="radio"
                aria-checked={on}
                tabIndex={on ? 0 : -1}
                onClick={(event) => {
                  if (!on) revealTheme(t.theme, event.currentTarget);
                }}
                className={`group flex flex-col overflow-hidden rounded-xl border text-left transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-sky-400 ${
                  on ? "border-sky-400 ring-1 ring-sky-400" : "border-neutral-800 hover:border-neutral-600"
                }`}
              >
                <span className="block overflow-hidden">
                  <span className="block transition-transform duration-300 ease-out motion-safe:group-hover:scale-[1.03]">
                    <ThemePreview look={t.theme} />
                  </span>
                </span>
                <span className="flex items-center gap-2 border-t border-neutral-800 bg-neutral-900 px-3 py-2.5 text-sm font-medium text-neutral-200">
                  <span aria-hidden="true" className={`grid size-3.5 place-items-center rounded-full border ${on ? "border-sky-400" : "border-neutral-600"}`}>
                    {on && <span className="size-1.5 rounded-full bg-sky-400" />}
                  </span>
                  {t.label}
                </span>
              </button>
            );
          })}
        </div>
        {theme === "light" && <p className="mt-3 text-xs text-neutral-500">The Flow board and the top bar stay dark in the light theme.</p>}
      </Row>
    </Page>
  );
};
