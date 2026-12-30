export const numberIn = (text: string) => (text.trim() === "" ? NaN : Number(text));

export const inUnits = (value: number, scale: number) => String(Math.round((value / scale) * 100) / 100);

export function stepped(typed: string, saved: string, step: number, by: 1 | -1): string {
  const typedOrSaved = Number.isFinite(numberIn(typed)) ? numberIn(typed) : numberIn(saved);
  const from = Number.isFinite(typedOrSaved) ? typedOrSaved : 0;
  const next = by === 1 ? Math.floor(from / step) + 1 : Math.ceil(from / step) - 1;
  return String(Math.max(0, next * step));
}
