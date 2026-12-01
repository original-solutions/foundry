import { useBlocker } from "@tanstack/react-router";
import { useState } from "react";
import { plural } from "./labels";
import { button, primaryButton } from "./Modal";
import type { Change, Refusal } from "./reviewDiff";

export function useLeaveGuard(dirty: boolean) {
  useBlocker({
    shouldBlockFn: () => !window.confirm("You have unsaved changes. Leave and lose them?"),
    disabled: !dirty,
    enableBeforeUnload: dirty,
  });
}

const without = <T extends object>(from: Partial<T>, keys: readonly (keyof T)[]): Partial<T> => {
  const out = { ...from };
  for (const key of keys) delete out[key];
  return out;
};

interface Draft<T> {
  edits: Partial<T>;
  from: Partial<T>;
  out?: (keyof T)[];
  refused?: (keyof T)[];
}

export function useReviewDraft<T extends object>(
  now: T,
  diff: (saved: T, draft: T) => Change[],
  saved: (key: keyof T, value: T[keyof T] | undefined) => boolean = (key, value) => value === now[key],
) {
  const [draft, setDraft] = useState<Draft<T>>({ edits: {}, from: {} });
  if (draft.refused) {
    const back = draft.refused.filter((key) => key in draft.edits && saved(key, draft.edits[key]));
    setDraft({ edits: without(draft.edits, back), from: without(draft.from, back) });
  }
  const { edits, from } = draft;
  const values: T = { ...now, ...edits };
  const moved = new Set(diff({ ...now, ...from }, now).map((c) => c.key));

  const set = (patch: Partial<T>) =>
    setDraft((d) => {
      const edits = { ...d.edits };
      const from = { ...d.from };
      for (const key of Object.keys(patch) as (keyof T)[]) {
        if (saved(key, patch[key]) && !d.out?.includes(key)) {
          delete edits[key];
          delete from[key];
        } else {
          edits[key] = patch[key];
          from[key] = now[key];
        }
      }
      return { ...d, edits, from };
    });

  const discard = () => setDraft({ edits: {}, from: {} });

  const look = () => setDraft((d) => ({ ...d, from: { ...d.from, ...Object.fromEntries([...moved].map((key) => [key, now[key as keyof T]])) } }));

  const send = (keys: readonly (keyof T)[]) => {
    const sending = edits;
    setDraft((d) => ({ ...d, out: [...keys] }));
    return (landed: Partial<T>) =>
      setDraft((d) => {
        const edits = { ...d.edits };
        const from = { ...d.from };
        for (const key of keys) {
          if (!(key in landed) || !(key in d.edits)) continue;
          if (d.edits[key] === sending[key]) {
            delete edits[key];
            delete from[key];
          } else from[key] = landed[key];
        }
        const refused = keys.filter((key) => !(key in landed));
        return refused.length > 0 ? { edits, from, refused } : { edits, from };
      });
  };

  return { edits, values, moved, set, discard, look, send };
}

export function ReviewBar({
  changes,
  onSave,
  onDiscard,
  stale,
  onLook,
}: {
  changes: Change[];
  onSave: () => Promise<Refusal[]>;
  onDiscard: () => void;
  stale: string[];
  onLook?: () => void;
}) {
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [saving, setSaving] = useState(false);
  const [looked, setLooked] = useState("");
  const shape = changes.map((c) => `${c.key}\0${c.before}\0${c.after}`).join("\n");
  const [shown, setShown] = useState(shape);
  if (shape !== shown) {
    setShown(shape);
    setRefusals([]);
  }
  const staleNow = stale.join(",");
  if (staleNow === "" && looked !== "") setLooked("");
  if (changes.length === 0) return null;

  const needsLook = stale.length > 0 && looked !== staleNow;
  const named = new Set(changes.map((c) => c.key));
  const beside = refusals.filter((r) => r.key === undefined || !named.has(r.key));
  const label = `Save ${plural(changes.length, "change")}`;

  const save = async () => {
    if (needsLook) {
      setLooked(staleNow);
      onLook?.();
      return;
    }
    setSaving(true);
    try {
      setRefusals(await onSave());
    } finally {
      setSaving(false);
    }
  };

  return (
    <section aria-label="Unsaved changes" className="sticky bottom-0 z-10 mt-6 flex flex-wrap items-start gap-x-4 gap-y-2 border-t border-neutral-700 bg-neutral-900 px-4 py-3 text-xs text-neutral-200">
      <div className="min-w-0 flex-1">
        <span className="font-medium">{plural(changes.length, "change")}</span>
        <ul className="inline">
          {changes.map((c) => {
            const refused = refusals.filter((r) => r.key === c.key);
            return (
              <li key={c.key} aria-label={c.label} className="inline">
                <span className="text-neutral-600">{" · "}</span>
                <span className={stale.includes(c.key) ? "text-amber-200" : ""}>
                  {c.label} {c.before} → {c.after}
                </span>
                {stale.includes(c.key) && <span className="ml-1.5 text-amber-300"> (changed elsewhere since you edited it)</span>}
                {refused.map((r) => (
                  <span key={r.message} role="alert" className="ml-1.5 text-red-400">
                    {r.message}
                  </span>
                ))}
              </li>
            );
          })}
        </ul>
      </div>
      <div data-beside="save" className="flex flex-wrap items-center justify-end gap-2">
        {beside.map((r) => (
          <p key={r.message} role="alert" className="text-red-400">
            {r.message}
          </p>
        ))}
        <button type="button" onClick={onDiscard} disabled={saving} className={button}>
          Discard
        </button>
        <button type="button" onClick={() => void save()} disabled={saving} className={primaryButton}>
          {needsLook ? "Look again" : label}
        </button>
      </div>
    </section>
  );
}
