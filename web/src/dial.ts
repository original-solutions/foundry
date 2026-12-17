const count = (n: number) => Number.isInteger(n) && n >= 0;

export function everyWords(seconds: number): string | undefined {
  if (!count(seconds)) return undefined;
  const h = Math.floor(seconds / 3600);
  const min = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  const parts = [h > 0 && `${h} h`, min > 0 && `${min} min`, (s > 0 || seconds === 0) && `${s} s`].filter((p): p is string => typeof p === "string");
  return `every ${parts.join(" ")}`;
}

export const numberIn = (text: string) => (text.trim() === "" ? NaN : Number(text));

export function stepped(typed: string, saved: string, step: number, by: 1 | -1): string {
  const typedOrSaved = Number.isFinite(numberIn(typed)) ? numberIn(typed) : numberIn(saved);
  const from = Number.isFinite(typedOrSaved) ? typedOrSaved : 0;
  const next = by === 1 ? Math.floor(from / step) + 1 : Math.ceil(from / step) - 1;
  return String(Math.max(0, next * step));
}

export type Bar = "kept" | "added" | "dropped";

export function slotBars(saved: number, now: number, cap = 24): { bars: Bar[]; more: number } {
  if (!count(now)) return { bars: [], more: 0 };
  const was = count(saved) ? saved : 0;
  const total = Math.max(was, now);
  const bars = Array.from({ length: Math.min(total, cap) }, (_, i): Bar => (i < Math.min(was, now) ? "kept" : now > was ? "added" : "dropped"));
  return { bars, more: Math.max(0, total - cap) };
}
