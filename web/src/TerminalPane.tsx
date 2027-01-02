import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { FitAddon } from "@xterm/addon-fit";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal, type ILink } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { memo, useCallback, useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { agentLabel } from "./accounts";
import { SCROLLBACK_LINES } from "./generated/limits";
import { ApiError, forgetSession, MAX_FILE, sendFile, unsettleSession, type AnyRecord, type FileChange } from "./api";
import { changesQuery } from "./changesRead";
import { FindBar } from "./FindBar";
import { DropOverlay, SendingChip } from "./Handoff";
import { KeyBar } from "./KeyBar";
import { NextSteps } from "./NextSteps";
import { useFleetView } from "./FleetView";
import { holdTerminalFocus, releaseTerminalFocus } from "./panes";
import { endOf } from "./ends";
import { locate, rows, RUN_ENDED, settledSessions, settledUntil, stuckBuild, workspaceIn, type SettledRecord } from "./fleet";
import { StuckRun } from "./ResumeRun";
import { couldNot, sessionEnded, type Glyph } from "./labels";
import { LinkPeek, type Peeked } from "./LinkPeek";
import { Dialog } from "radix-ui";
import { button, dangerButton, lostFocus, Modal } from "./Modal";
import { linksIn, rowText, type Found } from "./links";
import { Backoff, socketUrl } from "./socket";
import { glyphText } from "./StateGlyph";
import { useTerminalActions } from "./TerminalMenu";
import { untilText } from "./trail";

const NOT_HERE_AFTER = 10_000;
const STEADY_AFTER = 10_000;
const FILES_FRESH = 5_000;
const NAMES_FILE = /[\w-]\.[A-Za-z0-9]{1,10}\b/;
const STILL = "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?25l";
const SCROLLS = new Set(["PageUp", "PageDown", "Home", "End"]);
const FLOW_ROW_PX = 18;
const FLOW_MAX_ROWS = 12;
const sizedByPeek = new Set<string>();

type PaneProps = {
  id: string;
  running: boolean | undefined;
  active?: boolean;
  name?: string;
  command?: boolean;
  glyph?: Glyph;
  finding?: number;
  onFindClose?: () => void;
  here?: boolean;
  workspace?: string;
  changesOf?: string;
  onFile?: (path: string) => void;
  look?: "flow";
  readOnly?: boolean;
  machine?: string;
  onEnded?: () => void;
  statusLine?: boolean;
  kept?: KeptScreen;
};

export interface KeptScreen {
  name: string;
  workspace: string;
}

export const TerminalPane = memo(function TerminalPane(props: PaneProps) {
  const { state, now } = useFleetView();
  const renaming = useTerminalActions()?.renaming?.terminal === props.id;
  const latest = useRef(props);
  useEffect(() => {
    latest.current = props;
  });
  const callbacks = useMemo(
    () => ({
      onFindClose: () => latest.current.onFindClose?.(),
      onFile: (path: string) => latest.current.onFile?.(path),
      onEnded: () => latest.current.onEnded?.(),
    }),
    [],
  );
  const settled = settledSessions(state.records, now).find((s) => s.terminal === props.id);
  const [replaced, setReplaced] = useState(false);
  const kept = replaced ? undefined : props.kept;
  if (settled?.run && (!kept || stuckBuild(state.records, state.factory, props.id))) {
    if (kept) setReplaced(true);
    return <RunEndedPane session={settled} flow={props.look === "flow"} />;
  }
  if (settled && !kept) return <SettledPane session={settled} flow={props.look === "flow"} active={props.active ?? true} />;
  return <LivePane {...props} {...callbacks} renaming={renaming} kept={kept} settled={kept && !settled?.run ? settled : undefined} />;
});

function workspaceOf(records: AnyRecord[], session: string): string | undefined {
  for (const r of records) if (r.kind === "session" && r.body.id === session) return r.body.workspace;
  return undefined;
}

const gone = (error: unknown) => error instanceof ApiError && error.status === 404;

function useResume(session: string, leaveWhenGone: boolean) {
  const navigate = useNavigate();
  const { state, machines } = useFleetView();
  const workspace = workspaceOf(state.records, session);
  const leave = () => {
    const found = workspace === undefined ? undefined : workspaceIn(machines, workspace)?.workspace;
    const next = found ? rows(found)[0]?.terminal : undefined;
    void navigate(next ? { to: "/terminals/$terminalId", params: { terminalId: next } } : { to: "/" });
  };
  const resume = useMutation({
    mutationFn: () => unsettleSession(session),
    onSuccess: (terminalId) => void navigate({ to: "/terminals/$terminalId", params: { terminalId } }),
    onError: (error) => {
      if (leaveWhenGone && gone(error)) leave();
    },
  });
  const failed = resume.isError && !(leaveWhenGone && gone(resume.error)) ? resume.error : undefined;
  return { resume, failed, leave };
}

function reasonOf(error: unknown, what = "resume"): string {
  return error instanceof ApiError ? error.message : couldNot(what, error);
}

function useForget(session: string, leave: () => void) {
  const [asking, setAsking] = useState(false);
  const sent = useRef(false);
  const forget = useMutation({
    mutationFn: () => forgetSession(session),
    onSuccess: leave,
    onError: (error) => {
      if (gone(error)) return leave();
      setAsking(false);
    },
    onSettled: () => {
      sent.current = false;
    },
  });
  const send = () => {
    if (sent.current) return;
    sent.current = true;
    forget.mutate();
  };
  const failed = forget.isError && !gone(forget.error) ? forget.error : undefined;
  return { forget, asking, setAsking, send, failed };
}

function ForgetConfirm({ name, provider, review, forget }: { name: string; provider?: string; review?: true; forget: ReturnType<typeof useForget> }) {
  const pending = forget.forget.isPending;
  return (
    <Modal
      open={forget.asking}
      onOpenChange={(open) => !pending && forget.setAsking(open)}
      title={`Forget ${name}?`}
      description={`Foundry stops listing it, and Resume can no longer open it. ${review ? "Its transcript is deleted." : `${agentLabel(provider)} keeps its transcript.`}`}
    >
      <div className="mt-4 flex justify-end gap-2">
        <Dialog.Close className={button} disabled={pending}>
          Cancel
        </Dialog.Close>
        <button type="button" onClick={forget.send} disabled={pending} className={dangerButton}>
          {pending ? "Forgetting…" : "Forget"}
        </button>
      </div>
    </Modal>
  );
}

function RunEndedPane({ session, flow }: { session: SettledRecord; flow: boolean }) {
  const { state } = useFleetView();
  const stuck = flow ? undefined : stuckBuild(state.records, state.factory, session.terminal);
  return (
    <div data-testid="terminal-pane" className={flow ? "flex flex-col bg-(--flow-term)" : "flex h-full flex-col overflow-y-auto bg-neutral-950"}>
      <div className="m-auto flex w-full max-w-md flex-col items-center gap-1 p-6 text-center">
        <h2 className={`text-base font-medium ${flow ? "text-(--flow-term-text)" : "text-neutral-100"}`}>{session.name}</h2>
        <p className={`text-sm ${flow ? "text-(--flow-term-dim)" : "text-neutral-400"}`}>{session.workspace}</p>
        {stuck && <StuckRun held={stuck} />}
        {!stuck && sessionEnded(session.state) && <p className={`text-sm ${flow ? "text-(--flow-term-dim)" : "text-neutral-300"}`}>{RUN_ENDED}</p>}
      </div>
    </div>
  );
}

function useSettledEnd(session: SettledRecord) {
  const { machines, link } = useFleetView();
  const { resume, failed, leave } = useResume(session.id, true);
  const forget = useForget(session.id, leave);
  const ended = sessionEnded(session.state);
  const until = settledUntil(session);
  const unreachable = machines.find((m) => m.id === session.owner)?.status === "offline";
  return {
    resume,
    failed,
    forget,
    unreachable,
    stuck: failed instanceof ApiError && failed.status === 409,
    text: !ended ? undefined : until === undefined ? "Ended." : `Ended. You can resume it until ${untilText(until)}.`,
    shut: !ended || unreachable || link.lostAt !== undefined || resume.isPending,
  };
}

function SettledActions({ session, end, resumeButton, bar = false }: { session: SettledRecord; end: ReturnType<typeof useSettledEnd>; resumeButton?: Ref<HTMLButtonElement>; bar?: boolean }) {
  const { resume, failed, forget, unreachable, stuck, shut } = end;
  return (
    <>
      <button
        ref={resumeButton}
        type="button"
        onClick={() => {
          forget.forget.reset();
          resume.mutate();
        }}
        disabled={shut}
        title={unreachable ? "Its machine is unreachable" : undefined}
        className={`${button} ${bar ? "" : "mt-3"} text-neutral-100 disabled:cursor-not-allowed pointer-coarse:min-h-10 pointer-coarse:px-5`}
      >
        {resume.isPending ? "Resuming…" : "Resume"}
      </button>
      {failed !== undefined && (
        <p role="alert" className={`${bar ? "min-w-0 wrap-anywhere" : "mt-2"} text-xs text-red-400`}>
          {stuck && forget.failed !== undefined ? reasonOf(forget.failed, "forget it") : reasonOf(failed)}
        </p>
      )}
      {stuck && (
        <>
          <button
            type="button"
            onClick={() => forget.setAsking(true)}
            className={`${button} ${bar ? "" : "mt-2"} text-neutral-100 pointer-coarse:min-h-10 pointer-coarse:px-5`}
          >
            Forget
          </button>
          <ForgetConfirm name={session.name} provider={session.provider} review={session.review} forget={forget} />
        </>
      )}
    </>
  );
}

function SettledPane({ session, flow, active }: { session: SettledRecord; flow: boolean; active: boolean }) {
  const end = useSettledEnd(session);
  const { shut, text } = end;
  const resumeButton = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (flow || !active || shut) return;
    const focus = () => {
      if (!touch()) resumeButton.current?.focus();
    };
    if (lostFocus()) focus();
    holdTerminalFocus(focus);
    return () => releaseTerminalFocus(focus);
  }, [flow, active, shut]);
  return (
    <div data-testid="terminal-pane" className={flow ? "flex flex-col bg-(--flow-term)" : "flex h-full flex-col bg-neutral-950"}>
      <div className="m-auto flex max-w-md flex-col items-center gap-1 p-6 text-center">
        <h2 className={`text-base font-medium ${flow ? "text-(--flow-term-text)" : "text-neutral-100"}`}>{session.name}</h2>
        <p className={`text-sm ${flow ? "text-(--flow-term-dim)" : "text-neutral-400"}`}>{session.workspace}</p>
        {text && <p className={`text-sm ${flow ? "text-(--flow-term-dim)" : "text-neutral-300"}`}>{text}</p>}
        <SettledActions session={session} end={end} resumeButton={resumeButton} />
      </div>
    </div>
  );
}

