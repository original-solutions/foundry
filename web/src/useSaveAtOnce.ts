import { useLayoutEffect, useRef, useState } from "react";

interface Call {
  pressed?: boolean;
  sent?: { value: boolean; seq: number };
  error?: string;
}

interface Edit {
  value: boolean;
  since: number;
  arrived: boolean;
}

interface SaveAtOnce {
  target: string;
  seq: number;
  saved: (target: string) => boolean;
  save: (target: string, value: boolean) => Promise<void>;
  unsaved: string;
}

export function useSaveAtOnce({ target, seq, saved, save, unsaved }: SaveAtOnce) {
  const [calls, setCalls] = useState<Record<string, Call>>({});
  const latest = useRef(seq);
  const edits = useRef(new Map<string, Edit>());
  useLayoutEffect(() => {
    latest.current = seq;
    for (const [of, edit] of edits.current) if (seq > edit.since && saved(of) === edit.value) edit.arrived = true;
  });
  const press = async (value: boolean) => {
    const edit: Edit = { value, since: seq, arrived: false };
    edits.current.set(target, edit);
    const put = (next: (sent: Call["sent"]) => Call) => setCalls((all) => ({ ...all, [target]: next(all[target]?.sent) }));
    const end = (next: (sent: Call["sent"]) => Call) => {
      edits.current.delete(target);
      put(next);
    };
    put((sent) => ({ sent, pressed: value }));
    try {
      await save(target, value);
      const taken = edit.arrived ? undefined : { value, seq: latest.current };
      end(() => ({ sent: taken }));
    } catch (e) {
      const error = (e instanceof Error && e.message) || unsaved;
      end((sent) => ({ sent, error }));
    }
  };
  const { pressed, sent, error }: Call = calls[target] ?? {};
  return { on: pressed ?? (sent?.seq === seq ? sent.value : saved(target)), pending: pressed !== undefined, error, press };
}
