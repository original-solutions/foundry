import { type RefObject, useEffect } from "react";
import { typing } from "./shortcut";

const inDialog = (target: EventTarget | null) => target instanceof Element && target.closest("[role=dialog]") !== null;

export function usePeekEscape(panel: RefObject<HTMLElement | null>, onClose: () => void) {
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented || typing(event.target) || inDialog(event.target) || document.querySelector("[role=dialog]")) return;
      onClose();
    };
    const onKeyInside = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !(event.target instanceof Node) || !panel.current?.contains(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("keydown", onKeyInside, true);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keydown", onKeyInside, true);
    };
  }, [panel, onClose]);
}
