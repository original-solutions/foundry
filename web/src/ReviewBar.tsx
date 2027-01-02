import { useBlocker } from "@tanstack/react-router";
import { useEffect, useId, useRef, useState } from "react";
import { plural } from "./labels";
import { button, primaryButton } from "./Modal";
import type { Change, Refusal } from "./reviewDiff";
import type { Access } from "./settingAccess";

export function useLeaveGuard(dirty: boolean) {
  useBlocker({
    shouldBlockFn: ({ current, next }) => current.pathname !== next.pathname && !window.confirm("You have unsaved changes. Leave and lose them?"),
    disabled: !dirty,
    enableBeforeUnload: dirty,
  });
}

export function useUnsaved(changes: readonly Change[], isStale: (key: string) => boolean): string[] {
  useLeaveGuard(changes.length > 0);
  return changes.map((c) => c.key).filter(isStale);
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

interface Submission<T, A> {
  request: () => Promise<A>;
  read: (answer: A) => T;
  onSaved?: (answer: A) => void;
  refusedKey: (e: unknown) => string | undefined;
  unsaved: string;
}

export function useWholeFormDraft<T extends object>(...args: Parameters<typeof useReviewDraft<T>>) {
  const { send, ...draft } = useReviewDraft<T>(...args);
  const [refusals, setRefusals] = useState<Refusal[]>([]);

  const discard = () => {
    draft.discard();
    setRefusals([]);
  };

  const submit = async <A,>({ request, read, onSaved, refusedKey, unsaved }: Submission<T, A>): Promise<Refusal[]> => {
    const sent = Object.keys(draft.edits) as (keyof T)[];
    const settle = send(sent);
    try {
      const answer = await request();
      const landed = read(answer);
      settle(Object.fromEntries(sent.map((key) => [key, landed[key]])) as Partial<T>);
      onSaved?.(answer);
      setRefusals([]);
      return [];
    } catch (e) {
      settle({});
      const found = [{ key: refusedKey(e), message: e instanceof Error ? e.message : unsaved }];
      setRefusals(found);
      return found;
    }
  };

  return { ...draft, discard, refusals, setRefusals, submit };
}

export function ReviewBar({
  changes,
  onSave,
  onDiscard,
  stale,
  onLook,
  access,
}: {
  changes: Change[];
  onSave: () => Promise<Refusal[]>;
  onDiscard: () => void;
  stale: string[];
  onLook?: () => void;
  access?: Access;
}) {
  const why = useId();
  const [answered, setAnswered] = useState<{ refusals: Refusal[]; shape?: string }>({ refusals: [] });
  const { refusals } = answered;
  const [saving, setSaving] = useState(false);
  const [looked, setLooked] = useState("");
  const shape = changes.map((c) => `${c.key}\0${c.before}\0${c.after}`).join("\n");
  if (refusals.length > 0 && answered.shape !== shape) setAnswered({ refusals: answered.shape === undefined ? refusals : [], shape });
  const staleNow = stale.join(",");
  if (staleNow === "" && looked !== "") setLooked("");
  const [ended, setEnded] = useState("");
  const rest = useRef<HTMLParagraphElement>(null);
  const saveButton = useRef<HTMLButtonElement>(null);
  const discardButton = useRef<HTMLButtonElement>(null);
  const empty = changes.length === 0;
  if (!empty && !saving && ended !== "") setEnded("");
  const tried = useRef(false);
  useEffect(() => {
    if (saving) tried.current = true;
    if (saving || document.activeElement !== document.body) return;
    if (empty) rest.current?.focus();
    else if (tried.current) (saveButton.current?.disabled ? discardButton : saveButton).current?.focus();
    tried.current = false;
  }, [empty, saving, ended]);
  if (empty)
    return ended === "" ? null : (
      <p ref={rest} tabIndex={-1} role="status" className="sr-only">
        {ended}
      </p>
    );

  const needsLook = stale.length > 0 && looked !== staleNow;
  const named = new Set(changes.map((c) => c.key));
  const beside = refusals.filter((r) => r.key === undefined || !named.has(r.key));
  const label = `Save ${plural(changes.length, "change")}`;
  const locked = access && !access.editable ? access.reason : undefined;

  const save = async () => {
    if (needsLook) {
      setLooked(staleNow);
      onLook?.();
      return;
    }
    setSaving(true);
    setEnded("Changes saved.");
    try {
      setAnswered({ refusals: await onSave() });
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
                  {c.label} {c.before || "empty"} → {c.after || "empty"}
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
        {locked && (
          <p id={why} className="text-neutral-400">
            {locked}
          </p>
        )}
        <button
          ref={discardButton}
          type="button"
          onClick={() => {
            setEnded("Changes discarded.");
            onDiscard();
          }}
          disabled={saving}
          className={button}
        >
          Discard
        </button>
        <button ref={saveButton} type="button" onClick={() => void save()} disabled={saving || (locked !== undefined && !needsLook)} aria-describedby={locked && why} className={primaryButton}>
          {needsLook ? "Look again" : label}
        </button>
      </div>
    </section>
  );
}