function KeptBar({ kept, flow, children }: { kept: KeptScreen; flow: boolean; children: ReactNode }) {
  return (
    <div
      data-testid="kept-bar"
      className={`flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1.5 border-t border-neutral-800 px-3 py-2 text-xs ${flow ? "text-(--flow-term-dim)" : "bg-neutral-950 text-neutral-300"}`}
    >
      {!flow && (
        <span className="flex max-w-full min-w-0 gap-2">
          <span className="truncate font-medium text-neutral-100">{kept.name}</span>
          <span className="truncate text-neutral-400">{kept.workspace}</span>
        </span>
      )}
      {children}
    </div>
  );
}

function SettledBar({ session, kept, flow }: { session: SettledRecord; kept: KeptScreen; flow: boolean }) {
  const end = useSettledEnd(session);
  return (
    <KeptBar kept={{ ...kept, name: session.name }} flow={flow}>
      {end.text && <span>{end.text}</span>}
      <SettledActions session={session} end={end} bar />
    </KeptBar>
  );
}

function ResumeBeside({ session }: { session: string }) {
  const { resume, failed } = useResume(session, false);
  return (
    <>
      {failed !== undefined && (
        <span role="alert" className="min-w-0 truncate text-red-400">
          {reasonOf(failed)}
        </span>
      )}
      <button
        type="button"
        title="Open its last conversation in a new terminal"
        onClick={() => resume.mutate()}
        disabled={resume.isPending}
        className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100 disabled:opacity-50"
      >
        {resume.isPending ? "Resuming…" : "Resume"}
      </button>
    </>
  );
}

