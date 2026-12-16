import type { KeyboardEvent } from "react";

export function rove(event: KeyboardEvent<HTMLElement>, selector: string, axis: "x" | "both" = "both"): HTMLElement | undefined {
  const items = [...event.currentTarget.querySelectorAll<HTMLElement>(selector)];
  const at = items.indexOf(event.target as HTMLElement);
  const along: Record<string, number> = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: items.length - 1 };
  const across: Record<string, number> = axis === "both" ? { ArrowDown: at + 1, ArrowUp: at - 1 } : {};
  const to: number | undefined = { ...along, ...across }[event.key];
  if (at < 0 || to === undefined) return undefined;
  event.preventDefault();
  const item = items[(to + items.length) % items.length];
  item.focus();
  return item;
}
