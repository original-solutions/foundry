import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { Project, ProjectFactory } from "./api";
import { factoryKey, keepAnswer, stillKept, type KeptAnswer } from "./factory";
import { button, inlineField } from "./Modal";
import { parseLogins, sameLogins, saveProjectFactory, showLogins, type FactoryEdit } from "./projectApi";

export function ProjectFactoryControls({ project, factory }: { project: Project; factory: ProjectFactory }) {
  const client = useQueryClient();
  const [typed, setTyped] = useState<string>();
  const [answered, setAnswered] = useState<KeptAnswer>();
  if (answered && !stillKept(answered, factory)) setAnswered(undefined);
  const held = answered?.value ?? factory;
  const shown = typed ?? showLogins(held.logins);
  const send = useMutation({
    mutationFn: ({ next }: { next: FactoryEdit; base: ProjectFactory; prior?: KeptAnswer; savingLogin: boolean; sentTyped?: string }) => saveProjectFactory(project.id, next, undefined, factory.priority, factory.arbiter),
    onSuccess: (answer, { base, prior, savingLogin, sentTyped }) => {
      setTyped((t) => (t === undefined || (savingLogin && t === sentTyped) || sameLogins(parseLogins(t), answer.logins) ? undefined : t));
      setAnswered(keepAnswer(prior, answer, base));
      return client.invalidateQueries({ queryKey: factoryKey });
    },
  });
  const change = (edit: Partial<FactoryEdit>, savingLogin = false) => {
    send.mutate({ next: { on: held.on, paused: held.paused, logins: held.logins, ...edit }, base: factory, prior: answered, savingLogin, sentTyped: typed });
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
      <label className="flex items-center gap-1.5">
        GitHub logins
        <input
          aria-label={`GitHub logins for ${project.name}`}
          autoComplete="off"
          spellCheck={false}
          placeholder="the coordinator's default"
          value={shown}
          onChange={(e) => setTyped(e.target.value)}
          className={`w-56 ${inlineField}`}
        />
      </label>
      {typed !== undefined && !sameLogins(parseLogins(typed), held.logins) && (
        <button type="button" disabled={send.isPending} onClick={() => change({ logins: parseLogins(typed) }, true)} className={button}>
          Save logins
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
