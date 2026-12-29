import type { MouseEvent } from "react";
import { ThemeIcon } from "./icons";
import { revealTheme, useTheme, type Theme } from "./theme";

export function ThemeButton({ className = "" }: { className?: string }) {
  const theme = useTheme();
  const next: Theme = theme === "dark" ? "light" : "dark";

  const flip = (event: MouseEvent<HTMLButtonElement>) => revealTheme(next, event.currentTarget);

  return (
    <button
      type="button"
      aria-label={`Switch to ${next} theme`}
      title={`Switch to ${next} theme`}
      onClick={flip}
      className={`rounded p-1 text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200 ${className}`}
    >
      <ThemeIcon theme={theme} />
    </button>
  );
}

export function SettingsIcon({ className = "size-4" }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
      <path d="M2 4h6M11 4h3M2 8h2M7 8h7M2 12h8M13 12h1" />
      <circle cx="9.5" cy="4" r="1.5" />
      <circle cx="5.5" cy="8" r="1.5" />
      <circle cx="11.5" cy="12" r="1.5" />
    </svg>
  );
}
