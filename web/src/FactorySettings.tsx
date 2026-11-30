import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import type { Project, ProjectFactory } from "./api";
import { factoryKey, keepAnswer, stillKept, type KeptAnswer } from "./factory";
import { button, inlineField } from "./Modal";
import { parseLogins, sameLogins, saveProjectFactory, showLogins, type FactoryEdit } from "./projectApi";

/**
 * One project's factory setting beside its row: a switch, the project's GitHub logins in order, as
 * one text field separated by commas or spaces (the factory claims as the first the coordinator holds
 * a token for, the others standing in when it holds none for the earlier ones, and its own GitHub
 * calls go through the repo owner's GitHub App instead where the App reaches the repo; blank takes
 * the coordinator's default when turned on) with a Save logins button once the typed list differs,
 * and a pause for its claims. Each change
 * sends the whole setting, built from the daemon's answer to the last change until the settings
 * catch up over the events socket; the switch and the pause send the saved logins, and only Save
 * logins sends what is typed. A refusal
 * says why beside the row.
 */
export function ProjectFactoryControls({ project, factory }: { project: Project; factory: ProjectFactory }) {
  const client = useQueryClient();
  const [typed, setTyped] = useState<string>();
  /** The daemon's answer to the last accepted change, kept by the rule Settings → Projects keeps its answers by. */
  const [answered, setAnswered] = useState<KeptAnswer>();
  if (answered && !stillKept(answered, factory)) setAnswered(undefined);
  const held = answered?.value ?? factory;
  const shown = typed ?? showLogins(held.logins);
  const send = useMutation({
    mutationFn: ({ next }: { next: FactoryEdit; base: ProjectFactory; prior?: KeptAnswer; savingLogin: boolean; sentTyped?: string }) => saveProjectFactory(project.id, next),
    onSuccess: (answer, { base, prior, savingLogin, sentTyped }) => {
      // Typing is cleared when it is what was sent or the daemon now holds it; typing since stays.
      setTyped((t) => (t === undefined || (savingLogin && t === sentTyped) || sameLogins(parseLogins(t), answer.logins) ? undefined : t));
      // A turn-on that named no login took the coordinator's default, which an answer whose login is
      // hidden hides, so the login stays blank until the settings arrive; a change sent before then
      // names none and is refused, and the refusal shows.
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
      {/* Named on screen: its placeholder alone ("the coordinator's default") did not say what the box is for. */}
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
