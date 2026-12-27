import type { ReactNode } from "react";
import { outlined } from "./AddAccount";
import { jumpKey } from "./JumpPalette";
import { sendsNow } from "./shortcut";

export const sendKey = jumpKey === "⌘K" ? "⌘ Enter" : "Ctrl Enter";

export function promptOf(text: string): string | undefined {
  const trimmed = text.trim();
  return trimmed === "" ? undefined : trimmed;
}

export const promptLabel = "text-[12px] font-medium whitespace-nowrap text-(--set-text)";

const sendShortcut = jumpKey === "⌘K" ? "Meta+Enter" : "Control+Enter";

export function FirstPrompt({
  id,
  label,
  value,
  onChange,
  autoFocus,
  disabled,
  onFiles,
  adornment,
  children,
}: {
  id: string;
  label: string;
  value: string;
  onChange: (value: string) => void;
  autoFocus?: boolean;
  disabled?: boolean;
  onFiles?: (files: File[]) => void;
  adornment?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <div className="flex w-full shrink-0 flex-col items-start gap-1.5">
      <label htmlFor={id} className={promptLabel}>
        {label}
      </label>
      <div className={`group relative h-[120px] w-full shrink-0 rounded-md bg-(--set-raised) px-3 py-2.5 ${outlined}`}>
        <textarea
          id={id}
          name="prompt"
          autoFocus={autoFocus}
          readOnly={disabled}
          value={value}
          aria-keyshortcuts={sendShortcut}
          onChange={(e) => onChange(e.target.value)}
          onPaste={(e) => {
            if (!onFiles || disabled || e.clipboardData.files.length === 0) return;
            e.preventDefault();
            onFiles(Array.from(e.clipboardData.files));
          }}
          onKeyDown={(e) => {
            if (sendsNow(e)) {
              e.preventDefault();
              e.currentTarget.form?.requestSubmit();
            }
          }}
          className="block size-full resize-none bg-transparent text-[13px] leading-[19px] text-(--set-text) outline-none placeholder:text-(--set-dim)"
        />
        {adornment && <div className="absolute right-0 bottom-0 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100 pointer-coarse:opacity-100">{adornment}</div>}
      </div>
      {children}
    </div>
  );
}

export function SparkIcon({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={className} fill="currentColor" aria-hidden="true">
      <path d="M8 1.5c.3 2.9 1.6 4.2 4.5 4.5-2.9.3-4.2 1.6-4.5 4.5-.3-2.9-1.6-4.2-4.5-4.5 2.9-.3 4.2-1.6 4.5-4.5ZM12.5 10c.15 1.3.7 1.85 2 2-1.3.15-1.85.7-2 2-.15-1.3-.7-1.85-2-2 1.3-.15 1.85-.7 2-2Z" />
    </svg>
  );
}