function resumableOn(records: AnyRecord[], terminal: string, now: number): string | undefined {
  for (const r of records) {
    if (r.kind !== "session" || r.deleted || r.body.terminal !== terminal || !r.body.conversation || r.body.run) continue;
    const until = settledUntil({ state: r.body.state, since: r.body.since ?? undefined });
    if (until === undefined || until <= now) continue;
    return r.body.id;
  }
  return undefined;
}

function EndedFooter({ id, text, flow }: { id: string; text: string; flow: boolean }) {
  const actions = useTerminalActions();
  const { state, machines, now } = useFleetView();
  const resumable = resumableOn(state.records, id, now);
  const stuck = flow ? undefined : stuckBuild(state.records, state.factory, id);
  const place = locate(machines, id);
  const told = place && endOf(place.glyph) === "clear" ? place : undefined;
  return (
    <>
      <div className={statusRow(flow)}>
        <span className={`min-w-0 truncate ${told ? glyphText[told.glyph] : ""}`}>{told ? told.label : text}</span>
        {actions && (
          <button type="button" title="Remove this ended terminal and its final screen" onClick={() => actions.clear([id])} className="text-neutral-300 underline decoration-neutral-600 underline-offset-4 hover:text-neutral-100">
            Clear
          </button>
        )}
        {resumable !== undefined && <ResumeBeside session={resumable} />}
      </div>
      {stuck && (
        <div className="max-h-1/2 shrink-0 overflow-y-auto border-t border-neutral-800 bg-neutral-950 px-3 py-2">
          <StuckRun held={stuck} />
        </div>
      )}
    </>
  );
}

