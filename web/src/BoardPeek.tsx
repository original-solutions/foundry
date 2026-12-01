import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { createContext, useContext, useEffect, useRef, type MouseEvent } from "react";
import { machineQuery } from "./api";
import { locate, type MachineView } from "./fleet";
import { button } from "./Modal";
import { TerminalPreview } from "./Peek";

export const BoardPeeking = createContext<{ peeked?: string; peek: (terminal: string) => void } | undefined>(undefined);

export const usePeeking = () => useContext(BoardPeeking);

export function peekOnClick(peeking: ReturnType<typeof usePeeking>, terminal: string) {
  if (!peeking) return undefined;
  return (event: MouseEvent) => {
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    peeking.peek(terminal);
  };
}

export const PEEKS = { "data-peeks": "" } as const;

export function BoardPeek({ terminal, machines, onClose }: { terminal: string; machines: MachineView[]; onClose: () => void }) {
  const { data: here } = useQuery(machineQuery);
  const panel = useRef<HTMLElement>(null);
  const found = locate(machines, terminal);
  const opener = useRef<Element | null>(null);
  const shown = found !== undefined;
  useEffect(() => {
    if (!shown) return;
    opener.current = document.activeElement;
    panel.current?.querySelector<HTMLElement>("a[href], button")?.focus();
  }, [terminal, shown]);
  useEffect(
    () => () => {
      const back = opener.current;
      const lost = document.activeElement === null || document.activeElement === document.body;
      if (lost && back instanceof HTMLElement && back.isConnected) back.focus();
    },
    [],
  );
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    const onPress = (event: PointerEvent) => {
      const target = event.target as Element | null;
      if (panel.current?.contains(target) || target?.closest?.("[data-peeks]")) return;
      onClose();
    };
    window.addEventListener("keydown", onKey);
    document.addEventListener("pointerdown", onPress);
    return () => {
      window.removeEventListener("keydown", onKey);
      document.removeEventListener("pointerdown", onPress);
    };
  }, [onClose]);
  if (!found) return null;
  return (
    <aside
      ref={panel}
      aria-label={`Peek at ${found.name} in ${found.workspace.name}`}
      className="absolute inset-y-0 right-0 z-30 flex w-full flex-col border-l border-neutral-800 bg-neutral-950 shadow-2xl shadow-black/60 md:w-[26rem]"
    >
      <div className="flex items-center gap-2 border-b border-neutral-800 px-4 py-2.5">
        <Link
          to="/terminals/$terminalId"
          params={{ terminalId: terminal }}
          className={`${button} font-medium text-neutral-100`}
        >
          Open terminal
        </Link>
        <span className="min-w-0 flex-1" />
        <button type="button" aria-label="Close peek" title="Close (Esc)" onClick={onClose} className="grid size-7 place-items-center rounded-md text-neutral-400 hover:bg-neutral-800 hover:text-neutral-100">
          <svg viewBox="0 0 16 16" className="size-4" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" aria-hidden="true">
            <path d="M4 4l8 8M12 4l-8 8" />
          </svg>
        </button>
      </div>
      <div className="flex min-h-0 flex-1 flex-col gap-3.5 overflow-y-auto p-4">
        <TerminalPreview terminal={terminal} machines={machines} here={here} read />
      </div>
    </aside>
  );
}
