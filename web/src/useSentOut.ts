import { useState } from "react";

type SentOut<T> = { [K in keyof T]?: { value: T[K]; was: T[K] } };

export function useSentOut<T extends object>(saved: T) {
  const [sent, setSent] = useState<SentOut<T>>({});
  const keys = Object.keys(sent) as (keyof T)[];
  const waiting = keys.filter((key) => sent[key]!.was === saved[key]);
  if (waiting.length < keys.length) setSent(Object.fromEntries(waiting.map((key) => [key, sent[key]])) as SentOut<T>);
  const now = { ...saved };
  for (const key of waiting) now[key] = sent[key]!.value;
  const sentOut = (landed: Partial<T>) =>
    setSent((s) => ({ ...s, ...(Object.fromEntries((Object.keys(landed) as (keyof T)[]).map((key) => [key, { value: landed[key], was: saved[key] }])) as SentOut<T>) }));
  return { now, sentOut };
}
