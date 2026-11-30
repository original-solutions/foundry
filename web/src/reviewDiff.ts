export interface Change {
  key: string;
  label: string;
  before: string;
  after: string;
}

export interface Refusal {
  key?: string;
  message: string;
}

export interface Field<T> {
  key: keyof T & string;
  label: string;
  show?: (value: T[keyof T]) => string;
}

function asNumber(value: unknown): number {
  if (typeof value === "number") return value;
  if (typeof value === "string" && value.trim() !== "") return Number(value);
  return NaN;
}

function same(a: unknown, b: unknown): boolean {
  const digits = (v: unknown) => typeof v === "string" && /^-?\d+(\.\d+)?$/.test(v.trim());
  if (typeof a === "number" || typeof b === "number" || (digits(a) && digits(b))) {
    const x = asNumber(a);
    const y = asNumber(b);
    return !Number.isNaN(x) && x === y;
  }
  return a === b;
}

export function diff<T>(saved: T, draft: T, fields: Field<T>[]): Change[] {
  const changes: Change[] = [];
  for (const { key, label, show } of fields) {
    const before = saved[key];
    const after = draft[key];
    if (same(before, after)) continue;
    const text = show ?? ((value: T[keyof T]) => String(value));
    changes.push({ key, label, before: text(before), after: text(after) });
  }
  return changes;
}