function statusRow(flow: boolean): string {
  return `flex items-center gap-3 border-t border-neutral-800 px-3 py-1 text-xs ${flow ? "text-amber-400" : "bg-neutral-950 text-amber-300"}`;
}

const LivePane = memo(function LivePane({
  id,
  running,
  active = true,
  name,
  command = false,
  glyph,
  finding = 0,
  onFindClose,
  here = false,
  workspace,
  changesOf,
  onFile,
  look,
  readOnly = false,
  machine,
  onEnded,
  statusLine = true,
  renaming,
  kept,
  settled,
}: PaneProps & { onFindClose: () => void; renaming: boolean; settled?: SettledRecord }) {
  const host = useRef<HTMLDivElement>(null);
  const shown = useRef<{ term: Terminal; size: () => void; send: () => void; hold: (still: boolean) => void } | null>(null);
  const flow = look === "flow";
  const still = kept !== undefined;
  const mute = readOnly || still;
  const reading = useRef(mute);
  useEffect(() => {
    reading.current = mute;
    const term = shown.current?.term;
    if (term) term.options.disableStdin = mute;
  }, [mute]);
  const runningNow = useRef(running);
  useEffect(() => {
    runningNow.current = running;
  }, [running]);
  const stillNow = useRef(still);
  useEffect(() => {
    if (stillNow.current === still) return;
    stillNow.current = still;
    shown.current?.hold(still);
  }, [still]);
  const termNow = useCallback(() => shown.current?.term, []);
  const [status, setStatus] = useState<{ text: string; ended?: true } | null>(null);
  const client = useQueryClient();
  const [peek, setPeek] = useState<Peeked | null>(null);
  const ended = useEffectEvent(() => onEnded?.());
  const socketPath = useEffectEvent((cols: number, rows: number) => `/api/terminals/${encodeURIComponent(id)}?cols=${cols}&rows=${rows}${machine ? `&machine=${encodeURIComponent(machine)}` : ""}`);
  const linking = useRef({ client, changesOf, here, onFile });
  useEffect(() => {
    linking.current = { client, changesOf, here, onFile };
  }, [client, changesOf, here, onFile]);

  useEffect(() => {
    const linkHandler = {
      activate: (event: MouseEvent, text: string) => {
        if (wants(event) && /^https?:\/\//.test(text)) openUrl(text);
      },
      hover: (event: MouseEvent, text: string) => setPeek({ x: event.clientX, y: event.clientY, url: text }),
      leave: () => setPeek(null),
    };
    const face = flow ? { fontSize: 11, ...flowFace(host.current!) } : { fontSize: 13, fontFamily: "ui-monospace, Menlo, monospace" };
    const term = new Terminal({ cursorBlink: true, ...face, ...(reading.current && { disableStdin: true }), scrollback: SCROLLBACK_LINES, allowProposedApi: true, linkHandler });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host.current!);
    try {
      const webgl = new WebglAddon();
      webgl.onContextLoss(() => webgl.dispose());
      term.loadAddon(webgl);
    } catch {
    }
    const size = flow ? () => tail(term, fit, host.current!, stillNow.current) : () => void (stillNow.current || fit.fit());
    size();

    const links = term.registerLinkProvider({
      provideLinks(y, done) {
        const { text, cells } = rowText((row) => term.buffer.active.getLine(row), y - 1);
        const made = (found: Found[], files: FileChange[]): ILink[] =>
          found.map((f) => {
            const file = files.find((c) => c.path === f.target);
            const [from, to] = [cells[f.start], cells[f.end - 1]];
            return {
              range: { start: { x: from.x + 1, y: from.y + 1 }, end: { x: to.x + 1, y: to.y + 1 } },
              text: text.slice(f.start, f.end),
              activate: (event) => {
                if (!wants(event)) return;
                setPeek(null);
                if (f.kind === "url") openUrl(f.target);
                else linking.current.onFile?.(f.target);
              },
              hover: (event) => setPeek(file ? { x: event.clientX, y: event.clientY, file } : { x: event.clientX, y: event.clientY, url: f.target }),
              leave: () => setPeek(null),
            };
          });
        const { client, changesOf, here } = linking.current;
        if (!changesOf || !here || !NAMES_FILE.test(text)) return done(made(linksIn(text, []), []));
        client.fetchQuery({ ...changesQuery(changesOf), staleTime: FILES_FRESH }).then(
          (changes) => done(made(linksIn(text, changes.files.map((f) => f.path)), changes.files)),
          () => done(made(linksIn(text, []), [])),
        );
      },
    });

    let socket: WebSocket | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stopped = false;
    const backoff = new Backoff();
    let attached = false;
    let missedSince: number | undefined;
    const encoder = new TextEncoder();
    const sendSize = () => {
      if (socket?.readyState !== WebSocket.OPEN) return;
      socket.send(JSON.stringify({ type: "resize", cols: term.cols, rows: term.rows }));
      if (flow) sizedByPeek.add(id);
    };
    const gone = () => {
      if (runningNow.current !== false) return false;
      setStatus({ text: "This terminal is no longer running" });
      return true;
    };
    const again = (wait: number) => {
      timer = setTimeout(() => !stopped && !gone() && attach(), wait);
    };
    let painted = false;

    const attach = () => {
      const ws = new WebSocket(socketUrl(socketPath(term.cols, term.rows)));
      socket = ws;
      ws.binaryType = "arraybuffer";
      let opened = false;
      let openedAt = 0;
      let first = true;
      ws.onopen = () => {
        opened = true;
        openedAt = Date.now();
        attached = true;
        setStatus(null);
        sendSize();
      };
      ws.onmessage = (event) => {
        if (typeof event.data === "string") {
          try {
            const message = JSON.parse(event.data) as { type?: string; error?: string };
            if (message.type === "error") setStatus({ text: message.error ?? "error" });
          } catch {
          }
          return;
        }
        if (first) {
          if (stillNow.current && painted) return;
          term.reset();
          first = false;
          painted = true;
        }
        if (flow) term.write(new Uint8Array(event.data as ArrayBuffer), size);
        else term.write(new Uint8Array(event.data as ArrayBuffer));
      };
      ws.onclose = (event) => {
        if (stopped || stillNow.current) return;
        if (opened && event.code === 1000) {
          setStatus({ text: "Ended", ended: true });
          return ended();
        }
        if (opened && event.code === 1011) {
          setStatus({ text: event.reason || "The terminal ended with an error" });
          return ended();
        }
        if (opened && Date.now() - openedAt >= STEADY_AFTER) backoff.reset();
        missedSince ??= Date.now();
        if (attached) setStatus({ text: "Disconnected; reconnecting" });
        else if (Date.now() - missedSince < NOT_HERE_AFTER) setStatus({ text: "Not attached yet; trying again" });
        else setStatus({ text: "This terminal is not available here; trying again" });
        again(backoff.next());
      };
    };

    const hold = (still: boolean) => {
      clearTimeout(timer);
      if (!still) {
        term.attachCustomKeyEventHandler(() => true);
        term.attachCustomWheelEventHandler(() => true);
        size();
        if (runningNow.current !== false && socket?.readyState !== WebSocket.OPEN) attach();
        return;
      }
      if (socket?.readyState === WebSocket.CONNECTING) socket.close();
      term.write(STILL);
      term.attachCustomKeyEventHandler((event) => event.shiftKey && SCROLLS.has(event.key));
      term.attachCustomWheelEventHandler(() => term.buffer.active.type === "normal");
      const frame = host.current?.parentElement;
      if (frame && !flow) frame.scrollTop = frame.scrollHeight;
    };
    shown.current = { term, size, send: sendSize, hold };

    const typed = term.onData((data) => {
      if (reading.current) return;
      if (socket?.readyState === WebSocket.OPEN) socket.send(encoder.encode(data));
    });
    const resized = term.onResize(sendSize);
    const observer = new ResizeObserver(size);
    observer.observe(host.current!);
    if (!stillNow.current) attach();

    return () => {
      stopped = true;
      clearTimeout(timer);
      observer.disconnect();
      typed.dispose();
      resized.dispose();
      links.dispose();
      setPeek(null);
      socket?.close();
      term.dispose();
      shown.current = null;
      setStatus(null);
    };
  }, [id, flow]);

  const [dragging, setDragging] = useState<number | null>(null);
  const [sending, setSending] = useState<string[] | null>(null);
  const [trouble, setTrouble] = useState<string | null>(null);
  const refusal = !here ? "Files go only to terminals on this machine" : still || running === false ? "This terminal is no longer running" : readOnly ? "This terminal is read-only while the gate runs" : null;
  const hand = async (files: File[]) => {
    if (files.length === 0 || refusal) return;
    const big = files.find((f) => f.size > MAX_FILE);
    if (big) return setTrouble(`${big.name} is over ${MAX_FILE >> 20} MB; nothing was sent`);
    setTrouble(null);
    setSending(files.map((f) => f.name));
    const paths: string[] = [];
    try {
      for (const file of files) {
        try {
          paths.push(await sendFile(id, file));
        } catch (e) {
          return setTrouble(`Could not send ${file.name}: ${e instanceof Error ? e.message : String(e)}`);
        }
      }
    } finally {
      setSending(null);
    }
    const term = shown.current?.term;
    if (!term) return;
    term.paste(`${paths.join(" ")} `);
    if (!touch() && !flow) term.focus();
  };
  const say = (text: string) => {
    shown.current?.term.paste(text);
    shown.current?.term.input("\r", true);
  };
  const withFiles = (types: readonly string[] | DOMStringList | undefined) => !!types && Array.from(types).includes("Files");

  const takeKeyboard = useEffectEvent(() => {
    if (!renaming && !touch() && !flow) shown.current?.term.focus();
  });
  useEffect(() => {
    if (!active || !shown.current) return;
    shown.current.size();
    if (!flow && sizedByPeek.delete(id)) shown.current.send();
    takeKeyboard();
  }, [active, id, flow]);

  useEffect(() => {
    if (!active || flow) return;
    const focus = () => {
      if (!touch()) shown.current?.term.focus();
    };
    holdTerminalFocus(focus);
    return () => releaseTerminalFocus(focus);
  }, [active, flow]);

  const wasRenaming = useRef(false);
  useEffect(() => {
    if (renaming) {
      wasRenaming.current = true;
      return;
    }
    if (!wasRenaming.current) return;
    wasRenaming.current = false;
    if (active && lostFocus() && !touch() && !flow) shown.current?.term.focus();
  }, [renaming, active, flow]);

  return (
    <div
      data-testid="terminal-pane"
      className={flow ? "flex flex-col bg-(--flow-term)" : "flex h-full flex-col bg-black"}
      onDragEnter={(e) => {
        if (!withFiles(e.dataTransfer?.types)) return;
        e.preventDefault();
        setDragging(Array.from(e.dataTransfer.items ?? []).filter((i) => i.kind === "file").length || 1);
      }}
      onDragOver={(e) => {
        if (!withFiles(e.dataTransfer?.types)) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = refusal ? "none" : "copy";
        setDragging((n) => n ?? 1);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(null);
      }}
      onDrop={(e) => {
        if (!withFiles(e.dataTransfer?.types)) return;
        e.preventDefault();
        setDragging(null);
        void hand(Array.from(e.dataTransfer.files));
      }}
      onPasteCapture={(e) => {
        const files = Array.from(e.clipboardData?.files ?? []);
        if (files.length === 0 || refusal) return;
        e.preventDefault();
        e.stopPropagation();
        void hand(files);
      }}
    >
      <div className={flow ? "relative px-3 py-2.5" : `relative min-h-0 flex-1 p-2 ${still ? "overflow-auto" : ""}`}>
        <div ref={host} className={flow ? "overflow-hidden" : "h-full"} />
        {finding > 0 && <FindBar key={id} term={termNow} name={name ?? "terminal"} ask={finding} onClose={onFindClose} />}
        {dragging !== null && <DropOverlay name={name ?? "terminal"} count={dragging} refusal={refusal} />}
        {sending && <SendingChip names={sending} />}
        {peek && <LinkPeek peek={peek} />}
      </div>
      {running !== false && !still && !flow && (
        <KeyBar
          name={name ?? "terminal"}
          command={command}
          glyph={glyph ?? "ready"}
          modes={() => shown.current?.term.modes ?? { applicationCursorKeysMode: false }}
          onKey={(data) => shown.current?.term.input(data, true)}
          onMessage={say}
          onFiles={here ? (files) => void hand(files) : undefined}
          lead={workspace && here && glyph === "ready" ? <NextSteps workspace={workspace} name={name ?? "terminal"} send={say} look="keys" /> : undefined}
        />
      )}
      {trouble && (
        <div className={`flex items-center gap-2 border-t border-neutral-800 px-3 py-1 text-xs ${flow ? "text-amber-400" : "bg-neutral-950 text-amber-300"}`}>
          <span className="min-w-0 flex-1 truncate">{trouble}</span>
          <button type="button" aria-label="Dismiss" onClick={() => setTrouble(null)} className="text-neutral-500 hover:text-neutral-200">
            ×
          </button>
        </div>
      )}
      {status && !status.ended && !still && (
        <div className={statusRow(flow)}>
          <span className="min-w-0 truncate">{status.text}</span>
        </div>
      )}
      {status?.ended && statusLine && !still && <EndedFooter id={id} text={status.text} flow={flow} />}
      {kept && (settled ? <SettledBar session={settled} kept={kept} flow={flow} /> : <KeptBar kept={kept} flow={flow}>Ended.</KeptBar>)}
    </div>
  );
});

