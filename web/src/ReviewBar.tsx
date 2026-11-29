import { useBlocker } from "@tanstack/react-router";
import { useState } from "react";
import { plural } from "./labels";
import { button, primaryButton } from "./Modal";
import type { Change, Refusal } from "./reviewDiff";

/**
 * Asks before the page is left with changes not yet saved, whether by a link in the app or by
 * closing the tab. While `dirty` is false nothing is asked.
 */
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

/**
 * What was typed, by field (only the fields touched), and what the settings held for each edited
 * field when it was last edited or looked at, to tell that it moved since. Together, so a save
 * settles both in one step. `out`: the fields a save sent and has not heard back on. `refused`: the
 * fields a save was just refused for, still to be held against the newest saved values.
 */
interface Draft<T> {
  edits: Partial<T>;
  from: Partial<T>;
  out?: (keyof T)[];
  refused?: (keyof T)[];
}

/**
 * The draft a settings page collects for its review bar, over `now`, the newest values the page
 * has from the settings; `diff` is the page's list of what differs between two sets of them.
 * Untouched fields follow `now`. A field typed back to what `now` holds is untouched again, unless
 * its save is out: what the save makes the settings decides whether it is a change. `saved` tells
 * whether a value is what `now` holds for its field; exactly, unless the page says otherwise.
 *
 * `send` marks the fields a save sends as out and returns the call that settles it, given each
 * field that went through with the value the settings now hold for it. A field that went through
 * leaves the draft, unless it was typed into since the send: then it stays, measured from that
 * value. A refused field whose draft is the newest saved value leaves the draft, so it no longer
 * holds the review bar open; every other edit stays as typed.
 */
export function useReviewDraft<T extends object>(
  now: T,
  diff: (saved: T, draft: T) => Change[],
  saved: (key: keyof T, value: T[keyof T] | undefined) => boolean = (key, value) => value === now[key],
) {
  const [draft, setDraft] = useState<Draft<T>>({ edits: {}, from: {} });
  // Settled here, not when the refusal arrives: this render has the newest saved values.
  if (draft.refused) {
    const back = draft.refused.filter((key) => key in draft.edits && saved(key, draft.edits[key]));
    setDraft({ edits: without(draft.edits, back), from: without(draft.from, back) });
  }
  const { edits, from } = draft;
  const values: T = { ...now, ...edits };
  /** The edited fields whose saved value moved since they were edited or looked at. */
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

  /** Takes what the settings hold now as seen for every moved field, so each is marked again only if it moves again. */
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

/**
 * The bar at the foot of a settings page that collects the changes to shared settings, each as
 * old → new, until they are saved or discarded: "2 changes · Pause claims off → on · Runs at once
 * 3 → 4 · Discard · Save 2 changes". Hidden while nothing changed. Save runs `onSave` and shows
 * each refusal it answers beside its change, or beside Save when it names none. `stale` names the
 * fields that changed elsewhere since they were edited: their rows say so, and Save reads "Look
 * again" and sends nothing until it has been pressed once more. With `onLook`, which lets the page stop marking what was looked at, a field that goes stale again, or another one, asks again; without it the look holds while the same fields are stale.
 */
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
  /** Told when Look again is pressed, so the page can take the new values as seen and stop marking them. */
  onLook?: () => void;
}) {
  const [refusals, setRefusals] = useState<Refusal[]>([]);
  const [saving, setSaving] = useState(false);
  const [looked, setLooked] = useState("");
  // Refusals belong to the changes they answered: when those change, they go.
  const shape = changes.map((c) => `${c.key}\0${c.before}\0${c.after}`).join("\n");
  const [shown, setShown] = useState(shape);
  if (shape !== shown) {
    setShown(shape);
    setRefusals([]);
  }
  const staleNow = stale.join(",");
  // A look is of the fields stale then: once none is, the next one to go stale needs its own.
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
