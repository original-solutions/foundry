/** One changed field as the review bar lists it: what it was and what it will be. */
export interface Change {
  key: string;
  label: string;
  before: string;
  after: string;
}

/** A save a page was refused: the daemon's reason, and the field it concerns when it names one. */
export interface Refusal {
  key?: string;
  message: string;
}

/** A field of `T` the review bar compares, with its label and, when its value is not plain text, how to show it. */
export interface Field<T> {
  key: keyof T & string;
  label: string;
  show?: (value: T[keyof T]) => string;
  /** Compared as a number, so "05" is 5; a field without it is compared as it is, text as text. */
  numeric?: true;
}

/** A value as a number when it is one or text of one; blank is not a number. */
function asNumber(value: unknown): number {
  if (typeof value === "number") return value;
  if (typeof value === "string" && value.trim() !== "") return Number(value);
  return NaN;
}

/** Whether two values of a numeric field are one: alike, or one number, so "05" is 5 and blank is not 0. */
function sameNumber(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  const x = asNumber(a);
  const y = asNumber(b);
  return !Number.isNaN(x) && x === y;
}

/** The fields of `fields` whose value in `draft` differs from `saved`, in the order of `fields`. */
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
