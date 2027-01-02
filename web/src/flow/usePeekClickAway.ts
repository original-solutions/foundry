import { type RefObject, useEffect, useRef } from "react";

const SHAKE = 5;
const OVERLAY = "[role=dialog], [role=alertdialog], [role=menu], [role=listbox]";
const CONTROL = [
  "a, button, input, textarea, select, label, summary, [contenteditable], [tabindex]",
  "[data-card], [data-ended], [role=status], [role=alert]",
  ...["button", "link", "checkbox", "radio", "switch", "tab", "option", "menuitem", "slider", "textbox", "combobox"].map((role) => `[role=${role}]`),
].join(", ");

function onEmptyBoard(target: EventTarget | null): target is Element {
  if (!(target instanceof Element)) return false;
  const board = target.closest("[data-board-scroll]");
  if (!board) return false;
  const control = target.closest(CONTROL);
  return !control || control === board || !board.contains(control);
}

function onScrollbar(target: Element, { clientX, clientY }: MouseEvent): boolean {
  const { left, top } = target.getBoundingClientRect();
  const { clientLeft, clientTop, clientWidth, clientHeight } = target;
  return (clientWidth > 0 && clientX >= left + clientLeft + clientWidth) || (clientHeight > 0 && clientY >= top + clientTop + clientHeight);
}

const plain = (event: MouseEvent) => event.button === 0 && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey;

function unsentIn(panel: HTMLElement | null): boolean {
  if (panel?.querySelector("[data-findings] input:checked")) return true;
  return [...(panel?.querySelectorAll("textarea") ?? [])].some((field) => !field.closest("[data-edit], .xterm") && field.value.trim() !== "");
}

export function usePeekClickAway(on: boolean, panel: RefObject<HTMLElement | null>, edited: boolean, onClose: () => void) {
  const press = useRef<{ x: number; y: number }>(null);
  useEffect(() => {
    if (!on) return;
    const forget = () => {
      press.current = null;
    };
    const onPress = (event: PointerEvent) => {
      const counts = plain(event) && event.isPrimary !== false && onEmptyBoard(event.target) && !onScrollbar(event.target, event) && !document.querySelector(OVERLAY);
      press.current = counts ? { x: event.clientX, y: event.clientY } : null;
    };
    const onClick = (event: MouseEvent) => {
      const from = press.current;
      forget();
      if (!from || !onEmptyBoard(event.target)) return;
      if (Math.hypot(event.clientX - from.x, event.clientY - from.y) > SHAKE) return;
      if (edited || unsentIn(panel.current)) return;
      onClose();
    };
    window.addEventListener("pointerdown", onPress, true);
    window.addEventListener("pointercancel", forget, true);
    window.addEventListener("click", onClick);
    return () => {
      window.removeEventListener("pointerdown", onPress, true);
      window.removeEventListener("pointercancel", forget, true);
      window.removeEventListener("click", onClick);
    };
  }, [on, panel, edited, onClose]);
}
