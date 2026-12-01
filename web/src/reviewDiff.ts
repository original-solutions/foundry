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
  numeric?: true;
}

function asNumber(value: unknown): number {
  if (typeof value === "number") return value;
  if (typeof value === "string" && value.trim() !== "") return Number(value);
  return NaN;
}

function sameNumber(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  const x = asNumber(a);
  const y = asNumber(b);
  return !Number.isNaN(x) && x === y;
}

export function diff<T>(saved: T, draft: T, fields: Field<T>[]): Change[] {
  const changes: Change[] = [];
  for (const { key, label, show, numeric } of fields) {
    const before = saved[key];
    const after = draft[key];
    if (numeric ? sameNumber(before, after) : before === after) continue;
    const text = show ?? ((value: T[keyof T]) => String(value));
    changes.push({ key, label, before: text(before), after: text(after) });
  }
  return changes;
}
