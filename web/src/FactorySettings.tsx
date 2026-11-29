import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import type { Project, ProjectFactory } from "./api";
import { factoryKey, keepAnswer, stillKept, type KeptAnswer } from "./factory";
import { button, inlineField } from "./Modal";
import { saveProjectFactory } from "./projectApi";

/**
 * One project's factory setting beside its row: a switch, the GitHub login it acts as (blank takes
 * the coordinator's default when turned on) with a Save login button once the typed login
 * differs, and a pause for its claims. Each change sends the whole setting, built from the
 * daemon's answer to the last change until the settings catch up over the events socket; the
 * switch and the pause send the saved login, and only Save login sends what is typed. A refusal
 * says why beside the row.
 */
export function ProjectFactoryControls({ project, factory }: { project: Project; factory: ProjectFactory }) {
  const client = useQueryClient();
  const [typed, setTyped] = useState<string>();
  /** The daemon's answer to the last accepted change, kept by the rule Settings → Projects keeps its answers by. */
  const [answered, setAnswered] = useState<KeptAnswer>();
  const props = useRef(factory);
  useEffect(() => {
    props.current = factory;
  }, [factory]);
  if (answered && !stillKept(answered, factory)) setAnswered(undefined);
  const held = answered?.value ?? factory;
  const shown = typed ?? held.login;
  const send = useMutation({
    mutationFn: ({ next }: { next: ProjectFactory; base: ProjectFactory; savingLogin: boolean; sentTyped?: string }) => saveProjectFactory(project.id, next),
    onSuccess: (answer, { base, savingLogin, sentTyped }) => {
      // Typing is cleared when it is what was sent or the daemon now holds it; typing since stays.
      setTyped((t) => (t === undefined || (savingLogin && t === sentTyped) || t.trim() === answer.login ? undefined : t));
      // A turn-on that named no login took the coordinator's default, which an answer whose login is
      // hidden hides, so the login stays blank until the settings arrive; a change sent before then
      // names none and is refused, and the refusal shows.
      setAnswered((prev) => keepAnswer(prev, answer, [base, props.current]));
      return client.invalidateQueries({ queryKey: factoryKey });
    },
  });
  const change = (edit: Partial<ProjectFactory>, savingLogin = false) => {
    send.mutate({ next: { on: held.on, paused: held.paused, login: held.login, ...edit }, base: factory, savingLogin, sentTyped: typed });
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
