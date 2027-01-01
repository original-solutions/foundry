import type { FC } from "react";
import { jumpKey } from "./JumpPalette";
import { rove } from "./roving";
import { BrowserSection } from "./SettingsBrowserParts";
import type { PageProps } from "./SettingsRow";
import { revealTheme, useDeviceTheme, useThemeChoice, type ThemeChoice } from "./theme";
import { BothThemesPreview, ThemePreview } from "./ThemePreview";

const choices: { choice: ThemeChoice; label: string }[] = [
  { choice: "dark", label: "Dark" },
  { choice: "light", label: "Light" },
  { choice: "system", label: "System" },
];

export const SettingsAppearance: FC<PageProps> = () => {
  const choice = useThemeChoice();
  const device = useDeviceTheme();
  return (
    <BrowserSection title="Theme" sub={`Also switchable from the jump palette (${jumpKey}).`} land="theme" small className="max-[720px]:mt-2.5">
      <div
        role="radiogroup"
        aria-label="Theme"
        onKeyDown={(event) => rove(event, "[role=radio]")?.click()}
        className="grid grid-cols-3 max-[720px]:-mt-0.5 max-[720px]:h-[49px] max-[720px]:rounded-[10px] max-[720px]:border max-[720px]:border-(--set-border) max-[720px]:bg-(--set-raised) max-[720px]:p-[3px] min-[720px]:max-w-[692px] min-[720px]:items-start min-[720px]:gap-4 min-[720px]:pt-3.5"
      >
        {choices.map(({ choice: name, label }) => {
          const on = choice === name;
          return (
            <button
              key={name}
              type="button"
              role="radio"
              aria-label={label}
              aria-checked={on}
              tabIndex={on ? 0 : -1}
              onClick={(event) => {
                if (!on) revealTheme(name, event.currentTarget);
              }}
              className={`flex min-w-0 items-center justify-center rounded-[7px] text-[14px] leading-[normal] font-semibold focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-(--set-accent-text) min-[720px]:flex-col min-[720px]:items-start min-[720px]:rounded-lg min-[720px]:text-[12px] ${
                on ? "max-[720px]:bg-(--set-accent) max-[720px]:text-(--set-on-accent)" : "max-[720px]:text-(--set-muted)"
              }`}
            >
              {name === "system" ? <BothThemesPreview on={on} /> : <ThemePreview look={name} on={on} />}
              {name === "system" ? (
                <span className={`min-[720px]:mt-[9px] min-[720px]:-mb-[3px] min-[720px]:ml-px min-[720px]:text-[13px] min-[720px]:whitespace-pre ${on ? "min-[720px]:text-(--set-text)" : "min-[720px]:font-medium min-[720px]:text-(--set-muted)"}`}>
                  <span aria-hidden="true" className="max-[720px]:hidden">
                    {on ? "● " : "○ "}
                  </span>
                  {label}
                </span>
              ) : (
                <span className={`flex items-center gap-1.5 min-[720px]:mt-2 min-[720px]:text-(--set-text) ${on ? "" : "min-[720px]:font-normal"}`}>
                  <span aria-hidden="true" className={`size-3 rounded-full max-[720px]:hidden ${on ? "outline-4 -outline-offset-2 outline-(--set-accent)" : "outline -outline-offset-[0.5px] outline-(--set-dim)"}`} />
                  {label}
                </span>
              )}
            </button>
          );
        })}
      </div>
      {choice === "system" && <p className="mt-3 text-xs text-(--set-dim)">{`Follows this device, which is ${device} now.`}</p>}
    </BrowserSection>
  );
};
