import { useMemo, useSyncExternalStore } from "react";
import { createListeners } from "./listeners";
import { readStoredJson, storeJson } from "./storage";

const KEY = "foundry.labs";

export const experiments = [
  {
    key: "unlocks",
    title: "What this unlocks",
    help: "See which waiting issues can start when a task finishes. This won’t change priorities or queue order.",
  },
  {
    key: "clickAway",
    title: "Click away to close",
    help: "Close a card’s peek by clicking empty space on the board. Esc and the close button still work.",
  },
] as const;

export type ExperimentKey = (typeof experiments)[number]["key"];

let unkept: readonly ExperimentKey[] | undefined;
const { subscribe, tell } = createListeners();

function stored(): ExperimentKey[] {
  const kept = readStoredJson(KEY);
  if (typeof kept !== "object" || kept === null) return [];
  return experiments.map(({ key }) => key).filter((key) => (kept as Record<string, unknown>)[key] === true);
}

const enabled = (): readonly ExperimentKey[] => unkept ?? stored();

export function setExperiment(key: ExperimentKey, on: boolean) {
  const next = experiments.map((one) => one.key).filter((one) => (one === key ? on : enabled().includes(one)));
  unkept = storeJson(KEY, Object.fromEntries(next.map((one) => [one, true]))) ? undefined : next;
  tell();
}

export function forgetExperiments() {
  unkept = undefined;
  tell();
}

function listen(listener: () => void) {
  const stop = subscribe(listener);
  const elsewhere = (event: StorageEvent) => {
    if (event.key !== KEY && event.key !== null) return;
    unkept = undefined;
    listener();
  };
  window.addEventListener("storage", elsewhere);
  return () => {
    stop();
    window.removeEventListener("storage", elsewhere);
  };
}

export function useEnabledExperiments(): readonly ExperimentKey[] {
  const joined = useSyncExternalStore(listen, () => enabled().join());
  return useMemo(() => experiments.map(({ key }) => key).filter((key) => joined.split(",").includes(key)), [joined]);
}

export const useExperiment = (key: ExperimentKey): boolean => useSyncExternalStore(listen, () => enabled().includes(key));
