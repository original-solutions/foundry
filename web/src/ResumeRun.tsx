import { useMutation, useMutationState, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useEffect, useId, useRef, useState } from "react";
import { type HeldUp, resumeRun } from "./api";
import { RETRY_SENT, retryable, retryItem, runOfItem } from "./attention/attention";
import { heldCard } from "./cards";
import { useFleetView } from "./FleetView";
import { buildRecorded, canResume } from "./fleet";
import { flowAttentionKey, useAllAttention } from "./flow/attention";
import { questionOf } from "./flow/DecisionPart";
import { type Forget, keepRefused, refused, useForgetRefused } from "./flow/forgetRefused";
import { look as flowButton } from "./flow/look";
import { keepPeekDraft, peekDraft, usePeekDraft } from "./flow/peekDraft";
import { button, fieldLook, lostFocus } from "./Modal";

const ASKED = "Resume asked. The factory takes it up on its next pass.";
const STARTING = "Resume is starting. The run goes back to building once its session is up.";

const boxKept: Forget = (m) => peekDraft(String(m.options.mutationKey?.[1])).resuming === true;

const refusedUnkept: Forget = (m) => refused(m) && !boxKept(m);

type Look = "flow" | "page";

interface Ask {
  message: string;
  seen: string;
}

const LOOKS = {
  flow: {
    panel: "gap-1.5",
    label: "text-(--flow-muted)",
    box: "border border-(--flow-border) bg-(--flow-bg) leading-[17px] text-(--flow-text) placeholder:text-(--flow-dim) outline-none focus:border-(--flow-muted)",
    act: `${flowButton(false)} disabled:opacity-60`,
    error: "text-(--flow-err)",
    said: "text-(--flow-muted)",
  },
  page: {
    panel: "w-full gap-2 text-left",
    label: "text-neutral-400",
    box: fieldLook,
    act: `${button} text-neutral-100 disabled:cursor-not-allowed pointer-coarse:min-h-10 pointer-coarse:px-5`,
    error: "text-red-400",
    said: "text-neutral-400",
  },
} as const;

function useResumeBox(run: string, inPeek: boolean) {
  const [open, setOpen] = useState(false);
  const [message, setMessage] = useState("");
  const draft = usePeekDraft(run);
  if (!inPeek) return { open, setOpen, message, setMessage };
  return {
    open: draft.resuming === true,
    setOpen: (resuming: boolean) => keepPeekDraft(run, { resuming }),
    message: draft.resumeMessage ?? "",
    setMessage: (resumeMessage: string) => keepPeekDraft(run, { resumeMessage }),
  };
}

export function useRunResume(held: HeldUp | undefined, recorded: boolean, inPeek = false) {
  const client = useQueryClient();
  const run = held?.run ?? "";
  const mutationKey = ["run-resume", run];
  const seen = `${held?.resume?.version ?? ""} ${held?.reason ?? ""}`;
  const { open, setOpen, message, setMessage } = useResumeBox(run, inPeek);
  const [pressed, setPressed] = useState(false);
  const panel = useId();
  const opener = useId();
  useForgetRefused(mutationKey, refusedUnkept);
  const { mutate } = useMutation({
    mutationKey,
    mutationFn: ({ message }: Ask) => resumeRun(run, message),
    onMutate: () => dropRefusal(),
    onSuccess: () => {
      setOpen(false);
      setMessage("");
      keepPeekDraft(run, { resuming: undefined, resumeMessage: undefined });
    },
    onError: () => keepRefused(client, mutationKey, boxKept),
  });
  const last = useMutationState({ filters: { mutationKey, exact: true }, select: (m) => ({ status: m.state.status, error: m.state.error, seen: (m.state.variables as Ask | undefined)?.seen }) }).at(-1);
  const starting = held?.resume?.state === "starting";
  const pending = last?.status === "pending";
  const asked = !starting && last?.status === "success" && last.seen === seen;
  const error = !starting && last?.status === "error" && last.seen === seen ? last.error : null;
  const offered = held !== undefined && recorded && canResume(held);
  const shown = offered && open && !starting && !asked;
  if (starting && open && !inPeek) setOpen(false);

  useEffect(() => {
    if (starting && inPeek) keepPeekDraft(run, { resuming: undefined });
  }, [starting, inPeek, run]);

  useEffect(() => {
    const cache = client.getMutationCache();
    for (const m of cache.findAll({ mutationKey: ["run-resume", run], exact: true })) {
      if (m.state.status !== "pending" && (m.state.variables as Ask | undefined)?.seen !== seen) cache.remove(m);
    }
  }, [client, run, seen, last?.status]);

  const dropRefusal = () => {
    const cache = client.getMutationCache();
    for (const m of cache.findAll({ mutationKey, exact: true, predicate: refused })) cache.remove(m);
  };

  return {
    offered,
    open: shown,
    panel,
    opener,
    message,
    setMessage,
    pending,
    disabled: pending || starting || asked,
    error,
    asked,
    status: asked ? ASKED : starting ? STARTING : null,
    label: pending || starting ? "Resuming…" : "Resume",
    pressed,
    toggle: () => {
      setPressed(true);
      setOpen(!open);
    },
    cancel: () => {
      dropRefusal();
      setOpen(false);
      if (inPeek) setMessage("");
      document.getElementById(opener)?.focus();
    },
    send: () => {
      if (client.isMutating({ mutationKey, exact: true }) === 0) mutate({ message, seen });
    },
  };
}