function wants(event: MouseEvent): boolean {
  return event.metaKey || event.ctrlKey || touch();
}

function openUrl(url: string) {
  window.open(url, "_blank", "noopener,noreferrer");
}

function touch(): boolean {
  return typeof matchMedia === "function" && matchMedia("(pointer: coarse)").matches;
}

function rowHeight(term: Terminal) {
  const char = (term as unknown as { _core?: { _charSizeService?: { height?: number } } })._core?._charSizeService?.height ?? 0;
  if (char <= 0) return;
  const lineHeight = Math.ceil(((FLOW_ROW_PX + 0.001) / char) * 1000) / 1000;
  if (term.options.lineHeight !== lineHeight) term.options.lineHeight = lineHeight;
}

function flowFace(box: HTMLElement) {
  const css = getComputedStyle(box);
  const token = (name: string) => css.getPropertyValue(name).trim();
  return { fontFamily: token("--font-flow-mono"), theme: { foreground: token("--flow-term-text"), background: token("--flow-term") } };
}

function tail(term: Terminal, fit: FitAddon, box: HTMLElement, still: boolean) {
  rowHeight(term);
  const cols = fit.proposeDimensions()?.cols ?? term.cols;
  if (!still && (cols !== term.cols || term.rows !== FLOW_MAX_ROWS)) term.resize(cols, FLOW_MAX_ROWS);
  box.style.height = `${written(term) * FLOW_ROW_PX}px`;
}

function written(term: Terminal): number {
  const buffer = term.buffer.active;
  for (let y = buffer.length - 1; y >= buffer.baseY; y--) {
    if (buffer.getLine(y)?.translateToString(true).trim()) return Math.min(y - buffer.baseY + 1, FLOW_MAX_ROWS);
  }
  return 1;
}
