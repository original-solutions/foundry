import { useCallback, useRef, useState } from "react";

type Copied = "copied" | "selected";

export function useCopyCommand() {
  const [copied, setCopied] = useState<Copied | null>(null);
  const command = useRef<HTMLElement>(null);
  const forget = useCallback(() => setCopied(null), []);
  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied("copied");
    } catch {
      const range = document.createRange();
      if (command.current) range.selectNodeContents(command.current);
      window.getSelection()?.removeAllRanges();
      window.getSelection()?.addRange(range);
      setCopied("selected");
    }
  };
  return { copied, command, copy, forget };
}
