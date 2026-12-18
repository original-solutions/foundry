import type { FC } from "react";
import { jumpKey } from "./JumpPalette";
import { rove } from "./roving";
import { Page, Row, type PageProps } from "./SettingsRow";
import { revealTheme, useDeviceTheme, useTheme, useThemeChoice, type Theme, type ThemeChoice } from "./theme";
import { ThemePreview } from "./ThemePreview";

const choices: { choice: ThemeChoice; label: string }[] = [
  { choice: "dark", label: "Dark" },
  { choice: "light", label: "Light" },
  { choice: "system", label: "System" },
];

export const SettingsAppearance: FC<PageProps> = () => {
  const theme = useTheme();
  const choice = useThemeChoice();
  const device = useDeviceTheme();
  const next: Theme = theme === "dark" ? "light" : "dark";
  return (
    <Page title="Appearance" intro="How Foundry looks in this browser.">
      <Row stacked label="Theme" help={`Kept in this browser. Switch to ${next} theme in the jump palette (${jumpKey}) ${choice === "system" ? `picks ${next === "light" ? "Light" : "Dark"} and stops following the device` : "sets the same choice"}.`}>
        <div role="radiogroup" aria-label="Theme" onKeyDown={(event) => rove(event, "[role=radio]")?.click()} className="grid max-w-3xl grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-5">
          {choices.map((t) => {
            const on = choice === t.choice;
            return (
              <button
                key={t.choice}
                type="button"
                role="radio"
                aria-checked={on}
                tabIndex={on ? 0 : -1}
                onClick={(event) => {
                  if (!on) revealTheme(t.choice, event.currentTarget);
                }}
                className={`group flex flex-col overflow-hidden rounded-xl border text-left transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-(--set-accent-text) ${
                  on ? "border-(--set-accent-text) ring-1 ring-(--set-accent-text)" : "border-(--set-border) hover:border-(--set-dim)"
                }`}
              >
                <span className="block overflow-hidden">
                  <span className="block transition-transform duration-300 ease-out motion-safe:group-hover:scale-[1.03]">
                    <ThemePreview look={t.choice === "system" ? device : t.choice} />
                  </span>
                </span>
                <span className="flex items-center gap-2 border-t border-(--set-border) bg-(--set-raised) px-3 py-2.5 text-sm font-medium text-(--set-text)">
                  <span aria-hidden="true" className={`grid size-3.5 place-items-center rounded-full border ${on ? "border-(--set-accent-text)" : "border-(--set-dim)"}`}>
                    {on && <span className="size-1.5 rounded-full bg-(--set-accent-text)" />}
                  </span>
                  {t.label}
                </span>
              </button>
            );
          })}
        </div>
        {choice === "system" && <p className="mt-3 text-xs text-(--set-dim)">{`Follows this device, which is ${device} now.`}</p>}
        {theme === "light" && <p className="mt-3 text-xs text-(--set-dim)">The Flow board and the top bar stay dark in the light theme.</p>}
      </Row>
    </Page>
  );
};
