import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { HIDDEN, setProjectFactory, type Project, type ProjectFactory } from "./api";
import { factoryKey } from "./factory";
import { button, inlineField } from "./Modal";

/** A project's factory setting as a key that does not depend on the order of a JSON object's fields. */
const keyOf = (f: ProjectFactory) => `${f.on}|${f.paused}|${f.login}`;

/**
 * One project's factory setting beside its row: a switch, the GitHub login it acts as (blank takes
 * the coordinator's default when turned on) with a Save login button once the typed login
 * differs, and a pause for its claims. Each change sends the whole setting, built from the
 * daemon's answer to the last change until the settings catch up over the events socket; the
 * switch and the pause send the saved login, and only Save login sends what is typed. A refusal
 * says why beside the row.
 */
// Settings → Projects saves the same setting through its review bar with its own rules; #459 gives both one save path.
export function ProjectFactoryControls({ project, factory }: { project: Project; factory: ProjectFactory }) {
  const client = useQueryClient();
  const [typed, setTyped] = useState<string>();
  /**
   * The daemon's answer to the last accepted change, and the keys of every setting the props may
   * pass through on their way to it: what they held when each change was sent or answered, and the
   * answers before. It is dropped once the props hold the answer, or a setting not among those.
   */
  const [answered, setAnswered] = useState<{ value: ProjectFactory; seen: string[] }>();
  const key = keyOf(factory);
  const props = useRef(key);
  useEffect(() => {
    props.current = key;
  }, [key]);
  if (answered && (key === keyOf(answered.value) || !answered.seen.includes(key))) setAnswered(undefined);
  const held = answered?.value ?? factory;
  const shown = typed ?? held.login;
  const send = useMutation({
    mutationFn: ({ next }: { next: { on: boolean; paused: boolean; login: string | null }; base: string; savingLogin: boolean; sentTyped?: string }) => setProjectFactory(project.id, next),
    onSuccess: (answer, { next, base, savingLogin, sentTyped }) => {
      // Typing is cleared when it is what was sent or the daemon now holds it; typing since stays.
      setTyped((t) => (t === undefined || (savingLogin && t === sentTyped) || t.trim() === answer.login ? undefined : t));
      // The daemon hides only strings when its secret store cannot be read: the switch and pause it
      // answers are what it holds, and the login is the one sent. A turn-on that named no login took
      // the coordinator's default, which the answer hides, so the login stays blank until the
      // settings arrive; a change sent before then names none and is refused, and the refusal shows.
      const value = answer.login === HIDDEN ? { ...answer, login: next.login ?? "" } : answer;
      setAnswered((prev) => ({ value, seen: [...new Set([...(prev?.seen ?? []), base, props.current, ...(prev ? [keyOf(prev.value)] : [])])] }));
      return client.invalidateQueries({ queryKey: factoryKey });
    },
  });
  const change = (edit: Partial<ProjectFactory>, savingLogin = false) => {
    const next = { on: held.on, paused: held.paused, login: held.login, ...edit };
    send.mutate({ next: { on: next.on, paused: next.paused, login: next.login.trim() === "" ? null : next.login.trim() }, base: key, savingLogin, sentTyped: typed });
  };

  return (
    <div className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-2 text-xs text-neutral-300">
      <button
        type="button"
        role="switch"
        aria-checked={held.on}
        aria-label={`Factory for ${project.name}`}
        disabled={send.isPending}
        onClick={() => change({ on: !held.on })}
        className={`${button} ${held.on ? "border-emerald-400/50 text-emerald-200" : ""}`}
      >
        {held.on ? "Factory on" : "Factory off"}
      </button>
      <input
        aria-label={`GitHub login for ${project.name}`}
        autoComplete="off"
        spellCheck={false}
        placeholder="the coordinator's default"
        value={shown}
        onChange={(e) => setTyped(e.target.value)}
        className={`w-44 ${inlineField}`}
      />
      {typed !== undefined && typed.trim() !== held.login && (
        <button type="button" disabled={send.isPending} onClick={() => change({ login: typed }, true)} className={button}>
          Save login
        </button>
      )}
      <label className="flex items-center gap-1.5">
        <input type="checkbox" aria-label={`Pause claims for ${project.name}`} checked={held.paused} disabled={send.isPending} onChange={(e) => change({ paused: e.target.checked })} />
        Pause claims
      </label>
      {send.isError && (
        <p role="alert" className="basis-full text-red-400">
          {send.error.message}
        </p>
      )}
    </div>
  );
}