type RunResume = ReturnType<typeof useRunResume>;

export function ResumeButton({ resume, className }: { resume: RunResume; className: string }) {
  if (!resume.offered) return null;
  return (
    <button
      id={resume.opener}
      type="button"
      data-testid="resume-run"
      disabled={resume.disabled}
      aria-busy={resume.pending || undefined}
      aria-expanded={resume.open}
      aria-controls={resume.open ? resume.panel : undefined}
      onClick={resume.toggle}
      className={`${className} disabled:opacity-60`}
    >
      {resume.label}
    </button>
  );
}

export function ResumePanel({ resume, look }: { resume: RunResume; look: Look }) {
  const looks = LOOKS[look];
  const box = useRef<HTMLTextAreaElement>(null);
  const said = useRef<HTMLParagraphElement>(null);
  const { asked, error } = resume;
  useEffect(() => {
    if (!lostFocus()) return;
    if (error) box.current?.focus();
    if (asked) said.current?.focus();
  }, [asked, error]);
  if (!resume.offered || (!resume.open && !resume.error && !resume.status)) return null;
  return (
    <div className={`flex flex-col ${looks.panel}`}>
      {resume.open && (
        <form
          id={resume.panel}
          className="flex flex-col gap-1.5"
          onSubmit={(event) => {
            event.preventDefault();
            resume.send();
          }}
        >
          <label className={`flex flex-col gap-1 text-xs ${looks.label}`}>
            Message for the resumed session
            <textarea
              ref={box}
              autoFocus={resume.pressed}
              rows={3}
              value={resume.message}
              readOnly={resume.pending}
              placeholder="Optional"
              onChange={(event) => resume.setMessage(event.target.value)}
              className={`w-full resize-y rounded-md px-2.5 py-2 text-xs max-md:text-base ${looks.box}`}
            />
          </label>
          <div className="flex flex-wrap gap-1.5 max-md:gap-2">
            <button type="submit" disabled={resume.pending} className={looks.act}>
              Resume now
            </button>
            <button type="button" disabled={resume.pending} onClick={resume.cancel} className={looks.act}>
              Cancel
            </button>
          </div>
        </form>
      )}
      {resume.error && (
        <p role="alert" className={`text-xs break-words ${looks.error}`}>
          {resume.error.message}
        </p>
      )}
      {resume.status && (
        <p ref={said} tabIndex={-1} role="status" className={`text-xs outline-none ${looks.said}`}>
          {resume.status}
        </p>
      )}
    </div>
  );
}

export function StuckRun({ held }: { held: HeldUp }) {
  const client = useQueryClient();
  const { state } = useFleetView();
  const resume = useRunResume(held, buildRecorded(state.records, held.run));
  const item = useAllAttention()?.find((i) => retryable(i) && runOfItem(i) === held.run);
  const asked = questionOf(held);
  const dismissed = state.settings.dismissed?.includes(heldCard(held)) === true;
  const retry = useMutation({
    mutationFn: (id: string) => retryItem(id),
    onSettled: () => client.invalidateQueries({ queryKey: flowAttentionKey }),
  });
  return (
    <div className="flex w-full flex-col items-center gap-2">
      <p className="max-w-full text-sm break-words whitespace-pre-line text-neutral-300">{held.reason}</p>
      {asked && (
        <p className="max-w-full text-sm break-words text-neutral-300">
          {`The Director asks a question. ${dismissed ? "The run's card is dismissed: restore it in Need you on the " : "Answer it on the run's card on the "}`}
          <Link to="/" search={dismissed ? {} : { card: held.run }} className="text-sky-300 hover:underline">
            Flow board
          </Link>
          {dismissed ? " to answer it there, or answer on the " : ", or on the "}
          <a href={asked.pr_url} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
            pull request
          </a>
          .
        </p>
      )}
      <div data-run-actions className="flex flex-wrap justify-center gap-2">
        {item && !asked && (
          <button type="button" disabled={retry.isPending || retry.isSuccess} aria-busy={retry.isPending || undefined} onClick={() => retry.mutate(item.id)} className={LOOKS.page.act}>
            {retry.isSuccess ? "Retried" : retry.isPending ? "Retrying…" : "Retry"}
          </button>
        )}
        <ResumeButton resume={resume} className={LOOKS.page.act} />
      </div>
      {retry.error && (
        <p role="alert" className="text-xs text-red-400">
          {retry.error.message}
        </p>
      )}
      {retry.isSuccess && (
        <p role="status" className="text-xs text-neutral-400">
          {RETRY_SENT}
        </p>
      )}
      <ResumePanel resume={resume} look="page" />
    </div>
  );
}
